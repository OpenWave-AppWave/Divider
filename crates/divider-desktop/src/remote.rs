//! Remote byte source (FR-007a): a session on a host's `dividerd`, reached through spec 002's
//! `divider-client` — over the system `ssh`, on this computer (`local`) or in a WSL distro
//! (`wsl:<name>`, spec 006) — (contracts/client-api.md).
//!
//! `RemoteSource::start` attaches on the shared client runtime: it connects (one `Client` per
//! host, shared by every pane on it — ADR-002), creates a session at the pane's grid (or attaches
//! to an existing one), and pumps attachment events into the engine. A `Snapshot` starts with
//! RIS + erase scrollback (spec 002 `vt.rs`), so feeding it resets the terminal; `Output` is fed
//! as is. Input and resizes go back through the attachment. Closing the pane detaches: the
//! session keeps running on the host (constitution I).

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant};

use divider_client::{
    AttachEvent, AuditEntry, Client, ConnectOptions, ConnectionState, CreateOptions, CreateParams,
    Grant, HostAddress, Prompter, SessionInfo, StatusEvent, VaultResolveResult, VaultRevokeResult,
};
use tokio::sync::{mpsc, watch};

use crate::roster::HostLink;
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

/// What the pane shows about its connection (DESIGN.md: amber = needs attention, red = error).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RemoteStatus {
    Connecting,
    Connected,
    Reconnecting { attempt: u32, error: String },
    Disconnected { error: String },
    Detached,
}

/// Tone of a status label.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Muted,
    Amber,
    Red,
}

impl RemoteStatus {
    /// The pill text and tone; `None` when there is nothing to say (connected).
    #[must_use]
    pub fn label(&self) -> Option<(String, Tone)> {
        match self {
            Self::Connecting => Some(("Connecting…".into(), Tone::Muted)),
            Self::Connected => None,
            Self::Reconnecting { attempt, error } => {
                Some((format!("Reconnecting ({attempt})… {error}"), Tone::Amber))
            }
            Self::Disconnected { error } => Some((format!("Disconnected: {error}"), Tone::Red)),
            Self::Detached => Some(("Detached".into(), Tone::Muted)),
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

    fn from_connection(state: &ConnectionState) -> Self {
        match state {
            ConnectionState::Connecting => Self::Connecting,
            ConnectionState::Connected => Self::Connected,
            ConnectionState::Reconnecting { attempt, error } => Self::Reconnecting {
                attempt: *attempt,
                error: error.clone(),
            },
            ConnectionState::Disconnected { error } => Self::Disconnected {
                error: error.clone(),
            },
        }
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

/// Clients by host, shared by panes (one `ssh` per host).
static CLIENTS: LazyLock<Mutex<HashMap<String, Client>>> = LazyLock::new(Mutex::default);

fn clients() -> &'static Mutex<HashMap<String, Client>> {
    &CLIENTS
}

async fn client_for(host: &str, prompter: Prompter) -> Result<Client, divider_client::Error> {
    let existing = clients().lock().ok().and_then(|map| map.get(host).cloned());
    if let Some(client) = existing
        && !matches!(
            *client.state().borrow(),
            ConnectionState::Disconnected { .. }
        )
    {
        return Ok(client);
    }
    let client = Client::connect(ConnectOptions::new(host), prompter).await?;
    if let Ok(mut map) = clients().lock() {
        map.insert(host.to_owned(), client.clone());
    }
    Ok(client)
}

/// Whether this window holds a live connection to `host`.
#[must_use]
pub fn is_connected(host: &str) -> bool {
    clients()
        .lock()
        .ok()
        .and_then(|map| {
            map.get(host)
                .map(|c| matches!(*c.state().borrow(), ConnectionState::Connected))
        })
        .unwrap_or(false)
}

/// The hosts this window is connected to, sorted.
#[must_use]
pub fn connected_hosts() -> Vec<String> {
    let mut hosts: Vec<String> = clients()
        .lock()
        .map(|map| {
            map.iter()
                .filter(|(_, c)| matches!(*c.state().borrow(), ConnectionState::Connected))
                .map(|(host, _)| host.clone())
                .collect()
        })
        .unwrap_or_default();
    hosts.sort();
    hosts
}

/// What a host watcher reports to the window (research R9).
#[derive(Debug)]
pub enum HostEvent {
    Link {
        host: String,
        link: HostLink,
    },
    Sessions {
        host: String,
        sessions: Vec<SessionInfo>,
    },
    Status {
        host: String,
        event: StatusEvent,
    },
}

/// How often the watcher re-lists sessions (names, cwd, exits, new sessions).
const LIST_EVERY: Duration = Duration::from_secs(5);
/// Wait before connecting again after a failed connect.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// The connection state as the sidebar shows it.
#[must_use]
pub fn host_link(state: &ConnectionState) -> HostLink {
    match state {
        ConnectionState::Connecting => HostLink::Connecting,
        ConnectionState::Connected => HostLink::Connected,
        ConnectionState::Reconnecting { .. } => HostLink::Reconnecting,
        ConnectionState::Disconnected { error } => HostLink::Disconnected(error.clone()),
    }
}

/// Watches `host` on the client runtime: its sessions every few seconds, their status live
/// (spec 003 `status.subscribe`), and the connection state; ends when `events` closes. Shares the
/// host's client with its panes, so it opens no connection of its own when one exists.
pub async fn watch_host(
    host: String,
    prompter: Prompter,
    events: smol::channel::Sender<HostEvent>,
) {
    let send = |event: HostEvent| events.try_send(event).is_ok();
    while !events.is_closed() {
        let client = match client_for(&host, prompter.clone()).await {
            Ok(client) => client,
            Err(error) => {
                let link = HostLink::Disconnected(error.to_string());
                if !send(HostEvent::Link {
                    host: host.clone(),
                    link,
                }) {
                    return;
                }
                tokio::time::sleep(RETRY_AFTER).await;
                continue;
            }
        };
        let mut state = client.state();
        let link = host_link(&state.borrow_and_update());
        if !send(HostEvent::Link {
            host: host.clone(),
            link,
        }) {
            return;
        }
        let Ok(mut feed) = client.subscribe_status().await else {
            tokio::time::sleep(RETRY_AFTER).await;
            continue;
        };
        let mut every = tokio::time::interval(LIST_EVERY);
        loop {
            tokio::select! {
                _ = every.tick() => {
                    if let Ok(sessions) = client.list_sessions().await
                        && !send(HostEvent::Sessions { host: host.clone(), sessions })
                    {
                        return;
                    }
                }
                event = feed.next() => {
                    let Some(event) = event else { break };
                    if !send(HostEvent::Status { host: host.clone(), event }) {
                        return;
                    }
                }
                changed = state.changed() => {
                    if changed.is_err() {
                        break;
                    }
                    let link = host_link(&state.borrow_and_update());
                    if !send(HostEvent::Link { host: host.clone(), link }) {
                        return;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Ids of `host`'s sessions that no client is attached to (the desktop's "Reopen").
pub async fn detached_sessions(
    host: &str,
    prompter: Prompter,
) -> Result<Vec<String>, divider_client::Error> {
    let client = client_for(host, prompter).await?;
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
    let client = client_for(host, prompter).await?;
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
    client_for(host, prompter).await?.vault_grants(None).await
}

/// `vault.revoke` on `host`: one grant (`session` + `item`), a session's grants, or an item in
/// every session.
pub async fn vault_revoke(
    host: &str,
    prompter: Prompter,
    session: Option<String>,
    item: Option<String>,
) -> Result<VaultRevokeResult, divider_client::Error> {
    client_for(host, prompter)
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
    client_for(host, prompter)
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
}

/// What a pane keeps of its remote source: the session id once known, and where to report focus.
#[derive(Clone, Debug)]
pub struct SessionLink {
    id: Arc<OnceLock<u64>>,
    focus: Arc<watch::Sender<bool>>,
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
            session: None,
            prompter,
            status,
            probes: None,
            kill_on_close: false,
            session_id: Arc::default(),
            focus,
            focus_tx: Arc::new(focus_tx),
        }
    }

    /// The pane's handle on the session id and focus reporting.
    #[must_use]
    pub fn link(&self) -> SessionLink {
        SessionLink {
            id: self.session_id.clone(),
            focus: self.focus_tx.clone(),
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
    let client = match client_for(&source.host, source.prompter.clone()).await {
        Ok(client) => client,
        Err(error) => {
            let error = error.to_string();
            finish(
                ExitStatus::new(None, Some("connection failed")),
                RemoteStatus::Disconnected { error },
            );
            return;
        }
    };
    let (cols, rows) = (viewport.columns(), viewport.rows());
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
                let info = if grants.is_empty() {
                    client.create_session(params).await?
                } else {
                    let mut options = CreateOptions::default();
                    options.grants = std::mem::take(&mut grants);
                    let info = client.create_session_with(params, options).await?;
                    crate::vault_flow::record_grants_sent(
                        &source.host,
                        info.id,
                        source.cwd.as_deref().unwrap_or_default(),
                        &info.keys,
                    );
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
    let _ = source.session_id.set(attachment.session().id);
    let mut focus = source.focus.clone();
    let mut focus_open = true;
    if *focus.borrow_and_update() {
        attachment.set_focused(true);
    }
    let mut state = client.state();
    let _ = status.try_send(RemoteStatus::from_connection(&state.borrow_and_update()));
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
                }
            }
            command = commands.recv() => match command {
                Some(Command::Input(bytes)) => attachment.send_input(&bytes),
                Some(Command::Resize(cols, rows)) => attachment.resize(cols, rows),
                Some(Command::Close) | None => {
                    let session = attachment.session().id.to_string();
                    let _ = attachment.detach().await;
                    if source.kill_on_close {
                        let _ = client.kill_session(&session).await;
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
            changed = state.changed() => {
                if changed.is_err() {
                    continue;
                }
                let _ = status.try_send(RemoteStatus::from_connection(&state.borrow_and_update()));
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
        let (text, tone) = RemoteStatus::Reconnecting {
            attempt: 3,
            error: "timeout".into(),
        }
        .label()
        .unwrap();
        assert!(text.contains("(3)"));
        assert_eq!(tone, Tone::Amber);
        assert_eq!(
            RemoteStatus::Disconnected { error: "x".into() }
                .label()
                .unwrap()
                .1,
            Tone::Red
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
    fn connection_states_map_to_sidebar_links() {
        assert_eq!(host_link(&ConnectionState::Connected), HostLink::Connected);
        assert_eq!(
            host_link(&ConnectionState::Connecting),
            HostLink::Connecting
        );
        let reconnecting = ConnectionState::Reconnecting {
            attempt: 2,
            error: "eof".into(),
        };
        assert_eq!(host_link(&reconnecting), HostLink::Reconnecting);
        let gone = ConnectionState::Disconnected {
            error: "refused".into(),
        };
        assert_eq!(host_link(&gone), HostLink::Disconnected("refused".into()));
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
