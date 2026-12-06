//! "Tracker accounts…" (spec 020 contracts/desktop.md): the accounts of `trackers.toml`, an
//! editor (Jira site and email, the vault key with its domains warning, GitHub's CLI option,
//! statuses, write-back default), `Test` on a connected host that saves what it detected, and
//! the task defaults. The file holds no secret; the editor never shows a value.

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{IconName, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use divider_client::draft::SETTLE_CHOICES;
use divider_client::task::Tracker;
use divider_client::trackers::{self, Purpose, Trackers};
use divider_client::{Error, Prompter};

use super::{inline_error, on_host, task_hosts};
use crate::remote::host_label;
use crate::tasks_flow::{self as flow, AccountForm, AccountKind, TokenSource, VaultKeyRow};
use crate::ui::theme::{Look, TEXT_BODY, overlay_dialog};
use crate::ui::vault::{
    VaultState, card, deliver, field, heading, set, small, text_of, use_vault, with_unlocked,
};

/// Opens "Tracker accounts…".
pub fn open(vault: Entity<VaultState>, prompter: Prompter, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| AccountsView::new(vault, prompter, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        overlay_dialog(dialog, cx)
            .title("Tracker accounts")
            .w(px(640.))
            .child(view.clone())
    });
}

pub struct AccountsView {
    vault: Entity<VaultState>,
    prompter: Prompter,
    trackers: Trackers,
    /// A broken `trackers.toml`: shown, never overwritten silently.
    load_error: Option<String>,
    editing: Option<AccountForm>,
    name: Entity<InputState>,
    site: Entity<InputState>,
    email: Entity<InputState>,
    start_status: Entity<InputState>,
    finish_status: Entity<InputState>,
    agent: Entity<InputState>,
    /// The vault's keys (names and domains) once unlocked.
    keys: Option<Vec<VaultKeyRow>>,
    test_host: Option<String>,
    /// "Signed in as …" or the error of the last Test.
    tested: Option<Result<String, String>>,
    testing: bool,
    error: Option<String>,
    notice: Option<String>,
}

impl AccountsView {
    fn new(
        vault: Entity<VaultState>,
        prompter: Prompter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (trackers, load_error) = match Trackers::load() {
            Ok(t) => (t, None),
            Err(e) => (Trackers::default(), Some(e)),
        };
        let input = |cx: &mut Context<Self>, window: &mut Window, placeholder: &'static str| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let agent = input(cx, window, "claude");
        if let Some(a) = &trackers.task.agent {
            set(&agent, a, window, cx);
        }
        Self {
            vault,
            prompter,
            name: input(cx, window, "work"),
            site: input(cx, window, "acme.atlassian.net"),
            email: input(cx, window, "you@example.com"),
            start_status: input(cx, window, "In Progress"),
            finish_status: input(cx, window, "In Review"),
            agent,
            trackers,
            load_error,
            editing: None,
            keys: None,
            test_host: task_hosts().0.into_iter().next(),
            tested: None,
            testing: false,
            error: None,
            notice: None,
        }
    }

    fn edit(&mut self, form: AccountForm, window: &mut Window, cx: &mut Context<Self>) {
        set(&self.name, &form.name, window, cx);
        set(&self.site, &form.site, window, cx);
        set(&self.email, &form.email, window, cx);
        set(&self.start_status, &form.start_status, window, cx);
        set(&self.finish_status, &form.finish_status, window, cx);
        self.editing = Some(form);
        self.tested = None;
        self.error = None;
        cx.notify();
    }

    /// The form with the typed fields.
    fn form(&self, cx: &App) -> Option<AccountForm> {
        let mut f = self.editing.clone()?;
        f.name = text_of(&self.name, cx);
        f.site = text_of(&self.site, cx);
        f.email = text_of(&self.email, cx);
        f.start_status = text_of(&self.start_status, cx);
        f.finish_status = text_of(&self.finish_status, cx);
        Some(f)
    }

    fn save_file(&mut self, trackers: Trackers, cx: &mut Context<Self>) -> bool {
        match trackers.save() {
            Ok(()) => {
                self.trackers = trackers;
                self.load_error = None;
                true
            }
            Err(e) => {
                self.error = Some(e);
                cx.notify();
                false
            }
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(form) = self.form(cx) else {
            return;
        };
        match form.apply(&self.trackers) {
            Ok(t) => {
                if self.save_file(t, cx) {
                    self.editing = None;
                    self.notice = Some(format!("Saved {}", form.name.trim()));
                }
            }
            Err(e) => self.error = Some(e),
        }
        cx.notify();
    }

    fn remove(&mut self, name: String, cx: &mut Context<Self>) {
        let t = flow::remove_account(&self.trackers, &name);
        if self.save_file(t, cx) {
            self.notice = Some(format!("Removed {name}"));
        }
        cx.notify();
    }

    /// `Vault key…`: the vault's keys with their domains (unlocking first).
    fn load_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.entity().downgrade();
        with_unlocked(self.vault.clone(), window, cx, move |_, cx| {
            let _ = view.update(cx, |this, cx| {
                this.keys = use_vault(&this.vault, cx, |v| flow::vault_keys(v));
                cx.notify();
            });
        });
    }

    /// The domains warning for the chosen key.
    fn warning(&self, form: &AccountForm) -> Option<String> {
        let TokenSource::Vault(id) = &form.token else {
            return None;
        };
        let row = self.keys.as_ref()?.iter().find(|k| &k.id == id)?;
        let saved = form.apply(&self.trackers).ok()?;
        let account = saved.by_name(form.name.trim())?;
        flow::domain_warning(account, &row.hosts)
    }

    /// `Test`: `tracker.check` on the chosen host, then the detected `api`/`cloud_id` are saved.
    fn test(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(form), Some(host)) = (self.form(cx), self.test_host.clone()) else {
            self.tested = Some(Err("Connect to a host with a current Divider first.".into()));
            cx.notify();
            return;
        };
        let saved = match form.apply(&self.trackers) {
            Ok(t) => t,
            Err(e) => {
                self.tested = Some(Err(e));
                cx.notify();
                return;
            }
        };
        let Some(account) = saved.by_name(form.name.trim()) else {
            return;
        };
        let needs_vault = account.vault_item().is_some();
        if needs_vault && !self.vault.read(cx).is_unlocked() {
            let view = cx.entity().downgrade();
            with_unlocked(self.vault.clone(), window, cx, move |window, cx| {
                let _ = view.update(cx, |this, cx| this.test(window, cx));
            });
            return;
        }
        let auth = if needs_vault {
            use_vault(&self.vault, cx, |v| {
                trackers::auth_for(account, Some(v), &host, Purpose::Read)
            })
            .unwrap_or_else(|| Err("the vault locked; unlock it again".into()))
        } else {
            trackers::auth_for(account, None, &host, Purpose::Read)
        };
        let auth = match auth {
            Ok(a) => a,
            Err(e) => {
                self.tested = Some(Err(e));
                cx.notify();
                return;
            }
        };
        self.testing = true;
        let rx = on_host(host, self.prompter.clone(), move |c| async move {
            c.tracker_check(auth).await
        });
        deliver(rx, window, cx, |this, r: Result<_, Error>, _, cx| {
            this.testing = false;
            match r {
                Ok(result) => {
                    this.tested = Some(Ok(format!("Signed in as {}", result.user)));
                    if let Some(form) = this.editing.as_mut() {
                        form.checked(&result);
                    }
                    // Saves what Test detected (contracts/desktop.md).
                    if let Some(form) = this.form(cx)
                        && let Ok(t) = form.apply(&this.trackers)
                    {
                        this.save_file(t, cx);
                    }
                }
                Err(e) => this.tested = Some(Err(e.to_string())),
            }
            cx.notify();
        });
        cx.notify();
    }

    fn save_defaults(&mut self, cx: &mut Context<Self>) {
        let mut t = self.trackers.clone();
        let agent = text_of(&self.agent, cx);
        t.task.agent = Some(agent.trim().to_owned()).filter(|a| !a.is_empty());
        if self.save_file(t, cx) {
            self.notice = Some("Saved the task defaults".into());
        }
        cx.notify();
    }

    fn list(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let accounts: Vec<(String, String, String)> = self
            .trackers
            .accounts()
            .iter()
            .map(|a| {
                (
                    a.name().to_owned(),
                    a.tracker().label().to_owned(),
                    a.source_label(),
                )
            })
            .collect();
        v_flex()
            .gap(px(4.))
            .when(accounts.is_empty(), |s| {
                s.child(small(flow::T_NO_ACCOUNT, look))
            })
            .children(accounts.into_iter().map(|(name, kind, source)| {
                let (edit, remove) = (name.clone(), name.clone());
                h_flex()
                    .id(ElementId::Name(format!("tracker-account-{name}").into()))
                    .h(px(36.))
                    .px(px(8.))
                    .gap(px(10.))
                    .items_center()
                    .child(heading(name.clone(), look))
                    .child(small(format!("{kind} · {source}"), look))
                    .child(div().flex_1())
                    .child(
                        Button::new(ElementId::Name(format!("tracker-edit-{name}").into()))
                            .ghost()
                            .xsmall()
                            .label("Edit")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(a) = this.trackers.by_name(&edit) {
                                    let form = AccountForm::edit(a);
                                    this.edit(form, window, cx);
                                }
                            })),
                    )
                    .child(
                        Button::new(ElementId::Name(format!("tracker-remove-{name}").into()))
                            .ghost()
                            .xsmall()
                            .label("Remove")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.remove(remove.clone(), cx);
                            })),
                    )
            }))
            .child(
                h_flex()
                    .gap(px(8.))
                    .pt(px(4.))
                    .child(
                        Button::new("tracker-add-jira")
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .label("Jira account")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.edit(AccountForm::new(AccountKind::Jira), window, cx);
                            })),
                    )
                    .child(
                        Button::new("tracker-add-github")
                            .ghost()
                            .small()
                            .icon(IconName::Plus)
                            .label("GitHub account")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.edit(AccountForm::new(AccountKind::GitHub), window, cx);
                            })),
                    ),
            )
    }

    fn editor(&self, form: &AccountForm, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let jira = form.kind == AccountKind::Jira;
        let token_label = match &form.token {
            TokenSource::Gh => "GitHub CLI on the task's host".to_owned(),
            TokenSource::Vault(id) if id.is_empty() => "Vault key…".to_owned(),
            TokenSource::Vault(id) => self
                .keys
                .as_ref()
                .and_then(|k| k.iter().find(|k| &k.id == id))
                .map_or_else(
                    || "Vault key (chosen)".to_owned(),
                    |k| format!("{} · {}", k.project, k.name),
                ),
        };
        let keys: Vec<(String, String)> = self
            .keys
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|k| {
                let domains = if k.hosts.is_empty() {
                    "no allowed domains".to_owned()
                } else {
                    k.hosts.join(", ")
                };
                (k.id, format!("{} · {} ({domains})", k.project, k.name))
            })
            .collect();
        let loaded = self.keys.is_some();
        let view = cx.entity().downgrade();
        let token = Button::new("tracker-token")
            .ghost()
            .small()
            .label(token_label)
            .dropdown_menu(move |menu, _, _| {
                let mut menu = menu;
                if !jira {
                    let view = view.clone();
                    menu = menu.item(
                        PopupMenuItem::new("GitHub CLI on the task's host").on_click(
                            move |_, _, cx| {
                                let _ = view.update(cx, |v, cx| {
                                    if let Some(f) = v.editing.as_mut() {
                                        f.token = TokenSource::Gh;
                                    }
                                    cx.notify();
                                });
                            },
                        ),
                    );
                }
                if !loaded {
                    let view = view.clone();
                    menu = menu.item(PopupMenuItem::new("Show vault keys…").on_click(
                        move |_, window, cx| {
                            let _ = view.update(cx, |v, cx| v.load_keys(window, cx));
                        },
                    ));
                }
                keys.iter().fold(menu, |menu, (id, label)| {
                    let (view, id) = (view.clone(), id.clone());
                    menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |v, cx| {
                            if let Some(f) = v.editing.as_mut() {
                                f.token = TokenSource::Vault(id.clone());
                            }
                            cx.notify();
                        });
                    }))
                })
            });
        let hosts: Vec<(String, String)> = task_hosts()
            .0
            .into_iter()
            .map(|h| {
                let label = host_label(&h);
                (h, label)
            })
            .collect();
        let view = cx.entity().downgrade();
        let test_host = Button::new("tracker-test-host")
            .ghost()
            .small()
            .label(
                self.test_host
                    .as_deref()
                    .map_or_else(|| "No host".to_owned(), host_label),
            )
            .dropdown_menu(move |menu, _, _| {
                hosts.iter().fold(menu, |menu, (host, label)| {
                    let (view, host) = (view.clone(), host.clone());
                    menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, _, cx| {
                        let _ = view.update(cx, |v, cx| {
                            v.test_host = Some(host.clone());
                            cx.notify();
                        });
                    }))
                })
            });
        let warning = self.form(cx).and_then(|f| self.warning(&f));
        card(look)
            .child(heading(
                match (&form.original, jira) {
                    (Some(n), _) => format!("Edit {n}"),
                    (None, true) => "New Jira account".into(),
                    (None, false) => "New GitHub account".into(),
                },
                look,
            ))
            .child(field("Name", Input::new(&self.name).small(), look))
            .when(jira, |s| {
                s.child(field("Jira site", Input::new(&self.site).small(), look))
                    .child(field("Email", Input::new(&self.email).small(), look))
            })
            .child(field("Token", token, look))
            .children(warning.map(|w| small(w, look).text_color(look.text)))
            .when(jira, |s| {
                s.child(
                    h_flex()
                        .gap(px(12.))
                        .child(div().flex_1().child(field(
                            "Status at start",
                            Input::new(&self.start_status).small(),
                            look,
                        )))
                        .child(div().flex_1().child(field(
                            "Status when finished",
                            Input::new(&self.finish_status).small(),
                            look,
                        ))),
                )
            })
            .child(
                Switch::new("tracker-write-back")
                    .label("Write back by default")
                    .checked(form.write_back)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        if let Some(f) = this.editing.as_mut() {
                            f.write_back = *on;
                        }
                        cx.notify();
                    })),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .child(small("Test on", look))
                    .child(test_host)
                    .child(
                        Button::new("tracker-test")
                            .small()
                            .label("Test")
                            .loading(self.testing)
                            .on_click(cx.listener(|this, _, window, cx| this.test(window, cx))),
                    )
                    .children(self.tested.clone().map(|r| match r {
                        Ok(text) => small(text, look).text_color(look.text).into_any_element(),
                        Err(e) => inline_error(e, look).into_any_element(),
                    })),
            )
            .children(self.error.clone().map(|e| inline_error(e, look)))
            .child(
                h_flex()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("tracker-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.editing = None;
                                this.error = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("tracker-save")
                            .primary()
                            .label("Save")
                            .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                    ),
            )
    }

    fn defaults(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let d = &self.trackers.task;
        let view = cx.entity().downgrade();
        let settle = Button::new("tracker-settle")
            .ghost()
            .small()
            .label(format!("{} min", d.settle_minutes))
            .dropdown_menu(move |menu, _, _| {
                SETTLE_CHOICES.iter().fold(menu, |menu, m| {
                    let (view, m) = (view.clone(), *m);
                    menu.item(
                        PopupMenuItem::new(format!("{m} min")).on_click(move |_, _, cx| {
                            let _ = view.update(cx, |v, cx| {
                                let mut t = v.trackers.clone();
                                t.task.settle_minutes = m;
                                v.save_file(t, cx);
                                cx.notify();
                            });
                        }),
                    )
                })
            });
        v_flex()
            .gap(px(8.))
            .child(heading("Task defaults", look))
            .child(
                h_flex()
                    .gap(px(12.))
                    .items_end()
                    .child(div().w(px(220.)).child(field(
                        "Agent",
                        Input::new(&self.agent).small(),
                        look,
                    )))
                    .child(
                        Button::new("tracker-defaults-save")
                            .ghost()
                            .small()
                            .label("Save agent")
                            .on_click(cx.listener(|this, _, _, cx| this.save_defaults(cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(16.))
                    .items_center()
                    .child(
                        Checkbox::new("tracker-worktree")
                            .label("Separate worktree")
                            .checked(d.worktree)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                let mut t = this.trackers.clone();
                                t.task.worktree = *on;
                                this.save_file(t, cx);
                                cx.notify();
                            })),
                    )
                    .child(small("Settle time", look))
                    .child(settle),
            )
    }
}

impl Render for AccountsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let editing = self.editing.clone();
        let github_gh = editing
            .as_ref()
            .is_some_and(|f| f.kind == AccountKind::GitHub && f.token == TokenSource::Gh);
        v_flex()
            .w_full()
            .max_h(px(520.))
            .gap(px(12.))
            .text_size(px(TEXT_BODY))
            .children(self.load_error.clone().map(|e| inline_error(e, &look)))
            .child(self.list(&look, cx))
            .children(editing.map(|f| self.editor(&f, &look, cx).into_any_element()))
            .when(github_gh, |s| {
                s.child(small(
                    format!(
                        "{} tokens come from `gh auth token` on the task's host, each time one is needed.",
                        Tracker::Github.label()
                    ),
                    &look,
                ))
            })
            .child(div().h(px(1.)).bg(look.divider))
            .child(self.defaults(&look, cx))
            .children(self.notice.clone().map(|n| small(n, &look)))
    }
}
