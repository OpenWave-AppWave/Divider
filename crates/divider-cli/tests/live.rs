//! Live runs with the owner's logged-in agents (spec 003 SC-001, SC-007):
//! `claude` and `omp` with tiny prompts, through a real daemon, once with no
//! client and once with a terminal-like client attached. They use the real
//! HOME (credentials), so they are ignored and need `DIVIDER_LIVE=1`:
//!
//! `DIVIDER_LIVE=1 cargo test -p divider-cli --test live -- --ignored --nocapture --test-threads=1`
//!
//! Each run writes the agent's status sequences, reduced from the recorded
//! stream, to `$TMPDIR/divider-live/<agent>.txt` (the format of
//! `crates/divider-core/src/status/testdata/`).
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use divider_client::{
    AgentState, AttachEvent, Attachment, Client, CreateParams, SessionStatus, StatusEvent,
    StatusFeed, StatusSource,
};
use divider_core::vt::new_terminal;
use ghostty_vt::Event;

const COLS: u16 = 120;
const ROWS: u16 = 36;

/// A client of the daemon endpoint `endpoint`.
async fn endpoint_client(endpoint: &Path) -> Client {
    let endpoint = endpoint.to_owned();
    Client::connect_with(move || {
        let endpoint = endpoint.clone();
        async move { divider_core::ipc::connect(&endpoint).await }
    })
    .await
    .unwrap()
}

fn live() -> bool {
    std::env::var_os("DIVIDER_LIVE").is_some_and(|v| v == "1")
}

struct Daemon {
    child: Child,
    socket: PathBuf,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_daemon(out: &Path) -> Daemon {
    let home = PathBuf::from(std::env::var("HOME").expect("HOME"));
    let paths = divider_core::paths::Paths::new(&home.join(".divider"), "0.0.1-dev");
    // A socket left by an earlier killed run must not count as ready.
    let _ = std::fs::remove_file(&paths.socket);
    let log = std::fs::File::create(out.join("daemon.log")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_divider"))
        .args(["daemon", "--foreground"])
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !paths.socket.exists() {
        assert!(Instant::now() < deadline, "daemon did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    Daemon {
        child,
        socket: paths.socket,
    }
}

fn sha256(path: &Path) -> Option<String> {
    let out = Command::new("sha256sum").arg(path).output().ok()?;
    out.status.success().then(|| {
        String::from_utf8_lossy(&out.stdout)
            .split(' ')
            .next()
            .unwrap_or("")
            .to_owned()
    })
}

type Record = std::sync::Arc<std::sync::Mutex<Vec<u8>>>;

/// A client that behaves like a terminal: it feeds the output to an
/// emulator, sends the emulator's replies (DA1, cursor reports…) back, and
/// types what arrives on `keys`.
async fn terminal(
    mut att: Attachment,
    record: Record,
    mut keys: tokio::sync::mpsc::UnboundedReceiver<Vec<u8>>,
) {
    let mut term = new_terminal(COLS, ROWS).unwrap();
    loop {
        let ev = tokio::select! {
            ev = att.next() => ev,
            Some(k) = keys.recv() => {
                att.send_input(&k);
                continue;
            }
        };
        let bytes = match ev {
            Some(AttachEvent::Output { bytes, .. }) => {
                // The recording is the program's output, not snapshots.
                record.lock().unwrap().extend_from_slice(&bytes);
                bytes
            }
            Some(AttachEvent::Snapshot { bytes, .. }) => {
                term = new_terminal(COLS, ROWS).unwrap();
                bytes
            }
            Some(AttachEvent::Detached) | None => return,
            Some(_) => continue,
        };
        term.vt_write(&bytes);
        for e in term.events() {
            if let Event::PtyWrite(reply) = e {
                att.send_input(&reply);
            }
        }
    }
}

struct Run {
    client: Client,
    session: String,
    feed: StatusFeed,
    /// Keys for the attached terminal (None: no client attached).
    keys: Option<tokio::sync::mpsc::UnboundedSender<Vec<u8>>>,
    /// Every status change of the session, in order.
    seen: Vec<SessionStatus>,
    record: Record,
    /// The terminal thread (its emulator is not `Send`); ends on detach.
    att: Option<std::thread::JoinHandle<()>>,
}

impl Run {
    async fn start(
        client: &Client,
        name: &str,
        command: &[&str],
        cwd: &Path,
        attached: bool,
    ) -> Run {
        let feed = client.subscribe_status().await.unwrap();
        let info = client
            .create_session(CreateParams {
                name: Some(name.into()),
                command: command.iter().map(|s| s.to_string()).collect(),
                cwd: Some(cwd.to_string_lossy().into()),
                cols: COLS,
                rows: ROWS,
            })
            .await
            .unwrap();
        let record = Record::default();
        let (mut keys, mut att) = (None, None);
        if attached {
            let a = client
                .attach(&info.id.to_string(), COLS, ROWS)
                .await
                .unwrap();
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            keys = Some(tx);
            let rec = Record::clone(&record);
            att = Some(std::thread::spawn(move || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(terminal(a, rec, rx));
            }));
        }
        Run {
            client: client.clone(),
            session: info.id.to_string(),
            feed,
            keys,
            seen: Vec::new(),
            record,
            att,
        }
    }

    /// Types `text`; without a client, through a short-lived attachment.
    async fn send(&self, text: &str) {
        let brief = match &self.keys {
            Some(_) => None,
            None => Some(self.client.attach(&self.session, COLS, ROWS).await.unwrap()),
        };
        // Escape sequences go in one write (a lone ESC is the Esc key).
        let keys: Vec<Vec<u8>> = if text.starts_with('\x1b') {
            vec![text.as_bytes().to_vec()]
        } else {
            text.bytes().map(|b| vec![b]).collect()
        };
        for k in keys {
            match (&self.keys, &brief) {
                (Some(tx), _) => tx.send(k).unwrap(),
                (None, Some(a)) => a.send_input(&k),
                (None, None) => unreachable!(),
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    /// The session's screen as text (diagnostics).
    async fn screen(&self) -> String {
        let Ok(mut a) = self.client.attach(&self.session, COLS, ROWS).await else {
            return "(session gone)".into();
        };
        let mut term = new_terminal(COLS, ROWS).unwrap();
        if let Ok(Some(AttachEvent::Snapshot { bytes, .. })) =
            tokio::time::timeout(Duration::from_secs(5), a.next()).await
        {
            term.vt_write(&bytes);
        }
        divider_core::vt::screen_text(&term).unwrap_or_default()
    }

    /// Waits for a status matching `want`; returns it (None on timeout).
    async fn wait(
        &mut self,
        secs: u64,
        want: impl Fn(&SessionStatus) -> bool,
    ) -> Option<SessionStatus> {
        let id: u64 = self.session.parse().unwrap();
        let until = tokio::time::Instant::now() + Duration::from_secs(secs);
        if let Some(last) = self.seen.last()
            && want(last)
        {
            return Some(last.clone());
        }
        while let Ok(Some(ev)) = tokio::time::timeout_at(until, self.feed.next()).await {
            let status = match ev {
                StatusEvent::Snapshot(all) => {
                    all.into_iter().find(|(s, _)| *s == id).map(|(_, s)| s)
                }
                StatusEvent::Changed { session, status } if session == id => Some(status),
                _ => None,
            };
            if let Some(s) = status {
                println!(
                    "  status: {:?} {:?} {:?} {:?} turn {}",
                    s.state, s.kind, s.source, s.message, s.turn
                );
                self.seen.push(s.clone());
                if want(&s) {
                    return Some(s);
                }
            }
        }
        None
    }

    fn states(&self) -> Vec<AgentState> {
        let mut v: Vec<AgentState> = self
            .seen
            .iter()
            .map(|s| s.state)
            .filter(|s| *s != AgentState::Unknown)
            .collect();
        v.dedup();
        v
    }
}

/// The status sequences of a recorded stream, one per line, escaped.
fn reduce(stream: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(at) = stream[i..].iter().position(|&b| b == 0x1b) {
        let s = i + at;
        let rest = &stream[s..];
        if rest.starts_with(b"\x1bc") {
            out.push("\\ec".to_owned());
            i = s + 2;
            continue;
        }
        if rest.starts_with(b"\x1b]7501;") || rest.starts_with(b"\x1b]133;") {
            let end = rest
                .windows(2)
                .position(|w| w[0] == 0x07 || w == b"\x1b\\")
                .map(|p| if rest[p] == 0x07 { p + 1 } else { p + 2 });
            if let Some(end) = end {
                out.push(
                    rest[..end]
                        .iter()
                        .map(|&b| match b {
                            0x1b => "\\e".to_owned(),
                            0x07 => "\\a".to_owned(),
                            b'\\' => "\\\\".to_owned(),
                            b => (b as char).to_string(),
                        })
                        .collect(),
                );
                i = s + end;
                continue;
            }
        }
        i = s + 1;
    }
    out
}

fn write_recording(dir: &Path, agent: &str, header: &str, states: &[AgentState], stream: &[u8]) {
    let lines = reduce(stream);
    let expect: Vec<&str> = states.iter().map(|s| s.as_str()).collect();
    let text = format!(
        "{header}\n# expect: {}\n{}\n",
        expect.join(" "),
        lines.join("\n")
    );
    std::fs::write(dir.join(format!("{agent}.txt")), text).unwrap();
}

fn out_dir() -> PathBuf {
    let dir = std::env::temp_dir().join("divider-live");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: DIVIDER_LIVE=1, uses the owner's claude account"]
async fn live_claude() {
    if !live() {
        return;
    }
    let out = out_dir();
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let settings = home.join(".claude/settings.json");
    let before = sha256(&settings);
    let daemon = start_daemon(&out);
    let client = endpoint_client(&daemon.socket).await;
    let modes: &[bool] = match std::env::var("DIVIDER_LIVE_MODE").as_deref() {
        Ok("attached") => &[true],
        Ok("no-client") => &[false],
        _ => &[false, true],
    };
    for &attached in modes {
        let mode = if attached { "attached" } else { "no-client" };
        println!("claude, {mode}");
        let cwd = out.join(format!("claude-{mode}"));
        let _ = std::fs::remove_dir_all(&cwd);
        std::fs::create_dir_all(&cwd).unwrap();
        // `--permission-mode default`: the tool call asks first (blocked),
        // whatever mode the owner's settings choose.
        let command = ["claude", "--permission-mode", "default"];
        let mut run =
            Run::start(&client, &format!("claude-{mode}"), &command, &cwd, attached).await;
        // Program status from the start: the daemon answered the probe first.
        // A new folder may first ask for trust (blocked).
        let first = run
            .wait(60, |s| {
                matches!(s.state, AgentState::Blocked | AgentState::Idle)
            })
            .await;
        assert!(
            first.is_some(),
            "{mode}: no program status: the probe was not answered first?"
        );
        let first = first.unwrap();
        assert_eq!(first.source, Some(StatusSource::Program));
        if first.state == AgentState::Blocked {
            // The dialog starts on "No, exit": move down to "Yes", confirm.
            tokio::time::sleep(Duration::from_millis(800)).await;
            run.send("\x1b[B").await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            run.send("\r").await;
            // Claude Code restarts its UI once trusted and reports idle.
            run.wait(60, |s| s.state == AgentState::Idle).await;
        }
        tokio::time::sleep(Duration::from_secs(3)).await;
        run.send(
            "Run the shell command touch divider-live.txt and then reply with only the word ok.",
        )
        .await;
        if std::env::var_os("DIVIDER_LIVE_DEBUG").is_some() {
            println!("{}", run.screen().await);
        }
        run.send("\r").await;
        let working = run.wait(60, |s| s.state == AgentState::Working).await;
        if working.is_none() {
            println!("{}", run.screen().await);
            let rec = run.record.lock().unwrap().clone();
            let tail = &rec[rec.len().saturating_sub(3000)..];
            println!("{}", String::from_utf8_lossy(tail).escape_debug());
        }
        assert!(working.is_some(), "{mode}: never working");
        let blocked = run
            .wait(120, |s| {
                s.state == AgentState::Blocked || s.state == AgentState::Done
            })
            .await
            .expect("blocked or done");
        if blocked.state == AgentState::Blocked {
            assert_eq!(blocked.kind, Some(divider_client::BlockedKind::Permission));
            tokio::time::sleep(Duration::from_millis(500)).await;
            run.send("\r").await;
            run.wait(120, |s| s.state == AgentState::Done)
                .await
                .expect("done");
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        let detail = client.session_status(&run.session).await.unwrap();
        println!("  records: {:?}", detail.records);
        assert!(
            detail
                .records
                .iter()
                .any(|r| r.source == StatusSource::Hook),
            "{mode}: the session-only hooks reported"
        );
        assert!(
            cwd.join("divider-live.txt").exists(),
            "{mode}: the tool ran"
        );
        println!("  transitions: {:?}", run.states());
        if attached {
            let stream = run.record.lock().unwrap().clone();
            assert!(
                !stream.windows(6).any(|w| w == b"7501;?"),
                "the client never saw the probe"
            );
            write_recording(
                &out,
                "claude",
                "# Claude Code 2.1.332, recorded live through dividerd on 2026-11-30 (spec 003\n\
                 # live run, client attached), reduced to its status sequences in order (no\n\
                 # screen text, no account details). Format as in codex.txt.",
                &run.states(),
                &stream,
            );
        }
        client.kill_session(&run.session).await.unwrap();
        let _ = run.att.take().map(std::thread::JoinHandle::join);
    }
    assert_eq!(
        sha256(&settings),
        before,
        "~/.claude/settings.json is byte-identical"
    );
    drop(daemon);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "live: DIVIDER_LIVE=1, uses the owner's omp account"]
async fn live_omp() {
    if !live() {
        return;
    }
    let out = out_dir();
    let daemon = start_daemon(&out);
    let client = endpoint_client(&daemon.socket).await;
    for attached in [false, true] {
        let mode = if attached { "attached" } else { "no-client" };
        println!("omp, {mode}");
        let cwd = out.join(format!("omp-{mode}"));
        let _ = std::fs::remove_dir_all(&cwd);
        std::fs::create_dir_all(&cwd).unwrap();
        let mut run = Run::start(&client, &format!("omp-{mode}"), &["omp"], &cwd, attached).await;
        let idle = run.wait(60, |s| s.state == AgentState::Idle).await;
        assert!(idle.is_some(), "{mode}: omp reported nothing");
        tokio::time::sleep(Duration::from_secs(2)).await;
        run.send(
            "Run the shell command touch divider-live.txt and then reply with only the word ok.",
        )
        .await;
        run.send("\r").await;
        run.wait(60, |s| s.state == AgentState::Working)
            .await
            .expect("working");
        let end = run
            .wait(180, |s| {
                matches!(
                    s.state,
                    AgentState::Done | AgentState::Idle | AgentState::Blocked
                )
            })
            .await
            .expect("finished");
        if end.state == AgentState::Blocked {
            tokio::time::sleep(Duration::from_millis(500)).await;
            run.send("\r").await;
            run.wait(180, |s| {
                matches!(s.state, AgentState::Done | AgentState::Idle)
            })
            .await
            .expect("finished");
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        println!("  transitions: {:?}", run.states());
        assert!(run.seen.iter().any(|s| s.agent.is_some()), "agent named");
        if attached {
            let stream = run.record.lock().unwrap().clone();
            write_recording(
                &out,
                "omp",
                "# omp 19.3.0, recorded live through dividerd on 2026-11-30 (spec 003 live run,\n\
                 # client attached), reduced to its status sequences in order (no screen text).\n\
                 # Format as in codex.txt.",
                &run.states(),
                &stream,
            );
        }
        client.kill_session(&run.session).await.unwrap();
        let _ = run.att.take().map(std::thread::JoinHandle::join);
    }
    drop(daemon);
}
