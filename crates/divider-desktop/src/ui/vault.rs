//! The key vault dialogs (spec 010 contracts/ui.md "Desktop"): unlock with `Forgot password?`,
//! the create flow with its recovery sheet, the manager (`Keys…`), `New session in project…`,
//! `Session keys on <host>…`, and the key badge of session cards and pane headers.
//!
//! A thin GPUI drawing of [`crate::vault_flow`], where every decision lives (tested on the build
//! host). Glass dialogs through [`overlay_dialog`]; env mode is always the drawn open eye plus
//! "agent can read this", never a colour and never the warm red. Slow vault work (scrypt) runs on
//! a thread of its own, host calls on the client runtime.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Selectable as _, Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use divider_client::vault::{self, Vault, grant};
use divider_client::{AuditEntry, GrantMode, GrantRow, KeyBadge, Prompter, Secret};

use crate::remote::{host_label, is_connected};
use crate::ui::marks::{eye_mark, key_mark};
use crate::ui::theme::{
    Look, MONO_FAMILY, RADIUS_SM, TEXT_BODY, TEXT_LABEL, TEXT_SMALL, hsla, overlay_dialog,
};
use crate::ui::workspace::Workspace;
use crate::vault_flow::{
    self as flow, CreateFlow, CreateStep, DeletePlan, ImportReview, Keeper, KeyEditor, KeyFields,
    LiveGrant, ModeBadge, NewSession, RecoverySheet, RecoveryStep, Support, Target,
};

/// How often the idle lock is checked.
const TICK: Duration = Duration::from_secs(15);
/// Audit entries the audit tab asks for.
const AUDIT_LIMIT: u32 = 200;
const LOCKED: &str = "the vault locked; unlock it again";

// ----- the window's vault --------------------------------------------------------------------

/// The window's unlocked vault (or none) and its idle lock timer. Dropping it (window closed)
/// forgets every value.
pub struct VaultState {
    path: Result<PathBuf, String>,
    keeper: Keeper,
    _timer: Task<()>,
}

impl VaultState {
    pub fn new(idle_minutes: u32, cx: &mut Context<Self>) -> Self {
        let timer = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let ticked = this.update(cx, |state, cx| {
                    if state.keeper.tick(Instant::now()) {
                        cx.notify();
                    }
                });
                if ticked.is_err() {
                    break;
                }
            }
        });
        Self {
            path: vault::path::vault_file().map_err(|e| format!("no place for the vault: {e}")),
            keeper: Keeper::new(idle_minutes),
            _timer: timer,
        }
    }

    #[must_use]
    pub fn is_unlocked(&self) -> bool {
        self.keeper.is_unlocked()
    }
}

/// Runs `f` with the vault for an action (restarts the idle timer); `None` when locked.
pub(crate) fn use_vault<R>(
    state: &Entity<VaultState>,
    cx: &mut App,
    f: impl FnOnce(&mut Vault) -> R,
) -> Option<R> {
    state.update(cx, |s, cx| {
        let result = s.keeper.use_vault(Instant::now()).map(f);
        cx.notify();
        result
    })
}

fn put_back(state: &Entity<VaultState>, vault: Vault, cx: &mut App) {
    state.update(cx, |s, cx| {
        s.keeper.put(vault, Instant::now());
        cx.notify();
    });
}

/// Runs `work` on a thread of its own (scrypt takes most of a second).
fn off_thread<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> smol::channel::Receiver<T> {
    let (tx, rx) = smol::channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.try_send(work());
    });
    rx
}

/// Runs `work` on the client runtime.
pub(crate) fn on_runtime<T: Send + 'static>(
    work: impl Future<Output = T> + Send + 'static,
) -> smol::channel::Receiver<T> {
    let (tx, rx) = smol::channel::bounded(1);
    crate::remote::runtime().spawn(async move {
        let _ = tx.send(work.await).await;
    });
    rx
}

/// Hands the answer on `rx` to the view, if it is still open.
pub(crate) fn deliver<V: 'static, T: 'static>(
    rx: smol::channel::Receiver<T>,
    window: &mut Window,
    cx: &mut Context<V>,
    apply: impl FnOnce(&mut V, T, &mut Window, &mut Context<V>) + 'static,
) {
    cx.spawn_in(window, async move |this, cx| {
        let Ok(value) = rx.recv().await else {
            return;
        };
        let _ = this.update_in(cx, |view, window, cx| apply(view, value, window, cx));
    })
    .detach();
}

pub(crate) fn input<V: 'static>(
    window: &mut Window,
    cx: &mut Context<V>,
    placeholder: &'static str,
    masked: bool,
) -> Entity<InputState> {
    cx.new(|cx| {
        InputState::new(window, cx)
            .masked(masked)
            .placeholder(placeholder)
    })
}

pub(crate) fn text_of(input: &Entity<InputState>, cx: &App) -> String {
    input.read(cx).value().to_string()
}

pub(crate) fn set(input: &Entity<InputState>, text: &str, window: &mut Window, cx: &mut App) {
    input.update(cx, |state, cx| state.set_value(text, window, cx));
}

/// Where save dialogs start.
fn home_dir() -> PathBuf {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).map_or_else(|| PathBuf::from("."), PathBuf::from)
}

// ----- shared pieces -------------------------------------------------------------------------

pub(crate) fn small(text: impl Into<SharedString>, look: &Look) -> Div {
    div()
        .text_size(px(TEXT_SMALL))
        .text_color(look.muted)
        .child(text.into())
}

pub(crate) fn problem(text: impl Into<SharedString>, look: &Look) -> Div {
    div()
        .text_size(px(TEXT_SMALL))
        .text_color(look.error)
        .child(text.into())
}

pub(crate) fn heading(text: impl Into<SharedString>, look: &Look) -> Div {
    div()
        .text_size(px(TEXT_BODY))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(look.text)
        .child(text.into())
}

pub(crate) fn mono(text: impl Into<SharedString>, look: &Look) -> Div {
    div()
        .font_family(MONO_FAMILY)
        .text_size(px(TEXT_SMALL))
        .text_color(look.muted)
        .child(text.into())
}

pub(crate) fn field(label: &'static str, control: impl IntoElement, look: &Look) -> Div {
    v_flex()
        .gap(px(4.))
        .child(small(label, look))
        .child(control)
}

pub(crate) fn card(look: &Look) -> Div {
    v_flex()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(look.divider)
}

/// `hidden`, or the open eye plus "agent can read this".
pub fn mode_badge(badge: ModeBadge, look: &Look) -> Div {
    h_flex()
        .flex_none()
        .gap(px(4.))
        .items_center()
        .text_size(px(TEXT_SMALL))
        .text_color(if badge.eye { look.text } else { look.muted })
        .when(badge.eye, |s| s.child(eye_mark(look.text)))
        .child(badge.text)
}

/// The key glyph with the number of keys, the open eye when any key is in env mode, and a
/// tooltip with names and modes; `None` for a session without keys.
pub fn keys_badge(id: impl Into<ElementId>, keys: &[KeyBadge], look: &Look) -> Option<AnyElement> {
    let badge = flow::keys_badge(keys)?;
    let tooltip: SharedString = badge.tooltip.into();
    Some(
        h_flex()
            .id(id)
            .flex_none()
            .gap(px(3.))
            .items_center()
            .text_size(px(TEXT_SMALL))
            .text_color(look.muted)
            .child(key_mark(look.muted))
            .child(badge.count.to_string())
            .when(badge.eye, |s| s.child(eye_mark(look.text)))
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .into_any_element(),
    )
}

/// The recovery key in rows of four numbered groups; `print` draws it dark on white.
fn groups_sheet(groups: &[String], print: bool, look: &Look) -> Div {
    let (ink, number, paper) = if print {
        let dawn = crate::palette::DAWN;
        (
            hsla(dawn.text, 1.0),
            hsla(dawn.muted, 1.0),
            Some(hsla(dawn.raised, 1.0)),
        )
    } else {
        (look.text, look.muted, None)
    };
    v_flex()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(RADIUS_SM))
        .border_1()
        .border_color(look.divider)
        .when_some(paper, |s, paper| s.bg(paper))
        .children(groups.chunks(4).enumerate().map(|(row, chunk)| {
            h_flex()
                .gap(px(18.))
                .children(chunk.iter().enumerate().map(move |(i, group)| {
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(
                            div()
                                .w(px(18.))
                                .text_size(px(TEXT_LABEL))
                                .text_color(number)
                                .child((row * 4 + i + 1).to_string()),
                        )
                        .child(
                            div()
                                .font_family(MONO_FAMILY)
                                .text_size(px(15.))
                                .text_color(ink)
                                .child(group.clone()),
                        )
                }))
        }))
}

/// Notes and problems above a panel.
fn notes(list: &[String], look: &Look) -> Div {
    v_flex().gap(px(4.)).children(
        list.iter()
            .map(|n| small(n.clone(), look).text_color(look.text)),
    )
}

/// Opens `then` once the vault is unlocked: at once when it is, else after the unlock dialog
/// (or the create flow on first use).
pub(crate) fn with_unlocked(
    state: Entity<VaultState>,
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(&mut Window, &mut App) + 'static,
) {
    let path = state.read(cx).path.clone();
    let path = match path {
        Ok(path) => path,
        Err(error) => {
            window.push_notification(error, cx);
            return;
        }
    };
    if state.read(cx).is_unlocked() {
        // Deferred: callers run inside their own view's update, and `then` updates that view.
        window.defer(cx, then);
        return;
    }
    let view = cx.new(|cx| GateView::new(state, path, Box::new(then), window, cx));
    let first = std::cell::Cell::new(true);
    let abandon = view.clone();
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            let focus = view.read(cx).password.focus_handle(cx);
            focus.focus(window, cx);
        }
        let abandon = abandon.clone();
        overlay_dialog(dialog, cx)
            .title(view.read(cx).title())
            .w(px(480.))
            .child(view.clone())
            .on_close(move |_, _, cx| abandon.update(cx, |gate, _| gate.abandon()))
    });
}

// ----- unlock, create, recover ---------------------------------------------------------------

/// What runs once the vault is open.
type Then = Box<dyn FnOnce(&mut Window, &mut App)>;

enum Gate {
    Unlock,
    Create(Box<CreateFlow>),
    Recover,
}

/// What `submit` does now.
#[derive(Clone, Copy)]
enum Step {
    Unlock,
    Password,
    Sheet,
    Confirm,
    Done,
    Recover,
}

struct GateView {
    state: Entity<VaultState>,
    path: PathBuf,
    gate: Gate,
    password: Entity<InputState>,
    again: Entity<InputState>,
    key: Entity<InputState>,
    typed: [Entity<InputState>; 3],
    backup: Option<PathBuf>,
    print: bool,
    message: Option<String>,
    error: Option<String>,
    busy: bool,
    then: Option<Then>,
    _subscriptions: Vec<Subscription>,
}

impl GateView {
    fn new(
        state: Entity<VaultState>,
        path: PathBuf,
        then: Then,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let gate = if flow::vault_exists(&path) {
            Gate::Unlock
        } else {
            Gate::Create(Box::new(CreateFlow::new(path.clone())))
        };
        let password = input(window, cx, "master password", true);
        let again = input(window, cx, "the same password again", true);
        let key = input(window, cx, "recovery key (AGESEC RETKEY 1…)", false);
        let typed = [
            input(window, cx, "group", false),
            input(window, cx, "group", false),
            input(window, cx, "group", false),
        ];
        let mut subscriptions = Vec::new();
        for field in [&password, &again, &typed[2]] {
            subscriptions.push(cx.subscribe_in(
                field,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.submit(window, cx);
                    }
                },
            ));
        }
        Self {
            state,
            path,
            gate,
            password,
            again,
            key,
            typed,
            backup: None,
            print: false,
            message: None,
            error: None,
            busy: false,
            then: Some(then),
            _subscriptions: subscriptions,
        }
    }

    fn title(&self) -> &'static str {
        match &self.gate {
            Gate::Unlock => "Unlock the key vault",
            Gate::Create(f) => match f.step() {
                CreateStep::Password => "Create the key vault",
                CreateStep::Sheet | CreateStep::Done => "Your recovery key",
                CreateStep::Confirm => "Confirm the recovery key",
            },
            Gate::Recover => "Forgot password",
        }
    }

    fn abandon(&mut self) {
        if let Gate::Create(f) = &mut self.gate {
            f.abandon();
        }
    }

    fn clear(&self, window: &mut Window, cx: &mut App) {
        for field in [&self.password, &self.again, &self.key] {
            set(field, "", window, cx);
        }
        for field in &self.typed {
            set(field, "", window, cx);
        }
    }

    /// Unlocked or created: keep the vault, close, open what was asked for.
    fn done(&mut self, vault: Vault, window: &mut Window, cx: &mut Context<Self>) {
        put_back(&self.state, vault, cx);
        self.clear(window, cx);
        let then = self.then.take();
        window.close_dialog(cx);
        if let Some(then) = then {
            then(window, cx);
        }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.error = None;
        let path = self.path.clone();
        let step = match &self.gate {
            Gate::Unlock => Step::Unlock,
            Gate::Create(f) => match f.step() {
                CreateStep::Password => Step::Password,
                CreateStep::Sheet => Step::Sheet,
                CreateStep::Confirm => Step::Confirm,
                CreateStep::Done => Step::Done,
            },
            Gate::Recover => Step::Recover,
        };
        match step {
            Step::Unlock => {
                let password = text_of(&self.password, cx);
                self.busy = true;
                let rx = off_thread(move || flow::unlock(&path, &password));
                deliver(rx, window, cx, |this, result, window, cx| {
                    this.busy = false;
                    match result {
                        Ok(vault) => this.done(vault, window, cx),
                        Err(error) => this.error = Some(error),
                    }
                    cx.notify();
                });
            }
            Step::Password => {
                let (password, again) = (text_of(&self.password, cx), text_of(&self.again, cx));
                self.busy = true;
                let rx = off_thread(move || flow::create(&path, &password, &again));
                deliver(rx, window, cx, |this, result, window, cx| {
                    this.busy = false;
                    if let Gate::Create(f) = &mut this.gate {
                        f.created(result);
                    }
                    this.clear(window, cx);
                    cx.notify();
                });
            }
            Step::Sheet => {
                if let Gate::Create(f) = &mut self.gate {
                    f.to_confirm();
                }
                self.print = false;
                self.typed[0].focus_handle(cx).focus(window, cx);
            }
            Step::Confirm => {
                let typed = [
                    text_of(&self.typed[0], cx),
                    text_of(&self.typed[1], cx),
                    text_of(&self.typed[2], cx),
                ];
                let finished = match &mut self.gate {
                    Gate::Create(f) => f.finish([&typed[0], &typed[1], &typed[2]]).ok(),
                    _ => None,
                };
                if let Some(vault) = finished {
                    self.done(vault, window, cx);
                }
            }
            Step::Recover => {
                let key = text_of(&self.key, cx);
                let (password, again) = (text_of(&self.password, cx), text_of(&self.again, cx));
                let backup = self.backup.clone();
                self.busy = true;
                let rx = off_thread(move || {
                    flow::recover(&path, &key, backup.as_deref(), &password, &again)
                });
                deliver(rx, window, cx, |this, result, window, cx| {
                    this.busy = false;
                    match result {
                        Ok(()) => {
                            this.gate = Gate::Unlock;
                            this.backup = None;
                            this.message =
                                Some("New password set. Unlock the vault with it.".into());
                            this.clear(window, cx);
                        }
                        Err(error) => this.error = Some(error),
                    }
                    cx.notify();
                });
            }
            Step::Done => {}
        }
        cx.notify();
    }

    fn choose_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use this backup".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let _ = this.update_in(cx, |this, _, cx| {
                this.backup = paths.into_iter().next();
                cx.notify();
            });
        })
        .detach();
    }

    fn save_backup_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = cx.prompt_for_new_path(&home_dir(), Some("divider-vault-backup.json"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(to))) = target.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                let result = match &this.gate {
                    Gate::Create(f) => f.backup(&to),
                    _ => flow::back_up(&this.path, &to),
                };
                match result {
                    Ok(()) => window.push_notification(
                        format!("Encrypted backup copy saved to {}", to.display()),
                        cx,
                    ),
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn primary(&self) -> &'static str {
        match &self.gate {
            Gate::Unlock => "Unlock",
            Gate::Create(f) => match f.step() {
                CreateStep::Password => "Continue",
                CreateStep::Sheet => "I have written it down",
                CreateStep::Confirm | CreateStep::Done => "Create vault",
            },
            Gate::Recover => "Set new password",
        }
    }
}

impl Render for GateView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let mut body = v_flex().w_full().gap(px(12.)).text_size(px(TEXT_BODY));
        if let Some(message) = &self.message {
            body = body.child(small(message.clone(), &look).text_color(look.text));
        }
        let mut back: Option<&'static str> = None;
        body = match &self.gate {
            Gate::Unlock => body
                .child(small(
                    "Your keys are in the vault on this computer. Type its master password.",
                    &look,
                ))
                .child(Input::new(&self.password)),
            Gate::Create(f) => match f.step() {
                CreateStep::Password => body
                    .child(small(
                        "Choose the vault's master password (at least 8 characters). With it, or \
                         with the recovery key you get next, you open your keys.",
                        &look,
                    ))
                    .child(Input::new(&self.password))
                    .child(Input::new(&self.again)),
                CreateStep::Sheet | CreateStep::Done => body
                    .child(div().text_color(look.text).child(flow::T_RECOVERY))
                    .child(groups_sheet(&f.groups(), self.print, &look))
                    .when(self.print, |s| s.child(small(flow::PRINT_NOTE, &look)))
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(
                                Button::new("gate-print")
                                    .ghost()
                                    .label("Print…")
                                    .selected(self.print)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.print = !this.print;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("gate-backup")
                                    .ghost()
                                    .label("Save backup copy…")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.save_backup_copy(window, cx);
                                    })),
                            ),
                    ),
                CreateStep::Confirm => {
                    back = Some("Back to the key");
                    let [a, b, c] = f.challenge();
                    body.child(small(
                        "Type these groups of your recovery key, to show you have it.",
                        &look,
                    ))
                    .children(
                        [a, b, c]
                            .into_iter()
                            .zip(self.typed.iter())
                            .map(|(index, slot)| {
                                h_flex()
                                    .gap(px(12.))
                                    .items_center()
                                    .child(small(format!("Group {}", index + 1), &look).w(px(70.)))
                                    .child(div().flex_1().child(Input::new(slot)))
                            }),
                    )
                }
            },
            Gate::Recover => {
                back = Some("Back");
                let source = self.backup.as_ref().map_or_else(
                    || "the current vault file".to_owned(),
                    |p| p.display().to_string(),
                );
                body.child(small(
                    "Type your recovery key. It sets a new master password; nothing changes \
                     if the key does not match the vault.",
                    &look,
                ))
                .child(Input::new(&self.key))
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .child(
                            Button::new("gate-use-backup")
                                .ghost()
                                .small()
                                .label("Use a backup file…")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.choose_backup(window, cx);
                                })),
                        )
                        .child(small(format!("with {source}"), &look)),
                )
                .child(Input::new(&self.password))
                .child(Input::new(&self.again))
            }
        };
        if let Some(error) = self.error.clone().or_else(|| match &self.gate {
            Gate::Create(f) => f.error().map(str::to_owned),
            _ => None,
        }) {
            body = body.child(problem(error, &look));
        }
        let unlock = matches!(self.gate, Gate::Unlock);
        let footer = h_flex()
            .gap(px(8.))
            .items_center()
            .when(unlock, |s| {
                s.child(
                    Button::new("gate-forgot")
                        .link()
                        .label("Forgot password?")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.gate = Gate::Recover;
                            this.error = None;
                            this.message = None;
                            this.clear(window, cx);
                            cx.notify();
                        })),
                )
            })
            .when_some(back, |s, label| {
                s.child(
                    Button::new("gate-back")
                        .ghost()
                        .label(label)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Gate::Create(f) = &mut this.gate {
                                f.back_to_sheet();
                            } else {
                                this.gate = Gate::Unlock;
                            }
                            this.error = None;
                            cx.notify();
                        })),
                )
            })
            .child(div().flex_1())
            .child(
                Button::new("gate-ok")
                    .primary()
                    .label(self.primary())
                    .loading(self.busy)
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
            );
        body.child(footer)
    }
}

// ----- the manager (Keys…) -------------------------------------------------------------------

/// Opens the vault manager (unlocking first).
pub fn open_manager(
    state: Entity<VaultState>,
    prompter: Prompter,
    window: &mut Window,
    cx: &mut App,
) {
    let gate_state = state.clone();
    with_unlocked(gate_state, window, cx, move |window, cx| {
        let view = cx.new(|cx| ManagerView::new(state, prompter, window, cx));
        window.open_dialog(cx, move |dialog, _, cx| {
            overlay_dialog(dialog, cx)
                .title("Keys")
                .w(px(980.))
                .child(view.clone())
        });
    });
}

enum Panel {
    Keys,
    Editor(KeyEditor),
    Import(ImportReview),
    Delete(DeletePlan),
    AddProject,
    Password,
    Recovery(RecoverySheet),
    Help,
}

struct ManagerView {
    state: Entity<VaultState>,
    prompter: Prompter,
    selected: Option<String>,
    live: Vec<LiveGrant>,
    panel: Panel,
    /// The value `Reveal` showed (wiped when hidden or closed).
    revealed: Option<Secret>,
    name: Entity<InputState>,
    env: Entity<InputState>,
    value: Entity<InputState>,
    domains: Entity<InputState>,
    header: Entity<InputState>,
    project_name: Entity<InputState>,
    folder: Entity<InputState>,
    current: Entity<InputState>,
    password: Entity<InputState>,
    again: Entity<InputState>,
    host: Option<String>,
    hosts: Vec<(String, String)>,
    notes: Vec<String>,
    error: Option<String>,
    busy: bool,
    _subscriptions: Vec<Subscription>,
}

impl ManagerView {
    fn new(
        state: Entity<VaultState>,
        prompter: Prompter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let domains = input(window, cx, "api.example.com *.example.com", false);
        // Domain chips are checked as typed.
        let subscriptions =
            vec![
                cx.subscribe_in(&domains, window, |_, _, event: &InputEvent, _, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                }),
            ];
        let selected = state
            .read(cx)
            .keeper
            .vault()
            .and_then(|v| v.projects().first().map(|p| p.name.clone()));
        let mut view = Self {
            state,
            prompter,
            selected,
            live: Vec::new(),
            panel: Panel::Keys,
            revealed: None,
            name: input(window, cx, "OpenAI", false),
            env: input(window, cx, "OPENAI_API_KEY", false),
            value: input(window, cx, "value", true),
            domains,
            header: input(window, cx, "header (optional, e.g. x-api-key)", false),
            project_name: input(window, cx, "project name", false),
            folder: input(window, cx, "/srv/shop or C:\\work\\shop", false),
            current: input(window, cx, "master password", true),
            password: input(window, cx, "new password", true),
            again: input(window, cx, "new password again", true),
            host: None,
            hosts: divider_client::hosts()
                .into_iter()
                .map(|h| (h.address.to_string(), h.label))
                .collect(),
            notes: Vec::new(),
            error: None,
            busy: false,
            _subscriptions: subscriptions,
        };
        view.refresh_live(window, cx);
        view
    }

    fn refresh_live(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = on_runtime(crate::remote::live_grants(self.prompter.clone()));
        deliver(rx, window, cx, |this, live, _, cx| {
            this.live = live;
            cx.notify();
        });
    }

    fn show(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        self.panel = panel;
        self.error = None;
        self.revealed = None;
        for field in [&self.value, &self.current, &self.password, &self.again] {
            set(field, "", window, cx);
        }
        cx.notify();
    }

    fn edit_key(&mut self, name: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project_name) = self.selected.clone() else {
            return;
        };
        let (editor, texts) = {
            let state = self.state.read(cx);
            let Some(project) = state.keeper.vault().and_then(|v| v.project(&project_name)) else {
                return;
            };
            match name.as_deref().and_then(|n| grant::find(project, n)) {
                Some(item) => (
                    KeyEditor::edit(project, item),
                    [
                        item.name.clone(),
                        item.env.clone(),
                        item.inject.hosts.join(" "),
                        item.inject.header.clone().unwrap_or_default(),
                    ],
                ),
                None => (KeyEditor::new_key(&project.name), Default::default()),
            }
        };
        for (field, text) in [&self.name, &self.env, &self.domains, &self.header]
            .into_iter()
            .zip(&texts)
        {
            set(field, text, window, cx);
        }
        self.show(Panel::Editor(editor), window, cx);
    }

    fn save_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let texts = [
            text_of(&self.name, cx),
            text_of(&self.env, cx),
            text_of(&self.value, cx),
            text_of(&self.domains, cx),
            text_of(&self.header, cx),
        ];
        let Panel::Editor(editor) = &mut self.panel else {
            return;
        };
        let fields = KeyFields {
            name: &texts[0],
            env: &texts[1],
            value: &texts[2],
            domains: &texts[3],
            header: &texts[4],
        };
        match use_vault(&self.state, cx, |vault| editor.save(vault, &fields)) {
            Some(Ok(())) => {
                let project = editor.project().to_owned();
                self.selected = Some(project);
                self.show(Panel::Keys, window, cx);
            }
            Some(Err(error)) => self.error = Some(error),
            None => self.error = Some(LOCKED.into()),
        }
        cx.notify();
    }

    fn reveal(&mut self, cx: &mut Context<Self>) {
        let Panel::Editor(editor) = &mut self.panel else {
            return;
        };
        self.revealed = use_vault(&self.state, cx, |vault| editor.reveal(vault).cloned()).flatten();
        cx.notify();
    }

    fn pick_env_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import .env".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let read = std::fs::read_to_string(&path);
            let _ = this.update_in(cx, |this, window, cx| match read {
                Ok(text) => this.show(Panel::Import(ImportReview::parse(&text)), window, cx),
                Err(error) => {
                    this.error = Some(format!("cannot read {}: {error}", path.display()));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.selected.clone() else {
            return;
        };
        let Panel::Import(review) = &self.panel else {
            return;
        };
        match use_vault(&self.state, cx, |vault| review.apply(vault, &project)) {
            Some(Ok(n)) => {
                self.notes = vec![format!("Imported {n} keys into {project}.")];
                self.show(Panel::Keys, window, cx);
            }
            Some(Err(error)) => self.error = Some(error),
            None => self.error = Some(LOCKED.into()),
        }
        cx.notify();
    }

    fn ask_delete(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let plan = {
            let state = self.state.read(cx);
            let Some(project) = self
                .selected
                .as_deref()
                .and_then(|p| state.keeper.vault()?.project(p))
            else {
                return;
            };
            DeletePlan::new(project, name, &self.live)
        };
        if let Some(plan) = plan {
            self.show(Panel::Delete(plan), window, cx);
        }
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Panel::Delete(plan) = &self.panel else {
            return;
        };
        let plan = plan.clone();
        match use_vault(&self.state, cx, |vault| plan.delete(vault)) {
            Some(Ok(())) => {
                self.notes = vec![format!("{} deleted from {}.", plan.name, plan.project)];
                for host in plan.revoke_on() {
                    let (host, item, prompter) =
                        (host.clone(), plan.item.clone(), self.prompter.clone());
                    let rx = on_runtime(async move {
                        let result =
                            crate::remote::vault_revoke(&host, prompter, None, Some(item)).await;
                        (host, result.map_err(|e| e.to_string()))
                    });
                    deliver(rx, window, cx, |this, (host, result), window, cx| {
                        match result {
                            Ok(result) => this.notes.extend(flow::revoke_notes(&result)),
                            Err(error) => {
                                this.notes.push(format!("{}: {error}", host_label(&host)))
                            }
                        }
                        this.refresh_live(window, cx);
                        cx.notify();
                    });
                }
                self.show(Panel::Keys, window, cx);
            }
            Some(Err(error)) => self.error = Some(error),
            None => self.error = Some(LOCKED.into()),
        }
        cx.notify();
    }

    fn add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = text_of(&self.project_name, cx).trim().to_owned();
        let folder = text_of(&self.folder, cx).trim().to_owned();
        let Some(host) = self.host.clone() else {
            self.error = Some("pick the project's host".into());
            cx.notify();
            return;
        };
        if name.is_empty() || folder.is_empty() {
            self.error = Some("give the project a name and a folder".into());
        } else if !is_connected(&host) {
            self.error = Some(flow::connect_first(&host));
        } else {
            self.busy = true;
            let (prompter, query) = (self.prompter.clone(), host.clone());
            let rx = on_runtime(async move {
                crate::remote::vault_resolve(&query, prompter, &folder)
                    .await
                    .map_err(|e| e.to_string())
            });
            deliver(rx, window, cx, move |this, result, window, cx| {
                this.busy = false;
                let added = match result {
                    Ok(Some(resolved)) => use_vault(&this.state, cx, |vault| {
                        flow::add_project(vault, &name, &host, &resolved.project)
                    })
                    .unwrap_or_else(|| Err(LOCKED.into())),
                    Ok(None) => Err(flow::t_too_old(&host_label(&host))),
                    Err(error) => Err(error),
                };
                match added {
                    Ok(()) => {
                        this.selected = Some(name.clone());
                        set(&this.project_name, "", window, cx);
                        set(&this.folder, "", window, cx);
                        this.show(Panel::Keys, window, cx);
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        }
        cx.notify();
    }

    fn change_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (current, password, again) = (
            text_of(&self.current, cx),
            text_of(&self.password, cx),
            text_of(&self.again, cx),
        );
        let Some(mut vault) = self.state.update(cx, |s, _| s.keeper.take()) else {
            self.error = Some(LOCKED.into());
            return;
        };
        self.busy = true;
        let rx = off_thread(move || {
            let result = flow::change_password(&mut vault, &current, &password, &again);
            (vault, result)
        });
        deliver(rx, window, cx, |this, (vault, result), window, cx| {
            this.busy = false;
            put_back(&this.state, vault, cx);
            match result {
                Ok(()) => {
                    this.notes = vec!["Password changed.".into()];
                    this.show(Panel::Keys, window, cx);
                }
                Err(error) => this.error = Some(error),
            }
            cx.notify();
        });
        cx.notify();
    }

    fn recovery_step(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Panel::Recovery(sheet) = &self.panel else {
            return;
        };
        let password = text_of(&self.current, cx);
        match sheet.step() {
            RecoveryStep::Password => {
                let Ok(path) = self.state.read(cx).path.clone() else {
                    return;
                };
                self.busy = true;
                let rx = off_thread(move || flow::show_recovery_key(&path, &password));
                deliver(rx, window, cx, |this, result, window, cx| {
                    this.busy = false;
                    if let Panel::Recovery(sheet) = &mut this.panel {
                        sheet.shown(result);
                    }
                    set(&this.current, "", window, cx);
                    cx.notify();
                });
            }
            RecoveryStep::ConfirmReplace => {
                let Some(mut vault) = self.state.update(cx, |s, _| s.keeper.take()) else {
                    self.error = Some(LOCKED.into());
                    return;
                };
                self.busy = true;
                let rx = off_thread(move || {
                    let result = flow::replace_recovery_key(&mut vault, &password);
                    (vault, result)
                });
                deliver(rx, window, cx, |this, (vault, result), window, cx| {
                    this.busy = false;
                    put_back(&this.state, vault, cx);
                    if let Panel::Recovery(sheet) = &mut this.panel {
                        sheet.replaced(result);
                    }
                    set(&this.current, "", window, cx);
                    cx.notify();
                });
            }
            RecoveryStep::Shown | RecoveryStep::Replaced => {}
        }
        cx.notify();
    }

    fn back_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(path) = self.state.read(cx).path.clone() else {
            return;
        };
        let target = cx.prompt_for_new_path(&home_dir(), Some("divider-vault-backup.json"));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(to))) = target.await else {
                return;
            };
            let _ = this.update_in(cx, |this, _, cx| {
                match flow::back_up(&path, &to) {
                    Ok(()) => {
                        this.notes = vec![format!("Encrypted backup saved to {}.", to.display())];
                    }
                    Err(error) => this.error = Some(error),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn lock_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.revealed = None;
        self.state.update(cx, |s, cx| {
            s.keeper.lock();
            cx.notify();
        });
        window.close_dialog(cx);
    }

    // ----- panels ----------------------------------------------------------------------------

    fn locked_panel(&self, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let minutes = self.state.read(cx).keeper.idle().as_secs() / 60;
        card(look)
            .child(heading("The vault is locked", look))
            .child(small(
                format!(
                    "It locks after {minutes} minutes without a vault action, and on Lock now. \
                     Keys already given to running sessions keep working."
                ),
                look,
            ))
            .child(
                h_flex().child(
                    Button::new("vault-unlock-again")
                        .primary()
                        .label("Unlock…")
                        .on_click(cx.listener(|this, _, window, cx| {
                            window.close_dialog(cx);
                            open_manager(this.state.clone(), this.prompter.clone(), window, cx);
                        })),
                ),
            )
            .into_any_element()
    }

    fn keys_panel(&self, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let (projects, keys) = {
            let state = self.state.read(cx);
            let Some(vault) = state.keeper.vault() else {
                return div().into_any_element();
            };
            let keys = self
                .selected
                .as_deref()
                .and_then(|p| vault.project(p))
                .map(|p| flow::key_rows(p, &self.live));
            (flow::project_rows(vault), keys)
        };
        let project_list = v_flex()
            .w(px(280.))
            .flex_none()
            .gap(px(4.))
            .child(heading("Projects", look))
            .children(projects.into_iter().enumerate().map(|(i, p)| {
                let selected = self.selected.as_deref() == Some(p.name.as_str());
                let name = p.name.clone();
                v_flex()
                    .id(("vault-project", i))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(RADIUS_SM))
                    .cursor_pointer()
                    .when(selected, |s| s.bg(look.hover))
                    .when(!selected, |s| s.hover(|s| s.bg(look.text.opacity(0.04))))
                    .child(
                        h_flex()
                            .justify_between()
                            .child(heading(p.name.clone(), look))
                            .child(small(p.keys.to_string(), look)),
                    )
                    .children(p.locations.into_iter().map(|l| small(l, look).truncate()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.selected = Some(name.clone());
                        this.show(Panel::Keys, window, cx);
                    }))
            }))
            .child(
                h_flex().pt(px(4.)).child(
                    Button::new("vault-add-project")
                        .ghost()
                        .small()
                        .label("Add project")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.show(Panel::AddProject, window, cx);
                        })),
                ),
            );
        let right = match keys {
            None => v_flex().flex_1().child(small(
                "Add a project: a folder on a host. Sessions started in that folder can be \
                 given its keys.",
                look,
            )),
            Some(rows) => v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(6.))
                .child(
                    h_flex()
                        .gap(px(8.))
                        .items_center()
                        .child(heading(self.selected.clone().unwrap_or_default(), look))
                        .child(div().flex_1())
                        .child(
                            Button::new("vault-new-key")
                                .small()
                                .label("New key")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.edit_key(None, window, cx)
                                })),
                        )
                        .child(
                            Button::new("vault-import")
                                .ghost()
                                .small()
                                .label("Import .env…")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.pick_env_file(window, cx);
                                })),
                        ),
                )
                .when(rows.is_empty(), |s| {
                    s.child(small("No keys yet: add one or import a .env file.", look))
                })
                .children(rows.into_iter().enumerate().map(|(i, row)| {
                    let (edit, delete) = (row.name.clone(), row.name.clone());
                    let domains = if row.domains.is_empty() {
                        String::new()
                    } else {
                        row.domains.join(" · ")
                    };
                    v_flex()
                        .px(px(10.))
                        .py(px(8.))
                        .gap(px(2.))
                        .rounded(px(RADIUS_SM))
                        .border_1()
                        .border_color(look.divider)
                        .child(
                            h_flex()
                                .gap(px(10.))
                                .items_center()
                                .child(heading(row.name.clone(), look))
                                .child(mono(row.env.clone(), look))
                                .child(mode_badge(row.mode, look))
                                .when(row.needs_domains, |s| {
                                    s.child(small(flow::NEEDS_DOMAINS, look).text_color(look.text))
                                })
                                .child(div().flex_1())
                                .children(row.live_text().map(|t| small(t, look)))
                                .child(
                                    Button::new(("vault-edit", i))
                                        .ghost()
                                        .small()
                                        .label("Edit")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.edit_key(Some(edit.clone()), window, cx);
                                        })),
                                )
                                .child(
                                    Button::new(("vault-delete", i))
                                        .ghost()
                                        .small()
                                        .label("Delete")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.ask_delete(&delete, window, cx);
                                        })),
                                ),
                        )
                        .when(!domains.is_empty(), |s| s.child(small(domains, look)))
                        .children(
                            row.older_text()
                                .map(|t| small(t, look).text_color(look.text)),
                        )
                })),
        };
        h_flex()
            .w_full()
            .items_start()
            .gap(px(16.))
            .child(project_list)
            .child(
                div()
                    .id("vault-keys-scroll")
                    .flex_1()
                    .min_w_0()
                    .max_h(px(460.))
                    .overflow_y_scroll()
                    .child(right),
            )
            .into_any_element()
    }

    fn editor_panel(&self, editor: &KeyEditor, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let projects: Vec<String> = self
            .state
            .read(cx)
            .keeper
            .vault()
            .map(|v| v.projects().iter().map(|p| p.name.clone()).collect())
            .unwrap_or_default();
        let hidden = editor.mode() == GrantMode::Hidden;
        let title = editor
            .original()
            .map_or_else(|| "New key".to_owned(), |n| format!("Edit {n}"));
        let chips = flow::domain_chips(&text_of(&self.domains, cx));
        let chip_errors: Vec<String> = chips.iter().filter_map(|c| c.error.clone()).collect();
        let value_row = h_flex()
            .gap(px(8.))
            .items_center()
            .child(div().flex_1().child(Input::new(&self.value)))
            .when(editor.original().is_some(), |s| {
                let shown = self
                    .revealed
                    .as_ref()
                    .map_or_else(|| "••••••••".to_owned(), |v| v.expose().to_owned());
                s.child(mono(shown, look).text_color(look.text)).child(
                    Button::new("vault-reveal")
                        .ghost()
                        .small()
                        .label(if editor.revealed() { "Hide" } else { "Reveal" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            let revealed = matches!(&this.panel, Panel::Editor(e) if e.revealed());
                            if revealed {
                                if let Panel::Editor(e) = &mut this.panel {
                                    e.hide();
                                }
                                this.revealed = None;
                                cx.notify();
                            } else {
                                this.reveal(cx);
                            }
                        })),
                )
            });
        let mode_switch = h_flex()
            .gap(px(8.))
            .child(
                Button::new("vault-mode-hidden")
                    .small()
                    .label("Hidden")
                    .selected(hidden)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Panel::Editor(e) = &mut this.panel {
                            e.request_mode(GrantMode::Hidden);
                        }
                        cx.notify();
                    })),
            )
            .child(
                Button::new("vault-mode-env")
                    .small()
                    .label("Env")
                    .selected(!hidden)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Panel::Editor(e) = &mut this.panel {
                            e.request_mode(GrantMode::Env);
                        }
                        cx.notify();
                    })),
            )
            .child(mode_badge(ModeBadge::of(editor.mode()), look));
        let confirm = editor.pending_env().then(|| {
            card(look)
                .child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .child(eye_mark(look.text))
                        .child(heading(flow::T_ENV_LABEL, look)),
                )
                .child(div().text_color(look.text).child(flow::T_ENV_CONFIRM))
                .child(
                    h_flex()
                        .gap(px(8.))
                        .child(
                            Button::new("vault-use-env")
                                .label(flow::USE_ENV_MODE)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Panel::Editor(e) = &mut this.panel {
                                        e.confirm_env();
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("vault-keep-hidden")
                                .primary()
                                .label(flow::KEEP_HIDDEN)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Panel::Editor(e) = &mut this.panel {
                                        e.keep_hidden();
                                    }
                                    cx.notify();
                                })),
                        ),
                )
        });
        let rules = v_flex()
            .gap(px(10.))
            .child(field(
                "Domains it may be sent to",
                Input::new(&self.domains),
                look,
            ))
            .child(h_flex().gap(px(6.)).children(chips.into_iter().map(|chip| {
                let bad = chip.error.is_some();
                h_flex()
                    .px(px(8.))
                    .py(px(2.))
                    .rounded(px(RADIUS_SM))
                    .border_1()
                    .border_color(if bad { look.error } else { look.divider })
                    .text_size(px(TEXT_SMALL))
                    .text_color(if bad { look.error } else { look.text })
                    .child(chip.text)
            })))
            .children(chip_errors.into_iter().map(|e| problem(e, look)))
            .child(field(
                "Methods (none ticked: any)",
                h_flex()
                    .gap(px(10.))
                    .children(flow::METHODS.iter().enumerate().map(|(i, m)| {
                        let method: &'static str = m;
                        Checkbox::new(("vault-method", i))
                            .label(method)
                            .checked(editor.method_on(method))
                            .on_change(cx.listener(move |this, on: &bool, _, cx| {
                                if let Panel::Editor(e) = &mut this.panel {
                                    e.set_method(method, *on);
                                }
                                cx.notify();
                            }))
                    })),
                look,
            ))
            .child(field("Header", Input::new(&self.header), look));
        let form = v_flex()
            .flex_1()
            .min_w_0()
            .gap(px(10.))
            .child(heading(title, look))
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex_1()
                            .child(field("Name", Input::new(&self.name), look)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(field("Variable", Input::new(&self.env), look)),
                    ),
            )
            .child(field(
                "Project (moving keeps live grants as they are)",
                h_flex()
                    .gap(px(6.))
                    .children(projects.into_iter().enumerate().map(|(i, p)| {
                        let target = p.clone();
                        Button::new(("vault-target", i))
                            .small()
                            .label(p.clone())
                            .selected(editor.target().eq_ignore_ascii_case(&p))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Panel::Editor(e) = &mut this.panel {
                                    e.set_target(&target);
                                }
                                cx.notify();
                            }))
                    })),
                look,
            ))
            .child(field(
                if editor.original().is_some() {
                    "Value (type a new one to replace it)"
                } else {
                    "Value"
                },
                value_row,
                look,
            ))
            .child(field("Mode", mode_switch, look))
            .children(confirm)
            .when(hidden, |s| s.child(rules));
        let help = v_flex()
            .w(px(300.))
            .flex_none()
            .gap(px(10.))
            .child(small(flow::T_HIDDEN_HELP, look))
            .child(small(flow::T_HIDDEN_LIMITS, look))
            .child(small(flow::T_SAME_USER, look));
        v_flex()
            .gap(px(12.))
            .child(
                div()
                    .id("vault-editor-scroll")
                    .max_h(px(480.))
                    .overflow_y_scroll()
                    .child(h_flex().items_start().gap(px(20.)).child(form).child(help)),
            )
            .children(self.error.clone().map(|e| problem(e, look)))
            .child(
                h_flex()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("vault-editor-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show(Panel::Keys, window, cx)
                            })),
                    )
                    .child(
                        Button::new("vault-editor-save")
                            .primary()
                            .label("Save")
                            .disabled(editor.pending_env())
                            .on_click(cx.listener(|this, _, window, cx| this.save_key(window, cx))),
                    ),
            )
            .into_any_element()
    }

    fn import_panel(
        &self,
        review: &ImportReview,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows = review.rows();
        v_flex()
            .gap(px(8.))
            .child(heading(
                format!(
                    "Import into {} (as hidden keys)",
                    self.selected.clone().unwrap_or_default()
                ),
                look,
            ))
            .child(
                v_flex()
                    .id("vault-import-scroll")
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .gap(px(4.))
                    .children(rows.into_iter().enumerate().map(|(i, row)| {
                        let domains = if row.domains.is_empty() {
                            flow::NEEDS_DOMAINS.to_owned()
                        } else {
                            row.domains.join(" · ")
                        };
                        h_flex()
                            .gap(px(12.))
                            .items_center()
                            .child(
                                Checkbox::new(("vault-import-row", i))
                                    .checked(row.selected)
                                    .disabled(!row.valid)
                                    .on_change(cx.listener(move |this, on: &bool, _, cx| {
                                        if let Panel::Import(r) = &mut this.panel {
                                            r.set_selected(i, *on);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                mono(row.env.clone(), look)
                                    .text_color(look.text)
                                    .w(px(220.)),
                            )
                            .child(mono("••••••", look).w(px(70.)))
                            .child(small(domains, look).w(px(220.)))
                            .child(small(row.warnings.join("; "), look).flex_1())
                    })),
            )
            .children(self.error.clone().map(|e| problem(e, look)))
            .child(
                h_flex()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("vault-import-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show(Panel::Keys, window, cx)
                            })),
                    )
                    .child(
                        Button::new("vault-import-ok")
                            .primary()
                            .label(review.button())
                            .disabled(review.selected() == 0)
                            .on_click(cx.listener(|this, _, window, cx| this.import(window, cx))),
                    ),
            )
            .into_any_element()
    }

    fn delete_panel(&self, plan: &DeletePlan, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        card(look)
            .child(heading(
                format!("Delete {} from {}?", plan.name, plan.project),
                look,
            ))
            .child(small(
                "The key leaves the vault. Sessions that hold it keep it until it is revoked or \
                 they end.",
                look,
            ))
            .children(plan.revoke_label().map(|label| {
                Checkbox::new("vault-delete-revoke")
                    .label(label)
                    .checked(plan.revoke)
                    .on_change(cx.listener(|this, on: &bool, _, cx| {
                        if let Panel::Delete(p) = &mut this.panel {
                            p.revoke = *on;
                        }
                        cx.notify();
                    }))
            }))
            .children(self.error.clone().map(|e| problem(e, look)))
            .child(
                h_flex()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("vault-delete-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show(Panel::Keys, window, cx)
                            })),
                    )
                    .child(
                        Button::new("vault-delete-ok")
                            .danger()
                            .label("Delete key")
                            .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
                    ),
            )
            .into_any_element()
    }

    fn add_project_panel(&self, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        card(look)
            .child(heading("Add project", look))
            .child(field("Name", Input::new(&self.project_name), look))
            .child(field(
                "Host",
                h_flex()
                    .gap(px(6.))
                    .children(self.hosts.iter().enumerate().map(|(i, (address, label))| {
                        let pick = address.clone();
                        Button::new(("vault-host", i))
                            .small()
                            .label(label.clone())
                            .selected(self.host.as_deref() == Some(address.as_str()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.host = Some(pick.clone());
                                cx.notify();
                            }))
                    })),
                look,
            ))
            .child(field(
                "Folder (the host normalises it; a worktree's main folder counts too)",
                Input::new(&self.folder),
                look,
            ))
            .children(self.error.clone().map(|e| problem(e, look)))
            .child(
                h_flex()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("vault-project-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show(Panel::Keys, window, cx)
                            })),
                    )
                    .child(
                        Button::new("vault-project-ok")
                            .primary()
                            .label("Add project")
                            .loading(self.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.add_project(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn password_panel(&self, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        card(look)
            .child(heading("Change password", look))
            .child(field("Current password", Input::new(&self.current), look))
            .child(field("New password", Input::new(&self.password), look))
            .child(Input::new(&self.again))
            .children(self.error.clone().map(|e| problem(e, look)))
            .child(
                h_flex()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("vault-password-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show(Panel::Keys, window, cx)
                            })),
                    )
                    .child(
                        Button::new("vault-password-ok")
                            .primary()
                            .label("Change password")
                            .loading(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.change_password(window, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    fn recovery_panel(
        &self,
        sheet: &RecoverySheet,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let step = sheet.step();
        let mut panel = card(look).child(heading("Recovery key", look));
        panel = match step {
            RecoveryStep::Password => panel
                .child(small(
                    "Type your master password again to see the recovery key.",
                    look,
                ))
                .child(Input::new(&self.current)),
            RecoveryStep::ConfirmReplace => panel
                .child(
                    div()
                        .text_color(look.text)
                        .child(flow::REPLACE_RECOVERY_NOTE),
                )
                .child(Input::new(&self.current)),
            RecoveryStep::Shown | RecoveryStep::Replaced => panel
                .child(div().text_color(look.text).child(flow::T_RECOVERY))
                .child(groups_sheet(&sheet.groups(), false, look))
                .child(small(flow::PRINT_NOTE, look))
                .when(step == RecoveryStep::Replaced, |s| {
                    s.child(small(
                        "Older backups still open with the old key: save a new backup copy \
                         (Back up…).",
                        look,
                    ))
                }),
        };
        let error = self
            .error
            .clone()
            .or_else(|| sheet.error().map(str::to_owned));
        panel
            .children(error.map(|e| problem(e, look)))
            .child(
                h_flex()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("vault-recovery-close")
                            .ghost()
                            .label("Close")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.show(Panel::Keys, window, cx)
                            })),
                    )
                    .when(step == RecoveryStep::Shown, |s| {
                        s.child(
                            Button::new("vault-recovery-replace")
                                .ghost()
                                .label("Replace recovery key…")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Panel::Recovery(sheet) = &mut this.panel {
                                        sheet.ask_replace();
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .when(
                        matches!(step, RecoveryStep::Password | RecoveryStep::ConfirmReplace),
                        |s| {
                            s.child(
                                Button::new("vault-recovery-ok")
                                    .primary()
                                    .label(if step == RecoveryStep::Password {
                                        "Show recovery key"
                                    } else {
                                        "Replace recovery key"
                                    })
                                    .loading(self.busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.recovery_step(window, cx);
                                    })),
                            )
                        },
                    ),
            )
            .into_any_element()
    }

    fn help_panel(&self, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let minutes = self.state.read(cx).keeper.idle().as_secs() / 60;
        card(look)
            .child(heading("How keys reach a session", look))
            .child(small(flow::T_HIDDEN_HELP, look))
            .child(small(flow::T_HIDDEN_LIMITS, look))
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .child(eye_mark(look.text))
                    .child(small(
                        "Env mode: the real value is in the session's environment — agent can \
                         read this.",
                        look,
                    )),
            )
            .child(small(flow::T_SAME_USER, look))
            .child(small(flow::T_NO_PROJECT, look))
            .child(small(
                format!(
                    "The vault locks after {minutes} minutes without a vault action \
                     (vault_idle_lock_minutes in desktop.json); keys already given keep working."
                ),
                look,
            ))
            .child(
                h_flex().justify_end().child(
                    Button::new("vault-help-close")
                        .ghost()
                        .label("Close")
                        .on_click(
                            cx.listener(|this, _, window, cx| this.show(Panel::Keys, window, cx)),
                        ),
                ),
            )
            .into_any_element()
    }

    fn footer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap(px(8.))
            .pt(px(4.))
            .child(
                Button::new("vault-change-password")
                    .ghost()
                    .small()
                    .label("Change password…")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.show(Panel::Password, window, cx);
                    })),
            )
            .child(
                Button::new("vault-recovery")
                    .ghost()
                    .small()
                    .label("Recovery key…")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.show(Panel::Recovery(RecoverySheet::new()), window, cx);
                    })),
            )
            .child(
                Button::new("vault-back-up")
                    .ghost()
                    .small()
                    .label("Back up…")
                    .on_click(cx.listener(|this, _, window, cx| this.back_up(window, cx))),
            )
            .child(
                Button::new("vault-lock")
                    .ghost()
                    .small()
                    .label("Lock now")
                    .on_click(cx.listener(|this, _, window, cx| this.lock_now(window, cx))),
            )
            .child(div().flex_1())
            .child(
                Button::new("vault-help")
                    .link()
                    .small()
                    .label("Help")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.show(Panel::Help, window, cx);
                    })),
            )
    }
}

impl Render for ManagerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let unlocked = self.state.read(cx).keeper.is_unlocked();
        if !unlocked && !self.busy {
            self.revealed = None;
            return v_flex()
                .w_full()
                .child(self.locked_panel(&look, cx))
                .into_any_element();
        }
        let body = match &self.panel {
            Panel::Keys => self.keys_panel(&look, cx),
            Panel::Editor(editor) => self.editor_panel(editor, &look, cx),
            Panel::Import(review) => self.import_panel(review, &look, cx),
            Panel::Delete(plan) => self.delete_panel(plan, &look, cx),
            Panel::AddProject => self.add_project_panel(&look, cx),
            Panel::Password => self.password_panel(&look, cx),
            Panel::Recovery(sheet) => self.recovery_panel(sheet, &look, cx),
            Panel::Help => self.help_panel(&look, cx),
        };
        let keys = matches!(self.panel, Panel::Keys);
        v_flex()
            .w_full()
            .gap(px(12.))
            .text_size(px(TEXT_BODY))
            .when(keys, |s| {
                s.child(notes(&self.notes, &look))
                    .children(self.error.clone().map(|e| problem(e, &look)))
            })
            .child(body)
            .child(div().h(px(1.)).bg(look.divider))
            .child(self.footer(cx))
            .into_any_element()
    }
}

// ----- New session in project… ---------------------------------------------------------------

/// Opens `New session in project…` (unlocking first). `suggestions` are recent agent commands.
pub fn open_new_session(
    workspace: WeakEntity<Workspace>,
    state: Entity<VaultState>,
    prompter: Prompter,
    suggestions: Vec<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let gate_state = state.clone();
    with_unlocked(gate_state, window, cx, move |window, cx| {
        let view =
            cx.new(|cx| NewSessionView::new(workspace, state, prompter, suggestions, window, cx));
        window.open_dialog(cx, move |dialog, _, cx| {
            overlay_dialog(dialog, cx)
                .title("New session in project")
                .w(px(640.))
                .child(view.clone())
        });
    });
}

struct NewSessionView {
    workspace: WeakEntity<Workspace>,
    state: Entity<VaultState>,
    prompter: Prompter,
    dialog: NewSession,
    command: Entity<InputState>,
    suggestions: Vec<String>,
    error: Option<String>,
}

impl NewSessionView {
    fn new(
        workspace: WeakEntity<Workspace>,
        state: Entity<VaultState>,
        prompter: Prompter,
        suggestions: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let targets = state
            .read(cx)
            .keeper
            .vault()
            .map(|v| flow::targets(v, |host| !is_connected(host)))
            .unwrap_or_default();
        let mut view = Self {
            workspace,
            state,
            prompter,
            dialog: NewSession::new(targets),
            command: input(window, cx, "default shell", false),
            suggestions,
            error: None,
        };
        view.check_support(window, cx);
        view
    }

    /// Asks the selected target's host whether it holds keys (`vault.resolve`).
    fn check_support(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.dialog.selected().cloned() else {
            return;
        };
        let (host, folder, prompter) = (
            target.host.clone(),
            target.folder.clone(),
            self.prompter.clone(),
        );
        let rx = on_runtime(async move {
            crate::remote::vault_resolve(&host, prompter, &folder)
                .await
                .map_err(|e| e.to_string())
        });
        deliver(rx, window, cx, move |this, result, _, cx| {
            let support = match result {
                Ok(Some(_)) => Support::Keys,
                Ok(None) => Support::TooOld,
                Err(error) => Support::Failed(error),
            };
            this.dialog
                .set_support(&target.host, &target.folder, support);
            cx.notify();
        });
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.dialog.selected().cloned() else {
            self.error = Some(flow::T_NO_PROJECT.into());
            cx.notify();
            return;
        };
        let dialog = &self.dialog;
        let grants = match use_vault(&self.state, cx, |vault| dialog.grants(vault)) {
            Some(Ok(grants)) => grants,
            Some(Err(error)) => {
                self.error = Some(error);
                cx.notify();
                return;
            }
            None => {
                self.error = Some(LOCKED.into());
                cx.notify();
                return;
            }
        };
        let command = flow::command_of(&text_of(&self.command, cx));
        window.close_dialog(cx);
        let Target { host, folder, .. } = target;
        let _ = self.workspace.update(cx, |ws, cx| {
            ws.add_project_session(&host, &folder, command, grants, window, cx);
        });
    }
}

impl Render for NewSessionView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let rows = self
            .state
            .read(cx)
            .keeper
            .vault()
            .map(|v| self.dialog.rows(v))
            .unwrap_or_default();
        let selected = self.dialog.selected_index();
        let too_old = self
            .dialog
            .selected()
            .filter(|_| *self.dialog.support() == Support::TooOld)
            .map(|t| flow::t_too_old(&host_label(&t.host)));
        let targets = v_flex().gap(px(4.)).children(
            self.dialog
                .targets()
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let offline = t.offline.clone();
                    let picked = selected == Some(i);
                    v_flex()
                        .id(("vault-target-row", i))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(RADIUS_SM))
                        .when(picked, |s| s.bg(look.hover))
                        .when(offline.is_none() && !picked, |s| {
                            s.cursor_pointer().hover(|s| s.bg(look.text.opacity(0.04)))
                        })
                        .child(
                            h_flex()
                                .gap(px(8.))
                                .child(
                                    heading(t.project.clone(), &look)
                                        .when(offline.is_some(), |s| s.text_color(look.muted)),
                                )
                                .child(small(
                                    format!("{} · {}", host_label(&t.host), t.folder),
                                    &look,
                                )),
                        )
                        .children(offline.map(|o| small(o, &look)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.dialog.select(i) {
                                this.check_support(window, cx);
                            }
                            cx.notify();
                        }))
                })
                .collect::<Vec<_>>(),
        );
        let keys = v_flex()
            .gap(px(6.))
            .children(rows.into_iter().enumerate().map(|(i, row)| {
                let name = row.name.clone();
                h_flex()
                    .gap(px(10.))
                    .items_center()
                    .child(
                        Checkbox::new(("vault-pick", i))
                            .label(row.name.clone())
                            .checked(row.ticked)
                            .disabled(row.disabled.is_some())
                            .on_change(cx.listener(move |this, on: &bool, _, cx| {
                                let state = this.state.clone();
                                if let Some(vault) = state.read(cx).keeper.vault() {
                                    this.dialog.set_ticked(vault, &name, *on);
                                }
                                cx.notify();
                            })),
                    )
                    .child(mono(row.env.clone(), &look))
                    .child(mode_badge(row.mode, &look))
                    .children(row.disabled.map(|reason| small(reason, &look)))
            }));
        let no_keys = self.dialog.selected().is_some()
            && self
                .state
                .read(cx)
                .keeper
                .vault()
                .and_then(|v| v.project(&self.dialog.selected()?.project))
                .is_some_and(|p| p.items.is_empty());
        v_flex()
            .w_full()
            .gap(px(12.))
            .text_size(px(TEXT_BODY))
            .child(field("Project", targets, &look))
            .when(self.dialog.targets().is_empty(), |s| {
                s.child(small(
                    "No projects yet: add one in Keys… (a folder on a host).",
                    &look,
                ))
            })
            .child(field(
                "Command",
                v_flex().gap(px(6.)).child(Input::new(&self.command)).child(
                    h_flex()
                        .gap(px(6.))
                        .children(self.suggestions.iter().enumerate().map(|(i, s)| {
                            let command = s.clone();
                            Button::new(("vault-command", i))
                                .ghost()
                                .small()
                                .label(s.clone())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    set(&this.command, &command, window, cx);
                                }))
                        })),
                ),
                &look,
            ))
            .child(field(
                "Keys (none ticked: the session gets no keys)",
                keys,
                &look,
            ))
            .children(too_old.map(|t| div().text_color(look.text).child(t)))
            .when(no_keys, |s| {
                s.child(small("This project has no keys yet (Keys…).", &look))
            })
            .children(self.error.clone().map(|e| problem(e, &look)))
            .child(
                h_flex()
                    .gap(px(8.))
                    .justify_end()
                    .child(
                        Button::new("vault-start-cancel")
                            .ghost()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("vault-start")
                            .primary()
                            .label("Start")
                            .disabled(selected.is_none())
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    ),
            )
    }
}

// ----- Session keys on <host>… ---------------------------------------------------------------

/// Opens `Session keys on <host>…`: the host's grants (revoke) and its audit log. `names` are the
/// sidebar names of the host's sessions.
pub fn open_session_keys(
    host: String,
    names: Vec<(u64, String)>,
    prompter: Prompter,
    window: &mut Window,
    cx: &mut App,
) {
    let title: SharedString = format!("Session keys on {}", host_label(&host)).into();
    let view = cx.new(|cx| SessionKeysView::new(host, names, prompter, window, cx));
    window.open_dialog(cx, move |dialog, _, cx| {
        overlay_dialog(dialog, cx)
            .title(title.clone())
            .w(px(920.))
            .child(view.clone())
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum KeysTab {
    Grants,
    Audit,
}

struct SessionKeysView {
    host: String,
    prompter: Prompter,
    names: HashMap<u64, String>,
    tab: KeysTab,
    grants: Option<Result<Vec<GrantRow>, String>>,
    audit: Option<Result<Vec<AuditEntry>, String>>,
    notes: Vec<String>,
}

impl SessionKeysView {
    fn new(
        host: String,
        names: Vec<(u64, String)>,
        prompter: Prompter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            host,
            prompter,
            names: names.into_iter().collect(),
            tab: KeysTab::Grants,
            grants: None,
            audit: None,
            notes: Vec::new(),
        };
        view.load_grants(window, cx);
        view
    }

    fn error_text(&self, error: divider_client::Error) -> String {
        match error {
            divider_client::Error::NoVault => flow::t_too_old(&host_label(&self.host)),
            error => error.to_string(),
        }
    }

    fn load_grants(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (host, prompter) = (self.host.clone(), self.prompter.clone());
        let rx = on_runtime(async move { crate::remote::vault_grants(&host, prompter).await });
        deliver(rx, window, cx, |this, result, _, cx| {
            this.grants = Some(result.map_err(|e| this.error_text(e)));
            cx.notify();
        });
    }

    fn load_audit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (host, prompter) = (self.host.clone(), self.prompter.clone());
        let rx =
            on_runtime(
                async move { crate::remote::vault_audit(&host, prompter, AUDIT_LIMIT).await },
            );
        deliver(rx, window, cx, |this, result, _, cx| {
            this.audit = Some(result.map_err(|e| this.error_text(e)));
            cx.notify();
        });
    }

    fn revoke(
        &mut self,
        session: u64,
        item: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (host, prompter) = (self.host.clone(), self.prompter.clone());
        let rx = on_runtime(async move {
            crate::remote::vault_revoke(&host, prompter, Some(session.to_string()), item).await
        });
        deliver(rx, window, cx, |this, result, window, cx| {
            this.notes = match result {
                Ok(result) => flow::revoke_notes(&result),
                Err(error) => vec![this.error_text(error)],
            };
            this.load_grants(window, cx);
            cx.notify();
        });
    }

    fn grants_table(&self, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let rows = match &self.grants {
            None => return small("Loading…", look).into_any_element(),
            Some(Err(error)) => {
                return div()
                    .text_color(look.text)
                    .child(error.clone())
                    .into_any_element();
            }
            Some(Ok(rows)) => rows,
        };
        let lines = flow::grant_lines(
            rows,
            |id| self.names.get(&id).cloned(),
            crate::ui::sidebar::now_ms(),
        );
        if lines.is_empty() {
            return small("No session on this host holds keys.", look).into_any_element();
        }
        let mut table = v_flex().gap(px(4.));
        let mut current = None;
        for (i, line) in lines.into_iter().enumerate() {
            if current != Some(line.session) {
                current = Some(line.session);
                let session = line.session;
                table = table.child(
                    h_flex()
                        .pt(px(8.))
                        .gap(px(8.))
                        .items_center()
                        .child(heading(line.session_name.clone(), look))
                        .child(div().flex_1())
                        .child(
                            Button::new(("vault-revoke-all", i))
                                .ghost()
                                .small()
                                .label("Revoke all in session")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.revoke(session, None, window, cx);
                                })),
                        ),
                );
            }
            let (session, item) = (line.session, line.item.clone());
            table = table.child(
                h_flex()
                    .px(px(10.))
                    .gap(px(12.))
                    .items_center()
                    .child(
                        div()
                            .w(px(140.))
                            .truncate()
                            .text_color(look.text)
                            .child(line.key),
                    )
                    .child(mono(line.env, look).w(px(180.)).truncate())
                    .child(mode_badge(line.mode, look).w(px(170.)))
                    .child(small(line.source, look).w(px(70.)))
                    .child(small(format!("{} uses", line.uses), look).w(px(70.)))
                    .child(small(format!("last {}", line.last_use), look).flex_1())
                    .child(
                        Button::new(("vault-revoke", i))
                            .ghost()
                            .small()
                            .label("Revoke")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.revoke(session, Some(item.clone()), window, cx);
                            })),
                    ),
            );
        }
        table.into_any_element()
    }

    fn audit_table(&self, look: &Look) -> AnyElement {
        match &self.audit {
            None => small("Loading…", look).into_any_element(),
            Some(Err(error)) => div()
                .text_color(look.text)
                .child(error.clone())
                .into_any_element(),
            Some(Ok(entries)) => {
                let lines = flow::audit_lines(entries, crate::ui::sidebar::now_ms());
                if lines.is_empty() {
                    return small("Nothing recorded yet.", look).into_any_element();
                }
                v_flex()
                    .gap(px(4.))
                    .children(lines.into_iter().map(|line| {
                        h_flex()
                            .gap(px(12.))
                            .child(small(line.when, look).w(px(50.)))
                            .child(div().w(px(130.)).text_color(look.text).child(line.event))
                            .child(small(line.detail, look).flex_1())
                    }))
                    .into_any_element()
            }
        }
    }
}

impl Render for SessionKeysView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let body = match self.tab {
            KeysTab::Grants => self.grants_table(&look, cx),
            KeysTab::Audit => self.audit_table(&look),
        };
        v_flex()
            .w_full()
            .gap(px(12.))
            .text_size(px(TEXT_BODY))
            .child(
                h_flex()
                    .gap(px(6.))
                    .child(
                        Button::new("vault-tab-grants")
                            .small()
                            .label("Grants")
                            .selected(self.tab == KeysTab::Grants)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.tab = KeysTab::Grants;
                                this.load_grants(window, cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("vault-tab-audit")
                            .small()
                            .label("Audit")
                            .selected(self.tab == KeysTab::Audit)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.tab = KeysTab::Audit;
                                this.load_audit(window, cx);
                                cx.notify();
                            })),
                    ),
            )
            .child(notes(&self.notes, &look))
            .child(
                div()
                    .id("vault-session-keys-scroll")
                    .max_h(px(480.))
                    .overflow_y_scroll()
                    .child(body),
            )
    }
}
