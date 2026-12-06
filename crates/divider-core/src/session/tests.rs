use std::sync::Arc;
use std::time::{Duration, Instant};

use divider_proto::rpc::{Message, Resume, SessionState};
use divider_proto::{Frame, Priority};
use ghostty_vt::Terminal;
use serde_json::Value;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use super::*;
use crate::testkit::{Rng, Workload, assert_same, state, workload};
use crate::vt::new_terminal;

const COLS: u16 = 80;
const ROWS: u16 = 24;

fn spawn(id: u64, command: &[&str]) -> Session {
    spawn_with(id, command, Vec::new(), Arc::new(Hub::default()))
}

fn spawn_with(id: u64, command: &[&str], env: Vec<(String, String)>, hub: Arc<Hub>) -> Session {
    hub.add(id);
    Session::spawn(
        Spawn {
            id,
            name: id.to_string(),
            command: command.iter().map(|s| s.to_string()).collect(),
            cwd: None,
            cols: COLS,
            rows: ROWS,
            env,
            exec: None,
            helper: None,
            ended: None,
            keys: Vec::new(),
            history: None,
        },
        hub,
    )
    .expect("spawn")
}

/// A test subscriber: applies what it receives to its own emulator and
/// checks that output positions are contiguous.
struct Client {
    sub: u64,
    channel: u32,
    rx: UnboundedReceiver<(Priority, Vec<u8>)>,
    term: Terminal,
    /// Next expected position (None until the first snapshot/replay start).
    next: Option<u64>,
    snapshot: Vec<u8>,
    controls: Vec<Message>,
    output_bytes: u64,
    /// Every output byte received, in order.
    raw: Vec<u8>,
    resume: Option<Resume>,
}

impl Client {
    fn attach(session: &Session, sub: u64, size: (u16, u16), last_seq: Option<u64>) -> Client {
        let (out, rx) = unbounded_channel();
        session.send(Cmd::Attach(Attach {
            sub,
            request_id: sub,
            channel: sub as u32,
            cols: size.0,
            rows: size.1,
            last_seq,
            visible: true,
            out,
        }));
        Client {
            sub,
            channel: sub as u32,
            rx,
            term: new_terminal(size.0, size.1).unwrap(),
            next: last_seq,
            snapshot: Vec::new(),
            controls: Vec::new(),
            output_bytes: 0,
            raw: Vec::new(),
            resume: None,
        }
    }

    /// Applies every queued frame; returns how many there were.
    fn drain(&mut self) -> usize {
        let mut n = 0;
        while let Ok((_, bytes)) = self.rx.try_recv() {
            n += 1;
            let (frame, used) = Frame::decode(&bytes).unwrap().unwrap();
            assert_eq!(used, bytes.len());
            match frame {
                Frame::Output { channel, seq, data } => {
                    assert_eq!(channel, self.channel);
                    assert_eq!(Some(seq), self.next, "gap or duplicate");
                    self.next = Some(seq + data.len() as u64);
                    self.output_bytes += data.len() as u64;
                    self.raw.extend_from_slice(&data);
                    self.term.vt_write(&data);
                }
                Frame::Snapshot {
                    seq, last, data, ..
                } => {
                    self.snapshot.extend_from_slice(&data);
                    if last {
                        let (c, r) = (self.term.cols().unwrap(), self.term.rows().unwrap());
                        self.term = new_terminal(c, r).unwrap();
                        self.term.vt_write(&std::mem::take(&mut self.snapshot));
                        self.next = Some(seq);
                    }
                }
                Frame::Control(json) => {
                    let msg = Message::decode(&json).unwrap();
                    if let Message::Response { result: Ok(v), .. } = &msg {
                        self.resume = serde_json::from_value(v["resume"].clone()).ok();
                    }
                    self.controls.push(msg);
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        n
    }

    fn ack(&self, session: &Session) {
        if let Some(seq) = self.next {
            session.send(Cmd::Ack { sub: self.sub, seq });
        }
    }

    fn notices(&self, name: &str) -> Vec<Value> {
        self.controls
            .iter()
            .filter_map(|m| match m {
                Message::Notification { method, params } if method == name => Some(params.clone()),
                _ => None,
            })
            .collect()
    }

    fn text(&self) -> String {
        state(&self.term).content.concat()
    }
}

fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn answers_cursor_query_while_no_client_is_attached() {
    let s = spawn(
        1,
        &[
            "sh",
            "-c",
            r"stty raw -echo; printf '\033[6n'; dd bs=1 count=6 2>/dev/null | od -An -c; sleep 30",
        ],
    );
    // `od` prints only once the answer arrived on the program's stdin.
    wait_until("the answer", || s.info().seq > 12);
    std::thread::sleep(Duration::from_millis(100));
    let mut c = Client::attach(&s, 1, (COLS, ROWS), None);
    wait_until("snapshot", || {
        c.drain();
        c.next.is_some()
    });
    let text = c.text();
    assert!(text.contains("033   [   1   ;   1   R"), "{text}");
    s.send(Cmd::Kill);
}

/// What ConPTY sends at start (`ESC[6n`, then `ESC[c`) and waits for:
/// without a client the daemon answers both, so a Windows session never
/// stalls before its prompt (spec 007 FR-004).
#[test]
fn answers_conpty_start_queries_while_no_client_is_attached() {
    let s = spawn(
        3,
        &[
            "sh",
            "-c",
            r"stty raw -echo; printf '\033[6n\033[c'; dd bs=1 count=9 2>/dev/null | od -An -c; sleep 30",
        ],
    );
    wait_until("the answers", || s.info().seq > 24);
    std::thread::sleep(Duration::from_millis(100));
    let mut c = Client::attach(&s, 1, (COLS, ROWS), None);
    wait_until("snapshot", || {
        c.drain();
        c.next.is_some()
    });
    let text = c.text();
    // The cursor report, then the start of the primary device attributes.
    assert!(text.contains("1   ;   1   R 033   [   ?"), "{text}");
    s.send(Cmd::Kill);
}

#[test]
fn exited_session_keeps_status_and_final_screen() {
    let s = spawn(2, &["sh", "-c", "echo bye; exit 3"]);
    wait_until("exit", || s.info().state == SessionState::Exited);
    assert_eq!(s.info().exit_code, Some(3));
    let mut c = Client::attach(&s, 1, (COLS, ROWS), None);
    wait_until("exited notice", || {
        c.drain();
        !c.notices(method::SESSION_EXITED).is_empty()
    });
    assert_eq!(c.resume, Some(Resume::Snapshot));
    assert_eq!(c.notices(method::SESSION_EXITED)[0]["exit_code"], 3);
    assert!(c.text().contains("bye"));
    s.send(Cmd::Kill);
}

#[test]
fn size_follows_the_most_recently_active_client() {
    let s = spawn(3, &["sh", "-c", "stty raw -echo; cat >/dev/null"]);
    let mut a = Client::attach(&s, 1, (80, 24), None);
    let mut b = Client::attach(&s, 2, (100, 30), None);
    wait_until("b's size", || (s.info().cols, s.info().rows) == (100, 30));
    s.send(Cmd::Input {
        sub: 1,
        data: b"x".to_vec(),
    });
    wait_until("a's size after typing", || {
        (s.info().cols, s.info().rows) == (80, 24)
    });
    s.send(Cmd::Resize {
        sub: 2,
        cols: 120,
        rows: 40,
    });
    wait_until("b's resize", || (s.info().cols, s.info().rows) == (120, 40));
    std::thread::sleep(Duration::from_millis(50));
    a.drain();
    b.drain();
    let sizes = |c: &Client| -> Vec<(u64, u64)> {
        c.notices(method::SESSION_RESIZED)
            .iter()
            .map(|v| (v["cols"].as_u64().unwrap(), v["rows"].as_u64().unwrap()))
            .collect()
    };
    assert_eq!(sizes(&a), vec![(100, 30), (120, 40)]);
    assert_eq!(sizes(&b), vec![(80, 24)]);
    assert_eq!(s.info().attached, 2);
    s.send(Cmd::Kill);
}

#[test]
fn stalled_client_does_not_slow_the_program_and_recovers_by_snapshot() {
    // 24 MB of output: six times the resume buffer.
    let s = spawn(
        4,
        &[
            "sh",
            "-c",
            "head -c 24000000 /dev/zero | tr '\\0' 'x'; printf '\\r\\nall done\\r\\n'",
        ],
    );
    let mut stalled = Client::attach(&s, 1, (COLS, ROWS), Some(0));
    wait_until("the program to finish", || {
        s.info().state == SessionState::Exited
    });
    assert!(s.info().seq >= 24_000_000);
    stalled.drain();
    assert!(
        stalled.output_bytes <= CREDIT_WINDOW,
        "a client that never acks gets at most one window, got {}",
        stalled.output_bytes
    );
    // It catches up: the bytes it missed are gone, so it gets a snapshot.
    stalled.ack(&s);
    wait_until("catch-up", || {
        stalled.drain();
        stalled.next == Some(s.info().seq)
    });
    let mut fresh = Client::attach(&s, 2, (COLS, ROWS), None);
    wait_until("fresh snapshot", || {
        fresh.drain();
        fresh.next.is_some()
    });
    assert_eq!(state(&stalled.term), state(&fresh.term));
    assert!(stalled.text().contains("all done"));
    s.send(Cmd::Kill);
}

/// Reattach exactness at the session level: random detach points over a
/// workload echoed by `cat` on a raw PTY, compared with a reference
/// emulator fed the whole workload.
fn reattach_cycles(seed: u64, kind: Workload, cycles: usize) {
    let mut rng = Rng::new(seed);
    let data = workload(kind, seed, 3000, COLS, ROWS);
    let mut reference = new_terminal(COLS, ROWS).unwrap();
    reference.vt_write(&data);

    let s = spawn(10 + seed, &["sh", "-c", "stty raw -echo; exec cat"]);
    // Let `stty raw` take effect before the first input.
    std::thread::sleep(Duration::from_millis(300));
    let mut sent = 0;
    let mut sub = 1;
    let mut client = Client::attach(&s, sub, (COLS, ROWS), None);
    // Input from a client that is not attached: no size change.
    let writer = 9999;
    let step = data.len() / cycles + 1;
    while sent < data.len() {
        // Some input while attached, then a detach at a random point.
        let n = (rng.below(step as u64 * 2) as usize + 1).min(data.len() - sent);
        s.send(Cmd::Input {
            sub: writer,
            data: data[sent..sent + n].to_vec(),
        });
        sent += n;
        std::thread::sleep(Duration::from_millis(rng.below(3)));
        client.drain();
        client.ack(&s);
        s.send(Cmd::Detach { sub });
        // Output continues while detached.
        let m = (rng.below(step as u64) as usize).min(data.len() - sent);
        s.send(Cmd::Input {
            sub: writer,
            data: data[sent..sent + m].to_vec(),
        });
        sent += m;
        sub += 1;
        let last = client.next;
        let mut next = Client::attach(
            &s,
            sub,
            (COLS, ROWS),
            if rng.below(4) == 0 { None } else { last },
        );
        // Keep the emulator: a replay continues it, a snapshot replaces it.
        next.term = std::mem::replace(&mut client.term, new_terminal(COLS, ROWS).unwrap());
        client = next;
    }
    wait_until("all output", || {
        client.drain();
        client.ack(&s);
        client.next == Some(data.len() as u64)
    });
    assert_eq!(state(&client.term), state(&reference));
    s.send(Cmd::Kill);
}

#[test]
fn reattach_is_exact_over_workloads() {
    for (i, kind) in Workload::ALL.into_iter().enumerate() {
        reattach_cycles(i as u64, kind, 12);
    }
}

#[test]
#[ignore = "long: run with --ignored"]
fn reattach_is_exact_long() {
    for seed in 0..10 {
        reattach_cycles(100 + seed, Workload::ALL[seed as usize % 3], 40);
    }
}

#[test]
fn kill_ends_the_program_and_detaches_every_client() {
    let s = spawn(5, &["sh", "-c", "trap '' HUP; sleep 600"]);
    std::thread::sleep(Duration::from_millis(200));
    let mut c = Client::attach(&s, 1, (COLS, ROWS), None);
    s.send(Cmd::Kill);
    wait_until("exit after SIGKILL", || {
        s.info().state == SessionState::Exited
    });
    wait_until("detached notice", || {
        c.drain();
        !c.notices(method::SESSION_DETACHED).is_empty()
    });
    assert_eq!(
        c.notices(method::SESSION_EXITED).len(),
        1,
        "exited, then detached"
    );
}

#[test]
fn killing_an_exited_session_detaches_its_clients() {
    let s = spawn(6, &["true"]);
    wait_until("exit", || s.info().state == SessionState::Exited);
    let mut c = Client::attach(&s, 1, (COLS, ROWS), None);
    s.send(Cmd::Kill);
    wait_until("detached notice", || {
        c.drain();
        !c.notices(method::SESSION_DETACHED).is_empty()
    });
}

/// A client that resumes after the session was resized (by another client
/// while it was away) gets a snapshot, not a replay of bytes produced for
/// a size its emulator never had.
#[test]
fn resume_after_a_resize_is_a_snapshot() {
    let s = spawn(7, &["sh", "-c", "stty raw -echo; exec cat"]);
    std::thread::sleep(Duration::from_millis(300));
    let mut a = Client::attach(&s, 1, (80, 24), None);
    s.send(Cmd::Input {
        sub: 99,
        data: b"before\r\n".to_vec(),
    });
    wait_until("a's output", || {
        a.drain();
        a.next == Some(s.info().seq) && s.info().seq > 0
    });
    let last = a.next;
    s.send(Cmd::Detach { sub: 1 });
    // Another client makes it wider and draws at a column only it has.
    let mut b = Client::attach(&s, 2, (100, 30), None);
    s.send(Cmd::Input {
        sub: 99,
        data: b"\x1b[5;90HX\x1b[30;1Hwide".to_vec(),
    });
    wait_until("b's output", || {
        b.drain();
        b.next == Some(s.info().seq)
    });
    s.send(Cmd::Detach { sub: 2 });
    // Same size as now, but resized after `last`: snapshot.
    let mut a2 = Client::attach(&s, 3, (100, 30), last);
    wait_until("a2 caught up", || {
        a2.drain();
        a2.next == Some(s.info().seq)
    });
    assert_eq!(a2.resume, Some(Resume::Snapshot));
    assert_same(
        &state(&a2.term),
        &state(&b.term),
        "resumed client vs one that saw the resize",
    );
    // Asking for another size than the current one: snapshot too.
    let seq = s.info().seq;
    s.send(Cmd::Detach { sub: 3 });
    let mut a3 = Client::attach(&s, 4, (80, 24), Some(seq));
    wait_until("a3 attached", || {
        a3.drain();
        a3.resume.is_some()
    });
    assert_eq!(a3.resume, Some(Resume::Snapshot));
    // Unchanged size and output since the last resize: replay.
    s.send(Cmd::Input {
        sub: 99,
        data: b"after".to_vec(),
    });
    wait_until("a3's output", || {
        a3.drain();
        a3.next == Some(s.info().seq) && a3.raw.ends_with(b"after")
    });
    let seq = s.info().seq;
    s.send(Cmd::Detach { sub: 4 });
    let mut a4 = Client::attach(&s, 5, (80, 24), Some(seq));
    wait_until("a4 attached", || {
        a4.drain();
        a4.resume.is_some()
    });
    assert_eq!(a4.resume, Some(Resume::Replay));
    s.send(Cmd::Kill);
}

/// With two clients attached, both terminals answer a program's query;
/// only the most recently active one's answer reaches the program, and
/// answering never moves the session's size.
#[test]
fn query_replies_only_from_the_active_client() {
    let s = spawn(8, &["sh", "-c", "stty raw -echo; exec cat"]);
    std::thread::sleep(Duration::from_millis(300));
    let mut a = Client::attach(&s, 1, (80, 24), None);
    let mut b = Client::attach(&s, 2, (100, 30), None); // b is now active
    wait_until("b's size", || (s.info().cols, s.info().rows) == (100, 30));
    s.send(Cmd::Input {
        sub: 1,
        data: b"\x1b[11;11R".to_vec(),
    });
    s.send(Cmd::Input {
        sub: 2,
        data: b"\x1b[22;22R".to_vec(),
    });
    s.send(Cmd::Input {
        sub: 2,
        data: b"|".to_vec(),
    });
    wait_until("echo", || {
        b.drain();
        b.raw.ends_with(b"|")
    });
    assert_eq!(
        b.raw, b"\x1b[22;22R|",
        "only the active client's reply passed"
    );
    assert_eq!(
        (s.info().cols, s.info().rows),
        (100, 30),
        "a reply is not activity"
    );
    // Typing makes a active; then its replies pass.
    s.send(Cmd::Input {
        sub: 1,
        data: b"-".to_vec(),
    });
    wait_until("a's size", || (s.info().cols, s.info().rows) == (80, 24));
    s.send(Cmd::Input {
        sub: 1,
        data: b"\x1b[33;33R".to_vec(),
    });
    s.send(Cmd::Input {
        sub: 2,
        data: b"\x1b[44;44R".to_vec(),
    });
    s.send(Cmd::Input {
        sub: 1,
        data: b"|".to_vec(),
    });
    wait_until("echo", || {
        a.drain();
        a.raw.ends_with(b"-\x1b[33;33R|")
    });
    assert_eq!((s.info().cols, s.info().rows), (80, 24));
    s.send(Cmd::Kill);
}

#[test]
fn recognises_terminal_replies() {
    for reply in [
        &b"\x1b[12;40R"[..],
        b"\x1b[?62;22c",
        b"\x1b[>1;10;0c",
        b"\x1b[?2004;1$y",
        b"\x1b[?5u",
        b"\x1b[0n",
        b"\x1b[8;24;80t",
        b"\x1b]11;rgb:1010/1010/1414\x1b\\",
        b"\x1b]10;rgb:d8d8/d8d8/d8d8\x07",
        b"\x1bP>|ghostty 1.0\x1b\\",
        b"\x1b[1;1R\x1b[?62c",
    ] {
        assert!(
            is_terminal_reply(reply),
            "{}",
            String::from_utf8_lossy(reply).escape_debug()
        );
    }
    for keys in [
        &b""[..],
        b"a",
        b"\x1b[A",
        b"\x1b[1;5C",
        b"\x1b[3~",
        b"\x1bOP",
        b"\x1b",
        b"\x1b[12;40",
        b"\x1b[1;1Rx",
        b"\x1b]X;foo\x07",
        b"\x1b[200~paste\x1b[201~",
    ] {
        assert!(
            !is_terminal_reply(keys),
            "{}",
            String::from_utf8_lossy(keys).escape_debug()
        );
    }
}

#[test]
fn sessions_get_the_login_umask() {
    // The daemon records the umask it found before tightening its own.
    let _ = SESSION_UMASK.set(0o027);
    let s = spawn(9, &["sh", "-c", "umask"]);
    wait_until("exit", || s.info().state == SessionState::Exited);
    let mut c = Client::attach(&s, 1, (COLS, ROWS), None);
    wait_until("snapshot", || {
        c.drain();
        c.next.is_some()
    });
    let want = format!("{:04o}", SESSION_UMASK.get().unwrap());
    assert!(c.text().contains(&want), "{}", c.text());
    s.send(Cmd::Kill);
}

#[test]
fn project_is_the_repository_root_of_the_start_directory() {
    let root = std::env::temp_dir().join(format!("divider-project-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repo");
    let deep = repo.join("src/bin");
    let worktree = root.join("wt/sub");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    std::fs::write(root.join("wt/.git"), "gitdir: /elsewhere\n").unwrap();
    // The temp dir may sit inside a checkout: give the tree its own outer repo.
    std::fs::create_dir_all(root.join(".git")).unwrap();
    let plain = root.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let s = |p: &std::path::Path| p.to_string_lossy().into_owned();
    assert_eq!(project_of(&repo), s(&repo));
    assert_eq!(project_of(&deep), s(&repo));
    assert_eq!(project_of(&worktree), s(&root.join("wt")));
    assert_eq!(project_of(&plain), s(&root));
    let nowhere = std::path::Path::new("/nonexistent-divider/a");
    assert_eq!(project_of(nowhere), s(nowhere));
    // A nested repository wins over the outer one.
    std::fs::create_dir_all(deep.join(".git")).unwrap();
    assert_eq!(project_of(&deep), s(&deep));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn session_info_carries_the_project() {
    let s = spawn(1, &["sh", "-c", "sleep 5"]);
    let home = std::env::var("HOME").unwrap();
    assert_eq!(s.info().project, project_of(std::path::Path::new(&home)));
    s.send(Cmd::Kill);
}

mod agent;
mod status;
mod vault;
