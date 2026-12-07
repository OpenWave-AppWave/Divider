//! The Updates panel and the update confirms (spec 013 contracts/desktop-ui.md, spec 023
//! contracts/desktop-ui.md), drawn from [`crate::updater`], where the states, texts and
//! decisions live and are tested.

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::{Disableable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use divider_client::update::{Channel, UpdateSource};

use crate::ui::theme::{Look, TEXT_BODY, TEXT_SMALL, overlay_dialog};
use crate::ui::workspace::Workspace;
use crate::updater::{self, SourceKind, State};

const HINT: &str = "Folder, file:// or https:// address of the release folder";

/// Opens the Updates panel over `workspace`.
pub fn open(workspace: Entity<Workspace>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| UpdatesView::new(workspace, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        overlay_dialog(dialog, cx)
            .title("Updates")
            .w(px(480.))
            .child(view.clone())
    });
}

/// A yes/no confirm: `lines` under the title, "Later" and `ok`.
pub fn confirm(
    title: String,
    lines: Vec<String>,
    ok: &'static str,
    on_ok: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let on_ok = std::rc::Rc::new(on_ok);
    window.open_dialog(cx, move |dialog, _, cx| {
        let look = Look::get(cx).clone();
        let on_ok = on_ok.clone();
        overlay_dialog(dialog, cx)
            .title(title.clone())
            .w(px(480.))
            .child(
                v_flex()
                    .gap(px(8.))
                    .text_size(px(TEXT_BODY))
                    .children(lines.iter().map(|l| {
                        h_flex()
                            .gap(px(8.))
                            .child(div().text_color(look.muted).child("·"))
                            .child(div().flex_1().child(l.clone()))
                    })),
            )
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("update-later")
                            .label("Later")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(Button::new("update-ok").primary().label(ok).on_click(
                        move |_, window, cx| {
                            window.close_dialog(cx);
                            on_ok(window, cx);
                        },
                    )),
            )
    });
}

pub struct UpdatesView {
    workspace: Entity<Workspace>,
    /// The panel's Source choice; the field shows only for Folder.
    kind: SourceKind,
    source: Entity<InputState>,
    /// The folder text as last saved (empty while GitHub is saved).
    committed: String,
    _subscriptions: Vec<Subscription>,
}

impl UpdatesView {
    fn new(workspace: Entity<Workspace>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Through the shell: the panel opens from inside the workspace's update, so the
        // workspace itself cannot be read here.
        let saved = crate::ui::shell::shell(cx)
            .read(cx)
            .updates
            .settings
            .source
            .clone();
        let kind = updater::kind_of(saved.as_deref());
        let committed = match kind {
            SourceKind::Folder => saved.unwrap_or_default(),
            SourceKind::GitHub => String::new(),
        };
        let initial = committed.clone();
        let source = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("C:\\divider-feed")
                .default_value(initial)
        });
        let subscriptions = vec![
            cx.observe(&workspace, |_, _, cx| cx.notify()),
            cx.subscribe_in(
                &source,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => this.commit(window, cx),
                    InputEvent::Change => cx.notify(),
                    InputEvent::Focus => {}
                },
            ),
        ];
        Self {
            workspace,
            kind,
            source,
            committed,
            _subscriptions: subscriptions,
        }
    }

    /// The Source radio: GitHub saves an absent source (a check starts when it changed);
    /// Folder shows the field with this panel's last text and saves nothing yet.
    fn select(&mut self, kind: SourceKind, window: &mut Window, cx: &mut Context<Self>) {
        if kind == self.kind {
            return;
        }
        self.kind = kind;
        match kind {
            SourceKind::GitHub => {
                self.committed.clear();
                self.workspace
                    .update(cx, |ws, cx| ws.set_update_source("", window, cx));
            }
            SourceKind::Folder => self.source.focus_handle(cx).focus(window, cx),
        }
        cx.notify();
    }

    /// Enter or blur with Folder chosen saves the text; empty saves nothing, a changed one
    /// starts a check, `github` switches to GitHub.
    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.kind != SourceKind::Folder {
            return;
        }
        let text = self.source.read(cx).value().trim().to_owned();
        if text.is_empty() || text == self.committed {
            return;
        }
        if updater::kind_of(Some(&text)) == SourceKind::GitHub {
            self.source
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.select(SourceKind::GitHub, window, cx);
            return;
        }
        self.committed = text.clone();
        self.workspace
            .update(cx, |ws, cx| ws.set_update_source(&text, window, cx));
    }

    fn choose_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose the release folder".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |view, window, cx| {
                let text = path.display().to_string();
                view.source
                    .update(cx, |input, cx| input.set_value(text, window, cx));
                view.commit(window, cx);
            });
        })
        .detach();
    }
}

impl Render for UpdatesView {
    #[allow(clippy::too_many_lines)]
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let ws = self.workspace.read(cx);
        let updates = ws.updates(cx);
        let settings = ws.update_settings(cx).clone();
        let state = updates.state.clone();
        let previous = updates
            .install
            .as_ref()
            .and_then(updater::Install::previous)
            .map(|f| updater::folder_version(&f));
        let field = self.source.read(cx).value().trim().to_owned();
        let bad = (!field.is_empty())
            .then(|| field.parse::<UpdateSource>().err())
            .flatten()
            .map(|e| e.to_string());
        let workspace = self.workspace.clone();
        let channel_index = match settings.channel {
            Channel::Stable => 0,
            Channel::Preview => 1,
        };
        v_flex()
            .gap(px(12.))
            .child(
                v_flex()
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .text_size(px(TEXT_BODY))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Divider {}", divider_client::version::VERSION))
                            .child(
                                div()
                                    .font_weight(FontWeight::NORMAL)
                                    .text_color(look.muted)
                                    .child(format!("· {}", settings.channel)),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(TEXT_SMALL))
                            .text_color(look.muted)
                            .child(state.line(&updater::clock)),
                    )
                    .when_some(state.notes(), |s, (title, body)| {
                        s.child(
                            v_flex()
                                .id("update-notes")
                                .mt(px(6.))
                                .max_h(px(8. * 16.))
                                .overflow_y_scroll()
                                .text_size(px(TEXT_SMALL))
                                .text_color(look.muted)
                                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                                .child(div().child(body)),
                        )
                    }),
            )
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .gap(px(16.))
                            .text_size(px(TEXT_BODY))
                            .child("Source")
                            .child(
                                RadioGroup::horizontal("update-source")
                                    .child(Radio::new("update-github").label("GitHub"))
                                    .child(Radio::new("update-folder").label("Folder"))
                                    .selected_index(Some(match self.kind {
                                        SourceKind::GitHub => 0,
                                        SourceKind::Folder => 1,
                                    }))
                                    .on_change(cx.listener(|this, index: &usize, window, cx| {
                                        let kind = if *index == 0 {
                                            SourceKind::GitHub
                                        } else {
                                            SourceKind::Folder
                                        };
                                        this.select(kind, window, cx);
                                    })),
                            ),
                    )
                    .when(self.kind == SourceKind::GitHub, |s| {
                        s.child(
                            div()
                                .text_size(px(TEXT_SMALL))
                                .text_color(look.muted)
                                .child(updater::github_source_line()),
                        )
                    })
                    .when(self.kind == SourceKind::Folder, |s| {
                        s.child(
                            h_flex()
                                .gap(px(8.))
                                .child(div().flex_1().child(Input::new(&self.source)))
                                .child(
                                    Button::new("update-choose")
                                        .label("Choose folder…")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.choose_folder(window, cx)
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(TEXT_SMALL))
                                .text_color(look.muted)
                                .child(bad.unwrap_or_else(|| HINT.to_owned())),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap(px(16.))
                    .text_size(px(TEXT_BODY))
                    .child("Channel")
                    .child(
                        RadioGroup::horizontal("update-channel")
                            .child(Radio::new("update-stable").label("Stable"))
                            .child(Radio::new("update-preview").label("Preview"))
                            .selected_index(Some(channel_index))
                            .on_change({
                                let workspace = workspace.clone();
                                move |index: &usize, window, cx| {
                                    let channel = if *index == 0 {
                                        Channel::Stable
                                    } else {
                                        Channel::Preview
                                    };
                                    workspace.update(cx, |ws, cx| {
                                        ws.set_update_channel(channel, window, cx);
                                    });
                                }
                            }),
                    ),
            )
            .child(
                Checkbox::new("update-auto")
                    .label("Check for updates automatically")
                    .checked(settings.auto_check)
                    .on_change({
                        let workspace = workspace.clone();
                        move |on: &bool, window, cx| {
                            workspace.update(cx, |ws, cx| ws.set_auto_check(*on, window, cx));
                        }
                    }),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .child(
                        Button::new("update-check")
                            .primary()
                            .label("Check now")
                            .disabled(state.busy())
                            .on_click({
                                let workspace = workspace.clone();
                                move |_, window, cx| {
                                    workspace.update(cx, |ws, cx| ws.check_for_updates(window, cx));
                                }
                            }),
                    )
                    .when(matches!(state, State::Ready { .. }), |s| {
                        let workspace = workspace.clone();
                        s.child(
                            Button::new("update-restart")
                                .label("Restart to update")
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    workspace.update(cx, |ws, cx| ws.restart_to_update(window, cx));
                                }),
                        )
                    })
                    .child(div().flex_1())
                    .when_some(previous, |s, version| {
                        let workspace = workspace.clone();
                        s.child(
                            Button::new("update-previous")
                                .ghost()
                                .label(format!("Use previous version ({version})"))
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    workspace.update(cx, |ws, cx| {
                                        ws.use_previous_version(window, cx);
                                    });
                                }),
                        )
                    }),
            )
    }
}
