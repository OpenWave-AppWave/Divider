//! One terminal session: a program on a PTY plus the thread that owns its
//! emulator, resume ring and subscribers.
//!
//! Threads per session: the owner (emulator, ring, subscribers; the
//! `ghostty-vt` terminal is `!Send` and lives only here), a PTY reader, a PTY
//! writer and a child waiter. The reader never waits on clients: it only
//! waits for the owner to parse what it already read (a 1 MiB gate), so a
//! stalled client never slows the program.

use std::io::{Read, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use divider_proto::rpc::{
    self, AttachResult, DetachedNotice, ExitedNotice, ResizedNotice, Resume, SessionInfo,
    SessionState, method,
};
use divider_proto::{CHUNK, Frame, Message, Priority};
use ghostty_vt::{Event, Terminal};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::ring::{RING_BYTES, Ring};
use crate::{Outbox, log, now_ms, vt};

/// Unacknowledged output allowed in flight per subscriber.
pub const CREDIT_WINDOW: u64 = 512 * 1024;
/// Output the reader may queue ahead of the owner before it waits.
const READ_GATE_BYTES: usize = 1024 * 1024;
/// How long an exited program's last output may trail its exit status.
const EXIT_GRACE: Duration = Duration::from_millis(500);
/// SIGHUP first; SIGKILL if the program is still there after this.
const KILL_GRACE: Duration = Duration::from_secs(2);

/// The umask the daemon found at start (before tightening its own), given
/// to every session's program. Unset (tests, `--foreground`): inherited.
pub static SESSION_UMASK: std::sync::OnceLock<libc::mode_t> = std::sync::OnceLock::new();

/// What to start.
#[derive(Debug, Clone)]
pub struct Spawn {
    pub id: u64,
    pub name: String,
    pub command: Vec<String>,
    pub cwd: Option<String>,
    pub cols: u16,
    pub rows: u16,
}

pub struct Attach {
    pub sub: u64,
    /// JSON-RPC id of the `session.attach` request, answered by the owner
    /// so the response precedes the attachment's first frame.
    pub request_id: u64,
    pub channel: u32,
    pub cols: u16,
    pub rows: u16,
    pub last_seq: Option<u64>,
    pub visible: bool,
    pub out: Outbox,
}

pub enum Cmd {
    Attach(Attach),
    /// The client detached or disconnected.
    Detach {
        sub: u64,
    },
    /// Detach every client (they receive `session.detached`).
    DetachAll,
    Input {
        sub: u64,
        data: Vec<u8>,
    },
    Resize {
        sub: u64,
        cols: u16,
        rows: u16,
    },
    Ack {
        sub: u64,
        seq: u64,
    },
    /// Terminate the program; the owner ends once it has exited.
    Kill,
    Output(Vec<u8>),
    Eof,
    Exited(Option<u32>),
}

/// The daemon's handle to a session.
pub struct Session {
    pub id: u64,
    tx: Sender<Cmd>,
    meta: Arc<Mutex<SessionInfo>>,
}

impl Session {
    pub fn spawn(spec: Spawn) -> std::io::Result<Session> {
        let size = PtySize {
            rows: spec.rows,
            cols: spec.cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        let pty = native_pty_system()
            .openpty(size)
            .map_err(std::io::Error::other)?;
        let mut cmd = match spec.command.split_first() {
            None => CommandBuilder::new_default_prog(),
            Some((prog, args)) => {
                let mut c = CommandBuilder::new(prog);
                c.args(args);
                c
            }
        };
        if let Some(cwd) = &spec.cwd {
            cmd.cwd(cwd);
        } else if let Some(home) = std::env::var_os("HOME") {
            cmd.cwd(home);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        // The daemon runs with umask 077; programs get the login's umask.
        cmd.umask(SESSION_UMASK.get().copied());
        let mut child = pty
            .slave
            .spawn_command(cmd)
            .map_err(std::io::Error::other)?;
        drop(pty.slave);
        let pid = child.process_id();
        let mut reader = pty
            .master
            .try_clone_reader()
            .map_err(std::io::Error::other)?;
        let mut writer = pty.master.take_writer().map_err(std::io::Error::other)?;
        let now = now_ms();
        let meta = Arc::new(Mutex::new(SessionInfo {
            id: spec.id,
            name: spec.name.clone(),
            command: spec.command.clone(),
            cwd: spec.cwd.clone().unwrap_or_default(),
            cols: spec.cols,
            rows: spec.rows,
            state: SessionState::Running,
            exit_code: None,
            created_ms: now,
            last_activity_ms: now,
            attached: 0,
            seq: 0,
        }));
        let (tx, rx) = mpsc::channel();
        let gate = Arc::new((Mutex::new(0usize), Condvar::new()));

        let (out_tx, gate_r) = (tx.clone(), gate.clone());
        std::thread::Builder::new()
            .name(format!("pty-read-{}", spec.id))
            .spawn(move || {
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let n = match reader.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    {
                        let (queued, cv) = &*gate_r;
                        let mut q = queued.lock().expect("gate");
                        while *q >= READ_GATE_BYTES {
                            q = cv.wait(q).expect("gate");
                        }
                        *q += n;
                    }
                    if out_tx.send(Cmd::Output(buf[..n].to_vec())).is_err() {
                        return;
                    }
                }
                let _ = out_tx.send(Cmd::Eof);
            })?;

        let (input_tx, input_rx) = mpsc::channel::<Vec<u8>>();
        std::thread::Builder::new()
            .name(format!("pty-write-{}", spec.id))
            .spawn(move || {
                for data in input_rx {
                    if writer
                        .write_all(&data)
                        .and_then(|()| writer.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            })?;

        let exit_tx = tx.clone();
        std::thread::Builder::new()
            .name(format!("pty-wait-{}", spec.id))
            .spawn(move || {
                let code = child.wait().ok().map(|s| s.exit_code());
                let _ = exit_tx.send(Cmd::Exited(code));
            })?;

        let owner_meta = meta.clone();
        let master = pty.master;
        std::thread::Builder::new()
            .name(format!("session-{}", spec.id))
            .spawn(move || match vt::new_terminal(spec.cols, spec.rows) {
                Ok(term) => Owner {
                    term,
                    ring: Ring::new(RING_BYTES),
                    subs: Vec::new(),
                    input: input_tx,
                    master,
                    pid,
                    meta: owner_meta,
                    gate,
                    eof: false,
                    exit: None,
                    exited_at: None,
                    finalized: false,
                    killing: None,
                    active: None,
                    resized_at: 0,
                }
                .run(rx),
                Err(e) => log!("session {}: emulator: {e}", spec.id),
            })?;

        log!(
            "session {} started: {:?} pid {:?}",
            spec.id,
            spec.command,
            pid
        );
        Ok(Session {
            id: spec.id,
            tx,
            meta,
        })
    }

    pub fn info(&self) -> SessionInfo {
        self.meta.lock().expect("meta").clone()
    }

    pub fn rename(&self, name: String) {
        self.meta.lock().expect("meta").name = name;
    }

    /// Sends a command to the owner; a finished owner ignores it.
    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }
}

struct Sub {
    id: u64,
    channel: u32,
    out: Outbox,
    priority: Priority,
    /// Next position to send.
    sent: u64,
    /// Position the client has consumed up to.
    acked: u64,
    size: (u16, u16),
}

struct Owner {
    term: Terminal,
    ring: Ring,
    subs: Vec<Sub>,
    input: Sender<Vec<u8>>,
    master: Box<dyn MasterPty + Send>,
    pid: Option<u32>,
    meta: Arc<Mutex<SessionInfo>>,
    gate: Arc<(Mutex<usize>, Condvar)>,
    eof: bool,
    exit: Option<Option<u32>>,
    exited_at: Option<Instant>,
    finalized: bool,
    /// Set by `Kill`: when SIGKILL follows.
    killing: Option<Instant>,
    /// The most recently active subscriber (typed, resized or attached).
    active: Option<u64>,
    /// Output position of the last resize: bytes before it were produced
    /// for another size, so a replay from before it is not exact.
    resized_at: u64,
}

impl Owner {
    fn run(mut self, rx: Receiver<Cmd>) {
        loop {
            let deadline = [
                self.exited_at
                    .filter(|_| !self.finalized)
                    .map(|t| t + EXIT_GRACE),
                self.killing,
            ]
            .into_iter()
            .flatten()
            .min();
            let cmd = match deadline {
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
            };
            match cmd {
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) => self.tick(),
                Err(RecvTimeoutError::Disconnected) => break,
            }
            if self.finalized && self.killing.is_some() {
                break;
            }
        }
        if self.killing.is_some() {
            // Killed: the session is gone, so every attachment is detached.
            for s in self.subs.drain(..) {
                notify(
                    &s,
                    method::SESSION_DETACHED,
                    DetachedNotice { channel: s.channel },
                );
            }
        }
        log!("session {} ended", self.id());
    }

    fn id(&self) -> u64 {
        self.meta.lock().expect("meta").id
    }

    fn handle(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::Output(data) => self.output(&data),
            Cmd::Eof => {
                self.eof = true;
                self.maybe_finalize();
            }
            Cmd::Exited(code) => {
                self.exit = Some(code);
                self.exited_at = Some(Instant::now());
                self.maybe_finalize();
            }
            Cmd::Attach(a) => self.attach(a),
            Cmd::Detach { sub } => {
                self.subs.retain(|s| s.id != sub);
                self.update_attached();
            }
            Cmd::DetachAll => {
                for s in self.subs.drain(..) {
                    notify(
                        &s,
                        method::SESSION_DETACHED,
                        DetachedNotice { channel: s.channel },
                    );
                }
                self.update_attached();
            }
            Cmd::Input { sub, data } => {
                if is_terminal_reply(&data) {
                    // Every attached terminal answers the program's queries;
                    // only the most recently active one's answer is passed
                    // on, and answering is not activity (no size change).
                    let active_gone = !self.subs.iter().any(|s| Some(s.id) == self.active);
                    if self.subs.len() > 1 && Some(sub) != self.active && !active_gone {
                        return;
                    }
                } else {
                    self.activate(sub, None);
                    self.meta.lock().expect("meta").last_activity_ms = now_ms();
                }
                if self.exit.is_none() {
                    let _ = self.input.send(data);
                }
            }
            Cmd::Resize { sub, cols, rows } => self.activate(sub, Some((cols, rows))),
            Cmd::Ack { sub, seq } => {
                if let Some(i) = self.subs.iter().position(|s| s.id == sub) {
                    let s = &mut self.subs[i];
                    // Acks past what was sent are clamped; stale ones ignored.
                    s.acked = s.acked.max(seq.min(s.sent));
                    self.pump(i);
                }
            }
            Cmd::Kill => {
                self.signal(libc::SIGHUP);
                self.killing = Some(Instant::now() + KILL_GRACE);
                if self.finalized {
                    self.killing = Some(Instant::now());
                }
            }
        }
    }

    fn tick(&mut self) {
        if self.exited_at.is_some() && !self.finalized {
            // The program is gone but something still holds the PTY open.
            self.finalize();
        }
        if let Some(at) = self.killing
            && Instant::now() >= at
        {
            if !self.finalized {
                self.signal(libc::SIGKILL);
                self.finalize();
            }
            self.killing = Some(Instant::now());
        }
    }

    fn signal(&self, sig: libc::c_int) {
        if let Some(pid) = self.pid.and_then(|p| i32::try_from(p).ok())
            && self.exit.is_none()
        {
            // The program leads its own process group (the PTY's session).
            unsafe {
                libc::kill(-pid, sig);
                libc::kill(pid, sig);
            }
        }
    }

    fn output(&mut self, data: &[u8]) {
        {
            let (queued, cv) = &*self.gate;
            *queued.lock().expect("gate") -= data.len();
            cv.notify_one();
        }
        self.ring.push(data);
        self.term.vt_write(data);
        let answer = self.subs.is_empty();
        for ev in self.term.events() {
            // Without a client terminal, the daemon answers the program's
            // queries (DA, cursor position, colours) so it does not hang.
            if let Event::PtyWrite(reply) = ev
                && answer
            {
                let _ = self.input.send(reply);
            }
        }
        {
            let mut m = self.meta.lock().expect("meta");
            m.seq = self.ring.end();
            m.last_activity_ms = now_ms();
        }
        for i in 0..self.subs.len() {
            self.pump(i);
        }
        self.subs.retain(|s| !s.out.is_closed());
    }

    /// Sends what subscriber `i` is missing, within its credit window.
    fn pump(&mut self, i: usize) {
        loop {
            let end = self.ring.end();
            let s = &self.subs[i];
            let in_flight = s.sent - s.acked;
            if s.sent >= end || in_flight >= CREDIT_WINDOW {
                return;
            }
            if s.sent < self.ring.start() {
                // It fell behind the resume buffer: catch up by snapshot.
                self.send_snapshot(i);
                continue;
            }
            let max = (CHUNK as u64).min(CREDIT_WINDOW - in_flight) as usize;
            let data = self.ring.read(s.sent, max).expect("position retained");
            let s = &mut self.subs[i];
            let seq = s.sent;
            s.sent += data.len() as u64;
            let frame = Frame::Output {
                channel: s.channel,
                seq,
                data,
            };
            let _ = s.out.send((s.priority, frame.to_bytes().expect("chunked")));
        }
    }

    fn send_snapshot(&mut self, i: usize) {
        let seq = self.ring.end();
        let bytes = match vt::vt_snapshot(&self.term) {
            Ok(b) => b,
            Err(e) => {
                log!("session {}: snapshot failed: {e}", self.id());
                Vec::from(&b"\x1bc"[..])
            }
        };
        let s = &mut self.subs[i];
        let mut chunks = bytes.chunks(CHUNK).peekable();
        if chunks.peek().is_none() {
            let _ = s
                .out
                .send((s.priority, snapshot_frame(s.channel, seq, true, &[])));
        }
        while let Some(chunk) = chunks.next() {
            let last = chunks.peek().is_none();
            let _ = s
                .out
                .send((s.priority, snapshot_frame(s.channel, seq, last, chunk)));
        }
        s.sent = seq;
        s.acked = seq;
    }

    fn attach(&mut self, a: Attach) {
        let priority = if a.visible {
            Priority::Visible
        } else {
            Priority::Background
        };
        let current = {
            let m = self.meta.lock().expect("meta");
            (m.cols, m.rows)
        };
        // Replay only bytes produced at the size the client gets now: a
        // resize after `last_seq`, or one this attach causes, reflows the
        // screen differently than the client's own emulator would. A resize
        // exactly at `last_seq` may not have reached the client: snapshot.
        let retained = a.last_seq.filter(|&s| {
            s >= self.ring.start()
                && s <= self.ring.end()
                && s > self.resized_at
                && (a.cols, a.rows) == current
        });
        let resume = if retained.is_some() {
            Resume::Replay
        } else {
            Resume::Snapshot
        };
        let start = retained.unwrap_or(self.ring.end());
        self.subs.push(Sub {
            id: a.sub,
            channel: a.channel,
            out: a.out,
            priority,
            sent: start,
            acked: start,
            size: (a.cols, a.rows),
        });
        // The attaching client is the most recently active one.
        self.active = Some(a.sub);
        self.resize(Some(a.sub), a.cols, a.rows);
        self.update_attached();
        let i = self.subs.len() - 1;
        let result = AttachResult {
            session: self.meta.lock().expect("meta").clone(),
            resume,
        };
        let response = Message::Response {
            id: a.request_id,
            result: Ok(serde_json::to_value(result).expect("serialize")),
        };
        let s = &self.subs[i];
        if let Ok(frame) = rpc::control_frame(&response) {
            let _ = s.out.send((Priority::Control, frame));
        }
        if resume == Resume::Snapshot {
            self.send_snapshot(i);
        }
        self.pump(i);
        if self.finalized {
            let s = &self.subs[i];
            notify(
                s,
                method::SESSION_EXITED,
                ExitedNotice {
                    channel: s.channel,
                    exit_code: self.exit.flatten(),
                },
            );
        }
    }

    /// Input or a resize from `sub` makes it the most recently active
    /// client, whose size the session follows.
    fn activate(&mut self, sub: u64, size: Option<(u16, u16)>) {
        let Some(s) = self.subs.iter_mut().find(|s| s.id == sub) else {
            return;
        };
        self.active = Some(sub);
        if let Some(size) = size {
            s.size = size;
        }
        let (cols, rows) = s.size;
        self.resize(Some(sub), cols, rows);
    }

    fn resize(&mut self, from: Option<u64>, cols: u16, rows: u16) {
        if cols == 0 || rows == 0 {
            return;
        }
        let current = {
            let m = self.meta.lock().expect("meta");
            (m.cols, m.rows)
        };
        if current == (cols, rows) {
            return;
        }
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        self.resized_at = self.ring.end();
        if let Err(e) = self.term.resize(cols, rows, 8, 16) {
            log!("session {}: resize: {e}", self.id());
        }
        {
            let mut m = self.meta.lock().expect("meta");
            m.cols = cols;
            m.rows = rows;
        }
        for s in self.subs.iter().filter(|s| Some(s.id) != from) {
            notify(
                s,
                method::SESSION_RESIZED,
                ResizedNotice {
                    channel: s.channel,
                    cols,
                    rows,
                },
            );
        }
    }

    fn maybe_finalize(&mut self) {
        if self.exit.is_some() && self.eof {
            self.finalize();
        }
    }

    fn finalize(&mut self) {
        if self.finalized {
            return;
        }
        self.finalized = true;
        let code = self.exit.flatten();
        {
            let mut m = self.meta.lock().expect("meta");
            m.state = SessionState::Exited;
            m.exit_code = code;
        }
        log!("session {} exited with {code:?}", self.id());
        for s in &self.subs {
            notify(
                s,
                method::SESSION_EXITED,
                ExitedNotice {
                    channel: s.channel,
                    exit_code: code,
                },
            );
        }
    }

    fn update_attached(&self) {
        self.meta.lock().expect("meta").attached = self.subs.len() as u32;
    }
}

fn snapshot_frame(channel: u32, seq: u64, last: bool, data: &[u8]) -> Vec<u8> {
    Frame::Snapshot {
        channel,
        seq,
        last,
        data: data.to_vec(),
    }
    .to_bytes()
    .expect("chunked")
}

/// Channel-scoped notifications share the attachment's priority, so they
/// stay in order with its output.
fn notify(s: &Sub, name: &str, params: impl serde::Serialize) {
    let msg = Message::notification(name, params);
    if let Ok(frame) = rpc::control_frame(&msg) {
        let _ = s.out.send((s.priority, frame));
    }
}

/// Input made only of replies a terminal sends to a program's queries:
/// cursor position (`CSI r;c R`), device attributes (`CSI ? … c`,
/// `CSI > … c`), mode reports (`CSI … $ y`), keyboard flags (`CSI ? … u`),
/// status and size reports (`CSI … n`, `CSI … t`), OSC colour replies and
/// DCS replies (XTVERSION, DECRQSS). Typed keys never look like this except
/// a modified F3 in xterm (`CSI 1;2 R`), which is treated as a reply.
pub(crate) fn is_terminal_reply(data: &[u8]) -> bool {
    let mut rest = data;
    while !rest.is_empty() {
        let Some(after) = rest.strip_prefix(b"\x1b") else {
            return false;
        };
        let len = match after.first() {
            Some(b'[') => {
                let body = &after[1..];
                let Some(end) = body.iter().position(|b| (0x40..=0x7e).contains(b)) else {
                    return false;
                };
                let (params, final_byte) = (&body[..end], body[end]);
                let private = params.first().copied();
                let ok = match final_byte {
                    b'R' | b'n' | b't' => private.is_none_or(|p| p.is_ascii_digit() || p == b'?'),
                    b'c' => matches!(private, Some(b'?' | b'>')),
                    b'u' => private == Some(b'?'),
                    b'y' => params.ends_with(b"$"),
                    _ => false,
                };
                if !ok
                    || !params
                        .iter()
                        .all(|b| b.is_ascii_digit() || b";?>$".contains(b))
                {
                    return false;
                }
                2 + end
            }
            Some(b']' | b'P') => {
                // OSC/DCS: ends with BEL or ST (ESC \).
                let body = &after[1..];
                let bel = body.iter().position(|&b| b == 0x07).map(|i| i + 1);
                let st = body.windows(2).position(|w| w == b"\x1b\\").map(|i| i + 2);
                let Some(end) = [bel, st].into_iter().flatten().min() else {
                    return false;
                };
                if after[0] == b']' && !body.first().is_some_and(u8::is_ascii_digit) {
                    return false;
                }
                1 + end
            }
            _ => return false,
        };
        rest = &after[len..];
    }
    !data.is_empty()
}

#[cfg(test)]
mod tests;
