//! One terminal session: a program on a PTY plus the thread that owns its
//! emulator, resume ring and subscribers.
//!
//! Threads per session: the owner (emulator, ring, subscribers; the
//! `ghostty-vt` terminal is `!Send` and lives only here), a PTY reader, a PTY
//! writer and a child waiter. The reader never waits on clients: it only
//! waits for the owner to parse what it already read (a 1 MiB gate), so a
//! stalled client never slows the program.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use divider_proto::rpc::{
    self, AttachResult, DetachedNotice, ExitedNotice, ReportParams, ResizedNotice, Resume,
    SessionInfo, SessionState, StatusDetail, WaitUntil, method,
};
use divider_proto::{CHUNK, Frame, Message, Priority};
use ghostty_vt::{Event, Terminal};
use portable_pty::{CommandBuilder, PtySize, native_pty_system};

use crate::ring::{RING_BYTES, Ring};
use crate::status::hub::Hub;
use crate::status::scan::{self, Scanner};
use crate::status::{self as agent_status, Tracker};
use crate::{Outbox, log, now_ms, vt};

mod agent;
mod terminator;
pub use agent::{Helper, Reply};
use terminator::{Master, Terminator};

/// Unacknowledged output allowed in flight per subscriber.
pub const CREDIT_WINDOW: u64 = 512 * 1024;
/// Output the reader may queue ahead of the owner before it waits.
const READ_GATE_BYTES: usize = 1024 * 1024;
/// How long an exited program's last output may trail its exit status.
const EXIT_GRACE: Duration = Duration::from_millis(500);
/// SIGHUP first; SIGKILL if the program is still there after this.
const KILL_GRACE: Duration = Duration::from_secs(2);
/// A held-back possible probe prefix waits at most this long for the rest.
const FLUSH_AFTER: Duration = Duration::from_millis(20);
/// Status changes go to subscribers at most this often per session.
const PUBLISH_EVERY: Duration = Duration::from_millis(50);
/// Screen rules run this long after output (debounce).
const INFER_AFTER: Duration = Duration::from_millis(250);
/// The foreground process is checked on output at most this often…
const FG_ON_OUTPUT: Duration = Duration::from_millis(250);
/// …and at least this often while the program runs.
const FG_EVERY: Duration = Duration::from_secs(1);

/// The umask the daemon found at start (before tightening its own), given
/// to every session's program. Unset (tests, `--foreground`): inherited.
#[cfg(unix)]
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
    /// Extra environment (daemon socket, hook injection).
    pub env: Vec<(String, String)>,
    /// What to run instead of `command` (hook injection); `command` is
    /// what the session shows.
    pub exec: Option<Vec<String>>,
    /// Started from inside another session (spec 004).
    pub helper: Option<Helper>,
    /// Told this session's id when its program ends (the daemon ends its
    /// helpers).
    pub ended: Option<tokio::sync::mpsc::UnboundedSender<u64>>,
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
    /// An attachment is (not) what the owner is looking at.
    Focus {
        sub: u64,
        focused: bool,
    },
    /// `status.get`, answered by the owner on `out`.
    StatusGet {
        request_id: u64,
        out: Outbox,
    },
    /// `status.report` (a hook event), validated by the server.
    Hook(ReportParams),
    /// `session.send` (spec 004), validated by the server.
    Send {
        reply: Reply,
        text: String,
        force: bool,
        timeout: Duration,
    },
    /// `session.keys`.
    Keys {
        reply: Reply,
        keys: Vec<String>,
    },
    /// `session.read`.
    Read {
        reply: Reply,
        lines: Option<u32>,
    },
    /// `session.wait`.
    Wait {
        reply: Reply,
        until: WaitUntil,
        output: Option<String>,
        timeout: Duration,
    },
    /// A helper's report for this session's agent.
    Report {
        from: u64,
        text: String,
    },
}

/// The daemon's handle to a session.
pub struct Session {
    pub id: u64,
    tx: Sender<Cmd>,
    meta: Arc<Mutex<SessionInfo>>,
}

impl Session {
    pub fn spawn(spec: Spawn, hub: Arc<Hub>) -> std::io::Result<Session> {
        let size = PtySize {
            rows: spec.rows,
            cols: spec.cols,
            pixel_width: 0,
            pixel_height: 0,
        };
        // Never the system console host in place of the shipped ConPTY.
        #[cfg(windows)]
        crate::conpty::ensure().map_err(std::io::Error::other)?;
        let pty = native_pty_system()
            .openpty(size)
            .map_err(std::io::Error::other)?;
        let argv = spec.exec.as_ref().unwrap_or(&spec.command);
        let mut cmd = match argv.split_first() {
            None if cfg!(windows) => {
                CommandBuilder::new(windows_shell(std::env::var_os("PATH").as_deref()))
            }
            None => CommandBuilder::new_default_prog(),
            Some((prog, args)) => {
                let mut c = CommandBuilder::new(prog);
                c.args(args);
                c
            }
        };
        let start = spec
            .cwd
            .as_ref()
            .map(PathBuf::from)
            .or_else(crate::paths::home_dir);
        if let Some(dir) = &start {
            cmd.cwd(dir);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        // The daemon's emulator is Ghostty's (spec 003 FR-013).
        cmd.env("TERM_PROGRAM", "ghostty");
        cmd.env(
            "TERM_PROGRAM_VERSION",
            ghostty_vt::build_info::pinned_version(),
        );
        cmd.env("DIVIDER_SESSION", spec.id.to_string());
        for (k, v) in &spec.env {
            cmd.env(k, v);
        }
        // The daemon runs with umask 077; programs get the login's umask.
        #[cfg(unix)]
        cmd.umask(SESSION_UMASK.get().copied());
        let mut child = pty
            .slave
            .spawn_command(cmd)
            .map_err(std::io::Error::other)?;
        drop(pty.slave);
        let pid = child.process_id();
        let terminator = Terminator::new(pid);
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
            status: Default::default(),
            parent: spec.helper.as_ref().map(|h| h.parent),
            outlive: spec.helper.as_ref().is_some_and(|h| h.outlive),
            project: start.as_deref().map(project_of).unwrap_or_default(),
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
        let tracker = Tracker::new(&spec.command);
        let master = Some(pty.master);
        std::thread::Builder::new()
            .name(format!("session-{}", spec.id))
            .spawn(move || match vt::new_terminal(spec.cols, spec.rows) {
                Ok(term) => Owner {
                    term,
                    ring: Ring::new(RING_BYTES),
                    subs: Vec::new(),
                    input: input_tx,
                    master,
                    terminator,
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
                    scanner: Scanner::default(),
                    events: Vec::new(),
                    tracker,
                    hub,
                    flush_at: None,
                    publish_due: None,
                    last_publish: None,
                    infer_due: None,
                    fg_polled: None,
                    fg_pgid: None,
                    agent: agent::AgentIo::new(spec.helper),
                    ended: spec.ended,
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

    /// The owner's channel, for a helper's reports.
    pub fn sender(&self) -> Sender<Cmd> {
        self.tx.clone()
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
    /// The owner is looking at this attachment (spec 003 "viewed").
    focused: bool,
}

struct Owner {
    term: Terminal,
    ring: Ring,
    subs: Vec<Sub>,
    input: Sender<Vec<u8>>,
    /// `None` once a Windows hangup closed the pseudo console.
    master: Master,
    terminator: Terminator,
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
    scanner: Scanner,
    /// Scanner events of the chunk being processed (reused buffer).
    events: Vec<scan::Event>,
    tracker: Tracker,
    hub: Arc<Hub>,
    /// When held-back output is released.
    flush_at: Option<Instant>,
    /// When a coalesced status change is published.
    publish_due: Option<Instant>,
    last_publish: Option<Instant>,
    /// When the screen rules run next.
    infer_due: Option<Instant>,
    fg_polled: Option<Instant>,
    /// Foreground process group last looked at.
    fg_pgid: Option<i32>,
    /// Spec 004: sends, draft, waits, reports.
    agent: agent::AgentIo,
    ended: Option<tokio::sync::mpsc::UnboundedSender<u64>>,
}

impl Owner {
    fn run(mut self, rx: Receiver<Cmd>) {
        // Subscribers learn about the new session.
        self.publish_now();
        loop {
            let fg_due = (!self.finalized)
                .then(|| self.fg_polled.map_or_else(Instant::now, |t| t + FG_EVERY));
            let deadline = [
                self.exited_at
                    .filter(|_| !self.finalized)
                    .map(|t| t + EXIT_GRACE),
                self.killing,
                self.flush_at,
                self.publish_due,
                self.infer_due,
                fg_due,
                self.agent_deadline(),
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
            self.sync_status();
            self.pump_agent();
            if self.finalized && self.killing.is_some() {
                break;
            }
        }
        self.agent_end();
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
            Cmd::Output(data) => self.output(data),
            Cmd::Eof => {
                // Nothing follows: release held-back bytes as they are.
                let data = self.scanner.flush(&mut self.events);
                self.flush_at = None;
                self.feed(data);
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
                    self.agent.draft.input(&data);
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
                if self.exit.is_none() {
                    self.terminator.hangup(&mut self.master);
                }
                self.killing = Some(Instant::now() + KILL_GRACE);
                if self.finalized {
                    self.killing = Some(Instant::now());
                }
            }
            Cmd::Focus { sub, focused } => {
                if let Some(s) = self.subs.iter_mut().find(|s| s.id == sub) {
                    s.focused = focused;
                }
                self.update_attached();
            }
            Cmd::StatusGet { request_id, out } => {
                let detail = StatusDetail {
                    session: self.id(),
                    status: self.tracker.status().clone(),
                    records: self.tracker.records(),
                };
                let response = Message::Response {
                    id: request_id,
                    result: Ok(serde_json::to_value(detail).expect("serialize")),
                };
                if let Ok(frame) = rpc::control_frame(&response) {
                    let _ = out.send((Priority::Control, frame));
                }
            }
            Cmd::Hook(p) => self
                .tracker
                .hook(p.state, p.kind, p.message, p.agent, now_ms()),
            Cmd::Send {
                reply,
                text,
                force,
                timeout,
            } => self.send_text(reply, text, force, timeout),
            Cmd::Keys { reply, keys } => self.press_keys(reply, keys),
            Cmd::Read { reply, lines } => self.read(reply, lines),
            Cmd::Wait {
                reply,
                until,
                output,
                timeout,
            } => self.wait(reply, until, output, timeout),
            Cmd::Report { from, text } => self.take_report(from, text),
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if self.flush_at.is_some_and(|t| now >= t) {
            self.flush_at = None;
            let data = self.scanner.flush(&mut self.events);
            self.feed(data);
        }
        if self.infer_due.is_some_and(|t| now >= t) {
            self.infer_due = None;
            self.infer();
        }
        if !self.finalized && self.fg_polled.is_none_or(|t| now >= t + FG_EVERY) {
            self.poll_foreground();
        }
        if self.publish_due.is_some_and(|t| now >= t) {
            self.publish_due = None;
            self.publish_now();
        }
        if self
            .exited_at
            .is_some_and(|t| now >= t + EXIT_GRACE && !self.finalized)
        {
            // The program is gone but something still holds the PTY open.
            self.finalize();
        }
        if let Some(at) = self.killing
            && Instant::now() >= at
        {
            if !self.finalized {
                if self.exit.is_none() {
                    self.terminator.kill();
                }
                self.finalize();
            }
            self.killing = Some(Instant::now());
        }
    }

    fn output(&mut self, mut data: Vec<u8>) {
        {
            let (queued, cv) = &*self.gate;
            *queued.lock().expect("gate") -= data.len();
            cv.notify_one();
        }
        self.scanner.feed(&mut data, true, &mut self.events);
        self.flush_at = self
            .scanner
            .has_held()
            .then(|| Instant::now() + FLUSH_AFTER);
        self.feed(data);
        if self.fg_polled.is_none_or(|t| t.elapsed() >= FG_ON_OUTPUT) {
            self.poll_foreground();
        }
    }

    /// Processes scanned output: probe answers first (so they precede the
    /// emulator's answer to a following DA1, and any client's), then the
    /// output stream, then the status events.
    fn feed(&mut self, data: Vec<u8>) {
        let mut events = std::mem::take(&mut self.events);
        for _ in events.iter().filter(|e| **e == scan::Event::Probe) {
            let _ = self.input.send(scan::PROBE_ANSWER.to_vec());
        }
        if !data.is_empty() {
            self.ring.push(&data);
            self.term.vt_write(&data);
            self.agent.output(&data);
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
            let before = self.subs.len();
            self.subs.retain(|s| !s.out.is_closed());
            if self.subs.len() != before {
                self.update_attached();
            }
            if self.infer_due.is_none() && self.tracker.inference_agent().is_some() {
                self.infer_due = Some(Instant::now() + INFER_AFTER);
            }
        }
        let now = now_ms();
        for ev in events.drain(..) {
            match ev {
                scan::Event::Report(body) => self.tracker.report(&body, now),
                scan::Event::Prompt => self.tracker.drop_live(),
                scan::Event::Reset => self.tracker.reset(),
                scan::Event::Probe => {}
            }
        }
        self.events = events;
    }

    /// Which agent runs in the foreground (cached per process group).
    fn poll_foreground(&mut self) {
        self.fg_polled = Some(Instant::now());
        let Some(pgid) = agent_status::fg::leader(self.master.as_deref(), self.pid) else {
            return;
        };
        if self.fg_pgid == Some(pgid) {
            return;
        }
        self.fg_pgid = Some(pgid);
        let names = agent_status::fg::names(pgid);
        let agent = agent_status::agent_of(names.iter().map(String::as_str));
        self.tracker.set_process_agent(agent);
    }

    /// Screen rules for an identified agent that does not report.
    fn infer(&mut self) {
        let Some(rules) = self
            .tracker
            .inference_agent()
            .and_then(agent_status::rules::lookup)
        else {
            return;
        };
        let Ok(screen) = vt::screen_text(&self.term) else {
            return;
        };
        let title = self.term.title().unwrap_or_default().to_owned();
        let result = rules.evaluate(&screen, &title);
        self.tracker.infer(&rules.agent, result, now_ms());
    }

    /// Records a status change in the listing and publishes it, at most
    /// once per [`PUBLISH_EVERY`] (the latest state always goes out).
    fn sync_status(&mut self) {
        let Some(status) = self.tracker.changed(now_ms()) else {
            return;
        };
        self.meta.lock().expect("meta").status = status.clone();
        match self.last_publish {
            Some(t) if t.elapsed() < PUBLISH_EVERY => {
                self.publish_due.get_or_insert(t + PUBLISH_EVERY);
            }
            _ => self.publish_now(),
        }
    }

    fn publish_now(&mut self) {
        self.last_publish = Some(Instant::now());
        self.publish_due = None;
        let id = self.id();
        self.hub.publish(id, self.tracker.status());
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
            focused: false,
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
        if let Some(master) = &self.master {
            let _ = master.resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            });
        }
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
        // Working and blocked end with the program.
        self.tracker.drop_live();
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
        // Spec 004: the parent hears about it; the daemon ends our helpers.
        self.report_exit();
        if let Some(ended) = &self.ended {
            let _ = ended.send(self.id());
        }
    }

    fn update_attached(&mut self) {
        self.meta.lock().expect("meta").attached = self.subs.len() as u32;
        self.tracker
            .set_focused(self.subs.iter().any(|s| s.focused));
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

/// The repository root of `dir` (nearest ancestor holding `.git`, a
/// directory or a worktree's file), else `dir` itself (spec 005 spaces).
pub(crate) fn project_of(dir: &Path) -> String {
    dir.ancestors()
        .find(|a| !a.as_os_str().is_empty() && a.join(".git").exists())
        .unwrap_or(dir)
        .to_string_lossy()
        .into_owned()
}

/// A session without a command on Windows: the first `pwsh.exe` (a real
/// Windows executable) in an absolute `PATH` directory, else
/// `powershell.exe`, which every Windows has (as herdr and Windows Terminal
/// choose; portable-pty's default would be cmd).
pub fn windows_shell(path: Option<&std::ffi::OsStr>) -> PathBuf {
    path.into_iter()
        .flat_map(std::env::split_paths)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("pwsh.exe"))
        .find(|candidate| {
            let mut magic = [0u8; 2];
            std::fs::File::open(candidate)
                .and_then(|mut f| f.read_exact(&mut magic))
                .is_ok_and(|()| &magic == b"MZ")
        })
        .unwrap_or_else(|| PathBuf::from("powershell.exe"))
}

// The session tests run programs with `sh`; Windows sessions are verified
// on the owner's PC (specs/007 quickstart.md).
#[cfg(all(test, unix))]
mod tests;
