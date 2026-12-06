//! The only place the usage module opens agent files (contracts/sources.md
//! "Allowed paths"): one path check, the incremental tail reader, and the
//! process-tree lookups of discovery.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

/// Longest line kept; longer ones are skipped up to the next newline.
pub const MAX_LINE: usize = 4 * 1024 * 1024;
const CHUNK: usize = 1024 * 1024;

/// The agents whose files are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Agent {
    Claude,
    Codex,
    Omp,
    Gemini,
}

impl Agent {
    pub fn parse(s: &str) -> Option<Agent> {
        Some(match s {
            "claude" => Agent::Claude,
            "codex" => Agent::Codex,
            "omp" => Agent::Omp,
            "gemini" => Agent::Gemini,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::Omp => "omp",
            Agent::Gemini => "gemini",
        }
    }

    /// The variable naming the agent's home in a session's environment.
    pub fn home_var(self) -> Option<&'static str> {
        match self {
            Agent::Claude => Some("CLAUDE_CONFIG_DIR"),
            Agent::Codex => Some("CODEX_HOME"),
            Agent::Omp | Agent::Gemini => None,
        }
    }

    /// The home when the environment names none.
    pub fn default_home(self, user: &Path) -> PathBuf {
        match self {
            Agent::Claude => user.join(".claude"),
            Agent::Codex => user.join(".codex"),
            Agent::Omp => user.join(".omp").join("agent"),
            Agent::Gemini => user.join(".gemini"),
        }
    }

    /// Environment variables that mean API-key billing.
    pub fn api_vars(self) -> &'static [&'static str] {
        match self {
            Agent::Claude => &["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"],
            Agent::Codex => &["OPENAI_API_KEY", "CODEX_API_KEY"],
            Agent::Omp | Agent::Gemini => &[],
        }
    }
}

/// `path` canonicalised, when it is one of `agent`'s session files under
/// `home`; `None` for everything else (credential files included).
pub fn allowed(path: &Path, agent: Agent, home: &Path) -> Option<PathBuf> {
    let canon = path.canonicalize().ok()?;
    let home = home.canonicalize().ok()?;
    let rel = canon.strip_prefix(&home).ok()?;
    let parts: Vec<&str> = rel
        .components()
        .map(|c| match c {
            Component::Normal(s) => s.to_str(),
            _ => None,
        })
        .collect::<Option<_>>()?;
    let (first, name) = (*parts.first()?, *parts.last()?);
    let ok = match agent {
        Agent::Claude => {
            first == "projects"
                && name.ends_with(".jsonl")
                && (parts.len() == 3 || (parts.len() == 5 && parts[3] == "subagents"))
        }
        Agent::Codex => {
            parts.len() == 5
                && first == "sessions"
                && name.starts_with("rollout-")
                && name.ends_with(".jsonl")
        }
        Agent::Omp => {
            first == "sessions"
                && (parts.len() == 3 || parts.len() == 4)
                && name.ends_with(".jsonl")
        }
        Agent::Gemini => {
            parts.len() == 4
                && first == "tmp"
                && parts[2] == "chats"
                && name.starts_with("session-")
                && name.ends_with(".jsonl")
        }
    };
    (ok && canon.is_file()).then_some(canon)
}

#[cfg(test)]
pub(crate) static OPENED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

/// Opens one of `agent`'s session files, refusing anything else before
/// opening it.
pub fn open(path: &Path, agent: Agent, home: &Path) -> std::io::Result<File> {
    let canon = allowed(path, agent, home).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "{} is not a {} session file",
                path.display(),
                agent.as_str()
            ),
        )
    })?;
    #[cfg(test)]
    OPENED.lock().expect("opened").push(canon.clone());
    File::open(canon)
}

/// Identity of a file: (device, inode) on Unix, creation time elsewhere.
fn file_id(m: &std::fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        m.ino() ^ m.dev().rotate_left(32)
    }
    #[cfg(not(unix))]
    {
        m.created()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0)
    }
}

/// A file read incrementally, line by line (data-model.md TrackedFile).
#[derive(Debug, Clone)]
pub struct TrackedFile {
    pub path: PathBuf,
    id: Option<u64>,
    offset: u64,
    partial: Vec<u8>,
    /// Inside a line longer than [`MAX_LINE`].
    skipping: bool,
}

impl TrackedFile {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            id: None,
            offset: 0,
            partial: Vec::new(),
            skipping: false,
        }
    }

    /// Continues a file read before up to `offset` (spec 019: the state is
    /// kept in the history index; rewrites are detected there).
    pub fn resume(path: PathBuf, offset: u64, id: Option<u64>) -> Self {
        Self {
            path,
            id,
            offset,
            partial: Vec::new(),
            skipping: false,
        }
    }

    /// Bytes of complete lines read so far (a partial last line is read
    /// again by a resumed reader).
    pub fn offset(&self) -> u64 {
        self.offset - self.partial.len() as u64
    }

    /// Calls `line(bytes, offset)` for each complete line appended since
    /// the last call. `Ok(true)` when the file was replaced or truncated
    /// and was read again from the start (the caller resets its dedupe).
    pub fn read(
        &mut self,
        agent: Agent,
        home: &Path,
        line: impl FnMut(&[u8], u64),
    ) -> std::io::Result<bool> {
        self.read_some(agent, home, u64::MAX, line)
            .map(|(reset, _)| reset)
    }

    /// [`TrackedFile::read`] that stops once about `max` bytes were read
    /// (whole chunks); the second value is set when it stopped early.
    pub fn read_some(
        &mut self,
        agent: Agent,
        home: &Path,
        max: u64,
        mut line: impl FnMut(&[u8], u64),
    ) -> std::io::Result<(bool, bool)> {
        let mut f = open(&self.path, agent, home)?;
        let meta = f.metadata()?;
        let id = file_id(&meta);
        let mut reset = false;
        if self.id.is_some_and(|old| old != id) || meta.len() < self.offset {
            reset = self.offset > 0 || !self.partial.is_empty();
            self.offset = 0;
            self.partial.clear();
            self.skipping = false;
        }
        self.id = Some(id);
        if meta.len() == self.offset {
            return Ok((reset, false));
        }
        f.seek(SeekFrom::Start(self.offset))?;
        let start_offset = self.offset;
        let mut buf = vec![0u8; CHUNK];
        loop {
            if self.offset - start_offset >= max {
                return Ok((reset, true));
            }
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            let mut start = 0;
            for nl in memchr::memchr_iter(b'\n', &buf[..n]) {
                let at = self.offset + start as u64 - self.partial.len() as u64;
                if self.skipping || self.partial.len() + (nl - start) > MAX_LINE {
                    self.skipping = false;
                } else if self.partial.is_empty() {
                    line(&buf[start..nl], at);
                } else {
                    self.partial.extend_from_slice(&buf[start..nl]);
                    line(&self.partial, at);
                }
                self.partial.clear();
                self.offset += (nl + 1 - start) as u64;
                start = nl + 1;
            }
            let rest = &buf[start..n];
            if !self.skipping {
                if self.partial.len() + rest.len() > MAX_LINE {
                    self.partial.clear();
                    self.skipping = true;
                } else {
                    self.partial.extend_from_slice(rest);
                }
            }
            self.offset += rest.len() as u64;
        }
        Ok((reset, false))
    }
}

/// Every descendant of `root` (and `root`), Linux.
#[cfg(target_os = "linux")]
pub fn process_tree(root: u32) -> Vec<u32> {
    let mut parent = Vec::new();
    if let Ok(dir) = std::fs::read_dir("/proc") {
        for e in dir.flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
                continue;
            };
            // `pid (comm) state ppid …`: comm may hold spaces and parens.
            let ppid = stat
                .rsplit_once(')')
                .and_then(|(_, rest)| rest.split_whitespace().nth(1))
                .and_then(|p| p.parse::<u32>().ok());
            if let Some(ppid) = ppid {
                parent.push((pid, ppid));
            }
        }
    }
    let mut tree = vec![root];
    let mut i = 0;
    while i < tree.len() {
        let p = tree[i];
        tree.extend(parent.iter().filter(|(_, pp)| *pp == p).map(|(c, _)| *c));
        i += 1;
    }
    tree
}

/// Files the processes in `pids` hold open, Linux.
#[cfg(target_os = "linux")]
pub fn open_files(pids: &[u32]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for pid in pids {
        if let Ok(dir) = std::fs::read_dir(format!("/proc/{pid}/fd")) {
            out.extend(
                dir.flatten()
                    .filter_map(|e| std::fs::read_link(e.path()).ok()),
            );
        }
    }
    out
}

/// The executable of the first process in `pids` whose file name is
/// `name`, Linux.
#[cfg(target_os = "linux")]
pub fn exe_named(pids: &[u32], name: &str) -> Option<PathBuf> {
    pids.iter()
        .filter_map(|p| std::fs::read_link(format!("/proc/{p}/exe")).ok())
        .find(|exe| {
            exe.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n == name || n.starts_with(&format!("{name}-")))
        })
}
/// The first line of one of `agent`'s session files (≤ [`MAX_LINE`]).
pub fn first_line(path: &Path, agent: Agent, home: &Path) -> Option<Vec<u8>> {
    use std::io::BufRead;
    let f = open(path, agent, home).ok()?;
    let mut line = Vec::new();
    std::io::BufReader::new(f)
        .take(MAX_LINE as u64)
        .read_until(b'\n', &mut line)
        .ok()?;
    line.ends_with(b"\n").then(|| {
        line.pop();
        line
    })
}

/// Modification time, Unix ms (0 when unknown).
pub fn mtime_ms(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The entries of `dir` (names and paths), sorted by name; empty when it
/// cannot be listed.
pub fn list(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home() -> (super::super::testutil::TempDir, PathBuf) {
        let t = super::super::testutil::TempDir::new("usage-files");
        let h = t.path().join(".claude");
        std::fs::create_dir_all(h.join("projects/-p/abc/subagents")).unwrap();
        (t, h)
    }

    #[test]
    fn only_session_files_under_the_home_are_allowed() {
        let (t, h) = home();
        let ok = h.join("projects/-p/abc.jsonl");
        let sub = h.join("projects/-p/abc/subagents/agent-1.jsonl");
        for p in [&ok, &sub] {
            std::fs::write(p, "{}\n").unwrap();
            assert!(allowed(p, Agent::Claude, &h).is_some(), "{}", p.display());
        }
        let creds = h.join(".credentials.json");
        let decoy = h.join("projects/-p/auth.json");
        let outside = t.path().join("x.jsonl");
        for p in [&creds, &decoy, &outside] {
            std::fs::write(p, "secret").unwrap();
            assert!(allowed(p, Agent::Claude, &h).is_none(), "{}", p.display());
            assert!(open(p, Agent::Claude, &h).is_err());
        }
        // `..` and wrong agent.
        assert!(allowed(&h.join("projects/-p/../../x.jsonl"), Agent::Claude, &h).is_none());
        assert!(allowed(&ok, Agent::Codex, &h).is_none());
        // A symlink that escapes the home.
        #[cfg(unix)]
        {
            let link = h.join("projects/-p/link.jsonl");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(allowed(&link, Agent::Claude, &h).is_none());
        }
        let codex = t.path().join(".codex");
        let roll = codex.join("sessions/2026/12/04/rollout-1.jsonl");
        std::fs::create_dir_all(roll.parent().unwrap()).unwrap();
        std::fs::write(&roll, "").unwrap();
        std::fs::write(codex.join("auth.json"), "secret").unwrap();
        assert!(allowed(&roll, Agent::Codex, &codex).is_some());
        assert!(allowed(&codex.join("auth.json"), Agent::Codex, &codex).is_none());
    }

    #[test]
    fn tail_reads_appended_lines_partial_oversized_and_truncation() {
        let (_t, h) = home();
        let p = h.join("projects/-p/abc.jsonl");
        std::fs::write(&p, "a\nb").unwrap();
        let mut f = TrackedFile::new(p.clone());
        let mut got = Vec::new();
        let take = |f: &mut TrackedFile| {
            let mut v = Vec::new();
            let reset = f
                .read(Agent::Claude, &h, |l, at| {
                    v.push((String::from_utf8_lossy(l).into_owned(), at))
                })
                .unwrap();
            (v, reset)
        };
        got.extend(take(&mut f).0);
        assert_eq!(got, [("a".to_owned(), 0)], "partial line held back");
        use std::io::Write;
        let mut w = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        w.write_all(b"c\n").unwrap();
        assert_eq!(take(&mut f).0, [("bc".to_owned(), 2)]);
        // An oversized line is skipped up to its newline.
        w.write_all(&vec![b'x'; MAX_LINE + 10]).unwrap();
        w.write_all(b"\nd\n").unwrap();
        let (v, reset) = take(&mut f);
        assert!(!reset);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].0, "d");
        // Truncation: read again from the start, with a reset.
        std::fs::write(&p, "e\n").unwrap();
        let (v, reset) = take(&mut f);
        assert!(reset);
        assert_eq!(v, [("e".to_owned(), 0)]);
        assert_eq!(take(&mut f).0, []);
    }

    #[test]
    fn capped_reads_lose_and_repeat_no_line() {
        let (_t, h) = home();
        let p = h.join("projects/-p/big.jsonl");
        // ~2.6 MiB: lines straddle the 1 MiB read chunks.
        let want: Vec<String> = (0..300_000).map(|i| format!("line-{i}")).collect();
        std::fs::write(&p, want.join("\n") + "\n").unwrap();
        let mut f = TrackedFile::new(p);
        let (mut got, mut rounds) = (Vec::new(), 0);
        loop {
            rounds += 1;
            let (_, more) = f
                .read_some(Agent::Claude, &h, 1, |l, _| {
                    got.push(String::from_utf8_lossy(l).into_owned())
                })
                .unwrap();
            if !more {
                break;
            }
        }
        assert!(rounds > 2, "one chunk per round");
        assert_eq!(got, want);
    }
}
