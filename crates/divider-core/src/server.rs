//! Client connections on the daemon's unix socket: frame I/O, the send
//! queue, and JSON-RPC dispatch to sessions.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use divider_proto::rpc::{
    self, AttachParams, CreateOptions, CreateParams, DetachParams, FocusParams, HelloParams,
    HelloResult, RenameParams, ReportParams, ResizeParams, RpcError, SessionInfo, SessionRef, code,
    method,
};
use divider_proto::{Frame, Message, PROTOCOL_VERSION, Priority, SendQueue};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

use crate::paths::Paths;
use crate::session::{Attach, Cmd, Session, Spawn};
use crate::status::hooks::{self, HookFiles};
use crate::status::hub::Hub;
use crate::{Outbox, log};

/// Largest terminal accepted from a client.
const MAX_DIM: u16 = 1000;
/// Bytes written per socket write when frames are queued back to back.
const WRITE_BATCH: usize = 256 * 1024;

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
}

impl Daemon {
    pub fn new(paths: Paths, lost_sessions: u32) -> Arc<Daemon> {
        let hooks = std::env::current_exe()
            .and_then(|exe| hooks::install(&paths, &exe))
            .inspect_err(|e| log!("Claude Code hooks unavailable: {e}"))
            .ok();
        Arc::new(Daemon {
            paths,
            lost_sessions,
            sessions: Mutex::new(BTreeMap::new()),
            next_session: AtomicU64::new(1),
            next_sub: AtomicU64::new(1),
            next_conn: AtomicU64::new(1),
            status: Arc::new(Hub::default()),
            hooks,
        })
    }

    pub async fn serve(self: Arc<Self>, listener: UnixListener) -> std::io::Result<()> {
        loop {
            let (stream, _) = listener.accept().await?;
            tokio::spawn(self.clone().connection(stream));
        }
    }

    async fn connection(self: Arc<Self>, stream: UnixStream) {
        let (mut rd, mut wr) = stream.into_split();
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
            _ => Err(RpcError::new(
                code::METHOD_NOT_FOUND,
                format!("unknown method {name}"),
            )),
        })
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
        let id = self.next_session.fetch_add(1, Ordering::Relaxed);
        let hooks_on = opts.hooks && hooks::enabled_in_config();
        let (mut env, exec) = hooks::session_setup(self.hooks.as_ref(), hooks_on, &p.command);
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
        self.save_live(&sessions);
        log!("session {id} killed");
        Ok(json!({}))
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
