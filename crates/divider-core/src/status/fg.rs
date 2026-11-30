//! Names of a session's foreground process (the PTY's foreground process
//! group leader), used to tell which agent runs in it. The one place with
//! per-platform process inspection.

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

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn names(_pid: i32) -> Vec<String> {
    Vec::new()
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

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_this_process() {
        let names = names(std::process::id() as i32);
        assert!(!names.is_empty());
        assert!(names.iter().all(|n| !n.contains('/')), "{names:?}");
    }
}
