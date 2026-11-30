//! A terminal pane: one terminal on a glass card with the mock's header (agent, project · host ·
//! cwd, status phrase), drawn by the pane itself so the dock's own title bar is declined.

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::dock::{
    BasePanel, DockArea, DockPlacement, DragPanel, Panel, PanelEvent, PanelId,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::glass::Surface;
use crate::remote::{RemoteSource, RemoteStatus, SessionLink, Tone};
use crate::replay::{Recording, ReplaySource};
use crate::roster::{Group, Row, RowKey};
use crate::terminal::{
    Engine, LocalTerminalOptions, Terminal, TerminalConfig, TerminalEvent, TerminalState,
};
use crate::ui::marks::status_mark;
use crate::ui::sidebar::now_ms;
use crate::ui::theme::{GAP, Look, RADIUS_MD, TEXT_BODY, TEXT_SMALL};
use crate::workloads::engine_options;

/// Where a pane's bytes come from (data-model.md `Pane.source kind`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Local,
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
    /// The dock holding this pane: the header drags the pane to another card's edge.
    dock: Option<WeakEntity<DockArea>>,
    /// Where the card was last laid out (directional focus moves).
    bounds: Rc<Cell<Bounds<Pixels>>>,
    _status_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

fn config(cx: &App) -> TerminalConfig {
    TerminalConfig::default().with_colors(Look::get(cx).terminal_colors())
}

impl TerminalPane {
    /// A pane with a local shell (pwsh, else Windows PowerShell), not a daemon session: it ends
    /// with the window (Windows until spec 007; the fallback shell elsewhere).
    pub fn local(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let options = LocalTerminalOptions::default().with_engine(engine_options());
        let config = config(cx);
        let terminal = cx.new(|cx| TerminalState::local(options, config, window, cx));
        Self::with_terminal(terminal, SourceKind::Local, window, cx)
    }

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
        let focus = terminal.read(cx).focus_handle().clone();
        let subscriptions = vec![
            cx.observe(&terminal, |_, _, cx| cx.notify()),
            cx.subscribe(&terminal, |_, _, event: &TerminalEvent, cx| {
                if matches!(event, TerminalEvent::TitleChanged | TerminalEvent::Focused) {
                    cx.notify();
                }
            }),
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
        ];
        Self {
            terminal,
            kind,
            remote_status: None,
            link: None,
            row: None,
            dock: None,
            bounds: Rc::default(),
            _status_task: None,
            _subscriptions: subscriptions,
        }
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
            SourceKind::Local | SourceKind::Replay(_) => None,
        }
    }

    /// Tells the session whether the owner is looking at it (focused pane, active window).
    pub fn report_focus(&self, window: &Window, cx: &App) {
        if let Some(link) = &self.link {
            let focused = self.terminal.read(cx).focus_handle().is_focused(window);
            link.set_focused(focused && window.is_window_active());
        }
    }

    /// The row this pane shows; re-renders only when it changed.
    pub fn set_row(&mut self, row: Option<Row>, cx: &mut Context<Self>) {
        if self.row != row {
            self.row = row;
            cx.notify();
        }
    }

    pub fn set_dock(&mut self, dock: WeakEntity<DockArea>) {
        self.dock = Some(dock);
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
            // Always say it: this pane does not survive the window (spec 006 FR-007).
            SourceKind::Local if title.is_empty() => {
                let shell = if cfg!(windows) {
                    "PowerShell"
                } else {
                    "Local shell"
                };
                format!("{shell} · not persistent").into()
            }
            SourceKind::Local => format!("{title} · not persistent").into(),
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
            return (row.agent.clone().into(), rest.join(" · ").into());
        }
        let host = match &self.kind {
            SourceKind::Remote(host) => crate::remote::host_label(host),
            SourceKind::Replay(_) => "replay".into(),
            _ => "This computer".into(),
        };
        (self.label(cx), host.into())
    }

    /// Right of the header: connection trouble first, then the agent's state.
    fn phrase(&self, look: &Look) -> Option<(String, Hsla)> {
        let host = match &self.kind {
            SourceKind::Remote(host) => host.as_str(),
            _ => "",
        };
        if let Some((text, tone)) = self.remote_status.as_ref().and_then(|s| s.label_on(host)) {
            let color = match tone {
                Tone::Muted | Tone::Amber => look.muted,
                Tone::Red => look.error,
            };
            return Some((text, color));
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
        Some((format!("{text} · {age}"), color))
    }
}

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

impl Render for TerminalPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let focused = self.terminal.read(cx).focus_handle().is_focused(window);
        let (agent, rest) = self.heading(cx);
        let phrase = self.phrase(&look);
        let mark = self.row.as_ref().map(Row::mark);
        let radius = px(RADIUS_MD);
        let label = self.label(cx);
        let panel = PanelId::from(cx.entity_id());
        let node = self.dock.as_ref().and_then(|dock| {
            dock.upgrade()?
                .read(cx)
                .layout(DockPlacement::Center)?
                .find_panel_node(panel)
        });
        let focus = self.terminal.read(cx).focus_handle().clone();
        let header = h_flex()
            .id("pane-header")
            .relative()
            .cursor_grab()
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                focus.focus(window, cx)
            })
            .when_some(node, |s, node| {
                s.on_drag(DragPanel::new(panel, node), move |drag, offset, _, cx| {
                    cx.stop_propagation();
                    drag.set_drag_offset(offset);
                    drag.set_preview_size(size(px(180.), px(30.)));
                    let label = label.clone();
                    cx.new(|_| DragPreview { label })
                })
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
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(look.muted)
                    .child(rest),
            )
            .when_some(phrase, |s, (text, color)| {
                s.child(
                    div()
                        .flex_none()
                        .text_size(px(TEXT_SMALL))
                        .text_color(color)
                        .child(text),
                )
            });
        let card = v_flex()
            .size_full()
            .rounded(radius)
            .border_1()
            .border_color(look.edge_outer)
            .shadow(vec![look.catch_light_edge()])
            .child(header)
            .child(
                div().relative().flex_1().min_h_0().child(
                    Terminal::new("terminal", &self.terminal)
                        .size_full()
                        .rounded_b(radius),
                ),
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

/// What follows the pointer while a card is dragged by its header.
struct DragPreview {
    label: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx);
        div()
            .px(px(12.))
            .py(px(6.))
            .rounded(px(crate::ui::theme::RADIUS_SM))
            .bg(look.fill(Surface::Overlay))
            .border_1()
            .border_color(look.edge_outer)
            .text_size(px(TEXT_SMALL))
            .text_color(look.text)
            .child(self.label.clone())
    }
}
