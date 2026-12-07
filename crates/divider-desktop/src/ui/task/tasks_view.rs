//! "Tasks on <host>…" (spec 020 contracts/desktop.md): the host's tasks with their session
//! mark, issue, branch, git and write-back state, refreshed every 5 s while open, each with a
//! `…` menu; "Clean up (n)" and "Remove…" confirm first. Words and decisions come from
//! [`crate::tasks_flow`].

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariant, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, IconName, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use divider_client::task::{Credential, SessionState, TaskInfo, WriteBackState};
use divider_client::trackers::{Purpose, Trackers};
use divider_client::{Error, Prompter, code};

use super::{inline_error, on_host};
use crate::remote::host_label;
use crate::roster::{Mark, RowKey, now_ms};
use crate::tasks_flow::{self as flow, TaskAction};
use crate::ui::marks::status_mark;
use crate::ui::theme::{Look, MONO_FAMILY, TEXT_BODY, TEXT_SMALL, overlay_dialog};
use crate::ui::vault::{VaultState, deliver, small, use_vault, with_unlocked};
use crate::ui::workspace::Workspace;

/// Opens the overlay for `host`.
pub fn open(
    workspace: WeakEntity<Workspace>,
    vault: Entity<VaultState>,
    prompter: Prompter,
    host: String,
    window: &mut Window,
    cx: &mut App,
) {
    let title: SharedString = format!("Tasks on {}", host_label(&host)).into();
    let view = cx.new(|cx| TasksView::new(workspace, vault, prompter, host, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        overlay_dialog(dialog, cx)
            .title(title.clone())
            .w(px(900.))
            .child(view.clone())
    });
}

pub struct TasksView {
    workspace: WeakEntity<Workspace>,
    vault: Entity<VaultState>,
    prompter: Prompter,
    host: String,
    rows: Vec<TaskInfo>,
    loading: bool,
    error: Option<String>,
    notice: Option<String>,
    candidates: Vec<TaskInfo>,
    _tasks: Vec<Task<()>>,
}

impl TasksView {
    fn new(
        workspace: WeakEntity<Workspace>,
        vault: Entity<VaultState>,
        prompter: Prompter,
        host: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let tick = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(flow::TASKS_REFRESH).await;
                if this
                    .update_in(cx, |v, window, cx| v.load(window, cx))
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut view = Self {
            workspace,
            vault,
            prompter,
            host,
            rows: Vec::new(),
            loading: true,
            error: None,
            notice: None,
            candidates: Vec::new(),
            _tasks: vec![tick],
        };
        view.load(window, cx);
        view
    }

    /// `task.list {git: true}` and the clean-up candidates.
    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = on_host(self.host.clone(), self.prompter.clone(), |c| async move {
            let tasks = c.task_list(true).await?;
            let dry = c.task_cleanup(true).await?;
            Ok((tasks, dry.candidates))
        });
        deliver(rx, window, cx, |this, r, window, cx| {
            this.loading = false;
            match r {
                Ok((mut tasks, candidates)) => {
                    flow::sort_tasks(&mut tasks);
                    let host = this.host.clone();
                    let notes = this
                        .workspace
                        .update(cx, |ws, cx| ws.watch_write_back(&host, &tasks, cx))
                        .unwrap_or_default();
                    super::notify_write_back(this.workspace.clone(), notes, window, cx);
                    this.rows = tasks;
                    this.candidates = candidates;
                    this.error = None;
                }
                Err(e) => this.error = Some(e.to_string()),
            }
            cx.notify();
        });
    }

    /// Runs `call`, shows `done` (or the error) and re-reads the list.
    fn run<F, Fut>(&mut self, done: String, call: F, window: &mut Window, cx: &mut Context<Self>)
    where
        F: FnOnce(divider_client::Client) -> Fut + Send + 'static,
        Fut: Future<Output = Result<TaskInfo, Error>> + Send + 'static,
    {
        let rx = on_host(self.host.clone(), self.prompter.clone(), call);
        deliver(rx, window, cx, move |this, r, window, cx| {
            this.notice = Some(match r {
                Ok(_) => done,
                Err(e) => e.to_string(),
            });
            this.load(window, cx);
        });
    }

    fn act(
        &mut self,
        action: TaskAction,
        t: TaskInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = t.id.clone();
        let key = t.issue.key.clone();
        match action {
            TaskAction::OpenSession => {
                if let Some(session) = t.session {
                    window.close_dialog(cx);
                    let row = RowKey::Session {
                        host: self.host.clone(),
                        id: session,
                    };
                    let _ = self
                        .workspace
                        .update(cx, |ws, cx| ws.open_row(&row, window, cx));
                }
            }
            TaskAction::OpenIssue => cx.open_url(&t.issue.url),
            TaskAction::FinishNow => self.run(
                format!("{key}: finished, writing back"),
                move |c| async move { c.task_finish(&id).await },
                window,
                cx,
            ),
            TaskAction::RetryWriteBack => self.retry(t, window, cx),
            TaskAction::SendPrompt => self.run(
                format!("{key}: prompt sent"),
                move |c| async move { c.task_deliver(&id).await },
                window,
                cx,
            ),
            TaskAction::WriteBack(on) => self.run(
                format!("{key}: write-back {}", if on { "on" } else { "off" }),
                move |c| async move { c.task_write_back(&id, on).await },
                window,
                cx,
            ),
            TaskAction::ShowPrompt => self.show_prompt(id, key, window, cx),
            TaskAction::Remove => {
                let view = cx.entity().downgrade();
                let remove = cx.new(|_| RemoveView::new(view, t));
                window.open_dialog(cx, move |dialog, _, cx| {
                    overlay_dialog(dialog, cx)
                        .title(format!("Remove {}?", remove.read(cx).task.issue.key))
                        .w(px(520.))
                        .child(remove.clone())
                });
            }
        }
    }

    /// Re-arms from this machine's accounts first (unlocking the vault when the account keeps
    /// its token there), then retries.
    fn retry(&mut self, t: TaskInfo, window: &mut Window, cx: &mut Context<Self>) {
        let needs = t.write_back.state == WriteBackState::NeedsCredential
            || t.write_back.credential == Credential::Needs;
        let trackers = if needs {
            Trackers::load().unwrap_or_default()
        } else {
            Trackers::default()
        };
        let vault_account = trackers
            .by_id(&t.issue.account)
            .is_some_and(|a| a.vault_item().is_some());
        if vault_account && !self.vault.read(cx).is_unlocked() {
            let view = cx.entity().downgrade();
            with_unlocked(self.vault.clone(), window, cx, move |window, cx| {
                let _ = view.update(cx, |v, cx| v.retry(t, window, cx));
            });
            return;
        }
        let host = self.host.clone();
        let auth = if vault_account {
            use_vault(&self.vault, cx, |vault| {
                trackers.by_id(&t.issue.account).map(|a| {
                    divider_client::trackers::auth_for(a, Some(vault), &host, Purpose::Arm)
                })
            })
            .flatten()
            .and_then(Result::ok)
        } else {
            None
        };
        let (id, key) = (t.id.clone(), t.issue.key.clone());
        self.run(
            format!("{key}: retrying now"),
            move |c| async move {
                if let Some(a) = auth {
                    c.task_arm(a, Some(&id)).await?;
                }
                c.task_retry(&id).await
            },
            window,
            cx,
        );
    }

    fn show_prompt(
        &mut self,
        id: String,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rx = on_host(
            self.host.clone(),
            self.prompter.clone(),
            move |c| async move { c.task_show(&id).await },
        );
        deliver(rx, window, cx, move |this, r, window, cx| match r {
            Ok(shown) => {
                let editor = cx.new(|cx| {
                    let mut e = EditorState::new(window, cx)
                        .language("markdown")
                        .soft_wrap(true)
                        .line_number(false);
                    e.set_value(shown.prompt, window, cx);
                    e
                });
                editor.update(cx, |e, cx| e.set_readonly(true, cx));
                window.open_dialog(cx, move |dialog, _, cx| {
                    overlay_dialog(dialog, cx)
                        .title(format!("Prompt of {key}"))
                        .w(px(760.))
                        .child(
                            Editor::new(&editor)
                                .h(px(480.))
                                .font_family(MONO_FAMILY)
                                .text_size(px(TEXT_BODY)),
                        )
                });
            }
            Err(e) => {
                this.notice = Some(e.to_string());
                cx.notify();
            }
        });
    }

    fn cleanup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.candidates.is_empty() {
            return;
        }
        let text: SharedString = flow::cleanup_description(&self.candidates).into();
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let view = view.clone();
            alert
                .title("Clean up merged tasks?")
                .description(text.clone())
                .ok_text("Clean up")
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let _ = view.update(cx, |v, cx| {
                        let rx = on_host(v.host.clone(), v.prompter.clone(), |c| async move {
                            c.task_cleanup(false).await
                        });
                        deliver(rx, window, cx, |this, r, window, cx| {
                            this.notice = Some(match r {
                                Ok(done) => {
                                    let mut s = format!("Removed {} tasks", done.removed.len());
                                    for f in &done.failed {
                                        s.push_str(&format!(
                                            " · {} not removed: {}",
                                            f.task, f.reason
                                        ));
                                    }
                                    s
                                }
                                Err(e) => e.to_string(),
                            });
                            this.load(window, cx);
                        });
                    });
                    true
                })
        });
    }

    fn row(&self, t: &TaskInfo, now: u64, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let mark = match t.session_state {
            SessionState::Running => t
                .session
                .and_then(|id| {
                    let key = RowKey::Session {
                        host: self.host.clone(),
                        id,
                    };
                    self.workspace
                        .upgrade()?
                        .read(cx)
                        .roster_state(cx)
                        .roster
                        .get(&key)
                        .map(crate::roster::Row::mark)
                })
                .unwrap_or(Mark::Ring),
            SessionState::Exited | SessionState::Lost => Mark::DashedRing,
        };
        let wb = flow::write_back_label(t, now);
        let wb_tooltip: Option<SharedString> = match t.write_back.state {
            WriteBackState::Pending | WriteBackState::Failed => {
                t.write_back.last_error.clone().map(Into::into)
            }
            _ => None,
        };
        let sign_in = t.write_back.state == WriteBackState::NeedsCredential;
        let posted_link = t
            .write_back
            .last_link
            .clone()
            .filter(|_| t.write_back.state == WriteBackState::Posted);
        let folder = t.worktree.clone().unwrap_or_else(|| t.repo.clone());
        let folder_name = folder
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&folder)
            .to_owned();
        let id = t.id.clone();
        let actions = flow::task_actions(t);
        let view = cx.entity().downgrade();
        let task = t.clone();
        h_flex()
            .id(ElementId::Name(format!("task-row-{id}").into()))
            .h(px(46.))
            .px(px(10.))
            .gap(px(12.))
            .items_center()
            .text_size(px(TEXT_SMALL))
            .child(
                div()
                    .w(px(16.))
                    .flex_none()
                    .child(status_mark(mark, look, 0.)),
            )
            .child(
                v_flex()
                    .w(px(260.))
                    .flex_none()
                    .min_w_0()
                    .child(
                        div()
                            .font_family(MONO_FAMILY)
                            .text_color(look.muted)
                            .child(t.issue.key.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(TEXT_BODY))
                            .text_color(look.text)
                            .child(t.title.clone()),
                    ),
            )
            .child(
                v_flex()
                    .id(ElementId::Name(format!("task-branch-{id}").into()))
                    .w(px(200.))
                    .flex_none()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_color(look.text)
                            .child(t.branch.clone().unwrap_or_else(|| "no worktree".into())),
                    )
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .text_color(look.muted)
                            .child(div().truncate().child(folder_name))
                            .when(flow::worktree_missing(t), |s| s.child("missing")),
                    )
                    .tooltip(move |window, cx| Tooltip::new(folder.clone()).build(window, cx)),
            )
            .child(
                div()
                    .w(px(90.))
                    .flex_none()
                    .text_color(look.muted)
                    .child(flow::git_tags(t).join(" ")),
            )
            .child(
                h_flex()
                    .id(ElementId::Name(format!("task-wb-{id}").into()))
                    .flex_1()
                    .min_w_0()
                    .gap(px(6.))
                    .items_center()
                    .child(div().truncate().text_color(look.text).child(wb))
                    .when_some(wb_tooltip, |s, tip| {
                        s.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .when_some(posted_link, |s, link| {
                        s.child(
                            Button::new(ElementId::Name(format!("task-link-{id}").into()))
                                .ghost()
                                .xsmall()
                                .icon(IconName::ExternalLink)
                                .tooltip("Open the comment")
                                .on_click(move |_, _, cx| cx.open_url(&link)),
                        )
                    })
                    .when(sign_in, |s| {
                        s.child(
                            Button::new(ElementId::Name(format!("task-unlock-{id}").into()))
                                .ghost()
                                .xsmall()
                                .label("Unlock vault")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    let vault = this.vault.clone();
                                    // Unlocking arms the waiting tasks (the workspace
                                    // observes the vault), then the list shows it.
                                    with_unlocked(vault, window, cx, |_, _| {});
                                })),
                        )
                    }),
            )
            .child(
                Button::new(ElementId::Name(format!("task-menu-{id}").into()))
                    .ghost()
                    .xsmall()
                    .icon(IconName::Ellipsis)
                    .tooltip("Actions")
                    .dropdown_menu(move |menu, _, _| {
                        actions.iter().fold(menu, |menu, action| {
                            let (view, action, task) = (view.clone(), *action, task.clone());
                            menu.item(PopupMenuItem::new(action.label()).on_click(
                                move |_, window, cx| {
                                    let task = task.clone();
                                    let _ =
                                        view.update(cx, |v, cx| v.act(action, task, window, cx));
                                },
                            ))
                        })
                    }),
            )
            .into_any_element()
    }
}

impl Render for TasksView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let now = now_ms();
        let n = self.candidates.len();
        let rows: Vec<AnyElement> = self
            .rows
            .clone()
            .iter()
            .map(|t| self.row(t, now, &look, cx))
            .collect();
        let list_height = window.viewport_size().height * 0.6;
        v_flex()
            .w_full()
            .gap(px(8.))
            .text_size(px(TEXT_BODY))
            .child(
                h_flex()
                    .items_center()
                    .child(div().flex_1().child(small(host_label(&self.host), &look)))
                    .child(
                        Button::new("tasks-cleanup")
                            .ghost()
                            .small()
                            .label(format!("Clean up ({n})"))
                            .disabled(n == 0)
                            .on_click(cx.listener(|this, _, window, cx| this.cleanup(window, cx))),
                    ),
            )
            .children(self.error.clone().map(|e| inline_error(e, &look)))
            .when(self.rows.is_empty() && self.error.is_none(), |s| {
                s.child(small(
                    if self.loading {
                        "Loading tasks…"
                    } else {
                        "No tasks on this host"
                    },
                    &look,
                ))
            })
            .child(
                v_flex()
                    .id("tasks-list")
                    .max_h(list_height)
                    .overflow_y_scroll()
                    .children(rows),
            )
            .children(self.notice.clone().map(|n| small(n, &look)))
    }
}

/// `Remove…`: what will happen, then the refusal's reasons with `Remove anyway` (never for a
/// running session) and "Drop n pending write-backs".
struct RemoveView {
    tasks: WeakEntity<TasksView>,
    task: TaskInfo,
    refusal: Option<flow::Refusal>,
    drop: bool,
    busy: bool,
    error: Option<String>,
}

impl RemoveView {
    fn new(tasks: WeakEntity<TasksView>, task: TaskInfo) -> Self {
        Self {
            tasks,
            task,
            refusal: None,
            drop: false,
            busy: false,
            error: None,
        }
    }

    fn remove(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tasks) = self.tasks.upgrade() else {
            return;
        };
        let (host, prompter) = {
            let t = tasks.read(cx);
            (t.host.clone(), t.prompter.clone())
        };
        let opts = flow::remove_options(force, self.drop);
        let id = self.task.id.clone();
        self.busy = true;
        let rx = on_host(host, prompter, move |c| async move {
            c.task_remove(&id, opts).await
        });
        deliver(rx, window, cx, |this, r, window, cx| {
            this.busy = false;
            match r {
                Ok(done) => {
                    window.close_dialog(cx);
                    let mut text = format!("Removed {}", this.task.issue.key);
                    if let Some(k) = done.kept_branch_reason {
                        text.push_str(&format!(" · branch kept: {k}"));
                    }
                    let _ = this.tasks.update(cx, |v, cx| {
                        v.notice = Some(text);
                        v.load(window, cx);
                    });
                }
                Err(Error::Rpc(e)) if e.code == code::TASK_REFUSED => {
                    let reasons: Vec<String> = e
                        .data
                        .as_ref()
                        .and_then(|d| serde_json::from_value(d["reasons"].clone()).ok())
                        .unwrap_or_default();
                    this.refusal = Some(flow::refusal(&this.task, &reasons));
                }
                Err(e) => this.error = Some(e.to_string()),
            }
            cx.notify();
        });
        cx.notify();
    }
}

impl Render for RemoveView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let refusal = self.refusal.clone();
        let pending = refusal.as_ref().map_or(0, |r| r.pending);
        let force = refusal.as_ref().is_some_and(|r| r.force);
        let blocked = pending > 0 && !self.drop;
        v_flex()
            .w_full()
            .gap(px(12.))
            .text_size(px(TEXT_BODY))
            .child(small(flow::remove_description(&self.task), &look).text_color(look.text))
            .children(
                refusal
                    .as_ref()
                    .map(|r| inline_error(r.text.clone(), &look)),
            )
            .when(pending > 0, |s| {
                s.child(
                    Checkbox::new("task-remove-drop")
                        .label(format!("Drop {pending} pending write-backs"))
                        .checked(self.drop)
                        .on_click(cx.listener(|this, on: &bool, _, cx| {
                            this.drop = *on;
                            cx.notify();
                        })),
                )
            })
            .children(self.error.clone().map(|e| inline_error(e, &look)))
            .child(
                h_flex()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("task-remove-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(match &refusal {
                        None => Button::new("task-remove-ok")
                            .danger()
                            .label("Remove")
                            .loading(self.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.remove(false, window, cx)),
                            ),
                        Some(_) if force => Button::new("task-remove-force")
                            .danger()
                            .label("Remove anyway")
                            .loading(self.busy)
                            .disabled(blocked)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.remove(true, window, cx)),
                            ),
                        Some(_) => Button::new("task-remove-again")
                            .danger()
                            .label("Remove")
                            .loading(self.busy)
                            .disabled(blocked || pending == 0)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.remove(false, window, cx)),
                            ),
                    }),
            )
    }
}
