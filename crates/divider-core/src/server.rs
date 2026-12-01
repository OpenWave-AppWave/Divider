//! Client connections on the daemon's unix socket: frame I/O, the send
//! queue, and JSON-RPC dispatch to sessions.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use divider_proto::rpc::{
    self, AttachParams, CreateOptions, CreateParams, DetachParams, FocusParams, HelloParams,
    HelloResult, KeysParams, LayoutKey, LayoutParams, LayoutResult, ReadParams, RenameParams,
    ReportParams, ResizeParams, RpcError, SendParams, SessionInfo, SessionRef, WaitParams,
    WaitUntil, code, method,
};
use divider_proto::{Frame, Message, PROTOCOL_VERSION, Priority, SendQueue};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use crate::paths::Paths;
use crate::session::{Attach, Cmd, Helper, Reply, Session, Spawn};
use crate::status::hooks::{self, HookFiles};
use crate::status::hub::Hub;
use crate::{Outbox, log};

/// Largest terminal accepted from a client.
const MAX_DIM: u16 = 1000;
/// Bytes written per socket write when frames are queued back to back.
const WRITE_BATCH: usize = 256 * 1024;
/// Spec 004 limits (contracts/rpc.md).
const MAX_SEND_TEXT: usize = 64 * 1024;
const SEND_TIMEOUT_MS: u64 = 60_000;
const MAX_SEND_TIMEOUT_MS: u64 = 600_000;
const MAX_KEYS: usize = 64;
const MAX_READ_LINES: u32 = 20_000;
const MAX_WAIT_OUTPUT: usize = 1024;
const WAIT_TIMEOUT_MS: u64 = 180_000;
const MAX_WAIT_TIMEOUT_MS: u64 = 86_400_000;

pub struct Daemon {
    paths: Paths,
    lost_sessions: u32,
    sessions: Mutex<BTreeMap<u64, Session>>,
    next_session: AtomicU64,
    next_sub: AtomicU64,
    next_conn: AtomicU64,
    /// Status subscriptions (spec 003).
    status: Arc<Hub>,
    /// Claude Code hook files, when they could be written.
    hooks: Option<HookFiles>,
    /// `divider`/`dv` for sessions' PATH (spec 004), when it could be made.
    bin: Option<PathBuf>,
    /// Sessions whose program ended: their helpers end too.
    ended: mpsc::UnboundedSender<u64>,
    ended_rx: Mutex<Option<mpsc::UnboundedReceiver<u64>>>,
}

impl Daemon {
    pub fn new(paths: Paths, lost_sessions: u32) -> Arc<Daemon> {
        let exe = std::env::current_exe();
        let hooks = exe
            .as_ref()
            .map_err(|e| std::io::Error::new(e.kind(), e.to_string()))
            .and_then(|exe| hooks::install(&paths, exe))
            .inspect_err(|e| log!("Claude Code hooks unavailable: {e}"))
            .ok();
        let bin = exe
            .as_ref()
            .map_err(|e| std::io::Error::new(e.kind(), e.to_string()))
            .and_then(|exe| install_bin(&paths, exe))
            .inspect_err(|e| log!("divider is not on sessions' PATH: {e}"))
            .ok();
        let (ended, ended_rx) = mpsc::unbounded_channel();
        Arc::new(Daemon {
            paths,
            lost_sessions,
            sessions: Mutex::new(BTreeMap::new()),
            next_session: AtomicU64::new(1),
            next_sub: AtomicU64::new(1),
            next_conn: AtomicU64::new(1),
            status: Arc::new(Hub::default()),
            hooks,
            bin,
            ended,
            ended_rx: Mutex::new(Some(ended_rx)),
        })
    }

    pub async fn serve(self: Arc<Self>, mut listener: crate::ipc::Listener) -> std::io::Result<()> {
        if let Some(mut rx) = self.ended_rx.lock().expect("ended").take() {
            let daemon = self.clone();
            tokio::spawn(async move {
                while let Some(id) = rx.recv().await {
                    daemon.end_helpers(id);
                }
            });
        }
        loop {
            let stream = listener.accept().await?;
            tokio::spawn(self.clone().connection(stream));
        }
    }

    async fn connection(self: Arc<Self>, stream: crate::ipc::Stream) {
        let (mut rd, mut wr) = crate::ipc::split(stream);
        let (out, mut queue_rx) = mpsc::unbounded_channel::<(Priority, Vec<u8>)>();
        let writer = tokio::spawn(async move {
            let mut queue = SendQueue::default();
            let mut batch = Vec::with_capacity(WRITE_BATCH);
            loop {
                if queue.is_empty() {
                    match queue_rx.recv().await {
                        Some((p, f)) => queue.push(p, f),
                        None => return,
                    }
                }
                while let Ok((p, f)) = queue_rx.try_recv() {
                    queue.push(p, f);
                }
                batch.clear();
                while batch.len() < WRITE_BATCH
                    && let Some(f) = queue.pop()
                {
                    batch.extend_from_slice(&f);
                }
                if wr.write_all(&batch).await.is_err() {
                    return;
                }
            }
        });

        let mut conn = Conn {
            id: self.next_conn.fetch_add(1, Ordering::Relaxed),
            out,
            hello: false,
            channels: HashMap::new(),
        };
        let mut buf = Vec::with_capacity(128 * 1024);
        let mut chunk = vec![0u8; 64 * 1024];
        'read: loop {
            let n = match rd.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            buf.extend_from_slice(&chunk[..n]);
            let mut used = 0;
            loop {
                match Frame::decode(&buf[used..]) {
                    Ok(Some((frame, len))) => {
                        used += len;
                        if !self.frame(&mut conn, frame) {
                            break 'read;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        log!("connection closed: {e}");
                        break 'read;
                    }
                }
            }
            buf.drain(..used);
        }
        self.status.unsubscribe(conn.id);
        for (session, sub) in conn.channels.into_values() {
            if let Some(s) = self.sessions.lock().expect("sessions").get(&session) {
                s.send(Cmd::Detach { sub });
            }
        }
        drop(conn.out);
        // Pending output for a gone peer is useless; stop writing.
        writer.abort();
    }

    /// Handles one frame; `false` closes the connection.
    fn frame(&self, conn: &mut Conn, frame: Frame) -> bool {
        match frame {
            Frame::Control(json) => match Message::decode(&json) {
                Ok(Message::Request { id, method, params }) => {
                    if let Some(result) = self.request(conn, id, &method, params) {
                        conn.send(Priority::Control, Message::Response { id, result });
                    }
                    true
                }
                Ok(Message::Notification { .. } | Message::Response { .. }) => true,
                Err(e) => {
                    log!("bad control message: {e}");
                    false
                }
            },
            Frame::Input { channel, data } => {
                self.route(conn, channel, |sub| Cmd::Input { sub, data });
                true
            }
            Frame::Ack { channel, seq } => {
                self.route(conn, channel, |sub| Cmd::Ack { sub, seq });
                true
            }
            Frame::Ping(token) => {
                let _ = conn.out.send((
                    Priority::Control,
                    Frame::Pong(token).to_bytes().expect("small"),
                ));
                true
            }
            Frame::Pong(_) => true,
            Frame::Output { .. } | Frame::Snapshot { .. } => {
                log!("client sent a daemon-only frame");
                false
            }
        }
    }

    fn route(&self, conn: &Conn, channel: u32, cmd: impl FnOnce(u64) -> Cmd) {
        if let Some(&(session, sub)) = conn.channels.get(&channel)
            && let Some(s) = self.sessions.lock().expect("sessions").get(&session)
        {
            s.send(cmd(sub));
        }
    }

    /// Answers a request, or `None` when the session answers it (attach).
    fn request(
        &self,
        conn: &mut Conn,
        id: u64,
        name: &str,
        params: Value,
    ) -> Option<Result<Value, RpcError>> {
        if name != method::HELLO && !conn.hello {
            return Some(Err(RpcError::new(
                code::INVALID_REQUEST,
                "send hello first",
            )));
        }
        Some(match name {
            method::HELLO => self.hello(conn, params),
            method::SESSION_LIST => Ok(json!(self.list())),
            method::SESSION_CREATE => {
                rpc::params(params.clone()).and_then(|p| self.create(p, rpc::params(params)?))
            }
            method::SESSION_RENAME => rpc::params(params).and_then(|p| self.rename(p)),
            method::SESSION_KILL => rpc::params(params).and_then(|p| self.kill(p)),
            method::SESSION_ATTACH => {
                match rpc::params(params).and_then(|p| self.attach(conn, id, p)) {
                    Ok(()) => return None,
                    Err(e) => Err(e),
                }
            }
            method::SESSION_DETACH => rpc::params(params).and_then(|p| self.detach(conn, p)),
            method::SESSION_RESIZE => rpc::params::<ResizeParams>(params).and_then(|p| {
                check_size(p.cols, p.rows)?;
                self.route(conn, p.channel, |sub| Cmd::Resize {
                    sub,
                    cols: p.cols,
                    rows: p.rows,
                });
                Ok(json!({}))
            }),
            method::SESSION_FOCUS => rpc::params::<FocusParams>(params).map(|p| {
                self.route(conn, p.channel, |sub| Cmd::Focus {
                    sub,
                    focused: p.focused,
                });
                json!({})
            }),
            method::STATUS_SUBSCRIBE => {
                self.status.subscribe(conn.id, &conn.out);
                Ok(json!({}))
            }
            method::STATUS_UNSUBSCRIBE => {
                self.status.unsubscribe(conn.id);
                Ok(json!({}))
            }
            method::STATUS_GET => match rpc::params::<SessionRef>(params)
                .and_then(|p| self.status_get(conn, id, &p.session))
            {
                Ok(()) => return None,
                Err(e) => Err(e),
            },
            method::STATUS_REPORT => rpc::params(params).and_then(|p| self.report(p)),
            method::SESSION_SEND => {
                match rpc::params::<SendParams>(params).and_then(|p| self.send_text(conn, id, p)) {
                    Ok(()) => return None,
                    Err(e) => Err(e),
                }
            }
            method::SESSION_KEYS => {
                match rpc::params::<KeysParams>(params).and_then(|p| self.keys(conn, id, p)) {
                    Ok(()) => return None,
                    Err(e) => Err(e),
                }
            }
            method::SESSION_READ => {
                match rpc::params::<ReadParams>(params).and_then(|p| self.read(conn, id, p)) {
                    Ok(()) => return None,
                    Err(e) => Err(e),
                }
            }
            method::SESSION_WAIT => {
                match rpc::params::<WaitParams>(params).and_then(|p| self.wait(conn, id, p)) {
                    Ok(()) => return None,
                    Err(e) => Err(e),
                }
            }
            method::LAYOUT_GET => rpc::params::<LayoutKey>(params).and_then(|p| {
                check_layout_key(&p.key)?;
                let layout = crate::layout::load(&self.paths.state, &p.key);
                Ok(json!(LayoutResult { key: p.key, layout }))
            }),
            method::LAYOUT_SET => rpc::params::<LayoutParams>(params).and_then(|p| {
                check_layout_key(&p.key)?;
                let bytes = serde_json::to_vec(&p.layout).expect("json value serializes");
                if bytes.len() > crate::layout::MAX_BYTES {
                    return Err(invalid(format!(
                        "layout is larger than {} bytes",
                        crate::layout::MAX_BYTES
                    )));
                }
                crate::layout::save(&self.paths.state, &p.key, &bytes)
                    .map(|()| json!({}))
                    .map_err(|e| {
                        RpcError::new(code::INTERNAL, format!("cannot save the layout: {e}"))
                    })
            }),
            _ => Err(RpcError::new(
                code::METHOD_NOT_FOUND,
                format!("unknown method {name}"),
            )),
        })
    }

    fn send_text(&self, conn: &Conn, id: u64, p: SendParams) -> Result<(), RpcError> {
        if p.text.len() > MAX_SEND_TEXT {
            return Err(invalid(format!(
                "text is longer than {MAX_SEND_TEXT} bytes"
            )));
        }
        let timeout = p.timeout_ms.unwrap_or(SEND_TIMEOUT_MS);
        if timeout > MAX_SEND_TIMEOUT_MS {
            return Err(invalid(format!(
                "timeout_ms is above {MAX_SEND_TIMEOUT_MS}"
            )));
        }
        self.to_owner(conn, id, &p.session, |reply| Cmd::Send {
            reply,
            text: p.text,
            force: p.force,
            timeout: Duration::from_millis(timeout),
        })
    }

    fn keys(&self, conn: &Conn, id: u64, p: KeysParams) -> Result<(), RpcError> {
        if p.keys.is_empty() || p.keys.len() > MAX_KEYS || p.keys.iter().any(|k| k.len() > 32) {
            return Err(invalid(format!(
                "give 1-{MAX_KEYS} keys of at most 32 bytes each"
            )));
        }
        self.to_owner(conn, id, &p.session, |reply| Cmd::Keys {
            reply,
            keys: p.keys,
        })
    }

    fn read(&self, conn: &Conn, id: u64, p: ReadParams) -> Result<(), RpcError> {
        if p.lines.is_some_and(|n| n > MAX_READ_LINES) {
            return Err(invalid(format!("lines is above {MAX_READ_LINES}")));
        }
        self.to_owner(conn, id, &p.session, |reply| Cmd::Read {
            reply,
            lines: p.lines,
        })
    }

    fn wait(&self, conn: &Conn, id: u64, p: WaitParams) -> Result<(), RpcError> {
        let timeout = p.timeout_ms.unwrap_or(WAIT_TIMEOUT_MS);
        if !(1..=MAX_WAIT_TIMEOUT_MS).contains(&timeout) {
            return Err(invalid(format!("timeout_ms is 1-{MAX_WAIT_TIMEOUT_MS}")));
        }
        match (p.until, &p.output) {
            (WaitUntil::Output, Some(o)) if (1..=MAX_WAIT_OUTPUT).contains(&o.len()) => {}
            (WaitUntil::Output, _) => {
                return Err(invalid(format!(
                    "until output needs output of 1-{MAX_WAIT_OUTPUT} bytes"
                )));
            }
            (_, Some(_)) => return Err(invalid("output is only for until output")),
            (_, None) => {}
        }
        self.to_owner(conn, id, &p.session, |reply| Cmd::Wait {
            reply,
            until: p.until,
            output: p.output,
            timeout: Duration::from_millis(timeout),
        })
    }

    /// A request the session's owner answers.
    fn to_owner(
        &self,
        conn: &Conn,
        request_id: u64,
        session: &str,
        cmd: impl FnOnce(Reply) -> Cmd,
    ) -> Result<(), RpcError> {
        let sessions = self.sessions.lock().expect("sessions");
        let id = self.find(&sessions, session)?;
        sessions[&id].send(cmd(Reply {
            request_id,
            out: conn.out.clone(),
        }));
        Ok(())
    }

    fn hello(&self, conn: &mut Conn, params: Value) -> Result<Value, RpcError> {
        let p: HelloParams = rpc::params(params)?;
        if p.protocol != PROTOCOL_VERSION {
            return Err(RpcError::new(
                code::PROTOCOL_MISMATCH,
                format!(
                    "daemon {} speaks protocol {PROTOCOL_VERSION}, client {} speaks {}",
                    self.paths.instance, p.client_version, p.protocol
                ),
            ));
        }
        conn.hello = true;
        log!("client {} connected", p.client_version);
        Ok(json!(HelloResult {
            protocol: PROTOCOL_VERSION,
            daemon_version: env!("CARGO_PKG_VERSION").into(),
            instance: self.paths.instance.clone(),
            pid: std::process::id(),
            lost_sessions: self.lost_sessions,
            other_daemons: crate::daemon::other_daemons(&self.paths),
            elevated: self.paths.elevated,
        }))
    }

    fn list(&self) -> Vec<SessionInfo> {
        self.sessions
            .lock()
            .expect("sessions")
            .values()
            .map(Session::info)
            .collect()
    }

    fn find(&self, sessions: &BTreeMap<u64, Session>, r: &str) -> Result<u64, RpcError> {
        if let Ok(id) = r.parse::<u64>()
            && sessions.contains_key(&id)
        {
            return Ok(id);
        }
        sessions
            .values()
            .find(|s| s.info().name == r)
            .map(|s| s.id)
            .ok_or_else(|| RpcError::new(code::NO_SUCH_SESSION, format!("no session {r:?}")))
    }

    fn create(&self, p: CreateParams, opts: CreateOptions) -> Result<Value, RpcError> {
        check_size(p.cols, p.rows)?;
        check_create_limits(&p)?;
        let mut sessions = self.sessions.lock().expect("sessions");
        if let Some(name) = &p.name {
            check_name(&sessions, name)?;
        }
        let settings = crate::settings::load();
        let helper = match opts.parent {
            None => None,
            Some(parent) => {
                let Some(p) = sessions.get(&parent) else {
                    return Err(invalid(format!("parent session {parent} does not exist")));
                };
                Some(Helper {
                    parent,
                    outlive: opts.outlive,
                    reports: (opts.report && settings.helpers.reports).then(|| p.sender()),
                })
            }
        };
        let id = self.next_session.fetch_add(1, Ordering::Relaxed);
        let hooks_on = opts.hooks && settings.status.claude_hooks;
        let (mut env, exec) = hooks::session_setup(self.hooks.as_ref(), hooks_on, &p.command);
        if let Some(bin) = &self.bin {
            // `divider` and `dv` first on PATH, hooks or not.
            match env.iter_mut().find(|(k, _)| k == "PATH") {
                Some((_, path)) => *path = hooks::prepend_path(bin, path),
                None => env.push((
                    "PATH".into(),
                    hooks::prepend_path(bin, &hooks::daemon_path()),
                )),
            }
        }
        env.push((
            "DIVIDER_SOCKET".into(),
            self.paths.socket.to_string_lossy().into_owned(),
        ));
        self.status.add(id);
        let session = Session::spawn(
            Spawn {
                id,
                name: p.name.unwrap_or_else(|| id.to_string()),
                command: p.command,
                cwd: p.cwd,
                cols: p.cols,
                rows: p.rows,
                env,
                exec,
                helper,
                ended: Some(self.ended.clone()),
            },
            self.status.clone(),
        )
        .map_err(|e| {
            self.status.remove(id);
            RpcError::new(code::SPAWN_FAILED, format!("cannot start the program: {e}"))
        })?;
        let info = session.info();
        sessions.insert(id, session);
        self.save_live(&sessions);
        Ok(json!(info))
    }

    /// `status.get`: the session's owner answers (it holds the records).
    fn status_get(&self, conn: &Conn, request_id: u64, r: &str) -> Result<(), RpcError> {
        let sessions = self.sessions.lock().expect("sessions");
        let id = self.find(&sessions, r)?;
        sessions[&id].send(Cmd::StatusGet {
            request_id,
            out: conn.out.clone(),
        });
        Ok(())
    }

    /// `status.report`: a hook event, checked at the trust boundary.
    fn report(&self, mut p: ReportParams) -> Result<Value, RpcError> {
        if let Some(m) = &p.message {
            let m: String = m.chars().filter(|c| !c.is_control()).collect();
            if m.len() > hooks::MAX_MESSAGE {
                return Err(RpcError::new(
                    code::INVALID_PARAMS,
                    format!("message is longer than {} bytes", hooks::MAX_MESSAGE),
                ));
            }
            p.message = Some(m).filter(|m| !m.is_empty());
        }
        if let Some(a) = &p.agent
            && (a.is_empty()
                || a.len() > 32
                || !a
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b)))
        {
            return Err(RpcError::new(
                code::INVALID_PARAMS,
                "agent has 1-32 characters of [A-Za-z0-9_.+-]",
            ));
        }
        let sessions = self.sessions.lock().expect("sessions");
        let id = self.find(&sessions, &p.session)?;
        sessions[&id].send(Cmd::Hook(p));
        Ok(json!({}))
    }

    fn rename(&self, p: RenameParams) -> Result<Value, RpcError> {
        let sessions = self.sessions.lock().expect("sessions");
        let id = self.find(&sessions, &p.session)?;
        if sessions[&id].info().name != p.name {
            check_name(&sessions, &p.name)?;
        }
        sessions[&id].rename(p.name);
        Ok(json!(sessions[&id].info()))
    }

    fn kill(&self, p: SessionRef) -> Result<Value, RpcError> {
        let mut sessions = self.sessions.lock().expect("sessions");
        let id = self.find(&sessions, &p.session)?;
        let session = sessions.remove(&id).expect("found");
        session.send(Cmd::Kill);
        self.status.remove(id);
        log!("session {id} killed");
        self.end_helpers_locked(&mut sessions, id);
        self.save_live(&sessions);
        Ok(json!({}))
    }

    /// Session `root` ended: kill and remove its helpers, recursively,
    /// except those started to outlive their parent (spec 004 R8).
    fn end_helpers(&self, root: u64) {
        let mut sessions = self.sessions.lock().expect("sessions");
        if self.end_helpers_locked(&mut sessions, root) {
            self.save_live(&sessions);
        }
    }

    fn end_helpers_locked(&self, sessions: &mut BTreeMap<u64, Session>, root: u64) -> bool {
        let infos: Vec<SessionInfo> = sessions.values().map(Session::info).collect();
        let doomed = subtree(infos.iter().map(|i| (i.id, i.parent, i.outlive)), root);
        for id in &doomed {
            if let Some(s) = sessions.remove(id) {
                s.send(Cmd::Kill);
                self.status.remove(*id);
                log!("session {id} ended with its parent");
            }
        }
        !doomed.is_empty()
    }

    fn attach(&self, conn: &mut Conn, request_id: u64, p: AttachParams) -> Result<(), RpcError> {
        check_size(p.cols, p.rows)?;
        if p.channel == 0 || conn.channels.contains_key(&p.channel) {
            return Err(RpcError::new(
                code::CHANNEL_IN_USE,
                format!("channel {} is in use", p.channel),
            ));
        }
        let sessions = self.sessions.lock().expect("sessions");
        let id = self.find(&sessions, &p.session)?;
        let sub = self.next_sub.fetch_add(1, Ordering::Relaxed);
        conn.channels.insert(p.channel, (id, sub));
        sessions[&id].send(Cmd::Attach(Attach {
            sub,
            request_id,
            channel: p.channel,
            cols: p.cols,
            rows: p.rows,
            last_seq: p.last_seq,
            visible: p.visible,
            out: conn.out.clone(),
        }));
        Ok(())
    }

    fn detach(&self, conn: &mut Conn, p: DetachParams) -> Result<Value, RpcError> {
        let sessions = self.sessions.lock().expect("sessions");
        match (p.channel, p.session) {
            (Some(channel), _) => {
                if let Some((session, sub)) = conn.channels.remove(&channel)
                    && let Some(s) = sessions.get(&session)
                {
                    s.send(Cmd::Detach { sub });
                }
            }
            (None, Some(r)) => {
                let id = self.find(&sessions, &r)?;
                sessions[&id].send(Cmd::DetachAll);
            }
            (None, None) => {
                return Err(RpcError::new(
                    code::INVALID_PARAMS,
                    "give channel or session",
                ));
            }
        }
        Ok(json!({}))
    }

    /// Records how many sessions exist, so a daemon started after a crash
    /// or reboot can report them as lost.
    fn save_live(&self, sessions: &BTreeMap<u64, Session>) {
        if let Err(e) = std::fs::write(&self.paths.live, sessions.len().to_string()) {
            log!("cannot write {}: {e}", self.paths.live.display());
        }
    }
}

/// The helpers below `root` that end with it: `(id, parent, outlive)` of
/// every session; stops at helpers that outlive their parent.
fn subtree(sessions: impl Iterator<Item = (u64, Option<u64>, bool)>, root: u64) -> Vec<u64> {
    let all: Vec<_> = sessions.collect();
    let mut out = Vec::new();
    let mut parents = vec![root];
    while let Some(p) = parents.pop() {
        for &(id, parent, outlive) in &all {
            if parent == Some(p) && !outlive && !out.contains(&id) {
                out.push(id);
                parents.push(id);
            }
        }
    }
    out
}

/// `run/<instance>/bin` with `divider` and, when no other `dv` is on PATH,
/// `dv` (`.exe` on Windows): put first on every session's PATH (spec 004
/// R11).
fn install_bin(paths: &Paths, exe: &Path) -> std::io::Result<PathBuf> {
    let bin = paths.run.join("bin");
    std::fs::create_dir_all(&bin)?;
    let name = |n: &str| bin.join(format!("{n}{}", std::env::consts::EXE_SUFFIX));
    place(exe, &name("divider"))?;
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dv = format!("dv{}", std::env::consts::EXE_SUFFIX);
    if crate::paths::on_path(&path, &dv, &[&bin]) {
        let _ = std::fs::remove_file(name("dv"));
    } else {
        place(exe, &name("dv"))?;
    }
    Ok(bin)
}

/// A symlink to the daemon's binary.
#[cfg(unix)]
fn place(exe: &Path, at: &Path) -> std::io::Result<()> {
    let _ = std::fs::remove_file(at);
    std::os::unix::fs::symlink(exe, at)
}

/// A hard link to the daemon's binary (symlinks need a privilege), a copy
/// across volumes. The directory is per instance, so an existing file is
/// already this binary (and cannot be replaced while a session runs it).
#[cfg(windows)]
fn place(exe: &Path, at: &Path) -> std::io::Result<()> {
    if at.exists() {
        return Ok(());
    }
    std::fs::hard_link(exe, at).or_else(|_| std::fs::copy(exe, at).map(drop))
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError::new(code::INVALID_PARAMS, message)
}

fn check_layout_key(key: &str) -> Result<(), RpcError> {
    if crate::layout::valid_key(key) {
        Ok(())
    } else {
        Err(invalid(format!(
            "bad layout key {key:?} (want [a-z0-9_-]{{1,32}})"
        )))
    }
}

struct Conn {
    id: u64,
    out: Outbox,
    hello: bool,
    /// channel → (session id, subscriber id)
    channels: HashMap<u32, (u64, u64)>,
}

impl Conn {
    fn send(&self, priority: Priority, msg: Message) {
        match rpc::control_frame(&msg) {
            Ok(frame) => {
                let _ = self.out.send((priority, frame));
            }
            Err(e) => log!("dropped an oversized control message: {e}"),
        }
    }
}

fn check_size(cols: u16, rows: u16) -> Result<(), RpcError> {
    if (1..=MAX_DIM).contains(&cols) && (1..=MAX_DIM).contains(&rows) {
        Ok(())
    } else {
        Err(RpcError::new(
            code::INVALID_PARAMS,
            format!("bad size {cols}x{rows}"),
        ))
    }
}

/// Bounds what a session stores and every `session.list` repeats, so
/// listing sessions fits in a frame.
const MAX_COMMAND_BYTES: usize = 16 * 1024;
const MAX_CWD_BYTES: usize = 4096;

fn check_create_limits(p: &CreateParams) -> Result<(), RpcError> {
    let command: usize = p.command.iter().map(|a| a.len() + 1).sum();
    if command > MAX_COMMAND_BYTES {
        return Err(RpcError::new(
            code::INVALID_PARAMS,
            format!("command is {command} bytes, the limit is {MAX_COMMAND_BYTES}"),
        ));
    }
    if p.cwd.as_ref().is_some_and(|c| c.len() > MAX_CWD_BYTES) {
        return Err(RpcError::new(
            code::INVALID_PARAMS,
            format!("cwd is longer than {MAX_CWD_BYTES} bytes"),
        ));
    }
    Ok(())
}

fn check_name(sessions: &BTreeMap<u64, Session>, name: &str) -> Result<(), RpcError> {
    if name.is_empty()
        || name.len() > 64
        || name.chars().any(char::is_control)
        || name.parse::<u64>().is_ok()
    {
        return Err(RpcError::new(
            code::INVALID_PARAMS,
            "a session name has 1-64 characters, no control characters, and is not a number",
        ));
    }
    if sessions.values().any(|s| s.info().name == name) {
        return Err(RpcError::new(
            code::NAME_TAKEN,
            format!("a session named {name:?} exists"),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers_end_with_their_parent_except_outliving_ones() {
        // 1 ─ 2 ─ 3
        //   └ 4 (outlives) ─ 5
        // 6 (unrelated)
        let all = [
            (1, None, false),
            (2, Some(1), false),
            (3, Some(2), false),
            (4, Some(1), true),
            (5, Some(4), false),
            (6, None, false),
        ];
        let mut doomed = subtree(all.into_iter(), 1);
        doomed.sort();
        assert_eq!(doomed, [2, 3]);
        assert_eq!(subtree(all.into_iter(), 4), [5]);
        assert!(subtree(all.into_iter(), 6).is_empty());
        // The root may already be gone (killed): its helpers still end.
        assert_eq!(subtree(all[1..].iter().copied(), 1).len(), 2);
    }
}
