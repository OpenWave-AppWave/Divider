//! Session-level status tests (spec 003): the probe answer, recorded agent
//! streams, environment, lifetimes, hooks and screen inference, all through
//! real PTY sessions.

use std::path::PathBuf;

use divider_proto::rpc::{AgentState, StatusSource};
use tokio::sync::mpsc::UnboundedReceiver;

use super::*;
use crate::paths::Paths;
use crate::status::hooks;
use crate::status::scan::PROBE_ANSWER;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("divider-st-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Written by `cp`, never through a descriptor of this process: a child
/// forked by a parallel test would inherit it and exec would fail with
/// "Text file busy" (ETXTBSY).
fn script(dir: &std::path::Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    let source = dir.join(format!("{name}.src"));
    std::fs::write(&source, format!("#!/bin/sh\n{body}\n")).unwrap();
    let copied = std::process::Command::new("cp")
        .arg(&source)
        .arg(&path)
        .status()
        .unwrap();
    assert!(copied.success());
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// A recorded stream: (expected states, chunks).
fn recording(text: &str) -> (Vec<AgentState>, Vec<Vec<u8>>) {
    let mut expect = Vec::new();
    let mut chunks = Vec::new();
    for line in text.lines() {
        if let Some(states) = line.strip_prefix("# expect:") {
            expect = states
                .split_whitespace()
                .map(|s| serde_json::from_value(serde_json::json!(s)).expect("state"))
                .collect();
        } else if !line.starts_with('#') && !line.is_empty() {
            chunks.push(unescape(line));
        }
    }
    (expect, chunks)
}

fn unescape(line: &str) -> Vec<u8> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 1 < b.len() {
            i += 1;
            match b[i] {
                b'e' => out.push(0x1b),
                b'a' => out.push(0x07),
                b'r' => out.push(b'\r'),
                b'n' => out.push(b'\n'),
                b'\\' => out.push(b'\\'),
                b'x' => {
                    let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap();
                    out.push(u8::from_str_radix(hex, 16).unwrap());
                    i += 2;
                }
                other => panic!("unknown escape \\{}", other as char),
            }
        } else {
            out.push(b[i]);
        }
        i += 1;
    }
    out
}

/// Status changes published for `session`, consecutive duplicates removed.
fn states(
    rx: &mut UnboundedReceiver<(Priority, Vec<u8>)>,
    session: u64,
    seen: &mut Vec<Value>,
) -> Vec<AgentState> {
    while let Ok((_, bytes)) = rx.try_recv() {
        let Frame::Control(json) = Frame::decode(&bytes).unwrap().unwrap().0 else {
            continue;
        };
        if let Message::Notification { method, params } = Message::decode(&json).unwrap()
            && method == "status.changed"
            && params["session"] == session
        {
            seen.push(params["status"].clone());
        }
    }
    let mut out: Vec<AgentState> = seen
        .iter()
        .map(|s| serde_json::from_value(s["state"].clone()).unwrap())
        .filter(|s| *s != AgentState::Unknown)
        .collect();
    out.dedup();
    out
}

fn subscribed(id: u64, command: &[&str]) -> (Session, UnboundedReceiver<(Priority, Vec<u8>)>) {
    let hub = Arc::new(Hub::default());
    let (out, rx) = unbounded_channel();
    hub.subscribe(1, &out, None);
    std::mem::forget(out);
    (spawn_with(id, command, Vec::new(), hub), rx)
}

#[test]
fn recorded_agent_streams_give_the_expected_transitions() {
    for (name, text) in [
        ("codex", include_str!("../../status/testdata/codex.txt")),
        ("pi", include_str!("../../status/testdata/pi.txt")),
        (
            "opencode",
            include_str!("../../status/testdata/opencode.txt"),
        ),
        ("claude", include_str!("../../status/testdata/claude.txt")),
        ("omp", include_str!("../../status/testdata/omp.txt")),
    ] {
        let (expect, chunks) = recording(text);
        assert!(!expect.is_empty(), "{name}: no expectation");
        let (s, mut rx) = subscribed(20, &["sh", "-c", "stty raw -echo; exec cat"]);
        std::thread::sleep(Duration::from_millis(300));
        // With a client attached half of the time: status does not depend on it.
        let _client = (name.len() % 2 == 0).then(|| Client::attach(&s, 1, (COLS, ROWS), None));
        let mut seen = Vec::new();
        for c in chunks {
            s.send(Cmd::Input { sub: 99, data: c });
            std::thread::sleep(Duration::from_millis(120));
        }
        wait_until(name, || states(&mut rx, 20, &mut seen) == expect);
        let last = s.info().status;
        assert!(
            last.source == Some(StatusSource::Program),
            "{name}: {last:?}"
        );
        assert!(last.agent.is_some(), "{name}: agent named by its reports");
        s.send(Cmd::Kill);
    }
}

/// What the program read from its terminal, captured to a file.
fn probe_session(id: u64, program: &str) -> (Session, PathBuf) {
    let dir = temp_dir(&format!("probe{id}"));
    let got = dir.join("stdin");
    let cmd = format!("stty raw -echo; {program}; exec cat > {}", got.display());
    (spawn(id, &["sh", "-c", &cmd]), got)
}

const PROBE: &str = r"printf '\033]7501;?\007\033[c'";

#[test]
fn the_probe_is_answered_once_before_da1_without_clients() {
    for (id, program) in [
        (21, PROBE.to_owned()),
        // Split across writes (and so across PTY reads).
        (
            22,
            r"printf '\033]75'; sleep 0.005; printf '01;?\007\033[c'".to_owned(),
        ),
    ] {
        let (s, got) = probe_session(id, &program);
        wait_until("both answers", || {
            std::fs::read(&got).is_ok_and(|b| b.len() > PROBE_ANSWER.len() + 4)
        });
        std::thread::sleep(Duration::from_millis(200));
        let stdin = std::fs::read(&got).unwrap();
        assert!(
            stdin.starts_with(PROBE_ANSWER),
            "{}",
            String::from_utf8_lossy(&stdin).escape_debug()
        );
        let rest = &stdin[PROBE_ANSWER.len()..];
        assert!(
            rest.starts_with(b"\x1b[?") && rest.ends_with(b"c"),
            "then DA1: {rest:?}"
        );
        assert_eq!(stdin.windows(4).filter(|w| w == b"7501").count(), 1);
        // The probe is not part of the output stream: only `ESC [ c` is.
        assert_eq!(s.info().seq, 3);
        s.send(Cmd::Kill);
    }
}

#[test]
fn the_probe_is_answered_once_with_clients_attached() {
    // The program waits for two attached clients before probing.
    let dir = temp_dir("probe-clients");
    let go = dir.join("go");
    let program = format!(
        "while [ ! -e {} ]; do sleep 0.05; done; {PROBE}",
        go.display()
    );
    let (s, got) = probe_session(23, &program);
    let mut a = Client::attach(&s, 1, (COLS, ROWS), None);
    let mut b = Client::attach(&s, 2, (COLS, ROWS), None);
    wait_until("both attached", || s.info().attached == 2);
    std::fs::write(&go, b"").unwrap();
    // Both act like real terminals: they answer DA1 and would answer the probe.
    let mut answered = [false, false];
    wait_until("both terminals answered DA1", || {
        for (i, c) in [&mut a, &mut b].into_iter().enumerate() {
            c.drain();
            if !answered[i] && c.raw.windows(3).any(|w| w == b"\x1b[c") {
                s.send(Cmd::Input {
                    sub: c.sub,
                    data: b"\x1b[?62;22c".to_vec(),
                });
                answered[i] = true;
            }
            assert!(
                !c.raw.windows(6).any(|w| w == b"7501;?"),
                "a client saw the probe"
            );
        }
        answered == [true, true]
    });
    wait_until("the program read", || {
        std::fs::read(&got).is_ok_and(|b| b.ends_with(b"c") && b.len() > PROBE_ANSWER.len())
    });
    std::thread::sleep(Duration::from_millis(200));
    let stdin = std::fs::read(&got).unwrap();
    assert_eq!(
        stdin,
        [PROBE_ANSWER, b"\x1b[?62;22c"].concat(),
        "one probe answer, then one DA1"
    );
    s.send(Cmd::Kill);
}

#[test]
fn sessions_get_a_modern_terminal_environment() {
    let s = spawn_with(
        24,
        &[
            "sh",
            "-c",
            "echo \"T=$TERM C=$COLORTERM P=$TERM_PROGRAM V=$TERM_PROGRAM_VERSION S=$DIVIDER_SESSION X=$DIVIDER_SOCKET\"",
        ],
        vec![("DIVIDER_SOCKET".into(), "/r/d.sock".into())],
        Arc::new(Hub::default()),
    );
    wait_until("exit", || s.info().state == SessionState::Exited);
    let mut c = Client::attach(&s, 1, (COLS, ROWS), None);
    wait_until("snapshot", || {
        c.drain();
        c.next.is_some()
    });
    let want = format!(
        "T=xterm-256color C=truecolor P=ghostty V={} S=24 X=/r/d.sock",
        ghostty_vt::build_info::pinned_version()
    );
    assert!(c.text().contains(&want), "{}", c.text());
    s.send(Cmd::Kill);
}

#[test]
fn an_agent_killed_mid_turn_leaves_no_working_state() {
    let (s, mut rx) = subscribed(
        25,
        &[
            "sh",
            "-c",
            r"printf '\033]7501;state=working:app=x\007'; sleep 0.3; kill -9 $$",
        ],
    );
    let mut seen = Vec::new();
    wait_until("exit", || s.info().state == SessionState::Exited);
    wait_until("working then cleared", || {
        states(&mut rx, 25, &mut seen) == [AgentState::Working]
            && s.info().status.state == AgentState::Unknown
    });
    assert_eq!(s.info().exit_code, Some(1), "killed by a signal");
    assert_eq!(s.info().status.turn, 1);
    s.send(Cmd::Kill);
}

#[test]
fn a_foreground_agent_that_exits_clears_working_and_a_prompt_clears_too() {
    let dir = temp_dir("fg");
    // `claude` here is a stand-in that reports working and stays in the
    // foreground until the test has seen it (a gate file), then exits. A
    // fixed sleep raced the 1 s foreground check under parallel test load.
    let gate = dir.join("gate");
    let agent = script(
        &dir,
        "claude",
        &format!(
            r"printf '\033]7501;state=working\007'; i=0; while [ ! -e '{}' ] && [ $i -lt 600 ]; do sleep 0.05; i=$((i+1)); done",
            gate.display()
        ),
    );
    let cmd = format!("set -m; {}; printf 'back\\n'; sleep 30", agent.display());
    let (s, _rx) = subscribed(26, &["sh", "-c", &cmd]);
    wait_until("working from the agent", || {
        let st = s.info().status;
        st.state == AgentState::Working && st.agent.as_deref() == Some("claude")
    });
    std::fs::write(&gate, b"").unwrap();
    wait_until("cleared when the agent left the foreground", || {
        let st = s.info().status;
        st.state == AgentState::Unknown && st.agent.is_none()
    });
    s.send(Cmd::Kill);
    // OSC 133 A (a new prompt) drops working, keeps done.
    let (s, _rx) = subscribed(
        27,
        &[
            "sh",
            "-c",
            r"printf '\033]7501;state=done:id=a\007\033]7501;state=working:id=b\007'; sleep 0.3; printf '\033]133;A\007'; sleep 30",
        ],
    );
    wait_until("prompt", || s.info().status.state == AgentState::Done);
    s.send(Cmd::Kill);
}

#[test]
fn claude_gets_session_only_hooks_from_path_bash_and_argv() {
    let root = temp_dir("hooks");
    let paths = Paths::new(&root.join(".divider"), "0.0.1-test");
    paths.create().unwrap();
    let divider = script(&root, "divider", "exit 0");
    let files = hooks::install(&paths, &divider).unwrap();
    let settings: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&files.settings).unwrap()).unwrap();
    assert!(
        settings["hooks"]["Stop"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .ends_with("divider' hook claude")
    );
    let fake = root.join("fake");
    std::fs::create_dir_all(&fake).unwrap();
    let real = script(&fake, "claude", r#"echo "ARGS:$*""#);
    let system_path = std::env::var("PATH").unwrap();
    let settings_arg = format!(
        "ARGS:--settings {} --plugin-dir {}",
        files.settings.display(),
        files.plugin.display()
    );
    let cases: [(&[&str], bool, String); 5] = [
        // Typed in a shell: the wrapper is first on PATH.
        (
            &["sh", "-c", "claude hello"],
            true,
            format!("{settings_arg} hello"),
        ),
        // bash startup put another claude first: the exported function wins.
        (
            &[
                "bash",
                "-c",
                &format!("PATH={}:$PATH; claude hi", fake.display()),
            ],
            true,
            format!("{settings_arg} hi"),
        ),
        // The session program itself, by path.
        (
            &[real.to_str().unwrap(), "x"],
            true,
            format!("{settings_arg} x"),
        ),
        // Without a terminal (an agent's tool running claude -p): untouched.
        (
            &["sh", "-c", "claude -p q </dev/null | cat"],
            true,
            "ARGS:-p q".into(),
        ),
        // Disabled: exactly the given command line.
        (&["sh", "-c", "claude hi"], false, "ARGS:hi".into()),
    ];
    for (i, (command, enabled, want)) in cases.into_iter().enumerate() {
        let argv: Vec<String> = command.iter().map(|s| s.to_string()).collect();
        let (mut env, exec) = hooks::session_setup(Some(&files), enabled, true, &argv);
        let path = format!("{}:{system_path}", fake.display());
        match env.iter_mut().find(|(k, _)| k == "PATH") {
            Some((_, v)) => *v = format!("{}:{path}", files.bin_dir.display()),
            None => env.push(("PATH".into(), path)),
        }
        let id = 30 + i as u64;
        let hub = Arc::new(Hub::default());
        hub.add(id);
        let s = Session::spawn(
            Spawn {
                id,
                name: id.to_string(),
                command: argv,
                cwd: None,
                cols: COLS,
                rows: ROWS,
                env,
                exec,
                helper: None,
                ended: None,
                keys: Vec::new(),
                history: None,
            },
            hub,
        )
        .unwrap();
        wait_until("exit", || s.info().state == SessionState::Exited);
        // Wide enough that the argument line (long temp paths) does not wrap.
        let mut c = Client::attach(&s, 1, (500, ROWS), None);
        wait_until("snapshot", || {
            c.drain();
            c.next.is_some()
        });
        let text = c.text();
        assert!(text.contains(&want), "case {i}: want {want:?} in {text}");
        assert_eq!(
            s.info().command,
            command,
            "the listing shows what was asked"
        );
        s.send(Cmd::Kill);
    }
}

#[test]
fn hook_events_report_through_the_owner() {
    let (s, mut rx) = subscribed(40, &["sh", "-c", "sleep 30"]);
    let report = |state, kind| {
        s.send(Cmd::Hook(
            divider_proto::rpc::ReportParams {
                session: "40".into(),
                state,
                kind,
                message: Some("Permission to use Bash".into()),
                agent: Some("claude".into()),
            },
            None,
        ));
        std::thread::sleep(Duration::from_millis(80));
    };
    use divider_proto::rpc::{BlockedKind, ReportState};
    report(ReportState::Working, None);
    report(ReportState::Blocked, Some(BlockedKind::Permission));
    report(ReportState::Working, None);
    report(ReportState::Done, None);
    let mut seen = Vec::new();
    wait_until("hook transitions", || {
        states(&mut rx, 40, &mut seen)
            == [
                AgentState::Working,
                AgentState::Blocked,
                AgentState::Working,
                AgentState::Done,
            ]
    });
    let last = s.info().status;
    assert_eq!(
        (last.source, last.agent.as_deref(), last.turn),
        (Some(StatusSource::Hook), Some("claude"), 1)
    );
    s.send(Cmd::Kill);
}

#[test]
fn screen_rules_infer_status_until_the_agent_reports() {
    let dir = temp_dir("infer");
    let gemini = script(
        &dir,
        "gemini",
        r"printf '⠋ Counting electrons (esc to cancel, 1s)\r\n'; sleep 0.8
printf '\033[2J\033[H│ Allow execution of: ls?\r\n│ ● 1. Yes, allow once\r\n'; sleep 0.8
printf '\033[2J\033[H\033]7501;state=idle:app=gemini\007> '; sleep 0.8
printf '\033[2J\033[H(esc to cancel)'; sleep 30",
    );
    let (s, mut rx) = subscribed(41, &[gemini.to_str().unwrap()]);
    let mut seen = Vec::new();
    wait_until("inferred, then reported", || {
        states(&mut rx, 41, &mut seen)
            == [AgentState::Working, AgentState::Blocked, AgentState::Idle]
    });
    let sources: Vec<_> = seen.iter().map(|s| s["source"].clone()).collect();
    assert!(sources.contains(&serde_json::json!("screen")));
    // After the report, the "esc to cancel" screen is not inferred.
    std::thread::sleep(Duration::from_millis(1200));
    let st = s.info().status;
    assert_eq!(
        (st.state, st.source),
        (AgentState::Idle, Some(StatusSource::Program))
    );
    s.send(Cmd::Kill);
}

#[test]
fn done_is_seen_by_a_focused_attachment() {
    let (s, _rx) = subscribed(
        42,
        &["sh", "-c", r"printf '\033]7501;state=done\007'; sleep 30"],
    );
    wait_until("done", || s.info().status.state == AgentState::Done);
    let _bg = Client::attach(&s, 1, (COLS, ROWS), None);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        s.info().status.state,
        AgentState::Done,
        "a background attachment does not count"
    );
    s.send(Cmd::Focus {
        sub: 1,
        focused: true,
    });
    wait_until("seen", || {
        let st = s.info().status;
        st.state == AgentState::Idle && st.seen
    });
    s.send(Cmd::Kill);
}

#[test]
fn status_get_returns_summary_and_records() {
    let s = spawn(
        43,
        &[
            "sh",
            "-c",
            r"printf '\033]7501;state=working:id=build:app=cargo:progress=40\007'; sleep 30",
        ],
    );
    wait_until("working", || s.info().status.state == AgentState::Working);
    let (out, mut rx) = unbounded_channel();
    s.send(Cmd::StatusGet { request_id: 7, out });
    let deadline = Instant::now() + Duration::from_secs(10);
    let detail = loop {
        if let Ok((_, bytes)) = rx.try_recv() {
            let Frame::Control(json) = Frame::decode(&bytes).unwrap().unwrap().0 else {
                panic!("control")
            };
            let Message::Response {
                id: 7,
                result: Ok(v),
            } = Message::decode(&json).unwrap()
            else {
                panic!("response")
            };
            break v;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(detail["session"], 43);
    assert_eq!(detail["status"]["progress"], 40);
    assert_eq!(detail["records"][0]["id"], "build");
    assert_eq!(detail["records"][0]["app"], "cargo");
    s.send(Cmd::Kill);
}

/// SC-006: the scanner next to the emulator on the same bytes. A
/// measurement: run in release mode (`cargo test --release -p divider-core
/// scanner_is_cheap -- --ignored --nocapture`); debug builds leave only the
/// scanner unoptimised. Chunks are copied before timing (the PTY reader
/// allocates each one in the daemon too); best of five runs each.
#[test]
#[ignore = "measurement: run with --release"]
fn scanner_is_cheap_next_to_the_emulator() {
    let mut data = Vec::new();
    for (i, kind) in Workload::ALL.into_iter().enumerate() {
        data.extend(crate::testkit::with_probes(
            &workload(kind, i as u64, 20_000, COLS, ROWS),
            1,
        ));
    }
    let best = |run: &mut dyn FnMut() -> Duration| (0..5).map(|_| run()).min().unwrap();
    let scan = best(&mut || {
        let mut chunks: Vec<Vec<u8>> = data.chunks(64 * 1024).map(<[u8]>::to_vec).collect();
        let mut scanner = crate::status::scan::Scanner::default();
        let mut events = Vec::new();
        let t = Instant::now();
        for c in &mut chunks {
            scanner.feed(c, true, &mut events);
            events.clear();
        }
        t.elapsed()
    });
    let emulate = best(&mut || {
        let mut term = new_terminal(COLS, ROWS).unwrap();
        let t = Instant::now();
        for chunk in data.chunks(64 * 1024) {
            term.vt_write(chunk);
        }
        t.elapsed()
    });
    let mb = data.len() as f64 / 1e6;
    println!(
        "{mb:.1} MB: scanner {:.0} MB/s, emulator {:.0} MB/s, scanner/emulator {:.1} %",
        mb / scan.as_secs_f64(),
        mb / emulate.as_secs_f64(),
        100.0 * scan.as_secs_f64() / emulate.as_secs_f64()
    );
    // SC-006: under 5 % of the emulator's time. Only meaningful optimised: a debug build leaves
    // the scanner unoptimised while the emulator is a prebuilt release library.
    if cfg!(debug_assertions) {
        return;
    }
    assert!(
        scan * 20 < emulate,
        "scanner {scan:?} vs emulator {emulate:?}"
    );
}
