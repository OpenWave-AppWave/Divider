//! The TUI's state machine: messages in (terminal events, attachments,
//! status, session lists, prompts), actions, attachments kept for visible
//! panes only (research R7), focus as viewing (R8), layout persistence (R5).
//! Drawing lives in `view.rs`.

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use crossterm::event::{
    Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
    MouseEventKind,
};
use divider_client::{
    AttachEvent, Client, ConnectionState, CreateParams, Error, HostInfo, HostKind, LinkInfo,
    LinkState, Prompt as SshPrompt, PromptPolicy, Secret, SessionInfo, SessionState, StatusEvent,
    StatusOptions, UsageBoard, VaultResolveResult, code,
};
use ratatui::layout::Rect;
use serde_json::Value;
use tokio::sync::{mpsc, oneshot};

use super::keys::{self, Action, Chord, Dir};
use super::layout::{Axis, Divider, Layout, PaneId, Tab, neighbour};
use super::pane::{At, Effects, Pane, PaneCmd, PaneState, osc52};
use super::ports::{PortsBoard, PortsList};
use super::theme::{Mark, Theme};
use super::vault::{Checklist, GrantsView, KeyStart, Unlocked, VaultMsg};

/// Below this many columns the sidebar hides and splits collapse (R9).
pub const NARROW: u16 = 100;
pub const SIDEBAR_WIDTH: u16 = 30;
/// Layout key on the host.
const LAYOUT_KEY: &str = "tui";
const SAVE_AFTER: Duration = Duration::from_millis(500);
const REFRESH_EVERY: Duration = Duration::from_secs(2);
const NOTE_FOR: Duration = Duration::from_secs(5);
/// A paste hint (spec 012 contracts/tui.md) stays this long.
const HINT_FOR: Duration = Duration::from_secs(10);
const WHEEL_LINES: isize = 3;

/// Everything the loop feeds the App.
pub enum Msg {
    Term(TermEvent),
    /// The hint bar's update notice after a background check (spec 013).
    UpdateNotice(Option<String>),
    Connected(Result<Client, Error>),
    /// The host's saved layout and sessions, once after connecting.
    Initial {
        layout: Result<Option<Value>, Error>,
        sessions: Vec<SessionInfo>,
    },
    Sessions(Vec<SessionInfo>),
    /// `session.list` failed (reconnecting): try again on a later tick.
    ListFailed,
    Status(StatusEvent),
    Conn(ConnectionState),
    Attached {
        pane: PaneId,
        generation: u64,
        result: Result<SessionInfo, Error>,
    },
    Attach {
        pane: PaneId,
        generation: u64,
        event: AttachEvent,
    },
    Created {
        target: Target,
        result: Result<SessionInfo, Error>,
    },
    Prompt(SshPrompt, oneshot::Sender<Option<String>>),
    Note(String),
    Vault(VaultMsg),
    /// `host.list` for the attach picker.
    Hosts(Result<Vec<HostInfo>, Error>),
    /// `host.connect` from the attach picker.
    HostLink {
        host: String,
        result: Result<LinkInfo, Error>,
    },
    /// `session.list {host}` for the attach picker.
    HostSessions {
        host: String,
        result: Result<Vec<SessionInfo>, Error>,
    },
    /// `fs.info` for the find-file picker.
    FinderInfo(Result<divider_client::FsInfo, Error>),
    /// An `fs.find` answer (`seq`: the request's number).
    Found {
        seq: u64,
        result: Result<divider_client::FindResult, Error>,
    },
    /// `changes.list` + `changes.turns` for the changes overlay.
    ChangesLoaded {
        seq: u64,
        result: Result<super::changes::Loaded, Error>,
    },
    /// A turn's files for the changes overlay.
    ChangesDrill {
        turn: u64,
        result: Result<divider_client::changes::ListResult, Error>,
    },
    /// `changes.changed` for a root (the overlay re-reads).
    ChangesChanged(String),
    /// The host's platform (the diff tab's shell).
    ChangesPlatform(divider_client::HostPlatform),
    /// The attachment ended: the serving daemon lost its link to the
    /// session's host. `position` is where to resume.
    Unreachable {
        pane: PaneId,
        generation: u64,
        position: Option<u64>,
    },
    /// The host's ports feed (spec 018).
    Ports(divider_client::ports::PortEvent),
    /// History search, viewer and recording answers (spec 019).
    History(super::history::HistoryMsg),
    /// Task picker answers (spec 020).
    Task(super::task_picker::TaskMsg),
    /// Tasks view answers (spec 020).
    Tasks(super::tasks_view::TasksMsg),
}

/// Where a new session goes.
#[derive(Clone, Debug)]
pub enum Target {
    NewTab,
    Split { pane: PaneId, axis: Axis },
}

pub enum Mode {
    Normal,
    Prefix,
    Copy,
    Help,
    Picker(Picker),
    Prompt(PromptLine),
    /// `S`: the keys to give a new tab.
    Keys(Checklist),
    /// `V`: grants on the host, or its audit log.
    Grants(GrantsView),
    /// `a`: a host, then one of its sessions (spec 011).
    Attach(AttachPicker),
    /// `f`: find a file, open it in the host's editor (spec 015).
    Finder(super::finder::Finder),
    /// `D`: what changed in the repository (spec 017).
    Changes(Box<super::changes::ChangesOverlay>),
    /// `P`: the host's ports (spec 018).
    Ports(PortsList),
    /// `/`: history search (spec 019).
    History(Box<super::history::HistoryView>),
    /// A read-only window of a history source.
    Viewer(Box<super::history::Viewer>),
    /// `W`: the focused session's recording.
    Record(super::history::RecordPrompt),
    /// `t`: a new task from a tracker issue (spec 020).
    TaskPicker(Box<super::task_picker::TaskPicker>),
    /// `T`: the host's tasks (spec 020).
    Tasks(Box<super::tasks_view::TasksView>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Inbox,
    All,
    Blocked,
    Done,
    Working,
    Idle,
}

impl Filter {
    pub const CYCLE: [Filter; 6] = [
        Filter::Inbox,
        Filter::All,
        Filter::Blocked,
        Filter::Done,
        Filter::Working,
        Filter::Idle,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Filter::Inbox => "inbox",
            Filter::All => "all",
            Filter::Blocked => "blocked",
            Filter::Done => "done",
            Filter::Working => "working",
            Filter::Idle => "idle",
        }
    }

    fn accepts(self, mark: Mark) -> bool {
        match self {
            Filter::All => true,
            Filter::Inbox => matches!(mark, Mark::Blocked | Mark::Done),
            Filter::Blocked => mark == Mark::Blocked,
            Filter::Done => mark == Mark::Done,
            Filter::Working => mark == Mark::Working,
            Filter::Idle => matches!(mark, Mark::Idle | Mark::Error | Mark::Exited),
        }
    }

    /// The next filter (`Tab`) or the previous one (`Shift+Tab`).
    fn cycle(self, back: bool) -> Filter {
        let n = Filter::CYCLE.len();
        let i = Filter::CYCLE.iter().position(|f| *f == self).unwrap_or(0);
        Filter::CYCLE[if back { i + n - 1 } else { i + 1 } % n]
    }
}

pub struct Picker {
    pub filter: Filter,
    pub query: String,
    pub cursor: usize,
}

/// The attach picker (contracts/tui.md "Attach picker"): step 1 lists the
/// daemon's hosts, step 2 (`on`) one host's sessions.
pub struct AttachPicker {
    pub hosts: Vec<HostInfo>,
    /// Shown instead of the hosts: an older daemon, a failed `host.list`.
    pub problem: Option<String>,
    /// The first `host.list` is on its way.
    pub loading: bool,
    /// `host.connect` is running for this host.
    pub connecting: Option<String>,
    /// The sign-in row that shows its fix.
    pub expanded: Option<String>,
    pub on: Option<HostStep>,
    pub query: String,
    pub cursor: usize,
}

/// Step 2 of the attach picker.
pub struct HostStep {
    pub host: String,
    pub label: String,
    /// The daemon's own host: its normal session list.
    pub own: bool,
    pub filter: Filter,
    /// Another host's sessions: `None` while loading.
    pub sessions: Option<Result<Vec<SessionInfo>, String>>,
}

impl AttachPicker {
    /// Step 1 rows: hosts whose label or address contains the query.
    pub fn host_rows(&self) -> Vec<&HostInfo> {
        let q = self.query.to_lowercase();
        self.hosts
            .iter()
            .filter(|h| {
                q.is_empty()
                    || h.label.to_lowercase().contains(&q)
                    || h.host.to_lowercase().contains(&q)
            })
            .collect()
    }
}

pub struct PromptLine {
    pub label: String,
    pub text: String,
    pub secret: bool,
    pub kind: PromptKind,
    /// Shown after the input ("wrong password").
    pub error: Option<String>,
}

pub enum PromptKind {
    RenameSpace,
    Command,
    Ssh(oneshot::Sender<Option<String>>),
    /// The vault password, for the space's resolved project folder.
    VaultPassword(VaultResolveResult),
    /// The vault password for a tracker token or task keys (spec 020).
    TaskVault(Box<super::task_picker::Resume>),
}

/// What a click on a recorded region does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Click {
    Action(Action),
    Prefix,
    Cancel,
    Tab(usize),
    Space(usize),
    Session(u64),
    Filter(Filter),
    /// A checklist row (toggles it).
    KeyRow(usize),
    /// A grants or audit row (selects it).
    GrantRow(usize),
    /// An attach picker row (opens it, as Enter).
    AttachRow(usize),
}

/// Where things are on screen (from the last `arrange`).
#[derive(Default)]
pub struct Geometry {
    pub narrow: bool,
    pub tabbar: Rect,
    pub hint: Rect,
    pub body: Rect,
    pub sidebar: Option<Rect>,
    pub main: Rect,
    /// Drawn panes: (pane, outer, inner).
    pub panes: Vec<(PaneId, Rect, Rect)>,
    pub dividers: Vec<Divider>,
}

enum Drag {
    Divider(Divider),
    Select(PaneId),
    Forward(PaneId),
}

pub struct App {
    pub(super) client: Option<Client>,
    pub(super) host: String,
    pub(super) theme: Theme,
    pub(super) prefix: Chord,
    pub(super) layout: Layout,
    pub(super) sessions: BTreeMap<u64, SessionInfo>,
    pub(super) panes: HashMap<PaneId, Pane>,
    pub(super) mode: Mode,
    /// Sidebar shown on wide screens / opened over the panes on narrow ones.
    pub(super) sidebar_wide: bool,
    pub(super) sidebar_narrow: bool,
    pub(super) sidebar_scroll: u16,
    pub(super) hover: Option<(u16, u16)>,
    pub(super) hits: Vec<(Rect, Click)>,
    pub(super) geo: Geometry,
    pub(super) conn: Option<ConnectionState>,
    pub(super) window_focused: bool,
    pub(super) now_ms: u64,
    pub(super) note: Option<(String, Instant)>,
    /// How to paste a file that is not on the session's host (spec 012).
    pub(super) paste_hint: Option<(String, Instant)>,
    /// ` · update <version>: divider update` (spec 013 cli.md "TUI notice").
    pub(super) update_notice: Option<String>,
    /// The unlocked vault (only in this process; spec 010).
    pub(super) vault: Option<Unlocked>,
    /// The host address vault project locations use (`local`, an SSH name).
    pub(super) vault_host: String,
    /// `[vault] idle_lock_minutes`.
    pub(super) idle_lock: Duration,
    /// A password is being checked.
    pub(super) unlocking: bool,
    /// Bytes for the host terminal itself (OSC 52), written after a draw.
    pub out: Vec<u8>,
    pub needs_draw: bool,
    pub quit: bool,
    /// The first connection failed: the TUI ends with this error.
    pub failed: Option<Error>,
    pub last_input: Instant,
    pub(super) tx: mpsc::UnboundedSender<Msg>,
    drag: Option<Drag>,
    save_at: Option<Instant>,
    refresh_at: Instant,
    listing: bool,
    layout_ok: bool,
    ready: bool,
    next_generation: u64,
    /// Sessions opened from another host's list (not in the daemon's own
    /// list), kept while a pane shows them.
    foreign: BTreeMap<u64, SessionInfo>,
    listing_hosts: bool,
    /// Usage of the host (spec 014): one host, key [`USAGE_HOST`].
    pub(super) usage: UsageBoard,
    /// The host's ports, live while the TUI runs (spec 018).
    pub(super) ports: PortsBoard,
    /// The prompt to edit in `$EDITOR` (the loop leaves the screen for it).
    pub edit_request: Option<String>,
}

/// The board key of the TUI's one host.
pub(super) const USAGE_HOST: &str = "host";

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// The name a session shows: its name, or its program for unnamed ones.
pub fn display_name(s: &SessionInfo) -> String {
    if s.name != s.id.to_string() {
        return s.name.clone();
    }
    match s.command.first() {
        Some(prog) if prog == "sh" && s.command.len() == 3 => s.command[2].clone(),
        Some(prog) => prog.rsplit('/').next().unwrap_or(prog).to_owned(),
        None => "shell".into(),
    }
}

/// The agent (status) or program behind a session, empty for a shell.
pub fn agent_name(s: &SessionInfo) -> String {
    s.status.agent.clone().unwrap_or_default()
}

/// A session's space key.
pub fn project_of(s: &SessionInfo) -> &str {
    if s.project.is_empty() {
        &s.cwd
    } else {
        &s.project
    }
}

impl App {
    pub fn new(host: String, theme: Theme, prefix: Chord, tx: mpsc::UnboundedSender<Msg>) -> App {
        App {
            client: None,
            host,
            theme,
            prefix,
            layout: Layout::default(),
            sessions: BTreeMap::new(),
            panes: HashMap::new(),
            mode: Mode::Normal,
            sidebar_wide: true,
            sidebar_narrow: false,
            sidebar_scroll: 0,
            hover: None,
            hits: Vec::new(),
            geo: Geometry::default(),
            conn: None,
            window_focused: true,
            now_ms: now_ms(),
            note: None,
            paste_hint: None,
            update_notice: None,
            vault: None,
            vault_host: "local".into(),
            idle_lock: Duration::from_secs(15 * 60),
            unlocking: false,
            out: Vec::new(),
            needs_draw: true,
            quit: false,
            failed: None,
            last_input: Instant::now(),
            tx,
            drag: None,
            save_at: None,
            refresh_at: Instant::now() + REFRESH_EVERY,
            listing: false,
            foreign: BTreeMap::new(),
            listing_hosts: false,
            layout_ok: false,
            ready: false,
            next_generation: 0,
            usage: UsageBoard::default(),
            ports: PortsBoard::default(),
            edit_request: None,
        }
    }

    /// The next moment `tick` has work.
    pub fn deadline(&self) -> Instant {
        let mut d = self.refresh_at;
        if let Some(s) = self.save_at {
            d = d.min(s);
        }
        if let Some((_, t)) = &self.note {
            d = d.min(*t + NOTE_FOR);
        }
        if let Some((_, t)) = &self.paste_hint {
            d = d.min(*t + HINT_FOR);
        }
        if let Some(t) = self.idle_lock_at() {
            d = d.min(t);
        }
        if let Some(t) = self.finder_deadline() {
            d = d.min(t);
        }
        if let Some(t) = self.history_deadline() {
            d = d.min(t);
        }
        if let Some(t) = self.task_deadline() {
            d = d.min(t);
        }
        if let Mode::Ports(PortsList {
            copied: Some(t), ..
        }) = &self.mode
        {
            d = d.min(*t + super::ports::COPIED_FOR);
        }
        d
    }

    pub fn tick(&mut self) {
        let now = Instant::now();
        self.now_ms = now_ms();
        if self
            .note
            .as_ref()
            .is_some_and(|(_, t)| now >= *t + NOTE_FOR)
        {
            self.note = None;
            self.needs_draw = true;
        }
        if self
            .paste_hint
            .as_ref()
            .is_some_and(|(_, t)| now >= *t + HINT_FOR)
        {
            self.paste_hint = None;
            self.needs_draw = true;
        }
        self.idle_lock_check(now);
        self.finder_tick(now);
        self.history_tick(now);
        self.task_tick(now);
        if let Mode::Ports(l) = &mut self.mode
            && l.copied
                .is_some_and(|t| now >= t + super::ports::COPIED_FOR)
        {
            l.copied = None;
            self.needs_draw = true;
        }
        if self.save_at.is_some_and(|t| now >= t) {
            self.save_at = None;
            self.save();
        }
        if now >= self.refresh_at {
            self.refresh_at = now + REFRESH_EVERY;
            self.refresh();
            self.refresh_hosts();
            // Ages in the sidebar move on.
            self.needs_draw = true;
        }
    }

    pub(super) fn note(&mut self, text: impl Into<String>) {
        self.note = Some((text.into(), Instant::now()));
        self.needs_draw = true;
    }

    fn layout_changed(&mut self) {
        self.save_at = Some(Instant::now() + SAVE_AFTER);
        self.needs_draw = true;
    }

    pub fn handle(&mut self, msg: Msg) {
        self.needs_draw = true;
        match msg {
            Msg::Term(ev) => self.on_term(ev),
            Msg::UpdateNotice(n) => {
                self.update_notice = n;
                self.needs_draw = true;
            }
            Msg::Connected(Ok(client)) => self.connected(client),
            Msg::Connected(Err(e)) => self.failed = Some(e),
            Msg::Initial { layout, sessions } => self.initial(layout, sessions),
            Msg::Sessions(list) => {
                self.listing = false;
                self.set_sessions(list);
            }
            Msg::ListFailed => self.listing = false,
            Msg::Status(ev) => self.on_status(ev),
            Msg::Conn(state) => self.conn = Some(state),
            Msg::Attached {
                pane,
                generation,
                result,
            } => self.attached(pane, generation, result),
            Msg::Attach {
                pane,
                generation,
                event,
            } => self.on_attach(pane, generation, event),
            Msg::Created { target, result } => self.created(target, result),
            Msg::Prompt(p, reply) => {
                if let Mode::Prompt(PromptLine {
                    kind: PromptKind::Ssh(old),
                    ..
                }) = std::mem::replace(&mut self.mode, Mode::Normal)
                {
                    let _ = old.send(None);
                }
                self.mode = Mode::Prompt(PromptLine {
                    secret: p.is_secret(),
                    label: p.text.trim().to_owned(),
                    text: String::new(),
                    kind: PromptKind::Ssh(reply),
                    error: None,
                });
            }
            Msg::Note(text) => self.note(text),
            Msg::Hosts(result) => {
                self.listing_hosts = false;
                self.on_hosts(result);
            }
            Msg::HostLink { host, result } => self.on_host_link(host, result),
            Msg::HostSessions { host, result } => {
                if let Mode::Attach(AttachPicker { on: Some(step), .. }) = &mut self.mode
                    && step.host == host
                    && !step.own
                {
                    step.sessions = Some(result.map_err(|e| e.to_string()));
                }
            }
            Msg::Unreachable {
                pane,
                generation,
                position,
            } => {
                if let Some(p) = self
                    .panes
                    .get_mut(&pane)
                    .filter(|p| p.generation == generation)
                {
                    p.cmd = None;
                    p.state = PaneState::Unreachable;
                    p.resume = position;
                    p.mark_dirty();
                }
            }
            Msg::Vault(m) => self.on_vault(m),
            Msg::FinderInfo(r) => self.on_finder_info(r),
            Msg::Found { seq, result } => self.on_found(seq, result),
            Msg::ChangesLoaded { seq, result } => self.on_changes_loaded(seq, result),
            Msg::ChangesDrill { turn, result } => self.on_changes_drill(turn, result),
            Msg::ChangesChanged(root) => self.on_changes_changed(root),
            Msg::ChangesPlatform(p) => {
                if let Mode::Changes(o) = &mut self.mode {
                    o.platform = Some(p);
                }
            }
            Msg::Ports(event) => self.ports.apply(event),
            Msg::History(m) => self.on_history(m),
            Msg::Task(m) => self.on_task(m),
            Msg::Tasks(m) => self.on_tasks(m),
        }
    }

    fn connected(&mut self, client: Client) {
        let tx = self.tx.clone();
        let c = client.clone();
        tokio::spawn(async move {
            let layout = c.get_layout(LAYOUT_KEY).await;
            let sessions = c.list_sessions().await.unwrap_or_default();
            let _ = tx.send(Msg::Initial { layout, sessions });
        });
        let tx = self.tx.clone();
        let c = client.clone();
        tokio::spawn(async move {
            let Ok(mut feed) = c.subscribe_status_with(StatusOptions::with_usage()).await else {
                return;
            };
            while let Some(ev) = feed.next().await {
                if tx.send(Msg::Status(ev)).is_err() {
                    return;
                }
            }
        });
        let tx = self.tx.clone();
        let mut state = client.state();
        tokio::spawn(async move {
            loop {
                let s = state.borrow_and_update().clone();
                if tx.send(Msg::Conn(s)).is_err() || state.changed().await.is_err() {
                    return;
                }
            }
        });
        // The chip keeps the port feed while the TUI runs.
        let tx = self.tx.clone();
        let c = client.clone();
        tokio::spawn(async move {
            let mut feed = match c.subscribe_ports().await {
                Ok(feed) => feed,
                Err(e) => {
                    if divider_client::ports::is_unsupported(&e) {
                        let _ = tx.send(Msg::Ports(divider_client::ports::PortEvent::Unsupported));
                    }
                    return;
                }
            };
            while let Some(ev) = feed.next().await {
                if tx.send(Msg::Ports(ev)).is_err() {
                    return;
                }
            }
        });
        self.client = Some(client);
    }

    /// Connected and the host's sessions are known.
    pub fn is_ready(&self) -> bool {
        self.ready
    }

    /// Tests: the state after connecting to a host with `sessions` and the
    /// saved `layout`, without a client.
    #[cfg(test)]
    pub fn load(&mut self, layout: Option<Value>, sessions: Vec<SessionInfo>) {
        self.initial(Ok(layout), sessions);
    }

    fn initial(&mut self, layout: Result<Option<Value>, Error>, sessions: Vec<SessionInfo>) {
        self.layout_ok = match &layout {
            Ok(_) => true,
            Err(Error::Rpc(e)) if e.code == code::METHOD_NOT_FOUND => false,
            Err(e) => {
                self.note(format!("layout not restored: {e}"));
                false
            }
        };
        let live: HashMap<u64, u64> = sessions.iter().map(|s| (s.id, s.created_ms)).collect();
        if let Ok(Some(v)) = layout {
            self.layout = Layout::restore(v, &live);
        }
        self.ready = true;
        self.set_sessions(sessions);
        let empty = self.layout.spaces.iter().all(|s| s.tabs.is_empty());
        let first = self
            .sessions
            .values()
            .min_by_key(|s| (Mark::of(s).group(), std::cmp::Reverse(changed(s))))
            .map(|s| s.id);
        if empty && let Some(id) = first {
            self.open(id);
        }
    }

    fn set_sessions(&mut self, list: Vec<SessionInfo>) {
        self.sessions = list.into_iter().map(|s| (s.id, s)).collect();
        let layout = &self.layout;
        self.foreign.retain(|id, _| layout.find(*id).is_some());
        for (id, s) in &self.foreign {
            self.sessions.entry(*id).or_insert_with(|| s.clone());
        }
        if !self.ready {
            return;
        }
        let projects: Vec<String> = self.sessions.values().map(|s| self.space_of(s)).collect();
        let refs: Vec<&str> = projects.iter().map(String::as_str).collect();
        self.layout.sync(&refs);
        for p in self.panes.values_mut() {
            match self.sessions.get(&p.session) {
                None if p.state != PaneState::Ended => {
                    p.state = PaneState::Ended;
                    p.cmd = None;
                    p.mark_dirty();
                }
                Some(s) if s.state == SessionState::Exited && p.state == PaneState::Live => {
                    p.state = PaneState::Exited(s.exit_code);
                }
                _ => {}
            }
        }
    }

    fn refresh(&mut self) {
        let Some(client) = self.client.clone() else {
            return;
        };
        if self.listing || !self.ready {
            return;
        }
        self.listing = true;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let msg = match client.list_sessions().await {
                Ok(list) => Msg::Sessions(list),
                Err(_) => Msg::ListFailed,
            };
            let _ = tx.send(msg);
        });
    }

    fn on_status(&mut self, ev: StatusEvent) {
        let mut unknown = false;
        match ev {
            StatusEvent::Snapshot(list) => {
                for (id, status) in list {
                    match self.sessions.get_mut(&id) {
                        Some(s) => s.status = status,
                        None => unknown = true,
                    }
                }
            }
            StatusEvent::Changed { session, status } => match self.sessions.get_mut(&session) {
                Some(s) => s.status = status,
                None => unknown = true,
            },
            StatusEvent::Usage(u) => self.usage.apply(USAGE_HOST, &u),
            StatusEvent::Removed { session } => {
                self.usage.remove_session(USAGE_HOST, session);
                let rest: Vec<SessionInfo> = self
                    .sessions
                    .values()
                    .filter(|s| s.id != session)
                    .cloned()
                    .collect();
                self.set_sessions(rest);
            }
        }
        if unknown {
            self.listing = false;
            self.refresh();
        }
    }

    // ----- panes and attachments -------------------------------------------

    /// The focused pane of the active tab.
    pub fn focus(&self) -> Option<PaneId> {
        self.layout.tab().map(|t| t.focused().id)
    }

    /// Lays out the screen and attaches exactly the drawn panes.
    pub fn arrange(&mut self, area: Rect) {
        let narrow = area.width < NARROW;
        let tabbar = Rect {
            height: 1.min(area.height),
            ..area
        };
        let hint = Rect {
            y: area.bottom().saturating_sub(1),
            height: 1.min(area.height),
            ..area
        };
        let body = Rect {
            y: area.y + 1,
            height: area.height.saturating_sub(2),
            ..area
        };
        let sidebar_on = if narrow {
            self.sidebar_narrow
        } else {
            self.sidebar_wide
        };
        let sidebar = sidebar_on.then(|| Rect {
            width: SIDEBAR_WIDTH.min(body.width),
            ..body
        });
        let main = match sidebar {
            Some(s) if !narrow => Rect {
                x: body.x + s.width,
                width: body.width - s.width,
                ..body
            },
            _ => body,
        };
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        if let Some(tab) = self.layout.tab() {
            if tab.zoom || narrow {
                panes.push((tab.focused().id, main));
            } else {
                tab.root.arrange(main, &mut panes, &mut dividers);
            }
        }
        self.geo = Geometry {
            narrow,
            tabbar,
            hint,
            body,
            sidebar,
            main,
            panes: panes.into_iter().map(|(id, r)| (id, r, inner(r))).collect(),
            dividers,
        };
        self.reconcile();
    }

    fn reconcile(&mut self) {
        let Some(tab) = self.layout.tab() else {
            self.panes.clear();
            return;
        };
        let visible: HashMap<PaneId, (u64, Rect)> = self
            .geo
            .panes
            .iter()
            .filter_map(|(id, _, inner)| tab.root.leaf(*id).map(|l| (*id, (l.session, *inner))))
            .collect();
        let focus = tab.focused().id;
        self.panes
            .retain(|id, p| visible.get(id).is_some_and(|(s, _)| *s == p.session));
        for (id, (session, inner)) in &visible {
            let (cols, rows) = (inner.width.max(1), inner.height.max(1));
            if let Some(p) = self.panes.get_mut(id) {
                if p.size() != (cols, rows) && inner.width > 0 && inner.height > 0 {
                    p.resize(cols, rows);
                    p.send(PaneCmd::Resize(cols, rows));
                }
                continue;
            }
            self.next_generation += 1;
            let Ok(mut pane) = Pane::new(*session, self.next_generation, cols, rows, &self.theme)
            else {
                continue;
            };
            if self.ready && !self.sessions.contains_key(session) {
                pane.state = PaneState::Ended;
            } else {
                self.start_attach(*id, &mut pane);
            }
            self.panes.insert(*id, pane);
        }
        for (id, p) in &mut self.panes {
            let want = self.window_focused && *id == focus;
            if p.focused_sent != Some(want) && p.cmd.is_some() {
                p.focused_sent = Some(want);
                p.send(PaneCmd::Focus(want));
                let bytes = p.encode_focus(want);
                if !bytes.is_empty() {
                    p.send(PaneCmd::Input(bytes));
                }
            }
        }
    }

    fn start_attach(&self, id: PaneId, pane: &mut Pane) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let (cols, rows) = pane.size();
        let (ctx, mut crx) = mpsc::unbounded_channel::<PaneCmd>();
        pane.cmd = Some(ctx);
        pane.focused_sent = None;
        pane.state = PaneState::Attaching;
        let (tx, generation, session) = (self.tx.clone(), pane.generation, pane.session);
        let resume = pane.resume;
        tokio::spawn(async move {
            let mut att = match client
                .attach_at(&session.to_string(), cols, rows, resume)
                .await
            {
                Ok(a) => a,
                Err(e) => {
                    let _ = tx.send(Msg::Attached {
                        pane: id,
                        generation,
                        result: Err(e),
                    });
                    return;
                }
            };
            let _ = tx.send(Msg::Attached {
                pane: id,
                generation,
                result: Ok(att.session().clone()),
            });
            loop {
                tokio::select! {
                    event = att.next() => {
                        let Some(event) = event else { return };
                        if event == AttachEvent::Unreachable {
                            let position = att.position();
                            let _ = tx.send(Msg::Unreachable { pane: id, generation, position });
                            return;
                        }
                        let end = event == AttachEvent::Detached;
                        if tx.send(Msg::Attach { pane: id, generation, event }).is_err() || end {
                            return;
                        }
                    }
                    cmd = crx.recv() => match cmd {
                        Some(PaneCmd::Input(b)) => att.send_input(&b),
                        Some(PaneCmd::Resize(c, r)) => att.resize(c, r),
                        Some(PaneCmd::Focus(f)) => att.set_focused(f),
                        // The pane is gone: detach (the session keeps running).
                        None => {
                            att.set_focused(false);
                            let _ = att.detach().await;
                            return;
                        }
                    }
                }
            }
        });
    }

    fn attached(&mut self, id: PaneId, generation: u64, result: Result<SessionInfo, Error>) {
        let Some(p) = self
            .panes
            .get_mut(&id)
            .filter(|p| p.generation == generation)
        else {
            return;
        };
        match result {
            Ok(info) => {
                p.resize(info.cols, info.rows);
                // Resumed after a lost link: the screen is already right.
                if p.resume.take().is_some() {
                    p.state = PaneState::Live;
                }
                if let Some(f) = self.foreign.get_mut(&info.id) {
                    *f = info.clone();
                }
                self.sessions.insert(info.id, info);
            }
            Err(Error::Rpc(e)) if e.code == code::NO_SUCH_SESSION => {
                p.state = PaneState::Ended;
                p.cmd = None;
            }
            // Still unreachable: try again later from the same position.
            Err(Error::Rpc(e)) if e.code == code::HOST_UNREACHABLE => {
                p.state = PaneState::Unreachable;
                p.cmd = None;
            }
            Err(e) => {
                p.state = PaneState::Failed(e.to_string());
                p.cmd = None;
            }
        }
    }

    fn on_attach(&mut self, id: PaneId, generation: u64, event: AttachEvent) {
        let Some(p) = self
            .panes
            .get_mut(&id)
            .filter(|p| p.generation == generation)
        else {
            return;
        };
        if event == AttachEvent::Detached {
            p.cmd = None;
            p.state = if self.sessions.contains_key(&p.session) {
                PaneState::Detached
            } else {
                PaneState::Ended
            };
            p.mark_dirty();
            // Killed elsewhere: the list says so soon.
            self.listing = false;
            self.refresh();
            return;
        }
        let mut fx = Effects::default();
        p.feed(&event, &mut fx);
        if !fx.replies.is_empty() {
            p.send(PaneCmd::Input(fx.replies));
        }
        for text in fx.clipboard {
            self.out.extend(osc52(&text));
        }
    }

    /// Reattaches a pane detached by another client, or one whose host was
    /// unreachable (at its last position).
    fn reattach(&mut self, id: PaneId) {
        if let Some(mut p) = self.panes.remove(&id) {
            if matches!(p.state, PaneState::Detached | PaneState::Unreachable) {
                self.next_generation += 1;
                p.generation = self.next_generation;
                self.start_attach(id, &mut p);
            }
            self.panes.insert(id, p);
        }
    }

    /// Sends typed bytes to the focused pane: back to the live view, this
    /// client's size again.
    fn type_into(&mut self, bytes: Vec<u8>) {
        let Some(id) = self.focus() else {
            return;
        };
        match self.panes.get(&id).map(|p| &p.state) {
            Some(PaneState::Detached) => self.reattach(id),
            // Nowhere to type into until Enter or a click reattaches.
            Some(PaneState::Unreachable) => return,
            _ => {}
        }
        let inner = self
            .geo
            .panes
            .iter()
            .find(|(p, _, _)| *p == id)
            .map(|(_, _, r)| *r);
        let Some(p) = self.panes.get_mut(&id) else {
            return;
        };
        if p.scrolled() > 0 {
            p.scroll_to(false);
        }
        if p.selection.take().is_some() {
            p.mark_dirty();
        }
        if let Some(r) = inner
            && r.width > 0
            && r.height > 0
            && p.size() != (r.width, r.height)
        {
            p.resize(r.width, r.height);
            p.send(PaneCmd::Resize(r.width, r.height));
        }
        if !bytes.is_empty() {
            p.send(PaneCmd::Input(bytes));
            self.last_input = Instant::now();
        }
    }

    // ----- sessions and layout ----------------------------------------------

    fn create(&mut self, target: Target, command: Vec<String>) {
        let cwd = self
            .layout
            .space()
            .map(|s| s.project.clone())
            .filter(|p| !p.is_empty());
        self.create_with(target, command, cwd, None);
    }

    /// A new session in `cwd`, with picked vault keys when `keys` is set.
    pub(super) fn create_with(
        &mut self,
        target: Target,
        command: Vec<String>,
        cwd: Option<String>,
        keys: Option<KeyStart>,
    ) {
        let Some(client) = self.client.clone() else {
            self.note("not connected yet");
            return;
        };
        let (cols, rows) = match &target {
            Target::Split { pane, axis } => {
                let r = self
                    .geo
                    .panes
                    .iter()
                    .find(|(p, _, _)| p == pane)
                    .map_or(self.geo.main, |(_, r, _)| *r);
                match axis {
                    Axis::Right => (r.width / 2, r.height),
                    Axis::Down => (r.width, r.height / 2),
                }
            }
            Target::NewTab => (self.geo.main.width, self.geo.main.height),
        };
        let params = CreateParams {
            name: None,
            command,
            cwd,
            cols: cols.saturating_sub(2).max(10),
            rows: rows.saturating_sub(2).max(3),
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = match keys {
                None => client.create_session(params).await,
                Some(k) => k.create(&client, params).await,
            };
            let _ = tx.send(Msg::Created { target, result });
        });
    }

    fn created(&mut self, target: Target, result: Result<SessionInfo, Error>) {
        let info = match result {
            Ok(info) => info,
            Err(e) => return self.note(format!("cannot start a session: {e}")),
        };
        let leaf = self.layout.leaf(info.id, info.created_ms);
        let project = self.space_of(&info);
        self.sessions.insert(info.id, info);
        match target {
            Target::Split { pane, axis } => {
                let new = leaf.id;
                let split = self.layout.tab_mut().is_some_and(|t| {
                    let ok = t.root.split(pane, axis, leaf.clone());
                    if ok {
                        t.focus = new;
                        t.zoom = false;
                    }
                    ok
                });
                if !split {
                    self.add_tab(&project, leaf);
                }
            }
            Target::NewTab => self.add_tab(&project, leaf),
        }
        self.layout_changed();
    }

    fn add_tab(&mut self, project: &str, leaf: super::layout::Leaf) {
        let si = self.layout.space_index(project);
        self.layout.active = si;
        let space = &mut self.layout.spaces[si];
        space.tabs.push(Tab::new(leaf));
        space.active = space.tabs.len() - 1;
    }

    /// Shows a session (contracts/tui.md "Opening a session").
    pub fn open(&mut self, session: u64) {
        if let Some((si, ti, pane)) = self.layout.find(session) {
            self.layout.active = si;
            let space = &mut self.layout.spaces[si];
            space.active = ti;
            let tab = &mut space.tabs[ti];
            if tab.focus != pane {
                tab.zoom = false;
            }
            tab.focus = pane;
            self.layout_changed();
            return;
        }
        let Some(info) = self.sessions.get(&session) else {
            return;
        };
        let (project, created) = (self.space_of(info), info.created_ms);
        let leaf = self.layout.leaf(session, created);
        let si = self.layout.space_index(&project);
        self.layout.active = si;
        match self.layout.spaces[si].tab_mut() {
            Some(tab) => {
                let focus = tab.focus;
                if let Some(l) = tab.root.leaf_mut(focus) {
                    *l = leaf.clone();
                }
                tab.focus = leaf.id;
            }
            None => self.add_tab(&project, leaf),
        }
        self.layout_changed();
    }

    fn close_focused(&mut self) {
        let Some(space) = self.layout.space_mut() else {
            return;
        };
        let Some(tab) = space.tab_mut() else {
            return;
        };
        let focus = tab.focus;
        if !tab.close(focus) {
            let i = space.active;
            space.tabs.remove(i);
            space.active = i.min(space.tabs.len().saturating_sub(1));
        }
        self.layout_changed();
    }

    fn save(&mut self) {
        let (Some(client), true) = (self.client.clone(), self.layout_ok) else {
            return;
        };
        let value = serde_json::to_value(self.layout.save()).expect("layout serializes");
        let tx = self.tx.clone();
        tokio::spawn(async move {
            if let Err(e) = client.set_layout(LAYOUT_KEY, value).await {
                let _ = tx.send(Msg::Note(format!("layout not saved: {e}")));
            }
        });
    }

    /// Before leaving: the vault forgotten, the layout saved, every pane
    /// unfocused and detached.
    pub async fn shutdown(&mut self) {
        self.forget_vault();
        if let (Some(client), true) = (self.client.clone(), self.layout_ok && self.ready) {
            let value = serde_json::to_value(self.layout.save()).expect("layout serializes");
            let _ =
                tokio::time::timeout(Duration::from_secs(3), client.set_layout(LAYOUT_KEY, value))
                    .await;
        }
        self.panes.clear();
        // Let the attachment tasks send their detach.
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // ----- actions -------------------------------------------------------------

    pub fn act(&mut self, action: Action) {
        self.needs_draw = true;
        match action {
            Action::NewTab => self.create(Target::NewTab, Vec::new()),
            Action::NewCommand => self.prompt(
                PromptKind::Command,
                "Run command (! = do not record)".into(),
            ),
            Action::SplitRight | Action::SplitDown => {
                let axis = if action == Action::SplitRight {
                    Axis::Right
                } else {
                    Axis::Down
                };
                match self.focus() {
                    Some(pane) => self.create(Target::Split { pane, axis }, Vec::new()),
                    None => self.create(Target::NewTab, Vec::new()),
                }
            }
            Action::Focus(dir) => self.move_focus(dir),
            Action::NextPane => {
                if let Some(t) = self.layout.tab_mut() {
                    t.next_pane();
                }
                self.layout_changed();
            }
            Action::Zoom => {
                if let Some(t) = self.layout.tab_mut() {
                    t.zoom = !t.zoom;
                }
                self.layout_changed();
            }
            Action::Close => self.close_focused(),
            Action::Resize(dir) => {
                if let Some(t) = self.layout.tab_mut() {
                    t.resize(dir);
                }
                self.layout_changed();
            }
            Action::NextTab | Action::PrevTab | Action::Tab(_) => {
                if let Some(s) = self.layout.space_mut() {
                    let n = s.tabs.len();
                    if n > 0 {
                        s.active = match action {
                            Action::NextTab => (s.active + 1) % n,
                            Action::PrevTab => (s.active + n - 1) % n,
                            Action::Tab(i) => usize::from(i).min(n - 1),
                            _ => s.active,
                        };
                    }
                }
                self.layout_changed();
            }
            Action::NextSpace | Action::PrevSpace => {
                let n = self.layout.spaces.len();
                if n > 0 {
                    let a = self.layout.active;
                    self.layout.active = if action == Action::NextSpace {
                        (a + 1) % n
                    } else {
                        (a + n - 1) % n
                    };
                }
                self.layout_changed();
            }
            Action::RenameSpace => {
                if let Some(s) = self.layout.space() {
                    let label = format!("Rename space {}", s.label());
                    self.prompt(PromptKind::RenameSpace, label);
                }
            }
            Action::Goto => self.picker(Filter::All),
            Action::Inbox => self.picker(Filter::Inbox),
            Action::Ports => self.mode = Mode::Ports(PortsList::default()),
            Action::History => self.open_history(),
            Action::Record => self.open_record_prompt(),
            Action::Find => self.open_finder(),
            Action::Changes => self.open_changes(),
            Action::Attach => self.open_attach(),
            Action::Reconnect => match self.client.clone() {
                // The new state arrives through `Msg::Conn`, prompts as
                // `Msg::Prompt`.
                Some(client) => {
                    tokio::spawn(async move {
                        client.retry_now(PromptPolicy::Initial).await;
                    });
                }
                None => self.note("not connected yet"),
            },
            Action::KeysTab => self.keys_tab(),
            Action::KeysView => self.keys_view(),
            Action::Task => self.open_task_picker(),
            Action::Tasks => self.open_tasks(),
            Action::Sidebar => {
                if self.geo.narrow {
                    self.sidebar_narrow = !self.sidebar_narrow;
                } else {
                    self.sidebar_wide = !self.sidebar_wide;
                }
            }
            Action::Copy => self.enter_copy(),
            Action::Help => self.mode = Mode::Help,
            Action::Quit => self.quit = true,
        }
    }

    fn move_focus(&mut self, dir: Dir) {
        let main = self.geo.main;
        let Some(tab) = self.layout.tab_mut() else {
            return;
        };
        // On the full tree, also when collapsed or zoomed.
        let (mut panes, mut divs) = (Vec::new(), Vec::new());
        tab.root.arrange(main, &mut panes, &mut divs);
        let next = neighbour(&panes, tab.focus, dir).or_else(|| {
            // Collapsed: arrows cycle through the panes.
            let leaves = tab.root.leaves();
            let i = leaves.iter().position(|l| l.id == tab.focus)?;
            let n = leaves.len();
            let j = match dir {
                Dir::Right | Dir::Down => (i + 1) % n,
                Dir::Left | Dir::Up => (i + n - 1) % n,
            };
            (tab.zoom || main.width < NARROW).then(|| leaves[j].id)
        });
        if let Some(id) = next {
            tab.focus = id;
            tab.zoom = false;
        }
        self.layout_changed();
    }

    fn prompt(&mut self, kind: PromptKind, label: String) {
        let text = match (&kind, self.layout.space()) {
            (PromptKind::RenameSpace, Some(s)) => s.label(),
            _ => String::new(),
        };
        self.mode = Mode::Prompt(PromptLine {
            label,
            text,
            secret: false,
            kind,
            error: None,
        });
    }

    fn picker(&mut self, filter: Filter) {
        self.mode = Mode::Picker(Picker {
            filter,
            query: String::new(),
            cursor: 0,
        });
    }

    /// The picker's rows: filtered, needs-you first, most recent first.
    pub fn picker_rows(&self, filter: Filter, query: &str) -> Vec<&SessionInfo> {
        self.filter_rows(self.sessions.values(), filter, query)
    }

    fn filter_rows<'a>(
        &self,
        list: impl Iterator<Item = &'a SessionInfo>,
        filter: Filter,
        query: &str,
    ) -> Vec<&'a SessionInfo> {
        let q = query.to_lowercase();
        let mut rows: Vec<&SessionInfo> = list
            .filter(|s| filter.accepts(Mark::of(s)))
            .filter(|s| {
                q.is_empty()
                    || [display_name(s), agent_name(s), self.space_label(s)]
                        .iter()
                        .any(|t| t.to_lowercase().contains(&q))
            })
            .collect();
        rows.sort_by_key(|s| (Mark::of(s).group(), std::cmp::Reverse(changed(s))));
        rows
    }

    /// A session's space key: its project. A session of another host
    /// (`remote`) gets `HOST:` before it, unless it is a cross-host helper of
    /// a session here: then it goes in its parent's space, under it.
    pub fn space_of(&self, s: &SessionInfo) -> String {
        let Some(r) = &s.remote else {
            return project_of(s).to_owned();
        };
        match s.parent.and_then(|p| self.sessions.get(&p)) {
            Some(parent) if parent.remote.is_none() => project_of(parent).to_owned(),
            _ => format!("{}:{}", r.host, project_of(s)),
        }
    }

    pub fn space_label(&self, s: &SessionInfo) -> String {
        let p = self.space_of(s);
        self.layout
            .spaces
            .iter()
            .find(|x| x.project == p)
            .map_or_else(|| super::layout::project_label(&p), |x| x.label())
    }

    // ----- attach picker (spec 011) ------------------------------------------

    fn open_attach(&mut self) {
        let connected = self.client.is_some();
        self.mode = Mode::Attach(AttachPicker {
            hosts: Vec::new(),
            problem: (!connected).then(|| "not connected yet".to_owned()),
            loading: connected,
            connecting: None,
            expanded: None,
            on: None,
            query: String::new(),
            cursor: 0,
        });
        self.refresh_hosts();
    }

    /// `host.list` again while step 1 is open (every 2 s).
    fn refresh_hosts(&mut self) {
        let Mode::Attach(AttachPicker { on: None, .. }) = &self.mode else {
            return;
        };
        let Some(client) = self.client.clone() else {
            return;
        };
        if self.listing_hosts {
            return;
        }
        self.listing_hosts = true;
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(Msg::Hosts(client.host_list().await));
        });
    }

    fn on_hosts(&mut self, result: Result<Vec<HostInfo>, Error>) {
        let host = self.host.clone();
        let Mode::Attach(p) = &mut self.mode else {
            return;
        };
        p.loading = false;
        match result {
            Ok(mut hosts) => {
                // The daemon's own host first.
                hosts.sort_by_key(|h| h.kind != HostKind::Local);
                p.hosts = hosts;
                p.problem = None;
            }
            Err(Error::Rpc(e)) if e.code == code::HOSTS_UNSUPPORTED => {
                p.problem = Some(format!(
                    "the Divider daemon on {host} is older than this client and cannot attach to other hosts"
                ));
            }
            Err(e) => p.problem = Some(format!("cannot list hosts: {e}")),
        }
    }

    fn on_host_link(&mut self, host: String, result: Result<LinkInfo, Error>) {
        let Mode::Attach(p) = &mut self.mode else {
            return;
        };
        let current = p.connecting.as_deref() == Some(host.as_str());
        if current {
            p.connecting = None;
        }
        let link = match result {
            Ok(link) => link,
            Err(e) => {
                if current {
                    self.note(format!("cannot connect to {host}: {e}"));
                }
                return;
            }
        };
        let Some(h) = p.hosts.iter_mut().find(|h| h.host == host) else {
            return;
        };
        h.link = link;
        if !current || p.on.is_some() {
            return;
        }
        match h.link.state {
            LinkState::Connected => {
                let (label, own) = (h.label.clone(), h.kind == HostKind::Local);
                self.enter_host(host, label, own);
            }
            LinkState::SignIn => p.expanded = Some(host),
            _ => {}
        }
    }

    /// Step 2 for `host`: its sessions (the daemon's own list for its host).
    fn enter_host(&mut self, host: String, label: String, own: bool) {
        let Mode::Attach(p) = &mut self.mode else {
            return;
        };
        p.on = Some(HostStep {
            host: host.clone(),
            label,
            own,
            filter: Filter::All,
            sessions: None,
        });
        p.query.clear();
        p.cursor = 0;
        p.expanded = None;
        let (false, Some(client)) = (own, self.client.clone()) else {
            return;
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = client.list_sessions_on(&host).await;
            let _ = tx.send(Msg::HostSessions { host, result });
        });
    }

    /// Step 2 rows, as the goto picker's.
    pub fn host_session_rows<'a>(
        &'a self,
        step: &'a HostStep,
        query: &str,
    ) -> Vec<&'a SessionInfo> {
        if step.own {
            return self.picker_rows(step.filter, query);
        }
        match &step.sessions {
            Some(Ok(list)) => self.filter_rows(list.iter(), step.filter, query),
            _ => Vec::new(),
        }
    }

    fn attach_len(&self, p: &AttachPicker) -> usize {
        match &p.on {
            Some(step) => self.host_session_rows(step, &p.query).len(),
            None => p.host_rows().len(),
        }
    }

    /// Enter (or a click) on the row under the cursor.
    fn attach_enter(&mut self, mut p: AttachPicker) {
        if let Some(step) = &p.on {
            let row = self
                .host_session_rows(step, &p.query)
                .get(p.cursor)
                .map(|s| (*s).clone());
            let Some(s) = row else {
                self.mode = Mode::Attach(p);
                return;
            };
            let id = s.id;
            if !step.own && !self.sessions.contains_key(&id) {
                self.foreign.insert(id, s.clone());
                self.sessions.insert(id, s);
            }
            return self.open(id);
        }
        let Some(h) = p.host_rows().get(p.cursor).map(|h| (*h).clone()) else {
            self.mode = Mode::Attach(p);
            return;
        };
        let own = h.kind == HostKind::Local;
        if own || h.link.state == LinkState::Connected {
            self.mode = Mode::Attach(p);
            return self.enter_host(h.host, h.label, own);
        }
        if h.link.state == LinkState::SignIn {
            p.expanded = Some(h.host);
        } else if let Some(client) = self.client.clone() {
            p.connecting = Some(h.host.clone());
            p.expanded = None;
            let tx = self.tx.clone();
            tokio::spawn(async move {
                let result = client.host_connect(&h.host).await;
                let _ = tx.send(Msg::HostLink {
                    host: h.host,
                    result,
                });
            });
        } else {
            self.note("not connected yet");
        }
        self.mode = Mode::Attach(p);
    }

    fn attach_key(&mut self, mut p: AttachPicker, ev: &KeyEvent) {
        let rows = self.attach_len(&p);
        match ev.code {
            KeyCode::Esc => return,
            KeyCode::Enter => return self.attach_enter(p),
            KeyCode::Up => p.cursor = p.cursor.saturating_sub(1),
            KeyCode::Down => p.cursor = (p.cursor + 1).min(rows.saturating_sub(1)),
            KeyCode::Tab | KeyCode::BackTab => {
                if let Some(step) = &mut p.on {
                    step.filter = step.filter.cycle(ev.code == KeyCode::BackTab);
                    p.cursor = 0;
                }
            }
            // Back to the hosts on an empty filter.
            KeyCode::Backspace if p.query.is_empty() => {
                if p.on.take().is_some() {
                    p.cursor = 0;
                    self.mode = Mode::Attach(p);
                    return self.refresh_hosts();
                }
            }
            KeyCode::Backspace => {
                p.query.pop();
                p.cursor = 0;
            }
            KeyCode::Char(c)
                if !ev
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                p.query.push(c);
                p.cursor = 0;
            }
            _ if self.prefix.matches(ev) => {
                self.mode = Mode::Prefix;
                return;
            }
            _ => {}
        }
        self.mode = Mode::Attach(p);
    }

    fn enter_copy(&mut self) {
        let Some(id) = self.focus() else {
            return;
        };
        let Some(p) = self.panes.get_mut(&id) else {
            return;
        };
        let (_, rows) = p.size();
        let (col, row) = p.cursor().unwrap_or((0, rows.saturating_sub(1)));
        p.copy_cursor = Some(At {
            row: p.screen_row(row),
            col,
        });
        p.selection = None;
        p.mark_dirty();
        self.mode = Mode::Copy;
    }

    fn leave_copy(&mut self) {
        if let Some(p) = self.focus().and_then(|id| self.panes.get_mut(&id)) {
            p.copy_cursor = None;
            p.selection = None;
            p.scroll_to(false);
        }
        self.mode = Mode::Normal;
    }

    pub(super) fn copy_text(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        let n = text.lines().count().max(1);
        self.out.extend(osc52(text.as_bytes()));
        self.note(format!("copied {n} line(s) to the clipboard"));
    }

    // ----- terminal events --------------------------------------------------

    fn on_term(&mut self, ev: TermEvent) {
        match ev {
            TermEvent::Key(k) => self.on_key(k),
            TermEvent::Paste(text) => self.on_paste(&text),
            TermEvent::Mouse(m) => self.on_mouse(m),
            TermEvent::FocusGained => self.window_focused = true,
            TermEvent::FocusLost => self.window_focused = false,
            TermEvent::Resize(..) => {}
        }
    }

    fn on_paste(&mut self, text: &str) {
        match &mut self.mode {
            Mode::Prompt(p) => p.text.push_str(&text.replace(['\r', '\n'], " ")),
            Mode::Picker(p) => p.query.push_str(text.lines().next().unwrap_or("")),
            Mode::Attach(p) => p.query.push_str(text.lines().next().unwrap_or("")),
            Mode::Finder(f) => f.query.push_str(text.lines().next().unwrap_or("")),
            Mode::TaskPicker(p) => {
                let line = text.lines().next().unwrap_or("");
                match p.form.as_deref_mut() {
                    Some(f) => {
                        if let Some(e) = f.edit.as_mut() {
                            e.push_str(line);
                        }
                    }
                    None if p.account.is_some() => {
                        p.mine = false;
                        p.query.push_str(line);
                        p.search_at = Some(Instant::now() + super::task_picker::SEARCH_AFTER);
                    }
                    None => {}
                }
            }
            _ => {
                let bytes = self
                    .focus()
                    .and_then(|id| self.panes.get(&id))
                    .map(|p| p.encode_paste(text))
                    .unwrap_or_default();
                self.type_into(bytes);
                let here = divider_core::vault::hostname();
                let exists = |p: &str| std::path::Path::new(p).exists();
                if let Some(hint) = paste_hint(&self.host, text, exists, &here) {
                    self.paste_hint = Some((hint, Instant::now()));
                    self.needs_draw = true;
                }
            }
        }
    }

    pub fn on_key(&mut self, ev: KeyEvent) {
        if ev.kind == KeyEventKind::Release {
            return;
        }
        if self.paste_hint.take().is_some() {
            self.needs_draw = true;
        }
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Normal => {
                if self.prefix.matches(&ev) {
                    self.mode = Mode::Prefix;
                } else {
                    self.key_to_pane(&ev);
                }
            }
            Mode::Prefix => {
                if self.prefix.matches(&ev) {
                    self.key_to_pane(&ev);
                } else if ev.code == KeyCode::Esc {
                } else if let Some(a) = keys::action_for(&ev) {
                    self.act(a);
                } else {
                    self.note(format!(
                        "{} then {:?}: no such key (? lists them)",
                        self.prefix.label(),
                        ev.code
                    ));
                }
            }
            Mode::Help => {
                if self.prefix.matches(&ev) {
                    self.mode = Mode::Prefix;
                }
            }
            Mode::Copy => self.copy_key(&ev),
            Mode::Picker(p) => self.picker_key(p, &ev),
            Mode::Prompt(p) => self.prompt_key(p, &ev),
            Mode::Keys(c) => self.checklist_key(c, &ev),
            Mode::Grants(g) => self.grants_key(g, &ev),
            Mode::Attach(p) => self.attach_key(p, &ev),
            Mode::Finder(f) => self.finder_key(f, &ev),
            Mode::Changes(o) => self.changes_key(*o, &ev),
            Mode::Ports(l) => self.ports_key(l, &ev),
            Mode::History(v) => self.history_key(v, &ev),
            Mode::Viewer(v) => self.viewer_key(v, &ev),
            Mode::Record(p) => self.record_key(p, &ev),
            Mode::TaskPicker(p) => self.task_picker_key(p, &ev),
            Mode::Tasks(v) => self.tasks_key(v, &ev),
        }
    }

    fn key_to_pane(&mut self, ev: &KeyEvent) {
        if let Some(id) = self.focus()
            && self
                .panes
                .get(&id)
                .is_some_and(|p| p.state == PaneState::Unreachable)
        {
            if ev.code == KeyCode::Enter {
                self.reattach(id);
            }
            return;
        }
        let bytes = self
            .focus()
            .and_then(|id| self.panes.get_mut(&id))
            .map(|p| p.encode_key(ev))
            .unwrap_or_default();
        self.type_into(bytes);
    }

    fn copy_key(&mut self, ev: &KeyEvent) {
        self.mode = Mode::Copy;
        let Some(p) = self.focus().and_then(|id| self.panes.get_mut(&id)) else {
            self.mode = Mode::Normal;
            return;
        };
        let Some(mut at) = p.copy_cursor else {
            self.mode = Mode::Normal;
            return;
        };
        let (cols, rows) = p.size();
        let last = p.total_rows().saturating_sub(1);
        match ev.code {
            KeyCode::Left | KeyCode::Char('h') => at.col = at.col.saturating_sub(1),
            KeyCode::Right | KeyCode::Char('l') => at.col = (at.col + 1).min(cols - 1),
            KeyCode::Up | KeyCode::Char('k') => at.row = at.row.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => at.row = (at.row + 1).min(last),
            KeyCode::PageUp => at.row = at.row.saturating_sub(u32::from(rows)),
            KeyCode::PageDown => at.row = (at.row + u32::from(rows)).min(last),
            KeyCode::Home | KeyCode::Char('0') => at.col = 0,
            KeyCode::End | KeyCode::Char('$') => at.col = cols - 1,
            KeyCode::Char('g') => at.row = 0,
            KeyCode::Char('G') => at.row = last,
            KeyCode::Char('v') | KeyCode::Char(' ') => {
                p.selection = match p.selection {
                    Some(_) => None,
                    None => Some((at, at)),
                };
            }
            KeyCode::Char('y') | KeyCode::Enter => {
                let (a, b) = p.selection.unwrap_or((
                    At {
                        row: at.row,
                        col: 0,
                    },
                    At {
                        row: at.row,
                        col: cols - 1,
                    },
                ));
                let text = p.text(a, b);
                self.leave_copy();
                self.copy_text(text);
                return;
            }
            KeyCode::Char('q') | KeyCode::Esc => return self.leave_copy(),
            _ => {}
        }
        if let Some((anchor, _)) = p.selection {
            p.selection = Some((anchor, at));
        }
        p.copy_cursor = Some(at);
        p.reveal(at.row);
        p.mark_dirty();
    }

    fn picker_key(&mut self, mut p: Picker, ev: &KeyEvent) {
        let rows = self.picker_rows(p.filter, &p.query).len();
        match ev.code {
            KeyCode::Esc => return,
            // `/` switches the picker to history search (spec 019).
            KeyCode::Char('/') if p.query.is_empty() => return self.open_history(),
            KeyCode::Enter => {
                let id = self
                    .picker_rows(p.filter, &p.query)
                    .get(p.cursor)
                    .map(|s| s.id);
                if let Some(id) = id {
                    self.open(id);
                }
                return;
            }
            KeyCode::Up => p.cursor = p.cursor.saturating_sub(1),
            KeyCode::Down => p.cursor = (p.cursor + 1).min(rows.saturating_sub(1)),
            KeyCode::Tab | KeyCode::BackTab => {
                p.filter = p.filter.cycle(ev.code == KeyCode::BackTab);
                p.cursor = 0;
            }
            KeyCode::Backspace => {
                p.query.pop();
                p.cursor = 0;
            }
            KeyCode::Char(c)
                if !ev
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                p.query.push(c);
                p.cursor = 0;
            }
            _ if self.prefix.matches(ev) => {
                self.mode = Mode::Prefix;
                return;
            }
            _ => {}
        }
        self.mode = Mode::Picker(p);
    }

    /// The ports list (contracts/tui.md): move, open the owning session,
    /// copy the URL through OSC 52, show other listeners.
    fn ports_key(&mut self, mut l: PortsList, ev: &KeyEvent) {
        let rows: Vec<divider_client::ports::PortInfo> = {
            let (own, other) = self.ports.rows(l.others);
            own.into_iter().chain(other).cloned().collect()
        };
        let refs: Vec<&divider_client::ports::PortInfo> = rows.iter().collect();
        let current = rows.get(l.cursor(&refs));
        match ev.code {
            KeyCode::Esc => return,
            KeyCode::Up | KeyCode::Down => l.step(&refs, ev.code == KeyCode::Down),
            KeyCode::Tab => l.others = !l.others,
            KeyCode::Enter => {
                if let Some(id) = current.and_then(|p| p.session) {
                    self.open(id);
                    return;
                }
            }
            KeyCode::Char('y') => {
                if let Some(p) = current {
                    self.out.extend(osc52(super::ports::copy_url(p).as_bytes()));
                    l.copied = Some(Instant::now());
                }
            }
            _ if self.prefix.matches(ev) => {
                self.mode = Mode::Prefix;
                return;
            }
            _ => {}
        }
        self.mode = Mode::Ports(l);
    }

    fn prompt_key(&mut self, mut p: PromptLine, ev: &KeyEvent) {
        match ev.code {
            KeyCode::Esc => match p.kind {
                PromptKind::Ssh(reply) => {
                    let _ = reply.send(None);
                }
                // Zeroized on drop.
                PromptKind::VaultPassword(_) => drop(Secret::new(p.text)),
                PromptKind::TaskVault(r) => {
                    drop(Secret::new(p.text));
                    self.resume_task(*r, false);
                }
                _ => {}
            },
            KeyCode::Enter
                if matches!(
                    p.kind,
                    PromptKind::VaultPassword(_) | PromptKind::TaskVault(_)
                ) =>
            {
                self.submit_password(p);
            }
            KeyCode::Enter => self.finish_prompt(p),
            KeyCode::Backspace => {
                p.text.pop();
                self.mode = Mode::Prompt(p);
            }
            KeyCode::Char(c)
                if !ev
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                p.text.push(c);
                self.mode = Mode::Prompt(p);
            }
            _ => self.mode = Mode::Prompt(p),
        }
    }

    fn finish_prompt(&mut self, p: PromptLine) {
        let text = p.text.trim().to_owned();
        match p.kind {
            PromptKind::Ssh(reply) => {
                let _ = reply.send(Some(p.text));
            }
            PromptKind::VaultPassword(_) | PromptKind::TaskVault(_) => {
                unreachable!("submitted in prompt_key")
            }
            PromptKind::RenameSpace => {
                if let Some(s) = self.layout.space_mut() {
                    s.name = (!text.is_empty()).then_some(text);
                }
                self.layout_changed();
            }
            PromptKind::Command => {
                if let Some(rest) = text.strip_prefix('!').filter(|r| !r.trim().is_empty()) {
                    self.create_unrecorded(vec!["sh".into(), "-c".into(), rest.trim().to_owned()]);
                } else if !text.is_empty() {
                    self.create(Target::NewTab, vec!["sh".into(), "-c".into(), text]);
                }
            }
        }
    }

    // ----- mouse -------------------------------------------------------------

    fn hit(&self, x: u16, y: u16) -> Option<Click> {
        self.hits
            .iter()
            .rev()
            .find(|(r, _)| contains(*r, x, y))
            .map(|(_, c)| c.clone())
    }

    fn click(&mut self, c: Click) {
        match c {
            Click::Action(a) => {
                self.mode = Mode::Normal;
                self.act(a);
            }
            Click::Prefix => self.mode = Mode::Prefix,
            Click::Cancel => match std::mem::replace(&mut self.mode, Mode::Normal) {
                Mode::Prompt(PromptLine {
                    kind: PromptKind::Ssh(reply),
                    ..
                }) => {
                    let _ = reply.send(None);
                }
                Mode::Prompt(PromptLine {
                    kind: PromptKind::VaultPassword(_),
                    text,
                    ..
                }) => drop(Secret::new(text)),
                Mode::Copy => {
                    self.mode = Mode::Copy;
                    self.leave_copy();
                }
                _ => {}
            },
            Click::Tab(i) => {
                if let Some(s) = self.layout.space_mut() {
                    s.active = i.min(s.tabs.len().saturating_sub(1));
                }
                self.layout_changed();
            }
            Click::Space(i) => {
                self.layout.active = i.min(self.layout.spaces.len().saturating_sub(1));
                self.layout_changed();
            }
            Click::Session(id) => {
                self.mode = Mode::Normal;
                if self.geo.narrow {
                    self.sidebar_narrow = false;
                }
                self.open(id);
            }
            Click::Filter(f) => match &mut self.mode {
                Mode::Picker(p) => {
                    p.filter = f;
                    p.cursor = 0;
                }
                Mode::Attach(AttachPicker {
                    on: Some(step),
                    cursor,
                    ..
                }) => {
                    step.filter = f;
                    *cursor = 0;
                }
                _ => {}
            },
            Click::KeyRow(i) => {
                if let Mode::Keys(c) = &mut self.mode {
                    c.cursor = i;
                    c.toggle(i);
                }
            }
            Click::GrantRow(i) => {
                if let Mode::Grants(g) = &mut self.mode {
                    g.cursor = i;
                }
            }
            Click::AttachRow(i) => {
                if let Mode::Attach(mut p) = std::mem::replace(&mut self.mode, Mode::Normal) {
                    p.cursor = i;
                    self.attach_enter(p);
                }
            }
        }
    }

    /// The drawn pane under a cell: (pane, outer, inner).
    fn pane_at(&self, x: u16, y: u16) -> Option<(PaneId, Rect, Rect)> {
        if self.geo.sidebar.is_some_and(|s| contains(s, x, y)) {
            return None;
        }
        self.geo
            .panes
            .iter()
            .find(|(_, outer, _)| contains(*outer, x, y))
            .copied()
    }

    pub fn on_mouse(&mut self, m: MouseEvent) {
        let (x, y) = (m.column, m.row);
        self.hover = Some((x, y));
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if let Some(c) = self.hit(x, y) {
                    return self.click(c);
                }
                if matches!(
                    self.mode,
                    Mode::Picker(_)
                        | Mode::Help
                        | Mode::Keys(_)
                        | Mode::Grants(_)
                        | Mode::Attach(_)
                        | Mode::Finder(_)
                        | Mode::Changes(_)
                        | Mode::Ports(_)
                ) {
                    self.mode = Mode::Normal;
                    return;
                }
                if self.geo.narrow && self.geo.sidebar.is_some_and(|s| !contains(s, x, y)) {
                    self.sidebar_narrow = false;
                }
                if let Some(d) = self.geo.dividers.iter().find(|d| d.hit(x, y)) {
                    self.drag = Some(Drag::Divider(d.clone()));
                    return;
                }
                let Some((id, _, inner)) = self.pane_at(x, y) else {
                    return;
                };
                if self.focus() != Some(id) {
                    if let Some(t) = self.layout.tab_mut() {
                        t.focus = id;
                    }
                    self.layout_changed();
                }
                if self.panes.get(&id).is_some_and(|p| {
                    matches!(p.state, PaneState::Detached | PaneState::Unreachable)
                }) {
                    self.reattach(id);
                }
                if contains(inner, x, y) {
                    self.press_in_pane(id, inner, m);
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => match self.drag.take() {
                Some(Drag::Divider(d)) => {
                    let ratio = d.ratio_at(x, y);
                    if let Some(t) = self.layout.tab_mut() {
                        t.root.set_ratio(&d.path, ratio);
                    }
                    self.drag = Some(Drag::Divider(d));
                    self.layout_changed();
                }
                Some(Drag::Select(id)) => {
                    if let Some((_, _, inner)) =
                        self.geo.panes.iter().find(|(p, _, _)| *p == id).copied()
                        && let Some(p) = self.panes.get_mut(&id)
                    {
                        let cx = x.clamp(inner.x, inner.right().saturating_sub(1)) - inner.x;
                        let cy = y.clamp(inner.y, inner.bottom().saturating_sub(1)) - inner.y;
                        let at = At {
                            row: p.screen_row(cy),
                            col: cx,
                        };
                        if let Some((a, _)) = p.selection {
                            p.selection = Some((a, at));
                            p.mark_dirty();
                        }
                    }
                    self.drag = Some(Drag::Select(id));
                }
                Some(Drag::Forward(id)) => {
                    self.forward_mouse(id, m);
                    self.drag = Some(Drag::Forward(id));
                }
                None => {}
            },
            MouseEventKind::Up(MouseButton::Left) => match self.drag.take() {
                Some(Drag::Select(id)) => {
                    let text = self.panes.get(&id).and_then(|p| {
                        let (a, b) = p.selection?;
                        (a != b).then(|| p.text(a, b))
                    });
                    match text {
                        Some(t) => self.copy_text(t),
                        None => {
                            if let Some(p) = self.panes.get_mut(&id) {
                                p.selection = None;
                                p.mark_dirty();
                            }
                        }
                    }
                }
                Some(Drag::Forward(id)) => self.forward_mouse(id, m),
                _ => {}
            },
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let up = m.kind == MouseEventKind::ScrollUp;
                if self.geo.sidebar.is_some_and(|s| contains(s, x, y)) {
                    self.sidebar_scroll = if up {
                        self.sidebar_scroll.saturating_sub(3)
                    } else {
                        self.sidebar_scroll.saturating_add(3)
                    };
                    return;
                }
                if let Mode::Picker(p) = &mut self.mode {
                    p.cursor = if up {
                        p.cursor.saturating_sub(1)
                    } else {
                        p.cursor + 1
                    };
                    return;
                }
                if let Mode::Attach(mut p) = std::mem::replace(&mut self.mode, Mode::Normal) {
                    let last = self.attach_len(&p).saturating_sub(1);
                    p.cursor = if up {
                        p.cursor.saturating_sub(1)
                    } else {
                        (p.cursor + 1).min(last)
                    };
                    self.mode = Mode::Attach(p);
                    return;
                }
                let Some((id, _, inner)) = self.pane_at(x, y) else {
                    return;
                };
                if !contains(inner, x, y) {
                    return;
                }
                let Some(p) = self.panes.get_mut(&id) else {
                    return;
                };
                if p.tracks_mouse() && !m.modifiers.contains(KeyModifiers::SHIFT) {
                    self.forward_mouse(id, m);
                } else if p.alt_scroll() {
                    let code = if up { KeyCode::Up } else { KeyCode::Down };
                    let mut bytes = Vec::new();
                    for _ in 0..WHEEL_LINES {
                        bytes.extend(p.encode_key(&KeyEvent::new(code, KeyModifiers::NONE)));
                    }
                    p.send(PaneCmd::Input(bytes));
                } else {
                    p.scroll(if up { -WHEEL_LINES } else { WHEEL_LINES });
                }
            }
            MouseEventKind::Moved => {
                if let Some((id, _, inner)) = self.pane_at(x, y)
                    && contains(inner, x, y)
                    && self.panes.get(&id).is_some_and(Pane::tracks_mouse)
                {
                    self.forward_mouse(id, m);
                }
            }
            _ => {
                if let Some((id, _, inner)) = self.pane_at(x, y)
                    && contains(inner, x, y)
                    && self.panes.get(&id).is_some_and(Pane::tracks_mouse)
                {
                    self.forward_mouse(id, m);
                }
            }
        }
    }

    fn press_in_pane(&mut self, id: PaneId, inner: Rect, m: MouseEvent) {
        let Some(p) = self.panes.get_mut(&id) else {
            return;
        };
        if p.tracks_mouse() && !m.modifiers.contains(KeyModifiers::SHIFT) {
            self.drag = Some(Drag::Forward(id));
            self.forward_mouse(id, m);
            return;
        }
        let at = At {
            row: p.screen_row(m.row - inner.y),
            col: m.column - inner.x,
        };
        p.selection = Some((at, at));
        p.mark_dirty();
        self.drag = Some(Drag::Select(id));
    }

    fn forward_mouse(&mut self, id: PaneId, m: MouseEvent) {
        let Some((_, _, inner)) = self.geo.panes.iter().find(|(p, _, _)| *p == id).copied() else {
            return;
        };
        let Some(p) = self.panes.get_mut(&id) else {
            return;
        };
        let cx = m.column.clamp(inner.x, inner.right().saturating_sub(1)) - inner.x;
        let cy = m.row.clamp(inner.y, inner.bottom().saturating_sub(1)) - inner.y;
        let bytes = p.encode_mouse(m.kind, m.modifiers, cx, cy);
        if !bytes.is_empty() {
            p.send(PaneCmd::Input(bytes));
            self.last_input = Instant::now();
        }
    }
}

/// When a session last changed: its status, else its start.
pub fn changed(s: &SessionInfo) -> u64 {
    if s.status.changed_ms > 0 {
        s.status.changed_ms
    } else {
        s.created_ms
    }
}

pub fn contains(r: Rect, x: u16, y: u16) -> bool {
    x >= r.x && x < r.right() && y >= r.y && y < r.bottom()
}

/// A pane's content rectangle inside its rounded border.
pub fn inner(r: Rect) -> Rect {
    Rect {
        x: r.x + 1.min(r.width),
        y: r.y + 1.min(r.height),
        width: r.width.saturating_sub(2),
        height: r.height.saturating_sub(2),
    }
}

/// The App against a real daemon (in this process, on a private socket):
/// attach, stream, type, split, tabs, persistence, detach.
#[cfg(all(test, unix))]
mod live {
    use std::path::{Path, PathBuf};

    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use divider_client::SessionState;
    use divider_core::paths::Paths;
    use divider_core::server::Daemon;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use tokio::sync::mpsc::UnboundedReceiver;

    use super::*;
    use crate::tui::theme::{Depth, NIGHT};

    async fn daemon(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("dt-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = Paths::new(&root, "0.0.1-tui");
        paths.create().unwrap();
        let listener = divider_core::ipc::Listener::bind(&paths).unwrap();
        let socket = paths.socket.clone();
        let instance = paths.instance.clone();
        tokio::spawn(Daemon::new(paths, 0).serve(vec![(instance, listener)]));
        socket
    }

    async fn start(socket: &Path) -> (App, UnboundedReceiver<Msg>, Terminal<TestBackend>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let theme = Theme {
            tokens: NIGHT,
            depth: Depth::TrueColor,
        };
        let mut app = App::new("test".into(), theme, Chord::DEFAULT, tx);
        app.handle(Msg::Connected(
            crate::target::session_client(socket.to_owned()).await,
        ));
        let term = Terminal::new(TestBackend::new(140, 30)).unwrap();
        (app, rx, term)
    }

    /// Handles messages and draws until `done` holds (15 s at most).
    async fn pump(
        app: &mut App,
        rx: &mut UnboundedReceiver<Msg>,
        term: &mut Terminal<TestBackend>,
        what: &str,
        done: impl Fn(&App) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            term.draw(|f| app.draw(f)).unwrap();
            if done(app) {
                return;
            }
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            if let Ok(Some(m)) = tokio::time::timeout(Duration::from_millis(50), rx.recv()).await {
                app.handle(m);
            }
            while let Ok(m) = rx.try_recv() {
                app.handle(m);
            }
            app.tick();
        }
    }

    fn live_panes(app: &App) -> usize {
        app.panes
            .values()
            .filter(|p| p.state == PaneState::Live)
            .count()
    }

    fn typed(app: &mut App, text: &str) {
        for c in text.chars() {
            let code = if c == '\r' {
                KeyCode::Enter
            } else {
                KeyCode::Char(c)
            };
            app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
        }
    }

    fn focused_text(app: &App) -> String {
        app.focus()
            .and_then(|id| app.panes.get(&id))
            .map(|p| p.screen_text())
            .unwrap_or_default()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn panes_stream_type_split_persist_and_detach() {
        let socket = daemon("ws").await;
        let (mut app, mut rx, mut term) = start(&socket).await;
        pump(&mut app, &mut rx, &mut term, "ready", App::is_ready).await;
        assert!(app.sessions.is_empty());

        // New tab: a live shell that echoes what is typed into it.
        app.act(Action::NewTab);
        pump(&mut app, &mut rx, &mut term, "a live pane", |a| {
            live_panes(a) == 1
        })
        .await;
        typed(
            &mut app,
            "printf '\\033[1mbold\\033[0m %s\\n' sc006; echo typed-$((40+2))\r",
        );
        // Wait for the prompt after the echo too, so the shell is quiet.
        pump(&mut app, &mut rx, &mut term, "the echo", |a| {
            focused_text(a).contains("typed-42\n")
        })
        .await;
        // SC-006: the pane shows what the daemon's emulator holds. The
        // daemon can be a frame ahead of the pane, so the pane must catch up
        // to the daemon's text rather than equal it at one instant.
        let client = app.client.clone().unwrap();
        let first = *app.sessions.keys().next().unwrap();
        let read = client.read_session(&first.to_string(), None).await.unwrap();
        pump(
            &mut app,
            &mut rx,
            &mut term,
            "the pane to match the daemon",
            |a| focused_text(a) == read.text,
        )
        .await;

        // Split: a second live pane in the same tab.
        app.act(Action::SplitRight);
        pump(&mut app, &mut rx, &mut term, "two live panes", |a| {
            live_panes(a) == 2
        })
        .await;
        assert_eq!(app.layout.tab().unwrap().root.leaves().len(), 2);
        // A second tab: the first tab's panes detach (FR-004).
        app.act(Action::NewTab);
        pump(&mut app, &mut rx, &mut term, "the second tab", |a| {
            a.layout.space().is_some_and(|s| s.tabs.len() == 2) && live_panes(a) == 1
        })
        .await;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let list = client.list_sessions().await.unwrap();
            let attached: Vec<u32> = list.iter().map(|s| s.attached).collect();
            if attached.iter().sum::<u32>() == 1 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "hidden panes still attached: {attached:?}"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        // Close a pane: the session keeps running.
        app.act(Action::Close);
        pump(&mut app, &mut rx, &mut term, "the tab closed", |a| {
            a.layout.space().is_some_and(|s| s.tabs.len() == 1)
        })
        .await;
        assert_eq!(client.list_sessions().await.unwrap().len(), 3);
        let saved = app.layout.save();
        app.shutdown().await;
        drop(app);

        // Another client (another machine) gets the same layout back.
        let (mut again, mut rx, mut term) = start(&socket).await;
        pump(&mut again, &mut rx, &mut term, "the restored panes", |a| {
            live_panes(a) == 2
        })
        .await;
        assert_eq!(again.layout.save(), saved);
        let list = client.list_sessions().await.unwrap();
        assert!(list.iter().all(|s| s.state == SessionState::Running));

        // Killed elsewhere: the pane says so, the sidebar loses the row.
        let shown = again.layout.tab().unwrap().focused().session;
        client.kill_session(&shown.to_string()).await.unwrap();
        pump(&mut again, &mut rx, &mut term, "the pane ended", |a| {
            !a.sessions.contains_key(&shown)
                && a.focus()
                    .and_then(|id| a.panes.get(&id))
                    .is_some_and(|p| p.state == PaneState::Ended)
        })
        .await;
        again.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn status_reaches_the_sidebar_and_focus_marks_done_seen() {
        let socket = daemon("st").await;
        let (mut app, mut rx, mut term) = start(&socket).await;
        pump(&mut app, &mut rx, &mut term, "ready", App::is_ready).await;
        let client = app.client.clone().unwrap();
        let mut feed = client.subscribe_status().await.unwrap();
        let _ = feed.next().await; // snapshot
        // A program that reports `blocked`, then `done` (OSC 7501), when told.
        let script = "read x; printf '\\033]7501;state=blocked:app=fake:msg=Allow?\\007'; \
                      read x; printf '\\033]7501;state=done\\007'; sleep 60";
        let info = client
            .create_session(CreateParams {
                name: Some("agent".into()),
                command: vec!["sh".into(), "-c".into(), script.into()],
                cwd: None,
                cols: 80,
                rows: 24,
            })
            .await
            .unwrap();
        // Open it in a pane of its own tab, then look away (another tab).
        pump(&mut app, &mut rx, &mut term, "the session listed", |a| {
            a.sessions.contains_key(&info.id)
        })
        .await;
        app.open(info.id);
        pump(&mut app, &mut rx, &mut term, "its pane", |a| {
            live_panes(a) == 1
        })
        .await;
        app.act(Action::NewTab);
        pump(&mut app, &mut rx, &mut term, "another tab", |a| {
            a.layout
                .tab()
                .is_some_and(|t| t.focused().session != info.id)
                && live_panes(a) == 1
        })
        .await;
        // SC-004: when the daemon's event reaches another subscriber vs when
        // the sidebar has it.
        let id = info.id;
        let heard = tokio::spawn(async move {
            loop {
                match feed.next().await {
                    Some(divider_client::StatusEvent::Changed { session, status })
                        if session == id && status.state == divider_client::AgentState::Blocked =>
                    {
                        return Instant::now();
                    }
                    Some(_) => {}
                    None => panic!("status feed closed"),
                }
            }
        });
        client
            .press_keys(&info.id.to_string(), vec!["enter".into()])
            .await
            .unwrap();
        pump(&mut app, &mut rx, &mut term, "◆ in the sidebar", |a| {
            a.sessions
                .get(&info.id)
                .is_some_and(|s| Mark::of(s) == Mark::Blocked)
        })
        .await;
        let shown_at = Instant::now();
        let event_at = tokio::time::timeout(Duration::from_secs(5), heard)
            .await
            .expect("the event")
            .unwrap();
        let lag = shown_at.saturating_duration_since(event_at);
        assert!(
            lag < Duration::from_millis(200),
            "sidebar {lag:?} after the event"
        );
        let screen: String = {
            let b = term.backend().buffer();
            b.content().iter().map(|c| c.symbol()).collect()
        };
        assert!(screen.contains("◆ agent"), "{screen}");
        // Done while not looked at stays unseen; focusing its pane sees it.
        client
            .press_keys(&info.id.to_string(), vec!["enter".into()])
            .await
            .unwrap();
        pump(&mut app, &mut rx, &mut term, "done, unseen", |a| {
            a.sessions
                .get(&info.id)
                .is_some_and(|s| Mark::of(s) == Mark::Done)
        })
        .await;
        app.open(info.id);
        pump(&mut app, &mut rx, &mut term, "done, seen", |a| {
            a.sessions
                .get(&info.id)
                .is_some_and(|s| s.status.seen && Mark::of(s) == Mark::Idle)
        })
        .await;
        app.shutdown().await;
    }
}

/// The absolute paths a paste consists of: one per line, trimmed and
/// unquoted (`X:\…`, `X:/…`, `\\server\…`, `/…`); `None` for anything else.
pub(super) fn pasted_paths(text: &str) -> Option<Vec<&str>> {
    let mut out = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        let l = ['\'', '"']
            .iter()
            .find_map(|q| l.strip_prefix(*q).and_then(|r| r.strip_suffix(*q)))
            .unwrap_or(l);
        let b = l.as_bytes();
        let drive = b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b[2] == b'\\' || b[2] == b'/');
        if !(drive || l.starts_with("\\\\") || l.starts_with('/')) {
            return None;
        }
        out.push(l);
    }
    (!out.is_empty()).then_some(out)
}

/// The hint for a paste into a TUI connected to `host` (contracts/tui.md):
/// files of this computer pasted to a remote host, or files of the owner's
/// computer pasted on the host itself (`here`: this machine's name).
pub(super) fn paste_hint(
    host: &str,
    text: &str,
    exists: impl Fn(&str) -> bool,
    here: &str,
) -> Option<String> {
    let paths = pasted_paths(text)?;
    let local = host == "local" || host == "this host";
    let first = paths[0];
    if !local && paths.iter().all(|p| exists(p)) {
        return Some(format!(
            "That file is on this computer. Paste it with: divider paste --host {host} \"{first}\""
        ));
    }
    if local && !paths.iter().any(|p| exists(p)) {
        let host = if here.is_empty() { "<host>" } else { here };
        return Some(format!(
            "That file is on your computer. Run there: divider paste --host {host} \"{first}\""
        ));
    }
    None
}
