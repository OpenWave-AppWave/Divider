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

use crate::history::files::SessionMeta;
use crate::history::journal::Journal;
use crate::ring::{RING_BYTES, Ring};
use crate::status::hub::Hub;
use crate::status::scan::{self, Scanner};
use crate::status::{self as agent_status, Tracker};
use crate::{Outbox, log, now_ms, vt};

mod agent;
pub(crate) mod pty;
pub(crate) mod terminator;
pub(crate) use agent::report_text;
pub use agent::{Helper, Reply};
use pty::Pty;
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
    /// Keys the session holds (spec 010), listed in `SessionInfo.keys`.
    pub keys: Vec<divider_proto::rpc::KeyBadge>,
    /// The history store and the journal's meta (`record` resolved), when
    /// history is usable (spec 019).
    pub history: Option<(Arc<crate::history::Store>, SessionMeta)>,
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
    /// `status.report` (a hook event), validated by the server. With an
    /// acknowledgement: a raised turn is published at once and its number
    /// sent back (spec 017 hook wait); `None` when the turn did not rise.
    Hook(
        ReportParams,
        Option<tokio::sync::oneshot::Sender<Option<u64>>>,
    ),
    /// `session.send` (spec 004), validated by the server.
    Send {
        reply: Reply,
        text: String,
        force: bool,
        timeout: Duration,
    },
    /// `session.paste` (spec 012): a paste without Enter.
    Paste {
        reply: Reply,
        text: String,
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
    /// `history.search`: this session's unrecorded on-screen hits (spec 019).
    HistoryScan {
        query: String,
        reply: tokio::sync::oneshot::Sender<(SessionMeta, Vec<divider_proto::history::Hit>)>,
    },
    /// `history.locate`.
    HistoryLocate {
        line: u64,
        reply: Reply,
    },
    /// `session.record`; `allowed` = the host setting permits recording.
    SetRecord {
        record: bool,
        allowed: bool,
        reply: Reply,
    },
    /// `history.forget` of this live session.
    HistoryForget {
        reply: Reply,
    },
    /// The session's Claude Code transcript (spec 014 report, D14).
    HistoryTranscript(divider_proto::history::SourceId),
    /// Spec 009 handover: stop, answer what cannot move, and hand back the
    /// session's state (the owner then waits for `Thaw` or `Release`).
    #[cfg(unix)]
    Freeze(Sender<Result<Frozen, String>>),
    /// The handover failed: continue as before.
    #[cfg(unix)]
    Thaw,
    /// The handover commits: drop the attachments, stay frozen until the
    /// exec (or a `Thaw` if the exec fails).
    #[cfg(unix)]
    Release,
    /// The reader stopped on request; everything it read was sent before.
    #[cfg(unix)]
    ReaderStopped,
    /// The program exited and waits to be reaped by the owner.
    #[cfg(unix)]
    Reap,
}

/// What a frozen owner hands back.
#[cfg(unix)]
pub enum Frozen {
    /// The session was being ended: it is now, nothing moves.
    Gone,
    Session(Box<Handed>, Saved),
}

/// The bytes of a frozen session: its resume ring and terminal snapshot.
#[cfg(unix)]
pub struct Saved {
    pub ring: Vec<u8>,
    pub snapshot: Vec<u8>,
}

/// Everything a session needs to continue in another build (spec 009
/// data-model.md "SessionState"); the ring and snapshot travel beside it.
#[cfg(unix)]
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Handed {
    pub info: SessionInfo,
    pub ring_start: u64,
    pub resized_at: u64,
    /// Absent once the session finished (program gone, output drained).
    pub master_fd: Option<i32>,
    pub pid: Option<u32>,
    /// The exit was seen (with its code); `None` while the program runs.
    pub exit: Option<Option<u32>>,
    pub eof: bool,
    pub finalized: bool,
    scanner: Scanner,
    tracker: Tracker,
    agent: agent::Bookkeeping,
    /// The journal (spec 019); absent from builds without history.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub history: Option<crate::history::journal::Handed>,
}

#[cfg(unix)]
impl Handed {
    /// The parent of a helper and whether it reports there.
    pub fn helper(&self) -> Option<(u64, bool)> {
        self.agent.helper()
    }
}

/// The daemon's handle to a session.
pub struct Session {
    pub id: u64,
    /// The program's process (usage discovery looks at its tree).
    pub pid: Option<u32>,
    tx: Sender<Cmd>,
    meta: Arc<Mutex<SessionInfo>>,
    /// The program's job object (Windows): port attribution asks it (spec 018).
    #[cfg(windows)]
    pub(crate) job: Option<Arc<terminator::job::Job>>,
}

/// How the program's exit is learned.
enum Wait {
    /// portable-pty's child (Windows): `wait` gives the code.
    #[cfg(windows)]
    Child(Box<dyn portable_pty::Child + Send + Sync>),
    /// Unix: wait without reaping; the owner reaps (spec 009 R4).
    #[cfg(unix)]
    Pid(u32),
    /// Nothing to wait for (exited before a handover, or no pid).
    #[cfg_attr(windows, allow(dead_code))]
    None,
}

/// The owner's state that differs between a new and a restored session.
struct Init {
    term: Terminal,
    ring: Ring,
    scanner: Scanner,
    tracker: Tracker,
    agent: agent::AgentIo,
    resized_at: u64,
    eof: bool,
    exit: Option<Option<u32>>,
    finalized: bool,
    journal: Option<JournalInit>,
}

/// How the owner's journal starts (spec 019).
enum JournalInit {
    New(Arc<crate::history::Store>, SessionMeta),
    #[cfg(unix)]
    Restored(
        Arc<crate::history::Store>,
        SessionMeta,
        crate::history::journal::Handed,
    ),
}

impl JournalInit {
    fn build(self, term: &Terminal) -> Journal {
        match self {
            JournalInit::New(store, meta) => Journal::new(store, term, meta),
            #[cfg(unix)]
            JournalInit::Restored(store, meta, h) => Journal::restore(store, term, meta, h),
        }
    }
}

/// The I/O threads' handles kept by the owner.
struct Io {
    master: Master,
    input: Sender<Vec<u8>>,
    /// The writer's answers to flush markers (empty input).
    flushed: Receiver<()>,
    gate: Arc<(Mutex<usize>, Condvar)>,
    #[cfg(unix)]
    reader: Option<ReaderCtl>,
}

/// Stops and restarts a Unix reader thread.
#[cfg(unix)]
struct ReaderCtl {
    waker: pty::Waker,
    resume: Sender<bool>,
}

impl Io {
    /// Starts the reader, writer and waiter threads of session `id`.
    fn start(
        id: u64,
        master: Pty,
        reader: Box<dyn Read + Send>,
        writer: Box<dyn Write + Send>,
        wait: Wait,
        tx: &Sender<Cmd>,
    ) -> std::io::Result<Io> {
        let gate = Arc::new((Mutex::new(0usize), Condvar::new()));
        #[cfg(unix)]
        let ctl = {
            let (waker, wake) = pty::waker()?;
            let (resume, resume_rx) = mpsc::channel();
            let fd = master.raw_fd();
            let (out_tx, gate_r) = (tx.clone(), gate.clone());
            std::thread::Builder::new()
                .name(format!("pty-read-{id}"))
                .spawn(move || read_loop(reader, fd, &wake, &resume_rx, &out_tx, &gate_r))?;
            ReaderCtl { waker, resume }
        };
        #[cfg(windows)]
        {
            let (out_tx, gate_r) = (tx.clone(), gate.clone());
            let mut reader = reader;
            std::thread::Builder::new()
                .name(format!("pty-read-{id}"))
                .spawn(move || {
                    let mut buf = vec![0u8; 64 * 1024];
                    loop {
                        let n = match reader.read(&mut buf) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        };
                        gate_wait(&gate_r, n);
                        if out_tx.send(Cmd::Output(buf[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                    let _ = out_tx.send(Cmd::Eof);
                })?;
        }

        let (input, input_rx) = mpsc::channel::<Vec<u8>>();
        let (flushed_tx, flushed) = mpsc::channel();
        let mut writer = writer;
        std::thread::Builder::new()
            .name(format!("pty-write-{id}"))
            .spawn(move || {
                for data in input_rx {
                    if data.is_empty() {
                        let _ = flushed_tx.send(());
                        continue;
                    }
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
        match wait {
            #[cfg(windows)]
            Wait::Child(mut child) => {
                std::thread::Builder::new()
                    .name(format!("pty-wait-{id}"))
                    .spawn(move || {
                        let code = child.wait().ok().map(|s| s.exit_code());
                        let _ = exit_tx.send(Cmd::Exited(code));
                    })?;
            }
            #[cfg(unix)]
            Wait::Pid(pid) => {
                std::thread::Builder::new()
                    .name(format!("pty-wait-{id}"))
                    .spawn(move || {
                        let cmd = if pty::wait_exit(pid as i32) {
                            Cmd::Reap
                        } else {
                            Cmd::Exited(None)
                        };
                        let _ = exit_tx.send(cmd);
                    })?;
            }
            Wait::None => {}
        }
        Ok(Io {
            master: Some(master),
            input,
            flushed,
            gate,
            #[cfg(unix)]
            reader: Some(ctl),
        })
    }

    /// No PTY any more (a finished session moved by a handover).
    #[cfg(unix)]
    fn none() -> Io {
        let (input, _) = mpsc::channel();
        let (_, flushed) = mpsc::channel();
        Io {
            master: None,
            input,
            flushed,
            gate: Arc::new((Mutex::new(0), Condvar::new())),
            reader: None,
        }
    }
}

/// Waits until the owner parsed enough of what was read, then counts `n`.
fn gate_wait(gate: &(Mutex<usize>, Condvar), n: usize) {
    let (queued, cv) = gate;
    let mut q = queued.lock().expect("gate");
    while *q >= READ_GATE_BYTES {
        q = cv.wait(q).expect("gate");
    }
    *q += n;
}

/// The Unix reader: waits for output or a stop request; a stop is
/// acknowledged with `ReaderStopped` after every chunk read before it.
#[cfg(unix)]
fn read_loop(
    mut reader: Box<dyn Read + Send>,
    fd: std::os::fd::RawFd,
    wake: &pty::WakeReader,
    resume: &Receiver<bool>,
    tx: &Sender<Cmd>,
    gate: &(Mutex<usize>, Condvar),
) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match pty::wait_readable(fd, wake) {
            Ok(pty::Ready::Woken) => {
                if tx.send(Cmd::ReaderStopped).is_err() {
                    return;
                }
                match resume.recv() {
                    Ok(true) => continue,
                    _ => return,
                }
            }
            Ok(pty::Ready::Output) => {}
            Err(_) => break,
        }
        let Some(n) = pty::read_chunk(&mut *reader, &mut buf) else {
            break;
        };
        gate_wait(gate, n);
        if tx.send(Cmd::Output(buf[..n].to_vec())).is_err() {
            return;
        }
    }
    let _ = tx.send(Cmd::Eof);
}

/// Environment strings zeroized on drop.
struct WipeOnDrop(Vec<(String, String)>);

impl Drop for WipeOnDrop {
    fn drop(&mut self) {
        for (_, v) in &mut self.0 {
            zeroize::Zeroize::zeroize(v);
        }
    }
}

impl Session {
    pub fn spawn(mut spec: Spawn, hub: Arc<Hub>) -> std::io::Result<Session> {
        // Env-mode key values and placeholders (spec 010) are wiped however
        // this returns; after the spawn they live only in the program.
        let env = WipeOnDrop(std::mem::take(&mut spec.env));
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
        let start = start_dir(spec.cwd.as_deref());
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
        for (k, v) in &env.0 {
            cmd.env(k, v);
        }
        // The daemon runs with umask 077; programs get the login's umask.
        #[cfg(unix)]
        cmd.umask(SESSION_UMASK.get().copied());
        let child = pty.slave.spawn_command(cmd);
        drop(env);
        let child = child.map_err(std::io::Error::other)?;
        drop(pty.slave);
        let pid = child.process_id();
        let reader = pty
            .master
            .try_clone_reader()
            .map_err(std::io::Error::other)?;
        let writer = pty.master.take_writer().map_err(std::io::Error::other)?;
        #[cfg(windows)]
        let wait = Wait::Child(child);
        #[cfg(unix)]
        let wait = {
            // Our own waiter reaps (spec 009 R4); the handle is not needed.
            drop(child);
            pid.map_or(Wait::None, Wait::Pid)
        };
        let now = now_ms();
        let meta = SessionInfo {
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
            instance: None,
            keys: spec.keys,
            remote: None,
            origin: None,
            last_input_ms: 0,
            record: spec.history.as_ref().is_some_and(|(_, m)| m.record),
            task: None,
        };
        let (tx, rx) = mpsc::channel();
        let io = Io::start(spec.id, Pty::Native(pty.master), reader, writer, wait, &tx)?;
        let tracker = Tracker::new(&spec.command);
        let (cols, rows, helper) = (spec.cols, spec.rows, spec.helper);
        let journal = spec
            .history
            .map(|(store, meta)| JournalInit::New(store, meta));
        let session = launch((tx, rx), meta, io, pid, hub, spec.ended, move || {
            Ok(Init {
                term: vt::new_terminal(cols, rows)?,
                ring: Ring::new(RING_BYTES),
                scanner: Scanner::default(),
                tracker,
                agent: agent::AgentIo::new(helper),
                resized_at: 0,
                eof: false,
                exit: None,
                finalized: false,
                journal,
            })
        })?;
        log!(
            "session {} started: {:?} pid {:?}",
            spec.id,
            spec.command,
            pid
        );
        Ok(session)
    }

    /// Continues sessions handed over by the previous build (spec 009):
    /// adopts each PTY master and program, restores the terminal from its
    /// snapshot, and rewires helpers to their restored parents.
    #[cfg(unix)]
    pub fn restore_all(
        sessions: Vec<(Handed, Saved)>,
        hub: &Arc<Hub>,
        ended: &tokio::sync::mpsc::UnboundedSender<u64>,
        history: Option<&Arc<crate::history::Store>>,
    ) -> std::io::Result<Vec<Session>> {
        let channels: Vec<(Sender<Cmd>, Receiver<Cmd>)> =
            sessions.iter().map(|_| mpsc::channel()).collect();
        let senders: std::collections::HashMap<u64, Sender<Cmd>> = sessions
            .iter()
            .zip(&channels)
            .map(|((s, _), (tx, _))| (s.info.id, tx.clone()))
            .collect();
        let mut out = Vec::with_capacity(sessions.len());
        for ((state, saved), chan) in sessions.into_iter().zip(channels) {
            let reports = state
                .helper()
                .filter(|(_, reports)| *reports)
                .and_then(|(parent, _)| senders.get(&parent).cloned());
            out.push(Self::restore(
                state,
                saved,
                reports,
                chan,
                hub.clone(),
                ended.clone(),
                history,
            )?);
        }
        Ok(out)
    }

    #[cfg(unix)]
    fn restore(
        state: Handed,
        saved: Saved,
        reports: Option<Sender<Cmd>>,
        (tx, rx): (Sender<Cmd>, Receiver<Cmd>),
        hub: Arc<Hub>,
        ended: tokio::sync::mpsc::UnboundedSender<u64>,
        history: Option<&Arc<crate::history::Store>>,
    ) -> std::io::Result<Session> {
        use std::os::fd::FromRawFd;
        let id = state.info.id;
        let io = match state.master_fd {
            Some(fd) => {
                pty::set_cloexec(fd, true)?;
                let reader = Box::new(pty::dup(fd)?);
                let writer = Box::new(pty::dup(fd)?);
                // SAFETY: the descriptor was inherited for this session alone.
                let master = Pty::Adopted(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) });
                let wait = match (state.exit, state.pid) {
                    (None, Some(pid)) => Wait::Pid(pid),
                    _ => Wait::None,
                };
                Io::start(id, master, reader, writer, wait, &tx)?
            }
            None => Io::none(),
        };
        let Handed {
            mut info,
            ring_start,
            resized_at,
            pid,
            exit,
            eof,
            finalized,
            scanner,
            tracker,
            agent,
            history: handed_history,
            ..
        } = state;
        info.attached = 0;
        // The journal continues where the previous build left it.
        let journal = match (history, handed_history) {
            (Some(store), Some(h)) => {
                let source = divider_proto::history::SourceId::session(&store.lineage, id);
                crate::history::files::read_meta(&store.journal_dir(&source))
                    .or_else(|| Some(crate::history::session_meta(store, &info, None, h.record)))
                    .map(|meta| JournalInit::Restored(store.clone(), meta, h))
            }
            _ => None,
        };
        info.record = journal.is_some() && info.record;
        let (cols, rows) = (info.cols, info.rows);
        launch((tx, rx), info, io, pid, hub, Some(ended), move || {
            let mut term = vt::new_terminal(cols, rows)?;
            term.vt_write(&saved.snapshot);
            // Answers to queries replayed from the snapshot go nowhere.
            for _ in term.events() {}
            Ok(Init {
                term,
                ring: Ring::from_parts(RING_BYTES, ring_start, &saved.ring),
                scanner,
                tracker,
                agent: agent::AgentIo::restore(agent, reports),
                resized_at,
                eof,
                exit,
                finalized,
                journal,
            })
        })
    }

    pub fn info(&self) -> SessionInfo {
        self.meta.lock().expect("meta").clone()
    }

    pub fn rename(&self, name: String) {
        self.meta.lock().expect("meta").name = name;
    }

    /// Who started the session from another host (spec 011), sanitised.
    pub fn set_origin(&self, origin: &str) {
        self.meta.lock().expect("meta").origin = Some(divider_proto::rpc::clean_origin(origin));
    }

    /// The tracker issue the session works on (spec 020).
    pub fn set_task(&self, task: divider_proto::task::TaskLink) {
        self.meta.lock().expect("meta").task = Some(task);
    }

    /// The keys the session now holds (after a revoke, spec 010).
    pub fn set_keys(&self, keys: Vec<divider_proto::rpc::KeyBadge>) {
        self.meta.lock().expect("meta").keys = keys;
    }

    /// Sends a command to the owner; a finished owner ignores it.
    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }

    /// Sends a command; `false` if the owner has ended.
    pub fn try_send(&self, cmd: Cmd) -> bool {
        self.tx.send(cmd).is_ok()
    }

    /// The owner's channel, for a helper's reports.
    pub fn sender(&self) -> Sender<Cmd> {
        self.tx.clone()
    }
}

/// Starts the owner thread; `init` runs on it (the emulator is `!Send`).
fn launch(
    (tx, rx): (Sender<Cmd>, Receiver<Cmd>),
    info: SessionInfo,
    io: Io,
    pid: Option<u32>,
    hub: Arc<Hub>,
    ended: Option<tokio::sync::mpsc::UnboundedSender<u64>>,
    init: impl FnOnce() -> Result<Init, ghostty_vt::Error> + Send + 'static,
) -> std::io::Result<Session> {
    let id = info.id;
    let meta = Arc::new(Mutex::new(info));
    let owner_meta = meta.clone();
    let terminator = Terminator::new(pid);
    #[cfg(windows)]
    let job = terminator.job();
    std::thread::Builder::new()
        .name(format!("session-{id}"))
        .spawn(move || match init() {
            Ok(init) => Owner {
                journal: init.journal.map(|j| j.build(&init.term)),
                term: init.term,
                ring: init.ring,
                subs: Vec::new(),
                input: io.input,
                flushed: io.flushed,
                master: io.master,
                terminator,
                pid,
                meta: owner_meta,
                gate: io.gate,
                #[cfg(unix)]
                reader: io.reader,
                eof: init.eof,
                exited_at: (init.exit.is_some() && !init.finalized).then(Instant::now),
                exit: init.exit,
                finalized: init.finalized,
                killing: None,
                active: None,
                resized_at: init.resized_at,
                flush_at: init
                    .scanner
                    .has_held()
                    .then(|| Instant::now() + FLUSH_AFTER),
                scanner: init.scanner,
                events: Vec::new(),
                tracker: init.tracker,
                hub,
                publish_due: None,
                last_publish: None,
                infer_due: None,
                fg_polled: None,
                fg_seen: None,
                agent: init.agent,
                ended,
                id,
                urls: crate::ports::url::UrlScanner::default(),
            }
            .run(rx),
            Err(e) => log!("session {id}: emulator: {e}"),
        })?;
    Ok(Session {
        id,
        pid,
        tx,
        meta,
        #[cfg(windows)]
        job,
    })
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
    /// Answers to input flush markers (a handover freeze, Unix).
    #[cfg_attr(windows, allow(dead_code))]
    flushed: Receiver<()>,
    /// `None` once a Windows hangup closed the pseudo console.
    master: Master,
    terminator: Terminator,
    pid: Option<u32>,
    meta: Arc<Mutex<SessionInfo>>,
    gate: Arc<(Mutex<usize>, Condvar)>,
    #[cfg(unix)]
    reader: Option<ReaderCtl>,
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
    /// Foreground process group last looked at, and its names.
    fg_seen: Option<(i32, Vec<String>)>,
    /// Spec 004: sends, draft, waits, reports.
    agent: agent::AgentIo,
    ended: Option<tokio::sync::mpsc::UnboundedSender<u64>>,
    id: u64,
    /// URLs in the output (spec 018); not handed over.
    urls: crate::ports::url::UrlScanner,
    /// The session's history journal (spec 019).
    journal: Option<Journal>,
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
                self.journal.as_ref().and_then(Journal::due),
            ]
            .into_iter()
            .flatten()
            .min();
            let cmd = match deadline {
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())),
            };
            match cmd {
                #[cfg(unix)]
                Ok(Cmd::Freeze(reply)) => {
                    if !self.freeze(&rx, &reply) {
                        break;
                    }
                }
                Ok(cmd) => self.handle(cmd),
                Err(RecvTimeoutError::Timeout) => self.tick(),
                Err(RecvTimeoutError::Disconnected) => break,
            }
            self.sync_status();
            self.pump_agent();
            self.note_journal();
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
                    DetachedNotice {
                        channel: s.channel,
                        reason: None,
                    },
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
                        DetachedNotice {
                            channel: s.channel,
                            reason: None,
                        },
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
                    let mut meta = self.meta.lock().expect("meta");
                    let now = now_ms();
                    meta.last_activity_ms = now;
                    meta.last_input_ms = now;
                    drop(meta);
                    self.agent.draft.input(&data);
                }
                if self.exit.is_none() && !data.is_empty() {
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
            Cmd::Hook(p, ack) => {
                let before = self.tracker.status().turn;
                self.tracker
                    .hook(p.state, p.kind, p.message, p.agent, now_ms());
                if let Some(ack) = ack {
                    self.sync_status();
                    let turn = self.tracker.status().turn;
                    let rose = turn > before;
                    if rose && self.publish_due.is_some() {
                        self.publish_now();
                    }
                    let _ = ack.send(rose.then_some(turn));
                }
            }
            Cmd::Send {
                reply,
                text,
                force,
                timeout,
            } => self.send_text(reply, text, force, timeout),
            Cmd::Paste { reply, text } => self.paste(reply, text),
            Cmd::Keys { reply, keys } => self.press_keys(reply, keys),
            Cmd::Read { reply, lines } => self.read(reply, lines),
            Cmd::Wait {
                reply,
                until,
                output,
                timeout,
            } => self.wait(reply, until, output, timeout),
            Cmd::Report { from, text } => self.take_report(from, text),
            Cmd::HistoryScan { query, reply } => {
                if let Some(j) = &self.journal {
                    let _ = reply.send((j.meta(), j.scan(&self.term, &query)));
                }
            }
            Cmd::HistoryLocate { line, reply } => {
                match self
                    .journal
                    .as_ref()
                    .and_then(|j| j.locate(&self.term, line))
                {
                    Some(rows_from_end) => reply.ok(divider_proto::history::LocateResult {
                        rows_from_end,
                        seq: self.ring.end(),
                    }),
                    None => reply.err(
                        rpc::code::LINE_GONE,
                        format!("line {line} is no longer in the session's scrollback"),
                    ),
                }
            }
            Cmd::SetRecord {
                record,
                allowed,
                reply,
            } => {
                let id = self.id;
                match &mut self.journal {
                    _ if self.finalized => reply.err(rpc::code::EXITED, "the session has exited"),
                    _ if record && !allowed => reply.err(
                        rpc::code::HISTORY_OFF,
                        "recording is turned off on this host ([history] record = false in settings.toml)",
                    ),
                    None => reply.err(rpc::code::HISTORY_OFF, "history is unavailable on this host"),
                    Some(j) => {
                        j.set_record(&mut self.term, record);
                        self.meta.lock().expect("meta").record = record;
                        reply.ok(divider_proto::history::RecordResult {
                            session: id,
                            record,
                        });
                    }
                }
            }
            Cmd::HistoryForget { reply } => match &mut self.journal {
                Some(j) => {
                    let bytes = j.forget(&mut self.term);
                    reply.ok(divider_proto::history::ForgetResult {
                        source: j.source.clone(),
                        bytes,
                    });
                }
                None => reply.err(rpc::code::NO_SUCH_SOURCE, "this session has no history"),
            },
            Cmd::HistoryTranscript(t) => {
                if let Some(j) = &mut self.journal {
                    let name = self.meta.lock().expect("meta").name.clone();
                    j.note(&name, None, Some(t));
                }
            }
            #[cfg(unix)]
            Cmd::Reap => {
                let code = self.pid.and_then(|pid| pty::reap(pid as i32)).flatten();
                self.handle(Cmd::Exited(code));
            }
            // Only meaningful while frozen (`freeze`).
            #[cfg(unix)]
            Cmd::Freeze(_) | Cmd::Thaw | Cmd::Release | Cmd::ReaderStopped => {}
        }
    }

    /// Spec 009 freeze (research R4). Returns `false` when the owner ends
    /// (a session being killed: it is ended now instead of moving).
    #[cfg(unix)]
    fn freeze(&mut self, rx: &Receiver<Cmd>, reply: &Sender<Result<Frozen, String>>) -> bool {
        if self.killing.is_some() {
            if !self.finalized {
                if self.exit.is_none() {
                    self.terminator.kill();
                }
                self.finalize();
            }
            let _ = reply.send(Ok(Frozen::Gone));
            return false;
        }
        self.agent_freeze();
        // Input already accepted reaches the program first.
        while self.flushed.try_recv().is_ok() {}
        if self.exit.is_none()
            && self.input.send(Vec::new()).is_ok()
            && self.flushed.recv_timeout(Duration::from_secs(1)).is_err()
        {
            log!(
                "session {}: the program did not read its input in time",
                self.id()
            );
        }
        // Stop the reader; process everything it read before stopping.
        let mut deferred = Vec::new();
        let mut stopped = false;
        if let Some(ctl) = &self.reader
            && !self.eof
        {
            ctl.waker.wake();
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(Cmd::ReaderStopped) => {
                        stopped = true;
                        break;
                    }
                    Ok(Cmd::Eof) => {
                        self.handle(Cmd::Eof);
                        break;
                    }
                    Ok(cmd @ (Cmd::Output(_) | Cmd::Exited(_) | Cmd::Reap)) => self.handle(cmd),
                    Ok(cmd) => deferred.push(cmd),
                    Err(_) => {
                        let _ =
                            reply.send(Err(format!("session {}: reader did not stop", self.id())));
                        return self.thaw(deferred, false);
                    }
                }
            }
        }
        // Journal lines are flushed before the state is taken (spec 019).
        let history = self.journal.as_mut().map(|j| j.handed(&mut self.term));
        let snapshot = match vt::vt_snapshot(&self.term) {
            Ok(s) => s,
            Err(e) => {
                let _ = reply.send(Err(format!("session {}: snapshot: {e}", self.id())));
                return self.thaw(deferred, stopped);
            }
        };
        let info = self.meta.lock().expect("meta").clone();
        let state = Handed {
            info,
            ring_start: self.ring.start(),
            resized_at: self.resized_at,
            master_fd: self
                .master
                .as_ref()
                .filter(|_| !(self.finalized && self.eof))
                .map(Pty::raw_fd),
            pid: self.pid,
            exit: self.exit,
            eof: self.eof,
            finalized: self.finalized,
            scanner: self.scanner.clone(),
            tracker: self.tracker.clone(),
            agent: self.agent.bookkeeping(),
            history,
        };
        let saved = Saved {
            ring: self.ring.bytes(),
            snapshot,
        };
        let _ = reply.send(Ok(Frozen::Session(Box::new(state), saved)));
        loop {
            match rx.recv() {
                Ok(Cmd::Thaw) => return self.thaw(deferred, stopped),
                Ok(Cmd::Release) => {
                    // Clients reconnect to the next build.
                    self.subs.clear();
                }
                Ok(cmd) => deferred.push(cmd),
                Err(_) => return false,
            }
        }
    }

    /// Continues after a failed handover: restart the reader, then handle
    /// what arrived meanwhile.
    #[cfg(unix)]
    fn thaw(&mut self, deferred: Vec<Cmd>, stopped: bool) -> bool {
        if stopped && let Some(ctl) = &self.reader {
            let _ = ctl.resume.send(true);
        }
        for cmd in deferred {
            self.handle(cmd);
        }
        true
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
        if let Some(j) = &mut self.journal {
            j.tick();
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
            match &mut self.journal {
                Some(j) => j.feed(&mut self.term, &data, |t, b| t.vt_write(b)),
                None => self.term.vt_write(&data),
            }
            self.agent.output(&data);
            if let Some(ports) = self.hub.ports() {
                let id = self.id;
                self.urls
                    .feed(&data, ports.names(), |port, url| ports.hint(id, port, url));
            }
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

    /// Which agent runs in the foreground (cached per process group and,
    /// on Unix, per name: a process keeps its pid across exec, so a job
    /// polled between its fork and its exec, or `exec claude`, is seen
    /// again once it runs the new program).
    fn poll_foreground(&mut self) {
        self.fg_polled = Some(Instant::now());
        let Some(pgid) = agent_status::fg::leader(self.master.as_ref(), self.pid) else {
            return;
        };
        #[cfg(not(windows))]
        let names = agent_status::fg::names(pgid);
        #[cfg(not(windows))]
        let same = |(p, n): &(i32, Vec<String>)| *p == pgid && *n == names;
        // Windows: every program is a new process; reading names takes a
        // process snapshot.
        #[cfg(windows)]
        let same = |(p, _): &(i32, Vec<String>)| *p == pgid;
        if self.fg_seen.as_ref().is_some_and(same) {
            return;
        }
        #[cfg(windows)]
        let names = agent_status::fg::names(pgid);
        let agent = agent_status::agent_of(names.iter().map(String::as_str));
        self.fg_seen = Some((pgid, names));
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
            let _ = master.resize(cols, rows);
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
        if let Some(j) = &mut self.journal {
            let reason = if self.killing.is_some() {
                divider_proto::history::EndReason::Killed
            } else {
                divider_proto::history::EndReason::Exited
            };
            j.end(&mut self.term, reason, code);
        }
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

    /// Name and agent changes reach the journal's meta (≤ 1 write/s).
    fn note_journal(&mut self) {
        if let Some(j) = &mut self.journal {
            let name = self.meta.lock().expect("meta").name.clone();
            j.note(&name, self.tracker.status().agent.as_deref(), None);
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

/// The folder a session starts in: `cwd`, else the home folder.
pub(crate) fn start_dir(cwd: Option<&str>) -> Option<PathBuf> {
    cwd.map(PathBuf::from).or_else(crate::paths::home_dir)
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
