//! Remote byte source (FR-007a): a session on a host's `dividerd`, reached through spec 002's
//! `divider-client` — over the system `ssh`, on this computer (`local`) or in a WSL distro
//! (`wsl:<name>`, spec 006) — (contracts/client-api.md), and the host watchers that feed the
//! roster (research R9, spec 011 contracts/desktop.md).
//!
//! `RemoteSource::start` attaches on the shared client runtime: it connects (one `Client` per
//! host, shared by every pane on it — ADR-002), creates a session at the pane's grid (or attaches
//! to an existing one), and pumps attachment events into the engine. A `Snapshot` starts with
//! RIS + erase scrollback (spec 002 `vt.rs`), so feeding it resets the terminal; `Output` is fed
//! as is. Input and resizes go back through the attachment. Closing the pane detaches: the
//! session keeps running on the host (constitution I).
//!
//! Prompts (spec 011 contracts/hosts.md "Prompt policy"): panes and other owner actions connect
//! with `PromptPolicy::Initial`; watchers the owner did not just ask for use `Never`, so nothing
//! prompts in the background. Connection attempts to one host are serialised, so one owner
//! action prompts at most once.

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use divider_client::ports::forward::{Forward, ForwardEvent, Forwarder, HostKind as PortHost};
use divider_client::ports::local::LocalPort;
use divider_client::{
    AttachEvent, AuditEntry, Client, ConnectOptions, ConnectionState, CreateOptions, CreateParams,
    Grant, HostAddress, PromptPolicy, Prompter, SessionInfo, StatusEvent, StatusFeed,
    VaultResolveResult, VaultRevokeResult, retry_delay,
};
use tokio::sync::{Notify, mpsc, watch};

use crate::roster::{HostState, now_ms};
use crate::terminal::{ByteHandle, ByteSink, ByteSource, ExitStatus, Viewport};

/// The client runtime: one background thread driving a current-thread tokio runtime, so the
/// GPUI main thread never blocks on network I/O.
static RUNTIME: LazyLock<tokio::runtime::Handle> = LazyLock::new(|| {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let handle = runtime.handle().clone();
    std::thread::Builder::new()
        .name("divider-client".into())
        .spawn(move || runtime.block_on(std::future::pending::<()>()))
        .expect("client runtime thread");
    handle
});

/// The shared client runtime.
pub fn runtime() -> &'static tokio::runtime::Handle {
    &RUNTIME
}

/// What the pane shows about its own attachment; the host's connection state comes from the
/// roster (`HostState`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteStatus {
    Connecting,
    Connected,
    /// Connecting or attaching failed; a connect failure waits for the host to connect.
    Disconnected {
        error: String,
    },
    Detached,
    /// The serving daemon lost its link to the session's host (spec 011); a click reattaches.
    Unreachable,
}

/// "host unreachable — click to reattach" (contracts/desktop.md "Panes").
pub const UNREACHABLE: &str = "host unreachable — click to reattach";

/// Tone of a status label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Muted,
    Red,
}

impl RemoteStatus {
    /// The pill text and tone; `None` when there is nothing to say (connected).
    #[must_use]
    pub fn label(&self) -> Option<(String, Tone)> {
        match self {
            Self::Connecting => Some(("Connecting…".into(), Tone::Muted)),
            Self::Connected => None,
            Self::Disconnected { error } => Some((format!("Disconnected: {error}"), Tone::Red)),
            Self::Detached => Some(("Detached".into(), Tone::Muted)),
            Self::Unreachable => Some((UNREACHABLE.into(), Tone::Muted)),
        }
    }

    /// [`label`](Self::label) for a pane on `host`: a WSL distro may first have to boot.
    #[must_use]
    pub fn label_on(&self, host: &str) -> Option<(String, Tone)> {
        if *self == Self::Connecting && matches!(HostAddress::parse(host), Ok(HostAddress::Wsl(_)))
        {
            return Some(("Starting WSL distro…".into(), Tone::Muted));
        }
        self.label()
    }
}

/// Keystroke echo probes for SC-003: a token registered before it is typed, and the time its
/// echo first appears in the output stream (before rendering).
#[derive(Default)]
pub struct EchoProbes {
    pending: Vec<(Vec<u8>, Instant)>,
    /// Measured latencies.
    pub done: Vec<Duration>,
    /// Bytes kept from the previous chunk so a token split across chunks is found.
    tail: Vec<u8>,
}

impl EchoProbes {
    /// Registers `token`, typed now.
    pub fn expect(&mut self, token: &[u8]) {
        self.pending.push((token.to_vec(), Instant::now()));
    }

    /// Scans output for pending tokens.
    pub fn observe(&mut self, bytes: &[u8]) {
        if self.pending.is_empty() {
            return;
        }
        let mut window = std::mem::take(&mut self.tail);
        window.extend_from_slice(bytes);
        let now = Instant::now();
        self.pending.retain(|(token, sent)| {
            let found = window.windows(token.len()).any(|w| w == token.as_slice());
            if found {
                self.done.push(now.duration_since(*sent));
            }
            !found
        });
        let keep = self.pending.iter().map(|(t, _)| t.len()).max().unwrap_or(0);
        self.tail = window[window.len().saturating_sub(keep)..].to_vec();
    }

    /// Tokens still waiting for their echo.
    #[must_use]
    pub fn outstanding(&self) -> usize {
        self.pending.len()
    }
}

/// One host's shared client and the lock that serialises connection attempts to it.
#[derive(Default)]
struct Slot {
    attempts: Arc<tokio::sync::Mutex<()>>,
    client: Option<Client>,
}

/// Clients by host, shared by panes and the host's watcher (one `ssh` per host).
static CLIENTS: LazyLock<Mutex<HashMap<String, Slot>>> = LazyLock::new(Mutex::default);
/// Bumped when a client is added or a host connects: waiting panes and watchers look again.
static CHANGES: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::channel(0).0);

fn changed() {
    CHANGES.send_modify(|n| *n = n.wrapping_add(1));
}

fn existing(host: &str) -> Option<Client> {
    CLIENTS.lock().ok()?.get(host)?.client.clone()
}

fn attempts(host: &str) -> Arc<tokio::sync::Mutex<()>> {
    CLIENTS
        .lock()
        .map(|mut map| map.entry(host.to_owned()).or_default().attempts.clone())
        .unwrap_or_default()
}

async fn connect_new(
    host: &str,
    policy: PromptPolicy,
    prompter: Prompter,
) -> Result<Client, divider_client::Error> {
    let mut options = ConnectOptions::new(host);
    options.prompts = policy;
    let client = Client::connect(options, prompter).await?;
    if let Ok(mut map) = CLIENTS.lock() {
        map.entry(host.to_owned()).or_default().client = Some(client.clone());
    }
    changed();
    Ok(client)
}

/// The error a stopped or waiting client stands for.
fn state_error(state: &ConnectionState) -> divider_client::Error {
    match state {
        ConnectionState::SignIn { kind, .. } => divider_client::Error::SignIn(*kind),
        ConnectionState::Reconnecting { error, .. } | ConnectionState::Disconnected { error } => {
            divider_client::Error::Ssh(error.clone())
        }
        ConnectionState::Connecting | ConnectionState::Connected => {
            divider_client::Error::Disconnected
        }
    }
}

/// The host's shared client in whatever state it is (a watcher follows it), else a first
/// connection with `policy`.
async fn shared_client(
    host: &str,
    policy: PromptPolicy,
    prompter: Prompter,
) -> Result<Client, divider_client::Error> {
    let lock = attempts(host);
    let _turn = lock.lock().await;
    match existing(host) {
        Some(client) => Ok(client),
        None => connect_new(host, policy, prompter).await,
    }
}

/// A connected client for `host`. An owner action (`Initial`) on a client that stopped or waits
/// runs one attempt now (`retry_now(Initial)`, e.g. a host waiting for sign-in); `Never` only
/// takes a connected client or connects without prompts.
pub async fn client_for(
    host: &str,
    policy: PromptPolicy,
    prompter: Prompter,
) -> Result<Client, divider_client::Error> {
    let lock = attempts(host);
    let _turn = lock.lock().await;
    let Some(client) = existing(host) else {
        return connect_new(host, policy, prompter).await;
    };
    let state = client.state().borrow().clone();
    if state == ConnectionState::Connected {
        return Ok(client);
    }
    if policy == PromptPolicy::Never {
        return Err(state_error(&state));
    }
    match client.retry_now(policy).await {
        ConnectionState::Connected => {
            changed();
            Ok(client)
        }
        other => Err(state_error(&other)),
    }
}

/// The host's shared client when it is connected (pastes use the pane's own connection and
/// never start one, spec 012).
#[must_use]
pub fn connected_client(host: &str) -> Option<Client> {
    existing(host).filter(|c| matches!(*c.state().borrow(), ConnectionState::Connected))
}

/// Whether this window holds a live connection to `host`.
#[must_use]
pub fn is_connected(host: &str) -> bool {
    existing(host).is_some_and(|c| matches!(*c.state().borrow(), ConnectionState::Connected))
}

/// The hosts this window is connected to, sorted.
#[must_use]
pub fn connected_hosts() -> Vec<String> {
    let mut hosts: Vec<String> = CLIENTS
        .lock()
        .map(|map| {
            map.iter()
                .filter(|(_, slot)| {
                    slot.client
                        .as_ref()
                        .is_some_and(|c| matches!(*c.state().borrow(), ConnectionState::Connected))
                })
                .map(|(host, _)| host.clone())
                .collect()
        })
        .unwrap_or_default();
    hosts.sort();
    hosts
}

/// What the window asks a host watcher to do (contracts/desktop.md actions).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostCommand {
    /// "Sign in": one attempt now that may prompt (`retry_now(Initial)`).
    SignIn,
    /// "Retry now": one attempt now without prompts (`retry_now(Never)`).
    RetryNow,
}

impl HostCommand {
    #[must_use]
    pub fn policy(self) -> PromptPolicy {
        match self {
            HostCommand::SignIn => PromptPolicy::Initial,
            HostCommand::RetryNow => PromptPolicy::Never,
        }
    }
}

/// What a host watcher reports to the window (research R9).
#[derive(Debug)]
pub enum HostEvent {
    State {
        host: String,
        state: HostState,
    },
    /// The host daemon's lineage (spec 009), instance, version and whether it hands over
    /// (spec 013 Hosts view suffix, restart confirm), on every connection.
    Lineage {
        host: String,
        lineage: String,
        instance: String,
        daemon_version: String,
        handover: bool,
    },
    Sessions {
        host: String,
        sessions: Vec<SessionInfo>,
    },
    Status {
        host: String,
        event: StatusEvent,
    },
    /// The host's port forwarder (spec 018), once after its first connection; it outlives
    /// reconnects (the client reconnects inside).
    Ports {
        host: String,
        forwarder: PortsHandle,
    },
    /// What the host's forwarder reports.
    Port {
        host: String,
        event: ForwardEvent,
    },
    /// A stored manual forward could not be restored.
    PortRestoreFailed {
        host: String,
        port: u16,
        reason: String,
    },
}

/// A host's forwarder in a [`HostEvent`].
#[derive(Clone)]
pub struct PortsHandle(pub Forwarder);

impl std::fmt::Debug for PortsHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PortsHandle")
    }
}

/// Relays `forwarder`'s events to the window after restoring the manual forwards stored in the
/// host's layout (`desktop-ports`); a closed window closes the forwarder.
async fn relay_ports(
    host: String,
    client: Client,
    forwarder: Forwarder,
    events: smol::channel::Sender<HostEvent>,
) {
    let mut feed = forwarder.subscribe();
    if client.has_ports() {
        let saved = crate::ports::Saved::from_value(
            client
                .get_layout(crate::ports::LAYOUT_KEY)
                .await
                .ok()
                .flatten(),
        );
        for (port, local) in saved.restore() {
            if let Err(e) = forwarder.forward(port, local).await {
                let _ = events.try_send(HostEvent::PortRestoreFailed {
                    host: host.clone(),
                    port,
                    reason: crate::ports::error_text(&e),
                });
            }
        }
    }
    loop {
        let event = match feed.recv().await {
            Ok(event) => event,
            // Missed events: the window re-reads the forwarder's lists.
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => ForwardEvent::ListChanged,
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
        };
        if events
            .try_send(HostEvent::Port {
                host: host.clone(),
                event,
            })
            .is_err()
        {
            forwarder.close().await;
            return;
        }
    }
}

/// Writes `forwarder`'s manual forwards to `host`'s layout store.
async fn save_manual(host: &str, forwarder: &Forwarder) -> Result<(), divider_client::Error> {
    let client = existing(host).ok_or(divider_client::Error::Disconnected)?;
    let saved = crate::ports::Saved::of(&forwarder.forwards());
    client
        .set_layout(crate::ports::LAYOUT_KEY, saved.to_value())
        .await
}

/// A manual forward from the Ports view, then the stored list rewritten.
pub async fn forward_manual(
    host: String,
    forwarder: Forwarder,
    remote: u16,
    local: LocalPort,
) -> Result<Forward, divider_client::Error> {
    let forward = forwarder.forward(remote, local).await?;
    save_manual(&host, &forwarder).await?;
    Ok(forward)
}

/// "Stop forwarding"; a manual forward is also dropped from the stored list.
pub async fn stop_forward(
    host: String,
    forwarder: Forwarder,
    remote: u16,
) -> Result<(), divider_client::Error> {
    let manual = forwarder
        .forwards()
        .iter()
        .any(|f| f.remote == remote && f.origin == divider_client::ports::forward::Origin::Manual);
    forwarder.stop(remote);
    if manual {
        save_manual(&host, &forwarder).await?;
    }
    Ok(())
}

/// How often the watcher re-lists sessions (names, cwd, exits, new sessions).
const LIST_EVERY: Duration = Duration::from_secs(5);

fn at_ms(delay: Duration) -> u64 {
    now_ms().saturating_add(u64::try_from(delay.as_millis()).unwrap_or(u64::MAX))
}

/// Until a connection exists: the first attempt with `policy`, then automatic attempts without
/// prompts on the client backoff (250 ms, then 1 s doubling to 2 min); a fatal problem waits for
/// a command ("Sign in" / "Retry now"). Every failure is classified by
/// [`divider_client::problem`] into the state `emit` receives. A change on `changes` (someone
/// else connected the host) tries again without prompts. `None` when the window stopped
/// listening (`emit` returned `false` or `commands` closed).
pub async fn connect_first<C, F, Fut>(
    address: &HostAddress,
    mut policy: PromptPolicy,
    connected_before: bool,
    mut connect: F,
    commands: &smol::channel::Receiver<HostCommand>,
    changes: &mut watch::Receiver<u64>,
    emit: &mut impl FnMut(HostState) -> bool,
) -> Option<C>
where
    F: FnMut(PromptPolicy) -> Fut,
    Fut: Future<Output = Result<C, divider_client::Error>>,
{
    if !emit(HostState::Connecting) {
        return None;
    }
    let mut attempt = 0;
    loop {
        changes.borrow_and_update();
        let error = match connect(policy).await {
            Ok(client) => return Some(client),
            Err(error) => error,
        };
        attempt += 1;
        let problem = divider_client::problem(address, &error);
        let delay = (!problem.fatal).then(|| retry_delay(attempt));
        if !emit(HostState::from_problem(
            &problem,
            connected_before,
            attempt,
            delay.map(at_ms),
        )) {
            return None;
        }
        let timer = async {
            match delay {
                Some(delay) => tokio::time::sleep(delay).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            () = timer => policy = PromptPolicy::Never,
            command = commands.recv() => {
                let Ok(command) = command else { return None };
                policy = command.policy();
                attempt = 0;
                if !emit(HostState::Connecting) {
                    return None;
                }
            }
            Ok(()) = changes.changed() => policy = PromptPolicy::Never,
        }
    }
}

/// Watches `host` on the client runtime: the connection (first attempt with `policy`, then
/// never prompting unless the owner asks through `commands`), its sessions every few seconds,
/// their status live (spec 003 `status.subscribe`), and the host's state; ends when `events`
/// closes. Shares the host's client with its panes, so it opens no connection of its own when
/// one exists.
pub async fn watch_host(
    host: String,
    policy: PromptPolicy,
    prompter: Prompter,
    commands: smol::channel::Receiver<HostCommand>,
    events: smol::channel::Sender<HostEvent>,
) {
    let send = |event: HostEvent| events.try_send(event).is_ok();
    let mut emit = |state: HostState| {
        send(HostEvent::State {
            host: host.clone(),
            state,
        })
    };
    let address = match HostAddress::parse(&host) {
        Ok(address) => address,
        Err(error) => {
            let problem = divider_client::problem(&HostAddress::Ssh(host.clone()), &error);
            emit(HostState::from_problem(&problem, false, 1, None));
            return;
        }
    };
    let mut changes = CHANGES.subscribe();
    let connect = |policy| shared_client(&host, policy, prompter.clone());
    let Some(client) = connect_first(
        &address,
        policy,
        false,
        connect,
        &commands,
        &mut changes,
        &mut emit,
    )
    .await
    else {
        return;
    };
    let forwarder = Forwarder::new(
        client.clone(),
        PortHost::of(&host),
        crate::ports::auto_forward(),
    );
    if !send(HostEvent::Ports {
        host: host.clone(),
        forwarder: PortsHandle(forwarder.clone()),
    }) {
        forwarder.close().await;
        return;
    }
    tokio::spawn(relay_ports(
        host.clone(),
        client.clone(),
        forwarder,
        events.clone(),
    ));
    let mut state = client.state();
    let (retried, mut retries) = mpsc::unbounded_channel();
    let mut feed: Option<StatusFeed> = None;
    let mut every = tokio::time::interval(LIST_EVERY);
    let mut current = state.borrow_and_update().clone();
    loop {
        if current == ConnectionState::Connected {
            changed();
            let info = client.info();
            if !send(HostEvent::Lineage {
                host: host.clone(),
                lineage: client.lineage(),
                instance: info.instance.clone(),
                daemon_version: info.daemon_version.clone(),
                handover: info.has(divider_client::capability::HANDOVER),
            }) {
                return;
            }
            if feed.is_none() {
                feed = client
                    .subscribe_status_with(divider_client::StatusOptions::with_usage())
                    .await
                    .ok();
            }
        }
        if !emit(HostState::from_connection(&current, &address, now_ms())) {
            return;
        }
        let next = async {
            match &mut feed {
                Some(feed) => feed.next().await,
                None => std::future::pending().await,
            }
        };
        current = tokio::select! {
            _ = every.tick() => {
                if *state.borrow() == ConnectionState::Connected
                    && let Ok(sessions) = client.list_sessions().await
                    && !send(HostEvent::Sessions { host: host.clone(), sessions })
                {
                    return;
                }
                continue;
            }
            event = next => {
                match event {
                    Some(event) => {
                        if !send(HostEvent::Status { host: host.clone(), event }) {
                            return;
                        }
                    }
                    None => feed = None,
                }
                continue;
            }
            changed = state.changed() => {
                if changed.is_err() {
                    return;
                }
                state.borrow_and_update().clone()
            }
            command = commands.recv() => {
                let Ok(command) = command else { return };
                if !emit(HostState::Connecting) {
                    return;
                }
                let (client, retried) = (client.clone(), retried.clone());
                tokio::spawn(async move {
                    let _ = retried.send(client.retry_now(command.policy()).await);
                });
                continue;
            }
            Some(after) = retries.recv() => after,
        };
    }
}

/// Ids of `host`'s sessions that no client is attached to (reopened at start, spec 006 US3).
pub async fn detached_sessions(
    host: &str,
    prompter: Prompter,
) -> Result<Vec<String>, divider_client::Error> {
    let client = client_for(host, PromptPolicy::Initial, prompter).await?;
    let sessions = client.list_sessions().await?;
    Ok(sessions
        .into_iter()
        .filter(|s| s.attached == 0)
        .map(|s| s.id.to_string())
        .collect())
}

/// `vault.resolve` of `folder` on `host` (spec 010); `Ok(None)` when the host's Divider has no
/// `vault` capability (T-TOO-OLD).
pub async fn vault_resolve(
    host: &str,
    prompter: Prompter,
    folder: &str,
) -> Result<Option<VaultResolveResult>, divider_client::Error> {
    let client = client_for(host, PromptPolicy::Initial, prompter).await?;
    match client.vault_resolve(folder).await {
        Ok(resolved) => Ok(Some(resolved)),
        Err(divider_client::Error::NoVault) => Ok(None),
        Err(error) => Err(error),
    }
}

/// `vault.grants` of every session on `host`.
pub async fn vault_grants(
    host: &str,
    prompter: Prompter,
) -> Result<Vec<divider_client::GrantRow>, divider_client::Error> {
    client_for(host, PromptPolicy::Initial, prompter)
        .await?
        .vault_grants(None)
        .await
}

/// `vault.revoke` on `host`: one grant (`session` + `item`), a session's grants, or an item in
/// every session.
pub async fn vault_revoke(
    host: &str,
    prompter: Prompter,
    session: Option<String>,
    item: Option<String>,
) -> Result<VaultRevokeResult, divider_client::Error> {
    client_for(host, PromptPolicy::Initial, prompter)
        .await?
        .vault_revoke(session.as_deref(), item.as_deref())
        .await
}

/// `vault.audit` of `host`, at most `limit` entries.
pub async fn vault_audit(
    host: &str,
    prompter: Prompter,
    limit: u32,
) -> Result<Vec<AuditEntry>, divider_client::Error> {
    client_for(host, PromptPolicy::Initial, prompter)
        .await?
        .vault_audit(Some(limit), None)
        .await
}

/// The live grants on every connected host (hosts without keys or failing are left out).
pub async fn live_grants(prompter: Prompter) -> Vec<crate::vault_flow::LiveGrant> {
    let mut out = Vec::new();
    for host in connected_hosts() {
        if let Ok(rows) = vault_grants(&host, prompter.clone()).await {
            out.extend(rows.into_iter().map(|row| crate::vault_flow::LiveGrant {
                host: host.clone(),
                row,
            }));
        }
    }
    out
}

/// What a person calls `host`: "This computer", "Ubuntu (WSL)", the SSH name.
#[must_use]
pub fn host_label(host: &str) -> String {
    HostAddress::parse(host).map_or_else(|_| host.to_owned(), |a| a.label())
}

enum Command {
    Input(Vec<u8>),
    Resize(u16, u16),
    Close,
}

/// A [`ByteSource`] for a new (or existing) session on `host`.
pub struct RemoteSource {
    host: String,
    command: Vec<String>,
    /// Working directory of a new session (a vault project's folder).
    cwd: Option<String>,
    /// Keys for a new session (spec 010); their values are wiped once sent.
    grants: Vec<Grant>,
    /// `CreateOptions.record` of a new session (spec 019): `Some(false)` = not recorded.
    record: Option<bool>,
    /// Attach to this session instead of creating one.
    session: Option<String>,
    prompter: Prompter,
    status: smol::channel::Sender<RemoteStatus>,
    probes: Option<Arc<Mutex<EchoProbes>>>,
    kill_on_close: bool,
    /// The session id once attached (the roster row this pane shows).
    session_id: Arc<OnceLock<u64>>,
    /// Whether the owner is looking at this pane (a done agent becomes seen, spec 003).
    focus: watch::Receiver<bool>,
    focus_tx: Arc<watch::Sender<bool>>,
    /// The owner clicked "host unreachable — click to reattach".
    reattach: Arc<Notify>,
}

/// What a pane keeps of its remote source: the session id once known, where to report focus,
/// and how to ask for a reattach.
#[derive(Clone, Debug)]
pub struct SessionLink {
    id: Arc<OnceLock<u64>>,
    focus: Arc<watch::Sender<bool>>,
    reattach: Arc<Notify>,
}

impl SessionLink {
    /// The attached session's id, once the attach succeeded.
    #[must_use]
    pub fn id(&self) -> Option<u64> {
        self.id.get().copied()
    }

    /// Reports whether the owner looks at the pane; sends only changes.
    pub fn set_focused(&self, focused: bool) {
        self.focus.send_if_modified(|current| {
            let changed = *current != focused;
            *current = focused;
            changed
        });
    }

    /// Attaches again where the output stopped, after [`RemoteStatus::Unreachable`].
    pub fn reattach(&self) {
        self.reattach.notify_one();
    }
}

impl RemoteSource {
    /// A source for a login shell on `host`; status changes go to `status`.
    #[must_use]
    pub fn new(
        host: impl Into<String>,
        prompter: Prompter,
        status: smol::channel::Sender<RemoteStatus>,
    ) -> Self {
        let (focus_tx, focus) = watch::channel(false);
        Self {
            host: host.into(),
            command: Vec::new(),
            cwd: None,
            grants: Vec::new(),
            record: None,
            session: None,
            prompter,
            status,
            probes: None,
            kill_on_close: false,
            session_id: Arc::default(),
            focus,
            focus_tx: Arc::new(focus_tx),
            reattach: Arc::default(),
        }
    }

    /// The pane's handle on the session id, focus reporting and reattach.
    #[must_use]
    pub fn link(&self) -> SessionLink {
        SessionLink {
            id: self.session_id.clone(),
            focus: self.focus_tx.clone(),
            reattach: self.reattach.clone(),
        }
    }

    /// Attaches to the existing `session` (id or name) instead of creating one.
    #[must_use]
    pub fn attach_to(mut self, session: impl Into<String>) -> Self {
        self.session = Some(session.into());
        self
    }

    /// Runs `command` instead of the login shell.
    #[must_use]
    pub fn with_command(mut self, command: Vec<String>) -> Self {
        self.command = command;
        self
    }

    /// Starts the new session in `folder`.
    #[must_use]
    pub fn in_folder(mut self, folder: impl Into<String>) -> Self {
        self.cwd = Some(folder.into());
        self
    }

    /// Gives the new session these keys; refused by a host without `vault` capability.
    #[must_use]
    pub fn with_grants(mut self, grants: Vec<Grant>) -> Self {
        self.grants = grants;
        self
    }

    /// Starts the new session without recording it into history (spec 019).
    #[must_use]
    pub fn unrecorded(mut self) -> Self {
        self.record = Some(false);
        self
    }

    /// Watches the output for echo probes (benchmark SC-003).
    #[must_use]
    pub fn with_probes(mut self, probes: Arc<Mutex<EchoProbes>>) -> Self {
        self.probes = Some(probes);
        self
    }

    /// Kills the session when the pane closes instead of detaching (benchmark sessions only;
    /// a user's session always survives its pane).
    #[must_use]
    pub fn kill_on_close(mut self) -> Self {
        self.kill_on_close = true;
        self
    }
}

struct Shared {
    exit: Mutex<Option<ExitStatus>>,
}

struct RemoteHandle {
    commands: mpsc::UnboundedSender<Command>,
    shared: Arc<Shared>,
}

impl ByteSource for RemoteSource {
    fn start(
        self: Box<Self>,
        sink: ByteSink,
        viewport: Viewport,
    ) -> io::Result<Box<dyn ByteHandle>> {
        let (commands, receiver) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            exit: Mutex::new(None),
        });
        runtime().spawn(pump(*self, sink, viewport, receiver, shared.clone()));
        Ok(Box::new(RemoteHandle { commands, shared }))
    }
}

#[allow(clippy::too_many_lines)]
async fn pump(
    mut source: RemoteSource,
    sink: ByteSink,
    viewport: Viewport,
    mut commands: mpsc::UnboundedReceiver<Command>,
    shared: Arc<Shared>,
) {
    let status = source.status.clone();
    let finish = |exit: ExitStatus, last: RemoteStatus| {
        if let Ok(mut slot) = shared.exit.lock() {
            slot.get_or_insert(exit);
        }
        let _ = status.try_send(last);
        sink.finished();
    };
    let _ = status.try_send(RemoteStatus::Connecting);
    // The pane is an owner action: its first attempt may prompt. When it fails, the pane waits
    // for the host to connect (its watcher retries; "Sign in" asks the owner).
    let mut policy = PromptPolicy::Initial;
    let mut changes = CHANGES.subscribe();
    let client = loop {
        changes.borrow_and_update();
        match client_for(&source.host, policy, source.prompter.clone()).await {
            Ok(client) => break client,
            Err(error) => {
                let _ = status.try_send(RemoteStatus::Disconnected {
                    error: error.to_string(),
                });
                policy = PromptPolicy::Never;
                loop {
                    tokio::select! {
                        Ok(()) = changes.changed() => break,
                        command = commands.recv() => match command {
                            Some(Command::Close) | None => return,
                            Some(_) => {}
                        },
                    }
                }
                let _ = status.try_send(RemoteStatus::Connecting);
            }
        }
    };
    let (mut cols, mut rows) = (viewport.columns(), viewport.rows());
    let mut grants = std::mem::take(&mut source.grants);
    let attached = async {
        let session = match &source.session {
            Some(session) => session.clone(),
            None => {
                let params = CreateParams {
                    name: None,
                    command: source.command.clone(),
                    cwd: source.cwd.clone(),
                    cols,
                    rows,
                };
                let info = if grants.is_empty() && source.record.is_none() {
                    client.create_session(params).await?
                } else {
                    let mut options = CreateOptions::default();
                    options.grants = std::mem::take(&mut grants);
                    options.record = source.record;
                    let sent_grants = !options.grants.is_empty();
                    let info = client.create_session_with(params, options).await?;
                    if sent_grants {
                        crate::vault_flow::record_grants_sent(
                            &source.host,
                            info.id,
                            source.cwd.as_deref().unwrap_or_default(),
                            &info.keys,
                        );
                    }
                    info
                };
                info.id.to_string()
            }
        };
        client.attach(&session, cols, rows).await
    }
    .await;
    let mut attachment = match attached {
        Ok(attachment) => attachment,
        Err(error) => {
            finish(
                ExitStatus::new(None, Some("attach failed")),
                RemoteStatus::Disconnected {
                    error: error.to_string(),
                },
            );
            return;
        }
    };
    let id = attachment.session().id;
    let _ = source.session_id.set(id);
    let mut focus = source.focus.clone();
    let mut focus_open = true;
    if *focus.borrow_and_update() {
        attachment.set_focused(true);
    }
    let _ = status.try_send(RemoteStatus::Connected);
    loop {
        tokio::select! {
            event = attachment.next() => {
                let Some(event) = event else {
                    finish(ExitStatus::new(None, Some("client closed")), RemoteStatus::Detached);
                    return;
                };
                match event {
                    AttachEvent::Snapshot { bytes, .. } | AttachEvent::Output { bytes, .. } => {
                        if let Some(probes) = &source.probes
                            && let Ok(mut probes) = probes.lock()
                        {
                            probes.observe(&bytes);
                        }
                        // Backpressure: wait (off the runtime thread) while the parser is
                        // a megabyte behind; not calling `next()` meanwhile stops the daemon's
                        // credit for this attachment only.
                        let room = sink.clone();
                        if !tokio::task::spawn_blocking(move || room.wait_for_room()).await.unwrap_or(false)
                            || !sink.write(&bytes)
                        {
                            return;
                        }
                    }
                    AttachEvent::Resized { .. } => {}
                    AttachEvent::Exited { exit_code } => {
                        let code = exit_code.and_then(|c| i32::try_from(c).ok());
                        finish(ExitStatus::new(code, None::<String>), RemoteStatus::Connected);
                        // Keep the attachment (and the screen) until the pane closes.
                        while let Some(command) = commands.recv().await {
                            if matches!(command, Command::Close) {
                                break;
                            }
                        }
                        let _ = attachment.detach().await;
                        return;
                    }
                    AttachEvent::Detached => {
                        finish(ExitStatus::new(None, Some("detached")), RemoteStatus::Detached);
                        return;
                    }
                    AttachEvent::Unreachable => {
                        let _ = status.try_send(RemoteStatus::Unreachable);
                        // The screen stays; a click attaches again where the output stopped.
                        loop {
                            tokio::select! {
                                () = source.reattach.notified() => {
                                    let at = attachment.position();
                                    if let Ok(again) = client.attach_at(&id.to_string(), cols, rows, at).await {
                                        attachment = again;
                                        attachment.set_focused(*focus.borrow());
                                        let _ = status.try_send(RemoteStatus::Connected);
                                        break;
                                    }
                                }
                                command = commands.recv() => match command {
                                    Some(Command::Resize(c, r)) => (cols, rows) = (c, r),
                                    Some(Command::Input(_)) => {}
                                    Some(Command::Close) | None => return,
                                },
                            }
                        }
                    }
                }
            }
            command = commands.recv() => match command {
                Some(Command::Input(bytes)) => attachment.send_input(&bytes),
                Some(Command::Resize(c, r)) => {
                    (cols, rows) = (c, r);
                    attachment.resize(cols, rows);
                }
                Some(Command::Close) | None => {
                    let _ = attachment.detach().await;
                    if source.kill_on_close {
                        let _ = client.kill_session(&id.to_string()).await;
                    }
                    return;
                }
            },
            changed = focus.changed(), if focus_open => {
                if changed.is_err() {
                    focus_open = false;
                    continue;
                }
                attachment.set_focused(*focus.borrow_and_update());
            }
        }
    }
}

impl ByteHandle for RemoteHandle {
    fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        // The client drops input while reconnecting (contract); the engine never waits.
        let _ = self.commands.send(Command::Input(bytes.to_vec()));
        Ok(bytes.len())
    }

    fn resize(&self, viewport: Viewport) -> io::Result<()> {
        let _ = self
            .commands
            .send(Command::Resize(viewport.columns(), viewport.rows()));
        Ok(())
    }

    fn try_wait(&self) -> io::Result<Option<ExitStatus>> {
        Ok(self.shared.exit.lock().ok().and_then(|slot| slot.clone()))
    }

    fn close(&self) {
        let _ = self.commands.send(Command::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_labels_follow_the_design_tones() {
        assert_eq!(RemoteStatus::Connected.label(), None);
        assert_eq!(
            RemoteStatus::Disconnected { error: "x".into() }
                .label()
                .unwrap()
                .1,
            Tone::Red
        );
        assert_eq!(
            RemoteStatus::Unreachable.label().unwrap(),
            ("host unreachable — click to reattach".into(), Tone::Muted)
        );
    }

    #[test]
    fn wsl_panes_say_the_distro_is_starting() {
        let connecting = RemoteStatus::Connecting;
        assert_eq!(
            connecting.label_on("wsl:Ubuntu").unwrap().0,
            "Starting WSL distro…"
        );
        assert_eq!(connecting.label_on("vps").unwrap().0, "Connecting…");
        assert_eq!(RemoteStatus::Connected.label_on("wsl:Ubuntu"), None);
    }

    #[test]
    fn host_labels() {
        assert_eq!(host_label("local"), "This computer");
        assert_eq!(host_label("wsl:Debian"), "Debian (WSL)");
        assert_eq!(host_label("vps"), "vps");
    }

    #[test]
    fn commands_carry_their_prompt_policy() {
        assert_eq!(HostCommand::SignIn.policy(), PromptPolicy::Initial);
        assert_eq!(HostCommand::RetryNow.policy(), PromptPolicy::Never);
    }

    #[test]
    fn the_session_link_reports_only_focus_changes() {
        let (status, _) = smol::channel::unbounded();
        let prompter: Prompter = Arc::new(|_| Box::pin(async { None }));
        let source = RemoteSource::new("vps", prompter, status);
        let link = source.link();
        assert_eq!(link.id(), None);
        let mut focus = source.focus.clone();
        link.set_focused(false);
        assert!(!focus.has_changed().unwrap());
        link.set_focused(true);
        assert!(focus.has_changed().unwrap());
        assert!(*focus.borrow_and_update());
        source.session_id.set(7).unwrap();
        assert_eq!(link.id(), Some(7));
    }

    #[tokio::test]
    async fn a_reattach_click_reaches_the_pump() {
        let (status, _) = smol::channel::unbounded();
        let prompter: Prompter = Arc::new(|_| Box::pin(async { None }));
        let source = RemoteSource::new("vps", prompter, status);
        source.link().reattach();
        // The permit is kept until the pump waits for it.
        tokio::time::timeout(Duration::from_secs(1), source.reattach.notified())
            .await
            .unwrap();
    }

    #[test]
    fn echo_probes_find_tokens_across_chunks() {
        let mut probes = EchoProbes::default();
        probes.expect(b"zq1x");
        probes.expect(b"zq2x");
        probes.observe(b"noise 123 zq");
        assert_eq!(probes.outstanding(), 2);
        probes.observe(b"1x more");
        assert_eq!(probes.outstanding(), 1);
        assert_eq!(probes.done.len(), 1);
        probes.observe(b"zq2x");
        assert_eq!(probes.outstanding(), 0);
        assert_eq!(probes.done.len(), 2);
    }
}
