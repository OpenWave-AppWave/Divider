//! The window's root view (contract "Window layout"): glass title bar with the tab strip, the
//! sidebar card, the dock's split tree of pane cards, the status line, the command palette, the
//! Hosts view and attach picker (spec 011), the glass dialog, the empty state and the demo
//! toggles.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::base::{Placement, resize_handle};
use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dock::{
    DockArea, DockLayout, DockPlacement, DockSkin, InsertTarget, NodeId, PaneNode, PaneRef,
    PaneTree, Panel, PanelId, panel_handle,
};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{IconName, Sizable as _, TitleBar, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use divider_client::{Grant, PromptPolicy, Prompter};

use crate::changes::diff_card::DiffTarget;
use crate::editor::model::{OpenMode, Target};
use crate::glass::{Glass, Surface};
use crate::hostprefs::{self, PrefsFile};
use crate::hosts_flow::{self, OpenTarget, OwnerStep};
use crate::palette::Mode;
use crate::panes::{self, Dir};
use crate::remote::{HostCommand, HostEvent, RemoteSource, host_label};
use crate::roster::{HostState, Mark, Roster, Row, RowKey};
use crate::settings::{
    EXPLORER_WIDTH_MAX, EXPLORER_WIDTH_MIN, SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN, Settings,
    UpdateSettings,
};
use crate::terminal::TerminalEvent;
use crate::ui::changes::{self as changes_ui, DiffCard, DiffCardEvent};
use crate::ui::dock_chrome::{self, Geometry, PaneSkin};
use crate::ui::editor::{
    self as editor_ui, CardEvent, Document, EditorCard, EditorCommand, EditorRegistry, Goto,
    OpenRequest, RegistryEvent,
};
use crate::ui::files::{self as files_ui, ExplorerEvent, ExplorerView};
use crate::ui::history::{self as history_ui, ViewerCard, ViewerEvent};
use crate::ui::hosts_view;
use crate::ui::marks::status_mark;
use crate::ui::palette_view::{self, PaletteCommand};
use crate::ui::pane::{PaneEvent, SourceKind, TerminalPane};
use crate::ui::ports_view;
use crate::ui::sidebar::{RosterState, Sidebar, SidebarEvent, now_ms};
use crate::ui::task as task_ui;
use crate::ui::theme::{
    self, GAP, Look, RADIUS_SM, TEXT_BODY, TEXT_SMALL, UI_FAMILY, overlay_dialog,
};
use crate::ui::updates_view;
use crate::ui::vault::{self as vault_ui, VaultState};
use crate::ui::{platform, prompt};
use crate::updater::{
    self, HostRisk, HostView, Install, Outcome, Restore, Schedule, State as UpdateState,
};
use crate::vault_flow::DEFAULT_IDLE_LOCK_MINUTES;

/// Unsaved `hosts.json` changes are written this often (and at exit).
const PREFS_EVERY: std::time::Duration = std::time::Duration::from_millis(hostprefs::SAVE_EVERY_MS);

/// The id kind of port notifications (one per host and port), so a gone port dismisses its own.
struct PortNote;

gpui_kit::actions!(
    divider,
    [
        /// Open or close the command palette.
        OpenPalette,
        /// Demo: night ↔ dawn.
        ToggleMode,
        /// Demo: glass ↔ solid.
        ToggleSolid,
        /// Demo: workspace ↔ empty state.
        ToggleEmpty,
        /// Split the focused card: a new pane to its right.
        SplitRight,
        /// Split the focused card: a new pane below it.
        SplitDown,
        /// Close the focused pane (its session keeps running).
        ClosePane,
        /// Move focus to the card on the left.
        FocusLeft,
        /// Move focus to the card on the right.
        FocusRight,
        /// Move focus to the card above.
        FocusUp,
        /// Move focus to the card below.
        FocusDown,
        /// Zoom the focused card to the whole dock area, or back.
        ZoomPane,
        /// Move the focused card's border left.
        ResizeLeft,
        /// Move the focused card's border right.
        ResizeRight,
        /// Move the focused card's border up.
        ResizeUp,
        /// Move the focused card's border down.
        ResizeDown,
        /// Swap the focused card with the one on the left.
        SwapLeft,
        /// Swap the focused card with the one on the right.
        SwapRight,
        /// Swap the focused card with the one above.
        SwapUp,
        /// Swap the focused card with the one below.
        SwapDown,
        /// Show or hide the sidebar card.
        ToggleSidebar,
    ]
);

/// The workspace key bindings (contract "Keys", [`crate::keys`]); the F-keys only in `--demo`.
#[must_use]
pub fn key_bindings(demo: bool, cx: &App) -> Vec<KeyBinding> {
    use crate::keys;
    // Loaded through the platform's keyboard mapper: Windows reports Alt+Shift+= as Alt++, so a
    // binding written with Shift and a punctuation key only matches once mapped.
    let bind = |keys: &str, action: Box<dyn Action>| {
        KeyBinding::load(keys, action, None, false, None, cx).expect("a valid workspace key")
    };
    let mut bindings = vec![
        bind(keys::PALETTE, Box::new(OpenPalette)),
        bind(keys::SPLIT_RIGHT, Box::new(SplitRight)),
        bind(keys::SPLIT_DOWN, Box::new(SplitDown)),
        bind(keys::CLOSE_PANE, Box::new(ClosePane)),
        bind(keys::FOCUS_LEFT, Box::new(FocusLeft)),
        bind(keys::FOCUS_RIGHT, Box::new(FocusRight)),
        bind(keys::FOCUS_UP, Box::new(FocusUp)),
        bind(keys::FOCUS_DOWN, Box::new(FocusDown)),
        bind(keys::ZOOM_PANE, Box::new(ZoomPane)),
        bind(keys::RESIZE_LEFT, Box::new(ResizeLeft)),
        bind(keys::RESIZE_RIGHT, Box::new(ResizeRight)),
        bind(keys::RESIZE_UP, Box::new(ResizeUp)),
        bind(keys::RESIZE_DOWN, Box::new(ResizeDown)),
        bind(keys::SWAP_LEFT, Box::new(SwapLeft)),
        bind(keys::SWAP_RIGHT, Box::new(SwapRight)),
        bind(keys::SWAP_UP, Box::new(SwapUp)),
        bind(keys::SWAP_DOWN, Box::new(SwapDown)),
        bind(keys::SIDEBAR, Box::new(ToggleSidebar)),
    ];
    bindings.extend(files_ui::key_bindings());
    bindings.extend(editor_ui::key_bindings());
    bindings.extend(crate::ui::preview::key_bindings());
    bindings.extend(changes_ui::key_bindings());
    bindings.extend(history_ui::key_bindings());
    if demo {
        bindings.push(KeyBinding::new("f2", ToggleMode, None));
        bindings.push(KeyBinding::new("f3", ToggleSolid, None));
        bindings.push(KeyBinding::new("f4", ToggleEmpty, None));
    }
    bindings
}

/// What this window is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Normal use: hosts are watched, the slider value persists.
    Live,
    /// `--demo`: canned sessions, no host watched, nothing written.
    Demo,
    /// `--bench`: no watchers, no animation, so the spec 001 gates measure the same work.
    Bench,
}

pub struct Workspace {
    kind: Kind,
    dock: Entity<DockArea>,
    _skin: Rc<DockSkin>,
    /// Where the dock last laid out its splits and cards (keyboard resize and swap).
    geometry: Rc<RefCell<Geometry>>,
    /// The dock card last focused (by click or key), for pane keys when focus is elsewhere.
    active_panel: Option<PanelId>,
    panes: Vec<Entity<TerminalPane>>,
    /// When each local/replay pane opened (its roster row's age).
    opened: HashMap<EntityId, u64>,
    selected: Option<EntityId>,
    /// Focus-tracking subscriptions of the panes.
    _pane_subscriptions: Vec<Subscription>,
    roster: Entity<RosterState>,
    sidebar: Entity<Sidebar>,
    force_opaque: bool,
    /// Demo overrides (F2, F3) of the OS mode and of glass availability.
    mode_override: Option<Mode>,
    solid_override: Option<bool>,
    /// Demo empty state (F4): the roster put aside while it shows.
    stashed: Option<Roster>,
    glass_level: f32,
    opacity: Entity<SliderState>,
    /// Watched hosts and the command channel of each one's watcher.
    watchers: HashMap<String, smol::channel::Sender<HostCommand>>,
    host_events: smol::channel::Sender<HostEvent>,
    /// Each watched host's port forwarder, once it connected (spec 018).
    forwarders: HashMap<String, divider_client::ports::forward::Forwarder>,
    /// Port notifications waiting in their grouping window.
    port_notes: crate::ports::Notes,
    /// Last window title set (the badge).
    title: String,
    /// Holds keyboard focus when no terminal shows (empty state), so the actions still reach
    /// the workspace.
    focus: FocusHandle,
    /// Answers SSH prompts of every remote pane through dialogs in this window.
    prompter: Prompter,
    /// The window's key vault (locked or unlocked) and its idle lock (spec 010).
    vault: Entity<VaultState>,
    /// Write-back states already notified (spec 020).
    write_back: crate::tasks_flow::WriteBackWatch,
    /// The vault was open at the last look: unlocking arms waiting tasks (spec 020).
    vault_open: bool,
    /// `hosts.json`: pins, last use, cached session lists (spec 011).
    prefs: PrefsFile,
    /// Automatic updates (spec 013).
    updates: Updates,
    /// The explorer card and whether it shows (spec 015).
    explorer: Entity<ExplorerView>,
    explorer_visible: bool,
    explorer_width: u16,
    /// The sidebar card: shown, and its width (dragged; both in `desktop.json`).
    sidebar_visible: bool,
    sidebar_width: u16,
    /// Writes dragged widths shortly after the drag stops.
    side_save: Option<Task<()>>,
    /// Editor cards in the dock, and the order they were focused in (newest last).
    editor_cards: Vec<Entity<EditorCard>>,
    card_focus: Vec<EntityId>,
    /// Diff cards (spec 017) and the order they were focused in (newest last).
    diff_cards: Vec<Entity<DiffCard>>,
    diff_focus: Vec<EntityId>,
    /// History viewer cards (spec 019).
    viewer_cards: Vec<Entity<ViewerCard>>,
    /// Hosts that refused `session.record` with `HISTORY_OFF` this run.
    history_off: HashSet<String>,
    /// The window's documents, language hubs and opens from servers (spec 016).
    registry: Entity<EditorRegistry>,
    /// The owner chose "Don't save" (or saved everything) for this close.
    closing: bool,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

/// The window's update state (spec 013): what the Updates panel and the status line show.
pub struct Updates {
    pub state: UpdateState,
    /// `desktop.json` `updates`, as last saved.
    settings: UpdateSettings,
    schedule: Schedule,
    /// The launcher's install this process runs from (`None`: not managed).
    pub install: Option<Install>,
    /// The version whose ready prompt was shown this run.
    notified: Option<String>,
    /// The serving daemon of each connected host.
    hosts: HashMap<String, HostView>,
    /// Panes of the previous run waiting for their hosts.
    restore: Option<Restore>,
    /// Started by the launcher after a rollback from this version.
    rolled_back: Option<String>,
    job: Option<Task<()>>,
}

/// How often the update schedule is looked at.
const UPDATE_TICK: std::time::Duration = std::time::Duration::from_secs(5);

impl Workspace {
    pub fn new(
        kind: Kind,
        force_opaque: bool,
        glass_level: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (dock, skin, geometry) = PaneSkin::dock_area(window, cx);
        skin.set_toggle_button_visible(false, cx);
        skin.set_split_divider_line_visible(false, cx);
        // Cards dropped onto another card's centre share a tab bar; its tabs get a close.
        skin.set_close_button_visible(true, cx);
        let sidebar_settings = if kind == Kind::Live {
            Settings::load().sidebar
        } else {
            crate::settings::SidebarSettings::default()
        };
        let roster = cx.new(|_| RosterState {
            roster: if kind == Kind::Demo {
                Roster::from_rows(crate::demo::rows(now_ms()))
            } else {
                Roster::default()
            },
            selected: None,
        });
        let sidebar_width = f32::from(sidebar_settings.width);
        let sidebar = cx.new(|cx| Sidebar::new(roster.clone(), sidebar_width, cx));
        let opacity = cx.new(|_| {
            SliderState::new()
                .min(70.)
                .max(100.)
                .step(1.)
                .default_value(glass_level * 100.)
        });
        let subscriptions = vec![
            // FR-006 / FR-004: follow the OS mode and transparency setting live.
            cx.observe_window_appearance(window, |this, window, cx| this.refresh_look(window, cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                this.refresh_look(window, cx);
                for pane in &this.panes {
                    pane.read(cx).report_focus(window, cx);
                }
            }),
            cx.observe(&roster, |this, _, cx| this.sync(cx)),
            cx.subscribe_in(&sidebar, window, |this, _, event, window, cx| match event {
                SidebarEvent::Open(key) => this.open_row(key, window, cx),
                SidebarEvent::Palette => this.toggle_palette(window, cx),
            }),
            cx.subscribe_in(
                &opacity,
                window,
                |this, _, event: &SliderEvent, window, cx| match event {
                    SliderEvent::Change(value) => {
                        this.glass_level = value.end() / 100.;
                        this.refresh_look(window, cx);
                    }
                    SliderEvent::Release(value) => {
                        if this.kind == Kind::Live {
                            let settings = Settings::load().with_terminal_level(value.end() / 100.);
                            if let Err(error) = settings.save() {
                                window.push_notification(
                                    format!("Glass opacity not saved: {error}"),
                                    cx,
                                );
                            }
                        }
                    }
                },
            ),
            cx.on_app_quit(|this, _| {
                this.save_prefs(true);
                // Every forward's listener closes with the app.
                let forwarders: Vec<_> = this.forwarders.values().cloned().collect();
                async move {
                    for forwarder in forwarders {
                        forwarder.close().await;
                    }
                }
            }),
            cx.on_release(|this, _| this.save_prefs(true)),
        ];
        let (prompter, requests) = prompt::channel();
        let explorer_settings = if kind == Kind::Live {
            Settings::load().explorer
        } else {
            crate::settings::ExplorerSettings::default()
        };
        let explorer = {
            let prompter = prompter.clone();
            let width = f32::from(explorer_settings.width);
            cx.new(|cx| ExplorerView::new(prompter, width, window, cx))
        };
        let mut subscriptions = subscriptions;
        subscriptions.push(cx.subscribe_in(
            &explorer,
            window,
            |this, _, event: &ExplorerEvent, window, cx| match event {
                ExplorerEvent::Open {
                    host,
                    path,
                    line,
                    mode,
                } => {
                    let request = OpenRequest {
                        host: host.clone(),
                        path: path.clone(),
                        client: this.explorer.read(cx).client(),
                        goto: line.map(Goto::line),
                        mode: *mode,
                        origin: None,
                    };
                    this.open_document(request, window, cx);
                }
                ExplorerEvent::OpenDiff {
                    target,
                    client,
                    to_side,
                } => this.open_diff(target.clone(), client.clone(), *to_side, window, cx),
            },
        ));
        let registry = cx.new(|_| EditorRegistry::new());
        explorer.update(cx, |e, cx| e.set_registry(registry.clone(), cx));
        subscriptions.push(cx.subscribe_in(
            &registry,
            window,
            |this, _, event: &RegistryEvent, window, cx| match event {
                RegistryEvent::Open(request) => this.open_document(request.clone(), window, cx),
            },
        ));
        {
            let ws = cx.weak_entity();
            window.on_window_should_close(cx, move |window, cx| {
                ws.update(cx, |ws, cx| ws.should_close(window, cx))
                    .unwrap_or(true)
            });
        }
        let idle = if kind == Kind::Live {
            Settings::load().vault_idle_lock_minutes
        } else {
            DEFAULT_IDLE_LOCK_MINUTES
        };
        let vault = cx.new(|cx| VaultState::new(idle, cx));
        // Spec 020: every unlock re-arms tasks that wait for a tracker credential.
        subscriptions.push(cx.observe(&vault, |this, vault, cx| {
            let open = vault.read(cx).is_unlocked();
            if open && !this.vault_open {
                for host in crate::remote::connected_hosts() {
                    this.arm_host(&host, cx);
                }
            }
            this.vault_open = open;
        }));
        let prompts = cx.spawn_in(window, async move |_, cx| {
            while let Ok(request) = requests.recv().await {
                if cx
                    .update(|window, cx| prompt::show(request, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let (host_events, events) = smol::channel::unbounded();
        let hosts = cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this
                    .update_in(cx, |ws, window, cx| ws.apply_host_event(event, window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let saver = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PREFS_EVERY).await;
                if this.update(cx, |ws, _| ws.save_prefs(false)).is_err() {
                    break;
                }
            }
        });
        let prefs = PrefsFile::open(if kind == Kind::Live {
            hostprefs::path()
        } else {
            None
        });
        let update_settings = if kind == Kind::Live {
            Settings::load().updates
        } else {
            UpdateSettings::default()
        };
        let updates = Updates {
            state: if update_settings.source.is_some() {
                UpdateState::Idle { last: None }
            } else {
                UpdateState::NoSource
            },
            settings: update_settings,
            schedule: Schedule::default(),
            install: if kind == Kind::Live {
                Install::current()
            } else {
                None
            },
            notified: None,
            hosts: HashMap::new(),
            restore: None,
            rolled_back: None,
            job: None,
        };
        let mut workspace = Self {
            kind,
            dock,
            _skin: skin,
            geometry,
            active_panel: None,
            panes: Vec::new(),
            opened: HashMap::new(),
            selected: None,
            _pane_subscriptions: Vec::new(),
            roster,
            sidebar,
            force_opaque,
            mode_override: None,
            solid_override: None,
            stashed: None,
            glass_level,
            opacity,
            watchers: HashMap::new(),
            host_events,
            forwarders: HashMap::new(),
            port_notes: crate::ports::Notes::default(),
            title: String::new(),
            focus: cx.focus_handle(),
            prompter,
            vault,
            prefs,
            updates,
            explorer,
            explorer_visible: explorer_settings.visible && kind != Kind::Bench,
            explorer_width: explorer_settings.width,
            sidebar_visible: sidebar_settings.visible,
            sidebar_width: sidebar_settings.width,
            side_save: None,
            editor_cards: Vec::new(),
            card_focus: Vec::new(),
            diff_cards: Vec::new(),
            diff_focus: Vec::new(),
            viewer_cards: Vec::new(),
            history_off: HashSet::new(),
            registry,
            closing: false,
            write_back: crate::tasks_flow::WriteBackWatch::default(),
            vault_open: false,
            _tasks: vec![prompts, hosts, saver],
            _subscriptions: subscriptions,
        };
        let shown = workspace.explorer_visible;
        workspace
            .explorer
            .update(cx, |e, cx| e.set_shown(shown, cx));
        if kind == Kind::Live {
            // Spec 020: write-back problems become notifications (once per state).
            let watch = cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(crate::tasks_flow::WATCH_EVERY)
                        .await;
                    if this
                        .update_in(cx, |ws, window, cx| ws.poll_tasks(window, cx))
                        .is_err()
                    {
                        break;
                    }
                }
            });
            workspace._tasks.push(watch);
        }
        if kind == Kind::Live {
            cx.on_next_frame(window, |ws, window, cx| ws.first_frame(window, cx));
        }
        if kind == Kind::Demo {
            let first = workspace
                .roster
                .read(cx)
                .roster
                .palette_order()
                .first()
                .map(|r| r.key.clone());
            if let Some(key) = first {
                workspace.open_row(&key, window, cx);
            }
        }
        workspace
    }

    /// The prompter remote sources of this window use.
    pub fn prompter(&self) -> Prompter {
        self.prompter.clone()
    }

    pub fn panes(&self) -> &[Entity<TerminalPane>] {
        &self.panes
    }

    /// `hosts.json` as it is now (the Hosts view reads pins and recency).
    pub fn prefs(&self) -> &crate::hostprefs::HostPrefs {
        &self.prefs.prefs
    }

    /// Roster keys of the sessions this window's panes show.
    pub fn shown_keys(&self, cx: &App) -> Vec<RowKey> {
        self.panes.iter().map(|p| Self::key_of(p, cx)).collect()
    }

    // ----- hosts and the roster -------------------------------------------------------------

    /// Starts watching `host`'s sessions for the sidebar (research R9); the first connection
    /// attempt uses `policy` (`Never` unless the owner just asked for this host). A pinned or
    /// recent host shows its cached sessions until it connects.
    fn watch(&mut self, host: &str, policy: PromptPolicy, cx: &mut Context<Self>) {
        if self.kind != Kind::Live || self.watchers.contains_key(host) {
            return;
        }
        let (commands, received) = smol::channel::unbounded();
        self.watchers.insert(host.to_owned(), commands);
        let label = host_label(host);
        let cached = self.prefs.prefs.cached(host).to_vec();
        self.roster.update(cx, |state, cx| {
            state.roster.watch(host, &label);
            state.roster.apply_cached(host, &cached);
            cx.notify();
        });
        crate::remote::runtime().spawn(crate::remote::watch_host(
            host.to_owned(),
            policy,
            self.prompter(),
            received,
            self.host_events.clone(),
        ));
    }

    /// Starts watching this computer's daemon host.
    pub fn watch_local(&mut self, cx: &mut Context<Self>) {
        self.watch("local", PromptPolicy::Initial, cx);
    }

    /// The startup policy (contracts/hosts.md): pinned hosts, then recently used ones, watched
    /// without prompts; no pane opens for them. The host list is read off the UI thread.
    pub fn start_hosts(&mut self, cx: &mut Context<Self>) {
        if self.kind != Kind::Live {
            return;
        }
        let listed = cx.background_spawn(async {
            divider_client::hosts()
                .into_iter()
                .map(|e| e.address.to_string())
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let listed = listed.await;
            let _ = this.update(cx, |ws, cx| {
                for host in hosts_flow::startup_hosts(&ws.prefs.prefs, &listed, now_ms()) {
                    ws.watch(&host, hosts_flow::STARTUP_POLICY, cx);
                }
            });
        })
        .detach();
    }

    /// "Sign in" / "Retry now" on `host`: one attempt now through its watcher (a host that is
    /// not watched yet starts with that policy).
    pub fn host_command(&mut self, host: &str, command: HostCommand, cx: &mut Context<Self>) {
        match self.watchers.get(host) {
            Some(watcher) => {
                let _ = watcher.try_send(command);
            }
            None => self.watch(host, command.policy(), cx),
        }
    }

    /// Writes `hosts.json` when due (`now`: at once, e.g. a pin toggle or exit).
    fn save_prefs(&mut self, now: bool) {
        let result = if now {
            self.prefs.flush(now_ms())
        } else {
            self.prefs.save_if_due(now_ms())
        };
        if let Err(error) = result {
            eprintln!("divider: hosts.json not saved: {error}");
        }
    }

    /// The owner used `host` (created, attached or opened a session on it).
    fn touch(&mut self, host: &str) {
        if self.kind == Kind::Live {
            self.prefs.prefs.touch(host, now_ms());
            self.prefs.changed();
        }
    }

    /// The Hosts view's pin toggle: written at once; a running watch is left alone.
    pub fn toggle_pin(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        let pinned = self.prefs.prefs.is_pinned(host);
        self.prefs.prefs.set_pinned(host, !pinned);
        self.prefs.changed();
        if let Err(error) = self.prefs.flush(now_ms()) {
            window.push_notification(format!("Pin not saved: {error}"), cx);
        }
        cx.notify();
    }

    /// "Forget": drops what `hosts.json` remembers of `host`.
    pub fn forget_host(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.prefs.prefs.forget(host);
        self.roster
            .update(cx, |state, _| state.roster.forget_usage(host));
        self.prefs.changed();
        if let Err(error) = self.prefs.flush(now_ms()) {
            window.push_notification(format!("hosts.json not saved: {error}"), cx);
        }
        cx.notify();
    }

    fn apply_host_event(&mut self, event: HostEvent, window: &mut Window, cx: &mut Context<Self>) {
        let event = match event {
            HostEvent::Ports { host, forwarder } => {
                self.forwarders.insert(host, forwarder.0);
                self.sync(cx);
                return;
            }
            HostEvent::Port { host, event } => {
                self.port_event(&host, &event, window, cx);
                return;
            }
            HostEvent::PortRestoreFailed { host, port, reason } => {
                let text = crate::ports::restore_failed_text(port, &host_label(&host), &reason);
                window.push_notification(text, cx);
                return;
            }
            other => other,
        };
        self.note_daemon(&event);
        // Spec 020: a (re)connected host gets this machine's credentials for waiting tasks.
        if let HostEvent::Lineage { host, .. } = &event {
            self.arm_host(host, cx);
        }
        if let HostEvent::Sessions { host, sessions } = &event
            && self.prefs.prefs.record_sessions(host, sessions, now_ms())
        {
            self.prefs.changed();
        }
        self.roster.update(cx, |state, cx| {
            let before = state.roster.clone();
            match &event {
                HostEvent::State { host, state: s } => state.roster.set_state(host, s.clone()),
                HostEvent::Lineage { host, lineage, .. } => state.roster.set_lineage(host, lineage),
                HostEvent::Sessions { host, sessions } => {
                    state.roster.apply_sessions(host, sessions);
                }
                HostEvent::Status { host, event } => state.roster.apply_status(host, event),
                HostEvent::Ports { .. }
                | HostEvent::Port { .. }
                | HostEvent::PortRestoreFailed { .. } => {}
            }
            if state.roster != before {
                cx.notify();
            }
        });
        // A pane's session id may have become known since the last change.
        self.sync(cx);
        if let HostEvent::Sessions { host, .. } = &event {
            self.restore_listed(host, window, cx);
        }
    }

    // ----- ports (spec 018) ---------------------------------------------------------------------

    /// The roster model (the Ports view resolves session names and marks from it).
    pub fn roster_state<'a>(&self, cx: &'a App) -> &'a RosterState {
        self.roster.read(cx)
    }

    /// What the Ports view shows of every host with a forwarder, in sidebar order.
    pub fn host_ports(&self, cx: &App) -> Vec<crate::ports::HostPorts> {
        self.roster
            .read(cx)
            .roster
            .hosts()
            .into_iter()
            .filter_map(|(host, label, _)| {
                let f = self.forwarders.get(&host)?;
                let ports = f.ports();
                let stopped = ports
                    .iter()
                    .filter(|p| f.stopped(p))
                    .map(|p| p.port)
                    .collect();
                Some(crate::ports::HostPorts {
                    kind: f.kind(),
                    connected: crate::remote::is_connected(&host),
                    unsupported: f.unsupported(),
                    scan_error: f.scan_error(),
                    forwards: f.forwards(),
                    ports,
                    stopped,
                    host,
                    label,
                })
            })
            .collect()
    }

    /// Forwards across hosts (the status line count).
    fn port_count(&self) -> usize {
        self.forwarders.values().map(|f| f.forwards().len()).sum()
    }

    /// One forwarder event: notifications (grouped per host within 1 s), panes and views redraw.
    fn port_event(
        &mut self,
        host: &str,
        event: &divider_client::ports::forward::ForwardEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = host_label(host);
        let step = {
            let roster = &self.roster.read(cx).roster;
            let name = |id: u64| {
                roster
                    .get(&RowKey::Session {
                        host: host.to_owned(),
                        id,
                    })
                    .map(Row::display_name)
            };
            self.port_notes.event(host, &label, event, &name, now_ms())
        };
        match step {
            crate::ports::NoteStep::Show(note) => self.show_port_note(note, window, cx),
            crate::ports::NoteStep::Wait => {
                cx.spawn_in(window, async move |this, cx| {
                    let wait = crate::ports::GROUP_MS + 50;
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(wait))
                        .await;
                    let _ = this.update_in(cx, |ws, window, cx| ws.flush_port_notes(window, cx));
                })
                .detach();
            }
            crate::ports::NoteStep::Dismiss(key) => {
                window.remove_notification1::<PortNote>(SharedString::from(key), cx);
            }
            crate::ports::NoteStep::Nothing => {}
        }
        self.sync(cx);
    }

    fn flush_port_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = |h: &str| {
            (
                host_label(h),
                divider_client::ports::forward::HostKind::of(h),
            )
        };
        for note in self.port_notes.due(now_ms(), &host) {
            self.show_port_note(note, window, cx);
        }
    }

    /// An in-app notification; "Open" opens the URL then dismisses it, "Show ports" opens the
    /// Ports view. Nothing opens without a click.
    fn show_port_note(
        &mut self,
        note: crate::ports::Note,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = SharedString::from(note.key());
        let mut shown = Notification::new()
            .id1::<PortNote>(key.clone())
            .title(note.title.clone())
            .message(note.message.clone());
        if let Some(label) = note.action.label() {
            let workspace = cx.entity().downgrade();
            shown = shown
                .action(move |_, _, _| {
                    let (workspace, note, key) = (workspace.clone(), note.clone(), key.clone());
                    Button::new("port-note-action")
                        .label(label)
                        .on_click(move |_, window, cx| {
                            let show = note.activate(&mut |url| cx.open_url(url));
                            window.remove_notification1::<PortNote>(key.clone(), cx);
                            if show {
                                let _ = workspace
                                    .update(cx, |ws, cx| ws.open_ports_view(None, window, cx));
                            }
                        })
                })
                .autohide(true);
        }
        window.push_notification(shown, cx);
    }

    /// The Ports view, optionally filtered (a pane's `+n`).
    pub fn open_ports_view(
        &mut self,
        filter: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if window.has_active_dialog(cx) {
            window.close_dialog(cx);
        }
        ports_view::open(cx.entity(), filter, window, cx);
    }

    /// A manual forward on the client runtime (the footer awaits it for inline errors).
    pub fn forward_task(
        &self,
        host: &str,
        remote: u16,
        local: divider_client::ports::local::LocalPort,
    ) -> Option<
        tokio::task::JoinHandle<
            Result<divider_client::ports::forward::Forward, divider_client::Error>,
        >,
    > {
        let forwarder = self.forwarders.get(host)?.clone();
        Some(
            crate::remote::runtime().spawn(crate::remote::forward_manual(
                host.to_owned(),
                forwarder,
                remote,
                local,
            )),
        )
    }

    /// "Forward" on a listed port; a failure is a notification.
    pub fn forward_port(
        &mut self,
        host: &str,
        port: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task) =
            self.forward_task(host, port, divider_client::ports::local::LocalPort::Same)
        else {
            return;
        };
        let label = host_label(host);
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Err(e)) = task.await {
                let text = format!(
                    "Port {port} on {label} not forwarded: {}",
                    crate::ports::error_text(&e)
                );
                let _ = cx.update(|window, cx| window.push_notification(text, cx));
            }
        })
        .detach();
    }

    /// "Stop forwarding"; a manual forward also leaves the host's stored list.
    pub fn stop_port(
        &mut self,
        host: &str,
        port: u16,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(forwarder) = self.forwarders.get(host).cloned() else {
            return;
        };
        let task = crate::remote::runtime().spawn(crate::remote::stop_forward(
            host.to_owned(),
            forwarder,
            port,
        ));
        cx.spawn_in(window, async move |_, cx| {
            if let Ok(Err(e)) = task.await {
                let text = format!("Forwards not saved: {}", crate::ports::error_text(&e));
                let _ = cx.update(|window, cx| window.push_notification(text, cx));
            }
        })
        .detach();
        cx.notify();
    }

    /// "Copy URL".
    pub fn copy_port_url(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(url.to_owned()));
        window.push_notification(format!("Copied {url}"), cx);
    }

    /// The automatic forwarding switch: every forwarder at once (existing forwards stay), saved.
    pub fn set_ports_auto(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        crate::ports::set_auto_forward(on);
        for forwarder in self.forwarders.values() {
            let forwarder = forwarder.clone();
            crate::remote::runtime().spawn(async move { forwarder.set_auto(on).await });
        }
        if self.kind == Kind::Live {
            let settings = Settings {
                ports_auto_forward: on,
                ..Settings::load()
            };
            if let Err(error) = settings.save() {
                window.push_notification(format!("Setting not saved: {error}"), cx);
            }
        }
        cx.notify();
    }

    /// The roster key of `pane`.
    fn key_of(pane: &Entity<TerminalPane>, cx: &App) -> RowKey {
        pane.read(cx)
            .session_key()
            .unwrap_or(RowKey::Pane(pane.entity_id().as_u64()))
    }

    /// Pushes rows into panes, keeps the selection in the roster model, redraws.
    fn sync(&mut self, cx: &mut Context<Self>) {
        type PaneUpdate = (
            Entity<TerminalPane>,
            Option<Row>,
            crate::roster::HostState,
            (Vec<crate::ports::PaneLink>, usize),
        );
        let hosts = if self.forwarders.is_empty() {
            Vec::new()
        } else {
            self.host_ports(cx)
        };
        let rows: Vec<PaneUpdate> = {
            let roster = &self.roster.read(cx).roster;
            self.panes
                .iter()
                .map(|pane| {
                    let p = pane.read(cx);
                    let key = p.session_key();
                    let row = key.as_ref().and_then(|key| roster.get(key).cloned());
                    let state = match p.kind() {
                        SourceKind::Remote(host) => roster.host_state(host),
                        _ => crate::roster::HostState::Idle,
                    };
                    let links = match &key {
                        Some(RowKey::Session { host, id }) => hosts
                            .iter()
                            .find(|h| &h.host == host)
                            .map(|h| crate::ports::pane_links(h, *id))
                            .unwrap_or_default(),
                        _ => (Vec::new(), 0),
                    };
                    (pane.clone(), row, state, links)
                })
                .collect()
        };
        for (pane, row, state, links) in rows {
            pane.update(cx, |pane, cx| {
                pane.set_row(row, cx);
                pane.set_host_state(state, cx);
                pane.set_ports(links, cx);
            });
        }
        let selected = self
            .selected
            .and_then(|id| self.panes.iter().find(|p| p.entity_id() == id))
            .map(|pane| Self::key_of(pane, cx));
        let focused = selected.as_ref().and_then(|key| {
            let row = self.roster.read(cx).roster.get(key)?.clone();
            let RowKey::Session { host, id } = key else {
                return None;
            };
            Some((host.clone(), format!("{host}/{id}"), row.project, row.cwd))
        });
        if focused.is_some() {
            self.explorer
                .update(cx, |e, cx| e.focus_session(focused, cx));
            let explorer = (
                self.explorer.read(cx).host().to_owned(),
                self.explorer.read(cx).root(),
            );
            self.registry.update(cx, |r, _| r.explorer = explorer);
        }
        self.roster.update(cx, |state, cx| {
            if state.selected != selected {
                state.selected = selected;
                cx.notify();
            }
        });
        cx.notify();
    }

    // ----- files and the editor (specs 015, 016) ------------------------------------------------

    /// `editor::open` (spec 016 contracts/desktop.md "Opening files"): an open document is
    /// focused; else the most recently focused editor card (or a new one to the side).
    fn open_document(&mut self, request: OpenRequest, window: &mut Window, cx: &mut Context<Self>) {
        let explorer = (
            self.explorer.read(cx).host().to_owned(),
            self.explorer.read(cx).root(),
        );
        self.registry.update(cx, |r, _| r.explorer = explorer);
        for card in self.editor_cards.clone() {
            let found = card.read(cx).find(&request.host, &request.path, cx);
            if let Some(doc) = found {
                card.update(cx, |c, cx| c.show(&doc, request.mode, window, cx));
                doc.update(cx, |d, cx| d.go(request.goto, window, cx));
                return;
            }
        }
        let open: Vec<EntityId> = self.editor_cards.iter().map(|c| c.entity_id()).collect();
        let card = match crate::editor::model::target_card(request.mode, &self.card_focus, &open) {
            Target::Card(id) => self
                .editor_cards
                .iter()
                .find(|c| c.entity_id() == id)
                .cloned(),
            Target::NewCard => None,
        };
        let card = card.unwrap_or_else(|| self.new_editor_card(window, cx));
        let mode = if request.mode == OpenMode::ToTheSide {
            OpenMode::Pinned
        } else {
            request.mode
        };
        let hub = self
            .registry
            .update(cx, |r, cx| r.hub(&request.host, request.client.clone(), cx));
        let registry = self.registry.downgrade();
        let doc = cx.new(|cx| Document::new(&request, hub, registry, window, cx));
        card.update(cx, |c, cx| c.add(doc, mode, window, cx));
        cx.notify();
    }

    /// HTML "Open in browser" (spec 022 research R17): the host serves the file's folder on its
    /// 127.0.0.1 and a forward brings it to this PC; the tab keeps both until it closes. Hosts
    /// without `serve` (or without a forwarder) get the single-file copy.
    fn open_in_browser(
        &mut self,
        doc: WeakEntity<crate::ui::editor::Document>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(d) = doc.upgrade() else { return };
        let (host, path, client, served) = {
            let d = d.read(cx);
            (
                d.host.clone(),
                d.path.clone(),
                d.client.clone(),
                d.served.as_ref().map(|s| (s.local, s.url_path.clone())),
            )
        };
        if let Some((local, url_path)) = served {
            cx.open_url(&format!("http://127.0.0.1:{local}{url_path}"));
            return;
        }
        let serving = client.clone().filter(divider_client::Client::has_serve);
        let (Some(client), Some(forwarder)) = (serving, self.forwarders.get(&host).cloned()) else {
            crate::ui::preview::open_with_system_app(&host, &path, client, window, cx);
            return;
        };
        let task = crate::remote::runtime().spawn(async move {
            let s = client.serve_start(&path).await?;
            match forwarder
                .forward(s.port, divider_client::ports::local::LocalPort::Same)
                .await
            {
                Ok(f) => Ok((s, f.local_port(), forwarder, client)),
                Err(e) => {
                    let _ = client.serve_stop(s.id).await;
                    Err(e)
                }
            }
        });
        cx.spawn_in(window, async move |_, cx| {
            let Ok(result) = task.await else { return };
            let _ = cx.update(|window, cx| match result {
                Ok((s, local, forwarder, client)) => {
                    let url = format!("http://127.0.0.1:{local}{}", s.url_path);
                    match doc.upgrade() {
                        Some(d) => d.update(cx, |d, _| {
                            d.served = Some(crate::ui::editor::Served {
                                id: s.id,
                                remote: s.port,
                                local,
                                url_path: s.url_path.clone(),
                                forwarder,
                            });
                        }),
                        // The tab closed meanwhile: nothing keeps the server.
                        None => {
                            forwarder.stop(s.port);
                            let id = s.id;
                            crate::ui::files::run(async move { client.serve_stop(id).await });
                            return;
                        }
                    }
                    cx.open_url(&url);
                }
                Err(e) => window.push_notification(
                    format!(
                        "Not opened in the browser: {}",
                        crate::ports::error_text(&e)
                    ),
                    cx,
                ),
            });
        })
        .detach();
    }

    /// Ctrl+click on a terminal's `file://` link (contracts/desktop.md "Terminal `file://`
    /// links"): a path on the session's host opens in a preview tab; another machine's link
    /// only says so.
    fn open_file_link(
        &mut self,
        host: &str,
        url: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut names: Vec<String> = vec![host.to_owned(), host_label(host)];
        if let Some((_, h)) = host.rsplit_once('@') {
            names.push(h.to_owned());
        }
        if host == "local" {
            for var in ["COMPUTERNAME", "HOSTNAME"] {
                if let Ok(n) = std::env::var(var) {
                    names.push(n);
                }
            }
        }
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        // A `/C:/…` path only ever names a Windows drive, so every host strips its slash.
        match crate::terminal::file_link(url, &names, true) {
            crate::terminal::FileLink::Host(path) => {
                let request = OpenRequest {
                    host: host.to_owned(),
                    path,
                    client: crate::remote::connected_client(host),
                    goto: None,
                    mode: OpenMode::Preview,
                    origin: None,
                };
                self.open_document(request, window, cx);
            }
            crate::terminal::FileLink::OtherMachine(name) => window
                .push_notification(format!("This link points to another machine ({name})."), cx),
            crate::terminal::FileLink::NotFile => {}
        }
    }

    /// A new editor card split right of the focused card.
    fn new_editor_card(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<EditorCard> {
        let registry = self.registry.downgrade();
        let card = cx.new(|cx| EditorCard::new(registry, cx));
        let id = card.entity_id();
        self._pane_subscriptions.push(cx.subscribe_in(
            &card,
            window,
            move |this, card, event: &CardEvent, window, cx| match event {
                CardEvent::Focused => {
                    this.card_focus.retain(|c| *c != id);
                    this.card_focus.push(id);
                    this.active_panel = Some(PanelId::from(id));
                }
                CardEvent::Empty => {
                    this.editor_cards.retain(|c| c.entity_id() != id);
                    this.card_focus.retain(|c| *c != id);
                    let card = card.clone();
                    this.dock
                        .update(cx, |dock, cx| dock.remove_panel(card, window, cx));
                    cx.notify();
                }
                CardEvent::DownloadTo(path) => {
                    let path = path.clone();
                    this.explorer
                        .update(cx, |e, cx| e.download_to(path, window, cx));
                }
                CardEvent::Terminal { host, cwd, command } => {
                    let (host, cwd, command) = (host.clone(), cwd.clone(), command.clone());
                    this.add_project_session(&host, &cwd, command, Vec::new(), window, cx);
                }
                CardEvent::OpenInBrowser(doc) => this.open_in_browser(doc.clone(), window, cx),
            },
        ));
        let first =
            self.panes.is_empty() && self.editor_cards.is_empty() && self.diff_cards.is_empty();
        self.place_card(&card, first, window, cx);
        self.editor_cards.push(card.clone());
        self.card_focus.push(id);
        card
    }

    /// Docks a new card split right of the focused card (or as the only one).
    fn place_card<P: Panel>(
        &mut self,
        card: &Entity<P>,
        first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let anchor = self.focused_node(cx);
        let id = card.entity_id();
        let panel = panel_handle(card.clone());
        self.dock.update(cx, |dock, cx| {
            if first {
                dock.set_center(DockLayout::tabs().panel_view(panel, cx), window, cx);
                return;
            }
            dock.add_panel_view(panel, DockPlacement::Center, None, window, cx);
            let node = anchor.or_else(|| {
                dock.layout(DockPlacement::Center)
                    .map(|tree| tree.root().id())
            });
            if let Some(node) = node {
                dock.move_panel(
                    PanelId::from(id),
                    InsertTarget::Split {
                        node,
                        placement: Placement::Right,
                        size: None,
                    },
                    window,
                    cx,
                );
            }
        });
    }

    /// Opens a diff (spec 017 "Reuse"): the most recently focused diff card shows it, or a new
    /// card to the side (always for "to the side").
    fn open_diff(
        &mut self,
        target: DiffTarget,
        client: Option<divider_client::Client>,
        to_side: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let reuse = (!to_side)
            .then(|| {
                self.diff_focus
                    .iter()
                    .rev()
                    .find_map(|id| self.diff_cards.iter().find(|c| c.entity_id() == *id))
                    .cloned()
            })
            .flatten();
        if let Some(card) = reuse {
            card.update(cx, |c, cx| c.show(target, client, cx));
            return;
        }
        let card = cx.new(|cx| DiffCard::new(target, client, cx));
        let id = card.entity_id();
        self._pane_subscriptions.push(cx.subscribe_in(
            &card,
            window,
            move |this, card, event: &DiffCardEvent, window, cx| match event {
                DiffCardEvent::Focused => {
                    this.diff_focus.retain(|c| *c != id);
                    this.diff_focus.push(id);
                    this.active_panel = Some(PanelId::from(id));
                }
                DiffCardEvent::Closed => {
                    this.diff_cards.retain(|c| c.entity_id() != id);
                    this.diff_focus.retain(|c| *c != id);
                    let card = card.clone();
                    this.dock
                        .update(cx, |dock, cx| dock.remove_panel(card, window, cx));
                    cx.notify();
                }
                DiffCardEvent::OpenFile {
                    host,
                    abs,
                    line,
                    client,
                } => {
                    let request = OpenRequest {
                        host: host.clone(),
                        path: abs.clone(),
                        client: client.clone(),
                        goto: line.map(Goto::line),
                        mode: OpenMode::Pinned,
                        origin: None,
                    };
                    this.open_document(request, window, cx);
                }
            },
        ));
        let first =
            self.panes.is_empty() && self.editor_cards.is_empty() && self.diff_cards.is_empty();
        self.place_card(&card, first, window, cx);
        self.diff_cards.push(card);
        self.diff_focus.push(id);
        cx.notify();
    }

    /// Modified documents of every card.
    fn modified_names(&self, cx: &App) -> Vec<String> {
        self.editor_cards
            .iter()
            .flat_map(|c| c.read(cx).modified_names(cx))
            .collect()
    }

    /// Window close: "Save changes to N files?" while documents are modified.
    fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let names = self.modified_names(cx);
        if self.closing || names.is_empty() {
            return true;
        }
        self.confirm_unsaved(
            names,
            Rc::new(|window, _| window.remove_window()),
            window,
            cx,
        );
        false
    }

    /// Asks about modified documents, then runs `then` ("Don't save", or after every save
    /// landed; a failing save cancels).
    fn confirm_unsaved(
        &mut self,
        names: Vec<String>,
        then: editor_ui::Act,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ws = cx.entity().downgrade();
        let (ws_save, then_save) = (ws.clone(), then.clone());
        let save_all = Rc::new(move |window: &mut Window, cx: &mut App| {
            let Some(w) = ws_save.upgrade() else { return };
            let cards = w.read(cx).editor_cards.clone();
            for c in &cards {
                c.update(cx, |c, cx| c.save_all(window, cx));
            }
            let (ws, then) = (ws_save.clone(), then_save.clone());
            let handle = window.window_handle();
            cx.spawn(async move |cx| {
                // Saves land within seconds; a failing one leaves its document modified.
                for _ in 0..300 {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(100))
                        .await;
                    let done = ws
                        .read_with(cx, |w, cx| w.modified_names(cx).is_empty())
                        .unwrap_or(true);
                    if done {
                        let _ = handle.update(cx, |_, window, cx| {
                            let _ = ws.update(cx, |w, _| w.closing = true);
                            then(window, cx);
                        });
                        return;
                    }
                }
            })
            .detach();
        });
        let discard = Rc::new(move |window: &mut Window, cx: &mut App| {
            let _ = ws.update(cx, |w, _| w.closing = true);
            then(window, cx);
        });
        editor_ui::confirm_close(names, save_all, discard, window, cx);
    }

    fn toggle_explorer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.explorer_visible = !self.explorer_visible;
        let shown = self.explorer_visible;
        self.explorer.update(cx, |e, cx| e.set_shown(shown, cx));
        if self.explorer_visible {
            self.explorer.update(cx, |e, cx| e.focus_tree(window, cx));
        }
        self.save_sides(window, cx);
        cx.notify();
    }

    /// Ctrl+Shift+M: the explorer card in Problems mode (toggles back when it shows).
    fn show_problems(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let was_visible = self.explorer_visible;
        self.explorer_visible = true;
        self.explorer.update(cx, |e, cx| e.set_shown(true, cx));
        let shown = self.explorer.update(cx, |e, cx| e.toggle_problems(cx));
        if !shown && was_visible {
            self.explorer.update(cx, |e, cx| e.focus_tree(window, cx));
        } else if !shown {
            // It was hidden: show Problems rather than toggling away.
            self.explorer.update(cx, |e, cx| e.toggle_problems(cx));
        }
        cx.notify();
    }

    fn show_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.explorer_visible = true;
        self.explorer.update(cx, |e, cx| e.set_shown(true, cx));
        self.explorer.update(cx, |e, cx| e.show_search(window, cx));
        cx.notify();
    }

    /// Ctrl+Shift+G: the explorer card in Changes mode, list focused (spec 017).
    fn show_changes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.explorer_visible = true;
        self.explorer.update(cx, |e, cx| e.show_changes(window, cx));
        cx.notify();
    }

    // ----- history (spec 019) -----------------------------------------------------------------

    /// The "Search history" overlay over every host in the sidebar; `only` limits it to one
    /// session's history.
    pub fn search_history(
        &mut self,
        only: Option<crate::history::OnlySource>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let roster = &self.roster.read(cx).roster;
        let hosts: Vec<(String, String, bool)> = roster
            .hosts()
            .into_iter()
            .map(|(address, label, _)| {
                let connected = crate::remote::is_connected(&address);
                (address, label, connected)
            })
            .collect();
        // "This project": the focused pane's folder.
        let project = self
            .selected
            .and_then(|id| self.panes.iter().find(|p| p.entity_id() == id))
            .and_then(|p| p.read(cx).session_key())
            .and_then(|key| roster.get(&key))
            .map(|row| row.cwd.clone())
            .filter(|cwd| divider_client::history::is_absolute(cwd));
        let filters = crate::history::Filters {
            project,
            only,
            ..crate::history::Filters::default()
        };
        history_ui::open(
            cx.entity().downgrade(),
            self.roster.clone(),
            hosts,
            filters,
            window,
            cx,
        );
    }

    /// Does what confirming a history row asks for (contracts/desktop.md "Opening a hit").
    pub fn open_history(
        &mut self,
        open: crate::history::Open,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::history::Open;
        match open {
            Open::Pane {
                host,
                session,
                locate,
            } => {
                let key = RowKey::Session {
                    host: host.clone(),
                    id: session,
                };
                self.open_row(&key, window, cx);
                if let Some(locate) = locate {
                    self.locate_line(host, session, locate, window, cx);
                }
            }
            Open::Viewer {
                host,
                source,
                target,
            } => self.open_viewer(host, source, target, window, cx),
            Open::Resume { host, resume } => self.resume_history(host, resume, window, cx),
            Open::ResumeLinked { host, transcript } => {
                let Some(client) = crate::remote::connected_client(&host) else {
                    return;
                };
                let rx = files_ui::run(async move { client.history_read(&transcript, 0, 1).await });
                cx.spawn_in(window, async move |this, cx| {
                    let Ok(result) = rx.await else { return };
                    let _ = this.update_in(cx, |ws, window, cx| match result {
                        Ok(r) => match (
                            r.source.resume.clone(),
                            crate::history::resume_refusal(&r.source),
                        ) {
                            (Some(resume), _) => ws.resume_history(host, resume, window, cx),
                            (None, why) => window.push_notification(
                                Notification::info(why.unwrap_or("cannot resume this source")),
                                cx,
                            ),
                        },
                        Err(e) => window.push_notification(
                            Notification::error(format!(
                                "Could not resume on {}: {}",
                                host_label(&host),
                                history_ui::error_text(&e)
                            )),
                            cx,
                        ),
                    });
                })
                .detach();
            }
            Open::Refused(why) => window.push_notification(Notification::info(why), cx),
        }
    }

    /// After opening a live session's pane: locate the recorded line, scroll it to the centre
    /// and highlight it; `LINE_GONE`, or a line not found where expected, opens the viewer.
    fn locate_line(
        &mut self,
        host: String,
        session: u64,
        locate: crate::history::Locate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = crate::remote::connected_client(&host) else {
            return;
        };
        let pos = locate.pos;
        let rx =
            files_ui::run(async move { client.history_locate(&session.to_string(), pos).await });
        let key = RowKey::Session {
            host: host.clone(),
            id: session,
        };
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = rx.await else { return };
            let located = match result {
                Ok(l) => l,
                Err(divider_client::Error::Rpc(e)) if e.code == divider_client::code::LINE_GONE => {
                    let _ = this.update_in(cx, |ws, window, cx| {
                        ws.open_viewer(host, locate.source, Some(pos), window, cx);
                    });
                    return;
                }
                Err(e) => {
                    let _ = this.update_in(cx, |_, window, cx| {
                        window.push_notification(
                            Notification::error(format!(
                                "Cannot find the line: {}",
                                history_ui::error_text(&e)
                            )),
                            cx,
                        );
                    });
                    return;
                }
            };
            // A pane opened just now attaches first: wait (up to 3 s) for its first screen.
            let mut terminal = None;
            for _ in 0..30 {
                let found = this.update(cx, |ws, cx| {
                    ws.panes
                        .iter()
                        .find(|p| p.read(cx).session_key().as_ref() == Some(&key))
                        .map(|p| p.read(cx).terminal().clone())
                        .filter(|t| t.read(cx).frame().scroll.total_rows > 0)
                });
                match found {
                    Ok(Some(t)) => {
                        terminal = Some(t);
                        break;
                    }
                    Ok(None) => {}
                    Err(_) => return,
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(100))
                    .await;
            }
            let shown = match terminal {
                Some(t) => {
                    let answer = cx.update(|_, cx| {
                        t.update(cx, |t, cx| {
                            t.reveal(
                                located.rows_from_end,
                                locate.needle.clone(),
                                locate.query.clone(),
                                cx,
                            )
                        })
                    });
                    match answer {
                        Ok(rx) => rx.await.unwrap_or(false),
                        Err(_) => return,
                    }
                }
                None => false,
            };
            if !shown {
                let _ = this.update_in(cx, |ws, window, cx| {
                    ws.open_viewer(host, locate.source, Some(pos), window, cx);
                });
            }
        })
        .detach();
    }

    /// A viewer card on `source` (a new card beside the focused one).
    fn open_viewer(
        &mut self,
        host: String,
        source: divider_client::history::SourceId,
        target: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = crate::ui::history::last_query();
        let card = cx.new(|cx| ViewerCard::new(host, source, target, query, window, cx));
        let id = card.entity_id();
        self._pane_subscriptions.push(cx.subscribe_in(
            &card,
            window,
            move |this, card, event: &ViewerEvent, window, cx| match event {
                ViewerEvent::Focused => this.active_panel = Some(PanelId::from(id)),
                ViewerEvent::Closed => {
                    this.viewer_cards.retain(|c| c.entity_id() != id);
                    let card = card.clone();
                    this.dock
                        .update(cx, |dock, cx| dock.remove_panel(card, window, cx));
                    cx.notify();
                }
                ViewerEvent::Resume { host, resume } => {
                    this.resume_history(host.clone(), resume.clone(), window, cx);
                }
                ViewerEvent::OpenSession { host, session } => {
                    let key = RowKey::Session {
                        host: host.clone(),
                        id: *session,
                    };
                    this.open_row(&key, window, cx);
                }
                ViewerEvent::Forget { host, source, name } => {
                    let target = divider_client::history::ForgetTarget::Source(source.clone());
                    this.forget_history(host.clone(), target, name.clone(), window, cx);
                }
            },
        ));
        let first = self.panes.is_empty()
            && self.editor_cards.is_empty()
            && self.diff_cards.is_empty()
            && self.viewer_cards.is_empty();
        self.place_card(&card, first, window, cx);
        self.viewer_cards.push(card);
        cx.notify();
    }

    /// Resume: a new session on `host` with the transcript's command and folder, opened in a
    /// pane; a refusal shows as a notification.
    fn resume_history(
        &mut self,
        host: String,
        resume: divider_client::history::Resume,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = crate::remote::connected_client(&host) else {
            window.push_notification(
                Notification::error(format!(
                    "Could not resume on {}: not connected",
                    host_label(&host)
                )),
                cx,
            );
            return;
        };
        let params = divider_client::CreateParams {
            name: None,
            command: resume.argv,
            cwd: Some(resume.cwd),
            cols: 120,
            rows: 32,
        };
        let rx = files_ui::run(async move { client.create_session(params).await });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = rx.await else { return };
            let _ = this.update_in(cx, |ws, window, cx| match result {
                Ok(info) => ws.add_attached(&host, &info.id.to_string(), window, cx),
                Err(e) => window.push_notification(
                    Notification::error(format!(
                        "Could not resume on {}: {}",
                        host_label(&host),
                        history_ui::error_text(&e)
                    )),
                    cx,
                ),
            });
        })
        .detach();
    }

    /// "Record history" in a pane menu: `session.record`, then the row follows.
    fn set_record(
        &mut self,
        host: String,
        session: u64,
        record: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = crate::remote::connected_client(&host) else {
            return;
        };
        let rx =
            files_ui::run(async move { client.session_record(&session.to_string(), record).await });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = rx.await else { return };
            let _ = this.update_in(cx, |ws, window, cx| match result {
                Ok(now) => {
                    let key = RowKey::Session {
                        host: host.clone(),
                        id: session,
                    };
                    ws.roster.update(cx, |state, cx| {
                        state.roster.set_record(&key, now);
                        cx.notify();
                    });
                    ws.sync(cx);
                }
                Err(divider_client::Error::Rpc(e))
                    if e.code == divider_client::code::HISTORY_OFF =>
                {
                    ws.history_off.insert(host.clone());
                    for pane in &ws.panes {
                        if pane.read(cx).kind() == &SourceKind::Remote(host.clone()) {
                            pane.update(cx, |p, cx| p.set_history_off(true, cx));
                        }
                    }
                    window.push_notification(
                        Notification::info(crate::history::history_off_text(&host_label(&host))),
                        cx,
                    );
                }
                Err(e) => {
                    window.push_notification(Notification::error(history_ui::error_text(&e)), cx)
                }
            });
        })
        .detach();
    }

    /// Asks, then `history.forget`s `target` on `host`.
    fn forget_history(
        &mut self,
        host: String,
        target: divider_client::history::ForgetTarget,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let label = name.clone();
        let host_for = host.clone();
        let forget = Rc::new(move |window: &mut Window, cx: &mut App| {
            let Some(client) = crate::remote::connected_client(&host_for) else {
                return;
            };
            let target = target.clone();
            let rx = files_ui::run(async move { client.history_forget(target).await });
            let handle = window.window_handle();
            let name = label.clone();
            cx.spawn(async move |cx| {
                let Ok(result) = rx.await else { return };
                let _ = handle.update(cx, |_, window, cx| {
                    let note = match result {
                        Ok(r) => Notification::info(format!(
                            "Forgot {name} ({})",
                            crate::files::human_size(r.bytes)
                        )),
                        Err(e) => Notification::error(format!(
                            "Cannot forget {name}: {}",
                            history_ui::error_text(&e)
                        )),
                    };
                    window.push_notification(note, cx);
                });
            })
            .detach();
        });
        history_ui::confirm_forget(&name, &host, forget, window, cx);
    }

    /// Rows for panes that are not daemon sessions (replays).
    fn refresh_pane_rows(&mut self, cx: &mut Context<Self>) {
        let rows: Vec<Row> = self
            .panes
            .iter()
            .filter_map(|pane| {
                let p = pane.read(cx);
                if !matches!(p.kind(), SourceKind::Replay(_)) {
                    return None;
                }
                let opened = self.opened.get(&pane.entity_id()).copied().unwrap_or(0);
                Some(Row::for_pane(
                    pane.entity_id().as_u64(),
                    &p.label(cx),
                    "replay",
                    opened,
                ))
            })
            .collect();
        self.roster.update(cx, |state, cx| {
            state.roster.set_panes(rows);
            cx.notify();
        });
    }

    // ----- panes ------------------------------------------------------------------------------

    /// Opens the pane showing `key`: an open pane is selected; otherwise the session is attached
    /// (live) or its demo screen opened (demo). A cached row of a host that is not connected
    /// opens the host's attach picker with that session preselected.
    pub fn open_row(&mut self, key: &RowKey, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.shown_keys(cx);
        match hosts_flow::open_target(&open, key) {
            OpenTarget::Focus(index) => {
                let pane = self.panes[index].clone();
                self.focus_pane(&pane, window, cx);
                if let RowKey::Session { host, .. } = key {
                    self.touch(host);
                }
            }
            _ if self.kind == Kind::Demo => {
                let row = self.roster.read(cx).roster.get(key).cloned();
                if let Some(row) = row {
                    let pane = cx.new(|cx| TerminalPane::demo(&row, window, cx));
                    self.add_pane(pane, window, cx);
                }
            }
            OpenTarget::Attach { host, id } => {
                let cached = self
                    .roster
                    .read(cx)
                    .roster
                    .get(key)
                    .is_some_and(|r| r.cached);
                if cached {
                    self.open_picker(&host, Some(id), window, cx);
                } else {
                    self.add_attached(&host, &id.to_string(), window, cx);
                }
            }
            OpenTarget::Nothing => {}
        }
        if self.kind == Kind::Demo {
            // Live rows learn "seen" from the daemon once the focused pane reports it.
            self.roster.update(cx, |state, cx| {
                state.roster.mark_seen(key);
                cx.notify();
            });
        }
    }

    /// The attach picker of `host` (an owner action: a host that is not connected gets one
    /// attempt that may prompt); `preselect` is a session opened from a cached row.
    pub fn open_picker(
        &mut self,
        host: &str,
        preselect: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.kind == Kind::Live {
            let state = self.roster.read(cx).roster.host_state(host);
            match hosts_flow::owner_step(&state, self.watchers.contains_key(host)) {
                OwnerStep::Watch(policy) => self.watch(host, policy, cx),
                OwnerStep::Command(command) => self.host_command(host, command, cx),
                OwnerStep::Nothing => {}
            }
        }
        hosts_view::open_picker(
            cx.entity().downgrade(),
            self.roster.clone(),
            host.to_owned(),
            preselect,
            window,
            cx,
        );
    }

    /// The Hosts view (title bar, palette, status line, empty state).
    fn open_hosts_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        hosts_view::open(cx.entity().downgrade(), self.roster.clone(), window, cx);
    }

    /// Focuses `pane`'s terminal (the card gets the catch-light, the tab turns active).
    fn focus_pane(
        &mut self,
        pane: &Entity<TerminalPane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = Some(pane.entity_id());
        self.active_panel = Some(PanelId::from(pane.entity_id()));
        pane.read(cx).focus_handle(cx).focus(window, cx);
        self.sync(cx);
    }

    /// The focused card's tab-group node in the dock.
    fn focused_node(&self, cx: &App) -> Option<NodeId> {
        let id = self.selected?;
        self.dock
            .read(cx)
            .layout(DockPlacement::Center)?
            .find_panel_node(PanelId::from(id))
    }

    /// Adds a pane with a new session on `host` (FR-007a). The pane's own first attempt may
    /// prompt (owner action); the host's watcher never does.
    pub fn add_remote(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        let host = host.trim().to_owned();
        if host.is_empty() {
            return;
        }
        let (status, statuses) = smol::channel::unbounded();
        let source = RemoteSource::new(host.clone(), self.prompter(), status);
        let pane = cx.new(|cx| TerminalPane::remote(&host, source, statuses, window, cx));
        self.add_pane(pane, window, cx);
        self.watch(&host, PromptPolicy::Never, cx);
        self.touch(&host);
    }

    /// Adds a pane attached to the existing `session` on `host`.
    pub fn add_attached(
        &mut self,
        host: &str,
        session: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (status, statuses) = smol::channel::unbounded();
        let source = RemoteSource::new(host, self.prompter(), status).attach_to(session);
        let pane = cx.new(|cx| TerminalPane::remote(host, source, statuses, window, cx));
        self.add_pane(pane, window, cx);
        self.watch(host, PromptPolicy::Never, cx);
        self.touch(host);
    }

    /// At start: a pane for every session on `host` that no client is attached to (spec 006
    /// US3: sessions outlive the app), or a new session when there is none.
    pub fn reopen(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        let host = host.to_owned();
        self.watch(&host, PromptPolicy::Initial, cx);
        let (tx, rx) = smol::channel::bounded(1);
        let (query, prompter) = (host.clone(), self.prompter());
        crate::remote::runtime().spawn(async move {
            let _ = tx
                .send(crate::remote::detached_sessions(&query, prompter).await)
                .await;
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(result) = rx.recv().await else {
                return;
            };
            let _ = this.update_in(cx, |ws, window, cx| match result {
                Ok(ids) if !ids.is_empty() => {
                    for id in ids {
                        ws.add_attached(&host, &id, window, cx);
                    }
                }
                Ok(_) => ws.add_remote(&host, window, cx),
                Err(error) => {
                    window.push_notification(format!("{}: {error}", host_label(&host)), cx);
                }
            });
        })
        .detach();
    }

    /// Adds `pane` beside the focused card (alternating right and below, so repeated opens
    /// bisect the space) and focuses it.
    pub fn add_pane(
        &mut self,
        pane: Entity<TerminalPane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placement = if self.panes.len() % 2 == 1 {
            Placement::Right
        } else {
            Placement::Bottom
        };
        self.insert_pane(pane, placement, window, cx);
    }

    /// Adds `pane` as a new card split off the focused one (`placement` side). Every card is
    /// its own tab group, so no tab strip appears inside cards.
    fn insert_pane(
        &mut self,
        pane: Entity<TerminalPane>,
        placement: Placement,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let anchor = self.focused_node(cx);
        self.track(&pane, window, cx);
        self.panes.push(pane.clone());
        let panel = panel_handle(pane.clone());
        let id = PanelId::from(pane.entity_id());
        let first = self.panes.len() == 1;
        self.dock.update(cx, |dock, cx| {
            if first {
                let layout = DockLayout::tabs().panel_view(panel, cx);
                dock.set_center(layout, window, cx);
                return;
            }
            dock.add_panel_view(panel, DockPlacement::Center, None, window, cx);
            let node = anchor.or_else(|| {
                dock.layout(DockPlacement::Center)
                    .map(|tree| tree.root().id())
            });
            if let Some(node) = node {
                dock.move_panel(
                    id,
                    InsertTarget::Split {
                        node,
                        placement,
                        size: None,
                    },
                    window,
                    cx,
                );
            }
        });
        self.refresh_pane_rows(cx);
        self.focus_pane(&pane, window, cx);
    }

    /// Bookkeeping for a new pane: open time, focus tracking, the pane's own requests.
    fn track(&mut self, pane: &Entity<TerminalPane>, window: &mut Window, cx: &mut Context<Self>) {
        self.opened.insert(pane.entity_id(), now_ms());
        let id = pane.entity_id();
        let terminal = pane.read(cx).terminal().clone();
        let weak_pane = pane.downgrade();
        self._pane_subscriptions.push(cx.subscribe_in(
            &terminal,
            window,
            move |this, _, event: &TerminalEvent, window, cx| match event {
                TerminalEvent::Focused if this.selected != Some(id) => {
                    this.selected = Some(id);
                    this.active_panel = Some(PanelId::from(id));
                    this.sync(cx);
                }
                TerminalEvent::OpenFile(url) => {
                    let host = weak_pane.upgrade().and_then(|p| match p.read(cx).kind() {
                        SourceKind::Remote(host) => Some(host.clone()),
                        _ => None,
                    });
                    if let Some(host) = host {
                        this.open_file_link(&host, url, window, cx);
                    }
                }
                _ => {}
            },
        ));
        if let SourceKind::Remote(host) = pane.read(cx).kind()
            && self.history_off.contains(host)
        {
            pane.update(cx, |p, cx| p.set_history_off(true, cx));
        }
        self._pane_subscriptions.push(cx.subscribe_in(
            pane,
            window,
            |this, pane, event: &PaneEvent, window, cx| match event {
                PaneEvent::Close => this.close_pane(pane.entity_id(), window, cx),
                PaneEvent::SignIn(host) => this.host_command(host, HostCommand::SignIn, cx),
                PaneEvent::ShowPorts(name) => {
                    this.open_ports_view(Some(name.clone()), window, cx);
                }
                PaneEvent::SearchHistory | PaneEvent::Record(_) | PaneEvent::ForgetHistory => {
                    let Some(RowKey::Session { host, id }) = pane.read(cx).session_key() else {
                        return;
                    };
                    let name = this
                        .roster
                        .read(cx)
                        .roster
                        .get(&RowKey::Session {
                            host: host.clone(),
                            id,
                        })
                        .map_or_else(|| pane.read(cx).label(cx).to_string(), Row::display_name);
                    match event {
                        PaneEvent::SearchHistory => {
                            let Some(client) = crate::remote::connected_client(&host) else {
                                return;
                            };
                            let only = crate::history::OnlySource {
                                source: divider_client::history::SourceId::session(
                                    &client.lineage(),
                                    id,
                                ),
                                host,
                                name,
                            };
                            this.search_history(Some(only), window, cx);
                        }
                        PaneEvent::Record(on) => this.set_record(host, id, *on, window, cx),
                        _ => {
                            let target =
                                divider_client::history::ForgetTarget::Session(id.to_string());
                            this.forget_history(host, target, name, window, cx);
                        }
                    }
                }
            },
        ));
    }

    /// Closes the pane `id`: its session keeps running on the host (constitution I).
    fn close_pane(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.panes.iter().position(|p| p.entity_id() == id) else {
            return;
        };
        let pane = self.panes.remove(index);
        self.opened.remove(&id);
        self.dock
            .update(cx, |dock, cx| dock.remove_panel(pane.clone(), window, cx));
        pane.update(cx, |pane, cx| {
            pane.terminal().update(cx, |t, cx| t.close(cx))
        });
        self.refresh_pane_rows(cx);
        let next = self
            .panes
            .get(index.min(self.panes.len().saturating_sub(1)))
            .cloned();
        match next {
            Some(next) => self.focus_pane(&next, window, cx),
            None => {
                self.selected = None;
                self.sync(cx);
            }
        }
    }

    /// Splits the focused card with a new pane on the same host (demo: the next unopened row).
    fn split(&mut self, placement: Placement, window: &mut Window, cx: &mut Context<Self>) {
        let focused = self
            .selected
            .and_then(|id| self.panes.iter().find(|p| p.entity_id() == id))
            .map(|p| p.read(cx).kind().clone());
        let pane = match focused {
            _ if self.kind == Kind::Demo => {
                let open: Vec<RowKey> = self.panes.iter().map(|p| Self::key_of(p, cx)).collect();
                let row = self
                    .roster
                    .read(cx)
                    .roster
                    .palette_order()
                    .into_iter()
                    .find(|r| !open.contains(&r.key))
                    .cloned();
                let Some(row) = row else { return };
                cx.new(|cx| TerminalPane::demo(&row, window, cx))
            }
            Some(SourceKind::Remote(host)) => {
                let (status, statuses) = smol::channel::unbounded();
                let source = RemoteSource::new(host.clone(), self.prompter(), status);
                self.touch(&host);
                cx.new(|cx| TerminalPane::remote(&host, source, statuses, window, cx))
            }
            _ => {
                let (status, statuses) = smol::channel::unbounded();
                let source = RemoteSource::new("local", self.prompter(), status);
                self.watch("local", PromptPolicy::Initial, cx);
                self.touch("local");
                cx.new(|cx| TerminalPane::remote("local", source, statuses, window, cx))
            }
        };
        self.insert_pane(pane, placement, window, cx);
    }

    /// Moves focus to the nearest terminal card in `dir` from the focused one.
    fn move_focus(&mut self, dir: Dir, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = self.selected else {
            return;
        };
        let rects: Vec<(u64, panes::Rect)> = self
            .panes
            .iter()
            .map(|p| {
                (
                    p.entity_id().as_u64(),
                    dock_chrome::rect(p.read(cx).bounds()),
                )
            })
            .collect();
        let target = panes::neighbour(&rects, current.as_u64(), dir)
            .and_then(|id| self.panes.iter().find(|p| p.entity_id().as_u64() == id))
            .cloned();
        if let Some(pane) = target {
            self.focus_pane(&pane, window, cx);
        }
    }

    /// The dock card with keyboard focus, else the one last focused.
    fn focused_panel(&self, window: &Window, cx: &App) -> Option<PanelId> {
        let dock = self.dock.read(cx);
        let tree = dock.layout(DockPlacement::Center)?;
        tree.panels()
            .find(|id| {
                dock.panel(*id)
                    .is_some_and(|view| view.focus_handle(cx).contains_focused(window, cx))
            })
            .or_else(|| {
                self.editor_cards
                    .iter()
                    .find(|c| c.read(cx).outer_focus().contains_focused(window, cx))
                    .map(|c| PanelId::from(c.entity_id()))
            })
            .or_else(|| self.active_panel.filter(|id| tree.contains_panel(*id)))
    }

    /// Ctrl+Shift+Enter: the focused card fills the dock area, or the zoom ends.
    fn toggle_zoom(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let node = self.focused_panel(window, cx).and_then(|panel| {
            self.dock
                .read(cx)
                .layout(DockPlacement::Center)?
                .find_panel_node(panel)
        });
        self.dock.update(cx, |dock, cx| {
            if dock.is_zoomed() {
                dock.set_zoomed_out(window, cx);
            } else if let Some(node) = node {
                dock.set_zoomed_in(node, window, cx);
            }
        });
    }

    /// Alt+Shift+arrow: the focused card's border moves one step that way.
    fn resize_pane(&mut self, dir: Dir, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.focused_panel(window, cx) else {
            return;
        };
        let edit = {
            let dock = self.dock.read(cx);
            dock.layout(DockPlacement::Center).and_then(|tree| {
                let leaf = tree.find_panel_node(panel)?;
                let (split, border) =
                    panes::resize_target(&plain(tree.root()), leaf.as_u64(), dir)?;
                let split = tree
                    .node_ids()
                    .into_iter()
                    .find(|id| id.as_u64() == split)?;
                let sizes = dock_chrome::child_sizes(dock, &self.geometry.borrow(), split)?;
                let step = if dir.forward() {
                    panes::RESIZE_STEP
                } else {
                    -panes::RESIZE_STEP
                };
                let sizes = panes::move_border(&sizes, border, step, panes::MIN_PANE);
                Some((split, sizes.into_iter().map(px).collect::<Vec<_>>()))
            })
        };
        let Some((split, sizes)) = edit else {
            return;
        };
        self.dock.update(cx, |dock, cx| {
            dock.set_zoomed_out(window, cx);
            dock.set_split_sizes(split, sizes, window, cx);
        });
    }

    /// Ctrl+Alt+arrow: the focused card and its neighbour that way trade places (sizes stay
    /// with the places); focus stays on the card.
    fn swap_pane(&mut self, dir: Dir, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.focused_panel(window, cx) else {
            return;
        };
        let layout = {
            let dock = self.dock.read(cx);
            let geometry = self.geometry.borrow();
            dock.layout(DockPlacement::Center).and_then(|tree| {
                let from = tree.find_panel_node(panel)?;
                let groups: Vec<(u64, panes::Rect)> = tree
                    .node_ids()
                    .into_iter()
                    .filter(|id| {
                        tree.find_node(*id)
                            .is_some_and(|n| matches!(n.kind(), PaneRef::Tabs { .. }))
                    })
                    .filter_map(|id| {
                        Some((id.as_u64(), dock_chrome::rect(*geometry.groups.get(&id)?)))
                    })
                    .collect();
                let to = panes::neighbour(&groups, from.as_u64(), dir)?;
                let to = tree.node_ids().into_iter().find(|id| id.as_u64() == to)?;
                Some(rebuild(tree.root(), tree, (from, to), dock, &geometry, cx))
            })
        };
        let Some(layout) = layout else {
            return;
        };
        self.dock.update(cx, |dock, cx| {
            dock.set_zoomed_out(window, cx);
            dock.set_center(layout, window, cx);
        });
        let view = self.dock.read(cx).panel(panel).cloned();
        if let Some(view) = view {
            view.focus_handle(cx).focus(window, cx);
        }
    }

    /// The button or the palette: the sidebar card hides or shows.
    fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_visible = !self.sidebar_visible;
        self.save_sides(window, cx);
        cx.notify();
    }

    /// A side card's edge dragged to window x `x`: its width follows (clamped).
    fn drag_side(&mut self, side: Side, x: f32, window: &mut Window, cx: &mut Context<Self>) {
        match side {
            Side::Sidebar => {
                let w = panes::edge_width(x, GAP, SIDEBAR_WIDTH_MIN, SIDEBAR_WIDTH_MAX);
                if w == self.sidebar_width {
                    return;
                }
                self.sidebar_width = w;
                self.sidebar.update(cx, |s, cx| {
                    s.width = f32::from(w);
                    cx.notify();
                });
            }
            Side::Explorer => {
                let start = if self.sidebar_visible {
                    GAP + f32::from(self.sidebar_width) + GAP
                } else {
                    GAP
                };
                let w = panes::edge_width(x, start, EXPLORER_WIDTH_MIN, EXPLORER_WIDTH_MAX);
                if w == self.explorer_width {
                    return;
                }
                self.explorer_width = w;
                self.explorer.update(cx, |e, cx| {
                    e.width = f32::from(w);
                    cx.notify();
                });
            }
        }
        cx.notify();
        if self.kind == Kind::Live {
            // Written once the drag has been still for half a second.
            self.side_save = Some(cx.spawn_in(window, async move |this, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                let _ = this.update_in(cx, |ws, window, cx| ws.save_sides(window, cx));
            }));
        }
    }

    /// The side cards' visibility and widths into `desktop.json` (normal use only).
    fn save_sides(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.kind != Kind::Live {
            return;
        }
        let mut settings = Settings::load();
        settings.sidebar.visible = self.sidebar_visible;
        settings.sidebar.width = self.sidebar_width;
        settings.explorer.visible = self.explorer_visible;
        settings.explorer.width = self.explorer_width;
        if let Err(error) = settings.save() {
            window.push_notification(format!("Setting not saved: {error}"), cx);
        }
    }

    /// Replaces every pane with `panes` laid out `columns` wide (the benchmark): the same dock
    /// split tree, built in one step.
    pub fn set_grid(
        &mut self,
        panes: Vec<Entity<TerminalPane>>,
        columns: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for old in &self.panes {
            old.update(cx, |pane, cx| {
                pane.terminal().update(cx, |t, cx| t.close(cx));
            });
        }
        self.opened.clear();
        self._pane_subscriptions.clear();
        for pane in &panes {
            self.track(pane, window, cx);
        }
        self.panes = panes;
        self.selected = self.panes.first().map(Entity::entity_id);
        let layout = grid_layout(&self.panes, columns.max(1), cx);
        self.dock
            .update(cx, |dock, cx| dock.set_center(layout, window, cx));
        self.refresh_pane_rows(cx);
        self.sync(cx);
    }

    /// "+": a session on this computer's daemon.
    fn new_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_remote("local", window, cx);
    }

    fn open_replay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open replay".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.add_replay(&path, window, cx);
            });
        })
        .detach();
    }

    /// Adds a pane replaying `path`; a file that cannot be opened is reported in a pane-less
    /// notification instead of crashing.
    pub fn add_replay(
        &mut self,
        path: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match crate::replay::Recording::open(path) {
            Ok(_) => {
                let path = path.to_owned();
                let pane = cx.new(|cx| {
                    TerminalPane::replay_file(&path, window, cx).expect("the file was just opened")
                });
                self.add_pane(pane, window, cx);
            }
            Err(error) => {
                window.push_notification(format!("Cannot open {}: {error}", path.display()), cx);
            }
        }
    }

    /// A palette command.
    pub fn run_command(
        &mut self,
        command: PaletteCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match command {
            PaletteCommand::NewLocal => self.new_shell(window, cx),
            PaletteCommand::Hosts => self.open_hosts_view(window, cx),
            PaletteCommand::OpenReplay => self.open_replay(window, cx),
            PaletteCommand::SplitRight => self.split(Placement::Right, window, cx),
            PaletteCommand::SplitDown => self.split(Placement::Bottom, window, cx),
            PaletteCommand::ClosePane => {
                if let Some(id) = self.selected {
                    self.close_pane(id, window, cx);
                }
            }
            PaletteCommand::Glass => self.open_glass_dialog(window, cx),
            PaletteCommand::Keys => self.open_keys(window, cx),
            PaletteCommand::NewInProject => self.open_new_in_project(window, cx),
            PaletteCommand::Updates => self.open_updates(window, cx),
            PaletteCommand::CheckUpdates => {
                self.check_for_updates(window, cx);
                self.open_updates(window, cx);
            }
            PaletteCommand::RestartToUpdate => self.restart_to_update(window, cx),
            PaletteCommand::Usage => palette_view::open_usage(self.roster.clone(), window, cx),
            PaletteCommand::GoToFile => files_ui::open_quick(self.explorer.clone(), window, cx),
            PaletteCommand::SearchFiles => self.show_search(window, cx),
            PaletteCommand::ToggleFiles => self.toggle_explorer(window, cx),
            PaletteCommand::ToggleSidebar => self.toggle_sidebar(window, cx),
            PaletteCommand::ZoomPane => self.toggle_zoom(window, cx),
            PaletteCommand::ResizePane(dir) => self.resize_pane(dir, window, cx),
            PaletteCommand::SwapPane(dir) => self.swap_pane(dir, window, cx),
            PaletteCommand::ShowChanges => self.show_changes(window, cx),
            PaletteCommand::RefreshChanges => {
                self.explorer.update(cx, |e, cx| e.refresh_changes(cx));
            }
            PaletteCommand::Editor(EditorCommand::ShowProblems) => self.show_problems(window, cx),
            PaletteCommand::Editor(EditorCommand::SaveAll) => {
                for c in self.editor_cards.clone() {
                    c.update(cx, |c, cx| c.save_all(window, cx));
                }
            }
            PaletteCommand::Editor(command) => {
                let card = self
                    .card_focus
                    .iter()
                    .rev()
                    .find_map(|id| self.editor_cards.iter().find(|c| c.entity_id() == *id))
                    .cloned();
                match card {
                    Some(card) => card.update(cx, |c, cx| c.command(command, window, cx)),
                    None => window.push_notification(Notification::info("Open a file first"), cx),
                }
            }
            PaletteCommand::ImagePasteKeys => {
                let on = !crate::paste::image_paste_keys();
                crate::paste::set_image_paste_keys(on);
                if self.kind == Kind::Live {
                    let settings = Settings {
                        image_paste_keys: on,
                        ..Settings::load()
                    };
                    if let Err(error) = settings.save() {
                        window.push_notification(format!("Setting not saved: {error}"), cx);
                    }
                }
            }
            PaletteCommand::Ports => self.open_ports_view(None, window, cx),
            PaletteCommand::PortsAutoForward => {
                self.set_ports_auto(!crate::ports::auto_forward(), window, cx);
            }
            PaletteCommand::SearchHistory => self.search_history(None, window, cx),
            PaletteCommand::NewLocalUnrecorded => {
                let (status, statuses) = smol::channel::unbounded();
                let source = RemoteSource::new("local", self.prompter(), status).unrecorded();
                let pane = cx.new(|cx| TerminalPane::remote("local", source, statuses, window, cx));
                self.add_pane(pane, window, cx);
                self.watch("local", PromptPolicy::Never, cx);
            }
            PaletteCommand::NewTask => self.open_new_task(None, window, cx),
            PaletteCommand::TrackerAccounts => {
                if self.vault_available(window, cx) {
                    task_ui::accounts::open(self.vault.clone(), self.prompter(), window, cx);
                }
            }
        }
    }

    // ----- overlays ---------------------------------------------------------------------------

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if window.has_active_dialog(cx) {
            window.close_dialog(cx);
            return;
        }
        let rows: Vec<Row> = self
            .roster
            .read(cx)
            .roster
            .palette_order()
            .into_iter()
            .cloned()
            .collect();
        let (hosts, key_hosts, task_hosts) = if self.kind == Kind::Demo {
            (Vec::new(), Vec::new(), Vec::new())
        } else {
            let key_hosts = crate::remote::connected_hosts()
                .into_iter()
                .map(|h| {
                    let label = host_label(&h);
                    (h, label)
                })
                .collect();
            let (ready, old) = task_ui::task_hosts();
            let task_hosts = ready
                .into_iter()
                .map(|h| (h, true))
                .chain(old.into_iter().map(|h| (h, false)))
                .map(|(h, ok)| {
                    let label = host_label(&h);
                    (h, label, ok)
                })
                .collect();
            let roster = &self.roster.read(cx).roster;
            let hosts = divider_client::hosts()
                .into_iter()
                .map(|entry| {
                    let state = roster.host_state(&entry.address.to_string());
                    (entry, state)
                })
                .collect();
            (hosts, key_hosts, task_hosts)
        };
        let mut updates = vec![("Updates…", PaletteCommand::Updates)];
        if self.kind == Kind::Live {
            if self.updates.settings.source.is_some() {
                updates.push(("Check for updates", PaletteCommand::CheckUpdates));
            }
            if matches!(self.updates.state, UpdateState::Ready { .. }) {
                updates.push(("Restart to update", PaletteCommand::RestartToUpdate));
            }
        }
        palette_view::open(
            cx.entity().downgrade(),
            rows,
            hosts,
            key_hosts,
            task_hosts,
            updates,
            window,
            cx,
        );
    }

    // ----- tasks from issues (spec 020) -------------------------------------------------------

    /// `New task from issue…`; `host` preselects a host.
    pub fn open_new_task(
        &mut self,
        host: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.vault_available(window, cx) {
            return;
        }
        let repos: Vec<(String, String)> = self
            .roster
            .read(cx)
            .roster
            .palette_order()
            .into_iter()
            .filter_map(|row| match &row.key {
                RowKey::Session { host, .. } if !row.cwd.is_empty() => {
                    Some((host.clone(), row.cwd.clone()))
                }
                _ => None,
            })
            .collect();
        task_ui::open_new_task(
            cx.entity().downgrade(),
            self.vault.clone(),
            self.prompter(),
            host,
            repos,
            window,
            cx,
        );
    }

    /// `Tasks on <host>…`.
    pub fn open_tasks(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.vault_available(window, cx) {
            return;
        }
        task_ui::tasks_view::open(
            cx.entity().downgrade(),
            self.vault.clone(),
            self.prompter(),
            host.to_owned(),
            window,
            cx,
        );
    }

    /// The write-back problems of `host`'s tasks not notified yet (once per task and state).
    pub fn watch_write_back(
        &mut self,
        host: &str,
        tasks: &[divider_client::task::TaskInfo],
    ) -> Vec<crate::tasks_flow::WriteBackNote> {
        self.write_back.changes(host, tasks)
    }

    /// `task.list` of every connected host with tasks, for the write-back notifications.
    fn poll_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for host in task_ui::task_hosts().0 {
            let (h, prompter) = (host.clone(), self.prompter());
            let rx = vault_ui::on_runtime(async move {
                crate::remote::client_for(&h, PromptPolicy::Never, prompter)
                    .await?
                    .task_list(false)
                    .await
            });
            cx.spawn_in(window, async move |this, cx| {
                let Ok(Ok(tasks)) = rx.recv().await else {
                    return;
                };
                let _ = this.update_in(cx, |ws, window, cx| {
                    let notes = ws.watch_write_back(&host, &tasks);
                    task_ui::notify_write_back(cx.entity().downgrade(), notes, window, cx);
                });
            })
            .detach();
        }
    }

    /// `task.arm` with this machine's vault tokens for the accounts whose tasks on `host` wait
    /// for a credential (after connecting and after every unlock; contracts/desktop.md).
    fn arm_host(&mut self, host: &str, cx: &mut Context<Self>) {
        if self.kind != Kind::Live || !self.vault.read(cx).is_unlocked() {
            return;
        }
        if !crate::remote::connected_client(host).is_some_and(|c| c.has_tasks()) {
            return;
        }
        let (h, prompter) = (host.to_owned(), self.prompter());
        let rx = vault_ui::on_runtime(async move {
            crate::remote::client_for(&h, PromptPolicy::Never, prompter)
                .await?
                .task_list(false)
                .await
        });
        let host = host.to_owned();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(tasks)) = rx.recv().await else {
                return;
            };
            let ids = divider_client::trackers::needs_arming(&tasks);
            if ids.is_empty() {
                return;
            }
            let Ok(trackers) = divider_client::trackers::Trackers::load() else {
                return;
            };
            let _ = this.update(cx, |ws, cx| {
                let auths = vault_ui::use_vault(&ws.vault, cx, |v| {
                    divider_client::trackers::arm_auths(&trackers, v, &host, &ids)
                })
                .unwrap_or_default();
                if auths.is_empty() {
                    return;
                }
                let (h, prompter) = (host.clone(), ws.prompter());
                crate::remote::runtime().spawn(async move {
                    if let Ok(c) =
                        crate::remote::client_for(&h, PromptPolicy::Never, prompter).await
                    {
                        for auth in auths {
                            let _ = c.task_arm(auth, None).await;
                        }
                    }
                });
            });
        })
        .detach();
    }

    // ----- key vault (spec 010) ---------------------------------------------------------------

    /// Keys need the owner's own vault: the demo and the benchmark have none.
    fn vault_available(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.kind == Kind::Live {
            return true;
        }
        window.push_notification("Keys are not available in the demo or the benchmark", cx);
        false
    }

    /// `Keys…`: the vault manager.
    pub fn open_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.vault_available(window, cx) {
            vault_ui::open_manager(self.vault.clone(), self.prompter(), window, cx);
        }
    }

    /// `New session in project…`: project, command and keys in one dialog.
    pub fn open_new_in_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.vault_available(window, cx) {
            return;
        }
        let mut suggestions: Vec<String> = Vec::new();
        for row in self.roster.read(cx).roster.palette_order() {
            let session = matches!(row.key, RowKey::Session { .. });
            if session && row.agent != "shell" && !suggestions.contains(&row.agent) {
                suggestions.push(row.agent.clone());
            }
        }
        suggestions.truncate(5);
        vault_ui::open_new_session(
            cx.entity().downgrade(),
            self.vault.clone(),
            self.prompter(),
            suggestions,
            window,
            cx,
        );
    }

    /// `Session keys on <host>…`: the host's grants (revoke) and audit log.
    pub fn open_session_keys(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.vault_available(window, cx) {
            return;
        }
        let names: Vec<(u64, String)> = self
            .roster
            .read(cx)
            .roster
            .palette_order()
            .into_iter()
            .filter_map(|row| match &row.key {
                RowKey::Session { host: h, id } if h == host => Some((*id, row.title())),
                _ => None,
            })
            .collect();
        vault_ui::open_session_keys(host.to_owned(), names, self.prompter(), window, cx);
    }

    /// Adds a pane with a new session on `host` in the project `folder`, given `grants`.
    pub fn add_project_session(
        &mut self,
        host: &str,
        folder: &str,
        command: Vec<String>,
        grants: Vec<Grant>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (status, statuses) = smol::channel::unbounded();
        let source = RemoteSource::new(host, self.prompter(), status)
            .in_folder(folder)
            .with_command(command)
            .with_grants(grants);
        let pane = cx.new(|cx| TerminalPane::remote(host, source, statuses, window, cx));
        self.add_pane(pane, window, cx);
        self.watch(host, PromptPolicy::Never, cx);
        self.touch(host);
    }

    /// Glass opacity (contract "Settings"): the terminal layer 70–100 %, chrome follows.
    fn open_glass_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let opacity = self.opacity.clone();
        let available = !self.force_opaque && platform::glass_available();
        window.open_dialog(cx, move |dialog, _, cx| {
            let look = Look::get(cx).clone();
            let value = opacity.read(cx).value().end();
            let note = if available {
                "Terminal layer; the title bar and sidebar follow. Text stays above the contrast floor."
            } else {
                "Transparency effects are off, so the window is solid."
            };
            overlay_dialog(dialog, cx)
                .title("Glass opacity")
                .w(px(380.))
                .child(
                    v_flex()
                        .gap(px(12.))
                        .child(
                            h_flex()
                                .justify_between()
                                .text_size(px(TEXT_BODY))
                                .child("Terminal layer")
                                .child(
                                    div()
                                        .text_color(look.muted)
                                        .child(format!("{value:.0} %")),
                                ),
                        )
                        .child(Slider::new(&opacity).disabled(!available))
                        .child(
                            div()
                                .text_size(px(TEXT_SMALL))
                                .text_color(look.muted)
                                .child(note),
                        ),
                )
        });
    }

    // ----- updates (spec 013) -------------------------------------------------------------------

    pub fn updates(&self) -> &Updates {
        &self.updates
    }

    pub fn update_settings(&self) -> &UpdateSettings {
        &self.updates.settings
    }

    /// Started by the launcher after it rolled back from `version`.
    pub fn set_rolled_back(&mut self, version: Option<String>) {
        self.updates.rolled_back = version;
    }

    /// After the main window's first frame: confirm this start to the launcher, clean up old
    /// versions in the background, report a rollback, start the update schedule.
    fn first_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.updates.schedule.first_frame(now_ms());
        if let Some(install) = self.updates.install.clone() {
            updater::confirm(&install);
            cx.background_spawn(async move { updater::cleanup(&install) })
                .detach();
        }
        if let Some(failed) = self.updates.rolled_back.take() {
            let workspace = cx.entity().downgrade();
            let note = Notification::new()
                .message(updater::rolled_back_notification(
                    &failed,
                    divider_client::version::VERSION,
                ))
                .action(move |_, _, _| {
                    let workspace = workspace.clone();
                    Button::new("update-rolled-back")
                        .label("Updates…")
                        .on_click(move |_, window, cx| {
                            let _ = workspace.update(cx, |ws, cx| ws.open_updates(window, cx));
                        })
                });
            window.push_notification(note, cx);
        }
        let tick = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(UPDATE_TICK).await;
                let alive = this.update_in(cx, |ws, window, cx| {
                    let s = &ws.updates.settings;
                    if ws
                        .updates
                        .schedule
                        .due(now_ms(), s.auto_check, s.source.is_some())
                    {
                        ws.check_for_updates(window, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        self._tasks.push(tick);
    }

    /// The Updates panel.
    pub fn open_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        updates_view::open(cx.entity(), window, cx);
    }

    /// Saves `desktop.json` with `change` applied to `updates`.
    fn save_update_settings(
        &mut self,
        change: impl FnOnce(&mut UpdateSettings),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        change(&mut self.updates.settings);
        if self.kind == Kind::Live {
            let settings = Settings {
                updates: self.updates.settings.clone(),
                ..Settings::load()
            };
            if let Err(error) = settings.save() {
                window.push_notification(format!("Update setting not saved: {error}"), cx);
            }
        }
        cx.notify();
    }

    /// The panel's source field was committed.
    pub fn set_update_source(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let source = (!text.is_empty()).then(|| text.to_owned());
        let changed = source != self.updates.settings.source;
        let saved = source.clone();
        self.save_update_settings(|s| s.source = saved, window, cx);
        match source {
            None => {
                if !self.updates.state.busy()
                    && !matches!(self.updates.state, UpdateState::Ready { .. })
                {
                    self.updates.state = UpdateState::NoSource;
                }
            }
            Some(_) if changed => self.check_for_updates(window, cx),
            Some(_) => {}
        }
        cx.notify();
    }

    pub fn set_update_channel(
        &mut self,
        channel: divider_client::update::Channel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if channel == self.updates.settings.channel {
            return;
        }
        self.save_update_settings(|s| s.channel = channel, window, cx);
        if self.updates.settings.source.is_some() {
            self.check_for_updates(window, cx);
        }
    }

    pub fn set_auto_check(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.save_update_settings(|s| s.auto_check = on, window, cx);
    }

    /// One check (and on a managed install download and apply) on a background thread;
    /// "Check now", the schedule and source or channel changes start it.
    pub fn check_for_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.kind != Kind::Live || self.updates.state.busy() {
            return;
        }
        let settings = self.updates.settings.clone();
        let Some(text) = settings.source.clone() else {
            self.updates.state = UpdateState::NoSource;
            cx.notify();
            return;
        };
        self.updates.schedule.started(now_ms());
        let previous = self.updates.state.clone();
        let source = match text.parse::<divider_client::update::UpdateSource>() {
            Ok(source) => source,
            Err(error) => {
                self.finish_check(Outcome::Failed(error.to_string()), previous, window, cx);
                return;
            }
        };
        let Some(platform) = divider_client::bootstrap::local_platform() else {
            return;
        };
        let ready = match &previous {
            UpdateState::Ready { id, .. } => Some(id.clone()),
            _ => None,
        };
        let job = updater::Job {
            source,
            channel: settings.channel,
            platform: platform.to_owned(),
            running: divider_client::version::running(),
            install: self.updates.install.clone(),
            ready,
            keys: divider_client::update::trusted_keys(),
        };
        self.updates.state = UpdateState::Checking;
        cx.notify();
        let (tx, rx) = smol::channel::unbounded::<(String, u64, u64)>();
        let work = cx.background_spawn(async move {
            updater::run(&job, &mut |version, done, total| {
                let _ = tx.try_send((version.to_owned(), done, total));
            })
        });
        let progress = cx.spawn(async move |this, cx| {
            while let Ok((version, done, total)) = rx.recv().await {
                let alive = this.update(cx, |ws, cx| {
                    if ws.updates.state.busy() {
                        ws.updates.state = UpdateState::Downloading {
                            version,
                            done,
                            total,
                        };
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        self.updates.job = Some(cx.spawn_in(window, async move |this, cx| {
            let outcome = work.await;
            drop(progress);
            let _ = this.update_in(cx, |ws, window, cx| {
                ws.finish_check(outcome, previous, window, cx);
            });
        }));
    }

    /// A check ended: the new state; a ready release is announced once per version per run.
    /// A release already applied stays ready whatever a later check says.
    fn finish_check(
        &mut self,
        outcome: Outcome,
        previous: UpdateState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = outcome.state(now_ms());
        self.updates.state = match (&previous, &next) {
            (UpdateState::Ready { .. }, n) if !matches!(n, UpdateState::Ready { .. }) => previous,
            _ => next,
        };
        if let UpdateState::Ready { version, .. } = &self.updates.state
            && self.updates.notified.as_ref() != Some(version)
        {
            self.updates.notified = Some(version.clone());
            let workspace = cx.entity().downgrade();
            let note = Notification::new()
                .message(updater::ready_notification(version))
                .action(move |_, _, _| {
                    let workspace = workspace.clone();
                    Button::new("update-ready-restart")
                        .primary()
                        .label("Restart")
                        .on_click(move |_, window, cx| {
                            let _ = workspace.update(cx, |ws, cx| ws.restart_to_update(window, cx));
                        })
                });
            window.push_notification(note, cx);
        }
        cx.notify();
    }

    /// Remembers the serving daemon and the last session list of every connected host.
    fn note_daemon(&mut self, event: &HostEvent) {
        match event {
            HostEvent::Lineage {
                host,
                lineage,
                instance,
                daemon_version,
                handover,
            } => {
                let view = self.updates.hosts.entry(host.clone()).or_default();
                view.lineage.clone_from(lineage);
                view.instance.clone_from(instance);
                view.daemon_version.clone_from(daemon_version);
                view.handover = *handover;
            }
            HostEvent::Sessions { host, sessions } => {
                if let Some(view) = self.updates.hosts.get_mut(host) {
                    view.sessions.clone_from(sessions);
                }
            }
            HostEvent::State { host, state } => {
                if !matches!(state, HostState::Connected) {
                    self.updates.hosts.remove(host);
                }
            }
            HostEvent::Status { .. }
            | HostEvent::Ports { .. }
            | HostEvent::Port { .. }
            | HostEvent::PortRestoreFailed { .. } => {}
        }
    }

    /// The Hosts view's build suffix of a connected `host` (empty otherwise).
    pub fn build_suffix(&self, host: &str) -> String {
        self.updates
            .hosts
            .get(host)
            .map(|v| updater::build_suffix(&v.daemon_version, &v.sessions))
            .unwrap_or_default()
    }

    /// "Restart to update": the confirm when the vault is open or the new version cannot show
    /// some running sessions, then the restart.
    pub fn restart_to_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let names = self.modified_names(cx);
        if !names.is_empty() && !self.closing {
            let ws = cx.entity().downgrade();
            let again = Rc::new(move |window: &mut Window, cx: &mut App| {
                let _ = ws.update(cx, |w, cx| w.restart_to_update(window, cx));
            });
            self.confirm_unsaved(names, again, window, cx);
            return;
        }
        let UpdateState::Ready {
            version,
            min_protocol,
            ..
        } = self.updates.state.clone()
        else {
            return;
        };
        let risks: Vec<HostRisk> = self
            .updates
            .hosts
            .iter()
            .map(|(host, v)| HostRisk {
                label: host_label(host),
                handover: v.handover,
                own: v
                    .sessions
                    .iter()
                    .filter(|s| s.instance.is_none() && s.remote.is_none())
                    .count(),
                relayed: v.sessions.iter().filter(|s| s.instance.is_some()).count(),
            })
            .collect();
        let vault_open = self.vault.read(cx).is_unlocked();
        match updater::restart_confirm(
            &version,
            divider_client::version::VERSION,
            vault_open,
            min_protocol,
            &risks,
        ) {
            None => self.restart(window, cx),
            Some((title, lines)) => {
                let workspace = cx.entity().downgrade();
                updates_view::confirm(
                    title,
                    lines,
                    "Restart now",
                    move |window, cx| {
                        let _ = workspace.update(cx, |ws, cx| ws.restart(window, cx));
                    },
                    window,
                    cx,
                );
            }
        }
    }

    /// "Use previous version": confirm, switch the install back, restart.
    pub fn use_previous_version(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(install) = self.updates.install.clone() else {
            return;
        };
        let Some(previous) = install.previous() else {
            return;
        };
        let question = updater::use_previous_question(&updater::folder_version(&previous));
        let workspace = cx.entity().downgrade();
        updates_view::confirm(
            question,
            Vec::new(),
            "Restart now",
            move |window, cx| {
                let _ = workspace.update(cx, |ws, cx| match updater::use_previous(&install) {
                    Ok(_) => ws.restart(window, cx),
                    Err(error) => {
                        window.push_notification(format!("Cannot go back: {error}"), cx);
                    }
                });
            },
            window,
            cx,
        );
    }

    /// Writes `restart.json` with the open panes, starts the launcher detached and quits;
    /// sessions and agents keep running in their daemons.
    pub fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(install) = self.updates.install.clone() else {
            return;
        };
        let panes: Vec<updater::PaneRef> = self
            .panes
            .iter()
            .filter_map(|pane| {
                let RowKey::Session { host, id } = pane.read(cx).session_key()? else {
                    return None;
                };
                let view = self.updates.hosts.get(&host)?;
                updater::pane_ref(&host, view, id, self.selected == Some(pane.entity_id()))
            })
            .collect();
        let record = updater::RestartRecord {
            written_ms: now_ms(),
            from_version: divider_client::version::VERSION.to_owned(),
            panes,
        };
        if let Some(path) = updater::restart_path()
            && let Err(error) = updater::write_restart(&path, &record)
        {
            window.push_notification(format!("Panes will not reopen: {error}"), cx);
        }
        match updater::spawn_launcher(&install.root) {
            Ok(()) => cx.quit(),
            Err(error) => {
                window.push_notification(format!("Divider could not restart: {error}"), cx);
            }
        }
    }

    /// After a restart: the previous run's panes reopen as their hosts list their sessions
    /// (hosts outside the startup policy connect as an owner action).
    pub fn restore(
        &mut self,
        record: updater::RestartRecord,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let restore = Restore::new(record);
        for host in restore.hosts() {
            self.watch(&host, PromptPolicy::Initial, cx);
        }
        self.updates.restore = Some(restore);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(updater::RESTORE_WAIT).await;
            let _ = this.update_in(cx, |ws, window, cx| {
                if let Some(mut restore) = ws.updates.restore.take() {
                    restore.give_up();
                    ws.restore_done(&restore, window, cx);
                }
            });
        })
        .detach();
    }

    /// `host`'s session list arrived: its waiting panes open (record order, focus kept).
    fn restore_listed(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut restore) = self.updates.restore.take() else {
            return;
        };
        let open = match self.updates.hosts.get(host) {
            Some(view) if restore.hosts().iter().any(|h| h == host) => restore.listed(host, view),
            _ => Vec::new(),
        };
        let mut focused = None;
        for (host, id, focus) in open {
            self.add_attached(&host, &id.to_string(), window, cx);
            if focus {
                focused = self.panes.last().cloned();
            }
        }
        if let Some(pane) = focused {
            self.focus_pane(&pane, window, cx);
        }
        if restore.done() {
            self.restore_done(&restore, window, cx);
        } else {
            self.updates.restore = Some(restore);
        }
    }

    fn restore_done(&mut self, restore: &Restore, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(notice) = restore.notice(&host_label) {
            window.push_notification(notice, cx);
        }
    }

    // ----- look -------------------------------------------------------------------------------

    /// The look this window should wear now.
    pub fn desired_look(&self, window: &Window) -> Look {
        let mode = self
            .mode_override
            .unwrap_or_else(|| theme::mode_for(window.appearance()));
        let solid = self
            .solid_override
            .unwrap_or_else(|| self.force_opaque || !platform::glass_available());
        Look::new(
            mode,
            Glass::new(self.glass_level, solid),
            self.kind == Kind::Bench || platform::reduced_motion(),
        )
    }

    /// Re-reads mode, glass availability and motion; applies a change to the window, the
    /// component theme and every terminal.
    pub fn refresh_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let look = self.desired_look(window);
        let current = Look::get(cx);
        if current.mode == look.mode
            && current.glass == look.glass
            && current.reduced_motion == look.reduced_motion
        {
            return;
        }
        let mode_changed = current.mode != look.mode;
        let colors = look.terminal_colors();
        window.set_background_appearance(look.window_background());
        theme::install(look, window, cx);
        if mode_changed {
            for pane in &self.panes {
                let terminal = pane.read(cx).terminal().clone();
                terminal.update(cx, |t, cx| t.set_colors(colors.clone(), cx));
            }
        }
        cx.notify();
    }

    fn toggle_mode(&mut self, _: &ToggleMode, window: &mut Window, cx: &mut Context<Self>) {
        let next = match Look::get(cx).mode {
            Mode::Dark => Mode::Light,
            Mode::Light => Mode::Dark,
        };
        self.mode_override = Some(next);
        self.refresh_look(window, cx);
    }

    fn toggle_solid(&mut self, _: &ToggleSolid, window: &mut Window, cx: &mut Context<Self>) {
        self.solid_override = Some(!Look::get(cx).glass.solid());
        self.refresh_look(window, cx);
    }

    fn toggle_empty(&mut self, _: &ToggleEmpty, window: &mut Window, cx: &mut Context<Self>) {
        let stashed = self.stashed.take();
        let showing_empty = stashed.is_none();
        self.roster.update(cx, |state, cx| {
            match stashed {
                Some(roster) => state.roster = roster,
                None => self.stashed = Some(std::mem::take(&mut state.roster)),
            }
            cx.notify();
        });
        if showing_empty {
            self.focus.focus(window, cx);
        } else if let Some(pane) = self
            .selected
            .and_then(|id| self.panes.iter().find(|p| p.entity_id() == id))
        {
            pane.read(cx).focus_handle(cx).focus(window, cx);
        }
    }

    fn on_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_palette(window, cx);
    }

    // ----- render -----------------------------------------------------------------------------

    /// The empty state shows: nothing open and nothing on any host, or the demo's F4.
    fn empty(&self, cx: &App) -> bool {
        self.stashed.is_some()
            || (self.panes.is_empty()
                && self.editor_cards.is_empty()
                && self.diff_cards.is_empty()
                && self.viewer_cards.is_empty()
                && self.roster.read(cx).roster.is_empty())
    }

    fn title_bar(&self, look: &Look, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (needs_you, specs) = {
            let roster = &self.roster.read(cx).roster;
            let specs: Vec<(EntityId, SharedString, Mark)> = if self.stashed.is_some() {
                Vec::new()
            } else {
                self.panes
                    .iter()
                    .map(|pane| {
                        let id = pane.entity_id();
                        let p = pane.read(cx);
                        let row = p
                            .session_key()
                            .and_then(|k| roster.get(&k))
                            .or_else(|| roster.get(&RowKey::Pane(id.as_u64())));
                        (id, p.label(cx), row.map_or(Mark::Ring, Row::mark))
                    })
                    .collect()
            };
            (roster.counts().needs_you > 0, specs)
        };
        let mut tabs: Vec<AnyElement> = specs
            .into_iter()
            .map(|(id, label, mark)| {
                let active = self.selected == Some(id);
                tab(id, label, mark, active, look, cx)
            })
            .collect();
        for card in &self.editor_cards {
            let active = card.read(cx).outer_focus().contains_focused(window, cx);
            tabs.push(editor_tab(card, active, look, cx));
        }
        let app_mark = div()
            .flex_none()
            .size(px(14.))
            .rounded_full()
            .border(px(1.4))
            .border_color(look.text)
            .flex()
            .items_center()
            .justify_center()
            .child(div().size(px(4.)).rounded_full().bg(if needs_you {
                look.red_light
            } else {
                look.muted
            }));
        TitleBar::new().bg(look.fill(Surface::Title)).child(
            h_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .gap(px(6.))
                .items_center()
                .font_family(UI_FAMILY)
                .text_size(px(TEXT_BODY))
                .child(app_mark)
                .child(
                    Button::new("toggle-sidebar")
                        .ghost()
                        .small()
                        .icon(if self.sidebar_visible {
                            IconName::PanelLeftClose
                        } else {
                            IconName::PanelLeftOpen
                        })
                        .tooltip_with_action(
                            if self.sidebar_visible {
                                "Hide sidebar"
                            } else {
                                "Show sidebar"
                            },
                            &ToggleSidebar,
                            None,
                        )
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.toggle_sidebar(window, cx);
                        })),
                )
                .when(self.kind != Kind::Bench, |s| {
                    s.child(
                        Button::new("toggle-files")
                            .ghost()
                            .small()
                            .icon(if self.explorer_visible {
                                IconName::FolderOpen
                            } else {
                                IconName::Folder
                            })
                            .tooltip_with_action(
                                if self.explorer_visible {
                                    "Hide files"
                                } else {
                                    "Show files"
                                },
                                &files_ui::ToggleExplorer,
                                None,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_explorer(window, cx);
                            })),
                    )
                })
                .child(
                    h_flex()
                        .id("tabs")
                        .min_w_0()
                        .gap(px(4.))
                        .overflow_x_scroll()
                        .children(tabs),
                )
                .child(
                    Button::new("new-shell")
                        .ghost()
                        .small()
                        .icon(IconName::Plus)
                        .tooltip("New terminal on this computer")
                        .on_click(cx.listener(|this, _, window, cx| this.new_shell(window, cx))),
                )
                .child(div().flex_1())
                .child(
                    Button::new("hosts")
                        .ghost()
                        .small()
                        .icon(IconName::Network)
                        .tooltip("Hosts…")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_hosts_view(window, cx);
                        })),
                )
                .child(
                    Button::new("glass")
                        .ghost()
                        .small()
                        .icon(IconName::Settings)
                        .tooltip("Glass opacity…")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_glass_dialog(window, cx);
                        })),
                ),
        )
    }

    fn status_line(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let roster = &self.roster.read(cx).roster;
        let counts = roster.counts();
        let hosts = if self.kind == Kind::Demo && self.stashed.is_none() {
            format!("Demo workspace · {}", roster.host_summary())
        } else {
            roster.host_summary()
        };
        let sessions = roster.session_summary();
        let ports = crate::ports::status_text(self.port_count());
        let hover = look.text;
        let summary = h_flex()
            .gap(px(4.))
            .child(
                div()
                    .id("status-hosts")
                    .cursor_pointer()
                    .hover(move |s| s.text_color(hover))
                    .child(hosts)
                    .on_click(cx.listener(|this, _, window, cx| this.open_hosts_view(window, cx))),
            )
            .child(format!("· {sessions}"))
            .when_some(ports, |s, ports| {
                s.child(
                    div()
                        .id("status-ports")
                        .cursor_pointer()
                        .hover(move |s| s.text_color(hover))
                        .child(ports)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_ports_view(None, window, cx);
                        })),
                )
            });
        let item = |mark: Mark, n: usize, label: &str, color: Hsla| {
            (n > 0).then(|| {
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .text_color(color)
                    .child(status_mark(mark, look, 0.))
                    .child(format!("{n} {label}"))
            })
        };
        let update = match &self.updates.state {
            UpdateState::Ready { version, .. } => {
                let tip = format!("Divider {version} is ready");
                Some(
                    h_flex()
                        .id("status-update")
                        .gap(px(6.))
                        .items_center()
                        .cursor_pointer()
                        .text_color(look.muted)
                        .hover(move |s| s.text_color(hover))
                        .child(gpui_kit::component::Icon::new(IconName::ArrowUp).xsmall())
                        .child("Restart to update")
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .on_click(cx.listener(|this, _, window, cx| this.open_updates(window, cx))),
                )
            }
            _ => None,
        };
        h_flex()
            .flex_none()
            .h(px(36.))
            .bg(look.fill(Surface::Title))
            .px(px(22.))
            .items_center()
            .justify_between()
            .text_size(px(TEXT_SMALL))
            .text_color(look.muted)
            .child(summary)
            .child(
                h_flex()
                    .gap(px(18.))
                    .children(update)
                    .children(item(
                        Mark::Diamond,
                        counts.needs_you,
                        "need you",
                        look.red_light,
                    ))
                    .children(item(Mark::Arc, counts.working, "working", look.muted))
                    .children(item(Mark::Check, counts.done, "done", look.muted)),
            )
    }

    fn empty_state(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let demo = self.kind == Kind::Demo;
        look.card(Surface::Content)
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                v_flex()
                    .max_w(px(440.))
                    .gap(px(12.))
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(look.text)
                            .child("No sessions yet"),
                    )
                    .child(div().text_size(px(TEXT_BODY)).text_color(look.muted).child(
                        "Divider runs your agents on this computer and on any SSH host; \
                             they keep running when you close the window.",
                    ))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .pt(px(4.))
                            .child(
                                Button::new("empty-local")
                                    .primary()
                                    .label("Open a terminal on this computer")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if demo {
                                            this.toggle_empty(&ToggleEmpty, window, cx);
                                        } else {
                                            this.new_shell(window, cx);
                                        }
                                    })),
                            )
                            .child(
                                Button::new("empty-hosts")
                                    .ghost()
                                    .label("Add a host…")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_hosts_view(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_SMALL))
                            .text_color(look.muted)
                            .child("Hosts come from ~/.ssh/config and your WSL distros."),
                    ),
            )
    }
}

/// One title-bar tab: mark, label, and a close button (shown on the active tab, on hover on the
/// others); a middle click closes too. The session keeps running.
fn tab(
    id: EntityId,
    label: SharedString,
    mark: Mark,
    active: bool,
    look: &Look,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let group: SharedString = format!("tab-{}", id.as_u64()).into();
    let muted = look.muted;
    h_flex()
        .id(ElementId::Name(group.clone()))
        .group(group.clone())
        .flex_none()
        .max_w(px(200.))
        .h(px(28.))
        .px(px(10.))
        .gap(px(8.))
        .items_center()
        .rounded(px(RADIUS_SM))
        .cursor_pointer()
        .text_color(if active { look.text } else { look.muted })
        .when(active, |s| {
            s.bg(look.chip())
                .border_1()
                .border_color(look.edge_outer)
                .shadow(vec![look.catch_light_edge()])
        })
        .when(!active, |s| {
            s.hover(|s| s.text_color(look.text).bg(look.hover))
        })
        .child(status_mark(mark, look, 0.))
        .child(div().min_w_0().truncate().child(label))
        .on_click(cx.listener(move |this, _, window, cx| {
            if let Some(pane) = this.panes.iter().find(|p| p.entity_id() == id).cloned() {
                this.focus_pane(&pane, window, cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Middle,
            cx.listener(move |this, _, window, cx| this.close_pane(id, window, cx)),
        )
        .child(
            div()
                .id(ElementId::Name(format!("tab-close-{}", id.as_u64()).into()))
                .flex_none()
                .size(px(16.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(if active {
                    muted
                } else {
                    gpui_kit::transparent_black()
                })
                .group_hover(group, move |s| s.text_color(muted))
                .hover(|s| s.text_color(look.text).bg(look.hover))
                .child(gpui_kit::component::Icon::new(IconName::Close).xsmall())
                .tooltip(|window, cx| {
                    Tooltip::new("Close pane (the session keeps running)")
                        .action(&ClosePane, None)
                        .build(window, cx)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.close_pane(id, window, cx);
                })),
        )
        .into_any_element()
}

/// An editor card's title-bar tab: file icon, active file name, the drawn modified dot; the
/// tooltip lists the card's files.
fn editor_tab(
    card: &Entity<EditorCard>,
    active: bool,
    look: &Look,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let c = card.read(cx);
    let (label, modified, files) = (c.title_text(cx), c.active_modified(cx), c.file_list(cx));
    let id = card.entity_id();
    let card = card.downgrade();
    h_flex()
        .id(ElementId::Name(
            format!("editor-title-{}", id.as_u64()).into(),
        ))
        .flex_none()
        .max_w(px(200.))
        .h(px(28.))
        .px(px(10.))
        .gap(px(8.))
        .items_center()
        .rounded(px(RADIUS_SM))
        .cursor_pointer()
        .text_color(if active { look.text } else { look.muted })
        .when(active, |s| {
            s.bg(look.chip())
                .border_1()
                .border_color(look.edge_outer)
                .shadow(vec![look.catch_light_edge()])
        })
        .when(!active, |s| {
            s.hover(|s| s.text_color(look.text).bg(look.hover))
        })
        .child(gpui_kit::component::Icon::new(IconName::File).xsmall())
        .child(div().min_w_0().truncate().child(label))
        .when(modified, |s| {
            s.child(div().flex_none().size(px(8.)).rounded_full().bg(look.text))
        })
        .tooltip(move |window, cx| Tooltip::new(files.clone()).build(window, cx))
        .on_click({
            let card = card.clone();
            move |_, window, cx| {
                if let Some(card) = card.upgrade() {
                    let handle = card.read(cx).focus_handle(cx);
                    window.focus(&handle, cx);
                }
            }
        })
        .on_mouse_down(MouseButton::Middle, {
            let card = card.clone();
            move |_, window, cx| {
                let _ = card.update(cx, |c, cx| c.close_card(window, cx));
            }
        })
        .child(
            div()
                .id(ElementId::Name(
                    format!("editor-close-{}", id.as_u64()).into(),
                ))
                .flex_none()
                .size(px(16.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .text_color(look.muted)
                .hover(|s| s.text_color(look.text).bg(look.hover))
                .child(gpui_kit::component::Icon::new(IconName::Close).xsmall())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let _ = card.update(cx, |c, cx| c.close_card(window, cx));
                }),
        )
        .into_any_element()
}

/// Rows of horizontal splits, `columns` panes each.
fn grid_layout(panes: &[Entity<TerminalPane>], columns: usize, cx: &App) -> DockLayout {
    let mut rows = DockLayout::v_split();
    for chunk in panes.chunks(columns.max(1)) {
        let mut row = DockLayout::h_split();
        for pane in chunk {
            row = row.child(
                DockLayout::tabs().panel_view(panel_handle(pane.clone()), cx),
                None,
            );
        }
        rows = rows.child(row, None);
    }
    rows
}

/// The dock's split tree as the plain tree [`panes`] works on.
fn plain(node: &PaneNode) -> panes::Node {
    match node.kind() {
        PaneRef::Split { axis, children, .. } => panes::Node::Split {
            id: node.id().as_u64(),
            horizontal: axis == Axis::Horizontal,
            children: children.iter().map(plain).collect(),
        },
        PaneRef::Tabs { .. } => panes::Node::Leaf(node.id().as_u64()),
    }
}

/// `node` rebuilt as a layout with the tab groups `swap` trading their cards; every split keeps
/// the sizes it is laid out at.
fn rebuild(
    node: &PaneNode,
    tree: &PaneTree,
    swap: (NodeId, NodeId),
    dock: &DockArea,
    geometry: &Geometry,
    cx: &App,
) -> DockLayout {
    match node.kind() {
        PaneRef::Split {
            axis,
            children,
            sizes,
        } => {
            let mut layout = match axis {
                Axis::Horizontal => DockLayout::h_split(),
                Axis::Vertical => DockLayout::v_split(),
            };
            for (child, size) in children.iter().zip(sizes) {
                let size = geometry.extent(child.id(), axis).map(px).or(*size);
                layout = layout.child(rebuild(child, tree, swap, dock, geometry, cx), size);
            }
            layout
        }
        PaneRef::Tabs { .. } => {
            let source = match node.id() {
                id if id == swap.0 => swap.1,
                id if id == swap.1 => swap.0,
                id => id,
            };
            let mut layout = DockLayout::tabs();
            if let Some(PaneRef::Tabs { panels, active_ix }) =
                tree.find_node(source).map(PaneNode::kind)
            {
                for panel in panels {
                    if let Some(view) = dock.panel(*panel) {
                        layout = layout.panel_view(view.clone(), cx);
                    }
                }
                layout = layout.active_index(active_ix);
            }
            layout
        }
    }
}

/// A side card whose trailing edge is dragged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Sidebar,
    Explorer,
}

/// The drag of a side card's edge; draws nothing (the border line is the affordance).
#[derive(Clone)]
struct SideEdge(Side);

impl Render for SideEdge {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

/// `card` with a resize handle on its trailing edge, centred in the gap after it.
fn side_card(card: impl IntoElement, side: Side) -> Div {
    let id = match side {
        Side::Sidebar => "sidebar-edge",
        Side::Explorer => "explorer-edge",
    };
    div().relative().h_full().flex_none().child(card).child(
        div()
            .absolute()
            .top_0()
            .h_full()
            .right(px(-GAP / 2.))
            .w(px(0.))
            .child(
                resize_handle::<SideEdge, SideEdge>(id, Axis::Horizontal)
                    .with_appearance(dock_chrome::border_appearance())
                    .on_drag(SideEdge(side), |edge, _, _, cx| cx.new(|_| edge.clone())),
            ),
    )
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let title = self.roster.read(cx).roster.window_title();
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
        let empty = self.empty(cx);
        let center = if empty {
            self.empty_state(&look, cx).into_any_element()
        } else {
            // Cards pad themselves by half the gap; pull the dock out by the same amount so
            // the outer cards line up with the sidebar.
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .m(px(-GAP / 2.))
                .child(self.dock.clone())
                .into_any_element()
        };
        v_flex()
            .size_full()
            .track_focus(&self.focus)
            // Solid fallback: the gaps between cards get the opaque ink too.
            .when(look.glass.solid(), |s| {
                s.bg(theme::hsla(look.tokens.ink, 1.0))
            })
            .key_context(if empty {
                "Workspace EmptyState"
            } else {
                "Workspace"
            })
            .on_action(cx.listener(|this, _: &files_ui::QuickOpen, window, cx| {
                files_ui::open_quick(this.explorer.clone(), window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &history_ui::SearchHistory, window, cx| {
                    // A second press closes the overlay (or whatever dialog is open).
                    if window.has_active_dialog(cx) {
                        window.close_dialog(cx);
                    } else {
                        this.search_history(None, window, cx);
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &files_ui::SearchFiles, window, cx| {
                this.show_search(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &files_ui::ToggleExplorer, window, cx| {
                    this.toggle_explorer(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &editor_ui::ShowProblems, window, cx| {
                    this.show_problems(window, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &changes_ui::ShowChanges, window, cx| {
                    this.show_changes(window, cx);
                }),
            )
            .on_action(cx.listener(Self::on_palette))
            .on_action(cx.listener(Self::toggle_mode))
            .on_action(cx.listener(Self::toggle_solid))
            .on_action(cx.listener(Self::toggle_empty))
            .on_action(cx.listener(|this, _: &SplitRight, window, cx| {
                this.split(Placement::Right, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SplitDown, window, cx| {
                this.split(Placement::Bottom, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ClosePane, window, cx| {
                if let Some(id) = this.selected {
                    this.close_pane(id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FocusLeft, window, cx| {
                this.move_focus(Dir::Left, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusRight, window, cx| {
                this.move_focus(Dir::Right, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusUp, window, cx| {
                this.move_focus(Dir::Up, window, cx);
            }))
            .on_action(cx.listener(|this, _: &FocusDown, window, cx| {
                this.move_focus(Dir::Down, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ZoomPane, window, cx| {
                this.toggle_zoom(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ResizeLeft, window, cx| {
                this.resize_pane(Dir::Left, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ResizeRight, window, cx| {
                this.resize_pane(Dir::Right, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ResizeUp, window, cx| {
                this.resize_pane(Dir::Up, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ResizeDown, window, cx| {
                this.resize_pane(Dir::Down, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwapLeft, window, cx| {
                this.swap_pane(Dir::Left, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwapRight, window, cx| {
                this.swap_pane(Dir::Right, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwapUp, window, cx| {
                this.swap_pane(Dir::Up, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SwapDown, window, cx| {
                this.swap_pane(Dir::Down, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| {
                this.toggle_sidebar(window, cx);
            }))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<SideEdge>, window, cx| {
                    let side = event.drag(cx).0;
                    this.drag_side(side, f32::from(event.event.position.x), window, cx);
                }),
            )
            .font_family(UI_FAMILY)
            .text_color(look.text)
            .child(self.title_bar(&look, window, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .px(px(GAP))
                    .pt(px(4.))
                    .gap(px(GAP))
                    .when(self.sidebar_visible, |s| {
                        s.child(side_card(self.sidebar.clone(), Side::Sidebar))
                    })
                    .when(self.explorer_visible && self.kind != Kind::Bench, |s| {
                        s.child(side_card(self.explorer.clone(), Side::Explorer))
                    })
                    .child(center),
            )
            .child(self.status_line(&look, cx))
    }
}
