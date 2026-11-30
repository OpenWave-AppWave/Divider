//! A terminal pane: a dock panel hosting one terminal, with the spectral edge when focused.

use std::path::Path;

use gpui_kit::base::v_flex;
use gpui_kit::component::dock::{BasePanel, Panel, PanelEvent};
use gpui_kit::*;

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
}

pub struct TerminalPane {
    terminal: Entity<TerminalState>,
    kind: SourceKind,
    _subscriptions: Vec<Subscription>,
}

impl TerminalPane {
    /// A pane with a local shell (pwsh, else Windows PowerShell).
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
            _subscriptions: subscriptions,
        }
    }

    pub fn terminal(&self) -> &Entity<TerminalState> {
        &self.terminal
    }

    fn label(&self, cx: &App) -> SharedString {
        let title = self.terminal.read(cx).title();
        if !title.is_empty() {
            return title.clone();
        }
        match &self.kind {
            SourceKind::Local => "Local shell".into(),
            SourceKind::Replay(name) => format!("Replay · {name}").into(),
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
        v_flex().size_full().child(edge).child(
            div()
                .flex_1()
                .min_h_0()
                .child(Terminal::new("terminal", &self.terminal)),
        )
    }
}
