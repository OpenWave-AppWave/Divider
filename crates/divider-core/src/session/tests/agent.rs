//! Session-level tests of spec 004 (send, keys, read, wait, reports) through
//! real PTY sessions. Fake agents announce themselves with OSC 7501
//! (`app=fake`) and record what they receive with `cat` on a raw terminal.

use std::path::{Path, PathBuf};

use divider_proto::rpc::{AgentState, RpcError, WaitReason, WaitResult, code};

use super::*;

const WORKING: &str = r"printf '\033]7501;state=working:app=fake\007'";
const IDLE: &str = r"printf '\033]7501;state=idle:app=fake\007'";
const DONE: &str = r"printf '\033]7501;state=done:app=fake\007'";
/// Records every byte typed into the session in `$1`.
const RECORD: &str = r#"stty raw -echo; exec cat > "$1""#;
const PASTE_ON: &str = r"printf '\033[?2004h'";

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let dir = std::env::temp_dir().join(format!("divider-agent-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `sh -c SCRIPT sh FILE`.
fn shell(id: u64, script: &str, file: &Path) -> Session {
    spawn(id, &["sh", "-c", script, "sh", file.to_str().unwrap()])
}

fn helper_shell(id: u64, script: &str, helper: Helper) -> Session {
    let hub = Arc::new(Hub::default());
    hub.add(id);
    Session::spawn(
        Spawn {
            id,
            name: format!("h{id}"),
            command: ["sh", "-c", script].iter().map(|s| s.to_string()).collect(),
            cwd: None,
            cols: COLS,
            rows: ROWS,
            env: Vec::new(),
            exec: None,
            helper: Some(helper),
            ended: None,
            keys: Vec::new(),
            history: None,
        },
        hub,
    )
    .expect("spawn")
}

type Answer = UnboundedReceiver<(Priority, Vec<u8>)>;

/// Sends a request command; the answer arrives on the returned channel.
fn request(s: &Session, make: impl FnOnce(Reply) -> Cmd) -> Answer {
    let (out, rx) = unbounded_channel();
    s.send(make(Reply { request_id: 1, out }));
    rx
}

fn try_answer(rx: &mut Answer) -> Option<Result<Value, RpcError>> {
    while let Ok((_, bytes)) = rx.try_recv() {
        if let Ok(Some((Frame::Control(json), _))) = Frame::decode(&bytes)
            && let Ok(Message::Response { result, .. }) = Message::decode(&json)
        {
            return Some(result);
        }
    }
    None
}

fn answer(rx: &mut Answer) -> Result<Value, RpcError> {
    let mut got = None;
    wait_until("an answer", || {
        got = try_answer(rx);
        got.is_some()
    });
    got.unwrap()
}

fn send(s: &Session, text: &str, force: bool, timeout: Duration) -> Answer {
    request(s, |reply| Cmd::Send {
        reply,
        text: text.into(),
        force,
        timeout,
    })
}

fn wait(s: &Session, until: WaitUntil, output: Option<&str>, timeout: Duration) -> Answer {
    request(s, |reply| Cmd::Wait {
        reply,
        until,
        output: output.map(str::to_owned),
        timeout,
    })
}

fn waited(rx: &mut Answer) -> WaitResult {
    serde_json::from_value(answer(rx).expect("wait result")).unwrap()
}

fn read(s: &Session, lines: Option<u32>) -> Value {
    answer(&mut request(s, |reply| Cmd::Read { reply, lines })).unwrap()
}

fn recorded(file: &Path) -> Vec<u8> {
    std::fs::read(file).unwrap_or_default()
}

fn wait_recorded(file: &Path, want: &[u8]) {
    wait_until(
        &format!("{:?} recorded", want.escape_ascii().to_string()),
        || recorded(file) == want,
    );
}

/// The session's status reached `state`.
fn wait_state(s: &Session, state: AgentState) {
    wait_until(&format!("{state:?}"), || s.info().status.state == state);
}

const SEC: Duration = Duration::from_secs(1);

#[test]
fn read_returns_screen_or_last_lines() {
    let s = spawn(
        401,
        &[
            "sh",
            "-c",
            "for i in $(seq 1 50); do echo line $i; done; sleep 60",
        ],
    );
    wait_until("output", || {
        read(&s, None)["text"].as_str().unwrap().contains("line 50")
    });
    let last = read(&s, Some(3));
    assert_eq!(last["text"], "line 48\nline 49\nline 50");
    assert_eq!(
        (last["lines"].as_u64(), last["incomplete"].as_bool()),
        (Some(3), Some(false))
    );
    assert_eq!(last["name"], "401");
    s.send(Cmd::Kill);
}

#[test]
fn wait_reasons_follow_status_exit_and_output() {
    // A program without status: waited on until it exits, with its code.
    let s = spawn(402, &["sh", "-c", "sleep 0.3; exit 3"]);
    let r = waited(&mut wait(&s, WaitUntil::Stop, None, 10 * SEC));
    assert_eq!((r.reason, r.exit_code), (WaitReason::Exited, Some(3)));

    // An agent: working → done returns `done` within a second (SC-002).
    let s = spawn(
        403,
        &[
            "sh",
            "-c",
            &format!("{WORKING}; sleep 0.6; {DONE}; sleep 60"),
        ],
    );
    wait_state(&s, AgentState::Working);
    let mut w = wait(&s, WaitUntil::Stop, None, 10 * SEC);
    std::thread::sleep(Duration::from_millis(100));
    assert!(try_answer(&mut w).is_none(), "still working");
    let r = waited(&mut w);
    let since = s.info().status.changed_ms;
    assert_eq!(
        (r.reason, r.state, r.turn),
        (WaitReason::Done, AgentState::Done, 1)
    );
    assert!(
        crate::now_ms() - since < 1000,
        "returned within 1 s of the change"
    );
    // Already done: returns at once.
    assert_eq!(
        waited(&mut wait(&s, WaitUntil::Stop, None, SEC)).reason,
        WaitReason::Done
    );
    // `exit` ignores status: times out.
    let r = waited(&mut wait(
        &s,
        WaitUntil::Exit,
        None,
        Duration::from_millis(200),
    ));
    assert_eq!(r.reason, WaitReason::Timeout);
    // Killed: pending waits are answered (with whatever status the signal left).
    let mut w = wait(&s, WaitUntil::Exit, None, 10 * SEC);
    s.send(Cmd::Kill);
    assert_eq!(waited(&mut w).reason, WaitReason::Exited);

    // Blocked and error.
    for (state, reason) in [
        ("blocked:kind=permission", WaitReason::Blocked),
        ("error", WaitReason::Error),
    ] {
        let s = spawn(
            404,
            &[
                "sh",
                "-c",
                &format!(
                    r"{WORKING}; sleep 0.3; printf '\033]7501;state={state}:app=fake\007'; sleep 60"
                ),
            ],
        );
        wait_state(&s, AgentState::Working);
        assert_eq!(
            waited(&mut wait(&s, WaitUntil::Stop, None, 10 * SEC)).reason,
            reason
        );
        s.send(Cmd::Kill);
    }

    // Output printed after the wait started, across chunks and escapes.
    let s = spawn(
        405,
        &[
            "sh",
            "-c",
            r"echo early-mark; sleep 0.6; printf '\033[1mla'; sleep 0.2; printf 'te-mark\033[0m\n'; sleep 60",
        ],
    );
    wait_until("early", || {
        read(&s, None)["text"]
            .as_str()
            .unwrap()
            .contains("early-mark")
    });
    let mut late = wait(&s, WaitUntil::Output, Some("late-mark"), 10 * SEC);
    let early = waited(&mut wait(
        &s,
        WaitUntil::Output,
        Some("early-mark"),
        Duration::from_millis(300),
    ));
    assert_eq!(
        early.reason,
        WaitReason::Timeout,
        "output before the wait does not count"
    );
    assert_eq!(waited(&mut late).reason, WaitReason::Output);
    s.send(Cmd::Kill);
}

#[test]
fn send_types_a_paste_then_enter() {
    let dir = Dir::new("paste");
    // Bracketed paste on: one paste, terminators neutralised, then Enter.
    let f = dir.file("bracketed");
    let s = shell(410, &format!("{PASTE_ON}; {RECORD}"), &f);
    let r = answer(&mut send(&s, "hello\x1b[201~\nworld", false, 10 * SEC)).unwrap();
    assert_eq!(
        (r["delivered"].as_bool(), r["bracketed"].as_bool()),
        (Some(true), Some(true))
    );
    wait_until("recorded", || recorded(&f).ends_with(b"\r"));
    let got = recorded(&f);
    assert!(
        got.starts_with(b"\x1b[200~hello") && got.ends_with(b"world\x1b[201~\r"),
        "{:?}",
        got.escape_ascii().to_string()
    );
    assert_eq!(got.windows(6).filter(|w| w == b"\x1b[201~").count(), 1);
    s.send(Cmd::Kill);
    // Plain: newlines become CR, then Enter.
    let f = dir.file("plain");
    let s = shell(411, RECORD, &f);
    answer(&mut send(&s, "a\nb", false, 10 * SEC)).unwrap();
    wait_recorded(&f, b"a\rb\r");
    s.send(Cmd::Kill);
    // A program that exited (the session stays listed): refused.
    let s = spawn(418, &["true"]);
    wait_until("exit", || s.info().state == SessionState::Exited);
    let e = answer(&mut send(&s, "x", false, SEC)).unwrap_err();
    assert_eq!(e.code, code::EXITED);
    s.send(Cmd::Kill);
}

#[test]
fn send_waits_for_the_owners_draft() {
    let dir = Dir::new("draft");
    let f = dir.file("typed");
    let s = shell(412, RECORD, &f);
    let mut owner = Client::attach(&s, 1, (COLS, ROWS), None);
    std::thread::sleep(Duration::from_millis(400));
    s.send(Cmd::Input {
        sub: 1,
        data: b"abc".to_vec(),
    });
    let mut sent = send(&s, "x", false, 10 * SEC);
    std::thread::sleep(Duration::from_millis(800));
    owner.drain();
    assert!(try_answer(&mut sent).is_none(), "held behind the draft");
    assert_eq!(recorded(&f), b"abc");
    s.send(Cmd::Input {
        sub: 1,
        data: b"\r".to_vec(),
    });
    answer(&mut sent).unwrap();
    wait_recorded(&f, b"abc\rx\r");
    // A draft that stays: refused after the limit.
    s.send(Cmd::Input {
        sub: 1,
        data: b"zz".to_vec(),
    });
    let e = answer(&mut send(&s, "y", false, Duration::from_millis(500))).unwrap_err();
    assert_eq!(e.code, code::DRAFT_PENDING);
    s.send(Cmd::Kill);
}

#[test]
fn send_refuses_blocked_unless_forced_and_waits_for_readiness() {
    let dir = Dir::new("blocked");
    let f = dir.file("typed");
    let s = shell(
        413,
        &format!(
            r"printf '\033]7501;state=blocked:kind=permission:msg=QWxsb3c/:app=fake\007'; {PASTE_ON}; {RECORD}"
        ),
        &f,
    );
    wait_state(&s, AgentState::Blocked);
    let e = answer(&mut send(&s, "no", false, 10 * SEC)).unwrap_err();
    assert_eq!(e.code, code::BLOCKED);
    assert!(e.message.contains("permission"), "{}", e.message);
    answer(&mut send(&s, "yes", true, 10 * SEC)).unwrap();
    wait_recorded(&f, b"\x1b[200~yes\x1b[201~\r");
    s.send(Cmd::Kill);
    // An agent that never shows an input box: not ready.
    let s = spawn(414, &["sh", "-c", &format!("{WORKING}; sleep 60")]);
    wait_state(&s, AgentState::Working);
    let e = answer(&mut send(&s, "x", false, Duration::from_millis(600))).unwrap_err();
    assert_eq!(e.code, code::NOT_READY);
    s.send(Cmd::Kill);
}

/// SC-003: a first task to agents with slow start-up arrives exactly once,
/// after they are ready (bracketed paste on).
#[test]
fn first_task_reaches_fifty_slow_agents_exactly_once() {
    let dir = Dir::new("fifty");
    let mut rng = Rng::new(3);
    let sessions: Vec<(Session, PathBuf)> = (0..50)
        .map(|i| {
            let delay = rng.below(1500) as f64 / 1000.0;
            let f = dir.file(&format!("a{i}"));
            let script = format!("{WORKING}; sleep {delay}; {RECORD_PASTE}");
            (shell(500 + i, &script, &f), f)
        })
        .collect();
    let mut answers: Vec<Answer> = sessions
        .iter()
        .map(|(s, _)| send(s, "the task", false, 30 * SEC))
        .collect();
    for a in &mut answers {
        assert_eq!(answer(a).unwrap()["delivered"], true);
    }
    for (s, f) in &sessions {
        wait_recorded(f, b"\x1b[200~the task\x1b[201~\r");
        s.send(Cmd::Kill);
    }
}

/// Paste on only once the terminal is raw (the input box is up).
const RECORD_PASTE: &str = r#"stty raw -echo; printf '\033[?2004h'; exec cat > "$1""#;

#[test]
fn wait_after_send_waits_for_the_new_turn() {
    let s = spawn(
        415,
        &[
            "sh",
            "-c",
            &format!(
                "{IDLE}; stty raw -echo; {PASTE_ON}; dd bs=1 count=1 >/dev/null 2>&1; sleep 0.4; {WORKING}; sleep 0.4; {DONE}; sleep 60"
            ),
        ],
    );
    wait_state(&s, AgentState::Idle);
    answer(&mut send(&s, "go", false, 10 * SEC)).unwrap();
    let started = Instant::now();
    let r = waited(&mut wait(&s, WaitUntil::Stop, None, 10 * SEC));
    assert_eq!((r.reason, r.turn), (WaitReason::Done, 1));
    assert!(
        started.elapsed() >= Duration::from_millis(500),
        "did not return idle at once"
    );
    s.send(Cmd::Kill);
}

#[test]
fn keys_follow_the_keyboard_mode() {
    let dir = Dir::new("keys");
    let f = dir.file("typed");
    let s = shell(416, RECORD, &f);
    std::thread::sleep(Duration::from_millis(300));
    let keys = |s: &Session, k: &[&str]| {
        answer(&mut request(s, |reply| Cmd::Keys {
            reply,
            keys: k.iter().map(|k| k.to_string()).collect(),
        }))
    };
    keys(&s, &["enter", "up", "ctrl+c", "esc", "y", "interrupt"]).unwrap();
    wait_recorded(&f, b"\r\x1b[A\x03\x1by\x03");
    let e = keys(&s, &["hyper+x"]).unwrap_err();
    assert_eq!(e.code, code::INVALID_PARAMS);
    s.send(Cmd::Kill);
    // Application cursor keys; an agent's stop key is Esc.
    let f = dir.file("cursor");
    let s = shell(417, &format!(r"{IDLE}; printf '\033[?1h'; {RECORD}"), &f);
    wait_state(&s, AgentState::Idle);
    keys(&s, &["up", "interrupt"]).unwrap();
    wait_recorded(&f, b"\x1bOA\x1b");
    s.send(Cmd::Kill);
    // The kitty keyboard protocol (disambiguate): Esc is a CSI u sequence.
    let f = dir.file("kitty");
    let s = shell(419, &format!(r"printf '\033[>1u'; {RECORD}"), &f);
    std::thread::sleep(Duration::from_millis(400));
    keys(&s, &["esc", "ctrl+c"]).unwrap();
    wait_recorded(&f, b"\x1b[27u\x1b[99;5u");
    s.send(Cmd::Kill);
}

#[test]
fn helper_reports_reach_an_idle_parent_agent_once() {
    let dir = Dir::new("reports");
    let f = dir.file("parent");
    let parent = shell(
        420,
        &format!(r"{WORKING}; stty raw -echo; {PASTE_ON}; sleep 1.2; {IDLE}; exec cat > $1"),
        &f,
    );
    wait_state(&parent, AgentState::Working);
    let helper = helper_shell(
        421,
        &format!(
            r"echo reviewing; {WORKING}; sleep 0.2; printf '\033]7501;state=done:msg=VHdvIGlzc3Vlcw==:app=fake\007'; echo all good; sleep 0.6; exit 0"
        ),
        Helper {
            parent: 420,
            outlive: false,
            reports: Some(parent.sender()),
        },
    );
    assert_eq!(helper.info().parent, Some(420));
    // Held while the parent works; then the newest report (exit) replaces
    // the `done` one and is typed once the parent is idle.
    std::thread::sleep(Duration::from_millis(900));
    assert!(
        recorded(&f).is_empty(),
        "nothing typed while the parent works"
    );
    wait_until("report typed", || recorded(&f).ends_with(b"\x1b[201~\r"));
    std::thread::sleep(Duration::from_millis(500));
    let got = String::from_utf8_lossy(&recorded(&f)).into_owned();
    assert_eq!(got.matches("<divider from=").count(), 1, "{got}");
    assert!(
        got.starts_with("\x1b[200~<divider from=\"421 h421\" state=\"exited:0\">"),
        "{got}"
    );
    assert!(
        got.contains("status: Two issues") && got.contains("| all good"),
        "{got}"
    );
    parent.send(Cmd::Kill);

    // A parent without an agent gets nothing typed.
    let f = dir.file("shell");
    let parent = shell(422, RECORD, &f);
    let _helper = helper_shell(
        423,
        &format!("{DONE}; sleep 60"),
        Helper {
            parent: 422,
            outlive: false,
            reports: Some(parent.sender()),
        },
    );
    std::thread::sleep(Duration::from_millis(1200));
    assert!(recorded(&f).is_empty());
    parent.send(Cmd::Kill);
    _helper.send(Cmd::Kill);
}

fn paste(s: &Session, text: &str) -> Answer {
    request(s, |reply| Cmd::Paste {
        reply,
        text: text.into(),
    })
}

#[test]
fn paste_has_no_enter_skips_the_draft_and_waits_for_a_sends_enter() {
    let dir = Dir::new("ownpaste");
    // Bracketed: one paste, no Enter, not held behind the owner's draft.
    let f = dir.file("bracketed");
    let s = shell(420, &format!("{PASTE_ON}; {RECORD}"), &f);
    let mut owner = Client::attach(&s, 1, (COLS, ROWS), None);
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(s.info().last_input_ms, 0);
    // A terminal reply is not owner input.
    s.send(Cmd::Input {
        sub: 1,
        data: b"\x1b[1;1R".to_vec(),
    });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(s.info().last_input_ms, 0, "a reply is not input");
    s.send(Cmd::Input {
        sub: 1,
        data: b"ab".to_vec(),
    });
    wait_until("typed", || s.info().last_input_ms > 0);
    let typed_at = s.info().last_input_ms;
    std::thread::sleep(Duration::from_millis(5));
    let r = answer(&mut paste(&s, "/p/x.png ")).unwrap();
    assert_eq!(r["bracketed"].as_bool(), Some(true));
    assert_eq!(r["session"].as_u64(), Some(420));
    assert!(s.info().last_input_ms > typed_at);
    wait_recorded(&f, b"\x1b[1;1Rab\x1b[200~/p/x.png \x1b[201~");
    owner.drain();
    s.send(Cmd::Kill);

    // Plain: during a send's paste-Enter gap, the paste follows the Enter.
    let f = dir.file("plain");
    let s = shell(421, RECORD, &f);
    std::thread::sleep(Duration::from_millis(400));
    let mut sent = send(&s, "hi", false, 10 * SEC);
    wait_until("send's paste written", || recorded(&f) == b"hi");
    let before = s.info().last_input_ms;
    assert_eq!(before, 0, "session.send is not owner input");
    let mut p = paste(&s, "a\nb");
    answer(&mut sent).unwrap();
    let r = answer(&mut p).unwrap();
    assert_eq!(r["bracketed"].as_bool(), Some(false));
    wait_recorded(&f, b"hi\ra\rb");
    s.send(Cmd::Kill);

    // An exited program: refused.
    let s = spawn(422, &["true"]);
    wait_until("exit", || s.info().state == SessionState::Exited);
    assert_eq!(answer(&mut paste(&s, "x")).unwrap_err().code, code::EXITED);
    s.send(Cmd::Kill);
}
