//! A terminal pane: a dock panel hosting one terminal, with the spectral edge when focused.

use std::path::Path;

use gpui_kit::base::v_flex;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::*;

use crate::remote::{RemoteSource, RemoteStatus, Tone};
use crate::replay::{Recording, ReplaySource};
use crate::terminal::{
    Engine, LocalTerminalOptions, Terminal, TerminalConfig, TerminalEvent, TerminalState,
};
use crate::ui::theme::Pryzmat;
use crate::workloads::engine_options;

/// Where a pane's bytes come from (data-model.md `Pane.source kind`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Local,
    Replay(String),
    Remote(String),
}

pub struct TerminalPane {
    terminal: Entity<TerminalState>,
    kind: SourceKind,
    /// Connection state of a remote pane.
    remote_status: Option<RemoteStatus>,
    _status_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl TerminalPane {
    /// A pane with a local shell (pwsh, else Windows PowerShell), not a daemon session: it ends
    /// with the window (Windows until spec 007; the fallback shell elsewhere).
    pub fn local(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = TerminalConfig::default().with_colors(Pryzmat::get(cx).terminal_colors());
        let options = LocalTerminalOptions::default().with_engine(engine_options());
        let terminal = cx.new(|cx| TerminalState::local(options, config, window, cx));
        Self::with_terminal(terminal, SourceKind::Local, cx)
    }

    /// A pane replaying `recording`, optionally at a fixed grid and looping.
    pub fn replay(
        label: &str,
        source: ReplaySource,
        fixed_grid: Option<(u16, u16)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut config = TerminalConfig::default().with_colors(Pryzmat::get(cx).terminal_colors());
        if let Some((columns, rows)) = fixed_grid {
            config = config.with_fixed_grid(columns, rows);
        }
        let engine = Engine::new(source, engine_options());
        let terminal = cx.new(|cx| TerminalState::new(engine, config, window, cx));
        Self::with_terminal(terminal, SourceKind::Replay(label.to_owned()), cx)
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

    /// A pane on `host` fed by `source`; `status` carries its connection state.
    pub fn remote(
        host: &str,
        source: RemoteSource,
        status: smol::channel::Receiver<RemoteStatus>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let config = TerminalConfig::default().with_colors(Pryzmat::get(cx).terminal_colors());
        let engine = Engine::new(source, engine_options());
        let terminal = cx.new(|cx| TerminalState::new(engine, config, window, cx));
        let mut pane = Self::with_terminal(terminal, SourceKind::Remote(host.to_owned()), cx);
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
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe(&terminal, |_, _, cx| cx.notify()),
            cx.subscribe(&terminal, |_, _, event: &TerminalEvent, cx| {
                if matches!(event, TerminalEvent::TitleChanged | TerminalEvent::Focused) {
                    cx.notify();
                }
            }),
        ];
        Self {
            terminal,
            kind,
            remote_status: None,
            _status_task: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn terminal(&self) -> &Entity<TerminalState> {
        &self.terminal
    }

    fn label(&self, cx: &App) -> SharedString {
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
        }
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
}

impl Render for TerminalPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Pryzmat::get(cx);
        let focused = self.terminal.read(cx).focus_handle().is_focused(window);
        // The One Edge Rule: the spectral gradient only on the focused pane, a neutral
        // hairline elsewhere.
        let [red, amber, green, blue, violet] = look.spectrum;
        let edge = if focused {
            div().h(px(2.)).w_full().flex().children(
                [red, amber, green, blue, violet]
                    .windows(2)
                    .map(|pair| {
                        div().h_full().flex_1().bg(linear_gradient(
                            90.,
                            linear_color_stop(pair[0], 0.),
                            linear_color_stop(pair[1], 1.),
                        ))
                    })
                    .collect::<Vec<_>>(),
            )
        } else {
            div()
                .h(px(2.))
                .w_full()
                .border_t_1()
                .border_color(look.border)
        };
        let host = match &self.kind {
            SourceKind::Remote(host) => host.as_str(),
            _ => "",
        };
        let status = self
            .remote_status
            .as_ref()
            .and_then(|s| s.label_on(host))
            .map(|(text, tone)| {
                let dot = match tone {
                    Tone::Muted => look.muted,
                    Tone::Amber => amber,
                    Tone::Red => red,
                };
                div()
                    .absolute()
                    .top_2()
                    .right_2()
                    .px_2()
                    .py_1()
                    .rounded(px(crate::ui::theme::RADIUS_SM))
                    .bg(look.overlay)
                    .border_1()
                    .border_color(look.border)
                    .text_size(px(11.))
                    .text_color(look.text)
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().size(px(6.)).rounded_full().bg(dot))
                    .child(text)
            });
        v_flex().size_full().child(edge).child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(Terminal::new("terminal", &self.terminal))
                .children(status),
        )
    }
}
