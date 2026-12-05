//! One language server process and its lifecycle (contracts/servers.md
//! "Start", "Run", "Stop", "Logs"): spawn in its own process group (Unix) or
//! job object (Windows), `initialize` within the limit, restarts with
//! backoff, `Failed` after too many exits, idle stop, graceful stop then
//! kill and reap. One task per server owns the process and the `Mux`;
//! streams talk to it through `Cmd`s.

use std::collections::{HashMap, VecDeque};
use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use divider_proto::fs::HostPlatform;
use divider_proto::lsp::{self, RESTARTS, ServerInfo, ServerState, Status};
use divider_proto::rpc::{RpcError, code};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

use super::framing;
use super::mux::{DaemonReq, Mux, Out, StreamRef};
use crate::log;

/// A server log is rotated at this size.
const LOG_MAX: u64 = 1024 * 1024;
/// Bytes of stderr kept for a `Failed` message.
const STDERR_TAIL: usize = 4096;

/// Lifecycle durations (tests shorten them).
#[derive(Debug, Clone)]
pub struct Timing {
    pub init: Duration,
    pub backoff: [Duration; 3],
    pub window: Duration,
    pub failed_retry: Duration,
    pub shutdown: Duration,
    pub exit: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            init: Duration::from_secs(lsp::INIT_TIMEOUT_SECS),
            backoff: [1, 5, 15].map(Duration::from_secs),
            window: Duration::from_secs(lsp::RESTART_WINDOW_SECS),
            failed_retry: Duration::from_secs(60),
            shutdown: Duration::from_secs(2),
            exit: Duration::from_secs(2),
        }
    }
}

/// What a server is started from.
pub struct Spec {
    pub id: u32,
    pub name: String,
    pub root: String,
    pub root_real: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(OsString, OsString)>,
    pub init_options: Value,
    pub settings: Value,
    pub languages: Vec<String>,
    pub log: Arc<ServerLog>,
    pub idle: Duration,
    pub timing: Timing,
    pub platform: HostPlatform,
}

pub enum Cmd {
    Attach {
        stream: StreamRef,
        tx: mpsc::UnboundedSender<ToStream>,
    },
    Client {
        stream: StreamRef,
        msg: Value,
        size: usize,
    },
    Detach {
        stream: StreamRef,
    },
    /// Stop gracefully within `grace` (default: shutdown + exit limits).
    Stop {
        reason: &'static str,
        grace: Option<Duration>,
        done: Option<oneshot::Sender<()>>,
    },
}

/// What a stream handler sends to its client.
#[derive(Debug)]
pub enum ToStream {
    Line(Vec<u8>),
    Fail(RpcError),
    End,
}

/// The server's state as the service and `lsp.list` see it.
#[derive(Debug, Default)]
pub struct Shared {
    pub state: ServerState,
    pub pid: Option<u32>,
    pub started_ms: u64,
    pub streams: u32,
    pub documents: u32,
    pub diagnostics: u32,
    pub message: Option<String>,
    pub idle_since: Option<Instant>,
    pub failed_at: Option<Instant>,
    /// Stopping or stopped: no new stream may attach.
    pub ended: bool,
}

/// A running (or failed) server, as the service keeps it.
pub struct Handle {
    pub id: u32,
    pub name: String,
    pub root: String,
    pub languages: Vec<String>,
    pub log_path: PathBuf,
    pub tx: mpsc::UnboundedSender<Cmd>,
    pub shared: Arc<Mutex<Shared>>,
}

impl Handle {
    pub fn info(&self) -> ServerInfo {
        let s = self.shared.lock().expect("server");
        ServerInfo {
            id: self.id,
            name: self.name.clone(),
            root: self.root.clone(),
            languages: self.languages.clone(),
            state: s.state,
            pid: s.pid,
            started_ms: s.started_ms,
            streams: s.streams,
            documents: s.documents,
            diagnostics: s.diagnostics,
            rss: s.pid.and_then(rss),
            message: s.message.clone(),
            log: Some(self.log_path.to_string_lossy().into_owned()),
        }
    }

    /// Takes streams (not failed, not stopping).
    pub fn usable(&self) -> bool {
        let s = self.shared.lock().expect("server");
        !s.ended && s.state != ServerState::Failed
    }

    /// Counts against `max_servers`.
    pub fn running(&self) -> bool {
        self.usable()
    }

    pub fn failed_at(&self) -> Option<Instant> {
        let s = self.shared.lock().expect("server");
        (s.state == ServerState::Failed)
            .then_some(s.failed_at)
            .flatten()
    }

    /// No stream attached since then.
    pub fn idle_since(&self) -> Option<Instant> {
        let s = self.shared.lock().expect("server");
        (s.streams == 0).then_some(s.idle_since).flatten()
    }

    /// Asks the server to stop; resolves when it is gone.
    pub async fn stop(&self, reason: &'static str, grace: Option<Duration>) {
        let (done, rx) = oneshot::channel();
        if self
            .tx
            .send(Cmd::Stop {
                reason,
                grace,
                done: Some(done),
            })
            .is_ok()
        {
            let _ = rx.await;
        }
    }
}

/// Resident memory of `pid` (Linux).
fn rss(pid: u32) -> Option<u64> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let line = s.lines().find(|l| l.starts_with("VmRSS:"))?;
    let kb: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

/// A server's log file (0600, rotated to `.1` at 1 MiB).
pub struct ServerLog {
    pub path: PathBuf,
    file: Mutex<Option<std::fs::File>>,
}

impl ServerLog {
    pub fn new(path: PathBuf) -> ServerLog {
        ServerLog {
            path,
            file: Mutex::new(None),
        }
    }

    pub fn append(&self, bytes: &[u8]) {
        let mut f = self.file.lock().expect("log");
        if f.is_none() {
            let mut o = std::fs::OpenOptions::new();
            o.create(true).append(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            *f = o.open(&self.path).ok();
        }
        let Some(file) = f.as_mut() else {
            return;
        };
        let _ = file.write_all(bytes);
        if file.metadata().is_ok_and(|m| m.len() >= LOG_MAX) {
            *f = None;
            let mut old = self.path.clone().into_os_string();
            old.push(".1");
            let _ = std::fs::rename(&self.path, old);
        }
    }

    /// A lifecycle line written by the daemon.
    pub fn line(&self, text: &str) {
        self.append(format!("{} [divider] {text}\n", crate::now_ms()).as_bytes());
    }
}

/// Starts the task of a new server; `on_end` runs when it ended (stopped
/// or failed).
pub fn spawn(spec: Spec, on_end: Box<dyn FnOnce() + Send>) -> Arc<Handle> {
    let (tx, rx) = mpsc::unbounded_channel();
    let shared = Arc::new(Mutex::new(Shared {
        started_ms: crate::now_ms(),
        ..Default::default()
    }));
    let handle = Arc::new(Handle {
        id: spec.id,
        name: spec.name.clone(),
        root: spec.root.clone(),
        languages: spec.languages.clone(),
        log_path: spec.log.path.clone(),
        tx,
        shared: shared.clone(),
    });
    let info = handle.clone();
    tokio::spawn(async move {
        let mut a = Actor::new(spec, shared, info);
        a.run(rx).await;
        on_end();
    });
    handle
}

enum ReadEv {
    Msg(Value),
    Oversize,
}

enum Phase {
    Starting { deadline: Instant },
    Ready,
    Restarting { at: Instant },
}

#[derive(PartialEq, Eq)]
enum Flow {
    Go,
    End,
}

struct Actor {
    spec: Spec,
    shared: Arc<Mutex<Shared>>,
    handle: Arc<Handle>,
    mux: Mux,
    streams: HashMap<StreamRef, mpsc::UnboundedSender<ToStream>>,
    phase: Phase,
    child: Option<tokio::process::Child>,
    reader: Option<mpsc::Receiver<ReadEv>>,
    writer: Option<mpsc::UnboundedSender<Vec<u8>>>,
    stderr_tail: Arc<Mutex<VecDeque<u8>>>,
    #[cfg(windows)]
    job: Option<crate::session::terminator::job::Job>,
    restarts: VecDeque<Instant>,
    restarted: bool,
    /// Why the process is about to count as exited (spawn or `initialize`
    /// failure), reported by the next exit handling.
    pending_exit: Option<String>,
    capabilities: Value,
    encoding: String,
    server_info: Option<Value>,
}

async fn next_read(r: &mut Option<mpsc::Receiver<ReadEv>>) -> Option<ReadEv> {
    match r {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

async fn next_exit(c: &mut Option<tokio::process::Child>) -> String {
    match c {
        Some(child) => match child.wait().await {
            Ok(s) => s.to_string(),
            Err(e) => e.to_string(),
        },
        None => std::future::pending().await,
    }
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at.into()).await,
        None => std::future::pending().await,
    }
}

fn line_of(v: &Value) -> Vec<u8> {
    let mut b = serde_json::to_vec(v).expect("serializes");
    b.push(b'\n');
    b
}

impl Actor {
    fn new(spec: Spec, shared: Arc<Mutex<Shared>>, handle: Arc<Handle>) -> Actor {
        let mux = Mux::new(
            spec.platform,
            &spec.root,
            &spec.root_real,
            spec.settings.clone(),
        );
        Actor {
            mux,
            shared,
            handle,
            streams: HashMap::new(),
            phase: Phase::Starting {
                deadline: Instant::now() + spec.timing.init,
            },
            child: None,
            reader: None,
            writer: None,
            stderr_tail: Arc::new(Mutex::new(VecDeque::new())),
            #[cfg(windows)]
            job: None,
            restarts: VecDeque::new(),
            restarted: false,
            pending_exit: None,
            capabilities: Value::Null,
            encoding: "utf-16".into(),
            server_info: None,
            spec,
        }
    }

    fn set_state(&self, state: ServerState) {
        self.shared.lock().expect("server").state = state;
    }

    fn sync_counts(&self) {
        let mut s = self.shared.lock().expect("server");
        s.streams = self.streams.len() as u32;
        s.documents = self.mux.documents() as u32;
        s.diagnostics = self.mux.diagnostics() as u32;
    }

    fn status(&self, state: ServerState, message: Option<String>, data: Option<Value>) -> Value {
        let ready = state == ServerState::Ready;
        let mut server = self.handle.info();
        server.state = state;
        let s = Status {
            state,
            server,
            capabilities: ready.then(|| self.capabilities.clone()),
            position_encoding: ready.then(|| self.encoding.clone()),
            server_info: if ready {
                self.server_info.clone()
            } else {
                None
            },
            restarted: ready && self.restarted,
            message,
            data,
        };
        json!({"jsonrpc": "2.0", "method": lsp::STATUS, "params": s})
    }

    fn current_status(&self) -> Value {
        let (state, message) = {
            let s = self.shared.lock().expect("server");
            (s.state, s.message.clone())
        };
        self.status(state, message, None)
    }

    async fn run(&mut self, mut rx: mpsc::UnboundedReceiver<Cmd>) {
        self.start();
        loop {
            self.flush();
            self.sync_counts();
            let wake = self.wake_at();
            let flow = tokio::select! {
                cmd = rx.recv() => match cmd {
                    None => {
                        self.stop("daemon exit", None).await;
                        Flow::End
                    }
                    Some(Cmd::Stop { reason, grace, done }) => {
                        self.stop(reason, grace).await;
                        if let Some(d) = done {
                            let _ = d.send(());
                        }
                        Flow::End
                    }
                    Some(c) => {
                        self.command(c);
                        Flow::Go
                    }
                },
                ev = next_read(&mut self.reader) => match ev {
                    Some(ev) => self.read_event(ev),
                    None => {
                        // Output ended: the exit follows.
                        self.reader = None;
                        Flow::Go
                    }
                },
                status = next_exit(&mut self.child) => {
                    self.child = None;
                    self.exited(&format!("exited ({status})")).await
                }
                () = sleep_until(wake) => self.timer().await,
            };
            if flow == Flow::End {
                self.flush();
                break;
            }
        }
        self.sync_counts();
    }

    fn wake_at(&self) -> Option<Instant> {
        let phase = match self.phase {
            Phase::Starting { deadline } => Some(deadline),
            Phase::Restarting { at } => Some(at),
            Phase::Ready => None,
        };
        let idle = self
            .streams
            .is_empty()
            .then(|| self.shared.lock().expect("server").idle_since)
            .flatten()
            .map(|t| t + self.spec.idle);
        match (phase, idle) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    async fn timer(&mut self) -> Flow {
        let now = Instant::now();
        let idle_due = self.streams.is_empty()
            && self
                .shared
                .lock()
                .expect("server")
                .idle_since
                .is_some_and(|t| now >= t + self.spec.idle);
        if idle_due {
            self.stop("idle", None).await;
            return Flow::End;
        }
        match self.phase {
            Phase::Starting { deadline } if now >= deadline => {
                self.kill().await;
                self.exited(&format!(
                    "did not initialize in {} s",
                    self.spec.timing.init.as_secs()
                ))
                .await
            }
            Phase::Restarting { at } if now >= at => {
                self.restarted = true;
                self.start();
                Flow::Go
            }
            _ => Flow::Go,
        }
    }

    /// Spawns the process and sends `initialize`.
    fn start(&mut self) {
        self.phase = Phase::Starting {
            deadline: Instant::now() + self.spec.timing.init,
        };
        self.set_state(ServerState::Starting);
        if self.restarted {
            let st = self.current_status();
            self.mux.broadcast(&st);
        }
        if let Err(e) = self.spawn_process() {
            log!("lsp: {} could not start: {e}", self.spec.name);
            self.spec.log.line(&format!("could not start: {e}"));
            // Counted as an exit at once (the timer fires now).
            self.phase = Phase::Starting {
                deadline: Instant::now(),
            };
            self.pending_exit = Some(format!("could not start: {e}"));
            return;
        }
        let root_uri = self.mux.root_uri().to_owned();
        let params = json!({
            "processId": std::process::id(),
            "clientInfo": {"name": "Divider", "version": divider_proto::VERSION},
            "rootUri": root_uri,
            "rootPath": self.spec.root,
            "workspaceFolders": [{"uri": root_uri, "name": self.root_name()}],
            "capabilities": lsp::client_capabilities(),
            "initializationOptions": self.spec.init_options,
        });
        self.mux
            .daemon_request("initialize", params, DaemonReq::Initialize);
    }

    fn root_name(&self) -> String {
        self.spec
            .root
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or("")
            .to_owned()
    }

    fn spawn_process(&mut self) -> std::io::Result<()> {
        let mut cmd = tokio::process::Command::new(&self.spec.program);
        cmd.args(&self.spec.args)
            .current_dir(&self.spec.root)
            .env_clear()
            .envs(self.spec.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        cmd.process_group(0);
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        let mut child = cmd.spawn()?;
        let pid = child.id().unwrap_or(0);
        #[cfg(windows)]
        {
            let job = crate::session::terminator::job::Job::new()?;
            job.assign(pid)?;
            self.job = Some(job);
        }
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let (wtx, mut wrx) = mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            let mut stdin = stdin;
            while let Some(b) = wrx.recv().await {
                if stdin.write_all(&b).await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });
        let (rtx, rrx) = mpsc::channel::<ReadEv>(256);
        let name = self.spec.name.clone();
        tokio::spawn(async move {
            let mut r = BufReader::new(stdout);
            loop {
                let ev = match framing::read(&mut r).await {
                    Ok(Some(framing::Read::Message(body))) => {
                        match serde_json::from_slice::<Value>(&body) {
                            Ok(v) if v.is_object() => ReadEv::Msg(v),
                            _ => {
                                log!("lsp: {name} sent a message that is not a JSON object");
                                continue;
                            }
                        }
                    }
                    Ok(Some(framing::Read::Oversize(n))) => {
                        log!("lsp: {name} sent a {n}-byte message; dropped");
                        ReadEv::Oversize
                    }
                    Ok(None) => break,
                    Err(e) => {
                        log!("lsp: {name}'s output is not LSP: {e}");
                        break;
                    }
                };
                if rtx.send(ev).await.is_err() {
                    break;
                }
            }
        });
        let log = self.spec.log.clone();
        let tail = self.stderr_tail.clone();
        tokio::spawn(async move {
            let mut stderr = stderr;
            let mut buf = vec![0; 8192];
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                log.append(&buf[..n]);
                let mut t = tail.lock().expect("tail");
                t.extend(&buf[..n]);
                let excess = t.len().saturating_sub(STDERR_TAIL);
                t.drain(..excess);
            }
        });
        self.spec
            .log
            .line(&format!("started pid {pid} in {}", self.spec.root));
        log!(
            "lsp: started {} (pid {pid}) in {}",
            self.spec.name,
            self.spec.root
        );
        {
            let mut s = self.shared.lock().expect("server");
            s.pid = Some(pid);
            s.started_ms = crate::now_ms();
        }
        self.child = Some(child);
        self.reader = Some(rrx);
        self.writer = Some(wtx);
        Ok(())
    }

    fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Attach { stream, tx } => {
                self.streams.insert(stream, tx);
                self.shared.lock().expect("server").idle_since = None;
                let st = self.current_status();
                self.mux.attach(stream, st);
            }
            Cmd::Client { stream, msg, size } => {
                self.mux.client(stream, msg, size, Instant::now());
            }
            Cmd::Detach { stream } => {
                self.mux.detach(stream);
                self.streams.remove(&stream);
                if self.streams.is_empty() {
                    self.shared.lock().expect("server").idle_since = Some(Instant::now());
                }
            }
            Cmd::Stop { .. } => unreachable!("handled by run"),
        }
    }

    fn read_event(&mut self, ev: ReadEv) -> Flow {
        let msg = match ev {
            ReadEv::Msg(m) => m,
            ReadEv::Oversize => {
                self.mux.server_oversize(None);
                return Flow::Go;
            }
        };
        match self.mux.server(msg, Instant::now()) {
            Some((DaemonReq::Initialize, Ok(result))) => self.initialized(result),
            Some((DaemonReq::Initialize, Err(e))) => {
                let m = e
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("error")
                    .to_owned();
                self.pending_exit = Some(format!("initialize failed: {m}"));
                // The process is killed by the next loop's exit handling.
                self.phase = Phase::Starting {
                    deadline: Instant::now(),
                };
            }
            Some((DaemonReq::Shutdown, _)) | None => {}
        }
        Flow::Go
    }

    fn initialized(&mut self, result: Value) {
        self.capabilities = result.get("capabilities").cloned().unwrap_or(json!({}));
        self.encoding = self
            .capabilities
            .get("positionEncoding")
            .and_then(Value::as_str)
            .unwrap_or("utf-16")
            .to_owned();
        self.server_info = result.get("serverInfo").cloned();
        self.mux.daemon_notify("initialized", json!({}));
        let settings = if self.spec.settings.is_null() {
            json!({})
        } else {
            self.spec.settings.clone()
        };
        self.mux.daemon_notify(
            "workspace/didChangeConfiguration",
            json!({"settings": settings}),
        );
        self.phase = Phase::Ready;
        self.set_state(ServerState::Ready);
        {
            let mut s = self.shared.lock().expect("server");
            s.message = None;
        }
        self.mux.set_ready();
        let st = self.status(ServerState::Ready, None, None);
        self.mux.broadcast(&st);
        self.spec.log.line("ready");
    }

    /// The process ended unexpectedly (or failed to start or initialize).
    async fn exited(&mut self, why: &str) -> Flow {
        let why = self.pending_exit.take().unwrap_or_else(|| why.to_owned());
        self.kill().await;
        self.spec.log.line(&why);
        log!("lsp: {} {why}", self.spec.name);
        let message = format!("{} exited; restarting", self.spec.name);
        self.mux.reset(&message);
        let now = Instant::now();
        let window = self.spec.timing.window;
        self.restarts
            .retain(|t| now.saturating_duration_since(*t) < window);
        if self.restarts.len() >= RESTARTS {
            return self.fail(&why);
        }
        self.restarts.push_back(now);
        let delay = self.spec.timing.backoff[self.restarts.len() - 1];
        self.phase = Phase::Restarting { at: now + delay };
        self.set_state(ServerState::Restarting);
        self.shared.lock().expect("server").message = Some(why.clone());
        let st = self.status(ServerState::Restarting, Some(message), None);
        self.mux.broadcast(&st);
        Flow::Go
    }

    fn fail(&mut self, why: &str) -> Flow {
        let stderr: Vec<u8> = self
            .stderr_tail
            .lock()
            .expect("tail")
            .iter()
            .copied()
            .collect();
        let stderr = String::from_utf8_lossy(&stderr).into_owned();
        let message = format!(
            "{} failed to start: {why}. See {}.",
            self.spec.name,
            self.spec.log.path.display()
        );
        {
            let mut s = self.shared.lock().expect("server");
            s.state = ServerState::Failed;
            s.failed_at = Some(Instant::now());
            s.message = Some(message.clone());
            s.pid = None;
        }
        let data = json!({"server": self.spec.name, "reason": why, "stderr": stderr});
        let st = self.status(ServerState::Failed, Some(message), Some(data));
        self.mux.broadcast(&st);
        self.flush();
        for tx in self.streams.values() {
            let _ = tx.send(ToStream::End);
        }
        self.spec.log.line(&format!("failed: {why}"));
        Flow::End
    }

    /// Kills the process group (job) and reaps the process.
    async fn kill(&mut self) {
        let pid = self.shared.lock().expect("server").pid;
        #[cfg(unix)]
        if let Some(pid) = pid.filter(|p| *p > 0) {
            // SAFETY: a signal to the group the server leads.
            unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) };
        }
        #[cfg(windows)]
        {
            let _ = pid;
            if let Some(job) = self.job.take() {
                job.terminate();
            }
        }
        if let Some(mut c) = self.child.take() {
            let _ = c.start_kill();
            let _ = c.wait().await;
        }
        self.reader = None;
        self.writer = None;
    }

    /// Stops gracefully: `shutdown`, `exit`, then kill and reap. Attached
    /// streams get status `stopped` and END.
    async fn stop(&mut self, reason: &str, grace: Option<Duration>) {
        self.shared.lock().expect("server").ended = true;
        self.set_state(ServerState::Stopping);
        let t = self.spec.timing.clone();
        let total = grace.unwrap_or(t.shutdown + t.exit);
        let start = Instant::now();
        let deadline = start + total;
        if self.child.is_some() {
            if self.mux.is_ready() {
                self.mux
                    .daemon_request("shutdown", Value::Null, DaemonReq::Shutdown);
                self.flush();
                let until = start + t.shutdown.min(total / 2);
                let _ = tokio::time::timeout_at(until.into(), async {
                    while let Some(ev) = next_read(&mut self.reader).await {
                        if let ReadEv::Msg(m) = ev
                            && let Some((DaemonReq::Shutdown, _)) =
                                self.mux.server(m, Instant::now())
                        {
                            return;
                        }
                    }
                })
                .await;
            }
            self.mux.daemon_notify("exit", Value::Null);
            self.flush();
            if let Some(c) = self.child.as_mut() {
                let _ = tokio::time::timeout_at(deadline.into(), c.wait()).await;
            }
            self.kill().await;
        }
        self.mux.reset(&format!("{} stopped", self.spec.name));
        self.set_state(ServerState::Stopped);
        {
            let mut s = self.shared.lock().expect("server");
            s.pid = None;
        }
        let st = self.status(ServerState::Stopped, None, None);
        self.mux.broadcast(&st);
        self.flush();
        for tx in self.streams.values() {
            let _ = tx.send(ToStream::End);
        }
        self.streams.clear();
        self.spec.log.line(&format!("stopped ({reason})"));
        log!(
            "lsp: stopped {} in {} ({reason}, {} ms)",
            self.spec.name,
            self.spec.root,
            start.elapsed().as_millis()
        );
    }

    /// Sends what the mux produced.
    fn flush(&mut self) {
        for o in self.mux.take() {
            match o {
                Out::Server(v) => {
                    if let Some(w) = &self.writer {
                        let body = serde_json::to_vec(&v).expect("serializes");
                        let _ = w.send(framing::encode(&body));
                    }
                }
                Out::Stream(s, v) => {
                    if let Some(tx) = self.streams.get(&s) {
                        let _ = tx.send(ToStream::Line(line_of(&v)));
                    }
                }
                Out::Fail(s, e) => {
                    if let Some(tx) = self.streams.get(&s) {
                        let _ = tx.send(ToStream::Fail(e));
                    }
                }
                Out::Log(text) => self.spec.log.line(&text),
            }
        }
    }
}

/// `LSP_START_FAILED` for a server that failed less than a minute ago.
pub fn failed_error(h: &Handle) -> RpcError {
    let message = h
        .shared
        .lock()
        .expect("server")
        .message
        .clone()
        .unwrap_or_else(|| format!("{} failed to start", h.name));
    RpcError::new(code::LSP_START_FAILED, message).with_data(
        json!({"server": h.name, "reason": "failed less than a minute ago", "stderr": ""}),
    )
}
