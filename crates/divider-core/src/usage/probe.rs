//! Running an agent's own tool (contracts/sources.md "Probes"): bounded
//! output and time, the whole process tree killed on timeout.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::session::terminator::Terminator;

/// Largest output kept.
const MAX_OUT: usize = 1024 * 1024;
/// A run's time limit.
pub const LIMIT: Duration = Duration::from_secs(10);
/// After `done`: how long the tool gets to exit once stdin closes.
const GRACE: Duration = Duration::from_secs(2);

pub struct Run<'a> {
    pub bin: &'a Path,
    pub args: &'a [&'a str],
    /// Added to the daemon's environment (the account home variable).
    pub env: &'a [(&'a str, &'a Path)],
    /// Written to stdin, which stays open until `done` holds.
    pub stdin: Option<&'a [u8]>,
    pub done: Option<fn(&[u8]) -> bool>,
    pub limit: Duration,
}

/// The tool's stdout; an error when it could not start, timed out or
/// exited unsuccessfully (output that satisfied `done` counts as success).
pub fn run(r: &Run) -> Result<Vec<u8>, String> {
    let mut cmd = Command::new(r.bin);
    cmd.args(r.args)
        .stdin(if r.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (k, v) in r.env {
        cmd.env(k, v);
    }
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000); // CREATE_NO_WINDOW
    let name = r.bin.display();
    let mut child = cmd.spawn().map_err(|e| format!("{name}: {e}"))?;
    let tree = Terminator::new(Some(child.id()));
    let out = Arc::new(Mutex::new(Vec::new()));
    let reader = {
        let (out, mut stdout) = (out.clone(), child.stdout.take().expect("piped"));
        std::thread::spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            while let Ok(n) = stdout.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let mut o = out.lock().expect("out");
                let room = MAX_OUT.saturating_sub(o.len());
                o.extend_from_slice(&buf[..n.min(room)]);
            }
        })
    };
    let mut stdin = child.stdin.take();
    if let (Some(s), Some(bytes)) = (stdin.as_mut(), r.stdin)
        && s.write_all(bytes).and_then(|()| s.flush()).is_err()
    {
        stdin = None;
    }
    let start = Instant::now();
    let mut deadline = start + r.limit;
    let mut satisfied = false;
    let status = loop {
        if let Ok(Some(st)) = child.try_wait() {
            break Some(st);
        }
        if !satisfied && r.done.is_some_and(|d| d(&out.lock().expect("out"))) {
            satisfied = true;
            stdin = None;
            deadline = deadline.min(Instant::now() + GRACE);
        }
        if Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    drop(stdin);
    if status.is_none() {
        tree.kill();
        let _ = child.kill();
        let _ = child.wait();
    }
    let _ = reader.join();
    let out = std::mem::take(&mut *out.lock().expect("out"));
    match status {
        _ if satisfied => Ok(out),
        Some(st) if st.success() => Ok(out),
        Some(st) => Err(format!("{name} exited with {st}")),
        None => Err(format!("{name} did not answer within {:?}", r.limit)),
    }
}

/// `name` on `path` (a `PATH` value), else in `~/.local/bin`.
pub fn find(name: &str, path: Option<&std::ffi::OsStr>, home: Option<&Path>) -> Option<PathBuf> {
    let exe = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    };
    let dirs = path.map(std::env::split_paths).into_iter().flatten();
    dirs.chain(home.map(|h| h.join(".local").join("bin")))
        .map(|d| d.join(&exe))
        .find(|p| p.is_file())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::usage::testutil::{TempDir, script};

    #[test]
    fn output_exit_status_timeout_and_done() {
        let t = TempDir::new("probe");
        let ok = script(t.path(), "ok", "echo hi");
        fn r(bin: &Path, limit: Duration) -> Run<'_> {
            Run {
                bin,
                args: &[],
                env: &[],
                stdin: None,
                done: None,
                limit,
            }
        }
        assert_eq!(run(&r(&ok, LIMIT)).unwrap(), b"hi\n");
        let bad = script(t.path(), "bad", "exit 3");
        assert!(run(&r(&bad, LIMIT)).is_err());
        // A hanging tool and its child are killed at the limit.
        let pidfile = t.path().join("child.pid");
        let hang = script(
            t.path(),
            "hang",
            &format!("sleep 30 & echo $! > {}; wait", pidfile.display()),
        );
        let started = Instant::now();
        assert!(run(&r(&hang, Duration::from_millis(300))).is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
        let child: i32 = std::fs::read_to_string(&pidfile)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // SAFETY: signal 0 only checks existence (the orphan is reaped by init).
        let alive = || unsafe { libc::kill(child, 0) } == 0;
        let until = Instant::now() + Duration::from_secs(3);
        while alive() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!alive(), "the tool's child was killed too");
        // An interactive tool: stdin closes once the answer is there.
        let echo = script(t.path(), "echo", "while read l; do echo \"$l\"; done");
        let out = run(&Run {
            bin: &echo,
            args: &[],
            env: &[],
            stdin: Some(b"a\nb\n"),
            done: Some(|o| o.ends_with(b"b\n")),
            limit: LIMIT,
        })
        .unwrap();
        assert_eq!(out, b"a\nb\n");
    }
}
