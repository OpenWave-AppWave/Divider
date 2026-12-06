//! Divider client runtime: connect to a host — over the system `ssh`, on
//! this computer, or in a WSL distro — bootstrapping the daemon, manage
//! sessions, and attach with automatic reconnect and exact resume. API
//! contracts: `specs/002-daemon-ssh-reattach/contracts/client-api.md`,
//! `specs/006-local-host/contracts/client-api.md`,
//! `specs/007-windows-host/contracts/client-api.md`.

mod askpass;
pub mod bootstrap;
pub mod changes;
pub mod draft;
mod error;
mod files;
pub mod history;
mod hosts;
mod link;
mod local;
pub mod lsp;
mod media;
mod paste;
pub mod ports;
mod problem;
mod ssh;
pub mod sshconfig;
mod stream;
pub mod tasks;
pub mod trackers;
pub mod update;
pub mod usage;
pub mod vault;
mod wsl;

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use divider_proto::rpc::{
    AttachParams, AttachResult, DetachParams, DetachedNotice, ExitedNotice, FocusParams,
    HelloParams, HostConnectParams, KeysParams, LayoutKey, LayoutParams, LayoutResult, ReadParams,
    RemovedNotice, RenameParams, ResizeParams, SessionRef, StatusEntry, StatusSnapshot,
    VaultAuditParams, VaultAuditResult, VaultGrantsParams, VaultGrantsResult, VaultResolveParams,
    VaultRevokeParams, method,
};
use divider_proto::{Frame, Priority};
pub use divider_proto::{MIN_PROTOCOL, PROTOCOL_VERSION};
use serde_json::{Value, json};
use tokio::io::BufReader;
use tokio::sync::{mpsc, watch};

pub use askpass::askpass_main;
pub use bootstrap::ConnectReport;
pub use divider_proto::RpcError;
pub use divider_proto::fs::LIST_PAGE_MAX;
pub use divider_proto::media::{AudioStream, MediaInfo, PosterPlan, ServeResult, VideoStream};
pub use divider_proto::rpc::{
    AccountUsage, Billing, CostSource, LimitWindow, Merge, SessionUsage, Tokens, UsageChanged,
    UsageSnapshot, UsageSource,
};
pub use divider_proto::rpc::{
    AgentState, AuditEntry, AuditEvent, BlockedKind, CreateOptions, CreateParams, DetachReason,
    Grant, GrantMode, GrantRow, HelloResult, HostInfo, HostKind, KeyBadge, KeySource, KeysResult,
    LinkInfo, LinkState, ListParams, Problem, ProblemClass, ReadResult, RemoteRef, RevokedRow,
    Secret, SendParams, SendResult, SessionInfo, SessionPasteResult, SessionState, SessionStatus,
    SignInKind, SshTarget, StatusDetail, StatusRecord, StatusSource, VaultResolveResult,
    VaultRevokeResult, WaitParams, WaitReason, WaitResult, WaitUntil, capability, code,
    short_duration,
};
pub use divider_proto::skill;
/// Task wire types (spec 020).
pub use divider_proto::task;
pub use divider_proto::version;
/// Tracker references, slug, prompt helpers (spec 020).
pub use divider_tracker as tracker;
pub use error::Error;
pub use files::{
    CaseMode, Conflict, CreateKind, Downloaded, Entry, EntryKind, FileContent, FindItem,
    FindResult, FsChanged, FsInfo, HostPlatform, LinkTarget, ListResult, Progress, ReadFile,
    ReadHeader, Refused, SearchFile, SearchItem, SearchMatch, SearchParams, SearchStream,
    SearchSummary, Uploaded, WatchResult, WriteResult, join_remote, local_name, local_name_for,
    safe_entry_path, upload_id,
};
pub use hosts::{HostAddress, HostEntry, elevated, hosts, resolve, ssh_config_uses_match_exec};
pub use link::{BoxRead, BoxWrite};
use link::{Link, Sink};
pub use lsp::{LspConn, LspError, LspEvent, StopTarget};
pub use media::MediaProbe;
pub use paste::{PasteUpload, Pasted, over_limit, paste_limit, sniff_mime};
pub use problem::problem;
pub use stream::Stream;
pub use usage::{MergedAccount, MergedWindow, UsageBoard, usage_fmt};
pub use wsl::wsl_distros;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
/// Answers a prompt; `None` cancels.
pub type Prompter = Arc<dyn Fn(Prompt) -> BoxFuture<'static, Option<String>> + Send + Sync>;
/// Opens a connection to a daemon endpoint (see [`Client::connect_with`]).
type Dial = Arc<dyn Fn() -> BoxFuture<'static, std::io::Result<(BoxRead, BoxWrite)>> + Send + Sync>;

/// Consumed output between two acks (the daemon allows 512 KiB in flight).
const ACK_EVERY: u64 = 64 * 1024;
const RETRY_MAX: Duration = Duration::from_secs(120);

/// Wait before automatic attempt `attempt` (1-based, spec 011 R5): 250 ms,
/// then 1 s doubling to 2 min.
pub fn retry_delay(attempt: u32) -> Duration {
    match attempt {
        0 | 1 => Duration::from_millis(250),
        n => Duration::from_secs(1u64 << (n - 2).min(16)).min(RETRY_MAX),
    }
}

/// Which prompts a connection may show (spec 011 research R4).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PromptPolicy {
    /// Every attempt may prompt (CLI commands in a terminal).
    #[default]
    Always,
    /// The first attempt may prompt; later ones answer from the password
    /// cache only (owner actions in the desktop and TUI).
    Initial,
    /// No attempt prompts; a remembered password is reused once per attempt
    /// (desktop background).
    Never,
    /// `ssh` in batch mode, no prompt helper, no forwarded agent (daemon
    /// host links).
    Unattended,
}

impl PromptPolicy {
    /// After a connection succeeded: `Initial` stops prompting.
    fn after_success(self) -> PromptPolicy {
        match self {
            PromptPolicy::Initial => PromptPolicy::Never,
            p => p,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConnectOptions {
    /// Host address: `local`, `wsl:<name>`, an SSH config name or
    /// `user@host` (`ssh:<name>` forces SSH); see [`HostAddress`].
    pub host: String,
    pub ssh_program: PathBuf,
    /// Extra `ssh` arguments placed before the host, e.g. `["-F", "cfg"]`.
    pub ssh_args: Vec<OsString>,
    /// Directory with `<platform>/divider` (Windows: `<platform>/divider.exe`
    /// with `conpty.dll` and `OpenConsole.exe`); default `divider-hosts`
    /// next to the current executable.
    pub host_binaries: Option<PathBuf>,
    /// Program `ssh` runs for prompts; default the current executable,
    /// which must call [`askpass_main`] first thing in `main`.
    pub askpass_program: Option<PathBuf>,
    /// Which prompts the connection may show (default `Always`).
    pub prompts: PromptPolicy,
}

impl ConnectOptions {
    pub fn new(host: impl Into<String>) -> Self {
        Self {
            host: host.into(),
            ssh_program: PathBuf::from("ssh"),
            ssh_args: Vec::new(),
            host_binaries: None,
            askpass_program: None,
            prompts: PromptPolicy::Always,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    /// Confirm an unknown host key (answer `yes`, `no` or a fingerprint).
    HostKey,
    /// Password or key passphrase; remembered in memory by the client.
    Password,
    /// A 2FA or other keyboard-interactive answer; never remembered.
    Code,
    /// The host stops user processes at logout: enable lingering? (`yes`/`no`)
    EnableLinger,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub kind: PromptKind,
    pub text: String,
}

impl Prompt {
    /// Input should be hidden.
    pub fn is_secret(&self) -> bool {
        matches!(self.kind, PromptKind::Password | PromptKind::Code)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    Connecting,
    Connected,
    /// Waiting `next_in` before attempt `attempt`.
    Reconnecting {
        attempt: u32,
        error: String,
        next_in: Duration,
    },
    /// Stopped until [`Client::retry_now`]: an attempt needed a prompt the
    /// policy refused, or the server refused every key.
    SignIn {
        kind: SignInKind,
        problem: Problem,
    },
    /// Closed, or a fatal error stopped the supervisor (until `retry_now`).
    Disconnected {
        error: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachEvent {
    /// Reset the terminal and feed `bytes`; output continues at `seq`.
    Snapshot { seq: u64, bytes: Vec<u8> },
    /// Output at position `seq`, contiguous with what came before.
    Output { seq: u64, bytes: Vec<u8> },
    /// Another client made the session this size.
    Resized { cols: u16, rows: u16 },
    /// The program exited; the attachment stays open.
    Exited { exit_code: Option<u32> },
    /// Detached by someone else or the session was killed; no more events.
    Detached,
    /// The serving daemon lost its link to the session's host (spec 011);
    /// the session may still run: attach again with [`Client::attach_at`].
    Unreachable,
}

/// A change in the status of a host's sessions (spec 003).
#[derive(Debug, Clone, PartialEq)]
pub enum StatusEvent {
    /// Every session's current status (first event, and after each
    /// reconnect); replaces what you had.
    Snapshot(Vec<(u64, SessionStatus)>),
    Changed {
        session: u64,
        status: SessionStatus,
    },
    Removed {
        session: u64,
    },
    /// Usage and limits (spec 014): only on feeds opened with
    /// [`StatusOptions::usage`] against a daemon offering `usage`.
    Usage(UsageEvent),
}

/// Usage of a host (spec 014 contracts/client-api.md).
#[derive(Debug, Clone, PartialEq)]
pub enum UsageEvent {
    /// Replaces everything this host reported (also after every reconnect).
    Snapshot(UsageSnapshot),
    /// Replaces the listed records.
    Changed(UsageChanged),
}

/// Options of [`Client::subscribe_status_with`].
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct StatusOptions {
    /// Also deliver usage (only when the daemon negotiated `usage`).
    pub usage: bool,
}

impl StatusOptions {
    pub fn with_usage() -> Self {
        Self { usage: true }
    }
}

/// A connection to one host's daemon. Cheap to clone; the connection ends
/// when the last clone (and every `Attachment`) is dropped or on `close`.
#[derive(Clone)]
pub struct Client {
    shared: Arc<Shared>,
    _guard: Arc<CloseOnDrop>,
}

struct CloseOnDrop(Arc<Shared>);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl Client {
    /// Connects to the host `opts.host` names ([`HostAddress`]): over `ssh`,
    /// on this computer, or in a WSL distro, installing the daemon if needed.
    /// The prompter is only asked for SSH hosts, as `opts.prompts` allows.
    pub async fn connect(opts: ConnectOptions, prompter: Prompter) -> Result<Client, Error> {
        Self::start(Dialer::host(opts, prompter)?).await
    }

    /// Connects through `connect`, typically to this machine's daemon
    /// endpoint (`divider_core::ipc::connect`: a command inside a session,
    /// the WSL keeper, tests); no bootstrap. `connect` runs again for every
    /// reconnect.
    pub async fn connect_with<F, Fut, S>(connect: F) -> Result<Client, Error>
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = std::io::Result<S>> + Send + 'static,
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
    {
        let dial: Dial = Arc::new(move || {
            let stream = connect();
            Box::pin(async move {
                let (rd, wr) = tokio::io::split(stream.await?);
                Ok((Box::new(rd) as BoxRead, Box::new(wr) as BoxWrite))
            })
        });
        Self::start(Dialer::Stream(dial)).await
    }

    async fn start(dialer: Dialer) -> Result<Client, Error> {
        let shared = Arc::new(Shared {
            dialer,
            state: watch::channel(ConnectionState::Connecting).0,
            closed: watch::channel(false).0,
            link: Mutex::new(None),
            attachments: Mutex::new(HashMap::new()),
            next_channel: AtomicU32::new(1),
            info: Mutex::new(None),
            report: Mutex::new(None),
            feeds: Mutex::new(Vec::new()),
            next_feed: AtomicU64::new(1),
            streams: Default::default(),
            retry: Mutex::new(None),
            retry_wake: tokio::sync::Notify::new(),
            attempts: watch::channel(0).0,
            watches: Mutex::new(Default::default()),
            fs_changes: tokio::sync::broadcast::channel(256).0,
            changes_watches: Mutex::new(Default::default()),
            changes_events: tokio::sync::broadcast::channel(256).0,
            ports_events: tokio::sync::broadcast::channel(1024).0,
            ports_feeds: std::sync::atomic::AtomicUsize::new(0),
        });
        let link = shared.establish(None).await?;
        tokio::spawn(supervise(shared.clone(), link));
        Ok(Client {
            _guard: Arc::new(CloseOnDrop(shared.clone())),
            shared,
        })
    }

    /// The daemon of the current (or last) connection.
    pub fn info(&self) -> HelloResult {
        self.shared
            .info
            .lock()
            .expect("info")
            .clone()
            .expect("set by connect")
    }

    /// What the last bootstrap did (`None` for `connect_unix`).
    pub fn connect_report(&self) -> Option<ConnectReport> {
        self.shared.report.lock().expect("report").clone()
    }

    pub fn state(&self) -> watch::Receiver<ConnectionState> {
        self.shared.state.subscribe()
    }

    /// Stops reconnecting and ends the connection.
    pub async fn close(&self) {
        self.shared.close();
    }

    pub async fn list_sessions(&self) -> Result<Vec<SessionInfo>, Error> {
        self.shared
            .link()?
            .call(method::SESSION_LIST, json!({}))
            .await
    }

    /// Wakes the supervisor and runs one attempt now with `policy` (spec
    /// 011); the state after it. No-op when connected.
    pub async fn retry_now(&self, policy: PromptPolicy) -> ConnectionState {
        let state = self.shared.state.subscribe();
        if *state.borrow() == ConnectionState::Connected {
            return ConnectionState::Connected;
        }
        let mut attempts = self.shared.attempts.subscribe();
        attempts.borrow_and_update();
        *self.shared.retry.lock().expect("retry") = Some(policy);
        self.shared.retry_wake.notify_one();
        let _ = attempts.changed().await;
        state.borrow().clone()
    }

    /// Lineage of the connected daemon (spec 009); empty from protocol 1.
    pub fn lineage(&self) -> String {
        self.info().lineage
    }

    fn hosts_unsupported(&self) -> Error {
        Error::Rpc(RpcError::new(
            code::HOSTS_UNSUPPORTED,
            "the Divider daemon on this host is older than this client",
        ))
    }

    /// A call needing capability `hosts`.
    async fn hosts_call<T: serde::de::DeserializeOwned>(
        &self,
        name: &str,
        params: impl serde::Serialize,
    ) -> Result<T, Error> {
        if !self.info().has(capability::HOSTS) {
            return Err(self.hosts_unsupported());
        }
        match self.shared.link()?.call(name, params).await {
            Err(Error::Rpc(e)) if e.code == code::METHOD_NOT_FOUND => Err(self.hosts_unsupported()),
            r => r,
        }
    }

    /// `host.list`: hosts the daemon's machine reaches, with link states.
    pub async fn host_list(&self) -> Result<Vec<HostInfo>, Error> {
        self.hosts_call(method::HOST_LIST, json!({})).await
    }

    /// `host.connect`: one link attempt now; the link's state after it.
    pub async fn host_connect(&self, host: &str) -> Result<LinkInfo, Error> {
        let p = HostConnectParams { host: host.into() };
        self.hosts_call(method::HOST_CONNECT, p).await
    }

    /// `session.list {host}`: that host's own sessions through the daemon's
    /// link, with ids of this daemon.
    pub async fn list_sessions_on(&self, host: &str) -> Result<Vec<SessionInfo>, Error> {
        let p = ListParams {
            host: Some(host.into()),
        };
        self.hosts_call(method::SESSION_LIST, p).await
    }

    pub async fn create_session(&self, params: CreateParams) -> Result<SessionInfo, Error> {
        let info = self
            .shared
            .link()?
            .call(method::SESSION_CREATE, params)
            .await?;
        self.shared.session_created();
        Ok(info)
    }

    /// `create_session` with options (e.g. no Claude Code hook injection).
    pub async fn create_session_with(
        &self,
        params: CreateParams,
        options: CreateOptions,
    ) -> Result<SessionInfo, Error> {
        // An older daemon ignores `grants` and would start the session
        // without keys after receiving their values (spec 010 R11).
        if !options.grants.is_empty() && !self.info().has(capability::VAULT) {
            return Err(Error::NoVault);
        }
        // An older daemon would start it here instead (spec 011).
        if options.on.is_some() && !self.info().has(capability::HOSTS) {
            return Err(self.hosts_unsupported());
        }
        // `record` goes only to daemons with history (spec 019); an older
        // daemon records nothing anyway.
        let mut options = options;
        if !self.info().has(capability::HISTORY) {
            options.record = None;
        }
        let mut p = serde_json::to_value(params).expect("params serialize");
        if let (Some(p), Value::Object(o)) = (
            p.as_object_mut(),
            serde_json::to_value(options).expect("options serialize"),
        ) {
            p.extend(o);
        }
        let info = self.shared.link()?.call(method::SESSION_CREATE, p).await?;
        self.shared.session_created();
        Ok(info)
    }

    /// Capabilities of the connected daemon (spec 009 `hello`).
    pub fn capabilities(&self) -> Vec<String> {
        self.info().capabilities
    }

    /// A `vault.*` call; a daemon without `vault` → [`Error::NoVault`].
    async fn vault_call<T: serde::de::DeserializeOwned>(
        &self,
        name: &str,
        params: impl serde::Serialize,
    ) -> Result<T, Error> {
        if !self.info().has(capability::VAULT) {
            return Err(Error::NoVault);
        }
        match self.shared.link()?.call(name, params).await {
            Err(Error::Rpc(e)) if e.code == code::METHOD_NOT_FOUND => Err(Error::NoVault),
            r => r,
        }
    }

    /// `vault.grants`: keys held by sessions (one session's, or all).
    pub async fn vault_grants(&self, session: Option<&str>) -> Result<Vec<GrantRow>, Error> {
        let p = VaultGrantsParams {
            session: session.map(str::to_owned),
        };
        let r: VaultGrantsResult = self.vault_call(method::VAULT_GRANTS, p).await?;
        Ok(r.grants)
    }

    /// `vault.revoke`: a session's key, all keys of a session, or a key in
    /// every session.
    pub async fn vault_revoke(
        &self,
        session: Option<&str>,
        item: Option<&str>,
    ) -> Result<VaultRevokeResult, Error> {
        let p = VaultRevokeParams {
            session: session.map(str::to_owned),
            item: item.map(str::to_owned),
        };
        self.vault_call(method::VAULT_REVOKE, p).await
    }

    /// `vault.audit`: the host's audit log, newest first.
    pub async fn vault_audit(
        &self,
        limit: Option<u32>,
        before: Option<u64>,
    ) -> Result<Vec<AuditEntry>, Error> {
        let r: VaultAuditResult = self
            .vault_call(method::VAULT_AUDIT, VaultAuditParams { limit, before })
            .await?;
        Ok(r.entries)
    }

    /// `vault.resolve`: the project folder of `path` on the host.
    pub async fn vault_resolve(&self, path: &str) -> Result<VaultResolveResult, Error> {
        let p = VaultResolveParams { path: path.into() };
        self.vault_call(method::VAULT_RESOLVE, p).await
    }

    /// Summary and records of one session's status.
    pub async fn session_status(&self, session: &str) -> Result<StatusDetail, Error> {
        let p = SessionRef {
            session: session.into(),
        };
        self.shared.link()?.call(method::STATUS_GET, p).await
    }

    /// Live status of every session: a [`StatusEvent::Snapshot`] first,
    /// then each change in order; a new snapshot after every reconnect.
    pub async fn subscribe_status(&self) -> Result<StatusFeed, Error> {
        self.subscribe_status_with(StatusOptions::default()).await
    }

    /// Like [`Client::subscribe_status`], with options: with `usage`, a
    /// [`UsageEvent::Snapshot`] follows each status snapshot.
    pub async fn subscribe_status_with(&self, o: StatusOptions) -> Result<StatusFeed, Error> {
        let link = self.shared.link()?;
        let id = self.shared.next_feed.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::unbounded_channel();
        self.shared.feeds.lock().expect("feeds").push(Feed {
            id,
            tx,
            ready: false,
            usage: o.usage,
        });
        let feed = StatusFeed {
            client: self.clone(),
            id,
            rx,
        };
        // The daemon queues the snapshots before this response.
        link.call::<Value>(method::STATUS_SUBSCRIBE, self.shared.subscribe_params())
            .await
            .map(|_| feed)
    }

    /// One-shot usage of this host (`usage.get`); `USAGE_UNSUPPORTED`
    /// without a request when the daemon did not negotiate `usage`.
    pub async fn usage(&self, refresh: bool) -> Result<UsageSnapshot, Error> {
        let unsupported = || {
            Error::Rpc(RpcError::new(
                code::USAGE_UNSUPPORTED,
                "the Divider daemon on this host is older than this client (no usage)",
            ))
        };
        if !self.info().has(capability::USAGE) {
            return Err(unsupported());
        }
        let p = divider_proto::rpc::UsageGetParams { refresh };
        match self.shared.link()?.call(method::USAGE_GET, p).await {
            Err(Error::Rpc(e)) if e.code == code::METHOD_NOT_FOUND => Err(unsupported()),
            r => r,
        }
    }

    pub async fn rename_session(&self, session: &str, name: &str) -> Result<SessionInfo, Error> {
        let p = RenameParams {
            session: session.into(),
            name: name.into(),
        };
        self.shared.link()?.call(method::SESSION_RENAME, p).await
    }

    pub async fn kill_session(&self, session: &str) -> Result<(), Error> {
        let p = SessionRef {
            session: session.into(),
        };
        self.shared
            .link()?
            .call::<Value>(method::SESSION_KILL, p)
            .await
            .map(drop)
    }

    /// Detaches every client of `session`.
    pub async fn detach_all(&self, session: &str) -> Result<(), Error> {
        let p = DetachParams {
            channel: None,
            session: Some(session.into()),
        };
        self.shared
            .link()?
            .call::<Value>(method::SESSION_DETACH, p)
            .await
            .map(drop)
    }

    /// Types text into a session like a human: a paste, then Enter (spec
    /// 004). The daemon bounds the wait (`timeout_ms`).
    pub async fn send_text(&self, params: SendParams) -> Result<SendResult, Error> {
        self.retrying(method::SESSION_SEND, params).await
    }

    /// A request the daemon may answer `HANDOVER` (spec 009: it is being
    /// replaced by a new build and nothing was done): sent again once,
    /// when the client is connected to the new build.
    async fn retrying<P, T>(&self, name: &str, params: P) -> Result<T, Error>
    where
        P: serde::Serialize + Clone,
        T: serde::de::DeserializeOwned,
    {
        let link = self.shared.link()?;
        match link.call(name, params.clone()).await {
            Err(Error::Rpc(e)) if e.code == code::HANDOVER => {
                self.shared.next_link(&link).await?.call(name, params).await
            }
            r => r,
        }
    }

    /// Opens a byte stream of `kind` (spec 009 contracts/streams.md).
    pub async fn open_stream(&self, kind: &str, params: Value) -> Result<Stream, Error> {
        let link = self.shared.link()?;
        if !self.info().has(capability::STREAMS) {
            return Err(Error::Rpc(RpcError::new(
                code::STREAMS_UNSUPPORTED,
                "the daemon does not offer streams",
            )));
        }
        stream::open(&self.shared.streams, link, kind, params)
    }

    /// Presses named keys (`enter`, `ctrl+c`, `interrupt`…).
    pub async fn press_keys(&self, session: &str, keys: Vec<String>) -> Result<KeysResult, Error> {
        let p = KeysParams {
            session: session.into(),
            keys,
        };
        self.shared.link()?.call(method::SESSION_KEYS, p).await
    }

    /// The visible screen, or the last `lines` lines with history, as text.
    pub async fn read_session(
        &self,
        session: &str,
        lines: Option<u32>,
    ) -> Result<ReadResult, Error> {
        let p = ReadParams {
            session: session.into(),
            lines,
        };
        self.shared.link()?.call(method::SESSION_READ, p).await
    }

    /// Until the session stops working, exits or prints the text; the
    /// daemon answers at the latest after `timeout_ms`.
    pub async fn wait_session(&self, params: WaitParams) -> Result<WaitResult, Error> {
        self.retrying(method::SESSION_WAIT, params).await
    }

    /// The layout a client saved under `key` on this host (spec 005);
    /// `None` if nothing was saved.
    pub async fn get_layout(&self, key: &str) -> Result<Option<Value>, Error> {
        let p = LayoutKey { key: key.into() };
        let r: LayoutResult = self.shared.link()?.call(method::LAYOUT_GET, p).await?;
        Ok(Some(r.layout).filter(|l| !l.is_null()))
    }

    /// Saves `layout` under `key` on this host, replacing what was there.
    pub async fn set_layout(&self, key: &str, layout: Value) -> Result<(), Error> {
        let p = LayoutParams {
            key: key.into(),
            layout,
        };
        self.shared
            .link()?
            .call::<Value>(method::LAYOUT_SET, p)
            .await
            .map(drop)
    }

    pub async fn attach(&self, session: &str, cols: u16, rows: u16) -> Result<Attachment, Error> {
        self.attach_at(session, cols, rows, None).await
    }

    /// `attach` resuming at output position `last_seq` (exact resume after
    /// [`AttachEvent::Unreachable`]: no output lost or repeated).
    pub async fn attach_at(
        &self,
        session: &str,
        cols: u16,
        rows: u16,
        last_seq: Option<u64>,
    ) -> Result<Attachment, Error> {
        let link = self.shared.link()?;
        let channel = self.shared.next_channel.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::unbounded_channel();
        self.shared.attachments.lock().expect("attachments").insert(
            channel,
            Slot {
                session: session.to_owned(),
                cols,
                rows,
                tx,
                received: last_seq,
                snapshot: Vec::new(),
                focused: false,
            },
        );
        let params = AttachParams {
            session: session.into(),
            channel,
            cols,
            rows,
            last_seq,
            visible: true,
        };
        match link
            .call::<AttachResult>(method::SESSION_ATTACH, params)
            .await
        {
            Ok(result) => {
                // Reattach by id: names can change.
                if let Some(slot) = self
                    .shared
                    .attachments
                    .lock()
                    .expect("attachments")
                    .get_mut(&channel)
                {
                    slot.session = result.session.id.to_string();
                }
                Ok(Attachment {
                    client: self.clone(),
                    channel,
                    rx,
                    session: result.session,
                    consumed: last_seq.unwrap_or(0),
                    acked: last_seq.unwrap_or(0),
                    positioned: last_seq.is_some(),
                    detached: false,
                })
            }
            Err(e) => {
                self.shared
                    .attachments
                    .lock()
                    .expect("attachments")
                    .remove(&channel);
                Err(e)
            }
        }
    }
}

/// A live view of one session. Events arrive in stream order; feeding them
/// to one emulator reproduces the session exactly.
pub struct Attachment {
    client: Client,
    channel: u32,
    rx: mpsc::UnboundedReceiver<AttachEvent>,
    session: SessionInfo,
    consumed: u64,
    acked: u64,
    /// Output or a snapshot was received: `consumed` is a position.
    positioned: bool,
    detached: bool,
}

impl Attachment {
    pub fn session(&self) -> &SessionInfo {
        &self.session
    }

    /// The output position after the events taken so far (for
    /// [`Client::attach_at`]); `None` before the first output.
    pub fn position(&self) -> Option<u64> {
        self.positioned.then_some(self.consumed)
    }

    /// The next event; `None` once detached or the client closed. Taking
    /// events is what lets the daemon send more (credit).
    pub async fn next(&mut self) -> Option<AttachEvent> {
        let event = self.rx.recv().await?;
        let ack_now = match &event {
            AttachEvent::Output { seq, bytes } => {
                self.consumed = seq + bytes.len() as u64;
                self.positioned = true;
                self.consumed - self.acked >= ACK_EVERY
            }
            AttachEvent::Snapshot { seq, .. } => {
                self.consumed = *seq;
                self.positioned = true;
                true
            }
            _ => false,
        };
        if ack_now && let Some(link) = self.client.shared.current_link() {
            self.acked = self.consumed;
            link.send(
                Priority::Control,
                Frame::Ack {
                    channel: self.channel,
                    seq: self.consumed,
                },
            );
        }
        Some(event)
    }

    /// Sends keyboard input unchanged; dropped while reconnecting.
    pub fn send_input(&self, bytes: &[u8]) {
        if let Some(link) = self.client.shared.current_link() {
            for chunk in bytes.chunks(divider_proto::CHUNK) {
                link.send(
                    Priority::Input,
                    Frame::Input {
                        channel: self.channel,
                        data: chunk.to_vec(),
                    },
                );
            }
        }
    }

    /// The owner is (not) looking at this session (focused pane of a
    /// visible window, or a CLI attach): a `done` agent counts as seen.
    /// Kept across reconnects.
    pub fn set_focused(&self, focused: bool) {
        if let Some(slot) = self
            .client
            .shared
            .attachments
            .lock()
            .expect("attachments")
            .get_mut(&self.channel)
        {
            slot.focused = focused;
        }
        if let Some(link) = self.client.shared.current_link() {
            let p = FocusParams {
                channel: self.channel,
                focused,
            };
            link.send_request(Priority::Control, method::SESSION_FOCUS, p);
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        if let Some(slot) = self
            .client
            .shared
            .attachments
            .lock()
            .expect("attachments")
            .get_mut(&self.channel)
        {
            (slot.cols, slot.rows) = (cols, rows);
        }
        if let Some(link) = self.client.shared.current_link() {
            let p = ResizeParams {
                channel: self.channel,
                cols,
                rows,
            };
            link.send_request(Priority::Input, method::SESSION_RESIZE, p);
        }
    }

    pub async fn detach(mut self) -> Result<(), Error> {
        self.detached = true;
        self.client
            .shared
            .attachments
            .lock()
            .expect("attachments")
            .remove(&self.channel);
        let p = DetachParams {
            channel: Some(self.channel),
            session: None,
        };
        self.client
            .shared
            .link()?
            .call::<Value>(method::SESSION_DETACH, p)
            .await
            .map(drop)
    }
}

impl Drop for Attachment {
    fn drop(&mut self) {
        if self.detached {
            return;
        }
        self.client
            .shared
            .attachments
            .lock()
            .expect("attachments")
            .remove(&self.channel);
        if let Some(link) = self.client.shared.current_link() {
            let p = DetachParams {
                channel: Some(self.channel),
                session: None,
            };
            link.send_request(Priority::Control, method::SESSION_DETACH, p);
        }
    }
}

struct Slot {
    /// Session id (or the reference used to attach until the reply).
    session: String,
    cols: u16,
    rows: u16,
    tx: mpsc::UnboundedSender<AttachEvent>,
    /// End of the output received so far: where a reattach resumes.
    received: Option<u64>,
    snapshot: Vec<u8>,
    focused: bool,
}

/// Live status of a host's sessions; see [`Client::subscribe_status`].
pub struct StatusFeed {
    client: Client,
    id: u64,
    rx: mpsc::UnboundedReceiver<StatusEvent>,
}

impl StatusFeed {
    /// The next event; `None` once the client is closed.
    pub async fn next(&mut self) -> Option<StatusEvent> {
        self.rx.recv().await
    }
}

impl Drop for StatusFeed {
    fn drop(&mut self) {
        let shared = &self.client.shared;
        let mut feeds = shared.feeds.lock().expect("feeds");
        feeds.retain(|f| f.id != self.id);
        if feeds.is_empty()
            && let Some(link) = shared.current_link()
        {
            link.send_request(Priority::Control, method::STATUS_UNSUBSCRIBE, json!({}));
        }
    }
}

struct Feed {
    id: u64,
    tx: mpsc::UnboundedSender<StatusEvent>,
    /// Has had its first snapshot (changes before it are not for it).
    ready: bool,
    /// Wants usage events.
    usage: bool,
}

// One per client, never moved around: the size difference costs nothing.
#[allow(clippy::large_enum_variant)]
enum Dialer {
    Host {
        transport: Transport,
        opts: ConnectOptions,
        prompter: Prompter,
        cache: askpass::Cache,
        linger_declined: AtomicBool,
        /// The SSH host turned out to be Windows: reconnects skip `sh -s`.
        windows: AtomicBool,
        /// The policy of the next automatic attempt.
        policy: Mutex<PromptPolicy>,
    },
    Stream(Dial),
}

/// How the bootstrap's `sh -s` is reached (specs/006 contracts/transports.md).
enum Transport {
    Ssh,
    Local,
    Wsl { program: PathBuf, distro: String },
}

impl Transport {
    /// No first bootstrap line within this time fails the connect (SSH has
    /// its own `ConnectTimeout` and may wait for the owner's prompts).
    fn hello_timeout(&self) -> Option<Duration> {
        match self {
            Transport::Ssh => None,
            Transport::Local => Some(Duration::from_secs(30)),
            Transport::Wsl { .. } => Some(Duration::from_secs(60)),
        }
    }

    fn timed_out(&self) -> Error {
        let limit = self.hello_timeout().map_or(0, |d| d.as_secs());
        let msg = match self {
            Transport::Wsl { distro, .. } => {
                format!("wsl: distro {distro:?} did not start within {limit} s")
            }
            _ => format!("local: the shell did not answer within {limit} s"),
        };
        Error::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, msg))
    }

    /// The error for a transport that ended during the bootstrap, from its
    /// last stderr lines.
    fn ended(&self, why: String) -> Error {
        match self {
            Transport::Ssh => Error::Ssh(if why.is_empty() {
                "connection closed during bootstrap".into()
            } else {
                why
            }),
            Transport::Local => Error::Io(std::io::Error::other(if why.is_empty() {
                "local: the shell ended during bootstrap".to_owned()
            } else {
                format!("local: {why}")
            })),
            Transport::Wsl { .. } => Error::Io(std::io::Error::other(if why.is_empty() {
                "wsl: wsl.exe ended during bootstrap".to_owned()
            } else {
                format!("wsl: {why}")
            })),
        }
    }

    /// A failed bootstrap: the transport's own message for a timeout or an
    /// ended stream (after it finished writing why), else the error. Also
    /// the transport's exit code when the stream ended.
    async fn failed(
        &self,
        child: &mut tokio::process::Child,
        stderr: &ssh::StderrTail,
        e: Error,
    ) -> (Error, Option<Option<i32>>) {
        match e {
            Error::Io(e) if e.kind() == std::io::ErrorKind::TimedOut => {
                let _ = child.start_kill();
                (self.timed_out(), None)
            }
            Error::Disconnected | Error::Io(_) => {
                let status = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                let _ = child.start_kill();
                tokio::time::sleep(Duration::from_millis(50)).await;
                let code = status.ok().and_then(Result::ok).and_then(|s| s.code());
                (self.ended(stderr.text()), Some(code))
            }
            e => {
                let _ = child.start_kill();
                (e, None)
            }
        }
    }
}

pub(crate) type Dialed = (
    BoxRead,
    BoxWrite,
    Option<tokio::process::Child>,
    Option<ConnectReport>,
);

/// A bootstrap attempt that did not reach `DIVIDER1 PROXY`.
struct Failure {
    error: Error,
    /// The remote shell could not run this bootstrap: the stream ended
    /// before HELLO while `ssh` itself did not fail (exit 255), or a POSIX
    /// layer on Windows answered (specs/007 contracts/bootstrap-windows.md).
    wrong_shell: bool,
}

impl From<Error> for Failure {
    fn from(error: Error) -> Failure {
        Failure {
            error,
            wrong_shell: false,
        }
    }
}

impl Dialer {
    fn host(mut opts: ConnectOptions, prompter: Prompter) -> Result<Dialer, Error> {
        let transport = match HostAddress::parse(&opts.host)? {
            HostAddress::Local => Transport::Local,
            HostAddress::Wsl(distro) => Transport::Wsl {
                program: wsl::program().ok_or_else(wsl::unavailable)?,
                distro,
            },
            HostAddress::Ssh(host) => {
                opts.host = host;
                Transport::Ssh
            }
        };
        Ok(Dialer::Host {
            transport,
            policy: Mutex::new(opts.prompts),
            opts,
            prompter,
            cache: Default::default(),
            linger_declined: AtomicBool::new(false),
            windows: AtomicBool::new(false),
        })
    }

    /// The host this dialer reaches, for [`problem`].
    fn address(&self) -> HostAddress {
        match self {
            Dialer::Host {
                transport: Transport::Ssh,
                opts,
                ..
            } => HostAddress::Ssh(opts.host.clone()),
            Dialer::Host {
                transport: Transport::Wsl { distro, .. },
                ..
            } => HostAddress::Wsl(distro.clone()),
            _ => HostAddress::Local,
        }
    }

    /// One attempt; `policy` overrides the stored one (`retry_now`).
    async fn dial(&self, policy: Option<PromptPolicy>) -> Result<Dialed, Error> {
        let (transport, opts, windows, stored) = match self {
            Dialer::Stream(dial) => {
                let (rd, wr) = dial().await?;
                return Ok((rd, wr, None, None));
            }
            Dialer::Host {
                transport,
                opts,
                windows,
                policy,
                ..
            } => (transport, opts, windows, policy),
        };
        let policy = policy.unwrap_or(*stored.lock().expect("policy"));
        let dialed = self.dial_with(transport, opts, windows, policy).await;
        if dialed.is_ok() {
            *stored.lock().expect("policy") = policy.after_success();
        } else if policy == PromptPolicy::Initial {
            // `Initial` is the first attempt only.
            *stored.lock().expect("policy") = PromptPolicy::Never;
        }
        dialed
    }

    async fn dial_with(
        &self,
        transport: &Transport,
        opts: &ConnectOptions,
        windows: &AtomicBool,
        policy: PromptPolicy,
    ) -> Result<Dialed, Error> {
        #[cfg(windows)]
        if matches!(transport, Transport::Local) {
            return local::dial(opts.host_binaries.as_deref()).await;
        }
        #[cfg(not(windows))]
        let _ = opts;
        let ssh = matches!(transport, Transport::Ssh);
        if ssh && windows.load(Ordering::Relaxed) {
            return self.bootstrap(true, policy).await.map_err(|f| f.error);
        }
        match self.bootstrap(false, policy).await {
            Ok(dialed) => Ok(dialed),
            Err(first) if ssh && first.wrong_shell => match self.bootstrap(true, policy).await {
                Ok(dialed) => {
                    windows.store(true, Ordering::Relaxed);
                    Ok(dialed)
                }
                // Not Windows either: the first answer explains best.
                Err(second) if second.wrong_shell => Err(first.error),
                Err(second) => Err(second.error),
            },
            Err(f) => Err(f.error),
        }
    }

    /// One bootstrap over a new transport process: spec 002's `sh -s`, or
    /// with `windows` the PowerShell bootstrap (SSH only).
    async fn bootstrap(&self, windows: bool, policy: PromptPolicy) -> Result<Dialed, Failure> {
        let Dialer::Host {
            transport,
            opts,
            prompter,
            cache,
            linger_declined,
            ..
        } = self
        else {
            unreachable!("only host dialers bootstrap")
        };
        // Lives until the bootstrap is done (ssh asks before it).
        let mut _askpass = None;
        let mut record = None;
        let (mut child, stderr) = match transport {
            Transport::Ssh => {
                let askpass = match policy {
                    PromptPolicy::Unattended => None,
                    p => Some(
                        askpass::Askpass::start(
                            prompter.clone(),
                            cache.clone(),
                            matches!(p, PromptPolicy::Always | PromptPolicy::Initial),
                        )
                        .await
                        .map_err(Error::from)?,
                    ),
                };
                let remote = if windows {
                    bootstrap::windows_command()
                } else {
                    vec!["sh".to_owned(), "-s".to_owned()]
                };
                let spawned = ssh::spawn(opts, askpass.as_ref(), &remote)?;
                record = askpass.as_ref().map(|a| a.record.clone());
                _askpass = askpass;
                spawned
            }
            Transport::Local => local::spawn()?,
            Transport::Wsl { program, distro } => wsl::spawn(program, distro)?,
        };
        // A refused prompt, or a password/code that did not work under a
        // policy that does not keep prompting: sign-in needed (spec 011).
        let sign_in = |error: Error| -> Error {
            let r = record
                .as_ref()
                .map(|r| *r.lock().expect("record"))
                .unwrap_or_default();
            match (&error, r.refused, r.asked) {
                (Error::Ssh(_) | Error::Disconnected | Error::Io(_), Some(k), _) => {
                    Error::SignIn(k)
                }
                (Error::Ssh(s), None, Some(k))
                    if policy != PromptPolicy::Always && s.contains("Permission denied (") =>
                {
                    Error::SignIn(k)
                }
                _ => error,
            }
        };
        let mut wr = child.stdin.take().expect("piped stdin");
        let mut rd = BufReader::new(child.stdout.take().expect("piped stdout"));
        let script = if windows { "" } else { bootstrap::SCRIPT };
        let hello =
            match bootstrap::hello(&mut rd, &mut wr, script, transport.hello_timeout()).await {
                Ok(h) if bootstrap::windows_posix(&h.os) => {
                    let _ = child.start_kill();
                    return Err(Failure {
                        error: Error::UnsupportedPlatform {
                            os: h.os,
                            arch: h.arch,
                        },
                        wrong_shell: true,
                    });
                }
                Ok(h) => h,
                Err(e) => {
                    let (error, ended) = transport.failed(&mut child, &stderr, e).await;
                    // `ssh` exits 255 for its own failures (connect, auth).
                    let wrong_shell = matches!(ended, Some(code) if code != Some(255));
                    return Err(Failure {
                        error: sign_in(error),
                        wrong_shell,
                    });
                }
            };
        let ask_linger = || -> BoxFuture<'_, bool> {
            Box::pin(async move {
                // Local and WSL sessions end with the login or the distro by
                // design; background connections never ask.
                if !matches!(transport, Transport::Ssh)
                    || !matches!(policy, PromptPolicy::Always | PromptPolicy::Initial)
                    || linger_declined.load(Ordering::Relaxed)
                {
                    return false;
                }
                let text = "This host stops your programs when you log out. Keep Divider sessions \
                            running after logout? This runs `loginctl enable-linger` for your account. [yes/no]";
                let answer = prompter(Prompt {
                    kind: PromptKind::EnableLinger,
                    text: text.into(),
                })
                .await;
                let yes =
                    answer.is_some_and(|a| matches!(a.trim().to_lowercase().as_str(), "y" | "yes"));
                linger_declined.store(!yes, Ordering::Relaxed);
                yes
            })
        };
        let find =
            |platform: &str| bootstrap::find_host_binary(opts.host_binaries.as_deref(), platform);
        let copy = matches!(transport, Transport::Wsl { .. });
        match bootstrap::install(&mut rd, &mut wr, &hello, find, ask_linger, copy).await {
            Ok(report) => {
                if let Transport::Wsl { program, distro } = transport {
                    wsl::start_keeper(program, distro, &report.install_id);
                }
                Ok((Box::new(rd), Box::new(wr), Some(child), Some(report)))
            }
            Err(e) => Err(transport.failed(&mut child, &stderr, e).await.0.into()),
        }
    }
}

/// Transport and bootstrap up to `DIVIDER1 PROXY`, for a daemon host link
/// (spec 011 R9): the raw stream to the host's daemon, no [`Client`]. The
/// transport process lives as long as the returned reader. `opts.prompts`
/// must be `Unattended`.
pub async fn dial(opts: ConnectOptions) -> Result<(BoxRead, BoxWrite, ConnectReport), Error> {
    if opts.prompts != PromptPolicy::Unattended {
        return Err(Error::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "dial needs PromptPolicy::Unattended",
        )));
    }
    let prompter: Prompter = Arc::new(|_| Box::pin(async { None }));
    let dialer = Dialer::host(opts, prompter)?;
    let (rd, wr, child, report) = dialer.dial(None).await?;
    let report = report.ok_or_else(|| Error::Protocol("no bootstrap report".into()))?;
    Ok((Box::new(link::ChildRead::new(rd, child)), wr, report))
}

struct Shared {
    dialer: Dialer,
    state: watch::Sender<ConnectionState>,
    closed: watch::Sender<bool>,
    link: Mutex<Option<Arc<Link>>>,
    attachments: Mutex<HashMap<u32, Slot>>,
    next_channel: AtomicU32,
    info: Mutex<Option<HelloResult>>,
    report: Mutex<Option<ConnectReport>>,
    feeds: Mutex<Vec<Feed>>,
    next_feed: AtomicU64,
    /// Byte streams of the current link (spec 009).
    streams: Arc<stream::Streams>,
    /// `retry_now`: the policy of the attempt asked for, and the wake-up.
    retry: Mutex<Option<PromptPolicy>>,
    retry_wake: tokio::sync::Notify,
    /// Counts finished supervisor attempts (`retry_now` waits for one).
    attempts: watch::Sender<u64>,
    /// Paths this client watches (spec 015), re-sent after reconnects.
    watches: Mutex<std::collections::BTreeSet<String>>,
    /// `fs.changed` notifications.
    fs_changes: tokio::sync::broadcast::Sender<divider_proto::fs::FsChanged>,
    /// Working trees this client watches for changes (spec 017).
    changes_watches: Mutex<std::collections::BTreeSet<String>>,
    /// `changes.changed` notifications.
    changes_events: tokio::sync::broadcast::Sender<divider_proto::changes::ChangesChanged>,
    /// `ports.*` notifications (spec 018).
    ports_events: tokio::sync::broadcast::Sender<ports::PortEvent>,
    /// Open port feeds: re-subscribed after reconnects.
    ports_feeds: std::sync::atomic::AtomicUsize,
}

impl Shared {
    fn current_link(&self) -> Option<Arc<Link>> {
        self.link
            .lock()
            .expect("link")
            .clone()
            .filter(|l| !l.is_dead())
    }

    fn link(&self) -> Result<Arc<Link>, Error> {
        if *self.closed.borrow() {
            return Err(Error::Closed);
        }
        self.current_link().ok_or(Error::Disconnected)
    }

    fn close(&self) {
        self.closed.send_replace(true);
        if let Some(link) = self.link.lock().expect("link").take() {
            link.kill("closed");
        }
        self.state.send_replace(ConnectionState::Disconnected {
            error: "closed".into(),
        });
    }

    /// A session was created: a WSL distro's keeper must be running.
    fn session_created(&self) {
        if let Dialer::Host {
            transport: Transport::Wsl { program, distro },
            ..
        } = &self.dialer
            && let Some(report) = self.report.lock().expect("report").as_ref()
        {
            wsl::start_keeper(program, distro, &report.install_id);
        }
    }

    /// The link after `old`: a reconnect (a handover replaced the daemon),
    /// or `old` itself if it is still up after a moment (the handover
    /// failed and the old daemon serves on).
    async fn next_link(&self, old: &Arc<Link>) -> Result<Arc<Link>, Error> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        let patience = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            match self.current_link() {
                Some(l) if !Arc::ptr_eq(&l, old) => return Ok(l),
                Some(l) if tokio::time::Instant::now() >= patience => return Ok(l),
                _ if *self.closed.borrow() => return Err(Error::Closed),
                _ if tokio::time::Instant::now() >= deadline => return Err(Error::Disconnected),
                _ => tokio::time::sleep(Duration::from_millis(50)).await,
            }
        }
    }

    /// `hello`: protocol 2 with this client's capabilities, or protocol 1
    /// for a daemon that only speaks it (contracts/protocol-v2.md).
    async fn hello(link: &Link) -> Result<HelloResult, Error> {
        let hello = |protocol: u32, capabilities: Vec<String>| HelloParams {
            protocol,
            client_version: divider_proto::VERSION.into(),
            capabilities,
        };
        let caps = [
            capability::STREAMS,
            capability::HANDOVER,
            capability::INSTANCES,
            capability::VAULT,
            capability::PASTE,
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
        let first = hello(PROTOCOL_VERSION, caps.map(String::from).to_vec());
        match link.call(method::HELLO, first).await {
            Err(Error::Rpc(e)) if e.code == code::PROTOCOL_MISMATCH => {
                link.call(method::HELLO, hello(1, Vec::new())).await
            }
            r => r,
        }
    }

    async fn establish(self: &Arc<Self>, policy: Option<PromptPolicy>) -> Result<Arc<Link>, Error> {
        let (rd, wr, child, report) = self.dialer.dial(policy).await?;
        let sink: Arc<dyn Sink> = self.clone();
        let link = Link::start(rd, wr, child, Arc::downgrade(&sink));
        let info: HelloResult = match Self::hello(&link).await {
            Ok(info) => info,
            Err(Error::Disconnected) => {
                let why = link.reason().unwrap_or_default();
                return Err(Error::Protocol(format!(
                    "connection lost during hello: {why}"
                )));
            }
            Err(Error::Rpc(e)) if e.code == code::PROTOCOL_MISMATCH => {
                link.kill("hello failed");
                return Err(Error::TooOld {
                    host: self.dialer.address().to_string(),
                    version: too_old_version(&e.message),
                });
            }
            Err(e) => {
                link.kill("hello failed");
                return Err(e);
            }
        };
        if *self.closed.borrow() {
            link.kill("closed");
            return Err(Error::Closed);
        }
        let previous = self.info.lock().expect("info").replace(info.clone());
        if previous.is_some_and(|p| !info.same_sessions_as(&p)) {
            // Another daemon (restarted, rebooted host): its session ids
            // name different sessions, so nothing is re-attached by id. A
            // handover keeps the lineage: same sessions (spec 009).
            for (_, slot) in self.attachments.lock().expect("attachments").drain() {
                let _ = slot.tx.send(AttachEvent::Detached);
            }
        }
        *self.report.lock().expect("report") = report;
        *self.link.lock().expect("link") = Some(link.clone());
        self.state.send_replace(ConnectionState::Connected);
        Ok(link)
    }

    /// Re-attaches every open attachment from where its stream stopped.
    async fn reattach_all(&self, link: &Link) {
        let wanted: Vec<(AttachParams, bool)> = {
            let mut slots = self.attachments.lock().expect("attachments");
            slots
                .iter_mut()
                .map(|(&channel, s)| {
                    s.snapshot.clear();
                    let p = AttachParams {
                        session: s.session.clone(),
                        channel,
                        cols: s.cols,
                        rows: s.rows,
                        last_seq: s.received,
                        visible: true,
                    };
                    (p, s.focused)
                })
                .collect()
        };
        for (p, focused) in wanted {
            let channel = p.channel;
            match link.call::<AttachResult>(method::SESSION_ATTACH, p).await {
                Ok(_) => {
                    if focused {
                        let p = FocusParams { channel, focused };
                        link.send_request(Priority::Control, method::SESSION_FOCUS, p);
                    }
                }
                // The new link died too; the supervisor retries everything.
                Err(Error::Disconnected | Error::Closed) => return,
                // This attachment cannot resume (session gone, bad size…):
                // end it alone and go on with the others.
                Err(_) => {
                    if let Some(slot) = self
                        .attachments
                        .lock()
                        .expect("attachments")
                        .remove(&channel)
                    {
                        let _ = slot.tx.send(AttachEvent::Detached);
                    }
                }
            }
        }
    }

    /// Re-subscribes the status feeds on a new link (a snapshot follows).
    fn resubscribe(&self, link: &Link) {
        if !self.feeds.lock().expect("feeds").is_empty() {
            link.send_request(
                Priority::Control,
                method::STATUS_SUBSCRIBE,
                self.subscribe_params(),
            );
        }
    }

    /// `status.subscribe` params: usage when a feed wants it and the daemon
    /// negotiated it (never sent to an older daemon).
    fn subscribe_params(&self) -> Value {
        let usage = self.feeds.lock().expect("feeds").iter().any(|f| f.usage)
            && self
                .info
                .lock()
                .expect("info")
                .as_ref()
                .is_some_and(|i| i.has(capability::USAGE));
        json!(divider_proto::rpc::StatusSubscribeParams { usage })
    }

    /// Delivers a status notification to the feeds; `false` if it is not one.
    fn status_notification(&self, name: &str, params: &Value) -> bool {
        let event = match name {
            method::STATUS_SNAPSHOT => {
                let Ok(s) = serde_json::from_value::<StatusSnapshot>(params.clone()) else {
                    return true;
                };
                let event = StatusEvent::Snapshot(
                    s.sessions
                        .into_iter()
                        .map(|e| (e.session, e.status))
                        .collect(),
                );
                let mut feeds = self.feeds.lock().expect("feeds");
                feeds.retain_mut(|f| {
                    f.ready = true;
                    f.tx.send(event.clone()).is_ok()
                });
                return true;
            }
            method::STATUS_CHANGED => {
                let Ok(e) = serde_json::from_value::<StatusEntry>(params.clone()) else {
                    return true;
                };
                StatusEvent::Changed {
                    session: e.session,
                    status: e.status,
                }
            }
            method::STATUS_REMOVED => {
                let Ok(r) = serde_json::from_value::<RemovedNotice>(params.clone()) else {
                    return true;
                };
                StatusEvent::Removed { session: r.session }
            }
            method::USAGE_SNAPSHOT | method::USAGE_CHANGED => {
                let event = if name == method::USAGE_SNAPSHOT {
                    serde_json::from_value(params.clone()).map(UsageEvent::Snapshot)
                } else {
                    serde_json::from_value(params.clone()).map(UsageEvent::Changed)
                };
                let Ok(event) = event.map(StatusEvent::Usage) else {
                    return true;
                };
                self.feeds
                    .lock()
                    .expect("feeds")
                    .retain(|f| !f.ready || !f.usage || f.tx.send(event.clone()).is_ok());
                return true;
            }
            _ => return false,
        };
        self.feeds
            .lock()
            .expect("feeds")
            .retain(|f| !f.ready || f.tx.send(event.clone()).is_ok());
        true
    }
}

impl Sink for Shared {
    fn frame(&self, link: &Link, frame: Frame) -> Result<(), String> {
        if frame.is_v2() {
            self.streams.frame(link, frame);
            return Ok(());
        }
        let mut slots = self.attachments.lock().expect("attachments");
        match frame {
            Frame::Output { channel, seq, data } => {
                let Some(slot) = slots.get_mut(&channel) else {
                    return Ok(());
                };
                let end = seq + data.len() as u64;
                let (seq, data) = match slot.received {
                    Some(have) if seq > have => {
                        return Err(format!(
                            "gap in output of channel {channel}: have {have}, got {seq}"
                        ));
                    }
                    Some(have) if end <= have => return Ok(()), // duplicate
                    Some(have) => (have, data[(have - seq) as usize..].to_vec()),
                    None => (seq, data),
                };
                slot.received = Some(end);
                let _ = slot.tx.send(AttachEvent::Output { seq, bytes: data });
            }
            Frame::Snapshot {
                channel,
                seq,
                last,
                data,
            } => {
                let Some(slot) = slots.get_mut(&channel) else {
                    return Ok(());
                };
                slot.snapshot.extend_from_slice(&data);
                if last {
                    slot.received = Some(seq);
                    let bytes = std::mem::take(&mut slot.snapshot);
                    let _ = slot.tx.send(AttachEvent::Snapshot { seq, bytes });
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn notification(&self, name: &str, params: Value) {
        if self.status_notification(name, &params) {
            return;
        }
        if name.starts_with("ports.") {
            if let Some(e) = ports::event(name, params) {
                let _ = self.ports_events.send(e);
            }
            return;
        }
        if name == method::CHANGES_CHANGED {
            if let Ok(c) = serde_json::from_value(params) {
                let _ = self.changes_events.send(c);
            }
            return;
        }
        if name == method::FS_CHANGED {
            if let Ok(c) = serde_json::from_value(params) {
                let _ = self.fs_changes.send(c);
            }
            return;
        }
        let channel = params["channel"].as_u64().unwrap_or(0) as u32;
        let mut slots = self.attachments.lock().expect("attachments");
        let event = match name {
            method::SESSION_RESIZED => {
                let Ok(p) = serde_json::from_value::<ResizeParams>(params) else {
                    return;
                };
                AttachEvent::Resized {
                    cols: p.cols,
                    rows: p.rows,
                }
            }
            method::SESSION_EXITED => {
                let Ok(p) = serde_json::from_value::<ExitedNotice>(params) else {
                    return;
                };
                AttachEvent::Exited {
                    exit_code: p.exit_code,
                }
            }
            method::SESSION_DETACHED => {
                let link_lost = serde_json::from_value::<DetachedNotice>(params)
                    .is_ok_and(|d| d.reason == Some(DetachReason::Link));
                if let Some(slot) = slots.remove(&channel) {
                    let _ = slot.tx.send(if link_lost {
                        AttachEvent::Unreachable
                    } else {
                        AttachEvent::Detached
                    });
                }
                return;
            }
            _ => return,
        };
        if let Some(slot) = slots.get(&channel) {
            let _ = slot.tx.send(event);
        }
    }
}

/// Keeps the connection alive: on a drop, reconnects with backoff (spec
/// 011 R5) and re-attaches, until the client is closed. Sign-in needed and
/// fatal problems stop it until `retry_now`.
async fn supervise(shared: Arc<Shared>, mut link: Arc<Link>) {
    let mut closed = shared.closed.subscribe();
    loop {
        let mut error = tokio::select! {
            reason = link.closed() => reason,
            _ = closed.wait_for(|c| *c) => {
                shared.streams.fail_all();
                return;
            }
        };
        // Streams are not resumed across reconnects.
        shared.streams.fail_all();
        // A `retry_now` asked for before this drop is stale.
        shared.retry.lock().expect("retry").take();
        let mut attempt = 0;
        // `true`: wait for `retry_now` only (stopped).
        let mut stopped = false;
        link = loop {
            let policy = if stopped {
                tokio::select! {
                    _ = shared.retry_wake.notified() => {}
                    _ = closed.wait_for(|c| *c) => return,
                }
                shared.retry.lock().expect("retry").take()
            } else {
                attempt += 1;
                let next_in = retry_delay(attempt);
                shared.state.send_replace(ConnectionState::Reconnecting {
                    attempt,
                    error: error.clone(),
                    next_in,
                });
                tokio::select! {
                    _ = tokio::time::sleep(next_in) => {}
                    _ = shared.retry_wake.notified() => {}
                    _ = closed.wait_for(|c| *c) => return,
                }
                shared.retry.lock().expect("retry").take()
            };
            let result = shared.establish(policy).await;
            shared.attempts.send_modify(|n| *n += 1);
            match result {
                Ok(l) => break l,
                Err(Error::Closed) => return,
                Err(e) => {
                    let p = problem(&shared.dialer.address(), &e);
                    error = e.to_string();
                    stopped = p.fatal;
                    if !stopped {
                        continue;
                    }
                    shared.state.send_replace(match (p.class, p.kind) {
                        (ProblemClass::SignIn, Some(kind)) => {
                            ConnectionState::SignIn { kind, problem: p }
                        }
                        _ => ConnectionState::Disconnected {
                            error: error.clone(),
                        },
                    });
                    attempt = 0;
                }
            }
        };
        shared.reattach_all(&link).await;
        shared.resubscribe(&link);
        ports::resubscribe(&shared, &link);
        tokio::spawn(rewatch(shared.clone(), link.clone()));
        tokio::spawn(changes::rewatch(shared.clone(), link.clone()));
    }
}

/// Re-sends the watches after a reconnect (spec 015), then tells
/// `fs_changes` subscribers to re-read everything (one synthetic rescan).
async fn rewatch(shared: Arc<Shared>, link: Arc<Link>) {
    let paths: Vec<String> = shared
        .watches
        .lock()
        .expect("watches")
        .iter()
        .cloned()
        .collect();
    if paths.is_empty() {
        return;
    }
    let files = shared
        .info
        .lock()
        .expect("info")
        .as_ref()
        .is_some_and(|i| i.has(capability::FILES));
    if files {
        for chunk in paths.chunks(divider_proto::fs::PATHS_MAX) {
            let p = divider_proto::fs::PathsParams {
                paths: chunk.to_vec(),
            };
            if link.call::<Value>(method::FS_WATCH, p).await.is_err() {
                break;
            }
        }
    }
    let _ = shared.fs_changes.send(divider_proto::fs::FsChanged {
        paths: Vec::new(),
        rescan: true,
    });
}

/// The version of the daemon named in a `PROTOCOL_MISMATCH` message
/// ("daemon <instance> speaks protocols …", spec 009 `server.rs`).
fn too_old_version(message: &str) -> Option<String> {
    let instance = message.strip_prefix("daemon ")?.split_whitespace().next()?;
    let v = divider_proto::version::of_instance(instance);
    divider_proto::version::cmp(v, v).map(|_| v.to_owned())
}

#[cfg(test)]
mod vault_gate_tests {
    //! Spec 010 T010: grants are never sent to a daemon without `vault`.
    use super::*;
    use divider_proto::{Message, rpc};
    use std::sync::Mutex as StdMutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test(flavor = "multi_thread")]
    async fn grants_are_refused_before_sending_to_an_old_daemon() {
        let seen: Arc<StdMutex<Vec<String>>> = Arc::default();
        let seen2 = seen.clone();
        let client = Client::connect_with(move || {
            let seen = seen2.clone();
            async move {
                let (ours, mut theirs) = tokio::io::duplex(1 << 16);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        let Ok(n) = theirs.read(&mut chunk).await else {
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
                            let Ok(Message::Request { id, method, .. }) = Message::decode(&json)
                            else {
                                continue;
                            };
                            seen.lock().unwrap().push(method.clone());
                            let result = (method == "hello").then(|| {
                                json!(HelloResult {
                                    protocol: 2,
                                    daemon_version: "0.0.1".into(),
                                    instance: "0.0.1-0000000000000000".into(),
                                    pid: 1,
                                    lost_sessions: 0,
                                    other_daemons: Vec::new(),
                                    elevated: false,
                                    capabilities: vec!["streams".into()],
                                    lineage: "x".into(),
                                })
                            });
                            let result = result.ok_or_else(|| RpcError::new(code::INTERNAL, "no"));
                            let frame =
                                rpc::control_frame(&Message::Response { id, result }).unwrap();
                            if theirs.write_all(&frame).await.is_err() {
                                return;
                            }
                        }
                    }
                });
                Ok(ours)
            }
        })
        .await
        .unwrap();
        assert!(!client.capabilities().iter().any(|c| c == "vault"));
        let mut opts = CreateOptions::default();
        opts.grants.push(Grant {
            item: "i".into(),
            version: 1,
            name: "n".into(),
            env: "K".into(),
            mode: GrantMode::Env,
            value: Secret::new("v".into()),
            project: "/p".into(),
            hosts: Vec::new(),
            methods: None,
            header: None,
        });
        let params = CreateParams {
            name: None,
            command: Vec::new(),
            cwd: None,
            cols: 80,
            rows: 24,
        };
        let err = client.create_session_with(params, opts).await.unwrap_err();
        assert!(matches!(err, Error::NoVault));
        assert!(err.to_string().contains("too old for keys"));
        assert!(matches!(
            client.vault_grants(None).await,
            Err(Error::NoVault)
        ));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            seen.lock().unwrap().iter().all(|m| m == "hello"),
            "{:?}",
            seen.lock().unwrap()
        );
    }
}

/// Writes an executable test script. The file is written by `cp`, never
/// through a descriptor of this process: a child forked by a parallel test
/// would inherit it and exec would fail with "Text file busy" (ETXTBSY).
#[cfg(all(test, unix))]
pub(crate) fn write_script(path: &std::path::Path, content: &str) {
    use std::os::unix::fs::PermissionsExt;
    let source = path.with_extension("src");
    std::fs::write(&source, content).unwrap();
    let copied = std::process::Command::new("cp")
        .arg(&source)
        .arg(path)
        .status()
        .unwrap();
    assert!(copied.success());
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(all(test, unix))]
mod tests {
    //! The SSH dialer against a fake `ssh` that plays a Windows server
    //! (specs/007 contracts/bootstrap-windows.md "Which bootstrap runs").
    use super::*;
    use std::path::Path;

    /// `posix` is what the fake does for `sh -s`; the Windows bootstrap
    /// (`-EncodedCommand`) always installs and reaches PROXY, recording the
    /// request and the payload in `dir`.
    fn fake_ssh(dir: &Path, posix: &str) -> PathBuf {
        let path = dir.join("ssh");
        let script = format!(
            r#"#!/bin/sh
case " $* " in
  *" -EncodedCommand "*)
    echo "windows" >> '{log}/attempts'
    printf 'DIVIDER1 HELLO Windows AMD64 no no\n'
    IFS= read -r req
    printf '%s\n' "$req" > '{log}/request'
    printf 'DIVIDER1 SEND\n'
    size=$(printf '%s' "$req" | cut -d' ' -f2)
    head -c "$size" > '{log}/payload'
    printf 'DIVIDER1 INSTALLED\nDIVIDER1 PROXY\n'
    exec cat > /dev/null
    ;;
esac
echo "posix" >> '{log}/attempts'
{posix}
"#,
            log = dir.display()
        );
        crate::write_script(&path, &script);
        path
    }

    fn setup(name: &str, posix: &str) -> (PathBuf, Dialer) {
        let dir = std::env::temp_dir().join(format!("divider-dial-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let hosts = dir.join("hosts").join("windows-x86_64");
        std::fs::create_dir_all(&hosts).unwrap();
        for (file, body) in [
            ("divider.exe", "EXE"),
            ("conpty.dll", "DLL"),
            ("OpenConsole.exe", "HOST"),
        ] {
            std::fs::write(hosts.join(file), body).unwrap();
        }
        let mut opts = ConnectOptions::new("winpc");
        opts.ssh_program = fake_ssh(&dir, posix);
        opts.host_binaries = Some(dir.join("hosts"));
        opts.askpass_program = Some(PathBuf::from("/bin/true"));
        let prompter: Prompter = Arc::new(|_| Box::pin(async { None }));
        let dialer = Dialer::host(opts, prompter).unwrap();
        (dir, dialer)
    }

    fn attempts(dir: &Path) -> String {
        std::fs::read_to_string(dir.join("attempts")).unwrap_or_default()
    }

    fn is_windows(d: &Dialer) -> bool {
        matches!(d, Dialer::Host { windows, .. } if windows.load(Ordering::Relaxed))
    }

    #[tokio::test]
    async fn a_shell_without_sh_falls_back_to_the_windows_bootstrap() {
        // cmd.exe as the default shell: `sh` does not exist (any language).
        let (dir, dialer) = setup(
            "cmd",
            "echo \"'sh' nie jest rozpoznawane jako polecenie\" >&2; exit 1",
        );
        let (_, _, child, report) = dialer.dial(None).await.unwrap();
        let report = report.unwrap();
        assert_eq!(report.platform, "windows-x86_64");
        assert!(report.transferred);
        assert_eq!(attempts(&dir), "posix\nwindows\n");
        let request = std::fs::read_to_string(dir.join("request")).unwrap();
        assert!(
            request.starts_with(&report.install_id)
                && request
                    .trim_end()
                    .ends_with("files divider.exe:3,conpty.dll:3,OpenConsole.exe:4"),
            "{request}"
        );
        assert_eq!(std::fs::read(dir.join("payload")).unwrap(), b"EXEDLLHOST");
        drop(child);
        // Remembered: the next dial goes straight to the Windows bootstrap.
        assert!(is_windows(&dialer));
        let (_, _, child, _) = dialer.dial(None).await.unwrap();
        drop(child);
        assert_eq!(attempts(&dir), "posix\nwindows\nwindows\n");
    }

    #[tokio::test]
    async fn git_bash_on_the_path_also_means_windows() {
        let (dir, dialer) = setup(
            "mingw",
            "printf 'DIVIDER1 HELLO MINGW64_NT-10.0-26100 x86_64 no no\\n'; exec cat > /dev/null",
        );
        let (_, _, child, report) = dialer.dial(None).await.unwrap();
        drop(child);
        assert_eq!(report.unwrap().platform, "windows-x86_64");
        assert_eq!(attempts(&dir), "posix\nwindows\n");
    }

    #[tokio::test]
    async fn ssh_failures_do_not_fall_back() {
        let (dir, dialer) = setup(
            "refused",
            "echo 'ssh: connect to host winpc port 22: Connection refused' >&2; exit 255",
        );
        let e = dialer.dial(None).await.err().unwrap();
        assert!(
            matches!(&e, Error::Ssh(m) if m.contains("Connection refused")),
            "{e}"
        );
        assert_eq!(attempts(&dir), "posix\n");
        assert!(!is_windows(&dialer));
    }

    /// A fake `ssh` that asks `prompt` through the askpass server and
    /// reaches PROXY (via the Windows bootstrap) only when the answer is
    /// `pw`; anything else ends like OpenSSH after a failed sign-in.
    fn prompting_ssh(dir: &Path, prompt: &str) -> PathBuf {
        let ask = r#"import os,socket,sys
h,p=os.environ['DIVIDER_ASKPASS'].rsplit(':',1)
s=socket.create_connection((h,int(p)))
s.sendall((os.environ['DIVIDER_ASKPASS_TOKEN']+'\n\n'+sys.argv[1]).encode())
s.shutdown(socket.SHUT_WR)
r=b''
while True:
    d=s.recv(4096)
    if not d: break
    r+=d
r=r.decode()
sys.stdout.write(r[3:] if r.startswith('OK\n') else '')
"#;
        std::fs::write(dir.join("ask.py"), ask).unwrap();
        fake_ssh(
            dir,
            &format!(
                "a=$(python3 '{}/ask.py' '{}')\n\
                 if [ \"$a\" = pw ]; then printf 'DIVIDER1 HELLO MINGW64_NT-10.0 x86_64 no no\\n'; exec cat > /dev/null; fi\n\
                 echo 'u@winpc: Permission denied (publickey,password,keyboard-interactive).' >&2; exit 255",
                dir.display(),
                prompt.replace('\'', "'\\''")
            ),
        )
    }

    fn policy_dialer(name: &str, prompt: &str, policy: PromptPolicy) -> (Dialer, Arc<AtomicU32>) {
        let (dir, _) = setup(name, "exit 1");
        let mut opts = ConnectOptions::new("winpc");
        opts.ssh_program = prompting_ssh(&dir, prompt);
        opts.host_binaries = Some(dir.join("hosts"));
        // The Windows bootstrap of the fake never asks again.
        opts.askpass_program = Some(PathBuf::from("/bin/true"));
        opts.prompts = policy;
        let asked = Arc::new(AtomicU32::new(0));
        let counter = asked.clone();
        let prompter: Prompter = Arc::new(move |_| {
            counter.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Some("pw".to_owned()) })
        });
        (Dialer::host(opts, prompter).unwrap(), asked)
    }

    #[tokio::test]
    async fn background_attempts_never_prompt_and_need_sign_in() {
        for (name, prompt, kind) in [
            ("pol-pw", "u@winpc's password: ", SignInKind::Password),
            ("pol-code", "Verification code: ", SignInKind::Code),
            (
                "pol-hk",
                "The authenticity of host 'winpc' can't be established. Are you sure you want to continue connecting (yes/no)?",
                SignInKind::HostKey,
            ),
        ] {
            let (dialer, asked) = policy_dialer(name, prompt, PromptPolicy::Never);
            let e = dialer.dial(None).await.err().unwrap();
            assert!(matches!(e, Error::SignIn(k) if k == kind), "{name}: {e}");
            assert_eq!(asked.load(Ordering::SeqCst), 0, "{name}");
            let p = problem(&dialer.address(), &e);
            assert_eq!((p.class, p.fatal), (ProblemClass::SignIn, true));
        }
    }

    /// The fake reaches PROXY through the Windows bootstrap; forget that so
    /// every dial starts with the prompting POSIX attempt.
    fn forget_windows(d: &Dialer) {
        if let Dialer::Host { windows, .. } = d {
            windows.store(false, Ordering::Relaxed);
        }
    }

    #[tokio::test]
    async fn initial_prompts_once_then_reuses_the_password_silently() {
        let (dialer, asked) =
            policy_dialer("pol-init", "u@winpc's password: ", PromptPolicy::Initial);
        let (_, _, child, _) = dialer.dial(None).await.unwrap();
        drop(child);
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        // Reconnects: `Never`, answered from the cache.
        assert!(
            matches!(&dialer, Dialer::Host { policy, .. } if *policy.lock().unwrap() == PromptPolicy::Never)
        );
        forget_windows(&dialer);
        let (_, _, child, _) = dialer.dial(None).await.unwrap();
        drop(child);
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        // Codes are never cached: a 2FA host needs the owner again.
        let (dialer, asked) =
            policy_dialer("pol-init2", "Verification code: ", PromptPolicy::Initial);
        dialer.dial(None).await.unwrap();
        forget_windows(&dialer);
        let e = dialer.dial(None).await.err().unwrap();
        assert!(matches!(e, Error::SignIn(SignInKind::Code)), "{e}");
        assert_eq!(asked.load(Ordering::SeqCst), 1);
        // "Sign in": one attempt with `Initial` prompts again.
        dialer.dial(Some(PromptPolicy::Initial)).await.unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn unattended_runs_ssh_in_batch_mode_without_agent_or_askpass() {
        let (dir, _) = setup("unatt", "exit 1");
        let ssh = fake_ssh(
            &dir,
            &format!(
                "printf '%s\\n' \"$*\" > '{d}/argv'; env > '{d}/env'\n\
                 echo 'Host key verification failed.' >&2; exit 255",
                d = dir.display()
            ),
        );
        let mut opts = ConnectOptions::new("winpc");
        opts.ssh_program = ssh;
        opts.prompts = PromptPolicy::Unattended;
        // SAFETY: only this test reads the variable in this process.
        unsafe { std::env::set_var("SSH_AUTH_SOCK", "/tmp/forwarded-agent") };
        let e = dial(opts.clone()).await.err().unwrap();
        let p = problem(&HostAddress::Ssh("winpc".into()), &e);
        assert_eq!(p.kind, Some(SignInKind::HostKey), "{e}");
        let argv = std::fs::read_to_string(dir.join("argv")).unwrap();
        assert!(argv.starts_with("-T -o BatchMode=yes"), "{argv}");
        let env = std::fs::read_to_string(dir.join("env")).unwrap();
        assert!(!env.contains("SSH_AUTH_SOCK"), "{env}");
        assert!(!env.contains("SSH_ASKPASS") && !env.contains("DIVIDER_ASKPASS"));
        opts.prompts = PromptPolicy::Never;
        assert!(
            matches!(dial(opts).await, Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::InvalidInput)
        );
    }
}

#[cfg(test)]
mod retry_tests {
    use super::*;
    use divider_proto::{Message, rpc};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn retries_wait_250ms_then_double_from_one_second_to_two_minutes() {
        let secs: Vec<f64> = (1..=11).map(|a| retry_delay(a).as_secs_f64()).collect();
        assert_eq!(
            secs,
            [
                0.25, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0, 120.0, 120.0, 120.0
            ]
        );
        assert_eq!(retry_delay(100), Duration::from_secs(120));
    }

    /// A daemon on an in-memory stream answering `hello` with `caps`;
    /// `notify_one` on the returned handle ends the connection.
    fn fake_daemon(caps: &[&str]) -> (tokio::io::DuplexStream, Arc<tokio::sync::Notify>) {
        let caps: Vec<String> = caps.iter().map(|c| (*c).to_owned()).collect();
        let (ours, mut theirs) = tokio::io::duplex(1 << 16);
        let end = Arc::new(tokio::sync::Notify::new());
        let ended = end.clone();
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = tokio::select! {
                    r = theirs.read(&mut chunk) => match r { Ok(n) if n > 0 => n, _ => return },
                    _ = ended.notified() => return,
                };
                buf.extend_from_slice(&chunk[..n]);
                while let Ok(Some((frame, len))) = Frame::decode(&buf) {
                    buf.drain(..len);
                    let reply = match frame {
                        Frame::Ping(t) => Frame::Pong(t).to_bytes().unwrap(),
                        Frame::Control(json) => {
                            let Ok(Message::Request { id, method, .. }) = Message::decode(&json)
                            else {
                                continue;
                            };
                            let result = match method.as_str() {
                                "hello" => Ok(json!(HelloResult {
                                    protocol: 2,
                                    daemon_version: "0.0.1".into(),
                                    instance: "0.0.1-0000000000000000".into(),
                                    pid: 1,
                                    lost_sessions: 0,
                                    other_daemons: Vec::new(),
                                    elevated: false,
                                    capabilities: caps.clone(),
                                    lineage: "x".into(),
                                })),
                                _ => Err(RpcError::new(code::METHOD_NOT_FOUND, "no")),
                            };
                            rpc::control_frame(&Message::Response { id, result }).unwrap()
                        }
                        _ => continue,
                    };
                    if theirs.write_all(&reply).await.is_err() {
                        return;
                    }
                }
            }
        });
        (ours, end)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn task_calls_need_the_tasks_capability() {
        // Not negotiated: refused here, nothing sent.
        let client = Client::connect_with(|| async { Ok(fake_daemon(&["streams"]).0) })
            .await
            .unwrap();
        let e = client.task_list(false).await.unwrap_err();
        assert!(crate::tasks::is_unsupported(&e), "{e}");
        // Negotiated, but the daemon does not know the method: the same.
        let client = Client::connect_with(|| async { Ok(fake_daemon(&["tasks"]).0) })
            .await
            .unwrap();
        assert!(client.has_tasks());
        let e = client.task_show("x").await.unwrap_err();
        assert!(crate::tasks::is_unsupported(&e), "{e}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn host_calls_and_on_need_the_hosts_capability() {
        let client = Client::connect_with(|| async { Ok(fake_daemon(&["streams"]).0) })
            .await
            .unwrap();
        let unsupported = |r: Result<(), Error>| matches!(r, Err(Error::Rpc(e)) if e.code == code::HOSTS_UNSUPPORTED);
        assert!(unsupported(client.host_list().await.map(drop)));
        assert!(unsupported(client.list_sessions_on("b").await.map(drop)));
        let mut opts = CreateOptions::default();
        opts.on = Some("b".into());
        let p = CreateParams {
            name: None,
            command: Vec::new(),
            cwd: None,
            cols: 80,
            rows: 24,
        };
        assert!(unsupported(
            client.create_session_with(p, opts).await.map(drop)
        ));
        assert_eq!(client.lineage(), "x");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn retry_now_runs_an_attempt_without_waiting_for_the_backoff() {
        let calls = Arc::new(AtomicU32::new(0));
        let ends = Arc::new(Mutex::new(Vec::new()));
        let (c, e) = (calls.clone(), ends.clone());
        let client = Client::connect_with(move || {
            let n = c.fetch_add(1, Ordering::SeqCst);
            let ends = e.clone();
            async move {
                // First connection works; then the host is down until the
                // fourth attempt.
                if n == 0 || n >= 4 {
                    let (stream, end) = fake_daemon(&[]);
                    ends.lock().unwrap().push(end);
                    Ok(stream)
                } else {
                    Err(std::io::Error::other("down"))
                }
            }
        })
        .await
        .unwrap();
        let mut state = client.state();
        // Drop the connection: attempts after 250 ms, 1 s, 2 s…
        let end = ends.lock().unwrap().pop().unwrap();
        end.notify_one();
        state
            .wait_for(|s| matches!(s, ConnectionState::Reconnecting { attempt: 3, .. }))
            .await
            .unwrap();
        let ConnectionState::Reconnecting { next_in, .. } = state.borrow().clone() else {
            unreachable!()
        };
        assert_eq!(next_in, Duration::from_secs(2));
        let t = std::time::Instant::now();
        // Attempt 3 now instead of in 2 s (still down).
        let after = client.retry_now(PromptPolicy::Never).await;
        assert!(
            t.elapsed() < Duration::from_millis(1500),
            "{:?}",
            t.elapsed()
        );
        assert!(!matches!(after, ConnectionState::Connected));
        // Attempt 4 succeeds.
        let after = client.retry_now(PromptPolicy::Never).await;
        assert_eq!(after, ConnectionState::Connected);
        assert!(
            t.elapsed() < Duration::from_millis(1500),
            "{:?}",
            t.elapsed()
        );
        assert_eq!(
            client.retry_now(PromptPolicy::Never).await,
            ConnectionState::Connected
        );
    }
}

#[cfg(test)]
mod too_old_tests {
    use super::*;
    use divider_proto::{Message, rpc};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A daemon that refuses protocol 2 and the protocol-1 fallback (FR-023).
    #[tokio::test]
    async fn a_daemon_speaking_only_newer_protocols_says_update_this_computer() {
        let (near, mut far) = tokio::io::duplex(64 * 1024);
        let near = Arc::new(Mutex::new(Some(near)));
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = match far.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => n,
                };
                buf.extend_from_slice(&chunk[..n]);
                while let Ok(Some((frame, used))) = Frame::decode(&buf) {
                    buf.drain(..used);
                    let Frame::Control(json) = frame else {
                        continue;
                    };
                    let Ok(Message::Request { id, .. }) = Message::decode(&json) else {
                        continue;
                    };
                    let err = RpcError::new(
                        code::PROTOCOL_MISMATCH,
                        "daemon 9.1.0-0123456789abcdef speaks protocols 3-3, client 0.0.1 speaks 1",
                    );
                    let reply = rpc::control_frame(&Message::Response {
                        id,
                        result: Err(err),
                    })
                    .unwrap();
                    if far.write_all(&reply).await.is_err() {
                        return;
                    }
                }
            }
        });
        let e = Client::connect_with(move || {
            let s = near.lock().unwrap().take();
            async move { s.ok_or_else(|| std::io::Error::other("one connection")) }
        })
        .await
        .err()
        .unwrap();
        assert!(
            matches!(&e, Error::TooOld { version: Some(v), .. } if v == "9.1.0"),
            "{e}"
        );
        assert_eq!(
            e.to_string(),
            "local runs a newer Divider (9.1.0) that this version cannot talk to; update this computer"
        );
        let p = problem(&HostAddress::Local, &e);
        assert_eq!((p.class, p.fatal), (ProblemClass::Error, false));
        assert_eq!(p.fix, "divider update");
        assert_eq!(too_old_version("garbage"), None);
    }
}
