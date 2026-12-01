//! Names of a session's foreground process (the PTY's foreground process
//! group leader; on Windows the program's newest descendant), used to tell
//! which agent runs in it. The one place with per-platform process
//! inspection.

use portable_pty::MasterPty;

/// The session's foreground process: the PTY's foreground process group
/// leader on Unix; on Windows, which has no process groups in a console,
/// the newest deepest descendant of the program `root` (as the desktop and
/// herdr read it).
pub fn leader(master: Option<&(dyn MasterPty + Send)>, root: Option<u32>) -> Option<i32> {
    #[cfg(unix)]
    {
        let _ = root;
        master?.process_group_leader()
    }
    #[cfg(windows)]
    {
        let _ = master;
        let entry = newest_descendant(root?, &win::snapshot())?;
        i32::try_from(entry.pid).ok()
    }
}

/// Programs that run an agent's script: the script names the agent.
const INTERPRETERS: [&str; 5] = ["node", "bun", "deno", "python", "python3"];

/// Candidate names of process `pid`, most specific first.
#[cfg(target_os = "linux")]
pub fn names(pid: i32) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(comm) = std::fs::read_to_string(format!("/proc/{pid}/comm")) {
        out.push(comm.trim_end().to_owned());
    }
    if let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) {
        let args: Vec<String> = cmdline
            .split(|&b| b == 0)
            .filter(|a| !a.is_empty())
            .take(2)
            .map(|a| String::from_utf8_lossy(a).into_owned())
            .collect();
        from_args(&args, &mut out);
    }
    out
}

#[cfg(target_os = "macos")]
pub fn names(pid: i32) -> Vec<String> {
    let mut buf = vec![0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: the buffer is valid for its length.
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if n <= 0 {
        return Vec::new();
    }
    buf.truncate(n as usize);
    let mut out = Vec::new();
    from_args(&[String::from_utf8_lossy(&buf).into_owned()], &mut out);
    out
}

/// The executable's name without `.exe` (other processes' command lines
/// are not read, so a Node agent shows as `node`).
#[cfg(windows)]
pub fn names(pid: i32) -> Vec<String> {
    let Ok(pid) = u32::try_from(pid) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(entry) = win::snapshot().into_iter().find(|e| e.pid == pid) {
        from_args(&[exe_stem(&entry.name).to_owned()], &mut out);
    }
    out
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn names(_pid: i32) -> Vec<String> {
    Vec::new()
}

/// `claude.exe` → `claude`.
#[cfg(any(windows, test))]
fn exe_stem(name: &str) -> &str {
    match name.len().checked_sub(4) {
        Some(i) if name.is_char_boundary(i) && name[i..].eq_ignore_ascii_case(".exe") => &name[..i],
        _ => name,
    }
}

/// A process from the process table.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    pid: u32,
    parent: u32,
    name: String,
}

/// The last process a breadth-first walk from `root` reaches: the deepest
/// descendant, and among those the one the table lists last, which is the
/// newest. `root` itself when it has none; `None` when it is gone.
#[cfg(any(windows, test))]
fn newest_descendant(root: u32, entries: &[Entry]) -> Option<Entry> {
    use std::collections::{HashMap, HashSet, VecDeque};
    let mut children: HashMap<u32, Vec<&Entry>> = HashMap::new();
    let mut by_pid = HashMap::new();
    for entry in entries {
        by_pid.insert(entry.pid, entry);
        // A process can name itself as its parent in the snapshot.
        if entry.parent != entry.pid {
            children.entry(entry.parent).or_default().push(entry);
        }
    }
    let mut last = *by_pid.get(&root)?;
    let mut queue = VecDeque::from([root]);
    let mut seen = HashSet::from([root]);
    while let Some(pid) = queue.pop_front() {
        for child in children.get(&pid).into_iter().flatten() {
            if seen.insert(child.pid) {
                last = child;
                queue.push_back(child.pid);
            }
        }
    }
    Some(last.clone())
}

#[cfg(windows)]
mod win {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};

    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    use super::Entry;

    /// Every running process, from a Toolhelp snapshot.
    pub fn snapshot() -> Vec<Entry> {
        // SAFETY: a snapshot of all processes needs no process id.
        let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if raw == INVALID_HANDLE_VALUE || raw.is_null() {
            return Vec::new();
        }
        // SAFETY: a fresh handle we own.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw.cast()) };
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut out = Vec::new();
        let h = handle.as_raw_handle().cast();
        // SAFETY: the entry's size is set, as the API asks.
        let mut ok = unsafe { Process32FirstW(h, &raw mut entry) } != 0;
        while ok {
            let len = entry
                .szExeFile
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(entry.szExeFile.len());
            out.push(Entry {
                pid: entry.th32ProcessID,
                parent: entry.th32ParentProcessID,
                name: String::from_utf16_lossy(&entry.szExeFile[..len]),
            });
            // SAFETY: as above.
            ok = unsafe { Process32NextW(h, &raw mut entry) } != 0;
        }
        out
    }
}

/// argv0's file name; for an interpreter also argv1's file name and the
/// directories above it (`…/@google/gemini-cli/dist/index.js`).
fn from_args(args: &[String], out: &mut Vec<String>) {
    let Some(a0) = args.first() else {
        return;
    };
    let base0 = base(a0);
    out.push(base0.to_owned());
    if INTERPRETERS.contains(&base0)
        && let Some(a1) = args.get(1)
    {
        out.push(base(a1).to_owned());
        out.extend(
            a1.rsplit('/')
                .skip(1)
                .filter(|c| !c.is_empty())
                .map(str::to_owned),
        );
    }
}

fn base(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    [".js", ".mjs", ".cjs"]
        .iter()
        .find_map(|ext| name.strip_suffix(ext))
        .unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(args: &[&str]) -> Vec<String> {
        let mut out = Vec::new();
        from_args(
            &args.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            &mut out,
        );
        out
    }

    #[test]
    fn script_agents_are_named_by_their_script() {
        assert_eq!(of(&["/usr/bin/claude", "--resume"]), ["claude"]);
        assert_eq!(
            of(&[
                "node",
                "/usr/lib/node_modules/@google/gemini-cli/dist/index.js"
            ]),
            [
                "node",
                "index",
                "dist",
                "gemini-cli",
                "@google",
                "node_modules",
                "lib",
                "usr"
            ]
        );
        assert_eq!(of(&["node", "/usr/local/bin/gemini"])[1], "gemini");
        // A non-interpreter's arguments are never names.
        assert_eq!(of(&["vim", "/home/u/pi/notes.md"]), ["vim"]);
    }

    fn entry(pid: u32, parent: u32, name: &str) -> Entry {
        Entry {
            pid,
            parent,
            name: name.to_owned(),
        }
    }

    #[test]
    fn windows_foreground_is_the_newest_deepest_descendant() {
        let table = [
            entry(1, 0, "explorer.exe"),
            entry(10, 1, "pwsh.exe"),
            entry(11, 10, "cargo.exe"),
            entry(12, 11, "rustc.exe"),
            entry(13, 10, "git.exe"),
            entry(20, 1, "other.exe"),
        ];
        assert_eq!(newest_descendant(10, &table).unwrap().name, "rustc.exe");
        assert_eq!(newest_descendant(13, &table).unwrap().name, "git.exe");
        assert_eq!(newest_descendant(99, &table), None);
        // A cycle in a stale snapshot ends.
        let cycle = [entry(5, 6, "a.exe"), entry(6, 5, "b.exe")];
        assert_eq!(newest_descendant(5, &cycle).unwrap().name, "b.exe");
    }

    #[test]
    fn exe_names_lose_the_extension() {
        assert_eq!(exe_stem("claude.exe"), "claude");
        assert_eq!(exe_stem("CODEX.EXE"), "CODEX");
        assert_eq!(exe_stem("node"), "node");
        assert_eq!(exe_stem("ż.exe"), "ż");
        assert_eq!(exe_stem(".exe"), "");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_this_process() {
        let names = names(std::process::id() as i32);
        assert!(!names.is_empty());
        assert!(names.iter().all(|n| !n.contains('/')), "{names:?}");
    }
}
