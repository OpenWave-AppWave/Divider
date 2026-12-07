//! Sessions of another running daemon, shown through this one (spec 009
//! contracts/instances.md): Windows, where terminals cannot be handed
//! over, and Unix daemons that cannot hand over (pre-009 builds, a
//! refused handover, a newer build). One relay is a client connection to
//! the other daemon; ids and channels are mapped both ways, credit stays
//! end to end, nothing is buffered here.
//!
//! The same relay carries a daemon's host links (spec 011, `hostlink.rs`)
//! in *link mode*: over any byte stream, ids from the link's table (stable
//! across reconnects), nothing listed automatically, and a lost stream
//! detaches with `reason: "link"`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use divider_proto::rpc::{
    self, DetachReason, GrantRow, HelloParams, HelloResult, RemovedNotice, RpcError, SessionInfo,
    StatusEntry, StatusSnapshot, VaultGrantsParams, VaultGrantsResult, VaultRevokeParams,
    VaultRevokeResult, capability, code, method,
};
use divider_proto::stream::{self, OpenHeader, RecvWindow, SendCredit, close};
use divider_proto::{Frame, Message, PROTOCOL_VERSION, Priority, SendQueue};
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{Notify, mpsc, oneshot};

use crate::status::hub::Hub;
use crate::{Outbox, log};

/// How often the other daemon's list is fetched again (seq, activity).
const REFRESH_EVERY: Duration = Duration::from_secs(2);
/// Status events within this time cause one list refresh.
const REFRESH_DEBOUNCE: Duration = Duration::from_millis(100);
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// Task mutations may run git (worktree removal): spec 020.
const TASK_TIMEOUT: Duration = Duration::from_secs(90);
/// `client_version` prefix of a daemon's host link (spec 011 data-model).
pub const LINK_CLIENT: &str = "divider-link/";
/// An older relayed daemon empty this long is asked to retire, and asked
/// again this often (spec 013 contracts/rpc.md "Caller").
static RETIRE_AFTER_MS: AtomicU64 = AtomicU64::new(60_000);

/// Shortens the retire delay (tests).
#[cfg(any(test, feature = "testkit"))]
pub fn set_retire_after(after: Duration) {
    RETIRE_AFTER_MS.store(after.as_millis() as u64, Ordering::Relaxed);
}

fn retire_after() -> Duration {
    Duration::from_millis(RETIRE_AFTER_MS.load(Ordering::Relaxed))
}

/// What a host link does with the far daemon's sessions and events.
pub(crate) trait LinkHooks: Send + Sync {
    /// This daemon's id for the far session `far` (of the current lineage).
    fn local_id(&self, far: u64) -> u64;
    /// A far session as this daemon shows it (ids mapped, `remote` set).
    fn localize(&self, info: &mut SessionInfo);
    fn status(&self, entry: StatusEntry);
    /// This daemon's id for the far session `far` when it shows it (a
    /// cross-host helper).
    fn shown(&self, far: u64) -> Option<u64>;
    fn removed(&self, far: u64);
    fn listed(&self, list: Vec<SessionInfo>);
    /// The far list is wanted every few seconds (cross-host helpers).
    fn wants_list(&self) -> bool;
    /// The answer for requests pending when the stream ends.
    fn unreachable(&self) -> RpcError;
    /// A forwarded request answered with `HANDOVER`: retry after redialling.
    fn retry(&self, out: Outbox, id: u64, name: String, params: Value);
    fn gone(&self);
}

/// Instance relay (spec 009) or host link (spec 011).
pub(crate) enum Mode {
    Instance,
    Link(Weak<dyn LinkHooks>),
}

/// Where a relayed attachment's frames go.
struct Route {
    out: Outbox,
    channel: u32,
    priority: Priority,
    /// The client negotiated `hosts`: told why when the link drops.
    hosts: bool,
}

enum Pending {
    /// A client's request: answer it on `out` with `id`, ids mapped; host
    /// links keep the request to retry it after a far handover.
    Forward {
        out: Outbox,
        id: u64,
        retry: Option<(String, Value)>,
    },
    /// The relay's own request.
    Own(oneshot::Sender<Result<Value, RpcError>>),
    /// A list refresh.
    List,
    /// Nobody waits for the answer.
    Ignore,
}

#[derive(Default)]
struct State {
    /// Other daemon's id → ours, and back (instance mode).
    local_of: HashMap<u64, u64>,
    foreign_of: HashMap<u64, u64>,
    /// The other daemon's own sessions, mapped (by our id; instance mode).
    sessions: BTreeMap<u64, SessionInfo>,
    /// Relay channel → the client attachment it feeds.
    routes: HashMap<u32, Route>,
}

/// A connection to another daemon whose sessions this daemon shows.
pub struct Relay {
    pub instance: String,
    out: mpsc::UnboundedSender<(Priority, Vec<u8>)>,
    next_id: AtomicU64,
    next_channel: AtomicU32,
    pending: Mutex<HashMap<u64, Pending>>,
    state: Mutex<State>,
    hub: Arc<Hub>,
    /// The daemon's session id counter: relayed sessions get ids from it.
    ids: Arc<AtomicU64>,
    dead: AtomicBool,
    refresh_due: AtomicBool,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// The other daemon offers `vault` (spec 010): its grants are listed and
    /// revoked through this one.
    vault: AtomicBool,
    /// The other daemon serves tasks (spec 020).
    tasks_cap: AtomicBool,
    /// The other daemon offers `paste` and `streams` (spec 012).
    paste: AtomicBool,
    /// Streams this relay opened on the other daemon (spec 012 piping).
    far_streams: Mutex<HashMap<u32, Arc<FarEntry>>>,
    next_stream: AtomicU32,
    mode: Mode,
    /// The other daemon negotiated `retire` and is older than this build.
    retire: AtomicBool,
    /// Since when the other daemon has had no own sessions.
    empty_since: Mutex<Option<Instant>>,
    /// The last `daemon.retire` request.
    retire_asked: Mutex<Option<Instant>>,
    /// The other daemon's lineage (from `hello`): its checkpoint
    /// namespaces are `<lineage>-<far id>` (spec 017).
    far_lineage: Mutex<String>,
}

impl Relay {
    /// Connects to the daemon at `endpoint` (instance `instance`) and
    /// starts showing its sessions.
    pub async fn connect(
        instance: &str,
        endpoint: &Path,
        hub: Arc<Hub>,
        ids: Arc<AtomicU64>,
    ) -> std::io::Result<Arc<Relay>> {
        let stream = crate::ipc::connect(endpoint).await?;
        let (rd, wr) = tokio::io::split(stream);
        let (relay, _) = Relay::over(instance, rd, wr, hub, ids, Mode::Instance).await?;
        Ok(relay)
    }

    /// A relay over any byte stream to a daemon, after `hello`.
    pub(crate) async fn over(
        instance: &str,
        mut rd: impl AsyncRead + Send + Unpin + 'static,
        mut wr: impl AsyncWrite + Send + Unpin + 'static,
        hub: Arc<Hub>,
        ids: Arc<AtomicU64>,
        mode: Mode,
    ) -> std::io::Result<(Arc<Relay>, HelloResult)> {
        let (out, mut queue_rx) = mpsc::unbounded_channel::<(Priority, Vec<u8>)>();
        let relay = Arc::new(Relay {
            instance: instance.to_owned(),
            out,
            next_id: AtomicU64::new(1),
            next_channel: AtomicU32::new(1),
            pending: Mutex::new(HashMap::new()),
            state: Mutex::new(State::default()),
            hub,
            ids,
            dead: AtomicBool::new(false),
            refresh_due: AtomicBool::new(false),
            tasks: Mutex::new(Vec::new()),
            vault: AtomicBool::new(false),
            tasks_cap: AtomicBool::new(false),
            paste: AtomicBool::new(false),
            far_streams: Mutex::new(HashMap::new()),
            next_stream: AtomicU32::new(1),
            mode,
            retire: AtomicBool::new(false),
            empty_since: Mutex::new(None),
            retire_asked: Mutex::new(None),
            far_lineage: Mutex::new(String::new()),
        });
        let writer = tokio::spawn(async move {
            let mut queue = SendQueue::default();
            let mut batch = Vec::new();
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
                while batch.len() < 256 * 1024
                    && let Some(f) = queue.pop()
                {
                    batch.extend_from_slice(&f);
                }
                if wr.write_all(&batch).await.is_err() || wr.flush().await.is_err() {
                    return;
                }
            }
        });
        let weak = Arc::downgrade(&relay);
        let reader = tokio::spawn(async move {
            let mut buf = Vec::with_capacity(128 * 1024);
            let mut chunk = vec![0u8; 64 * 1024];
            'read: loop {
                let n = match rd.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                buf.extend_from_slice(&chunk[..n]);
                let mut used = 0;
                while let Ok(Some((frame, len))) = Frame::decode(&buf[used..]) {
                    used += len;
                    let Some(relay) = weak.upgrade() else {
                        break 'read;
                    };
                    relay.frame(frame);
                }
                if Frame::decode(&buf[used..]).is_err() {
                    break;
                }
                buf.drain(..used);
            }
            if let Some(relay) = weak.upgrade() {
                relay.gone();
            }
        });
        relay.tasks.lock().expect("tasks").extend([writer, reader]);
        let hello = relay.hello().await.inspect_err(|_| relay.stop())?;
        *relay.far_lineage.lock().expect("lineage") = hello.lineage.clone();
        relay
            .vault
            .store(hello.has(capability::VAULT), Ordering::Release);
        relay
            .tasks_cap
            .store(hello.has(capability::TASKS), Ordering::Release);
        relay.paste.store(
            hello.has(capability::PASTE) && hello.has(capability::STREAMS),
            Ordering::Release,
        );
        relay.retire.store(
            matches!(relay.mode, Mode::Instance)
                && hello.has(capability::RETIRE)
                && divider_proto::version::newer(
                    divider_proto::VERSION,
                    divider_proto::version::of_instance(instance),
                ),
            Ordering::Release,
        );
        // Usage of the other daemon's sessions (spec 014 contracts/rpc.md "Relay").
        let usage = hello.has(capability::USAGE);
        relay.request(
            method::STATUS_SUBSCRIBE,
            json!(divider_proto::rpc::StatusSubscribeParams { usage }),
            Pending::Ignore,
        );
        if matches!(relay.mode, Mode::Instance) {
            relay.refresh();
        }
        let weak = Arc::downgrade(&relay);
        let ticker = tokio::spawn(async move {
            loop {
                tokio::time::sleep(REFRESH_EVERY).await;
                match weak.upgrade() {
                    Some(r) if !r.is_dead() => {
                        if r.wants_list() {
                            r.refresh();
                        }
                        r.maybe_retire();
                    }
                    _ => return,
                }
            }
        });
        relay.tasks.lock().expect("tasks").push(ticker);
        if matches!(relay.mode, Mode::Instance) {
            log!("showing the sessions of daemon {instance}");
        }
        Ok((relay, hello))
    }

    fn link(&self) -> Option<Arc<dyn LinkHooks>> {
        match &self.mode {
            Mode::Instance => None,
            Mode::Link(w) => w.upgrade(),
        }
    }

    fn wants_list(&self) -> bool {
        match &self.mode {
            Mode::Instance => true,
            Mode::Link(w) => w.upgrade().is_some_and(|l| l.wants_list()),
        }
    }

    /// `hello`, falling back to protocol 1 for a pre-009 daemon.
    async fn hello(&self) -> std::io::Result<HelloResult> {
        let mut protocol = PROTOCOL_VERSION;
        let link = matches!(self.mode, Mode::Link(_));
        loop {
            let params = HelloParams {
                protocol,
                client_version: if link {
                    format!("{LINK_CLIENT}{}", divider_proto::VERSION)
                } else {
                    divider_proto::VERSION.into()
                },
                capabilities: match (protocol >= 2, link) {
                    (false, _) => Vec::new(),
                    (true, false) => [
                        capability::INSTANCES,
                        capability::VAULT,
                        capability::STREAMS,
                        capability::PASTE,
                        capability::RETIRE,
                        capability::USAGE,
                        capability::HISTORY,
                        capability::TASKS,
                    ]
                    .map(String::from)
                    .to_vec(),
                    (true, true) => [
                        capability::INSTANCES,
                        capability::HOSTS,
                        capability::STREAMS,
                        capability::PASTE,
                        capability::USAGE,
                        capability::HISTORY,
                    ]
                    .map(String::from)
                    .to_vec(),
                },
            };
            let (tx, rx) = oneshot::channel();
            self.request(method::HELLO, json!(params), Pending::Own(tx));
            let answer = tokio::time::timeout(HELLO_TIMEOUT, rx)
                .await
                .map_err(|_| std::io::Error::other("no hello answer"))?
                .map_err(|_| std::io::Error::other("connection closed during hello"))?;
            match answer {
                Ok(v) => {
                    return serde_json::from_value(v).map_err(std::io::Error::other);
                }
                Err(e) if e.code == code::PROTOCOL_MISMATCH && protocol > 1 => protocol = 1,
                Err(e) => return Err(std::io::Error::other(e.to_string())),
            }
        }
    }

    /// `(<far lineage>-<far id>, local id)` of every session shown
    /// (spec 017: live namespaces of other daemons).
    pub fn namespaces(&self) -> Vec<(String, u64)> {
        let lineage = self.far_lineage.lock().expect("lineage").clone();
        if lineage.is_empty() {
            return Vec::new();
        }
        let st = self.state.lock().expect("relay");
        st.foreign_of
            .iter()
            .map(|(&local, &far)| (format!("{lineage}-{far}"), local))
            .collect()
    }

    pub fn is_dead(&self) -> bool {
        self.dead.load(Ordering::Acquire)
    }

    pub fn has_vault(&self) -> bool {
        self.vault.load(Ordering::Acquire)
    }

    /// The other daemon serves tasks (spec 020).
    pub fn has_tasks(&self) -> bool {
        self.tasks_cap.load(Ordering::Acquire)
    }

    /// A task mutation for the other daemon (spec 020 contracts/rpc.md
    /// "Relay"): task ids are global; the answer's session id is mapped.
    pub(crate) async fn task_call(&self, name: &str, params: Value) -> Result<Value, RpcError> {
        let (tx, rx) = oneshot::channel();
        self.request(name, params, Pending::Own(tx));
        let mut v = tokio::time::timeout(TASK_TIMEOUT, rx)
            .await
            .map_err(|_| {
                RpcError::new(
                    code::INTERNAL,
                    format!("daemon {} did not answer", self.instance),
                )
            })?
            .map_err(|_| {
                RpcError::new(code::INTERNAL, format!("daemon {} is gone", self.instance))
            })??;
        if let Some(s) = v["task"]["session"].as_u64() {
            v["task"]["session"] = json!(self.local_session(s));
        }
        Ok(v)
    }

    /// This daemon's id for the other daemon's session `foreign`.
    pub(crate) fn local_session(&self, foreign: u64) -> u64 {
        let mut st = self.state.lock().expect("relay");
        self.local_id(&mut st, foreign)
    }

    /// The other daemon can receive pastes (spec 012).
    pub fn has_paste(&self) -> bool {
        self.paste.load(Ordering::Acquire)
    }

    /// Opens a stream of `kind` on the other daemon.
    pub(crate) fn open_stream(self: &Arc<Self>, kind: &str, params: Value) -> FarStream {
        let id = self.next_stream.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::unbounded_channel();
        let entry = Arc::new(FarEntry {
            tx,
            credit: Mutex::new(SendCredit::default()),
            wake: Notify::new(),
            accepted: AtomicBool::new(false),
            closed: AtomicBool::new(false),
        });
        self.far_streams
            .lock()
            .expect("far streams")
            .insert(id, entry.clone());
        let header = serde_json::to_vec(&OpenHeader {
            kind: kind.to_owned(),
            params,
        })
        .expect("header serializes");
        self.frame_out(
            Priority::Control,
            Frame::StreamOpen {
                stream: id,
                window: stream::DEFAULT_WINDOW,
                header,
            },
        );
        FarStream {
            relay: self.clone(),
            id,
            entry,
            rx,
            recv: RecvWindow::new(stream::DEFAULT_WINDOW),
            ended_out: false,
            ended_in: false,
        }
    }

    fn frame_out(&self, priority: Priority, frame: Frame) {
        if let Ok(bytes) = frame.to_bytes() {
            let _ = self.out.send((priority, bytes));
        }
    }

    /// A stream frame from the other daemon.
    fn stream_frame(&self, frame: Frame) {
        let mut map = self.far_streams.lock().expect("far streams");
        match frame {
            Frame::StreamOpen { stream, .. } => {
                drop(map);
                self.frame_out(
                    Priority::Control,
                    far_close(stream, close::REFUSED, "a relay offers no stream kinds"),
                );
            }
            Frame::StreamCredit { stream, grant } => {
                if let Some(e) = map.get(&stream) {
                    e.credit.lock().expect("credit").grant(grant);
                    e.accepted.store(true, Ordering::Release);
                    e.wake.notify_waiters();
                }
            }
            Frame::StreamData { stream, data } => {
                if let Some(e) = map.get(&stream) {
                    let _ = e.tx.send(FarEvent::Data(data));
                }
            }
            Frame::StreamClose {
                stream,
                code,
                message,
            } => {
                if code == close::END {
                    if let Some(e) = map.get(&stream) {
                        let _ = e.tx.send(FarEvent::End);
                    }
                } else if let Some(e) = map.remove(&stream) {
                    let message = String::from_utf8_lossy(&message).into_owned();
                    e.close(code, message);
                }
            }
            _ => {}
        }
    }

    /// Attachments currently routed through this relay.
    pub(crate) fn routes(&self) -> usize {
        self.state.lock().expect("relay").routes.len()
    }

    /// One request answered to the relay itself.
    pub(crate) async fn call(&self, name: &str, params: Value) -> Result<Value, RpcError> {
        let (tx, rx) = oneshot::channel();
        self.request(name, params, Pending::Own(tx));
        tokio::time::timeout(HELLO_TIMEOUT, rx)
            .await
            .map_err(|_| {
                RpcError::new(
                    code::INTERNAL,
                    format!("daemon {} did not answer", self.instance),
                )
            })?
            .map_err(|_| match self.link() {
                Some(l) => l.unreachable(),
                None => RpcError::new(code::INTERNAL, format!("daemon {} is gone", self.instance)),
            })?
    }

    /// The other daemon's grants (all, or of its session `foreign`), with
    /// session ids mapped to this daemon's.
    pub async fn vault_grants(&self, foreign: Option<u64>) -> Result<Vec<GrantRow>, RpcError> {
        let p = VaultGrantsParams {
            session: foreign.map(|f| f.to_string()),
        };
        let v = self
            .call(method::VAULT_GRANTS, serde_json::json!(p))
            .await?;
        let mut rows = rpc::params::<VaultGrantsResult>(v)?.grants;
        let mut st = self.state.lock().expect("relay");
        for r in &mut rows {
            r.session = self.local_id(&mut st, r.session);
            r.shared_with = r
                .shared_with
                .iter()
                .map(|s| self.local_id(&mut st, *s))
                .collect();
            r.instance = Some(self.instance.clone());
        }
        Ok(rows)
    }

    /// `vault.revoke` in the other daemon, session ids mapped.
    pub async fn vault_revoke(
        &self,
        foreign: Option<u64>,
        item: Option<&str>,
    ) -> Result<VaultRevokeResult, RpcError> {
        let p = VaultRevokeParams {
            session: foreign.map(|f| f.to_string()),
            item: item.map(str::to_owned),
        };
        let v = self
            .call(method::VAULT_REVOKE, serde_json::json!(p))
            .await?;
        let mut r = rpc::params::<VaultRevokeResult>(v)?;
        let mut st = self.state.lock().expect("relay");
        for row in &mut r.revoked {
            row.session = self.local_id(&mut st, row.session);
        }
        Ok(r)
    }

    /// Stops the relay (handover commit, shutdown).
    /// Asks an older daemon that has been empty for the retire delay to
    /// exit (spec 013), again after each delay while it stays.
    fn maybe_retire(self: &Arc<Self>) {
        if !self.retire.load(Ordering::Acquire) {
            return;
        }
        let after = retire_after();
        if !self
            .empty_since
            .lock()
            .expect("empty")
            .is_some_and(|t| t.elapsed() >= after)
        {
            return;
        }
        {
            let mut asked = self.retire_asked.lock().expect("asked");
            if asked.is_some_and(|t| t.elapsed() < after) {
                return;
            }
            *asked = Some(Instant::now());
        }
        let (tx, rx) = oneshot::channel();
        self.request(method::DAEMON_RETIRE, json!({}), Pending::Own(tx));
        let instance = self.instance.clone();
        tokio::spawn(async move {
            match rx.await {
                Ok(Ok(v)) => match serde_json::from_value::<rpc::RetireResult>(v) {
                    Ok(r) if r.retired => log!("daemon {instance} retires (empty and older)"),
                    Ok(r) => log!("daemon {instance} stays: {}", r.reason.unwrap_or_default()),
                    Err(e) => log!("daemon {instance}: bad retire answer: {e}"),
                },
                Ok(Err(e)) => log!("daemon {instance}: retire failed: {e}"),
                Err(_) => {}
            }
        });
    }

    pub fn stop(&self) {
        for t in self.tasks.lock().expect("tasks").drain(..) {
            t.abort();
        }
        self.gone();
    }

    fn request(&self, name: &str, params: Value, pending: Pending) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.pending.lock().expect("pending").insert(id, pending);
        self.send_message(&Message::request(id, name, params));
    }

    fn send_message(&self, msg: &Message) {
        if let Ok(frame) = rpc::control_frame(msg) {
            let _ = self.out.send((Priority::Control, frame));
        }
    }

    fn refresh(&self) {
        self.request(method::SESSION_LIST, json!({}), Pending::List);
    }

    /// The other daemon's sessions, as this daemon lists them.
    pub fn sessions(&self) -> Vec<SessionInfo> {
        self.state
            .lock()
            .expect("relay")
            .sessions
            .values()
            .cloned()
            .collect()
    }

    /// The other daemon's id of the session this daemon calls `r` (id or
    /// name), if it is one of this relay's.
    pub fn find(&self, r: &str) -> Option<u64> {
        let st = self.state.lock().expect("relay");
        if let Ok(id) = r.parse::<u64>()
            && st.sessions.contains_key(&id)
        {
            return st.foreign_of.get(&id).copied();
        }
        st.sessions
            .values()
            .find(|s| s.name == r)
            .and_then(|s| st.foreign_of.get(&s.id).copied())
    }

    /// Forwards a client's request about session `foreign` (its params'
    /// `session` is replaced); the answer goes back with ids mapped.
    pub fn forward(&self, out: &Outbox, id: u64, name: &str, mut params: Value, foreign: u64) {
        params["session"] = json!(foreign.to_string());
        let retry = matches!(self.mode, Mode::Link(_)).then(|| (name.to_owned(), params.clone()));
        self.request(
            name,
            params,
            Pending::Forward {
                out: out.clone(),
                id,
                retry,
            },
        );
    }

    /// Forwards `session.attach`; returns the relay channel the client's
    /// channel now maps to.
    #[allow(clippy::too_many_arguments)]
    pub fn attach(
        &self,
        out: &Outbox,
        id: u64,
        mut params: Value,
        foreign: u64,
        channel: u32,
        priority: Priority,
        hosts: bool,
    ) -> u32 {
        let relay_channel = self.next_channel.fetch_add(1, Ordering::Relaxed);
        self.state.lock().expect("relay").routes.insert(
            relay_channel,
            Route {
                out: out.clone(),
                channel,
                priority,
                hosts,
            },
        );
        params["channel"] = json!(relay_channel);
        params["session"] = json!(foreign.to_string());
        self.request(
            method::SESSION_ATTACH,
            params,
            Pending::Forward {
                out: out.clone(),
                id,
                retry: None,
            },
        );
        relay_channel
    }

    /// Input or an ack of a relayed attachment.
    pub fn frame_to(&self, frame: Frame) {
        if let Ok(bytes) = frame.to_bytes() {
            let priority = if matches!(frame, Frame::Input { .. }) {
                Priority::Input
            } else {
                Priority::Control
            };
            let _ = self.out.send((priority, bytes));
        }
    }

    /// A channel-scoped request (`session.resize`, `session.focus`,
    /// `session.detach {channel}`) for relay channel `channel`; nobody
    /// waits for the answer.
    pub fn channel_request(&self, name: &str, mut params: Value, channel: u32) {
        params["channel"] = json!(channel);
        if name == method::SESSION_DETACH {
            self.state.lock().expect("relay").routes.remove(&channel);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.send_message(&Message::request(id, name, params));
    }

    fn frame(&self, frame: Frame) {
        match frame {
            Frame::Control(json) => match Message::decode(&json) {
                Ok(Message::Response { id, result }) => self.response(id, result),
                Ok(Message::Notification { method, params }) => self.notification(&method, params),
                _ => {}
            },
            Frame::Output { channel, seq, data } => self.route(channel, |c| Frame::Output {
                channel: c,
                seq,
                data,
            }),
            Frame::Snapshot {
                channel,
                seq,
                last,
                data,
            } => self.route(channel, |c| Frame::Snapshot {
                channel: c,
                seq,
                last,
                data,
            }),
            Frame::Ping(token) => {
                if let Ok(bytes) = Frame::Pong(token).to_bytes() {
                    let _ = self.out.send((Priority::Control, bytes));
                }
            }
            f @ (Frame::StreamOpen { .. }
            | Frame::StreamCredit { .. }
            | Frame::StreamData { .. }
            | Frame::StreamClose { .. }) => self.stream_frame(f),
            _ => {}
        }
    }

    fn route(&self, channel: u32, frame: impl FnOnce(u32) -> Frame) {
        let st = self.state.lock().expect("relay");
        if let Some(r) = st.routes.get(&channel)
            && let Ok(bytes) = frame(r.channel).to_bytes()
        {
            let _ = r.out.send((r.priority, bytes));
        }
    }

    fn response(&self, id: u64, result: Result<Value, RpcError>) {
        let Some(pending) = self.pending.lock().expect("pending").remove(&id) else {
            return;
        };
        match pending {
            Pending::Own(tx) => {
                let _ = tx.send(result);
            }
            Pending::List => {
                if let Ok(list) = result.and_then(rpc::params::<Vec<SessionInfo>>) {
                    self.listed(list);
                }
            }
            Pending::Ignore => {}
            Pending::Forward { out, id, retry } => {
                if let (Err(e), Some((name, params)), Some(link)) = (&result, retry, self.link())
                    && e.code == code::HANDOVER
                {
                    link.retry(out, id, name, params);
                    return;
                }
                let result = result.map(|mut v| {
                    self.localize(&mut v);
                    v
                });
                if let Ok(frame) = rpc::control_frame(&Message::Response { id, result }) {
                    let _ = out.send((Priority::Control, frame));
                }
            }
        }
    }

    fn notification(&self, name: &str, params: Value) {
        let link = self.link();
        match name {
            method::STATUS_SNAPSHOT => {
                if let Ok(s) = serde_json::from_value::<StatusSnapshot>(params) {
                    for e in s.sessions {
                        self.status(link.as_deref(), e);
                    }
                }
                self.schedule_refresh();
            }
            method::STATUS_CHANGED => {
                if let Ok(e) = serde_json::from_value::<StatusEntry>(params) {
                    self.status(link.as_deref(), e);
                }
                self.schedule_refresh();
            }
            method::STATUS_REMOVED => {
                if let Ok(r) = serde_json::from_value::<RemovedNotice>(params) {
                    if let Some(link) = &link {
                        link.removed(r.session);
                        return;
                    }
                    let mut st = self.state.lock().expect("relay");
                    if let Some(local) = st.local_of.get(&r.session).copied()
                        && st.sessions.remove(&local).is_some()
                    {
                        self.hub.remove(local);
                    }
                }
            }
            method::USAGE_SNAPSHOT | method::USAGE_CHANGED => {
                if let Ok(c) = serde_json::from_value::<divider_proto::rpc::UsageChanged>(params) {
                    self.usage(link.as_deref(), c);
                }
            }
            method::SESSION_RESIZED | method::SESSION_EXITED | method::SESSION_DETACHED => {
                let channel = params["channel"].as_u64().unwrap_or(0) as u32;
                let mut st = self.state.lock().expect("relay");
                let route = if name == method::SESSION_DETACHED {
                    st.routes.remove(&channel)
                } else {
                    st.routes.get(&channel).map(|r| Route {
                        out: r.out.clone(),
                        channel: r.channel,
                        priority: r.priority,
                        hosts: r.hosts,
                    })
                };
                if let Some(r) = route {
                    let mut params = params;
                    params["channel"] = json!(r.channel);
                    if !r.hosts
                        && let Some(o) = params.as_object_mut()
                    {
                        o.remove("reason");
                    }
                    if let Ok(frame) = rpc::control_frame(&Message::Notification {
                        method: name.to_owned(),
                        params,
                    }) {
                        let _ = r.out.send((r.priority, frame));
                    }
                }
            }
            _ => {}
        }
    }

    /// A status change of the other daemon's session `e.session`.
    fn status(&self, link: Option<&dyn LinkHooks>, e: StatusEntry) {
        if let Some(link) = link {
            link.status(e);
            return;
        }
        let mut st = self.state.lock().expect("relay");
        let Some(local) = st.local_of.get(&e.session).copied() else {
            return;
        };
        if let Some(info) = st.sessions.get_mut(&local) {
            info.status = e.status.clone();
            self.hub.publish(local, &e.status);
        }
    }

    /// Usage records of the other daemon: sessions with ids mapped (only
    /// those this daemon shows); accounts only from a same-host instance.
    fn usage(&self, link: Option<&dyn LinkHooks>, c: divider_proto::rpc::UsageChanged) {
        let mut sessions = Vec::new();
        {
            let st = self.state.lock().expect("relay");
            for mut s in c.sessions {
                let local = match link {
                    Some(l) => l.shown(s.session),
                    None => st
                        .local_of
                        .get(&s.session)
                        .copied()
                        .filter(|l| st.sessions.contains_key(l)),
                };
                if let Some(local) = local {
                    s.session = local;
                    sessions.push(s);
                }
            }
        }
        let accounts = if link.is_some() {
            Vec::new()
        } else {
            c.accounts
        };
        if !sessions.is_empty() || !accounts.is_empty() {
            self.hub
                .usage_event(crate::usage::Event::Relayed { sessions, accounts });
        }
    }

    fn schedule_refresh(&self) {
        if !self.wants_list() || self.refresh_due.swap(true, Ordering::AcqRel) {
            return;
        }
        // Queued after the debounce; the flag clears when a list arrives.
        let out = self.out.clone();
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.pending
            .lock()
            .expect("pending")
            .insert(id, Pending::List);
        let frame = rpc::control_frame(&Message::request(id, method::SESSION_LIST, json!({})));
        tokio::spawn(async move {
            tokio::time::sleep(REFRESH_DEBOUNCE).await;
            if let Ok(f) = frame {
                let _ = out.send((Priority::Control, f));
            }
        });
    }

    /// A fresh list of the other daemon's sessions.
    fn listed(&self, list: Vec<SessionInfo>) {
        self.refresh_due.store(false, Ordering::Release);
        if let Some(link) = self.link() {
            link.listed(list);
            return;
        }
        let mut st = self.state.lock().expect("relay");
        // Only its own sessions: those it relays itself are skipped.
        let own: Vec<SessionInfo> = list.into_iter().filter(|s| s.instance.is_none()).collect();
        let present: HashSet<u64> = own.iter().map(|s| s.id).collect();
        let gone: Vec<u64> = st
            .sessions
            .keys()
            .copied()
            .filter(|local| {
                !st.foreign_of
                    .get(local)
                    .is_some_and(|f| present.contains(f))
            })
            .collect();
        for local in gone {
            st.sessions.remove(&local);
            self.hub.remove(local);
        }
        {
            let mut since = self.empty_since.lock().expect("empty");
            match (own.is_empty(), *since) {
                (true, None) => *since = Some(Instant::now()),
                (false, Some(_)) => *since = None,
                _ => {}
            }
        }
        for mut info in own {
            let fresh = !st.local_of.contains_key(&info.id);
            let local = self.local_id(&mut st, info.id);
            info.id = local;
            info.parent = info.parent.map(|p| self.local_id(&mut st, p));
            info.instance = Some(self.instance.clone());
            if fresh || !st.sessions.contains_key(&local) {
                self.hub.add(local);
                self.hub.publish(local, &info.status);
            }
            st.sessions.insert(local, info);
        }
    }

    /// The other daemon's listed sessions: its id → ours (spec 018 port
    /// attribution through the environment marker).
    pub(crate) fn local_ids(&self) -> HashMap<u64, u64> {
        let st = self.state.lock().expect("relay");
        st.sessions
            .keys()
            .filter_map(|l| Some((*st.foreign_of.get(l)?, *l)))
            .collect()
    }

    fn local_id(&self, st: &mut State, foreign: u64) -> u64 {
        if let Some(link) = self.link() {
            return link.local_id(foreign);
        }
        if let Some(&l) = st.local_of.get(&foreign) {
            return l;
        }
        let l = self.ids.fetch_add(1, Ordering::Relaxed);
        st.local_of.insert(foreign, l);
        st.foreign_of.insert(l, foreign);
        l
    }

    /// Maps the other daemon's session ids in a result to ours.
    fn localize(&self, v: &mut Value) {
        let link = self.link();
        let mut st = self.state.lock().expect("relay");
        let info = |st: &mut State, v: &mut Value| {
            if let Some(link) = &link {
                if let Ok(mut i) = serde_json::from_value::<SessionInfo>(v.clone()) {
                    link.localize(&mut i);
                    *v = json!(i);
                }
                return;
            }
            if let Some(id) = v["id"].as_u64() {
                v["id"] = json!(self.local_id(st, id));
            }
            if let Some(p) = v["parent"].as_u64() {
                v["parent"] = json!(self.local_id(st, p));
            }
            v["instance"] = json!(self.instance);
        };
        match &v["session"] {
            Value::Number(n) => {
                if let Some(id) = n.as_u64() {
                    v["session"] = json!(self.local_id(&mut st, id));
                }
            }
            Value::Object(_) => info(&mut st, &mut v["session"]),
            _ => {
                if v.get("command").is_some() && v.get("id").is_some() {
                    info(&mut st, v);
                }
            }
        }
    }

    /// The connection ended: its sessions disappear, attachments detach.
    fn gone(&self) {
        if self.dead.swap(true, Ordering::AcqRel) {
            return;
        }
        let link = self.link();
        let mut st = self.state.lock().expect("relay");
        for local in std::mem::take(&mut st.sessions).into_keys() {
            self.hub.remove(local);
        }
        for (_, r) in st.routes.drain() {
            let msg = Message::notification(
                method::SESSION_DETACHED,
                rpc::DetachedNotice {
                    channel: r.channel,
                    reason: (link.is_some() && r.hosts).then_some(DetachReason::Link),
                },
            );
            if let Ok(frame) = rpc::control_frame(&msg) {
                let _ = r.out.send((r.priority, frame));
            }
        }
        drop(st);
        for (_, e) in self.far_streams.lock().expect("far streams").drain() {
            e.close(close::ERROR, format!("{} disconnected", self.instance));
        }
        for (_, p) in self.pending.lock().expect("pending").drain() {
            if let Pending::Forward { out, id, .. } = p {
                let result = Err(match &link {
                    Some(l) => l.unreachable(),
                    None => RpcError::new(
                        code::NO_SUCH_SESSION,
                        format!("daemon {} stopped", self.instance),
                    ),
                });
                if let Ok(frame) = rpc::control_frame(&Message::Response { id, result }) {
                    let _ = out.send((Priority::Control, frame));
                }
            }
        }
        match link {
            Some(l) => l.gone(),
            None => log!("daemon {} is no longer shown", self.instance),
        }
    }
}

enum FarEvent {
    Data(Vec<u8>),
    End,
    Closed { code: u8, message: String },
}

/// One stream opened on the other daemon, shared with the frame reader.
struct FarEntry {
    tx: mpsc::UnboundedSender<FarEvent>,
    credit: Mutex<SendCredit>,
    wake: Notify,
    /// The other daemon's first credit arrived.
    accepted: AtomicBool,
    /// Refused, cancelled or failed by the other daemon, or the relay ended.
    closed: AtomicBool,
}

impl FarEntry {
    fn close(&self, code: u8, message: String) {
        self.closed.store(true, Ordering::Release);
        let _ = self.tx.send(FarEvent::Closed { code, message });
        self.wake.notify_waiters();
    }
}

fn far_close(stream: u32, code: u8, message: &str) -> Frame {
    let mut message = message.as_bytes().to_vec();
    message.truncate(stream::MAX_CLOSE_MESSAGE);
    Frame::StreamClose {
        stream,
        code,
        message,
    }
}

/// How a stream on the other daemon ended other than by END: its close
/// code and message.
pub(crate) type FarClosed = (u8, String);

/// A stream this relay opened on the other daemon (spec 012: a client's
/// `paste.put` piped to the session's own daemon).
pub(crate) struct FarStream {
    relay: Arc<Relay>,
    id: u32,
    entry: Arc<FarEntry>,
    rx: mpsc::UnboundedReceiver<FarEvent>,
    recv: RecvWindow,
    ended_out: bool,
    ended_in: bool,
}

impl FarStream {
    /// The close that ended the stream, if one is queued.
    fn closed_event(&mut self) -> FarClosed {
        while let Ok(e) = self.rx.try_recv() {
            if let FarEvent::Closed { code, message } = e {
                self.ended_in = true;
                return (code, message);
            }
        }
        (
            close::ERROR,
            format!("{} disconnected", self.relay.instance),
        )
    }

    /// Waits for the other daemon's acceptance (its first credit) or its
    /// refusal.
    pub(crate) async fn accepted(&mut self) -> Result<u64, FarClosed> {
        let entry = self.entry.clone();
        loop {
            let notified = entry.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.entry.accepted.load(Ordering::Acquire) {
                return Ok(self.entry.credit.lock().expect("credit").available());
            }
            if self.entry.closed.load(Ordering::Acquire) {
                return Err(self.closed_event());
            }
            notified.await;
        }
    }

    /// Sends `data` as the other daemon's credit allows.
    pub(crate) async fn send(&mut self, mut data: &[u8]) -> Result<(), FarClosed> {
        let entry = self.entry.clone();
        while !data.is_empty() {
            let notified = entry.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.entry.closed.load(Ordering::Acquire) {
                return Err(self.closed_event());
            }
            let n = self.entry.credit.lock().expect("credit").take(data.len());
            if n == 0 {
                notified.await;
                continue;
            }
            self.relay.frame_out(
                Priority::Bulk,
                Frame::StreamData {
                    stream: self.id,
                    data: data[..n].to_vec(),
                },
            );
            data = &data[n..];
        }
        Ok(())
    }

    /// Ends this side's data (END).
    pub(crate) fn finish(&mut self) {
        if !std::mem::replace(&mut self.ended_out, true) {
            self.relay
                .frame_out(Priority::Bulk, far_close(self.id, close::END, ""));
        }
    }

    /// The next chunk from the other daemon; `None` after its END.
    pub(crate) async fn recv(&mut self) -> Option<Result<Vec<u8>, FarClosed>> {
        if self.ended_in {
            return None;
        }
        match self.rx.recv().await {
            Some(FarEvent::Data(data)) => {
                if self.recv.received(data.len()).is_err() {
                    self.ended_in = true;
                    return Some(Err((close::ERROR, "credit exceeded".into())));
                }
                if let Some(grant) = self.recv.consumed(data.len()) {
                    self.relay.frame_out(
                        Priority::Control,
                        Frame::StreamCredit {
                            stream: self.id,
                            grant,
                        },
                    );
                }
                Some(Ok(data))
            }
            Some(FarEvent::End) => {
                self.ended_in = true;
                None
            }
            Some(FarEvent::Closed { code, message }) => {
                self.ended_in = true;
                Some(Err((code, message)))
            }
            None => {
                self.ended_in = true;
                Some(Err((
                    close::ERROR,
                    format!("{} disconnected", self.relay.instance),
                )))
            }
        }
    }
}

impl Drop for FarStream {
    /// A stream dropped before both sides finished is cancelled.
    fn drop(&mut self) {
        let done = self.ended_in && self.ended_out;
        if !done && !self.entry.closed.swap(true, Ordering::AcqRel) {
            self.relay
                .frame_out(Priority::Control, far_close(self.id, close::CANCEL, ""));
        }
        self.relay
            .far_streams
            .lock()
            .expect("far streams")
            .remove(&self.id);
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        for t in self.tasks.lock().expect("tasks").drain(..) {
            t.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A daemon on the far end of an in-memory stream: answers `hello`
    /// and `session.list` with one session.
    fn far_daemon(stream: tokio::io::DuplexStream) {
        tokio::spawn(async move {
            let (mut rd, mut wr) = tokio::io::split(stream);
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let Ok(n) = rd.read(&mut chunk).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                buf.extend_from_slice(&chunk[..n]);
                while let Ok(Some((frame, len))) = Frame::decode(&buf) {
                    buf.drain(..len);
                    let Frame::Control(json) = frame else {
                        continue;
                    };
                    let Ok(Message::Request { id, method, params }) = Message::decode(&json) else {
                        continue;
                    };
                    let result = match method.as_str() {
                        "hello" => Ok(json!({"protocol": 2, "daemon_version": "x",
                            "instance": "0.0.1-far", "pid": 1, "lost_sessions": 0,
                            "other_daemons": [], "capabilities": ["hosts"], "lineage": "far",
                            "client": params["client_version"]})),
                        "session.list" => Ok(json!([{"id": 7, "name": "a", "command": [],
                            "cwd": "/", "cols": 80, "rows": 24, "state": "running",
                            "exit_code": null, "created_ms": 1, "last_activity_ms": 1,
                            "attached": 0, "seq": 0}])),
                        _ => Ok(json!({})),
                    };
                    let frame = rpc::control_frame(&Message::Response { id, result }).unwrap();
                    if wr.write_all(&frame).await.is_err() {
                        return;
                    }
                }
            }
        });
    }

    #[tokio::test]
    async fn an_instance_relay_runs_over_any_stream() {
        let (ours, theirs) = tokio::io::duplex(1 << 16);
        far_daemon(theirs);
        let (rd, wr) = tokio::io::split(ours);
        let hub = Arc::new(Hub::default());
        let ids = Arc::new(AtomicU64::new(100));
        let (relay, hello) = Relay::over("far", rd, wr, hub, ids, Mode::Instance)
            .await
            .unwrap();
        assert_eq!(hello.lineage, "far");
        // The first list arrives shortly; the session gets an id of ours.
        for _ in 0..100 {
            if !relay.sessions().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let s = relay.sessions();
        assert_eq!(
            (s.len(), s[0].id, s[0].instance.as_deref()),
            (1, 100, Some("far"))
        );
        assert_eq!(relay.find("100"), Some(7));
        let v = relay.call(method::SESSION_LIST, json!({})).await.unwrap();
        assert_eq!(v[0]["id"], 7);
        relay.stop();
        assert!(relay.is_dead());
    }
}
