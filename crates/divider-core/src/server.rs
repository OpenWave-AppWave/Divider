//! Client connections on the daemon's endpoints: frame I/O, the send
//! queue, protocol negotiation, JSON-RPC dispatch to sessions, streams
//! (spec 009) and the sessions of other running daemons (`relay`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use divider_proto::rpc::{
    self, AttachParams, CreateOptions, CreateParams, DetachParams, FocusParams, GrantRow,
    HelloParams, HelloResult, HostConnectParams, KeysParams, LayoutKey, LayoutParams, LayoutResult,
    ListParams, ReadParams, RenameParams, ReportParams, ResizeParams, RpcError, SendParams,
    SessionInfo, SessionPasteParams, SessionRef, VaultAuditParams, VaultAuditResult,
    VaultGrantsParams, VaultGrantsResult, VaultResolveParams, VaultRevokeParams, VaultRevokeResult,
    WaitParams, WaitUntil, capability, code, method,
};
use divider_proto::{Frame, Message, Priority, SendQueue};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Notify, mpsc, watch};

use crate::hostlink::{HostAccess, HostLinks};
use crate::paths::Paths;
use crate::relay::Relay;
use crate::session::{Attach, Cmd, Helper, Reply, Session, Spawn};
use crate::status::hooks::{self, HookFiles};
use crate::status::hub::Hub;
use crate::streams::{self, Kinds};
use crate::vault::Vault;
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
/// Other running daemons are looked for this often (instances.md).
const DISCOVER_EVERY: Duration = Duration::from_secs(5);

/// Capabilities this daemon offers (contracts/protocol-v2.md).
pub const CAPABILITIES: &[&str] = &[
    capability::STREAMS,
    #[cfg(unix)]
    capability::HANDOVER,
    capability::INSTANCES,
    capability::VAULT,
    capability::HOSTS,
    capability::PASTE,
    capability::RETIRE,
    capability::USAGE,
    capability::FILES,
    capability::LSP,
    capability::CHANGES,
    capability::PORTS,
    capability::HISTORY,
    capability::TASKS,
    capability::MEDIA,
    capability::SERVE,
];

/// What connections and accept loops do (a handover pauses, then closes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Running,
    /// Accept nothing, process no frame (connections stay open).
    Paused,
    /// End every connection once its queued frames are written.
    Closing,
}

pub struct Daemon {
    pub(crate) paths: Paths,
    pub(crate) lost_sessions: u32,
    /// Identity of this set of sessions, kept across handovers.
    pub(crate) lineage: String,
    pub(crate) sessions: Mutex<BTreeMap<u64, Session>>,
    /// Sessions being ended (killed at a handover instead of moving).
    pub(crate) dying: Mutex<Vec<Session>>,
    /// Session ids, shared with relays (their sessions get ids from it).
    pub(crate) next_session: Arc<AtomicU64>,
    next_sub: AtomicU64,
    next_conn: AtomicU64,
    /// Status subscriptions (spec 003).
    pub(crate) status: Arc<Hub>,
    /// Claude Code hook files, when they could be written.
    hooks: Option<HookFiles>,
    /// `divider`/`dv` for sessions' PATH (spec 004), when it could be made.
    bin: Option<PathBuf>,
    /// Sessions whose program ended: their helpers end too.
    pub(crate) ended: mpsc::UnboundedSender<u64>,
    ended_rx: Mutex<Option<mpsc::UnboundedReceiver<u64>>>,
    /// Stream kinds offered (`paste.put`, and test kinds).
    stream_kinds: Mutex<Kinds>,
    /// Other daemons shown through this one, by instance.
    pub(crate) relays: Mutex<BTreeMap<String, Arc<Relay>>>,
    /// Instance locks held: this daemon's and those inherited by handovers.
    pub(crate) locks: Mutex<Vec<(String, std::fs::File)>>,
    /// Endpoints served: (instance, listener descriptor).
    #[cfg(unix)]
    pub(crate) endpoints: Mutex<Vec<(String, std::os::fd::RawFd)>>,
    pub(crate) phase: watch::Sender<Phase>,
    /// Open connections, and a wake-up when one ends.
    pub(crate) live_conns: AtomicUsize,
    pub(crate) conn_ended: Notify,
    /// One handover at a time (Unix).
    #[cfg_attr(windows, allow(dead_code))]
    pub(crate) handing_over: AtomicBool,
    /// Keys granted to sessions (spec 010).
    pub(crate) vault: Arc<Vault>,
    /// Links to other hosts' daemons and cross-host helpers (spec 011).
    pub(crate) links: HostLinks,
    /// The host's paste folder (spec 012).
    pub(crate) paste: crate::paste::store::Store,
    /// A newer daemon asked this one to exit (spec 013): new connections
    /// are closed at once.
    pub(crate) retiring: AtomicBool,
    /// Open connections that negotiated `retire` (other daemons' relays).
    pub(crate) retire_conns: AtomicUsize,
    /// Serving ends: the daemon retired.
    pub(crate) retired: Notify,
    /// Usage and subscription limits (spec 014).
    pub(crate) usage: Arc<crate::usage::Usage>,
    /// Remote files (spec 015).
    pub(crate) files: Arc<crate::fs::FsService>,
    /// Language servers (spec 016).
    pub(crate) lsp: Arc<crate::lsp::LspService>,
    /// Agent changes (spec 017).
    pub(crate) changes: Arc<crate::changes::ChangesService>,
    /// Ports on this host (spec 018).
    pub(crate) ports: Arc<crate::ports::Ports>,
    /// Session history (spec 019).
    pub(crate) history: Arc<crate::history::Store>,
    /// Tasks from tracker issues (spec 020).
    pub(crate) tasks: Arc<crate::task::Tasks>,
    /// Video and audio details (spec 022).
    pub(crate) media: Arc<crate::media::MediaService>,
    /// Static servers for "Open in browser" (spec 022).
    pub(crate) serve: Arc<crate::serve::ServeService>,
}

impl Daemon {
    pub fn new(paths: Paths, lost_sessions: u32) -> Arc<Daemon> {
        let lineage = new_lineage(&paths.instance);
        Self::build(paths, lost_sessions, lineage, 1)
    }

    pub(crate) fn build(
        paths: Paths,
        lost_sessions: u32,
        lineage: String,
        next_session: u64,
    ) -> Arc<Daemon> {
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
        let vault = Vault::new(&paths, &lineage);
        let history = {
            let (a, b) = (vault.clone(), vault.clone());
            crate::history::Store::open(
                &paths,
                &lineage,
                Box::new(move || a.env_values()),
                Box::new(move || b.generation()),
            )
        };
        let paste = crate::paste::store::Store::new(paths.root.join("paste"), &lineage);
        let status = Arc::new(Hub::default());
        let usage = crate::usage::Usage::new(
            paths.state.join("usage.json"),
            lineage.clone(),
            status.clone(),
        );
        status.set_usage(usage.sender());
        let files = crate::fs::FsService::new(
            crate::paths::home_dir().unwrap_or_else(|| paths.root.clone()),
            paths.root.join("upload"),
        );
        let mut kinds = Kinds::new();
        for (kind, opener) in files.kinds() {
            kinds.insert(kind.to_owned(), (opener, Priority::Bulk));
        }
        let grants_of = vault.clone();
        let lsp = crate::lsp::LspService::new(
            crate::paths::home_dir().unwrap_or_else(|| paths.root.clone()),
            paths.root.join("log").join("lsp"),
            crate::settings::path(),
            Box::new(move || grants_of.rows(None).into_iter().map(|r| r.env).collect()),
        );
        // Language servers' data travels above transfers (spec 016).
        kinds.insert(
            rpc::STREAM_LSP.to_owned(),
            (lsp.opener(), Priority::Background),
        );
        let changes = crate::changes::ChangesService::new(
            paths.state.join("changes"),
            crate::paths::home_dir().unwrap_or_else(|| paths.root.clone()),
            lineage.clone(),
            Some(files.hub.clone()),
        );
        kinds.insert(
            divider_proto::changes::STREAM_CHANGES_DIFF.to_owned(),
            (changes.opener(), Priority::Bulk),
        );
        let tasks = crate::task::Tasks::new(&paths, changes.git(), vault.clone());
        let media = crate::media::MediaService::new(
            crate::paths::home_dir().unwrap_or_else(|| paths.root.clone()),
            lsp.clone(),
        );
        kinds.insert(
            divider_proto::media::STREAM_MEDIA_PROBE.to_owned(),
            (media.opener(), Priority::Bulk),
        );
        let serve_home = crate::paths::home_dir().unwrap_or_else(|| paths.root.clone());
        let daemon = Arc::new_cyclic(|me: &std::sync::Weak<Daemon>| {
            // Ports (spec 018): attribution asks the daemon for its sessions.
            let weak = me.clone();
            let ports = crate::ports::Ports::new(
                crate::ports::scan::platform(),
                Box::new(move || weak.upgrade().map(|d| d.port_ctx()).unwrap_or_default()),
                &crate::vault::hostname(),
            );
            kinds.insert(
                divider_proto::ports::STREAM_PORT_CONNECT.to_owned(),
                (ports.opener(), Priority::Bulk),
            );
            status.set_ports(ports.clone());
            let serve = crate::serve::ServeService::new(serve_home, ports.clone());
            kinds.insert(
                divider_proto::history::STREAM_HISTORY_SEARCH.to_owned(),
                (history_opener(me.clone()), Priority::Bulk),
            );
            Daemon {
                paths,
                lost_sessions,
                lineage,
                sessions: Mutex::new(BTreeMap::new()),
                dying: Mutex::new(Vec::new()),
                next_session: Arc::new(AtomicU64::new(next_session)),
                next_sub: AtomicU64::new(1),
                next_conn: AtomicU64::new(1),
                status,
                hooks,
                bin,
                ended,
                ended_rx: Mutex::new(Some(ended_rx)),
                stream_kinds: Mutex::new({
                    kinds.insert(
                        rpc::STREAM_PASTE_PUT.to_owned(),
                        (crate::paste::opener(me.clone()), Priority::Bulk),
                    );
                    kinds
                }),
                relays: Mutex::new(BTreeMap::new()),
                locks: Mutex::new(Vec::new()),
                #[cfg(unix)]
                endpoints: Mutex::new(Vec::new()),
                phase: watch::channel(Phase::Running).0,
                live_conns: AtomicUsize::new(0),
                conn_ended: Notify::new(),
                handing_over: AtomicBool::new(false),
                vault,
                links: HostLinks::new(me.clone()),
                paste,
                retiring: AtomicBool::new(false),
                retire_conns: AtomicUsize::new(0),
                retired: Notify::new(),
                usage,
                files,
                lsp,
                changes,
                ports,
                history,
                tasks,
                media,
                serve,
            }
        });
        daemon.changes.attach(Arc::downgrade(&daemon));
        daemon.tasks.attach(Arc::downgrade(&daemon));
        daemon
    }

    /// Lets the daemon reach other hosts (spec 011): the `divider` binary
    /// passes its SSH/WSL dialer; without it `on`/`host` requests fail.
    pub fn set_hosts(&self, access: HostAccess) {
        self.links.set_access(access);
    }

    /// Keeps instance `instance`'s lock for the daemon's lifetime (and
    /// hands it on with a handover).
    pub fn hold_lock(&self, instance: &str, lock: std::fs::File) {
        self.locks
            .lock()
            .expect("locks")
            .push((instance.to_owned(), lock));
    }

    /// The language-server service (tests: settings and test options).
    #[cfg(any(test, feature = "testkit"))]
    pub fn lsp(&self) -> &Arc<crate::lsp::LspService> {
        &self.lsp
    }

    /// The media service (tests: the tools' PATH).
    pub fn media(&self) -> &Arc<crate::media::MediaService> {
        &self.media
    }

    /// The static servers (tests: idle time, count).
    #[cfg(any(test, feature = "testkit"))]
    pub fn servers(&self) -> &Arc<crate::serve::ServeService> {
        &self.serve
    }

    /// The file service (tests: free-space injection).
    #[cfg(any(test, feature = "testkit"))]
    pub fn files(&self) -> &Arc<crate::fs::FsService> {
        &self.files
    }

    /// The free space the history guard sees (tests; `None` = the real disk).
    #[cfg(any(test, feature = "testkit"))]
    pub fn set_history_free_space(&self, bytes: Option<u64>) {
        self.history.disk.set_free(bytes);
    }

    /// Replaces where port scans come from (tests: fixture listeners).
    #[cfg(any(test, feature = "testkit"))]
    pub fn set_port_source(&self, source: Box<dyn crate::ports::scan::Source>) {
        self.ports.set_source(source);
    }

    /// Tracker calls go to these names with these roots (tests: a fake
    /// tracker over local HTTPS).
    #[cfg(any(test, feature = "testkit"))]
    pub fn set_tracker_network(
        &self,
        roots: rustls::RootCertStore,
        resolve: HashMap<String, std::net::SocketAddr>,
    ) {
        self.vault.set_test_network(roots, resolve);
    }

    /// The task service (tests).
    #[cfg(any(test, feature = "testkit"))]
    pub fn tasks(&self) -> &Arc<crate::task::Tasks> {
        &self.tasks
    }

    /// Offers stream kind `kind` (tests; production kinds are added in `build`).
    #[cfg(any(test, feature = "testkit"))]
    pub fn register_stream_kind(&self, kind: &str, opener: streams::Opener) {
        self.stream_kinds
            .lock()
            .expect("kinds")
            .insert(kind.to_owned(), (opener, Priority::Bulk));
    }

    /// Serves every endpoint (this daemon's and inherited ones) until the
    /// process ends or the daemon retires (`Ok`).
    pub async fn serve(
        self: Arc<Self>,
        listeners: Vec<(String, crate::ipc::Listener)>,
    ) -> std::io::Result<()> {
        if let Some(mut rx) = self.ended_rx.lock().expect("ended").take() {
            let daemon = self.clone();
            tokio::spawn(async move {
                while let Some(id) = rx.recv().await {
                    let code = daemon
                        .sessions
                        .lock()
                        .expect("sessions")
                        .get(&id)
                        .and_then(|s| s.info().exit_code);
                    daemon.tasks.session_ended(id, code);
                    daemon.vault.session_ended(id, true);
                    daemon.paste.mark_ended(id);
                    daemon.end_helpers(id);
                    daemon.changes.session_ended(id, false);
                }
            });
        }
        tokio::spawn(self.clone().discover());
        tokio::spawn(self.clone().history_election());
        tokio::spawn(self.clone().housekeeping());
        self.usage.start();
        self.files.start();
        self.changes.start(&self.status);
        self.tasks.start(&self);
        let mut accepts = tokio::task::JoinSet::new();
        for (instance, listener) in listeners {
            #[cfg(unix)]
            self.endpoints
                .lock()
                .expect("endpoints")
                .push((instance.clone(), listener.raw_fd()));
            #[cfg(windows)]
            let _ = &instance;
            accepts.spawn(self.clone().accept_loop(listener));
        }
        tokio::select! {
            joined = accepts.join_next() => match joined {
                Some(Ok(r)) => r,
                Some(Err(e)) => Err(std::io::Error::other(e)),
                None => std::future::pending().await,
            },
            () = self.retired.notified() => Ok(()),
        }
    }

    async fn accept_loop(
        self: Arc<Self>,
        mut listener: crate::ipc::Listener,
    ) -> std::io::Result<()> {
        let mut phase = self.phase.subscribe();
        loop {
            if *phase.borrow() != Phase::Running {
                // Pending connections wait in the backlog (a handover hands
                // the listener on).
                let _ = phase.wait_for(|p| *p == Phase::Running).await;
            }
            tokio::select! {
                stream = listener.accept() => {
                    let stream = stream?;
                    if !self.retiring.load(Ordering::Acquire) {
                        tokio::spawn(self.clone().connection(stream));
                    }
                }
                _ = phase.changed() => {}
            }
        }
    }

    /// Shows the sessions of other running daemons of this user and
    /// elevation level (contracts/instances.md).
    async fn discover(self: Arc<Self>) {
        loop {
            for name in crate::daemon::other_daemons(&self.paths) {
                if name.ends_with("-admin") != self.paths.elevated {
                    continue;
                }
                let known = self
                    .relays
                    .lock()
                    .expect("relays")
                    .get(&name)
                    .is_some_and(|r| !r.is_dead());
                if known || *self.phase.borrow() != Phase::Running {
                    continue;
                }
                let endpoint = self.paths.endpoint_of(&name);
                match Relay::connect(
                    &name,
                    &endpoint,
                    self.status.clone(),
                    self.next_session.clone(),
                )
                .await
                {
                    Ok(relay) => {
                        self.relays.lock().expect("relays").insert(name, relay);
                    }
                    Err(e) => log!("cannot show the sessions of daemon {name}: {e}"),
                }
            }
            self.relays
                .lock()
                .expect("relays")
                .retain(|_, r| !r.is_dead());
            tokio::time::sleep(DISCOVER_EVERY).await;
        }
    }

    /// Tries to become the history indexer at start and every 30 s.
    async fn history_election(self: Arc<Self>) {
        loop {
            if *self.phase.borrow() == Phase::Running {
                let store = self.history.clone();
                let _ = tokio::task::spawn_blocking(move || store.elect()).await;
            }
            tokio::time::sleep(Duration::from_secs(30)).await;
        }
    }

    /// `<lineage>-<id>` → local id of live sessions, own and relayed.
    pub(crate) fn live_journals(&self) -> HashMap<String, u64> {
        let mut map: HashMap<String, u64> = self
            .sessions
            .lock()
            .expect("sessions")
            .keys()
            .map(|id| (format!("{}-{id}", self.lineage), *id))
            .collect();
        for r in self.relays.lock().expect("relays").values() {
            map.extend(r.namespaces());
        }
        map
    }

    /// `history.*` and `session.record` (spec 019 contracts/protocol.md).
    fn history_request(self: &Arc<Self>, conn: &Conn, id: u64, name: &str, params: Value) {
        use divider_proto::history as h;
        let out = conn.out.clone();
        let store = self.history.clone();
        match name {
            method::HISTORY_STATE => {
                tokio::spawn(async move {
                    let st = tokio::task::spawn_blocking(move || store.state()).await;
                    answer(
                        &out,
                        id,
                        st.map(|s| json!(s)).map_err(|e| internal(e.to_string())),
                    );
                });
            }
            method::HISTORY_READ => match rpc::params::<h::ReadParams>(params) {
                Ok(p) => {
                    let live = self.live_journals();
                    tokio::spawn(async move {
                        let r = tokio::task::spawn_blocking(move || {
                            crate::history::search::read(&store, &p, &live)
                        })
                        .await
                        .unwrap_or_else(|e| Err(internal(e.to_string())));
                        answer(&out, id, r.map(|v| json!(v)));
                    });
                }
                Err(e) => answer(&out, id, Err(e)),
            },
            method::HISTORY_LOCATE => {
                let r = rpc::params::<h::LocateParams>(params).and_then(|p| {
                    self.to_owner(conn, id, &p.session, |reply| Cmd::HistoryLocate {
                        line: p.line,
                        reply,
                    })
                });
                if let Err(e) = r {
                    answer(&out, id, Err(e));
                }
            }
            method::SESSION_RECORD => {
                let allowed = store.settings().record && store.usable();
                let r = rpc::params::<h::RecordParams>(params).and_then(|p| {
                    self.to_owner(conn, id, &p.session, |reply| Cmd::SetRecord {
                        record: p.record,
                        allowed,
                        reply,
                    })
                });
                if let Err(e) = r {
                    answer(&out, id, Err(e));
                }
            }
            method::HISTORY_FORGET => {
                let p = match rpc::params::<h::ForgetParams>(params) {
                    Ok(p) => p,
                    Err(e) => return answer(&out, id, Err(e)),
                };
                // A live journal goes through its session (own or relayed).
                let session = match (&p.session, &p.source) {
                    (Some(s), None) => Some(s.clone()),
                    (None, Some(src)) => src
                        .journal_dir()
                        .and_then(|d| self.live_journals().get(d).copied())
                        .map(|local| local.to_string()),
                    _ => {
                        return answer(&out, id, Err(invalid("give either source or session")));
                    }
                };
                if let Some(session) = session {
                    if let Some((relay, foreign)) = self.foreign(&session) {
                        relay.forward(&out, id, name, json!({ "session": session }), foreign);
                        return;
                    }
                    if let Err(e) =
                        self.to_owner(conn, id, &session, |reply| Cmd::HistoryForget { reply })
                    {
                        answer(&out, id, Err(e));
                    }
                    return;
                }
                let src = p.source.expect("checked");
                tokio::spawn(async move {
                    let r = tokio::task::spawn_blocking(move || {
                        crate::history::search::forget_ended(&store, &src)
                    })
                    .await
                    .unwrap_or_else(|e| Err(internal(e.to_string())));
                    answer(&out, id, r.map(|v| json!(v)));
                });
            }
            _ => answer(
                &out,
                id,
                Err(RpcError::new(
                    code::METHOD_NOT_FOUND,
                    format!("unknown method {name}"),
                )),
            ),
        }
    }

    async fn connection(self: Arc<Self>, stream: crate::ipc::Stream) {
        self.live_conns.fetch_add(1, Ordering::AcqRel);
        // Who is calling: a handover asked for from inside a session is
        // refused while keys are live (spec 010).
        #[cfg(unix)]
        let peer = stream
            .peer_cred()
            .ok()
            .and_then(|c| c.pid())
            .and_then(|p| u32::try_from(p).ok());
        let (mut rd, mut wr) = crate::ipc::split(stream);
        let (out, mut queue_rx) = mpsc::unbounded_channel::<(Priority, Vec<u8>)>();
        let mut writer = tokio::spawn(async move {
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

        let conn_id = self.next_conn.fetch_add(1, Ordering::Relaxed);
        let mut conn = Conn {
            id: conn_id,
            streams: streams::Table::new(out.clone(), conn_id),
            out,
            hello: false,
            protocol: 1,
            caps: HashSet::new(),
            client_version: String::new(),
            link: false,
            #[cfg(unix)]
            peer,
            channels: HashMap::new(),
        };
        let mut phase = self.phase.subscribe();
        let mut buf = Vec::with_capacity(128 * 1024);
        let mut chunk = vec![0u8; 64 * 1024];
        'read: loop {
            let n = tokio::select! {
                r = rd.read(&mut chunk) => match r {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                },
                _ = phase.wait_for(|p| *p == Phase::Closing) => break,
            };
            buf.extend_from_slice(&chunk[..n]);
            let mut used = 0;
            loop {
                match Frame::decode(&buf[used..]) {
                    Ok(Some((frame, len))) => {
                        used += len;
                        if *phase.borrow() != Phase::Running {
                            let p = phase.wait_for(|p| *p != Phase::Paused).await.map(|p| *p);
                            if !matches!(p, Ok(Phase::Running)) {
                                break 'read;
                            }
                        }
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
        conn.streams.cancel_all();
        self.files.release_conn(conn.id);
        self.changes.release_conn(conn.id);
        self.ports.unsubscribe(conn.id);
        self.serve.release_conn(conn.id);
        let closing = *self.phase.borrow() == Phase::Closing;
        for (_, route) in conn.channels.drain() {
            match route {
                Route::Local { session, sub } => {
                    if let Some(s) = self.sessions.lock().expect("sessions").get(&session) {
                        s.send(Cmd::Detach { sub });
                    }
                }
                Route::Relayed { relay, channel } => {
                    relay.channel_request(method::SESSION_DETACH, json!({}), channel);
                }
            }
        }
        if conn.caps.contains(capability::RETIRE) {
            self.retire_conns.fetch_sub(1, Ordering::AcqRel);
        }
        drop(conn);
        if closing {
            // A handover: what is queued (answers, last output) goes out.
            if tokio::time::timeout(Duration::from_secs(1), &mut writer)
                .await
                .is_err()
            {
                writer.abort();
            }
        } else {
            // Pending output for a gone peer is useless; stop writing.
            writer.abort();
        }
        self.live_conns.fetch_sub(1, Ordering::AcqRel);
        self.conn_ended.notify_waiters();
    }

    /// Handles one frame; `false` closes the connection.
    fn frame(self: &Arc<Self>, conn: &mut Conn, frame: Frame) -> bool {
        if frame.is_v2() && !conn.caps.contains(capability::STREAMS) {
            log!("client sent a stream frame without negotiating streams");
            return false;
        }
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
                match conn.channels.get(&channel) {
                    Some(Route::Local { session, sub }) => {
                        if let Some(s) = self.sessions.lock().expect("sessions").get(session) {
                            s.send(Cmd::Input { sub: *sub, data });
                        }
                    }
                    Some(Route::Relayed { relay, channel }) => relay.frame_to(Frame::Input {
                        channel: *channel,
                        data,
                    }),
                    None => {}
                }
                true
            }
            Frame::Ack { channel, seq } => {
                self.route(
                    conn,
                    channel,
                    |sub| Cmd::Ack { sub, seq },
                    |c| Frame::Ack { channel: c, seq },
                );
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
            Frame::StreamOpen {
                stream,
                window,
                header,
            } => {
                let kinds = self.stream_kinds.lock().expect("kinds");
                conn.streams.open(&kinds, stream, window, &header);
                true
            }
            Frame::StreamData { stream, data } => {
                conn.streams.data(stream, data);
                true
            }
            Frame::StreamCredit { stream, grant } => {
                conn.streams.credit(stream, grant);
                true
            }
            Frame::StreamClose { stream, code, .. } => {
                conn.streams.close(stream, code);
                true
            }
            Frame::Output { .. } | Frame::Snapshot { .. } => {
                log!("client sent a daemon-only frame");
                false
            }
        }
    }

    /// Delivers a channel's frame: to the session's owner, or through the
    /// relay of another daemon.
    fn route(
        &self,
        conn: &Conn,
        channel: u32,
        local: impl FnOnce(u64) -> Cmd,
        relayed: impl FnOnce(u32) -> Frame,
    ) {
        match conn.channels.get(&channel) {
            Some(Route::Local { session, sub }) => {
                if let Some(s) = self.sessions.lock().expect("sessions").get(session) {
                    s.send(local(*sub));
                }
            }
            Some(Route::Relayed { relay, channel }) => relay.frame_to(relayed(*channel)),
            None => {}
        }
    }

    /// A channel-scoped request (resize, focus) on a relayed channel.
    fn route_request(&self, conn: &Conn, channel: u32, name: &str, params: Value) -> bool {
        if let Some(Route::Relayed { relay, channel }) = conn.channels.get(&channel) {
            relay.channel_request(name, params, *channel);
            return true;
        }
        false
    }

    /// The relay and its daemon's id for session `r`, when `r` is not one
    /// of this daemon's own sessions.
    pub(crate) fn foreign(&self, r: &str) -> Option<(Arc<Relay>, u64)> {
        if self
            .find(&self.sessions.lock().expect("sessions"), r)
            .is_ok()
        {
            return None;
        }
        self.relays
            .lock()
            .expect("relays")
            .values()
            .find_map(|relay| relay.find(r).map(|id| (relay.clone(), id)))
    }

    /// Answers a request, or `None` when the answer comes later (from a
    /// session's owner, another daemon, or the handover).
    fn request(
        self: &Arc<Self>,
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
        // Requests about a session of another host (spec 011): over the link.
        let own = FORWARDED.contains(&name)
            && params["session"].as_str().is_some_and(|r| {
                self.find(&self.sessions.lock().expect("sessions"), r)
                    .is_ok()
            });
        if FORWARDED.contains(&name)
            && !own
            && let Some(r) = params["session"].as_str()
            && let Some((link, local)) = self.links.find(r)
        {
            if name != method::SESSION_ATTACH {
                self.links.forward(link, local, &conn.out, id, name, params);
                return None;
            }
            if params.get("grants").is_some() {
                return Some(Err(RpcError::new(
                    code::KEYS_NOT_FORWARDED,
                    "keys cannot travel over a host link",
                )));
            }
            return match link
                .relay_now(local)
                .and_then(|(relay, far)| self.attach_relayed(conn, id, params, relay, far))
            {
                Ok(()) => None,
                Err(e) => Some(Err(e)),
            };
        }
        // Requests about another daemon's session go to that daemon.
        if FORWARDED.contains(&name)
            && let Some(r) = params["session"].as_str()
            && let Some((relay, foreign)) = self.foreign(r)
        {
            if name == method::SESSION_ATTACH {
                return self
                    .attach_relayed(conn, id, params, relay, foreign)
                    .err()
                    .map(Err);
            }
            relay.forward(&conn.out, id, name, params, foreign);
            return None;
        }
        Some(match name {
            method::HELLO => self.hello(conn, params),
            method::SESSION_LIST => match rpc::params::<ListParams>(params) {
                Ok(ListParams { host: Some(host) }) => {
                    let (daemon, out) = (self.clone(), conn.out.clone());
                    tokio::spawn(async move {
                        let r = match daemon.links.list_on(&host).await {
                            Ok(Some(list)) => Ok(json!(list)),
                            Ok(None) => Ok(json!(daemon.own_list())),
                            Err(e) => Err(e),
                        };
                        answer(&out, id, r);
                    });
                    return None;
                }
                Ok(ListParams { host: None }) => Ok(json!(self.list())),
                Err(e) => Err(e),
            },
            method::HOST_LIST => {
                let (daemon, out) = (self.clone(), conn.out.clone());
                tokio::spawn(async move {
                    let list = daemon.links.host_list().await;
                    answer(&out, id, Ok(json!(list)));
                });
                return None;
            }
            method::HOST_CONNECT => match rpc::params::<HostConnectParams>(params) {
                Ok(p) => match self.links.canonical(&p.host) {
                    Ok(host) if host == "local" => Ok(json!(rpc::LinkInfo::connected())),
                    Ok(host) => {
                        let link = self.links.link(&host);
                        let out = conn.out.clone();
                        tokio::spawn(async move {
                            let info = link.connect_once().await;
                            answer(&out, id, Ok(json!(info)));
                        });
                        return None;
                    }
                    Err(e) => Err(e),
                },
                Err(e) => Err(e),
            },
            method::SESSION_CREATE => {
                // Grants hold values: parse errors never echo the request.
                let quiet = params.get("grants").is_some();
                let parsed = rpc::params::<CreateParams>(params.clone())
                    .and_then(|p| Ok((p, rpc::params::<CreateOptions>(params)?)));
                match parsed {
                    Ok((p, mut o)) => {
                        // `origin` is a host link's label (spec 011).
                        if !conn.link {
                            o.origin = None;
                        }
                        match o.on.take() {
                            Some(on) => {
                                let (daemon, out) = (self.clone(), conn.out.clone());
                                tokio::spawn(async move {
                                    let r = match daemon
                                        .links
                                        .create(p.clone(), o.clone(), quiet, &on)
                                        .await
                                    {
                                        Some(r) => r,
                                        None => daemon.create(p, o),
                                    };
                                    answer(&out, id, r);
                                });
                                return None;
                            }
                            None => self.create(p, o),
                        }
                    }
                    Err(_) if quiet => Err(RpcError::new(
                        code::INVALID_PARAMS,
                        "session.create: malformed parameters",
                    )),
                    Err(e) => Err(e),
                }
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
            method::SESSION_RESIZE => rpc::params::<ResizeParams>(params.clone()).and_then(|p| {
                check_size(p.cols, p.rows)?;
                if !self.route_request(conn, p.channel, name, params) {
                    self.route(
                        conn,
                        p.channel,
                        |sub| Cmd::Resize {
                            sub,
                            cols: p.cols,
                            rows: p.rows,
                        },
                        |_| unreachable!("relayed above"),
                    );
                }
                Ok(json!({}))
            }),
            method::SESSION_FOCUS => rpc::params::<FocusParams>(params.clone()).map(|p| {
                if !self.route_request(conn, p.channel, name, params) {
                    self.route(
                        conn,
                        p.channel,
                        |sub| Cmd::Focus {
                            sub,
                            focused: p.focused,
                        },
                        |_| unreachable!("relayed above"),
                    );
                }
                json!({})
            }),
            method::STATUS_SUBSCRIBE => {
                let p: rpc::StatusSubscribeParams =
                    serde_json::from_value(params).unwrap_or_default();
                let usage = (p.usage && conn.caps.contains(capability::USAGE))
                    .then_some(self.usage.as_ref());
                self.status.subscribe(conn.id, &conn.out, usage);
                Ok(json!({}))
            }
            method::USAGE_GET if conn.caps.contains(capability::USAGE) => {
                match rpc::params::<rpc::UsageGetParams>(if params.is_null() {
                    json!({})
                } else {
                    params
                }) {
                    Ok(p) => {
                        let (rx, out) = (self.usage.get(p.refresh), conn.out.clone());
                        let fallback = self.usage.clone();
                        tokio::spawn(async move {
                            let snap = match tokio::time::timeout(Duration::from_secs(6), rx).await
                            {
                                Ok(Ok(s)) => s,
                                _ => fallback.snapshot(),
                            };
                            answer(&out, id, Ok(json!(snap)));
                        });
                        return None;
                    }
                    Err(e) => Err(e),
                }
            }
            method::USAGE_REPORT if conn.caps.contains(capability::USAGE) => {
                self.usage_report(params)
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
            method::STATUS_REPORT => {
                match rpc::params(params).and_then(|p| self.report(&conn.out, id, p)) {
                    Ok(Some(v)) => Ok(v),
                    Ok(None) => return None,
                    Err(e) => Err(e),
                }
            }
            method::SESSION_SEND => {
                match rpc::params::<SendParams>(params).and_then(|p| self.send_text(conn, id, p)) {
                    Ok(()) => return None,
                    Err(e) => Err(e),
                }
            }
            method::SESSION_PASTE => {
                match rpc::params::<SessionPasteParams>(params)
                    .and_then(|p| self.paste_text(conn, id, p))
                {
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
            method::VAULT_AUDIT => rpc::params::<VaultAuditParams>(params).map(|p| {
                json!(VaultAuditResult {
                    entries: self.vault.audit_log().read(p.limit, p.before),
                })
            }),
            method::VAULT_RESOLVE => rpc::params::<VaultResolveParams>(params).and_then(|p| {
                crate::vault::project::resolve(&p.path)
                    .map(|r| json!(r))
                    .map_err(invalid)
            }),
            method::VAULT_GRANTS => match rpc::params::<VaultGrantsParams>(params) {
                Ok(p) => {
                    tokio::spawn(self.clone().vault_grants(conn.out.clone(), id, p));
                    return None;
                }
                Err(e) => Err(e),
            },
            method::VAULT_REVOKE => match rpc::params::<VaultRevokeParams>(params) {
                Ok(p) => {
                    tokio::spawn(self.clone().vault_revoke(conn.out.clone(), id, p));
                    return None;
                }
                Err(e) => Err(e),
            },
            #[cfg(unix)]
            method::DAEMON_HANDOVER if conn.caps.contains(capability::HANDOVER) => {
                match rpc::params(params).and_then(|p| self.handover(&conn.out, id, p, conn.peer)) {
                    Ok(()) => return None,
                    Err(e) => Err(e),
                }
            }
            method::DAEMON_RETIRE if conn.caps.contains(capability::RETIRE) => {
                Ok(self.retire_daemon(&conn.client_version))
            }
            // Remote files (spec 015): only with `files` negotiated, never
            // forwarded to other daemons or host links.
            // Language servers (spec 016): the same rule.
            m if m.starts_with("lsp.") && conn.caps.contains(capability::LSP) => {
                self.lsp.request(&conn.out, id, m, params);
                return None;
            }
            // Agent changes (spec 017): with `changes` and `streams`, never
            // forwarded.
            m if m.starts_with("changes.")
                && conn.caps.contains(capability::CHANGES)
                && conn.caps.contains(capability::STREAMS) =>
            {
                self.changes.request(conn.id, &conn.out, id, m, params);
                return None;
            }
            // Ports (spec 018): with `ports` and `streams`, never forwarded.
            m if m.starts_with("ports.")
                && conn.caps.contains(capability::PORTS)
                && conn.caps.contains(capability::STREAMS) =>
            {
                self.ports_request(conn, id, m, params);
                return None;
            }
            // Session history (spec 019): with `history` and `streams`.
            m if (m.starts_with("history.") || m == method::SESSION_RECORD)
                && conn.caps.contains(capability::HISTORY)
                && conn.caps.contains(capability::STREAMS) =>
            {
                self.history_request(conn, id, m, params);
                return None;
            }
            // Tasks (spec 020): with `tasks`; mutations of another running
            // daemon's tasks go there through its relay.
            m if (m.starts_with("task.") || m.starts_with("tracker."))
                && conn.caps.contains(capability::TASKS) =>
            {
                self.tasks.request(&conn.out, id, m, params);
                return None;
            }
            // The static server for "Open in browser" (spec 022) needs
            // `ports` and `streams`; never forwarded.
            m if m.starts_with("serve.")
                && conn.caps.contains(capability::SERVE)
                && conn.caps.contains(capability::PORTS)
                && conn.caps.contains(capability::STREAMS) =>
            {
                self.serve_request(conn, id, m, params);
                return None;
            }
            m if m.starts_with("fs.") && conn.caps.contains(capability::FILES) => {
                self.files.request(conn.id, &conn.out, id, m, params);
                return None;
            }
            _ => Err(RpcError::new(
                code::METHOD_NOT_FOUND,
                format!("unknown method {name}"),
            )),
        })
    }

    /// `ports.*` (spec 018 contracts/protocol.md).
    fn ports_request(&self, conn: &Conn, id: u64, name: &str, params: Value) {
        let (ports, out, conn_id) = (self.ports.clone(), conn.out.clone(), conn.id);
        match name {
            method::PORTS_LIST => {
                match rpc::params::<divider_proto::ports::PortsListParams>(params) {
                    Ok(p) => {
                        tokio::spawn(async move {
                            let r = ports.list(p.all).await.map(|ports| {
                                json!(divider_proto::ports::PortsListResult { ports })
                            });
                            answer(&out, id, r);
                        });
                    }
                    Err(e) => answer(&out, id, Err(e)),
                }
            }
            method::PORTS_SUBSCRIBE => {
                tokio::spawn(async move {
                    ports.subscribe(conn_id, &out).await;
                    answer(&out, id, Ok(json!({})));
                });
            }
            method::PORTS_UNSUBSCRIBE => {
                ports.unsubscribe(conn_id);
                answer(&out, id, Ok(json!({})));
            }
            _ => answer(
                &out,
                id,
                Err(RpcError::new(
                    code::METHOD_NOT_FOUND,
                    format!("unknown method {name}"),
                )),
            ),
        }
    }

    /// `serve.*` (spec 022 contracts/protocol.md "Capability `serve`").
    fn serve_request(&self, conn: &Conn, id: u64, name: &str, params: Value) {
        let r = match name {
            method::SERVE_START => rpc::params::<divider_proto::media::ServeParams>(params)
                .and_then(|p| self.serve.start(conn.id, p))
                .map(|r| json!(r)),
            method::SERVE_STOP => {
                rpc::params::<divider_proto::media::ServeStopParams>(params).map(|p| {
                    self.serve.stop(conn.id, p.id);
                    json!({})
                })
            }
            _ => Err(RpcError::new(
                code::METHOD_NOT_FOUND,
                format!("unknown method {name}"),
            )),
        };
        answer(&conn.out, id, r);
    }

    /// What port attribution needs: live sessions (own and relayed) with
    /// their programs, endpoints, relayed daemons' ids (spec 018).
    fn port_ctx(&self) -> crate::ports::attribution::Ctx {
        let mut ctx = crate::ports::attribution::Ctx::default();
        for (id, s) in self.sessions.lock().expect("sessions").iter() {
            ctx.sessions.insert(*id, s.pid);
            #[cfg(windows)]
            if let Some(job) = &s.job {
                ctx.jobs.push((*id, job.clone()));
            }
        }
        for r in self.relays.lock().expect("relays").values() {
            let ids = r.local_ids();
            for local in ids.values() {
                ctx.sessions.entry(*local).or_insert(None);
            }
            ctx.relays.push((self.paths.endpoint_of(&r.instance), ids));
        }
        ctx.endpoints.push(self.paths.socket.clone());
        for (instance, _) in self.locks.lock().expect("locks").iter() {
            ctx.endpoints.push(self.paths.endpoint_of(instance));
        }
        ctx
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

    fn paste_text(&self, conn: &Conn, id: u64, p: SessionPasteParams) -> Result<(), RpcError> {
        if p.text.is_empty() || p.text.len() > rpc::PASTE_TEXT_MAX {
            return Err(invalid(format!("text has 1-{} bytes", rpc::PASTE_TEXT_MAX)));
        }
        self.to_owner(conn, id, &p.session, |reply| Cmd::Paste {
            reply,
            text: p.text,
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
        let Some(protocol) = rpc::negotiate(p.protocol) else {
            return Err(RpcError::new(
                code::PROTOCOL_MISMATCH,
                format!(
                    "daemon {} speaks protocols {}-{}, client {} speaks {}",
                    self.paths.instance,
                    divider_proto::MIN_PROTOCOL,
                    divider_proto::PROTOCOL_VERSION,
                    p.client_version,
                    p.protocol
                ),
            ));
        };
        if conn.caps.contains(capability::RETIRE) {
            self.retire_conns.fetch_sub(1, Ordering::AcqRel);
        }
        conn.hello = true;
        conn.protocol = protocol;
        conn.link = p.client_version.starts_with(crate::relay::LINK_CLIENT);
        conn.caps = if protocol >= 2 {
            p.capabilities
                .into_iter()
                .filter(|c| CAPABILITIES.contains(&c.as_str()))
                .collect()
        } else {
            HashSet::new()
        };
        if conn.caps.contains(capability::RETIRE) {
            self.retire_conns.fetch_add(1, Ordering::AcqRel);
        }
        conn.client_version = p.client_version.clone();
        log!(
            "client {} connected (protocol {protocol})",
            p.client_version
        );
        Ok(json!(HelloResult {
            protocol,
            daemon_version: divider_proto::VERSION.into(),
            instance: self.paths.instance.clone(),
            pid: std::process::id(),
            lost_sessions: self.lost_sessions,
            other_daemons: crate::daemon::other_daemons(&self.paths),
            elevated: self.paths.elevated,
            capabilities: if protocol >= 2 {
                CAPABILITIES.iter().map(|c| (*c).to_owned()).collect()
            } else {
                Vec::new()
            },
            lineage: self.lineage.clone(),
        }))
    }

    /// `daemon.retire` (spec 013 contracts/rpc.md "Callee"): exits when
    /// the caller is newer, nothing runs here and only other daemons are
    /// connected.
    fn retire_daemon(self: &Arc<Self>, caller: &str) -> Value {
        let refuse = |reason: String| {
            json!(rpc::RetireResult {
                retired: false,
                reason: Some(reason),
            })
        };
        // This instance's version (equals `VERSION` for installed builds).
        let own = divider_proto::version::of_instance(&self.paths.instance);
        if !divider_proto::version::newer(caller, own) {
            return refuse("caller is not newer".into());
        }
        let helpers = self.links.helper_infos().len();
        let sessions = self.sessions.lock().expect("sessions");
        let n = sessions.len()
            + self
                .dying
                .lock()
                .expect("dying")
                .iter()
                .filter(|s| s.info().state == divider_proto::rpc::SessionState::Running)
                .count()
            + helpers;
        if n > 0 {
            return refuse(format!("{n} session{}", if n == 1 { "" } else { "s" }));
        }
        if self.live_conns.load(Ordering::Acquire) != self.retire_conns.load(Ordering::Acquire) {
            return refuse("a client is connected".into());
        }
        if self.handing_over.load(Ordering::Acquire) {
            return refuse("handover in progress".into());
        }
        self.retiring.store(true, Ordering::Release);
        drop(sessions);
        log!("retired: asked by {caller}");
        let daemon = self.clone();
        tokio::spawn(async move {
            // The answer goes out first, then every connection ends (1 s).
            tokio::time::sleep(Duration::from_millis(100)).await;
            let _ = daemon.phase.send(Phase::Closing);
            let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
            while daemon.live_conns.load(Ordering::Acquire) > 0
                && tokio::time::Instant::now() < deadline
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let ours = std::fs::read_to_string(&daemon.paths.pid)
                .is_ok_and(|p| p.trim() == std::process::id().to_string());
            if ours {
                let _ = std::fs::remove_file(&daemon.paths.pid);
            }
            daemon.retired.notify_one();
        });
        json!(rpc::RetireResult {
            retired: true,
            reason: None,
        })
    }

    pub(crate) fn list(&self) -> Vec<SessionInfo> {
        let mut list = self.own_list();
        for relay in self.relays.lock().expect("relays").values() {
            list.extend(relay.sessions());
        }
        list.extend(self.links.helper_infos());
        list
    }

    /// This daemon's own sessions.
    fn own_list(&self) -> Vec<SessionInfo> {
        self.sessions
            .lock()
            .expect("sessions")
            .values()
            .map(Session::info)
            .collect()
    }

    /// `session.attach` of a session behind `relay` (its id `foreign`).
    fn attach_relayed(
        &self,
        conn: &mut Conn,
        id: u64,
        params: Value,
        relay: Arc<Relay>,
        foreign: u64,
    ) -> Result<(), RpcError> {
        let p = rpc::params::<AttachParams>(params.clone())?;
        if p.channel == 0 || conn.channels.contains_key(&p.channel) {
            return Err(RpcError::new(
                code::CHANNEL_IN_USE,
                format!("channel {} is in use", p.channel),
            ));
        }
        let priority = if p.visible {
            Priority::Visible
        } else {
            Priority::Background
        };
        let hosts = conn.caps.contains(capability::HOSTS);
        let channel = relay.attach(&conn.out, id, params, foreign, p.channel, priority, hosts);
        conn.channels
            .insert(p.channel, Route::Relayed { relay, channel });
        Ok(())
    }

    pub(crate) fn find(&self, sessions: &BTreeMap<u64, Session>, r: &str) -> Result<u64, RpcError> {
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

    pub(crate) fn create(&self, p: CreateParams, opts: CreateOptions) -> Result<Value, RpcError> {
        check_size(p.cols, p.rows)?;
        check_create_limits(&p)?;
        let mut sessions = self.sessions.lock().expect("sessions");
        if let Some(name) = &p.name {
            check_name(&sessions, name)?;
            if self.links.name_taken(name) {
                return Err(RpcError::new(
                    code::NAME_TAKEN,
                    format!("a session named {name:?} exists"),
                ));
            }
        }
        let settings = crate::settings::load();
        let helper = match opts.parent {
            None => None,
            Some(parent) => {
                let Some(p) = sessions.get(&parent) else {
                    return Err(invalid(format!(
                        "parent session {parent} does not exist in this daemon"
                    )));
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
        let (mut env, exec) = hooks::session_setup(
            self.hooks.as_ref(),
            hooks_on,
            settings.usage.claude_statusline,
            &p.command,
        );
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
        // Keys (spec 010 contracts/rpc.md steps 2-5): nothing is retained
        // when a step fails.
        let project = crate::session::start_dir(p.cwd.as_deref())
            .map(|d| crate::session::project_of(&d))
            .unwrap_or_default();
        let history = self.session_history(&sessions, id, &p, &opts, &env);
        let attached = self.vault.attach(id, &project, opts.grants, opts.parent)?;
        let keys = match attached {
            Some(a) => {
                env.extend(a.env);
                a.keys
            }
            None => Vec::new(),
        };
        let has_keys = !keys.is_empty();
        let usage_cwd = crate::session::start_dir(p.cwd.as_deref())
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default();
        let usage_meta = crate::usage::Meta::new(usage_cwd, None, &env);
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
                keys,
                history,
            },
            self.status.clone(),
        )
        .map_err(|e| {
            self.status.remove(id);
            self.vault.session_ended(id, false);
            RpcError::new(code::SPAWN_FAILED, format!("cannot start the program: {e}"))
        })?;
        if has_keys {
            self.vault.started(id, &project);
        }
        self.usage.session_started(
            id,
            crate::usage::Meta {
                pid: session.pid,
                ..usage_meta
            },
        );
        let info = session.info();
        if let Some(origin) = &opts.origin {
            session.set_origin(origin);
        }
        let info = SessionInfo {
            origin: opts.origin.as_deref().map(rpc::clean_origin),
            ..info
        };
        sessions.insert(id, session);
        self.save_live(&sessions);
        Ok(json!(info))
    }

    /// The journal of a new session (spec 019): `record` from the option,
    /// else the parent's, else on; the host setting wins.
    fn session_history(
        &self,
        sessions: &BTreeMap<u64, Session>,
        id: u64,
        p: &CreateParams,
        opts: &CreateOptions,
        env: &[(String, String)],
    ) -> Option<(
        Arc<crate::history::Store>,
        crate::history::files::SessionMeta,
    )> {
        let store = &self.history;
        if !store.usable() {
            return None;
        }
        let parent = opts
            .parent
            .and_then(|pid| sessions.get(&pid).map(|s| (pid, s.info().record)));
        let wanted = opts.record.or(parent.map(|(_, r)| r)).unwrap_or(true);
        let record = wanted && store.settings().record;
        // Agent homes the session names (transcript discovery).
        for agent in [
            crate::usage::files::Agent::Claude,
            crate::usage::files::Agent::Codex,
        ] {
            let var = agent.home_var().expect("has a home variable");
            let value = env
                .iter()
                .find(|(k, _)| k == var)
                .map(|(_, v)| v.clone())
                .or_else(|| std::env::var(var).ok());
            if let Some(v) = value.filter(|v| std::path::Path::new(v).is_absolute()) {
                store.seen_home(agent, std::path::Path::new(&v));
            }
        }
        let start = crate::session::start_dir(p.cwd.as_deref());
        let info = SessionInfo {
            id,
            name: p.name.clone().unwrap_or_else(|| id.to_string()),
            command: p.command.clone(),
            cwd: start
                .as_deref()
                .map(|d| d.to_string_lossy().into_owned())
                .unwrap_or_default(),
            project: start
                .as_deref()
                .map(crate::session::project_of)
                .unwrap_or_default(),
            cols: p.cols,
            rows: p.rows,
            state: divider_proto::rpc::SessionState::Running,
            exit_code: None,
            created_ms: crate::now_ms(),
            last_activity_ms: 0,
            attached: 0,
            seq: 0,
            status: Default::default(),
            parent: None,
            outlive: false,
            instance: None,
            keys: Vec::new(),
            remote: None,
            origin: None,
            last_input_ms: 0,
            record,
            task: None,
        };
        Some((
            store.clone(),
            crate::history::session_meta(store, &info, parent.map(|(pid, _)| pid), record),
        ))
    }

    /// `vault.grants`: this daemon's rows, and those of relayed daemons
    /// that offer `vault` (spec 009 instances, ids mapped).
    async fn vault_grants(self: Arc<Self>, out: Outbox, id: u64, p: VaultGrantsParams) {
        let result = async {
            let grants: Vec<GrantRow> = match &p.session {
                Some(r) => {
                    let local = {
                        let sessions = self.sessions.lock().expect("sessions");
                        self.find(&sessions, r).ok()
                    };
                    match local {
                        Some(s) => self.vault.rows(Some(s)),
                        None => {
                            let (relay, foreign) = self.foreign(r).ok_or_else(|| {
                                RpcError::new(code::NO_SUCH_SESSION, format!("no session {r:?}"))
                            })?;
                            relay.vault_grants(Some(foreign)).await?
                        }
                    }
                }
                None => {
                    let mut grants = self.vault.rows(None);
                    for relay in self.vault_relays() {
                        match relay.vault_grants(None).await {
                            Ok(rows) => grants.extend(rows),
                            Err(e) => log!("grants of daemon {}: {e}", relay.instance),
                        }
                    }
                    grants
                }
            };
            Ok(json!(VaultGrantsResult { grants }))
        }
        .await;
        answer(&out, id, result);
    }

    /// `vault.revoke` in its three forms, here and in relayed daemons.
    async fn vault_revoke(self: Arc<Self>, out: Outbox, id: u64, p: VaultRevokeParams) {
        let result = async {
            let local = match &p.session {
                Some(r) => {
                    let sessions = self.sessions.lock().expect("sessions");
                    match self.find(&sessions, r) {
                        Ok(s) => Some(Some(s)),
                        Err(_) => None,
                    }
                }
                None => Some(None),
            };
            let mut result = VaultRevokeResult::default();
            let mut found = false;
            if let Some(session) = local {
                match self.vault.revoke(session, p.item.as_deref()) {
                    Ok((r, touched)) => {
                        found = true;
                        result = r;
                        let sessions = self.sessions.lock().expect("sessions");
                        for s in touched {
                            if let Some(session) = sessions.get(&s) {
                                session.set_keys(self.vault.keys_of(s));
                            }
                        }
                    }
                    Err(e) if e.code == code::NO_SUCH_GRANT => {}
                    Err(e) => return Err(e),
                }
            }
            let relayed: Vec<(Arc<Relay>, Option<u64>)> = match &p.session {
                Some(r) if local.is_none() => {
                    let (relay, foreign) = self.foreign(r).ok_or_else(|| {
                        RpcError::new(code::NO_SUCH_SESSION, format!("no session {r:?}"))
                    })?;
                    vec![(relay, Some(foreign))]
                }
                Some(_) => Vec::new(),
                None => self.vault_relays().into_iter().map(|r| (r, None)).collect(),
            };
            for (relay, foreign) in relayed {
                match relay.vault_revoke(foreign, p.item.as_deref()).await {
                    Ok(r) => {
                        found = true;
                        result.revoked.extend(r.revoked);
                        for name in r.exposed {
                            if !result.exposed.contains(&name) {
                                result.exposed.push(name);
                            }
                        }
                    }
                    Err(e) if e.code == code::NO_SUCH_GRANT => {}
                    Err(e) => return Err(e),
                }
            }
            if !found {
                return Err(RpcError::new(code::NO_SUCH_GRANT, "no live grant matches"));
            }
            Ok(json!(result))
        }
        .await;
        answer(&out, id, result);
    }

    /// Relayed daemons that offer `vault`.
    fn vault_relays(&self) -> Vec<Arc<Relay>> {
        self.relays
            .lock()
            .expect("relays")
            .values()
            .filter(|r| r.has_vault() && !r.is_dead())
            .cloned()
            .collect()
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

    /// `usage.report` (spec 014 contracts/rpc.md): checked at the trust
    /// boundary; the transcript path is checked by the usage worker.
    fn usage_report(&self, params: Value) -> Result<Value, RpcError> {
        let size = serde_json::to_vec(&params)
            .map(|v| v.len())
            .unwrap_or(usize::MAX);
        if size > rpc::USAGE_REPORT_MAX {
            return Err(invalid(format!(
                "usage.report is larger than {} bytes",
                rpc::USAGE_REPORT_MAX
            )));
        }
        let p: rpc::UsageReportParams = rpc::params(params)?;
        crate::usage::validate(&p.claude, crate::now_ms()).map_err(invalid)?;
        let id = self.find(&self.sessions.lock().expect("sessions"), &p.session)?;
        // The session's transcript (spec 019 D14), when it is allow-listed.
        if let Some(path) = &p.claude.transcript_path
            && let Some(s) = self.sessions.lock().expect("sessions").get(&id)
            && let Some(canon) = std::path::Path::new(path).canonicalize().ok()
            && let Ok(src) = divider_proto::history::SourceId::transcript(&canon.to_string_lossy())
        {
            s.send(Cmd::HistoryTranscript(src));
        }
        self.usage.report(id, p.claude);
        Ok(json!({}))
    }

    /// `status.report`: a hook event, checked at the trust boundary. A
    /// `working` report that raises the turn of a session with a working
    /// tree is answered once the start checkpoint is recorded or 2 s
    /// passed (spec 017 FR-007; `None`: answered later on `out`).
    fn report(
        &self,
        out: &Outbox,
        req: u64,
        mut p: ReportParams,
    ) -> Result<Option<Value>, RpcError> {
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
        if p.state != rpc::ReportState::Working {
            sessions[&id].send(Cmd::Hook(p, None));
            return Ok(Some(json!({})));
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        sessions[&id].send(Cmd::Hook(p, Some(tx)));
        let (changes, out) = (self.changes.clone(), out.clone());
        tokio::spawn(async move {
            if let Ok(Some(turn)) = rx.await {
                changes.wait_start(id, turn).await;
            }
            answer(&out, req, Ok(json!({})));
        });
        Ok(None)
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

    pub(crate) fn kill(&self, p: SessionRef) -> Result<Value, RpcError> {
        let mut sessions = self.sessions.lock().expect("sessions");
        let id = self.find(&sessions, &p.session)?;
        let session = sessions.remove(&id).expect("found");
        self.retire(session);
        log!("session {id} killed");
        self.end_helpers_locked(&mut sessions, id);
        self.save_live(&sessions);
        drop(sessions);
        self.links.parent_ended(id);
        Ok(json!({}))
    }

    /// Ends a session removed from the map; it stays reachable for a
    /// handover until its owner is gone.
    fn retire(&self, session: Session) {
        session.send(Cmd::Kill);
        self.paste.mark_ended(session.id);
        self.status.remove(session.id);
        self.vault.session_ended(session.id, true);
        let mut dying = self.dying.lock().expect("dying");
        dying.retain(|s| s.info().state == divider_proto::rpc::SessionState::Running);
        dying.push(session);
    }

    /// Session `root` ended: kill and remove its helpers, recursively,
    /// except those started to outlive their parent (spec 004 R8).
    fn end_helpers(&self, root: u64) {
        let mut sessions = self.sessions.lock().expect("sessions");
        if self.end_helpers_locked(&mut sessions, root) {
            self.save_live(&sessions);
        }
        drop(sessions);
        self.links.parent_ended(root);
    }

    fn end_helpers_locked(&self, sessions: &mut BTreeMap<u64, Session>, root: u64) -> bool {
        let infos: Vec<SessionInfo> = sessions.values().map(Session::info).collect();
        let doomed = subtree(infos.iter().map(|i| (i.id, i.parent, i.outlive)), root);
        for id in &doomed {
            if let Some(s) = sessions.remove(id) {
                self.retire(s);
                log!("session {id} ended with its parent");
            }
            // Local helpers of ours may have helpers on other hosts.
            self.links.parent_ended(*id);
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
        conn.channels
            .insert(p.channel, Route::Local { session: id, sub });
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
        match (p.channel, p.session) {
            (Some(channel), _) => match conn.channels.remove(&channel) {
                Some(Route::Local { session, sub }) => {
                    if let Some(s) = self.sessions.lock().expect("sessions").get(&session) {
                        s.send(Cmd::Detach { sub });
                    }
                }
                Some(Route::Relayed { relay, channel }) => {
                    relay.channel_request(method::SESSION_DETACH, json!({}), channel);
                }
                None => {}
            },
            (None, Some(r)) => {
                let sessions = self.sessions.lock().expect("sessions");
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
    pub(crate) fn save_live(&self, sessions: &BTreeMap<u64, Session>) {
        if let Err(e) = std::fs::write(&self.paths.live, sessions.len().to_string()) {
            log!("cannot write {}: {e}", self.paths.live.display());
        }
    }

    /// Adds sessions restored from a handover.
    #[cfg(unix)]
    pub(crate) fn adopt(&self, restored: Vec<Session>) {
        let mut sessions = self.sessions.lock().expect("sessions");
        for s in restored {
            let info = s.info();
            let cwd = crate::session::start_dir(
                Some(&info.cwd)
                    .filter(|c| !c.is_empty())
                    .map(String::as_str),
            )
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default();
            self.usage
                .session_started(s.id, crate::usage::Meta::new(cwd, s.pid, &[]));
            self.status.add(s.id);
            self.status.publish(s.id, &s.info().status);
            sessions.insert(s.id, s);
        }
        self.save_live(&sessions);
        self.changes.adopted(sessions.keys().copied());
    }
}

/// Requests whose `session` may name another daemon's session.
const FORWARDED: &[&str] = &[
    method::SESSION_RENAME,
    method::SESSION_KILL,
    method::SESSION_ATTACH,
    method::SESSION_DETACH,
    method::STATUS_GET,
    method::STATUS_REPORT,
    method::SESSION_SEND,
    method::SESSION_PASTE,
    method::SESSION_KEYS,
    method::SESSION_READ,
    method::SESSION_WAIT,
    method::HISTORY_LOCATE,
    method::SESSION_RECORD,
];

/// A new lineage: 16 hex digits from the time, pid and instance.
fn new_lineage(instance: &str) -> String {
    use sha2::{Digest, Sha256};
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let digest = Sha256::digest(format!("{nanos}/{}/{instance}", std::process::id()));
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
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

/// Sends the response to request `id` on a connection.
pub(crate) fn answer(out: &Outbox, id: u64, result: Result<Value, RpcError>) {
    if let Ok(frame) = rpc::control_frame(&Message::Response { id, result }) {
        let _ = out.send((Priority::Control, frame));
    }
}

pub(crate) fn invalid(message: impl Into<String>) -> RpcError {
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

/// Where a client's attachment channel leads.
enum Route {
    Local { session: u64, sub: u64 },
    Relayed { relay: Arc<Relay>, channel: u32 },
}

struct Conn {
    id: u64,
    out: Outbox,
    hello: bool,
    /// The negotiated protocol.
    protocol: u32,
    /// Negotiated capabilities.
    caps: HashSet<String>,
    /// The peer is another daemon's host link (`hello.client_version`).
    link: bool,
    /// `hello.client_version` (a relaying daemon's version, spec 013).
    client_version: String,
    #[cfg(unix)]
    peer: Option<u32>,
    channels: HashMap<u32, Route>,
    streams: streams::Table,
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

fn internal(message: String) -> RpcError {
    RpcError::new(code::INTERNAL, message)
}

/// The `history.search` stream kind (spec 019): refusals before any credit,
/// then the search with this daemon's live sessions.
fn history_opener(me: std::sync::Weak<Daemon>) -> streams::Opener {
    Arc::new(move |params: Value, io: streams::StreamIo| {
        let me = me.clone();
        Box::pin(async move {
            use divider_proto::history as h;
            let Some(daemon) = me.upgrade() else {
                return io.refuse("the daemon is stopping");
            };
            let p: h::SearchParams = match serde_json::from_value(params) {
                Ok(p) => p,
                Err(e) => return io.refuse(&format!("bad search: {e}")),
            };
            if let Err(e) = p.validate() {
                return io.refuse(&e.to_string());
            }
            let store = daemon.history.clone();
            if let Some(src) = p.filters.source.clone() {
                let s = store.clone();
                let exists = tokio::task::spawn_blocking(move || {
                    crate::history::search::source_exists(&s, &src)
                })
                .await
                .unwrap_or(false);
                if !exists {
                    let id = p
                        .filters
                        .source
                        .as_ref()
                        .map(|s| s.to_string())
                        .unwrap_or_default();
                    return io.refuse(&format!("no such history: {id}"));
                }
            }
            let query = p.query.trim().to_owned();
            let scans = daemon
                .sessions
                .lock()
                .expect("sessions")
                .values()
                .filter(|s| s.info().record)
                .filter_map(|s| {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    s.try_send(Cmd::HistoryScan {
                        query: query.clone(),
                        reply: tx,
                    })
                    .then_some(rx)
                })
                .collect();
            let ctx = crate::history::search::Ctx {
                store,
                live: daemon.live_journals(),
                scans,
            };
            drop(daemon);
            crate::history::search::run(io, p, ctx).await;
        })
    })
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

    #[test]
    fn lineage_is_sixteen_hex_digits_and_new_each_time() {
        let a = new_lineage("0.0.1-x");
        assert_eq!(a.len(), 16);
        assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(a, new_lineage("0.0.1-x"));
    }
}
