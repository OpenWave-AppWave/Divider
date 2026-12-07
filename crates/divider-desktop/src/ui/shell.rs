//! What every Divider window shares (spec 021 research R9): the roster and the host watchers
//! that feed it, port forwarders and their notices, `hosts.json`, automatic updates, the key
//! vault, the prompter, the registry of open windows and the window-state file. One `Shell`
//! entity lives in a GPUI global; each window's `Workspace` reads and calls through it, so one
//! host has one connection and one set of forwards however many windows show it (FR-024).

use std::collections::HashMap;
use std::path::PathBuf;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use divider_client::{PromptPolicy, Prompter};

use crate::hostprefs::{self, PrefsFile};
use crate::hosts_flow;
use crate::remote::{HostCommand, HostEvent, host_label};
use crate::roster::{HostState, Roster, Row, RowKey};
use crate::settings::{Settings, UpdateSettings};
use crate::ui::prompt;
use crate::ui::sidebar::{RosterState, now_ms};
use crate::ui::task as task_ui;
use crate::ui::vault::{self as vault_ui, VaultState};
use crate::ui::workspace::{Kind, Workspace};
use crate::updater::{self, HostView, Install, Outcome, Schedule, State as UpdateState};
use crate::vault_flow::DEFAULT_IDLE_LOCK_MINUTES;
use crate::windowing::state::{
    QuakeRecord, WindowLock, WindowRecord, WindowsFile, clamp_quake_height,
};

/// Unsaved `hosts.json` changes are written this often (and at exit).
const PREFS_EVERY: std::time::Duration = std::time::Duration::from_millis(hostprefs::SAVE_EVERY_MS);
/// How often the update schedule is looked at.
const UPDATE_TICK: std::time::Duration = std::time::Duration::from_secs(5);
/// Window state is written this long after the last change (FR-001: within 2 s).
const SAVE_AFTER: std::time::Duration = std::time::Duration::from_secs(1);

/// The id kind of port notifications (one per host and port), so a gone port dismisses its own.
pub struct PortNote;

/// The update state (spec 013): what the Updates panel and the status line show.
pub struct Updates {
    pub state: UpdateState,
    /// `desktop.json` `updates`, as last saved.
    pub settings: UpdateSettings,
    schedule: Schedule,
    /// The launcher's install this process runs from (`None`: not managed).
    pub install: Option<Install>,
    /// The version whose ready prompt was shown this run.
    notified: Option<String>,
    /// The serving daemon of each connected host.
    pub hosts: HashMap<String, HostView>,
    /// Started by the launcher after a rollback from this version.
    rolled_back: Option<String>,
    job: Option<Task<()>>,
    started: bool,
}

/// What kind of window a registered window is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowKind {
    Normal,
    /// The drop-down window on the quake key (Windows).
    Quake,
}

/// One open window.
#[derive(Clone)]
pub struct Registered {
    /// The record id (stable across runs).
    pub id: u64,
    pub handle: AnyWindowHandle,
    pub workspace: WeakEntity<Workspace>,
    pub kind: WindowKind,
    /// The window's `HWND` (Windows): tear-off finds the window under the cursor by it.
    pub hwnd: Option<isize>,
}

/// What the shell tells every window.
pub enum ShellEvent {
    /// Rows, host states or forwards changed: panes and views resync.
    Changed,
    /// `host` listed its sessions (restores waiting for it continue).
    Listed(String),
}

/// What closing a window does (FR-027).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Close {
    /// Another normal window remains: only this one goes, its record is forgotten.
    Window,
    /// The last normal window: everything is remembered and Divider quits.
    Quit,
}

/// The window-state file, when this process owns it (lock held, normal use).
struct Store {
    path: PathBuf,
    _lock: WindowLock,
    save: Option<Task<()>>,
    warned: bool,
}

pub struct Shell {
    kind: Kind,
    pub roster: Entity<RosterState>,
    pub vault: Entity<VaultState>,
    prompter: Prompter,
    watchers: HashMap<String, smol::channel::Sender<HostCommand>>,
    host_events: smol::channel::Sender<HostEvent>,
    pub forwarders: HashMap<String, divider_client::ports::forward::Forwarder>,
    port_notes: crate::ports::Notes,
    pub prefs: PrefsFile,
    pub updates: Updates,
    write_back: crate::tasks_flow::WriteBackWatch,
    vault_open: bool,
    /// Open windows, the most recently active first.
    windows: Vec<Registered>,
    store: Option<Store>,
    /// Divider is quitting: the state was written with every window and stays as it is.
    quitting: bool,
    /// A card drag in progress: the source window's id and the card (data-model.md TearOff).
    pub tear: Option<(u64, gpui_kit::component::dock::PanelId)>,
    /// The quake window's height fraction (its record).
    pub quake_height: f32,
    /// Window look parameters every new window starts with.
    pub opaque: bool,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ShellEvent> for Shell {}

struct GlobalShell(Entity<Shell>);

impl Global for GlobalShell {}

/// The app's shell (set once at start).
#[must_use]
pub fn shell(cx: &App) -> Entity<Shell> {
    cx.global::<GlobalShell>().0.clone()
}

/// The app's shell, if it exists (a window released during shutdown).
#[must_use]
pub fn try_shell(cx: &App) -> Option<Entity<Shell>> {
    cx.try_global::<GlobalShell>().map(|g| g.0.clone())
}

impl Shell {
    /// Creates the shell and stores it as the global. `lock` is the window-state lock when this
    /// process may read and write `windows.json` (normal use only).
    pub fn install(
        kind: Kind,
        opaque: bool,
        lock: Option<(WindowLock, PathBuf)>,
        cx: &mut App,
    ) -> Entity<Shell> {
        let shell = cx.new(|cx| Shell::new(kind, opaque, lock, cx));
        cx.set_global(GlobalShell(shell.clone()));
        shell
    }

    fn new(
        kind: Kind,
        opaque: bool,
        lock: Option<(WindowLock, PathBuf)>,
        cx: &mut Context<Self>,
    ) -> Self {
        let live = kind == Kind::Live;
        let roster = cx.new(|_| RosterState {
            roster: if kind == Kind::Demo {
                Roster::from_rows(crate::demo::rows(now_ms()))
            } else {
                Roster::default()
            },
            selected: None,
        });
        let idle = if live {
            Settings::load().vault_idle_lock_minutes
        } else {
            DEFAULT_IDLE_LOCK_MINUTES
        };
        let vault = cx.new(|cx| VaultState::new(idle, cx));
        let (prompter, requests) = prompt::channel();
        // Prompts open in the window the owner works in (FR-029).
        let prompts = cx.spawn(async move |this, cx| {
            while let Ok(request) = requests.recv().await {
                let Ok(handle) = this.read_with(cx, |s, _| s.active_handle()) else {
                    break;
                };
                if let Some(handle) = handle {
                    let _ = handle.update(cx, |_, window, cx| prompt::show(request, window, cx));
                }
            }
        });
        let (host_events, events) = smol::channel::unbounded();
        let hosts = cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                if this
                    .update(cx, |s, cx| s.apply_host_event(event, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let saver = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PREFS_EVERY).await;
                if this.update(cx, |s, _| s.save_prefs(false)).is_err() {
                    break;
                }
            }
        });
        let mut tasks = vec![prompts, hosts, saver];
        if live {
            // Spec 020: write-back problems become notifications (once per state).
            tasks.push(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(crate::tasks_flow::WATCH_EVERY)
                        .await;
                    if this.update(cx, |s, cx| s.poll_tasks(cx)).is_err() {
                        break;
                    }
                }
            }));
        }
        let subscriptions = vec![
            // Spec 020: every unlock re-arms tasks that wait for a tracker credential.
            cx.observe(&vault, |this, vault, cx| {
                let open = vault.read(cx).is_unlocked();
                if open && !this.vault_open {
                    for host in crate::remote::connected_hosts() {
                        this.arm_host(&host, cx);
                    }
                }
                this.vault_open = open;
            }),
            cx.observe(&roster, |_, _, cx| cx.emit(ShellEvent::Changed)),
            cx.on_app_quit(|this, cx| {
                this.save_prefs(true);
                this.flush(cx);
                crate::ui::quake::stop(cx);
                // Every forward's listener closes with the app.
                let forwarders: Vec<_> = this.forwarders.values().cloned().collect();
                async move {
                    for forwarder in forwarders {
                        forwarder.close().await;
                    }
                }
            }),
        ];
        let update_settings = if live {
            Settings::load().updates
        } else {
            UpdateSettings::default()
        };
        Self {
            kind,
            roster,
            vault,
            prompter,
            watchers: HashMap::new(),
            host_events,
            forwarders: HashMap::new(),
            port_notes: crate::ports::Notes::default(),
            prefs: PrefsFile::open(if live { hostprefs::path() } else { None }),
            updates: Updates {
                state: if update_settings.source.is_some() {
                    UpdateState::Idle { last: None }
                } else {
                    UpdateState::NoSource
                },
                settings: update_settings,
                schedule: Schedule::default(),
                install: if live { Install::current() } else { None },
                notified: None,
                hosts: HashMap::new(),
                rolled_back: None,
                job: None,
                started: false,
            },
            write_back: crate::tasks_flow::WriteBackWatch::default(),
            vault_open: false,
            quitting: false,
            tear: None,
            windows: Vec::new(),
            store: lock.map(|(lock, path)| Store {
                path,
                _lock: lock,
                save: None,
                warned: false,
            }),
            quake_height: crate::windowing::state::QUAKE_HEIGHT_DEFAULT,
            opaque,
            _tasks: tasks,
            _subscriptions: subscriptions,
        }
    }

    #[must_use]
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The prompter every remote source uses.
    #[must_use]
    pub fn prompter(&self) -> Prompter {
        self.prompter.clone()
    }

    // ----- windows ------------------------------------------------------------------------------

    pub fn register(&mut self, window: Registered) {
        self.windows.retain(|w| w.id != window.id);
        self.windows.insert(0, window);
    }

    /// A window went without `closing` (released): it leaves the registry.
    pub fn forget(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.quitting || !self.windows.iter().any(|w| w.id == id) {
            return;
        }
        self.windows.retain(|w| w.id != id);
        self.changed(cx);
    }

    /// Writes every window and quits ("Quit Divider", restart to update). `own` is the record
    /// of the window asking, when it is the one being updated.
    pub fn quit_now(&mut self, own: Option<WindowRecord>, cx: &mut Context<Self>) {
        self.write(own.as_ref(), cx);
        self.quitting = true;
        cx.quit();
    }

    /// The window `id` was activated: it moves to the front of the order.
    pub fn activated(&mut self, id: u64) {
        if let Some(i) = self.windows.iter().position(|w| w.id == id) {
            let w = self.windows.remove(i);
            self.windows.insert(0, w);
        }
    }

    /// Open windows, the most recently active first.
    #[must_use]
    pub fn windows(&self) -> &[Registered] {
        &self.windows
    }

    #[must_use]
    pub fn window(&self, id: u64) -> Option<&Registered> {
        self.windows.iter().find(|w| w.id == id)
    }

    #[must_use]
    pub fn quake_window(&self) -> Option<&Registered> {
        self.windows.iter().find(|w| w.kind == WindowKind::Quake)
    }

    /// The window prompts and notices go to: the most recently active one.
    #[must_use]
    pub fn active_handle(&self) -> Option<AnyWindowHandle> {
        self.windows.first().map(|w| w.handle)
    }

    /// Record ids in use (a new window's id must not repeat one).
    #[must_use]
    pub fn ids(&self) -> Vec<u64> {
        self.windows.iter().map(|w| w.id).collect()
    }

    /// Runs `f` in the active window after the current update (never re-entrant).
    pub fn in_active_window(&self, cx: &mut App, f: impl FnOnce(&mut Window, &mut App) + 'static) {
        let Some(handle) = self.active_handle() else {
            return;
        };
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| f(window, cx));
        });
    }

    /// A plain notification in the active window.
    pub fn notify_active(&self, text: impl Into<SharedString>, cx: &mut App) {
        let text = text.into();
        self.in_active_window(cx, move |window, cx| window.push_notification(text, cx));
    }

    /// The window showing `key`'s session, other than `except`.
    #[must_use]
    pub fn window_showing(&self, key: &RowKey, except: u64, cx: &App) -> Option<Registered> {
        self.windows
            .iter()
            .filter(|w| w.id != except)
            .find(|w| {
                w.workspace
                    .upgrade()
                    .is_some_and(|ws| ws.read(cx).shown_keys(cx).contains(key))
            })
            .cloned()
    }

    /// The window with `host`:`path` open in an editor card, other than `except`.
    #[must_use]
    pub fn window_editing(
        &self,
        host: &str,
        path: &str,
        except: u64,
        cx: &App,
    ) -> Option<Registered> {
        self.windows
            .iter()
            .filter(|w| w.id != except)
            .find(|w| {
                w.workspace
                    .upgrade()
                    .is_some_and(|ws| ws.read(cx).has_document(host, path, cx))
            })
            .cloned()
    }

    /// Closing window `id` (its unsaved documents already settled; `own` is its record):
    /// another normal window remains → it is forgotten and goes; else everything is written
    /// and Divider quits.
    pub fn closing(&mut self, id: u64, own: WindowRecord, cx: &mut Context<Self>) -> Close {
        let normal_left = self
            .windows
            .iter()
            .filter(|w| w.kind == WindowKind::Normal && w.id != id)
            .count();
        if normal_left == 0
            && self
                .window(id)
                .is_some_and(|w| w.kind == WindowKind::Normal)
        {
            self.write(Some(&own), cx);
            self.quitting = true;
            return Close::Quit;
        }
        self.windows.retain(|w| w.id != id);
        self.changed(cx);
        Close::Window
    }

    /// The modified documents of every window but `except` (the one asking reads its own).
    #[must_use]
    pub fn modified_everywhere(&self, except: Option<u64>, cx: &App) -> Vec<String> {
        self.windows
            .iter()
            .filter(|w| Some(w.id) != except)
            .filter_map(|w| w.workspace.upgrade())
            .flat_map(|ws| ws.read(cx).modified_names(cx))
            .collect()
    }

    // ----- window state (spec 021 US1) ---------------------------------------------------------

    /// This process owns `windows.json`.
    #[must_use]
    pub fn persists(&self) -> bool {
        self.store.is_some()
    }

    /// Something a window remembers changed: written 1 s after the last change.
    pub fn changed(&mut self, cx: &mut Context<Self>) {
        let Some(store) = &mut self.store else {
            return;
        };
        store.save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |s, cx| s.flush(cx));
        }));
    }

    /// The file as the windows are now: normal windows front first, then the quake window.
    /// `own` stands in for the window being updated (it cannot be read meanwhile).
    fn snapshot(&self, own: Option<&WindowRecord>, cx: &App) -> WindowsFile {
        let mut file = WindowsFile::default();
        for w in &self.windows {
            let record = match own {
                Some(r) if r.id == w.id => r.clone(),
                _ => {
                    let Some(ws) = w.workspace.upgrade() else {
                        continue;
                    };
                    ws.read(cx).record(cx)
                }
            };
            match w.kind {
                WindowKind::Normal => file.windows.push(record),
                WindowKind::Quake => {
                    file.quake = Some(QuakeRecord {
                        height: clamp_quake_height(self.quake_height),
                        window: WindowRecord {
                            placement: None,
                            ..record
                        },
                    });
                }
            }
        }
        file.normalise();
        file
    }

    /// Writes the window state now (the debounce, or the app quitting).
    pub fn flush(&mut self, cx: &mut Context<Self>) {
        self.write(None, cx);
    }

    fn write(&mut self, own: Option<&WindowRecord>, cx: &mut Context<Self>) {
        if self.store.is_none() || self.quitting {
            return;
        }
        let file = self.snapshot(own, cx);
        let Some(store) = &mut self.store else {
            return;
        };
        store.save = None;
        if let Err(error) = file.save(&store.path) {
            eprintln!("divider: {} not saved: {error}", store.path.display());
            if !store.warned {
                store.warned = true;
                self.notify_active(format!("Window layout not saved: {error}"), cx);
            }
        }
    }

    // ----- hosts and the roster ----------------------------------------------------------------

    /// Starts watching `host`'s sessions for the sidebar (spec 011 research R9); the first
    /// connection attempt uses `policy`. A pinned or recent host shows its cached sessions
    /// until it connects.
    pub fn watch(&mut self, host: &str, policy: PromptPolicy, cx: &mut Context<Self>) {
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

    #[must_use]
    pub fn watching(&self, host: &str) -> bool {
        self.watchers.contains_key(host)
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
            let _ = this.update(cx, |s, cx| {
                for host in hosts_flow::startup_hosts(&s.prefs.prefs, &listed, now_ms()) {
                    s.watch(&host, hosts_flow::STARTUP_POLICY, cx);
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
    pub fn touch(&mut self, host: &str) {
        if self.kind == Kind::Live {
            self.prefs.prefs.touch(host, now_ms());
            self.prefs.changed();
        }
    }

    /// The Hosts view's pin toggle: written at once; a running watch is left alone.
    pub fn toggle_pin(&mut self, host: &str, cx: &mut Context<Self>) -> Result<(), String> {
        let pinned = self.prefs.prefs.is_pinned(host);
        self.prefs.prefs.set_pinned(host, !pinned);
        self.prefs.changed();
        cx.notify();
        self.prefs
            .flush(now_ms())
            .map(|_| ())
            .map_err(|e| format!("Pin not saved: {e}"))
    }

    /// "Forget": drops what `hosts.json` remembers of `host`.
    pub fn forget_host(&mut self, host: &str, cx: &mut Context<Self>) -> Result<(), String> {
        self.prefs.prefs.forget(host);
        self.roster
            .update(cx, |state, _| state.roster.forget_usage(host));
        self.prefs.changed();
        cx.notify();
        self.prefs
            .flush(now_ms())
            .map(|_| ())
            .map_err(|e| format!("hosts.json not saved: {e}"))
    }

    fn apply_host_event(&mut self, event: HostEvent, cx: &mut Context<Self>) {
        let event = match event {
            HostEvent::Ports { host, forwarder } => {
                self.forwarders.insert(host, forwarder.0);
                cx.emit(ShellEvent::Changed);
                return;
            }
            HostEvent::Port { host, event } => {
                self.port_event(&host, &event, cx);
                return;
            }
            HostEvent::PortRestoreFailed { host, port, reason } => {
                let text = crate::ports::restore_failed_text(port, &host_label(&host), &reason);
                self.notify_active(text, cx);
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
        cx.emit(ShellEvent::Changed);
        if let HostEvent::Sessions { host, .. } = &event {
            cx.emit(ShellEvent::Listed(host.clone()));
        }
    }

    // ----- ports (spec 018) --------------------------------------------------------------------

    /// What the Ports view shows of every host with a forwarder, in sidebar order.
    #[must_use]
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
    #[must_use]
    pub fn port_count(&self) -> usize {
        self.forwarders.values().map(|f| f.forwards().len()).sum()
    }

    /// One forwarder event: notifications (grouped per host within 1 s) in the active window,
    /// panes and views redraw.
    fn port_event(
        &mut self,
        host: &str,
        event: &divider_client::ports::forward::ForwardEvent,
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
            crate::ports::NoteStep::Show(note) => self.show_port_note(note, cx),
            crate::ports::NoteStep::Wait => {
                cx.spawn(async move |this, cx| {
                    let wait = crate::ports::GROUP_MS + 50;
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(wait))
                        .await;
                    let _ = this.update(cx, |s, cx| s.flush_port_notes(cx));
                })
                .detach();
            }
            crate::ports::NoteStep::Dismiss(key) => {
                let key = SharedString::from(key);
                // A notice shows in one window, but whichever window it is in goes.
                for w in &self.windows {
                    let (handle, key) = (w.handle, key.clone());
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, window, cx| {
                            window.remove_notification1::<PortNote>(key, cx);
                        });
                    });
                }
            }
            crate::ports::NoteStep::Nothing => {}
        }
        cx.emit(ShellEvent::Changed);
    }

    fn flush_port_notes(&mut self, cx: &mut Context<Self>) {
        let host = |h: &str| {
            (
                host_label(h),
                divider_client::ports::forward::HostKind::of(h),
            )
        };
        for note in self.port_notes.due(now_ms(), &host) {
            self.show_port_note(note, cx);
        }
    }

    /// An in-app notification in the active window; "Open" opens the URL then dismisses it,
    /// "Show ports" opens that window's Ports view. Nothing opens without a click.
    fn show_port_note(&mut self, note: crate::ports::Note, cx: &mut Context<Self>) {
        let workspace = self.windows.first().map(|w| w.workspace.clone());
        self.in_active_window(cx, move |window, cx| {
            let key = SharedString::from(note.key());
            let mut shown = Notification::new()
                .id1::<PortNote>(key.clone())
                .title(note.title.clone())
                .message(note.message.clone());
            if let Some(label) = note.action.label() {
                shown = shown
                    .action(move |_, _, _| {
                        let (workspace, note, key) = (workspace.clone(), note.clone(), key.clone());
                        Button::new("port-note-action").label(label).on_click(
                            move |_, window, cx| {
                                let show = note.activate(&mut |url| cx.open_url(url));
                                window.remove_notification1::<PortNote>(key.clone(), cx);
                                if show && let Some(ws) = workspace.as_ref() {
                                    let _ = ws
                                        .update(cx, |ws, cx| ws.open_ports_view(None, window, cx));
                                }
                            },
                        )
                    })
                    .autohide(true);
            }
            window.push_notification(shown, cx);
        });
    }

    /// The automatic forwarding switch: every forwarder at once (existing forwards stay), saved.
    pub fn set_ports_auto(&mut self, on: bool, cx: &mut Context<Self>) -> Result<(), String> {
        crate::ports::set_auto_forward(on);
        for forwarder in self.forwarders.values() {
            let forwarder = forwarder.clone();
            crate::remote::runtime().spawn(async move { forwarder.set_auto(on).await });
        }
        cx.notify();
        cx.emit(ShellEvent::Changed);
        if self.kind != Kind::Live {
            return Ok(());
        }
        let settings = Settings {
            ports_auto_forward: on,
            ..Settings::load()
        };
        settings
            .save()
            .map_err(|e| format!("Setting not saved: {e}"))
    }

    // ----- tasks from issues (spec 020) --------------------------------------------------------

    /// The write-back problems of `host`'s tasks not notified yet (once per task and state).
    pub fn watch_write_back(
        &mut self,
        host: &str,
        tasks: &[divider_client::task::TaskInfo],
    ) -> Vec<crate::tasks_flow::WriteBackNote> {
        self.write_back.changes(host, tasks)
    }

    /// `task.list` of every connected host with tasks, for the write-back notifications (shown
    /// in the active window).
    fn poll_tasks(&mut self, cx: &mut Context<Self>) {
        for host in task_ui::task_hosts().0 {
            let (h, prompter) = (host.clone(), self.prompter());
            let rx = vault_ui::on_runtime(async move {
                crate::remote::client_for(&h, PromptPolicy::Never, prompter)
                    .await?
                    .task_list(false)
                    .await
            });
            cx.spawn(async move |this, cx| {
                let Ok(Ok(tasks)) = rx.recv().await else {
                    return;
                };
                let _ = this.update(cx, |s, cx| {
                    let notes = s.watch_write_back(&host, &tasks);
                    if notes.is_empty() {
                        return;
                    }
                    let workspace = s.windows.first().map(|w| w.workspace.clone());
                    s.in_active_window(cx, move |window, cx| {
                        if let Some(ws) = workspace {
                            task_ui::notify_write_back(ws, notes, window, cx);
                        }
                    });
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
            let _ = this.update(cx, |s, cx| {
                let auths = vault_ui::use_vault(&s.vault, cx, |v| {
                    divider_client::trackers::arm_auths(&trackers, v, &host, &ids)
                })
                .unwrap_or_default();
                if auths.is_empty() {
                    return;
                }
                let (h, prompter) = (host.clone(), s.prompter());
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

    // ----- updates (spec 013) ------------------------------------------------------------------

    /// Started by the launcher after it rolled back from `version`.
    pub fn set_rolled_back(&mut self, version: Option<String>) {
        self.updates.rolled_back = version;
    }

    /// After the first window's first frame (once): confirm this start to the launcher, clean
    /// up old versions in the background, report a rollback, start the update schedule.
    pub fn first_frame(&mut self, cx: &mut Context<Self>) {
        if self.updates.started || self.kind != Kind::Live {
            return;
        }
        self.updates.started = true;
        self.updates.schedule.first_frame(now_ms());
        if let Some(install) = self.updates.install.clone() {
            updater::confirm(&install);
            cx.background_spawn(async move { updater::cleanup(&install) })
                .detach();
        }
        if let Some(failed) = self.updates.rolled_back.take() {
            let workspace = self.windows.first().map(|w| w.workspace.clone());
            self.in_active_window(cx, move |window, cx| {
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
                                if let Some(ws) = &workspace {
                                    let _ = ws.update(cx, |ws, cx| ws.open_updates(window, cx));
                                }
                            })
                    });
                window.push_notification(note, cx);
            });
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(UPDATE_TICK).await;
                let alive = this.update(cx, |s, cx| {
                    let settings = &s.updates.settings;
                    if s.updates.schedule.due(
                        now_ms(),
                        settings.auto_check,
                        settings.source.is_some(),
                    ) {
                        s.check_for_updates(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// Saves `desktop.json` with `change` applied to `updates`.
    pub fn save_update_settings(
        &mut self,
        change: impl FnOnce(&mut UpdateSettings),
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        change(&mut self.updates.settings);
        cx.notify();
        if self.kind != Kind::Live {
            return Ok(());
        }
        let settings = Settings {
            updates: self.updates.settings.clone(),
            ..Settings::load()
        };
        settings
            .save()
            .map_err(|e| format!("Update setting not saved: {e}"))
    }

    /// One check (and on a managed install download and apply) on a background thread;
    /// "Check now", the schedule and source or channel changes start it.
    pub fn check_for_updates(&mut self, cx: &mut Context<Self>) {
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
                self.finish_check(Outcome::Failed(error.to_string()), previous, cx);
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
                let alive = this.update(cx, |s, cx| {
                    if s.updates.state.busy() {
                        s.updates.state = UpdateState::Downloading {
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
        self.updates.job = Some(cx.spawn(async move |this, cx| {
            let outcome = work.await;
            drop(progress);
            let _ = this.update(cx, |s, cx| s.finish_check(outcome, previous, cx));
        }));
    }

    /// A check ended: the new state; a ready release is announced once per version per run, in
    /// the active window. A release already applied stays ready whatever a later check says.
    fn finish_check(&mut self, outcome: Outcome, previous: UpdateState, cx: &mut Context<Self>) {
        let next = outcome.state(now_ms());
        self.updates.state = match (&previous, &next) {
            (UpdateState::Ready { .. }, n) if !matches!(n, UpdateState::Ready { .. }) => previous,
            _ => next,
        };
        if let UpdateState::Ready { version, .. } = &self.updates.state
            && self.updates.notified.as_ref() != Some(version)
        {
            self.updates.notified = Some(version.clone());
            let version = version.clone();
            let workspace = self.windows.first().map(|w| w.workspace.clone());
            self.in_active_window(cx, move |window, cx| {
                let note = Notification::new()
                    .message(updater::ready_notification(&version))
                    .action(move |_, _, _| {
                        let workspace = workspace.clone();
                        Button::new("update-ready-restart")
                            .primary()
                            .label("Restart")
                            .on_click(move |_, window, cx| {
                                if let Some(ws) = &workspace {
                                    let _ =
                                        ws.update(cx, |ws, cx| ws.restart_to_update(window, cx));
                                }
                            })
                    });
                window.push_notification(note, cx);
            });
        }
        cx.notify();
        cx.emit(ShellEvent::Changed);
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
    #[must_use]
    pub fn build_suffix(&self, host: &str) -> String {
        self.updates
            .hosts
            .get(host)
            .map(|v| updater::build_suffix(&v.daemon_version, &v.sessions))
            .unwrap_or_default()
    }
}
