//! Tasks from tracker issues (spec 020 contracts/desktop.md): "New task from issue…", the
//! "Tasks on <host>…" overlay ([`tasks_view`]) and "Tracker accounts…" ([`accounts`]).
//!
//! A thin GPUI drawing of [`crate::tasks_flow`] and the shared [`Draft`]: every decision and text
//! is decided and tested there. Glass dialogs through [`overlay_dialog`]; problems are text in
//! the error colour with a ×, never the warm red-light (that stays "needs you"). Tokens are
//! built from the vault only for the call that needs them and are never kept here.

pub mod accounts;
pub mod tasks_view;

use std::time::Instant;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::{Disableable as _, Icon, IconName, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use divider_client::draft::{self, Draft, SETTLE_CHOICES};
use divider_client::task::{
    IssueInput, IssueSummary, RepoInfo, TaskCreateResult, Tracker, TrackerAuth, TrackerIssueParams,
    TrackerIssueResult, TrackerSearchParams,
};
use divider_client::tracker::refs;
use divider_client::trackers::{self, Purpose, Trackers};
use divider_client::vault::grant;
use divider_client::{Error, GrantMode, PromptPolicy, Prompter};

use crate::remote::{client_for, host_label};
use crate::tasks_flow::{
    self as flow, BranchHint, Fix, IssueList, NewTask, SEARCH_AFTER, T_LOADING, T_NO_ACCOUNT,
    T_NO_HOST, T_NO_ISSUES, T_SHORT, T_UNLOCK,
};
use crate::ui::theme::{Look, MONO_FAMILY, RADIUS_SM, TEXT_BODY, TEXT_SMALL, overlay_dialog};
use crate::ui::vault::{
    VaultState, card, deliver, field, heading, on_runtime, problem, small, text_of, use_vault,
    with_unlocked,
};
use crate::ui::workspace::Workspace;

/// The hosts a task can start on: connected hosts with `tasks` ("This computer" first), and
/// the connected ones whose Divider is too old.
#[must_use]
pub fn task_hosts() -> (Vec<String>, Vec<String>) {
    let mut ready = Vec::new();
    let mut old = Vec::new();
    for host in crate::remote::connected_hosts() {
        match crate::remote::connected_client(&host) {
            Some(c) if c.has_tasks() => ready.push(host),
            Some(_) => old.push(host),
            None => {}
        }
    }
    ready.sort_by_key(|h| h != "local");
    (ready, old)
}

/// One request to a host's daemon on the client runtime (prompts allowed: an owner action).
fn on_host<T: Send + 'static, F, Fut>(
    host: String,
    prompter: Prompter,
    call: F,
) -> smol::channel::Receiver<Result<T, Error>>
where
    F: FnOnce(divider_client::Client) -> Fut + Send + 'static,
    Fut: Future<Output = Result<T, Error>> + Send + 'static,
{
    on_runtime(async move {
        let client = client_for(&host, PromptPolicy::Initial, prompter).await?;
        call(client).await
    })
}

/// The × and the message under a form (contracts/desktop.md "errors appear inline").
fn inline_error(text: impl Into<SharedString>, look: &Look) -> Div {
    h_flex()
        .gap(px(6.))
        .items_center()
        .text_size(px(TEXT_SMALL))
        .text_color(look.error)
        .child(
            Icon::new(gpui_kit::assets::IconName::X)
                .xsmall()
                .text_color(look.error),
        )
        .child(text.into())
}

/// Opens "New task from issue…"; `host` preselects a host (the sidebar's host menu).
pub fn open_new_task(
    workspace: WeakEntity<Workspace>,
    vault: Entity<VaultState>,
    prompter: Prompter,
    host: Option<String>,
    repos: Vec<(String, String)>,
    window: &mut Window,
    cx: &mut App,
) {
    let trackers = match Trackers::load() {
        Ok(t) => t,
        Err(e) => {
            window.push_notification(format!("trackers.toml: {e}"), cx);
            return;
        }
    };
    let view = cx.new(|cx| {
        NewTaskView::new(
            workspace, vault, prompter, trackers, host, repos, window, cx,
        )
    });
    window.open_dialog(cx, move |dialog, _, cx| {
        overlay_dialog(dialog, cx)
            .title("New task from issue")
            .w(px(980.))
            .child(view.clone())
    });
}

/// A key of the repository's vault project for the `Keys…` checklist.
struct KeyPick {
    name: String,
    env: String,
    mode: GrantMode,
    disabled: bool,
}

pub struct NewTaskView {
    workspace: WeakEntity<Workspace>,
    vault: Entity<VaultState>,
    prompter: Prompter,
    trackers: Trackers,
    hosts: Vec<String>,
    too_old: Vec<String>,
    host: Option<String>,
    /// (host, folder) of recent sessions and tasks.
    repos: Vec<(String, String)>,
    repo_path: Option<String>,
    other: Entity<InputState>,
    other_open: bool,
    search: Entity<InputState>,
    branch: Entity<InputState>,
    base: Entity<InputState>,
    agent: Entity<InputState>,
    prompt: Entity<EditorState>,
    model: NewTask,
    more: bool,
    /// The vault project (name, folder) and its keys while `Keys…` is open.
    keys: Option<(String, String, Vec<KeyPick>)>,
    keys_open: bool,
    branch_seq: u64,
    _subscriptions: Vec<Subscription>,
}

impl NewTaskView {
    #[allow(clippy::too_many_arguments)]
    fn new(
        workspace: WeakEntity<Workspace>,
        vault: Entity<VaultState>,
        prompter: Prompter,
        trackers: Trackers,
        host: Option<String>,
        repos: Vec<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (hosts, too_old) = task_hosts();
        let host = host
            .filter(|h| hosts.contains(h))
            .or_else(|| hosts.first().cloned());
        let input = |cx: &mut Context<Self>, window: &mut Window, placeholder: &'static str| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let other = input(cx, window, "/home/me/project");
        let search = input(cx, window, "Search, or paste an issue key or link");
        let branch = input(cx, window, "branch");
        let base = input(cx, window, "HEAD");
        let agent = input(cx, window, "claude");
        let prompt = cx.new(|cx| {
            EditorState::new(window, cx)
                .language("markdown")
                .soft_wrap(true)
                .line_number(false)
        });
        let mut subscriptions = vec![
            cx.subscribe_in(&search, window, |this, _, e: &InputEvent, window, cx| {
                if matches!(e, InputEvent::Change) {
                    this.search_changed(window, cx);
                }
            }),
            cx.subscribe_in(&other, window, |this, _, e: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = e {
                    let path = text_of(&this.other, cx);
                    this.choose_repo(path, window, cx);
                }
            }),
            cx.subscribe_in(&branch, window, |this, _, e: &InputEvent, window, cx| {
                if matches!(e, InputEvent::Change) {
                    this.branch_changed(window, cx);
                }
            }),
            cx.subscribe_in(&base, window, |this, _, e: &InputEvent, _, cx| {
                if matches!(e, InputEvent::Change)
                    && let Some(d) = this.model.draft.as_mut()
                {
                    d.base = text_of(&this.base, cx);
                }
            }),
            cx.subscribe_in(&agent, window, |this, _, e: &InputEvent, _, cx| {
                if matches!(e, InputEvent::Change)
                    && let Some(d) = this.model.draft.as_mut()
                {
                    d.agent = text_of(&this.agent, cx);
                    cx.notify();
                }
            }),
            cx.subscribe_in(&prompt, window, |this, _, e: &InputEvent, _, cx| {
                if matches!(e, InputEvent::Change) {
                    let text = this.prompt.read(cx).value().to_string();
                    if let Some(d) = this.model.draft.as_mut() {
                        d.set_prompt(text);
                    }
                    cx.notify();
                }
            }),
        ];
        // Ctrl+Enter in any single-line field starts (Enter alone does not).
        for field in [&branch, &base, &agent] {
            subscriptions.push(cx.subscribe_in(
                field,
                window,
                |this, _, e: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter {
                        secondary: true, ..
                    } = e
                    {
                        this.start(window, cx);
                    }
                },
            ));
        }
        let mut view = Self {
            workspace,
            vault,
            prompter,
            trackers,
            hosts,
            too_old,
            host,
            repos,
            repo_path: None,
            other,
            other_open: false,
            search,
            branch,
            base,
            agent,
            prompt,
            model: NewTask::new(),
            more: false,
            keys: None,
            keys_open: false,
            branch_seq: 0,
            _subscriptions: subscriptions,
        };
        let first = view.host_repos().first().cloned();
        if let Some(path) = first {
            view.choose_repo(path, window, cx);
        } else {
            view.load_issues(window, cx);
        }
        view
    }

    fn host_repos(&self) -> Vec<String> {
        let Some(host) = &self.host else {
            return Vec::new();
        };
        flow::repo_choices(
            self.repos
                .iter()
                .filter(|(h, _)| h == host)
                .map(|(_, p)| p.as_str()),
            std::iter::empty(),
        )
    }

    fn choose_host(&mut self, host: String, window: &mut Window, cx: &mut Context<Self>) {
        self.host = Some(host);
        self.repo_path = None;
        self.model.repo = None;
        self.model.draft = None;
        self.keys = None;
        let first = self.host_repos().first().cloned();
        match first {
            Some(path) => self.choose_repo(path, window, cx),
            None => self.load_issues(window, cx),
        }
        cx.notify();
    }

    /// A repository: `task.repo` checks it, then the issues follow (GitHub's filter needs it).
    fn choose_repo(&mut self, path: String, window: &mut Window, cx: &mut Context<Self>) {
        let path = path.trim().to_owned();
        let Some(host) = self.host.clone() else {
            return;
        };
        if path.is_empty() {
            return;
        }
        self.repo_path = Some(path.clone());
        self.other_open = false;
        self.model.repo = None;
        self.model.repo_error = None;
        self.keys = None;
        let label = host_label(&host);
        let rx = on_host(host, self.prompter.clone(), move |c| async move {
            c.task_repo(&path, None).await
        });
        deliver(rx, window, cx, move |this, r, window, cx| {
            match r {
                Ok(info) => {
                    if let Some(d) = this.model.draft.as_mut() {
                        d.repo = info.root.clone();
                    }
                    this.model.repo = Some(info);
                }
                Err(e) => {
                    this.model.repo_error = Some(format!("Not a git repository on {label}: {e}"));
                }
            }
            this.load_issues(window, cx);
            cx.notify();
        });
        cx.notify();
    }

    fn account(&self) -> Option<trackers::Account<'_>> {
        self.trackers.accounts().get(self.model.account).copied()
    }

    /// The account's credential for `purpose`; `Ok(None)` while the vault it needs is locked.
    fn auth(&self, purpose: Purpose, cx: &mut App) -> Result<Option<TrackerAuth>, String> {
        let (Some(account), Some(host)) = (self.account(), self.host.as_deref()) else {
            return Err(T_NO_ACCOUNT.into());
        };
        if account.vault_item().is_none() {
            return trackers::auth_for(account, None, host, purpose).map(Some);
        }
        match use_vault(&self.vault, cx, |v| {
            trackers::auth_for(account, Some(v), host, purpose)
        }) {
            Some(r) => r.map(Some),
            None => Ok(None),
        }
    }

    fn load_issues(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = self.host.clone() else {
            self.model.issues = IssueList::Idle;
            return;
        };
        let Some(tracker) = self.account().map(|a| a.tracker()) else {
            self.model.issues = IssueList::Idle;
            return;
        };
        let query = self.model.query.clone();
        if !self.model.mine && query.chars().count() < 2 {
            self.model.issues = IssueList::Short;
            cx.notify();
            return;
        }
        let auth = match self.auth(Purpose::Read, cx) {
            Ok(Some(a)) => a,
            Ok(None) => {
                self.model.issues = IssueList::Locked;
                cx.notify();
                return;
            }
            Err(e) => {
                self.model.issues = IssueList::Failed {
                    message: e,
                    fix: Fix::TestAccount,
                };
                cx.notify();
                return;
            }
        };
        let seq = self.model.loading();
        let mine = self.model.mine;
        let repo = self.model.repo_filter(tracker);
        let root = self.model.repo.as_ref().map(|r| r.root.clone());
        // A pasted key or link resolves directly.
        let direct = !mine && refs::parse(&query, true).is_ok() && query.contains(['-', '#', '/']);
        let rx = on_host(host, self.prompter.clone(), move |c| async move {
            if direct {
                c.tracker_issue(TrackerIssueParams {
                    auth,
                    issue: IssueInput::Text(query),
                    repo: root,
                })
                .await
                .map(|r| vec![summary_of(&r)])
            } else {
                c.tracker_search(TrackerSearchParams {
                    auth,
                    query: (!mine).then_some(query),
                    mine,
                    repo,
                    limit: None,
                })
                .await
                .map(|r| r.issues)
            }
        });
        deliver(rx, window, cx, move |this, r, _, cx| {
            this.model.listed(seq, r);
            cx.notify();
        });
        cx.notify();
    }

    fn search_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = text_of(&self.search, cx);
        if self.model.mine && !text.trim().is_empty() {
            self.model.mine = false;
        }
        self.model.set_query(&text, Instant::now());
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SEARCH_AFTER).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.model.take_search(Instant::now()) {
                    this.load_issues(window, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn open_issue(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.model.rows().get(index).cloned() else {
            return;
        };
        let Some(host) = self.host.clone() else {
            return;
        };
        self.model.selected = Some(index);
        let auth = match self.auth(Purpose::Read, cx) {
            Ok(Some(a)) => a,
            Ok(None) => {
                self.model.issues = IssueList::Locked;
                cx.notify();
                return;
            }
            Err(e) => {
                self.model.error = Some(e);
                cx.notify();
                return;
            }
        };
        self.model.opening = Some(format!("Opening {}…", row.issue.key));
        let root = self.model.repo.as_ref().map(|r| r.root.clone());
        let rx = on_host(host, self.prompter.clone(), move |c| async move {
            c.tracker_issue(TrackerIssueParams {
                auth,
                issue: IssueInput::Ref(row.issue),
                repo: root,
            })
            .await
        });
        deliver(rx, window, cx, |this, r, window, cx| {
            this.model.opening = None;
            match r {
                Ok(issue) => this.show_issue(issue, window, cx),
                Err(e) => this.model.error = Some(e.to_string()),
            }
            cx.notify();
        });
        cx.notify();
    }

    fn show_issue(
        &mut self,
        issue: TrackerIssueResult,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(account) = self.account() else {
            return;
        };
        let repo = self
            .model
            .repo
            .as_ref()
            .map(|r| r.root.clone())
            .or_else(|| self.repo_path.clone())
            .unwrap_or_default();
        let d = Draft::new(&self.trackers, account, issue, repo);
        crate::ui::vault::set(&self.branch, &d.branch, window, cx);
        crate::ui::vault::set(&self.base, &d.base, window, cx);
        crate::ui::vault::set(&self.agent, &d.agent, window, cx);
        let prompt = d.prompt.clone();
        self.prompt
            .update(cx, |e, cx| e.set_value(prompt, window, cx));
        self.model.draft = Some(d);
        self.model.error = None;
        self.keys = None;
        self.keys_open = false;
        self.check_branch(window, cx);
    }

    /// The prompt editor after a branch or worktree change rewrote its branch line.
    fn sync_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &self.model.draft else {
            return;
        };
        if self.prompt.read(cx).value().as_ref() != d.prompt {
            let text = d.prompt.clone();
            self.prompt
                .update(cx, |e, cx| e.set_value(text, window, cx));
        }
    }

    fn branch_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = text_of(&self.branch, cx);
        let Some(d) = self.model.draft.as_mut() else {
            return;
        };
        if d.branch == text.trim() {
            return;
        }
        d.set_branch(text);
        self.sync_prompt(window, cx);
        self.branch_seq += 1;
        let seq = self.branch_seq;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(SEARCH_AFTER).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.branch_seq == seq {
                    this.check_branch(window, cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// `task.repo {branch}`: exists, checked out elsewhere, where the worktree goes.
    fn check_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(host), Some(d)) = (self.host.clone(), self.model.draft.as_ref()) else {
            return;
        };
        if !d.worktree || d.branch.is_empty() || d.repo.is_empty() {
            self.model.branch = None;
            return;
        }
        let (root, branch) = (d.repo.clone(), d.branch.clone());
        let rx = on_host(host, self.prompter.clone(), move |c| async move {
            c.task_repo(&root, Some(&branch)).await
        });
        deliver(rx, window, cx, |this, r: Result<RepoInfo, Error>, _, cx| {
            this.model.branch = match r {
                Ok(info) => flow::branch_hint(&info),
                Err(e) => Some(BranchHint {
                    text: e.to_string(),
                    error: true,
                }),
            };
            cx.notify();
        });
    }

    fn set_worktree(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(d) = self.model.draft.as_mut() {
            d.set_worktree(on);
        }
        self.sync_prompt(window, cx);
        self.check_branch(window, cx);
        cx.notify();
    }

    /// `Keys…`: the repository's vault project, none ticked (spec 010 checklist).
    fn open_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.keys.is_some() {
            self.keys_open = !self.keys_open;
            cx.notify();
            return;
        }
        let (Some(host), Some(d)) = (self.host.clone(), self.model.draft.as_ref()) else {
            return;
        };
        let folder = d.repo.clone();
        let view = cx.entity().downgrade();
        let prompter = self.prompter.clone();
        with_unlocked(self.vault.clone(), window, cx, move |window, cx| {
            let query = host.clone();
            let rx =
                on_runtime(
                    async move { crate::remote::vault_resolve(&query, prompter, &folder).await },
                );
            let _ = view.update(cx, |_, cx| {
                deliver(rx, window, cx, move |this, r, _, cx| {
                    let resolved = match r {
                        Ok(Some(r)) => r,
                        Ok(None) => {
                            this.model.error =
                                Some(crate::vault_flow::t_too_old(&host_label(&host)));
                            cx.notify();
                            return;
                        }
                        Err(e) => {
                            this.model.error = Some(e.to_string());
                            cx.notify();
                            return;
                        }
                    };
                    let picked = use_vault(&this.vault, cx, |v| {
                        v.project_for(&host, &resolved).map(|(p, folder)| {
                            let keys = p
                                .items
                                .iter()
                                .map(|i| KeyPick {
                                    name: i.name.clone(),
                                    env: i.env.clone(),
                                    mode: i.mode,
                                    disabled: i.needs_domains(),
                                })
                                .collect();
                            (p.name.clone(), folder, keys)
                        })
                    })
                    .flatten();
                    match picked {
                        Some(k) => {
                            this.keys = Some(k);
                            this.keys_open = true;
                        }
                        None => this.model.error = Some(crate::vault_flow::T_NO_PROJECT.into()),
                    }
                    cx.notify();
                });
            });
        });
    }

    /// "Start task": the write-back credential and the picked keys from the vault (unlocking
    /// first when either needs it), then `task.create`.
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.start_problem().is_some() {
            cx.notify();
            return;
        }
        let Some(d) = self.model.draft.clone() else {
            return;
        };
        let needs_vault = !d.keys.is_empty()
            || (d.write_back && self.account().is_some_and(|a| a.vault_item().is_some()));
        if needs_vault && !self.vault.read(cx).is_unlocked() {
            let view = cx.entity().downgrade();
            with_unlocked(self.vault.clone(), window, cx, move |window, cx| {
                let _ = view.update(cx, |this, cx| this.start(window, cx));
            });
            return;
        }
        let Some(host) = self.host.clone() else {
            return;
        };
        let auth = if d.write_back {
            match self.auth(Purpose::WriteBack, cx) {
                Ok(a) => a,
                Err(e) => {
                    self.model.error = Some(e);
                    cx.notify();
                    return;
                }
            }
        } else {
            None
        };
        let mut grants = Vec::new();
        let mut folder = String::new();
        if !d.keys.is_empty() {
            let Some((project, f, _)) = &self.keys else {
                self.model.error = Some("Pick the keys again (Keys…)".into());
                cx.notify();
                return;
            };
            folder = f.clone();
            let names: Vec<&str> = d.keys.iter().map(String::as_str).collect();
            let r = use_vault(&self.vault, cx, |v| {
                v.project(project)
                    .ok_or_else(|| format!("project {project} is no longer in the vault"))
                    .and_then(|p| grant::grants_for(p, f, &names))
            });
            match r {
                Some(Ok(g)) => grants = g,
                Some(Err(e)) => {
                    self.model.error = Some(e);
                    cx.notify();
                    return;
                }
                None => {
                    self.model.error = Some("the vault locked; unlock it again".into());
                    cx.notify();
                    return;
                }
            }
        }
        let params = d.create(grants, auth, 120, 40);
        self.model.starting = true;
        self.model.error = None;
        let key = d.issue.issue.issue.key.clone();
        let rx = on_host(host.clone(), self.prompter.clone(), move |c| async move {
            c.task_create(params).await
        });
        deliver(
            rx,
            window,
            cx,
            move |this, r: Result<TaskCreateResult, Error>, window, cx| {
                this.model.starting = false;
                match r {
                    Ok(created) => {
                        if !created.session.keys.is_empty() {
                            crate::vault_flow::record_grants_sent(
                                &host,
                                created.session.id,
                                &folder,
                                &created.session.keys,
                            );
                        }
                        window.close_dialog(cx);
                        let branch = created
                            .task
                            .branch
                            .as_deref()
                            .map(|b| format!(" · branch {b}"))
                            .unwrap_or_default();
                        window.push_notification(
                            format!("Task {key} started on {}{branch}", host_label(&host)),
                            cx,
                        );
                        let id = created.session.id.to_string();
                        let _ = this.workspace.update(cx, |ws, cx| {
                            ws.add_attached(&host, &id, window, cx);
                        });
                    }
                    Err(e) => this.model.error = Some(e.to_string()),
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn open_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        accounts::open(self.vault.clone(), self.prompter.clone(), window, cx);
    }

    // ----- drawing ---------------------------------------------------------------------------

    fn left(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let host_label_now = self.host.as_deref().map(host_label).unwrap_or_default();
        let hosts: Vec<(String, String)> = self
            .hosts
            .iter()
            .map(|h| (h.clone(), host_label(h)))
            .collect();
        let view = cx.entity().downgrade();
        let host_select = Button::new("task-host")
            .ghost()
            .small()
            .label(if host_label_now.is_empty() {
                "No host".to_owned()
            } else {
                host_label_now.clone()
            })
            .dropdown_menu(move |menu, _, _| {
                hosts.iter().fold(menu, |menu, (host, label)| {
                    let (view, host) = (view.clone(), host.clone());
                    menu.item(
                        PopupMenuItem::new(label.clone()).on_click(move |_, window, cx| {
                            let _ =
                                view.update(cx, |v, cx| v.choose_host(host.clone(), window, cx));
                        }),
                    )
                })
            });
        let repos = self.host_repos();
        let repo_label = self
            .repo_path
            .clone()
            .unwrap_or_else(|| "Choose a repository".into());
        let view = cx.entity().downgrade();
        let repo_select = Button::new("task-repo")
            .ghost()
            .small()
            .label(repo_label)
            .dropdown_menu(move |menu, _, _| {
                let menu = repos.iter().fold(menu, |menu, path| {
                    let (view, path) = (view.clone(), path.clone());
                    menu.item(
                        PopupMenuItem::new(path.clone()).on_click(move |_, window, cx| {
                            let _ =
                                view.update(cx, |v, cx| v.choose_repo(path.clone(), window, cx));
                        }),
                    )
                });
                let view = view.clone();
                menu.item(
                    PopupMenuItem::new("Other folder…").on_click(move |_, _, cx| {
                        let _ = view.update(cx, |v, cx| {
                            v.other_open = true;
                            cx.notify();
                        });
                    }),
                )
            });
        let accounts: Vec<String> = self
            .trackers
            .accounts()
            .iter()
            .map(|a| flow::account_label(*a, &host_label_now))
            .collect();
        let account_label = accounts
            .get(self.model.account)
            .cloned()
            .unwrap_or_default();
        let view = cx.entity().downgrade();
        let account_select = Button::new("task-account")
            .ghost()
            .small()
            .label(account_label)
            .dropdown_menu(move |menu, _, _| {
                accounts.iter().enumerate().fold(menu, |menu, (i, label)| {
                    let view = view.clone();
                    menu.item(
                        PopupMenuItem::new(label.clone()).on_click(move |_, window, cx| {
                            let _ = view.update(cx, |v, cx| {
                                v.model.account = i;
                                v.model.draft = None;
                                v.load_issues(window, cx);
                            });
                        }),
                    )
                })
            });
        let github = self
            .account()
            .is_some_and(|a| a.tracker() == Tracker::Github);
        let only = self
            .model
            .repo
            .as_ref()
            .and_then(|r| r.github.clone())
            .filter(|_| github);
        v_flex()
            .w(px(360.))
            .flex_none()
            .gap(px(10.))
            .child(field("Host", host_select, look))
            .children(
                self.too_old
                    .iter()
                    .map(|h| small(flow::t_too_old(&host_label(h)), look)),
            )
            .child(field("Repository", repo_select, look))
            .when(self.other_open, |s| {
                s.child(Input::new(&self.other).small())
            })
            .children(self.model.repo_error.clone().map(|e| inline_error(e, look)))
            .child(field("Account", account_select, look))
            .child(
                TabBar::new("task-tabs")
                    .segmented()
                    .selected_index(usize::from(!self.model.mine))
                    .on_click(cx.listener(|this, i: &usize, window, cx| {
                        this.model.mine = *i == 0;
                        this.load_issues(window, cx);
                    }))
                    .child(Tab::new().label("Assigned to me"))
                    .child(Tab::new().label("Search")),
            )
            .when(!self.model.mine, |s| {
                s.child(
                    Input::new(&self.search)
                        .small()
                        .prefix(Icon::new(IconName::Search).small()),
                )
            })
            .when_some(only, |s, repo| {
                s.child(
                    Checkbox::new("task-only-repo")
                        .label(format!("Only {repo}"))
                        .checked(self.model.only_repo)
                        .on_click(cx.listener(|this, on: &bool, window, cx| {
                            this.model.only_repo = *on;
                            this.load_issues(window, cx);
                        })),
                )
            })
            .child(self.issue_list(look, cx))
    }

    fn issue_list(&self, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let say = |text: &str| small(text.to_owned(), look).into_any_element();
        if self.trackers.accounts().is_empty() {
            return v_flex()
                .gap(px(8.))
                .child(say(T_NO_ACCOUNT))
                .child(
                    Button::new("task-add-account")
                        .primary()
                        .small()
                        .label("Add a tracker account…")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_accounts(window, cx)),
                        ),
                )
                .into_any_element();
        }
        if self.hosts.is_empty() {
            return say(T_NO_HOST);
        }
        if let Some(text) = &self.model.opening {
            return say(text);
        }
        let now = crate::roster::now_ms();
        match &self.model.issues {
            IssueList::Idle => div().into_any_element(),
            IssueList::Loading => say(T_LOADING),
            IssueList::Short => say(T_SHORT),
            IssueList::Ready(rows) if rows.is_empty() => say(T_NO_ISSUES),
            IssueList::Locked => v_flex()
                .gap(px(8.))
                .child(say(T_UNLOCK))
                .child(
                    Button::new("task-unlock")
                        .small()
                        .label("Unlock vault")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.unlock_then_load(window, cx)),
                        ),
                )
                .into_any_element(),
            IssueList::Failed { message, fix } => {
                let fix = *fix;
                v_flex()
                    .gap(px(8.))
                    .child(inline_error(message.clone(), look))
                    .child(Button::new("task-fix").small().label(fix.label()).on_click(
                        cx.listener(move |this, _, window, cx| match fix {
                            Fix::Unlock => this.unlock_then_load(window, cx),
                            Fix::TestAccount => this.open_accounts(window, cx),
                            Fix::Retry => this.load_issues(window, cx),
                        }),
                    ))
                    .into_any_element()
            }
            IssueList::Ready(rows) => v_flex()
                .id("task-issues")
                .flex_1()
                .min_h(px(200.))
                .overflow_y_scroll()
                .children(
                    rows.iter()
                        .enumerate()
                        .map(|(i, row)| self.issue_row(i, row, now, look, cx)),
                )
                .into_any_element(),
        }
    }

    fn issue_row(
        &self,
        i: usize,
        row: &IssueSummary,
        now: u64,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = self.model.selected == Some(i);
        v_flex()
            .id(ElementId::Name(
                format!("task-issue-{}", row.issue.key).into(),
            ))
            .h(px(46.))
            .px(px(10.))
            .justify_center()
            .gap(px(2.))
            .rounded(px(RADIUS_SM))
            .cursor_pointer()
            .when(selected, |s| s.bg(look.hover))
            .when(!selected, |s| s.hover(|s| s.bg(look.text.opacity(0.04))))
            .child(
                h_flex()
                    .gap(px(8.))
                    .min_w_0()
                    .child(
                        div()
                            .flex_none()
                            .font_family(MONO_FAMILY)
                            .text_size(px(TEXT_SMALL))
                            .text_color(look.muted)
                            .child(row.issue.key.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(TEXT_BODY))
                            .text_color(look.text)
                            .when(selected, |s| s.font_weight(FontWeight::SEMIBOLD))
                            .child(row.title.clone()),
                    ),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(TEXT_SMALL))
                    .text_color(look.muted)
                    .child(flow::issue_second_line(row, now)),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.open_issue(i, window, cx)))
            .into_any_element()
    }

    fn unlock_then_load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        with_unlocked(self.vault.clone(), window, cx, move |window, cx| {
            let _ = view.update(cx, |this, cx| this.load_issues(window, cx));
        });
    }

    fn right(&self, d: &Draft, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let host = self.host.as_deref().map(host_label).unwrap_or_default();
        let notes = draft::notes(d.tracker(), &host, &d.issue.notes);
        let url = d.issue.issue.issue.url.clone();
        let jira = d.tracker() == Tracker::Jira;
        let transitions: Vec<String> = d.transitions().to_vec();
        let finish_label = d
            .finish_status
            .clone()
            .unwrap_or_else(|| "Don't change".into());
        let start_label = d
            .start_status
            .clone()
            .unwrap_or_else(|| "Don't change".into());
        let view = cx.entity().downgrade();
        let status_menu = |id: &'static str, label: String, start: bool| {
            let (view, transitions) = (view.clone(), transitions.clone());
            Button::new(id)
                .ghost()
                .small()
                .label(label)
                .dropdown_menu(move |menu, _, _| {
                    let choices =
                        std::iter::once(None).chain(transitions.iter().cloned().map(Some));
                    choices.fold(menu, |menu, choice| {
                        let view = view.clone();
                        let label = choice.clone().unwrap_or_else(|| "Don't change".into());
                        menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                            let choice = choice.clone();
                            let _ = view.update(cx, |v, cx| {
                                if let Some(d) = v.model.draft.as_mut() {
                                    if start {
                                        d.start_status = choice;
                                    } else {
                                        d.finish_status = choice;
                                    }
                                }
                                cx.notify();
                            });
                        }))
                    })
                })
        };
        let settle_view = cx.entity().downgrade();
        let settle = Button::new("task-settle")
            .ghost()
            .small()
            .label(format!("{} min", d.settle_minutes))
            .dropdown_menu(move |menu, _, _| {
                SETTLE_CHOICES.iter().fold(menu, |menu, m| {
                    let (view, m) = (settle_view.clone(), *m);
                    menu.item(
                        PopupMenuItem::new(format!("{m} min")).on_click(move |_, _, cx| {
                            let _ = view.update(cx, |v, cx| {
                                if let Some(d) = v.model.draft.as_mut() {
                                    d.settle_minutes = m;
                                }
                                cx.notify();
                            });
                        }),
                    )
                })
            });
        let keys_label = if d.keys.is_empty() {
            "Keys…".to_owned()
        } else {
            format!("Keys ({})…", d.keys.len())
        };
        let worktree_hint = self.model.branch.as_ref().filter(|_| d.worktree).cloned();
        let problem_text = self.model.start_problem();
        v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(10.))
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(look.text)
                            .child(format!(
                                "{} · {}",
                                d.issue.issue.issue.key, d.issue.issue.title
                            )),
                    )
                    .child(
                        Button::new("task-open-issue")
                            .ghost()
                            .small()
                            .icon(IconName::ExternalLink)
                            .label("Open in browser")
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    ),
            )
            .child(
                card(look)
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .items_start()
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .small()
                                    .text_color(look.text),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_size(px(TEXT_SMALL))
                                    .text_color(look.text)
                                    .child(notes[0].clone()),
                            ),
                    )
                    .children(notes[1..].iter().map(|n| small(n.clone(), look))),
            )
            .child(
                h_flex()
                    .gap(px(12.))
                    .flex_wrap()
                    .child(
                        div().w(px(260.)).child(field(
                            "Branch",
                            v_flex()
                                .gap(px(4.))
                                .child(Input::new(&self.branch).small().disabled(!d.worktree))
                                .children(worktree_hint.map(|h| {
                                    if h.error {
                                        inline_error(h.text, look).into_any_element()
                                    } else {
                                        small(h.text, look).into_any_element()
                                    }
                                })),
                            look,
                        )),
                    )
                    .child(div().w(px(160.)).child(field(
                        "Base",
                        Input::new(&self.base).small(),
                        look,
                    )))
                    .child(div().w(px(160.)).child(field(
                        "Agent",
                        Input::new(&self.agent).small(),
                        look,
                    ))),
            )
            .child(
                h_flex()
                    .gap(px(16.))
                    .flex_wrap()
                    .items_center()
                    .child(
                        Checkbox::new("task-worktree")
                            .label("Separate worktree")
                            .checked(d.worktree)
                            .on_click(cx.listener(|this, on: &bool, window, cx| {
                                this.set_worktree(*on, window, cx);
                            })),
                    )
                    .child(
                        Switch::new("task-write-back")
                            .label("Write back when the agent finishes")
                            .checked(d.write_back)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                if let Some(d) = this.model.draft.as_mut() {
                                    d.write_back = *on;
                                }
                                cx.notify();
                            })),
                    )
                    .when(jira, |s| {
                        s.child(
                            h_flex()
                                .gap(px(6.))
                                .items_center()
                                .child(small("Move issue to", look))
                                .child(status_menu("task-finish", finish_label, false)),
                        )
                    })
                    .child(
                        Button::new("task-keys")
                            .ghost()
                            .small()
                            .label(keys_label)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.open_keys(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("task-more")
                            .link()
                            .small()
                            .label(if self.more { "Less" } else { "More…" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.more = !this.more;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.more, |s| {
                s.child(
                    h_flex()
                        .gap(px(16.))
                        .items_center()
                        .when(jira, |s| {
                            s.child(small("Move to at start", look)).child(status_menu(
                                "task-start-status",
                                start_label,
                                true,
                            ))
                        })
                        .child(small("Settle time", look))
                        .child(settle),
                )
            })
            .when(self.keys_open, |s| s.child(self.keys_panel(d, look, cx)))
            .child(
                v_flex()
                    .flex_1()
                    .min_h(px(12. * 18.))
                    .gap(px(4.))
                    .child(
                        h_flex()
                            .items_center()
                            .child(div().flex_1().child(small(
                                if d.prompt_edited() {
                                    "Prompt · edited"
                                } else {
                                    "Prompt"
                                },
                                look,
                            )))
                            .child(
                                Button::new("task-reset-prompt")
                                    .ghost()
                                    .xsmall()
                                    .label("Reset to generated")
                                    .disabled(!d.prompt_edited())
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if let Some(d) = this.model.draft.as_mut() {
                                            d.reset_prompt();
                                        }
                                        this.sync_prompt(window, cx);
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        Editor::new(&self.prompt)
                            .h(px(12. * 18.))
                            .font_family(MONO_FAMILY)
                            .text_size(px(TEXT_BODY)),
                    ),
            )
            .children(self.model.error.clone().map(|e| inline_error(e, look)))
            .child(
                h_flex()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("task-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("task-start")
                            .primary()
                            .label("Start task")
                            .loading(self.model.starting)
                            .disabled(problem_text.is_some())
                            .when_some(problem_text, |b, t| b.tooltip(t))
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    ),
            )
    }

    fn keys_panel(&self, d: &Draft, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let Some((project, _, keys)) = &self.keys else {
            return div().into_any_element();
        };
        card(look)
            .child(heading(format!("Keys · {project}"), look))
            .when(keys.is_empty(), |s| {
                s.child(small("This project has no keys yet (Keys…).", look))
            })
            .children(keys.iter().enumerate().map(|(i, k)| {
                let name = k.name.clone();
                h_flex()
                    .gap(px(10.))
                    .items_center()
                    .child(
                        Checkbox::new(("task-key", i))
                            .label(k.name.clone())
                            .checked(d.keys.contains(&k.name))
                            .disabled(k.disabled)
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                if let Some(d) = this.model.draft.as_mut() {
                                    d.keys.retain(|n| n != &name);
                                    if *on {
                                        d.keys.push(name.clone());
                                    }
                                }
                                cx.notify();
                            })),
                    )
                    .child(crate::ui::vault::mono(k.env.clone(), look))
                    .child(crate::ui::vault::mode_badge(
                        crate::vault_flow::ModeBadge::of(k.mode),
                        look,
                    ))
                    .when(k.disabled, |s| s.child(small("needs domains", look)))
            }))
            .into_any_element()
    }
}

impl Render for NewTaskView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let draft = self.model.draft.clone();
        h_flex()
            .w_full()
            .h(px(600.))
            .min_h(px(480.))
            .gap(px(16.))
            .items_start()
            .text_size(px(TEXT_BODY))
            .child(self.left(&look, cx))
            .child(div().w(px(1.)).h_full().bg(look.divider))
            .child(match draft {
                Some(d) => self.right(&d, &look, cx).into_any_element(),
                None => v_flex()
                    .flex_1()
                    .gap(px(8.))
                    .child(small(
                        "Choose an issue on the left to prepare its task.",
                        &look,
                    ))
                    .children(self.model.error.clone().map(|e| problem(e, &look)))
                    .into_any_element(),
            })
    }
}

/// An issue as `tracker.issue` returned it, as a list row.
fn summary_of(r: &TrackerIssueResult) -> IssueSummary {
    IssueSummary {
        issue: r.issue.issue.clone(),
        title: r.issue.title.clone(),
        status: r.issue.status.clone(),
        kind: r.issue.kind.clone(),
        priority: r.issue.priority.clone(),
        updated: String::new(),
        project: None,
    }
}

/// The id kind of write-back notifications (one per host and task).
struct WriteBackNoteId;

/// "Couldn't update PROJ-123: <reason>" with `Show tasks` (contracts/desktop.md "Background
/// behaviour"); the notes come once per task and state from [`flow::WriteBackWatch`].
pub fn notify_write_back(
    workspace: WeakEntity<Workspace>,
    notes: Vec<flow::WriteBackNote>,
    window: &mut Window,
    cx: &mut App,
) {
    for note in notes {
        let key = SharedString::from(format!("{}:{}", note.host, note.task));
        let (workspace, host) = (workspace.clone(), note.host.clone());
        let shown = gpui_kit::component::notification::Notification::new()
            .id1::<WriteBackNoteId>(key)
            .title(format!("Write-back on {}", host_label(&note.host)))
            .message(note.message)
            .action(move |_, _, _| {
                let (workspace, host) = (workspace.clone(), host.clone());
                Button::new("task-note-show")
                    .label("Show tasks")
                    .on_click(move |_, window, cx| {
                        let _ = workspace.update(cx, |ws, cx| ws.open_tasks(&host, window, cx));
                    })
            });
        window.push_notification(shown, cx);
    }
}
