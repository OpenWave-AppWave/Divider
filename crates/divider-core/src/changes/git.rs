//! The one place git runs (spec 017 contracts/git.md "Process runner"):
//! fixed `-c` flags, a sanitised environment, bounded output, timeouts that
//! kill the child, a version probe, and at most four list/diff processes at
//! once. Synchronous: callers run on blocking threads.

use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use divider_proto::rpc::{RpcError, code};
use serde_json::json;

/// Variables of the daemon's environment a git child never inherits.
const REMOVED_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_NAMESPACE",
    "GIT_CEILING_DIRECTORIES",
    "GIT_PREFIX",
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG_COUNT",
    "GIT_EXTERNAL_DIFF",
    "GIT_DIFF_OPTS",
];
/// stderr kept per command.
const STDERR_MAX: usize = 64 * 1024;
/// stderr in error messages and logs.
pub const STDERR_SHOWN: usize = 1024;
/// Oldest git accepted.
pub const MIN_VERSION: (u64, u64) = (2, 20);
/// git processes for lists and diffs at once.
pub const SLOTS: usize = 4;

/// Time limits per kind of operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    List,
    Capture,
    Diff,
    Restore,
}

impl Kind {
    pub fn timeout(self) -> Duration {
        match self {
            Kind::Capture => Duration::from_secs(60),
            Kind::List | Kind::Diff | Kind::Restore => Duration::from_secs(30),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitError {
    /// git missing, not runnable, or too old (`found` = its version).
    Unavailable {
        found: Option<String>,
    },
    /// Exited non-zero.
    Failed {
        code: i32,
        stderr: String,
    },
    Timeout {
        secs: u64,
        dir: PathBuf,
    },
    /// stdout above the command's limit (the child was killed).
    TooLarge,
    Io(String),
}

impl GitError {
    pub fn rpc(&self) -> RpcError {
        match self {
            GitError::Unavailable { found: None } => RpcError::new(
                code::CHANGES_GIT_UNAVAILABLE,
                "git is not installed on this host (git 2.20 or newer is needed)",
            ),
            GitError::Unavailable { found: Some(v) } => RpcError::new(
                code::CHANGES_GIT_UNAVAILABLE,
                format!("git 2.20 or newer is needed on this host (found {v})"),
            )
            .with_data(json!({"found": v})),
            GitError::Failed { stderr, .. } => {
                let shown = first_lines(stderr);
                RpcError::new(code::CHANGES_GIT_FAILED, format!("git failed: {shown}"))
                    .with_data(json!({"stderr": shown}))
            }
            GitError::Timeout { secs, dir } => RpcError::new(
                code::CHANGES_GIT_TIMEOUT,
                format!("git took longer than {secs} s in {}", dir.display()),
            ),
            GitError::TooLarge => RpcError::new(
                code::CHANGES_GIT_FAILED,
                "git printed more than Divider reads for one answer",
            ),
            GitError::Io(e) => RpcError::new(code::CHANGES_GIT_FAILED, format!("git: {e}")),
        }
    }
}

/// The first four lines of `s`, at most 1 KiB.
pub fn first_lines(s: &str) -> String {
    let mut out: String = s.lines().take(4).collect::<Vec<_>>().join(" / ");
    if out.len() > STDERR_SHOWN {
        let mut cut = STDERR_SHOWN;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
    }
    out
}

/// What a finished command printed.
#[derive(Debug, Default)]
pub struct Out {
    pub stdout: Vec<u8>,
    pub stderr: String,
    pub code: i32,
}

impl Out {
    pub fn ok(&self) -> bool {
        self.code == 0
    }

    /// stdout as text without the trailing newline.
    pub fn line(&self) -> String {
        String::from_utf8_lossy(&self.stdout)
            .trim_end_matches(['\n', '\r'])
            .to_owned()
    }
}

/// A counting semaphore for blocking threads.
#[derive(Debug)]
pub struct Slots {
    free: Mutex<usize>,
    cv: Condvar,
}

impl Slots {
    pub fn new(n: usize) -> Slots {
        Slots {
            free: Mutex::new(n),
            cv: Condvar::new(),
        }
    }

    pub fn take(&self) -> SlotGuard<'_> {
        let mut free = self.free.lock().expect("slots");
        while *free == 0 {
            free = self.cv.wait(free).expect("slots");
        }
        *free -= 1;
        SlotGuard(self)
    }
}

pub struct SlotGuard<'a>(&'a Slots);

impl Drop for SlotGuard<'_> {
    fn drop(&mut self) {
        *self.0.free.lock().expect("slots") += 1;
        self.0.cv.notify_one();
    }
}

/// The git binary and the empty hooks folder every command points
/// `core.hooksPath` at.
#[derive(Debug)]
pub struct Git {
    program: OsString,
    hooks: PathBuf,
    version: Mutex<Option<Result<String, GitError>>>,
    pub slots: Slots,
}

impl Git {
    pub fn new(program: impl Into<OsString>, hooks: PathBuf) -> Arc<Git> {
        Arc::new(Git {
            program: program.into(),
            hooks,
            version: Mutex::new(None),
            slots: Slots::new(SLOTS),
        })
    }

    pub fn hooks_dir(&self) -> &Path {
        &self.hooks
    }

    /// `git --version`, checked once: missing or older than 2.20 →
    /// `Unavailable`.
    pub fn check(&self) -> Result<(), GitError> {
        let mut v = self.version.lock().expect("version");
        if v.is_none() {
            let probe = Cmd::bare(self, Path::new("."))
                .args(["--version"])
                .run(Kind::List);
            *v = Some(match probe {
                Ok(o) if o.ok() => {
                    let line = o.line();
                    match parse_version(&line) {
                        Some(ver) if ver >= MIN_VERSION => Ok(line),
                        Some(_) => Err(GitError::Unavailable {
                            found: line.strip_prefix("git version ").map(str::to_owned),
                        }),
                        None => Err(GitError::Unavailable { found: Some(line) }),
                    }
                }
                Ok(_) | Err(_) => Err(GitError::Unavailable { found: None }),
            });
        }
        match v.as_ref().expect("set") {
            Ok(_) => Ok(()),
            Err(e) => Err(e.clone()),
        }
    }

    /// A command in `dir` with Divider's fixed flags.
    pub fn cmd(&self, dir: &Path) -> Cmd<'_> {
        let mut c = Cmd::bare(self, dir);
        for flag in [
            "core.quotePath=false",
            "color.ui=false",
            "gc.auto=0",
            "maintenance.auto=false",
            "core.pager=cat",
        ] {
            c.args.push("-c".into());
            c.args.push(flag.into());
        }
        c.args.push("-c".into());
        let mut hooks = OsString::from("core.hooksPath=");
        hooks.push(self.hooks.as_os_str());
        c.args.push(hooks);
        c
    }
}

/// `git version 2.43.0.windows.1` → `(2, 43)`.
pub fn parse_version(line: &str) -> Option<(u64, u64)> {
    let rest = line.strip_prefix("git version ")?;
    let mut parts = rest.split(|c: char| !c.is_ascii_digit());
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// One git invocation being built.
pub struct Cmd<'a> {
    git: &'a Git,
    dir: PathBuf,
    args: Vec<OsString>,
    index: Option<PathBuf>,
    env: Vec<(&'static str, OsString)>,
    stdin: Option<Vec<u8>>,
    limit: usize,
}

impl<'a> Cmd<'a> {
    fn bare(git: &'a Git, dir: &Path) -> Cmd<'a> {
        Cmd {
            git,
            dir: dir.to_path_buf(),
            args: Vec::new(),
            index: None,
            env: Vec::new(),
            stdin: None,
            limit: 64 << 20,
        }
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.args
            .extend(args.into_iter().map(|a| a.as_ref().to_os_string()));
        self
    }

    pub fn arg(mut self, a: impl AsRef<OsStr>) -> Self {
        self.args.push(a.as_ref().to_os_string());
        self
    }

    /// Runs against Divider's scratch index (and without fsmonitor).
    pub fn index(mut self, path: &Path) -> Self {
        self.index = Some(path.to_path_buf());
        self
    }

    pub fn env(mut self, key: &'static str, value: impl Into<OsString>) -> Self {
        self.env.push((key, value.into()));
        self
    }

    pub fn stdin(mut self, data: Vec<u8>) -> Self {
        self.stdin = Some(data);
        self
    }

    /// Largest stdout read; more → `TooLarge` (the child is killed).
    pub fn limit(mut self, bytes: usize) -> Self {
        self.limit = bytes;
        self
    }

    /// Runs and fails on a non-zero exit.
    pub fn ok(self, kind: Kind) -> Result<Out, GitError> {
        let out = self.run(kind)?;
        if out.ok() {
            Ok(out)
        } else {
            Err(GitError::Failed {
                code: out.code,
                stderr: out.stderr,
            })
        }
    }

    /// Runs to the end (any exit code) within `kind`'s time limit.
    pub fn run(self, kind: Kind) -> Result<Out, GitError> {
        self.run_for(kind.timeout())
    }

    pub fn run_for(self, timeout: Duration) -> Result<Out, GitError> {
        let mut c = Command::new(&self.git.program);
        c.arg("-C").arg(&self.dir);
        if self.index.is_some() {
            c.args(["-c", "core.fsmonitor=false"]);
        }
        c.args(&self.args);
        for k in REMOVED_ENV {
            c.env_remove(k);
        }
        c.env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_PAGER", "cat")
            .env("LC_ALL", "C");
        if let Some(i) = &self.index {
            c.env("GIT_INDEX_FILE", i);
        }
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.stdin(if self.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            c.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = match c.spawn() {
            Ok(ch) => ch,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(GitError::Unavailable { found: None });
            }
            Err(e) => return Err(GitError::Io(e.to_string())),
        };
        let writer = match (self.stdin, child.stdin.take()) {
            (Some(data), Some(mut pipe)) => Some(std::thread::spawn(move || {
                let _ = pipe.write_all(&data);
            })),
            _ => None,
        };
        let mut stderr_pipe = child.stderr.take().expect("piped");
        let errs = std::thread::spawn(move || {
            let mut kept = Vec::new();
            let mut buf = [0u8; 8192];
            while let Ok(n) = stderr_pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let room = STDERR_MAX.saturating_sub(kept.len());
                kept.extend_from_slice(&buf[..n.min(room)]);
            }
            kept
        });
        let mut stdout_pipe = child.stdout.take().expect("piped");
        let child = Arc::new(Mutex::new(child));
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let watchdog = {
            let child = child.clone();
            std::thread::spawn(move || {
                if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
                    done_rx.recv_timeout(timeout)
                {
                    let _ = child.lock().expect("child").kill();
                    return true;
                }
                false
            })
        };
        let mut stdout = Vec::new();
        let mut too_large = false;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match stdout_pipe.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if stdout.len() + n > self.limit {
                        too_large = true;
                        let _ = child.lock().expect("child").kill();
                        break;
                    }
                    stdout.extend_from_slice(&buf[..n]);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        drop(stdout_pipe);
        let status = wait(&child);
        let _ = done_tx.send(());
        let timed_out = watchdog.join().unwrap_or(false);
        if let Some(w) = writer {
            let _ = w.join();
        }
        let stderr = String::from_utf8_lossy(&errs.join().unwrap_or_default()).into_owned();
        if timed_out {
            return Err(GitError::Timeout {
                secs: timeout.as_secs(),
                dir: self.dir,
            });
        }
        if too_large {
            return Err(GitError::TooLarge);
        }
        let status = status.map_err(|e| GitError::Io(e.to_string()))?;
        Ok(Out {
            stdout,
            stderr,
            code: status.code().unwrap_or(-1),
        })
    }
}

/// Waits for the child without holding its lock for long (the watchdog
/// may need it to kill a child that closed stdout but hangs).
fn wait(child: &Mutex<Child>) -> std::io::Result<std::process::ExitStatus> {
    let start = Instant::now();
    loop {
        if let Some(s) = child.lock().expect("child").try_wait()? {
            return Ok(s);
        }
        let pause = if start.elapsed() < Duration::from_millis(20) {
            Duration::from_micros(200)
        } else {
            Duration::from_millis(5)
        };
        std::thread::sleep(pause);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_below_2_20_are_refused() {
        assert_eq!(parse_version("git version 2.17.1"), Some((2, 17)));
        assert!(parse_version("git version 2.17.1").unwrap() < MIN_VERSION);
        assert!(parse_version("git version 2.20.0").unwrap() >= MIN_VERSION);
        assert_eq!(parse_version("git version 2.43.0.windows.1"), Some((2, 43)));
        assert_eq!(parse_version("git version 3.0"), Some((3, 0)));
        assert_eq!(parse_version("hello"), None);
    }

    #[test]
    fn stderr_is_cut_to_four_lines_and_one_kib() {
        let s = "a\nb\nc\nd\ne\n";
        assert_eq!(first_lines(s), "a / b / c / d");
        assert!(first_lines(&"é".repeat(2000)).len() <= STDERR_SHOWN);
    }

    #[cfg(unix)]
    fn fake_git(name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let d = super::super::testkit::scratch(name);
        let p = d.join("git");
        std::fs::write(
            &p,
            format!("#!/bin/sh\n[ \"$1\" = probe ] && exit 0\n{body}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Another test thread's fork may still hold the write descriptor
        // (ETXTBSY) until it execs: wait until the script runs.
        for _ in 0..200 {
            match std::process::Command::new(&p).arg("probe").status() {
                Err(e) if e.raw_os_error() == Some(26) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => break,
            }
        }
        p
    }

    #[cfg(unix)]
    #[test]
    fn the_child_environment_is_sanitised() {
        // GIT_PREFIX only matters to aliases: setting it cannot disturb
        // tests running in parallel.
        // SAFETY: test-only; nothing else in the process reads it.
        unsafe { std::env::set_var("GIT_PREFIX", "sub/") };
        let fake = fake_git("env", "env");
        let git = Git::new(fake.as_os_str(), PathBuf::from("/nonexistent-hooks"));
        let out = git.cmd(Path::new("/")).ok(Kind::List).unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!text.contains("GIT_PREFIX="), "{text}");
        assert!(text.contains("GIT_OPTIONAL_LOCKS=0"));
        assert!(text.contains("LC_ALL=C"));
        assert!(text.contains("GIT_TERMINAL_PROMPT=0"));
        assert!(text.contains("GIT_PAGER=cat"));
    }

    #[cfg(unix)]
    #[test]
    fn a_slow_git_is_killed_at_its_time_limit() {
        let fake = fake_git("slow", "exec sleep 30");
        let git = Git::new(fake.as_os_str(), PathBuf::from("/x"));
        let started = Instant::now();
        let r = git.cmd(Path::new("/")).run_for(Duration::from_millis(300));
        assert!(matches!(r, Err(GitError::Timeout { .. })), "{r:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(r.unwrap_err().rpc().code, code::CHANGES_GIT_TIMEOUT);
    }

    #[cfg(unix)]
    #[test]
    fn old_or_missing_git_is_unavailable() {
        let fake = fake_git("old", "echo 'git version 2.17.1'");
        let git = Git::new(fake.as_os_str(), PathBuf::from("/x"));
        let e = git.check().unwrap_err();
        assert_eq!(
            e,
            GitError::Unavailable {
                found: Some("2.17.1".into())
            }
        );
        let rpc = e.rpc();
        assert_eq!(rpc.code, code::CHANGES_GIT_UNAVAILABLE);
        assert!(rpc.message.contains("found 2.17.1"));
        let missing = Git::new("/nonexistent/git", PathBuf::from("/x"));
        assert_eq!(
            missing.check().unwrap_err(),
            GitError::Unavailable { found: None }
        );
        let real = Git::new("git", PathBuf::from("/x"));
        assert!(real.check().is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn output_beyond_the_limit_is_refused() {
        let fake = fake_git("big", "head -c 100000 /dev/zero");
        let git = Git::new(fake.as_os_str(), PathBuf::from("/x"));
        let r = git.cmd(Path::new("/")).limit(1000).run(Kind::List);
        assert_eq!(r.unwrap_err(), GitError::TooLarge);
    }
}
