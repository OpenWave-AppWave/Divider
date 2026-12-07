//! A terminal pane: one terminal on a glass card with the mock's header (agent, project · host ·
//! cwd, status phrase), drawn by the pane itself so the dock's own title bar is declined.

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::time::Instant;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent, PanelId, TabGroup};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{IconName, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::glass::Surface;
use crate::paste::{self, ClipboardContent, JobEvent, PasteItem, Progress};
use crate::remote::{RemoteSource, RemoteStatus, SessionLink, Tone};
use crate::replay::{Recording, ReplaySource};
use crate::roster::{Group, HostMark, HostState, Row, RowKey};
use crate::terminal::{Engine, Terminal, TerminalConfig, TerminalEvent, TerminalState};
use crate::ui::dock_chrome::{self, Slot};
use crate::ui::marks::{host_mark, status_mark, sweep_at};
use crate::ui::sidebar::now_ms;
use crate::ui::theme::{GAP, Look, RADIUS_LG, RADIUS_MD, TEXT_BODY, TEXT_SMALL};
use crate::ui::vault::keys_badge;
use crate::workloads::engine_options;

/// What a pane asks the workspace to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneEvent {
    /// "Sign in" in the header: an owner action on the host (`retry_now(Initial)`).
    SignIn(String),
    /// The header's `+n`: the Ports view filtered to this session (its name).
    ShowPorts(String),
    /// "Search this session's history…" (spec 019).
    SearchHistory,
    /// "Record history" toggled to this state.
    Record(bool),
    /// "Forget recorded history…".
    ForgetHistory,
    /// The header's close button, or the dock closed the pane: the workspace lets it go (the
    /// session keeps running).
    Close,
}

/// The header's status phrase.
struct Phrase {
    text: String,
    color: Hsla,
    mark: Option<HostMark>,
    /// The host waits for sign-in: a "Sign in" button follows.
    sign_in: bool,
    /// The attachment ended with the host link: a click reattaches.
    reattach: bool,
}

/// Where a pane's bytes come from (data-model.md `Pane.source kind`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Replay(String),
    Remote(String),
    /// A canned demo screen for this row (`--demo`).
    Demo(RowKey),
}

pub struct TerminalPane {
    terminal: Entity<TerminalState>,
    kind: SourceKind,
    /// Connection state of a remote pane.
    remote_status: Option<RemoteStatus>,
    /// Session id and focus reporting of a remote pane.
    link: Option<SessionLink>,
    /// The roster row this pane shows, pushed by the workspace.
    row: Option<Row>,
    /// The dock tab group holding this pane: the header drags it from there and shows its zoom.
    slot: Slot,
    /// Where the card was last laid out (directional focus moves).
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// The pane's host state, pushed by the workspace from the roster.
    host_state: HostState,
    _status_task: Option<Task<()>>,
    /// Re-renders the countdown of a host's next attempt.
    _tick: Option<Task<()>>,
    /// Paste jobs of this pane (spec 012): one runs, the others wait.
    pastes: paste::Queue<Vec<PasteItem>>,
    /// The running paste job.
    paste_job: Option<PasteJob>,
    /// External files dragged over the terminal: how many (the drop target shows).
    drop_files: Option<usize>,
    /// The session's forwarded ports in the header (spec 018): links and how many more.
    ports: (Vec<crate::ports::PaneLink>, usize),
    /// The host refused `session.record` with `HISTORY_OFF`: the menu item is disabled.
    history_off: bool,
    /// The pane is moving to another window: the dock's removal is not a close (spec 021).
    moving: bool,
    _subscriptions: Vec<Subscription>,
}

/// A running paste job: its upload task on the client runtime, the task following its events,
/// and the progress shown in the header.
struct PasteJob {
    task: tokio::task::JoinHandle<()>,
    _events: Task<()>,
    started: Instant,
    progress: Option<Progress>,
}

impl Drop for PasteJob {
    /// A closed pane or a cancel stops the upload; nothing more is pasted.
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn config(cx: &App) -> TerminalConfig {
    TerminalConfig::default().with_colors(Look::get(cx).terminal_colors())
}

impl TerminalPane {
    /// A pane replaying `recording`, optionally at a fixed grid and looping.
    pub fn replay(
        label: &str,
        source: ReplaySource,
        fixed_grid: Option<(u16, u16)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut config = config(cx);
        if let Some((columns, rows)) = fixed_grid {
            config = config.with_fixed_grid(columns, rows);
        }
        let engine = Engine::new(source, engine_options());
        let terminal = cx.new(|cx| TerminalState::new(engine, config, window, cx));
        Self::with_terminal(terminal, SourceKind::Replay(label.to_owned()), window, cx)
    }

    /// A pane replaying the file at `path`.
    pub fn replay_file(
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> std::io::Result<Self> {
        let recording = Recording::open(path)?;
        let label = path
            .file_name()
            .map_or_else(|| "replay".into(), |n| n.to_string_lossy().into_owned());
        Ok(Self::replay(
            &label,
            ReplaySource::new(recording),
            None,
            window,
            cx,
        ))
    }

    /// A demo pane showing `row`'s canned screen.
    pub fn demo(row: &Row, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let source = crate::demo::ScreenSource::new(crate::demo::screen(row));
        let engine = Engine::new(source, engine_options());
        let config = config(cx);
        let terminal = cx.new(|cx| TerminalState::new(engine, config, window, cx));
        let mut pane = Self::with_terminal(terminal, SourceKind::Demo(row.key.clone()), window, cx);
        pane.row = Some(row.clone());
        pane
    }

    /// A pane on `host` fed by `source`; `status` carries its connection state.
    pub fn remote(
        host: &str,
        source: RemoteSource,
        status: smol::channel::Receiver<RemoteStatus>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let link = source.link();
        let engine = Engine::new(source, engine_options());
        let config = config(cx);
        let terminal = cx.new(|cx| TerminalState::new(engine, config, window, cx));
        let mut pane =
            Self::with_terminal(terminal, SourceKind::Remote(host.to_owned()), window, cx);
        pane.link = Some(link);
        pane.remote_status = Some(RemoteStatus::Connecting);
        pane._status_task = Some(cx.spawn(async move |this, cx| {
            while let Ok(status) = status.recv().await {
                if this
                    .update(cx, |pane, cx| {
                        pane.remote_status = Some(status);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        pane
    }

    /// The connection state of a remote pane.
    pub fn remote_status(&self) -> Option<&RemoteStatus> {
        self.remote_status.as_ref()
    }

    fn with_terminal(
        terminal: Entity<TerminalState>,
        kind: SourceKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = Self::hooks(&terminal, window, cx);
        Self {
            terminal,
            kind,
            remote_status: None,
            link: None,
            row: None,
            slot: Slot::default(),
            bounds: Rc::default(),
            host_state: HostState::Idle,
            _status_task: None,
            _tick: None,
            pastes: paste::Queue::default(),
            paste_job: None,
            drop_files: None,
            ports: (Vec::new(), 0),
            history_off: false,
            moving: false,
            _subscriptions: subscriptions,
        }
    }

    /// The pane's window-bound hooks: terminal events and focus reporting.
    fn hooks(
        terminal: &Entity<TerminalState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Subscription> {
        let focus = terminal.read(cx).focus_handle().clone();
        vec![
            cx.observe(terminal, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                terminal,
                window,
                |pane, _, event: &TerminalEvent, window, cx| match event {
                    TerminalEvent::TitleChanged | TerminalEvent::Focused => cx.notify(),
                    TerminalEvent::PasteUpload(content) => {
                        pane.request_paste(content.clone(), window, cx);
                    }
                    TerminalEvent::PasteCancel => pane.cancel_paste(cx),
                    _ => {}
                },
            ),
            // Viewing a done agent marks it seen (spec 003); the workspace also reports window
            // activation changes.
            cx.on_focus(&focus, window, |pane, window, cx| {
                pane.report_focus(window, cx);
                cx.notify();
            }),
            cx.on_blur(&focus, window, |pane, window, cx| {
                pane.report_focus(window, cx);
                cx.notify();
            }),
        ]
    }

    /// The pane leaves its window's dock for another window (spec 021 tear-off): the removal
    /// that follows is not a close.
    pub fn set_moving(&mut self) {
        self.moving = true;
    }

    /// Re-creates the window-bound hooks in the window the pane moved to (research R12): the
    /// attachment, the emulator and the status pump keep running, so nothing is lost or repeated.
    pub fn rebind(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.moving = false;
        self._subscriptions = Self::hooks(&self.terminal, window, cx);
        self.terminal.update(cx, |t, cx| t.rebind(window, cx));
    }

    /// The pane's host label, for messages.
    fn host_label(&self) -> String {
        match &self.kind {
            SourceKind::Remote(host) => crate::remote::host_label(host),
            _ => crate::remote::host_label("local"),
        }
    }

    /// An image or files to paste into this pane's session (a paste gesture or a drop).
    fn request_paste(
        &mut self,
        content: ClipboardContent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (items, notes) = paste::items(content);
        for note in notes {
            window.push_notification(note, cx);
        }
        if items.is_empty() {
            return;
        }
        if let Err(message) = paste::check_limits(&items) {
            window.push_notification(message, cx);
            return;
        }
        if let Some(job) = self.pastes.push(items) {
            self.start_paste(job, window, cx);
        }
    }

    /// Runs one job: uploads and pastes through the host's connected client.
    fn start_paste(&mut self, items: Vec<PasteItem>, window: &mut Window, cx: &mut Context<Self>) {
        let host_label = self.host_label();
        let target = match &self.kind {
            SourceKind::Remote(host) => self
                .link
                .as_ref()
                .and_then(SessionLink::id)
                .zip(crate::remote::connected_client(host)),
            _ => None,
        };
        let Some((session, client)) = target else {
            window.push_notification(format!("Not connected to {host_label}"), cx);
            self.paste_finished(window, cx);
            return;
        };
        let (tx, rx) = smol::channel::unbounded();
        let task = crate::remote::runtime().spawn(paste::run_job(
            client,
            host_label,
            session.to_string(),
            items,
            tx,
        ));
        let events = cx.spawn_in(window, async move |this, cx| {
            while let Ok(event) = rx.recv().await {
                let done = matches!(event, JobEvent::Done(_));
                if this
                    .update_in(cx, |pane, window, cx| pane.paste_event(event, window, cx))
                    .is_err()
                    || done
                {
                    return;
                }
            }
        });
        // Progress shows only for a job still running after a moment.
        let timer = cx.spawn(async move |this, cx| {
            smol::Timer::after(paste::PROGRESS_AFTER).await;
            let _ = this.update(cx, |pane, cx| pane.show_paste_progress(cx));
        });
        timer.detach();
        self.paste_job = Some(PasteJob {
            task,
            _events: events,
            started: Instant::now(),
            progress: None,
        });
    }

    fn paste_event(&mut self, event: JobEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            JobEvent::Progress(p) => {
                if let Some(job) = &mut self.paste_job {
                    job.progress = Some(p);
                    if self.paste_shown() {
                        cx.notify();
                    }
                }
            }
            JobEvent::Done(result) => {
                if let Err(failure) = result {
                    window.push_notification(paste::failure_text(&failure), cx);
                }
                self.paste_finished(window, cx);
            }
        }
    }

    /// The running job ended (or could not start): the next one starts.
    fn paste_finished(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_job = None;
        self.set_paste_busy(false, cx);
        if let Some(next) = self.pastes.finished() {
            self.start_paste(next, window, cx);
        }
        cx.notify();
    }

    /// Cancel (button or Esc): the upload stops, nothing more is pasted.
    fn cancel_paste(&mut self, cx: &mut Context<Self>) {
        self.paste_job = None;
        self.pastes.cancel();
        self.set_paste_busy(false, cx);
        cx.notify();
    }

    fn paste_shown(&self) -> bool {
        self.paste_job
            .as_ref()
            .is_some_and(|j| j.started.elapsed() >= paste::PROGRESS_AFTER)
    }

    fn show_paste_progress(&mut self, cx: &mut Context<Self>) {
        if self.paste_shown() {
            self.set_paste_busy(true, cx);
            cx.notify();
        }
    }

    fn set_paste_busy(&self, busy: bool, cx: &mut Context<Self>) {
        self.terminal
            .update(cx, |terminal, _| terminal.set_paste_busy(busy));
    }

    /// The header's paste progress and its cancel button, once shown.
    fn paste_element(&self, look: &Look, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.paste_shown() {
            return None;
        }
        let text = self
            .paste_job
            .as_ref()?
            .progress
            .as_ref()
            .map_or_else(|| "Uploading…".to_owned(), paste::progress_text);
        Some(
            h_flex()
                .flex_none()
                .gap(px(4.))
                .items_center()
                .child(
                    div()
                        .text_size(px(TEXT_SMALL))
                        .text_color(look.muted)
                        .child(text),
                )
                .child(
                    Button::new("pane-paste-cancel")
                        .ghost()
                        .xsmall()
                        .icon(IconName::Close)
                        .tooltip("Cancel paste")
                        .on_click(cx.listener(|pane, _, _, cx| {
                            cx.stop_propagation();
                            pane.cancel_paste(cx);
                        })),
                )
                .into_any_element(),
        )
    }

    pub fn terminal(&self) -> &Entity<TerminalState> {
        &self.terminal
    }

    pub fn kind(&self) -> &SourceKind {
        &self.kind
    }

    /// The roster key of the session this pane shows, once known (remote and demo panes).
    pub fn session_key(&self) -> Option<RowKey> {
        match &self.kind {
            SourceKind::Remote(host) => self.link.as_ref()?.id().map(|id| RowKey::Session {
                host: host.clone(),
                id,
            }),
            SourceKind::Demo(key) => Some(key.clone()),
            SourceKind::Replay(_) => None,
        }
    }

    /// Tells the session whether the owner is looking at it (focused pane, active window).
    pub fn report_focus(&self, window: &Window, cx: &App) {
        if let Some(link) = &self.link {
            let focused = self.terminal.read(cx).focus_handle().is_focused(window);
            link.set_focused(focused && window.is_window_active());
        }
    }

    /// The session's forwarded ports for the header; re-renders only when they changed.
    pub fn set_ports(
        &mut self,
        ports: (Vec<crate::ports::PaneLink>, usize),
        cx: &mut Context<Self>,
    ) {
        if self.ports != ports {
            self.ports = ports;
            cx.notify();
        }
    }

    /// After the cwd: up to two `localhost:<port>` links, then `+n` (the Ports view filtered to
    /// the session). They shrink and clip before the cwd does.
    fn port_links(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (links, more) = &self.ports;
        if links.is_empty() && *more == 0 {
            return None;
        }
        let name = self.row.as_ref().map(Row::display_name).unwrap_or_default();
        let more = (*more > 0).then(|| {
            Button::new("pane-ports-more")
                .ghost()
                .xsmall()
                .label(format!("+{more}"))
                .tooltip("Show ports")
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(PaneEvent::ShowPorts(name.clone()));
                }))
        });
        Some(
            h_flex()
                .min_w_0()
                .overflow_hidden()
                .gap(px(2.))
                .children(links.iter().map(|link| {
                    let url = link.url.clone();
                    Button::new(ElementId::Name(format!("pane-port-{}", link.port).into()))
                        .ghost()
                        .xsmall()
                        .label(link.label.clone())
                        .tooltip(link.tooltip.clone())
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            cx.open_url(&url);
                        })
                }))
                .children(more)
                .into_any_element(),
        )
    }

    /// The row this pane shows; re-renders only when it changed.
    pub fn set_row(&mut self, row: Option<Row>, cx: &mut Context<Self>) {
        if self.row != row {
            self.row = row;
            cx.notify();
        }
    }

    /// The pane's host state; a scheduled next attempt re-renders its countdown every second.
    pub fn set_host_state(&mut self, state: HostState, cx: &mut Context<Self>) {
        if self.host_state == state {
            return;
        }
        let was_counting = self.host_state.next_at_ms().is_some();
        self.host_state = state;
        if self.host_state.next_at_ms().is_some() && !was_counting {
            self._tick = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(1))
                        .await;
                    let ticking = this.update(cx, |pane, cx| {
                        cx.notify();
                        pane.host_state.next_at_ms().is_some()
                    });
                    if !matches!(ticking, Ok(true)) {
                        break;
                    }
                }
            }));
        }
        cx.notify();
    }

    /// The host turned recording off (`HISTORY_OFF`, spec 019).
    pub fn set_history_off(&mut self, off: bool, cx: &mut Context<Self>) {
        if self.history_off != off {
            self.history_off = off;
            cx.notify();
        }
    }

    /// The header's history menu (spec 019 "Recording controls"): only for sessions on a host
    /// with history.
    fn history_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let SourceKind::Remote(host) = &self.kind else {
            return None;
        };
        self.link.as_ref()?.id()?;
        if !crate::remote::connected_client(host).is_some_and(|c| c.has_history()) {
            return None;
        }
        let record = self.row.as_ref().is_none_or(|r| r.record);
        let off = self.history_off;
        let label = crate::remote::host_label(host);
        let pane = cx.entity().downgrade();
        Some(
            Button::new("pane-history")
                .ghost()
                .xsmall()
                .icon(IconName::Ellipsis)
                .tooltip("History")
                .dropdown_menu(move |menu, _, _| {
                    let emit = |event: PaneEvent| {
                        let pane = pane.clone();
                        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                            let _ = pane.update(cx, |_, cx| cx.emit(event.clone()));
                        }
                    };
                    let record_item = PopupMenuItem::new(if off {
                        crate::history::history_off_text(&label)
                    } else {
                        "Record history".to_owned()
                    })
                    .checked(record && !off)
                    .disabled(off)
                    .on_click(emit(PaneEvent::Record(!record)));
                    menu.item(
                        PopupMenuItem::new("Search this session's history…")
                            .on_click(emit(PaneEvent::SearchHistory)),
                    )
                    .separator()
                    .item(record_item)
                    .item(
                        PopupMenuItem::new("Forget recorded history…")
                            .on_click(emit(PaneEvent::ForgetHistory)),
                    )
                })
                .into_any_element(),
        )
    }

    /// The card's last laid-out bounds.
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.bounds.get()
    }

    /// Tab and dock label: the agent and project when the roster knows them.
    pub fn label(&self, cx: &App) -> SharedString {
        if let Some(row) = &self.row {
            return row.title().into();
        }
        let title = self.terminal.read(cx).title();
        match &self.kind {
            _ if !title.is_empty() => title.clone(),
            SourceKind::Replay(name) => format!("Replay · {name}").into(),
            SourceKind::Remote(host) => crate::remote::host_label(host).into(),
            SourceKind::Demo(_) => "Demo".into(),
        }
    }

    /// Left of the header: agent (strong), then "project · host · cwd".
    fn heading(&self, cx: &App) -> (SharedString, SharedString) {
        if let Some(row) = &self.row {
            let mut rest = Vec::new();
            if !row.project.is_empty() {
                rest.push(row.project.clone());
            }
            rest.push(row.host_label.clone());
            if !row.cwd.is_empty() {
                rest.push(row.cwd.clone());
            }
            rest.extend(row.from_origin());
            return (row.agent.clone().into(), rest.join(" · ").into());
        }
        let host = match &self.kind {
            SourceKind::Remote(host) => crate::remote::host_label(host),
            SourceKind::Replay(_) => "replay".into(),
            SourceKind::Demo(_) => crate::remote::host_label("local"),
        };
        (self.label(cx), host.into())
    }

    /// Right of the header: the pane's own attachment trouble, then the host's state, then the
    /// agent's state.
    fn phrase(&self, look: &Look) -> Option<Phrase> {
        let plain = |text: String, color: Hsla| Phrase {
            text,
            color,
            mark: None,
            sign_in: false,
            reattach: false,
        };
        let host = match &self.kind {
            SourceKind::Remote(host) => host.as_str(),
            _ => "",
        };
        let own = self.remote_status.as_ref().and_then(|s| {
            let (text, tone) = s.label_on(host)?;
            let color = match tone {
                Tone::Muted => look.muted,
                Tone::Red => look.error,
            };
            Some((s, text, color))
        });
        if let Some((status, text, color)) = &own
            && matches!(status, RemoteStatus::Detached | RemoteStatus::Unreachable)
        {
            return Some(Phrase {
                reattach: **status == RemoteStatus::Unreachable,
                ..plain(text.clone(), *color)
            });
        }
        if !host.is_empty()
            && let Some(text) = self.host_state.label(now_ms())
        {
            let color = if self.host_state.label_is_text() {
                look.text
            } else {
                look.muted
            };
            return Some(Phrase {
                mark: self.host_state.mark(),
                sign_in: matches!(self.host_state, HostState::SignIn { .. }),
                ..plain(text, color)
            });
        }
        if let Some((_, text, color)) = own {
            return Some(plain(text, color));
        }
        let row = self.row.as_ref()?;
        let age = row.age(now_ms());
        let (text, color) = match row.group() {
            Group::NeedsYou => ("Waiting for you", look.red_light),
            Group::Working => ("Working", look.muted),
            Group::Done => ("Done", look.muted),
            Group::Idle if row.exited.is_some() => ("Exited", look.muted),
            Group::Idle => return None,
        };
        Some(plain(format!("{text} · {age}"), color))
    }
}

impl EventEmitter<PaneEvent> for TerminalPane {}
impl EventEmitter<PanelEvent> for TerminalPane {}

impl Focusable for TerminalPane {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.terminal.read(cx).focus_handle().clone()
    }
}

impl BasePanel for TerminalPane {
    fn panel_name(&self) -> &'static str {
        "TerminalPane"
    }

    fn on_added_to(&mut self, group: WeakEntity<TabGroup>, _: &mut Window, cx: &mut Context<Self>) {
        self.slot.added_to(group);
        cx.notify();
    }

    fn set_zoomed(&mut self, zoomed: bool, _: &mut Window, cx: &mut Context<Self>) {
        self.slot.set_zoomed(zoomed);
        cx.notify();
    }

    /// A tab's close in the dock removes the pane without the workspace: tell it.
    fn on_removed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if !self.moving {
            cx.emit(PaneEvent::Close);
        }
    }
}

impl Panel for TerminalPane {
    fn title(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.label(cx)
    }

    /// The pane draws its own header (the approved mock); the dock's title bar would repeat it.
    fn title_bar(&self, _: &App) -> bool {
        false
    }

    fn inner_padding(&self, _: &App) -> bool {
        false
    }
}

/// The catch-light along a card's top edge: transparent → bright → transparent (two 2-stop
/// gradients, the only kind GPUI draws).
fn catch_light(look: &Look) -> impl IntoElement {
    let clear = look.catch_light.opacity(0.);
    let half = |from: Hsla, to: Hsla| {
        div().h_full().flex_1().bg(linear_gradient(
            90.,
            linear_color_stop(from, 0.),
            linear_color_stop(to, 1.),
        ))
    };
    h_flex()
        .absolute()
        .top_0()
        .left(px(60.))
        .right(px(60.))
        .h(px(1.5))
        .child(half(clear, look.catch_light))
        .child(half(look.catch_light, clear))
}

impl TerminalPane {
    /// The status phrase: host mark, text (a click reattaches after a host-link loss), and
    /// "Sign in" when the host waits for the owner.
    fn phrase_element(&self, phrase: Phrase, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let host = match &self.kind {
            SourceKind::Remote(host) => host.clone(),
            _ => String::new(),
        };
        let hover = look.text;
        let text = div()
            .id("pane-phrase")
            .flex_none()
            .text_size(px(TEXT_SMALL))
            .text_color(phrase.color)
            .child(phrase.text)
            .when(phrase.reattach, |s| {
                s.cursor_pointer()
                    .hover(move |s| s.text_color(hover))
                    .on_click(cx.listener(|pane, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(link) = &pane.link {
                            link.reattach();
                        }
                    }))
            });
        h_flex()
            .flex_none()
            .gap(px(6.))
            .items_center()
            .children(
                phrase
                    .mark
                    .map(|m| host_mark(m, look, sweep_at(now_ms(), look.reduced_motion))),
            )
            .child(text)
            .when(phrase.sign_in, |s| {
                s.child(
                    Button::new("pane-sign-in")
                        .small()
                        .primary()
                        .label("Sign in")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(PaneEvent::SignIn(host.clone()));
                        })),
                )
            })
            .into_any_element()
    }
}

impl Render for TerminalPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let focused = self.terminal.read(cx).focus_handle().is_focused(window);
        let (agent, rest) = self.heading(cx);
        let phrase = self
            .phrase(&look)
            .map(|phrase| self.phrase_element(phrase, &look, cx));
        let pasting = self.paste_element(&look, cx);
        let links = self.port_links(cx);
        let history = self.history_menu(cx);
        // The drop target shows while files are dragged over the terminal (spec 012).
        let dropping = self.drop_files.filter(|_| cx.has_active_drag());
        let drop_label =
            dropping.map(|n| paste::drop_label(n, &self.label(cx), &self.host_label()));
        let mark = self.row.as_ref().map(Row::mark);
        let badge = self
            .row
            .as_ref()
            .and_then(|row| keys_badge("pane-keys", &row.keys, &look));
        // Spec 020: the task's issue key after the agent; a click opens the issue.
        let task_chip = self.row.as_ref().and_then(|row| row.task.clone()).map(|t| {
            let (url, title) = (t.url.clone(), SharedString::from(t.title.clone()));
            div()
                .id("pane-task")
                .flex_none()
                .px(px(6.))
                .rounded(px(crate::ui::theme::RADIUS_SM))
                .border_1()
                .border_color(look.divider)
                .font_family(crate::ui::theme::MONO_FAMILY)
                .text_size(px(TEXT_SMALL))
                .text_color(look.muted)
                .cursor_pointer()
                .child(t.key)
                .tooltip(move |window, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(title.clone()).build(window, cx)
                })
                .on_click(move |_, _, cx| cx.open_url(&url))
        });
        let radius = px(RADIUS_MD);
        let label = self.label(cx);
        let panel = PanelId::from(cx.entity_id());
        let focus = self.terminal.read(cx).focus_handle().clone();
        let controls =
            dock_chrome::controls(&self.slot, "Close pane (the session keeps running)", {
                let pane = cx.entity().downgrade();
                move |_, cx| {
                    let _ = pane.update(cx, |_, cx| cx.emit(PaneEvent::Close));
                }
            });
        let header = dock_chrome::header(h_flex().id("pane-header"), panel, &self.slot, label, cx)
            .relative()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                focus.focus(window, cx)
            })
            .flex_none()
            .h(px(42.))
            .px(px(20.))
            .gap(px(8.))
            .items_center()
            .rounded_t(radius)
            .bg(look.fill(Surface::Content))
            .border_b_1()
            .border_color(look.divider)
            .text_size(px(TEXT_BODY))
            .when(focused, |s| s.child(catch_light(&look)))
            .when_some(mark, |s, mark| s.child(status_mark(mark, &look, 0.)))
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(look.text)
                    .child(agent),
            )
            .children(task_chip)
            .child(
                div()
                    .flex_1()
                    .min_w(px(120.))
                    .truncate()
                    .text_color(look.muted)
                    .child(rest),
            )
            .children(links)
            .when(self.row.as_ref().is_some_and(|r| !r.record), |s| {
                s.child(
                    div()
                        .flex_none()
                        .text_size(px(TEXT_SMALL))
                        .text_color(look.muted)
                        .child("not recording"),
                )
            })
            .children(badge)
            .children(pasting)
            .children(phrase)
            .children(history)
            .child(controls);
        let card = v_flex()
            .size_full()
            .rounded(radius)
            .border_1()
            .border_color(if dropping.is_some() {
                look.text
            } else {
                look.edge_outer
            })
            .shadow(vec![look.catch_light_edge()])
            .child(header)
            .child(
                div()
                    .id("pane-body")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .on_drag_move::<ExternalPaths>(cx.listener(
                        |pane, event: &DragMoveEvent<ExternalPaths>, _, cx| {
                            let over = event.bounds.contains(&event.event.position);
                            let files = over.then(|| event.drag(cx).paths().len());
                            if pane.drop_files != files {
                                pane.drop_files = files;
                                cx.notify();
                            }
                        },
                    ))
                    .on_drop(cx.listener(|pane, paths: &ExternalPaths, window, cx| {
                        pane.drop_files = None;
                        // Our own drag-out copies coming back are not pasted (spec 015).
                        let base = crate::files::drag_out::base();
                        let paths: Vec<_> = paths
                            .paths()
                            .iter()
                            .filter(|p| !crate::files::drag_out::is_own(p, &base))
                            .cloned()
                            .collect();
                        if paths.is_empty() {
                            return;
                        }
                        pane.request_paste(ClipboardContent::Files(paths), window, cx);
                    }))
                    .child(
                        Terminal::new("terminal", &self.terminal)
                            .size_full()
                            .rounded_b(radius),
                    )
                    .when_some(drop_label, |s, label| {
                        s.child(
                            div()
                                .absolute()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(
                                    div()
                                        .px(px(16.))
                                        .py(px(10.))
                                        .rounded(px(RADIUS_LG))
                                        .bg(look.fill(Surface::Overlay))
                                        .border_1()
                                        .border_color(look.edge_outer)
                                        .shadow(look.overlay_shadow())
                                        .text_size(px(TEXT_BODY))
                                        .text_color(look.text)
                                        .child(label),
                                ),
                        )
                    }),
            );
        let bounds = self.bounds.clone();
        // Half the 8 px gap on every side, so neighbouring cards stand 8 px apart.
        div()
            .size_full()
            .relative()
            .p(px(GAP / 2.))
            .child(
                canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(card)
    }
}
