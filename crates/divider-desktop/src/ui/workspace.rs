//! The window's root view: the glass title bar and the dock holding the terminal panes.

use std::rc::Rc;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::TitleBar;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::dock::{DockArea, DockLayout, DockPlacement, DockSkin, panel_handle};
use gpui_kit::*;

use divider_client::Prompter;
use gpui_kit::component::input::{Input, InputState};

use crate::remote::RemoteSource;
use crate::ui::pane::TerminalPane;
use crate::ui::prompt;
use crate::ui::theme::{self, Pryzmat, UI_FAMILY};

pub struct Workspace {
    dock: Entity<DockArea>,
    _skin: Rc<DockSkin>,
    panes: Vec<Entity<TerminalPane>>,
    force_opaque: bool,
    /// Answers SSH prompts of every remote pane through dialogs in this window.
    prompter: Prompter,
    _prompts: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(force_opaque: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (dock, skin) = DockSkin::dock_area("workspace", Some(1), window, cx);
        let subscriptions = vec![
            // FR-012 / FR-010: follow the OS theme and transparency setting live.
            cx.observe_window_appearance(window, |this, window, cx| this.refresh_look(window, cx)),
            cx.observe_window_activation(window, |this, window, cx| this.refresh_look(window, cx)),
        ];
        let (prompter, requests) = prompt::channel();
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
        Self {
            dock,
            _skin: skin,
            panes: Vec::new(),
            force_opaque,
            prompter,
            _prompts: prompts,
            _subscriptions: subscriptions,
        }
    }

    /// The prompter remote sources of this window use.
    pub fn prompter(&self) -> Prompter {
        self.prompter.clone()
    }

    /// Adds a pane with a new session on `host` (FR-007a).
    pub fn add_remote(&mut self, host: &str, window: &mut Window, cx: &mut Context<Self>) {
        let host = host.trim().to_owned();
        if host.is_empty() {
            return;
        }
        let (status, statuses) = smol::channel::unbounded();
        let source = RemoteSource::new(host.clone(), self.prompter(), status);
        let pane = cx.new(|cx| TerminalPane::remote(&host, source, statuses, window, cx));
        self.add_pane(pane, window, cx);
    }

    /// Asks for a host: the `Host` entries of `~/.ssh/config` as buttons, or any
    /// `user@host` typed in.
    fn open_remote_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use gpui_kit::component::WindowExt as _;
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("ssh host or user@host"));
        let hosts = crate::remote::user_ssh_hosts();
        let this = cx.entity().downgrade();
        let first = std::cell::Cell::new(true);
        window.open_dialog(cx, move |dialog, window, cx| {
            if first.replace(false) {
                input.focus_handle(cx).focus(window, cx);
            }
            let open = {
                let this = this.clone();
                move |host: String, window: &mut Window, cx: &mut App| {
                    let _ = this.update(cx, |ws, cx| ws.add_remote(&host, window, cx));
                }
            };
            let buttons: Vec<Button> = hosts
                .iter()
                .enumerate()
                .map(|(i, host)| {
                    let (open, host) = (open.clone(), host.clone());
                    Button::new(("ssh-host", i))
                        .ghost()
                        .label(host.clone())
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            open(host.clone(), window, cx);
                        })
                })
                .collect();
            let (enter_input, enter_open) = (input.clone(), open.clone());
            let (ok_input, ok_open) = (input.clone(), open);
            dialog
                .title("Open remote terminal")
                .child(
                    v_flex()
                        .gap_2()
                        .child(Input::new(&input))
                        .child(h_flex().flex_wrap().gap_1().children(buttons)),
                )
                .on_ok(move |_, window, cx| {
                    let host = enter_input.read(cx).value().to_string();
                    enter_open(host, window, cx);
                    true
                })
                .footer(
                    h_flex().justify_end().child(
                        Button::new("remote-open")
                            .primary()
                            .label("Connect")
                            .on_click(move |_, window, cx| {
                                let host = ok_input.read(cx).value().to_string();
                                window.close_dialog(cx);
                                ok_open(host, window, cx);
                            }),
                    ),
                )
        });
    }

    /// Re-reads dark/light and glass availability; applies a change to the window, the
    /// component theme and every terminal.
    pub fn refresh_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let look = theme::current(self.force_opaque, window);
        let current = Pryzmat::get(cx);
        if current.mode == look.mode && current.glass == look.glass {
            return;
        }
        let colors = look.terminal_colors();
        window.set_background_appearance(look.window_background());
        theme::install(look, window, cx);
        for pane in &self.panes {
            let terminal = pane.read(cx).terminal().clone();
            terminal.update(cx, |t, cx| t.set_colors(colors.clone(), cx));
        }
        cx.notify();
    }

    pub fn panes(&self) -> &[Entity<TerminalPane>] {
        &self.panes
    }

    /// Adds `pane` as a new tab in the center group.
    pub fn add_pane(
        &mut self,
        pane: Entity<TerminalPane>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dock.update(cx, |dock, cx| {
            dock.add_panel_view(
                panel_handle(pane.clone()),
                DockPlacement::Center,
                None,
                window,
                cx,
            );
        });
        self.panes.push(pane);
        cx.notify();
    }

    /// Replaces every pane with `panes` laid out `columns` wide in rows of splits.
    pub fn set_grid(
        &mut self,
        panes: Vec<Entity<TerminalPane>>,
        columns: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let columns = columns.max(1);
        let mut rows = DockLayout::v_split();
        for chunk in panes.chunks(columns) {
            let mut row = DockLayout::h_split();
            for pane in chunk {
                row = row.child(
                    DockLayout::tabs().panel_view(panel_handle(pane.clone()), cx),
                    None,
                );
            }
            rows = rows.child(row, None);
        }
        for old in &self.panes {
            old.update(cx, |pane, cx| {
                pane.terminal().update(cx, |t, cx| t.close(cx))
            });
        }
        self.dock
            .update(cx, |dock, cx| dock.set_center(rows, window, cx));
        self.panes = panes;
        cx.notify();
    }

    fn new_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pane = cx.new(|cx| TerminalPane::local(window, cx));
        self.add_pane(pane, window, cx);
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
                use gpui_kit::component::WindowExt as _;
                window.push_notification(format!("Cannot open {}: {error}", path.display()), cx);
            }
        }
    }

    fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Pryzmat::get(cx);
        TitleBar::new().bg(look.chrome()).child(
            h_flex()
                .gap_2()
                .items_center()
                .font_family(UI_FAMILY)
                .text_size(px(13.))
                .text_color(look.text)
                .child(div().font_weight(FontWeight::SEMIBOLD).child("Divider"))
                .child(
                    // The workspace tab (one workspace in this build; see research.md).
                    div()
                        .px_2()
                        .py(px(2.))
                        .rounded(px(theme::RADIUS_SM))
                        .border_1()
                        .border_color(look.border)
                        .bg(look.content())
                        .child("Workspace"),
                )
                .child(
                    Button::new("new-shell")
                        .ghost()
                        .label("+ Shell")
                        .on_click(cx.listener(|this, _, window, cx| this.new_shell(window, cx))),
                )
                .child(
                    Button::new("open-replay")
                        .ghost()
                        .label("Open replay…")
                        .on_click(cx.listener(|this, _, window, cx| this.open_replay(window, cx))),
                )
                .child(
                    Button::new("open-remote")
                        .ghost()
                        .label("Remote…")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.open_remote_dialog(window, cx);
                        })),
                ),
        )
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (text, chrome) = {
            let look = Pryzmat::get(cx);
            (look.text, look.chrome())
        };
        v_flex()
            .size_full()
            .text_color(text)
            .child(self.title_bar(cx))
            .child(div().flex_1().min_h_0().bg(chrome).child(self.dock.clone()))
    }
}
