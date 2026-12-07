//! Helpers shared by the end-to-end suites (`e2e.rs` through sshd, `local.rs`
//! on this computer and a fake WSL).

#![allow(dead_code)]

use std::time::Duration;

use divider_client::{
    AttachEvent, Attachment, Client, ConnectionState, CreateParams, StatusEvent, StatusFeed,
};
use divider_core::vt::new_terminal;
use ghostty_vt::Terminal;

pub const COLS: u16 = 80;
pub const ROWS: u16 = 24;

pub async fn create(client: &Client, name: &str, command: &[&str]) -> divider_client::SessionInfo {
    client
        .create_session(CreateParams {
            name: Some(name.into()),
            command: command.iter().map(|s| s.to_string()).collect(),
            cwd: None,
            cols: COLS,
            rows: ROWS,
        })
        .await
        .expect("create session")
}

/// A client of the daemon endpoint `endpoint` on this machine.
pub async fn endpoint_client(
    endpoint: impl Into<std::path::PathBuf>,
) -> Result<Client, divider_client::Error> {
    let endpoint = endpoint.into();
    Client::connect_with(move || {
        let endpoint = endpoint.clone();
        async move { divider_core::ipc::connect(&endpoint).await }
    })
    .await
}

/// Waits for the client to report `Connected` after a drop.
pub async fn reconnected(client: &Client) {
    let mut state = client.state();
    let deadline = Duration::from_secs(30);
    tokio::time::timeout(deadline, async {
        state
            .wait_for(|s| matches!(s, ConnectionState::Reconnecting { .. }))
            .await
            .unwrap();
        state
            .wait_for(|s| *s == ConnectionState::Connected)
            .await
            .unwrap();
    })
    .await
    .expect("reconnected within 30 s");
}

/// The next status event within 30 s.
pub async fn next_status(feed: &mut StatusFeed) -> StatusEvent {
    tokio::time::timeout(Duration::from_secs(30), feed.next())
        .await
        .expect("a status event within 30 s")
        .expect("feed open")
}

/// A client-side emulator following an attachment, checking contiguity.
pub struct Screen {
    pub term: Terminal,
    pub next: Option<u64>,
    pub snapshots: usize,
}

impl Screen {
    pub fn new() -> Screen {
        Screen {
            term: new_terminal(COLS, ROWS).unwrap(),
            next: None,
            snapshots: 0,
        }
    }

    pub fn apply(&mut self, event: &AttachEvent) {
        match event {
            AttachEvent::Snapshot { seq, bytes } => {
                self.term = new_terminal(COLS, ROWS).unwrap();
                self.term.vt_write(bytes);
                self.next = Some(*seq);
                self.snapshots += 1;
            }
            AttachEvent::Output { seq, bytes } => {
                assert_eq!(Some(*seq), self.next, "gap or duplicate in output");
                self.term.vt_write(bytes);
                self.next = Some(seq + bytes.len() as u64);
            }
            _ => {}
        }
    }

    /// Applies events until the stream reaches `end`.
    pub async fn follow_to(&mut self, att: &mut Attachment, end: u64) {
        while self.next.is_none_or(|n| n < end) {
            let event = tokio::time::timeout(Duration::from_secs(30), att.next())
                .await
                .expect("output within 30 s")
                .expect("attachment open");
            self.apply(&event);
        }
    }
}

/// `divider tui` in a pseudo-terminal, read through an emulator that also
/// answers the TUI's terminal queries, like a real terminal would.
pub struct TuiPty {
    pub child: Box<dyn portable_pty::Child + Send + Sync>,
    writer: Box<dyn std::io::Write + Send>,
    out: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    seen: usize,
    term: Terminal,
    _master: Box<dyn portable_pty::MasterPty + Send>,
}

impl TuiPty {
    pub fn spawn(args: &[&std::ffi::OsStr], cols: u16, rows: u16) -> TuiPty {
        Self::spawn_env(args, cols, rows, &[])
    }

    /// [`TuiPty::spawn`] with extra environment variables.
    pub fn spawn_env(
        args: &[&std::ffi::OsStr],
        cols: u16,
        rows: u16,
        env: &[(&str, &std::ffi::OsStr)],
    ) -> TuiPty {
        use portable_pty::{CommandBuilder, PtySize, native_pty_system};
        use std::io::Read;
        let pty = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .unwrap();
        // Measurements (SC-001/SC-002) run an optimised build: DIVIDER_TEST_BIN.
        let bin = std::env::var_os("DIVIDER_TEST_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_divider").into());
        let mut cmd = CommandBuilder::new(bin);
        cmd.args(args);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        for (k, v) in env {
            cmd.env(k, v);
        }
        let child = pty.slave.spawn_command(cmd).unwrap();
        drop(pty.slave);
        let mut reader = pty.master.try_clone_reader().unwrap();
        let out = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = out.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 65536];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                sink.lock().unwrap().extend_from_slice(&buf[..n]);
            }
        });
        TuiPty {
            child,
            writer: pty.master.take_writer().unwrap(),
            out,
            seen: 0,
            term: new_terminal(cols, rows).unwrap(),
            _master: pty.master,
        }
    }

    pub fn send(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).unwrap();
        self.writer.flush().unwrap();
    }

    /// The screen now (new output applied, queries answered).
    pub fn screen(&mut self) -> String {
        let new = {
            let out = self.out.lock().unwrap();
            let new = out[self.seen..].to_vec();
            self.seen = out.len();
            new
        };
        if !new.is_empty() {
            self.term.vt_write(&new);
            let replies: Vec<u8> = self
                .term
                .events()
                .filter_map(|e| match e {
                    ghostty_vt::Event::PtyWrite(r) => Some(r),
                    _ => None,
                })
                .flatten()
                .collect();
            if !replies.is_empty() {
                self.send(&replies);
            }
        }
        divider_core::vt::screen_text(&self.term).unwrap()
    }

    /// Waits (20 s) until the screen satisfies `done`; returns it.
    pub fn wait_for(&mut self, what: &str, done: impl Fn(&str) -> bool) -> String {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let s = self.screen();
            if done(&s) {
                return s;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {what}; screen:\n{s}"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn wait_text(&mut self, needle: &str) -> String {
        self.wait_for(needle, |s| s.contains(needle))
    }

    /// Waits (20 s) for the TUI to exit; whether it succeeded.
    pub fn wait_exit(&mut self) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let _ = self.screen();
            if let Some(status) = self.child.try_wait().unwrap() {
                return status.success();
            }
            assert!(std::time::Instant::now() < deadline, "the TUI did not exit");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Milliseconds from typing `c` until the screen shows `count` of it.
    pub fn echo_ms(&mut self, c: u8, count: usize) -> f64 {
        let started = std::time::Instant::now();
        self.send(&[c]);
        let ch = char::from(c);
        loop {
            if self.screen().matches(ch).count() >= count {
                return started.elapsed().as_secs_f64() * 1000.0;
            }
            assert!(started.elapsed() < Duration::from_secs(10), "no echo");
            std::thread::sleep(Duration::from_micros(200));
        }
    }
}

/// (median, p95) of samples.
pub fn median_p95(mut v: Vec<f64>) -> (f64, f64) {
    v.sort_by(f64::total_cmp);
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    (at(0.5), at(0.95))
}

/// CPU time (user + system) of a process, from `/proc/<pid>/stat`.
pub fn cpu_time(pid: u32) -> Duration {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let after = &stat[stat.rfind(')').unwrap() + 2..];
    let f: Vec<u64> = after
        .split(' ')
        .skip(11)
        .take(2)
        .map(|x| x.parse().unwrap())
        .collect();
    // Clock ticks are 100 per second on Linux.
    Duration::from_millis((f[0] + f[1]) * 10)
}

/// Spec 009: a second build for `--host-binaries`: this binary with `tag`
/// appended, so its sha256 (and instance) differs. Returns the directory.
pub fn second_build(base: &std::path::Path, tag: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = base.join(format!("hosts-{tag}"));
    let platform = dir.join(format!("linux-{}", std::env::consts::ARCH));
    let exe = platform.join("divider");
    if !exe.exists() {
        std::fs::create_dir_all(&platform).unwrap();
        let mut bytes = std::fs::read(env!("CARGO_BIN_EXE_divider")).unwrap();
        bytes.extend_from_slice(format!("\ndivider-test-build {tag}\n").as_bytes());
        let tmp = platform.join("divider.tmp");
        std::fs::write(&tmp, bytes).unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(&tmp, &exe).unwrap();
    }
    dir
}

/// Pids whose parent is `pid`, sorted. A daemon's own `git` children
/// (spec 017 resolves each session's working tree at its first status, and
/// again after a handover) come and go at any time: they are not programs.
pub fn children_of(pid: u32) -> Vec<u32> {
    let mut out: Vec<u32> = std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|p| {
            let stat = std::fs::read_to_string(p.path().join("stat")).ok()?;
            let after = &stat[stat.rfind(')')? + 2..];
            let ppid: u32 = after.split(' ').nth(1)?.parse().ok()?;
            let child: u32 = p.file_name().to_str()?.parse().ok()?;
            (ppid == pid && !exe_of(child).ends_with("/git")).then_some(child)
        })
        .collect();
    out.sort();
    out
}

/// The executable a process runs.
pub fn exe_of(pid: u32) -> String {
    std::fs::read_link(format!("/proc/{pid}/exe"))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The number after the last `marker` in a daemon log.
pub fn log_number(log: &str, marker: &str) -> u64 {
    let at = log
        .rfind(marker)
        .unwrap_or_else(|| panic!("{marker:?} in log:\n{log}"));
    log[at + marker.len()..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>()
        .parse()
        .unwrap()
}

/// Waits (30 s) until `client` is connected to the daemon of `instance`.
pub async fn serving(client: &Client, instance: &str) {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        if client.info().instance == instance && client.list_sessions().await.is_ok() {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "client still on {}",
            client.info().instance
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}
