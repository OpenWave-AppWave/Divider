//! The Hosts view and the attach picker (spec 011 contracts/desktop.md), drawn from
//! [`crate::hosts_flow`], where every decision lives and is tested.
//!
//! Opening the Hosts view connects nothing: it reads the host list and `hosts.json`, and
//! resolves SSH targets (`ssh -G`, no connection) in the background.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::command::{Command, CommandGroup, CommandItem, CommandState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{
    Disableable as _, IconName, IndexPath, Selectable as _, Sizable as _, WindowExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use divider_client::{HostEntry, HostKind, SshTarget};

use crate::hosts_flow::{self, HostAction, HostRow, PickerGroup, PickerRow, Preselect, ended_text};
use crate::remote::{HostCommand, host_label};
use crate::roster::{HostState, RowKey, now_ms};
use crate::ui::marks::{MARK_SIZE, host_mark, status_mark, sweep_at};
use crate::ui::sidebar::RosterState;
use crate::ui::theme::{Look, RADIUS_SM, TEXT_BODY, TEXT_LABEL, TEXT_SMALL, overlay_dialog};
use crate::ui::workspace::Workspace;

/// Labels and countdowns refresh this often while an overlay is open.
const TICK: Duration = Duration::from_secs(1);

/// Runs `action` of the row `address` on the workspace.
fn run_action(
    workspace: &WeakEntity<Workspace>,
    action: HostAction,
    address: &str,
    state: &HostState,
    window: &mut Window,
    cx: &mut App,
) {
    match action {
        HostAction::Attach => {
            window.close_dialog(cx);
            let _ = workspace.update(cx, |ws, cx| ws.open_picker(address, None, window, cx));
        }
        HostAction::NewTerminal => {
            window.close_dialog(cx);
            let _ = workspace.update(cx, |ws, cx| ws.add_remote(address, window, cx));
        }
        HostAction::SignIn => {
            let _ = workspace.update(cx, |ws, cx| {
                ws.host_command(address, HostCommand::SignIn, cx)
            });
        }
        HostAction::RetryNow => {
            let _ = workspace.update(cx, |ws, cx| {
                ws.host_command(address, HostCommand::RetryNow, cx)
            });
        }
        HostAction::CopyFix => {
            if let Some(fix) = state.fix() {
                cx.write_to_clipboard(ClipboardItem::new_string(fix.to_owned()));
                window.push_notification(format!("Copied: {fix}"), cx);
            }
        }
        HostAction::Forget => {
            let _ = workspace.update(cx, |ws, cx| ws.forget_host(address, window, cx));
        }
        HostAction::Updates => {
            window.close_dialog(cx);
            let _ = workspace.update(cx, |ws, cx| ws.open_updates(window, cx));
        }
    }
}

/// The state-action buttons of a host that is not connected ("Sign in", "Retry now",
/// "Copy fix"), for the picker and the pane header.
fn state_buttons(
    id: &str,
    workspace: &WeakEntity<Workspace>,
    address: &str,
    state: &HostState,
) -> Vec<Button> {
    let (visible, _) = hosts_flow::actions(state, true);
    visible
        .into_iter()
        .filter(|a| {
            matches!(
                a,
                HostAction::SignIn
                    | HostAction::RetryNow
                    | HostAction::CopyFix
                    | HostAction::Updates
            )
        })
        .map(|action| {
            let fix = state.fix().map(str::to_owned);
            let (workspace, address, state) =
                (workspace.clone(), address.to_owned(), state.clone());
            let button = Button::new(ElementId::Name(format!("{id}-{action:?}").into()))
                .small()
                .label(action.label())
                .on_click(move |_, window, cx| {
                    run_action(&workspace, action, &address, &state, window, cx);
                });
            match (action, fix) {
                (HostAction::CopyFix, Some(fix)) => button.ghost().tooltip(fix),
                (HostAction::SignIn, _) => button.primary(),
                _ => button.ghost(),
            }
        })
        .collect()
}

// ----- Hosts view ----------------------------------------------------------------------------

/// Opens the Hosts view over `workspace`.
pub fn open(
    workspace: WeakEntity<Workspace>,
    roster: Entity<RosterState>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| HostsView::new(workspace, roster, window, cx));
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            let focus = view.read(cx).filter.focus_handle(cx);
            focus.focus(window, cx);
        }
        overlay_dialog(dialog, cx)
            .title("Hosts")
            .w(px(640.))
            .child(view.clone())
    });
}

pub struct HostsView {
    workspace: WeakEntity<Workspace>,
    roster: Entity<RosterState>,
    filter: Entity<InputState>,
    address: Entity<InputState>,
    listed: Vec<HostEntry>,
    targets: HashMap<String, SshTarget>,
    match_exec: bool,
    /// Index of the selected row among the rows shown.
    selected: usize,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl HostsView {
    fn new(
        workspace: WeakEntity<Workspace>,
        roster: Entity<RosterState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter hosts"));
        let address = cx.new(|cx| {
            InputState::new(window, cx).placeholder("ssh host, user@host, wsl:<distro> or local")
        });
        let listed = divider_client::hosts();
        let match_exec = divider_client::ssh_config_uses_match_exec();
        let subscriptions = vec![
            cx.observe(&roster, |_, _, cx| cx.notify()),
            cx.subscribe_in(&filter, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.selected = 0;
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &address,
                window,
                |this, _, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.connect(window, cx);
                    }
                },
            ),
        ];
        let mut tasks = vec![cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })];
        if !match_exec {
            let aliases: Vec<String> = listed
                .iter()
                .filter(|e| e.kind() == HostKind::Ssh)
                .map(|e| e.address.to_string())
                .collect();
            let (found, results) = smol::channel::unbounded();
            for alias in aliases {
                let found = found.clone();
                crate::remote::runtime().spawn(async move {
                    let target = divider_client::resolve(&alias, Path::new("ssh"), &[]).await;
                    if let Some(target) = target {
                        let _ = found.try_send((alias, target));
                    }
                });
            }
            tasks.push(cx.spawn(async move |this, cx| {
                while let Ok((alias, target)) = results.recv().await {
                    let shown = this.update(cx, |view, cx| {
                        view.targets.insert(alias, target);
                        cx.notify();
                    });
                    if shown.is_err() {
                        break;
                    }
                }
            }));
        }
        Self {
            workspace,
            roster,
            filter,
            address,
            listed,
            targets: HashMap::new(),
            match_exec,
            selected: 0,
            _tasks: tasks,
            _subscriptions: subscriptions,
        }
    }

    fn sections(&self, cx: &App) -> Vec<(hosts_flow::Section, Vec<HostRow>)> {
        let filter = self.filter.read(cx).value().to_string();
        let Some(workspace) = self.workspace.upgrade() else {
            return Vec::new();
        };
        hosts_flow::sections(
            &self.listed,
            workspace.read(cx).prefs(cx),
            now_ms(),
            &filter,
        )
    }

    fn selected_row(&self, cx: &App) -> Option<HostRow> {
        self.sections(cx)
            .into_iter()
            .flat_map(|(_, rows)| rows)
            .nth(self.selected)
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let host = self.address.read(cx).value().trim().to_owned();
        if host.is_empty() {
            return;
        }
        window.close_dialog(cx);
        let _ = self
            .workspace
            .update(cx, |ws, cx| ws.add_remote(&host, window, cx));
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        let ctrl = keys.modifiers.control || keys.modifiers.platform;
        let count = self
            .sections(cx)
            .iter()
            .map(|(_, r)| r.len())
            .sum::<usize>();
        match keys.key.as_str() {
            "up" => self.selected = self.selected.saturating_sub(1),
            "down" => self.selected = (self.selected + 1).min(count.saturating_sub(1)),
            "enter" => {
                let Some(row) = self.selected_row(cx) else {
                    return;
                };
                let action = if ctrl {
                    HostAction::NewTerminal
                } else {
                    HostAction::Attach
                };
                let state = self.roster.read(cx).roster.host_state(&row.address);
                run_action(&self.workspace, action, &row.address, &state, window, cx);
            }
            "p" if ctrl => {
                let Some(row) = self.selected_row(cx) else {
                    return;
                };
                let _ = self
                    .workspace
                    .update(cx, |ws, cx| ws.toggle_pin(&row.address, window, cx));
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    #[allow(clippy::too_many_lines)]
    fn row(
        &self,
        index: usize,
        row: &HostRow,
        state: &HostState,
        now: u64,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selected = index == self.selected;
        let id = |part: &str| ElementId::Name(format!("host-{part}-{}", row.address).into());
        let name = if state.name_dimmed() {
            look.name_color(0.0)
        } else {
            look.text
        };
        let suffix = self
            .workspace
            .upgrade()
            .map(|ws| ws.read(cx).build_suffix(&row.address, cx))
            .unwrap_or_default();
        let first = self
            .targets
            .get(&row.address)
            .map_or_else(|| row.kind_text().to_owned(), ToString::to_string)
            + &suffix;
        let label = state.label(now);
        let label_color = if state.label_is_text() {
            look.text
        } else {
            look.muted
        };
        let mark = state.mark().map_or_else(
            || div().size(px(MARK_SIZE)).flex_none().into_any_element(),
            |m| host_mark(m, look, sweep_at(now, look.reduced_motion)),
        );
        let (visible, overflow) = hosts_flow::actions(state, row.listed);
        let workspace = self.workspace.clone();
        let buttons: Vec<AnyElement> = visible
            .into_iter()
            .map(|action| {
                let fix = state.fix().map(str::to_owned);
                let (workspace, address, state) =
                    (workspace.clone(), row.address.clone(), state.clone());
                let mut button = Button::new(id(&format!("{action:?}")))
                    .ghost()
                    .small()
                    .label(action.label())
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        run_action(&workspace, action, &address, &state, window, cx);
                    });
                if let (HostAction::CopyFix, Some(fix)) = (action, fix) {
                    button = button.tooltip(fix);
                }
                button.into_any_element()
            })
            .collect();
        let more = (!overflow.is_empty()).then(|| {
            let (workspace, address, state) =
                (workspace.clone(), row.address.clone(), state.clone());
            Button::new(id("more"))
                .ghost()
                .small()
                .icon(IconName::Ellipsis)
                .tooltip("More actions")
                .dropdown_menu(move |menu, _, _| {
                    overflow.iter().fold(menu, |menu, action| {
                        let (workspace, address, state, action) =
                            (workspace.clone(), address.clone(), state.clone(), *action);
                        menu.item(PopupMenuItem::new(action.label()).on_click(
                            move |_, window, cx| {
                                run_action(&workspace, action, &address, &state, window, cx);
                            },
                        ))
                    })
                })
        });
        let pin = {
            let (workspace, address) = (workspace.clone(), row.address.clone());
            let icon = if row.pinned {
                gpui_kit::assets::IconName::PinOff
            } else {
                gpui_kit::assets::IconName::Pin
            };
            Button::new(id("pin"))
                .ghost()
                .small()
                .icon(icon)
                .selected(row.pinned)
                .tooltip(row.pin_tooltip())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    let _ = workspace.update(cx, |ws, cx| ws.toggle_pin(&address, window, cx));
                })
        };
        h_flex()
            .id(id("row"))
            .h(px(46.))
            .px(px(12.))
            .gap(px(10.))
            .items_center()
            .rounded(px(RADIUS_SM))
            .cursor_pointer()
            .when(selected, |s| s.bg(look.hover))
            .when(!selected, |s| s.hover(|s| s.bg(look.text.opacity(0.04))))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected = index;
                cx.notify();
            }))
            .child(mark)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .text_size(px(TEXT_BODY))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(name)
                            .child(row.label.clone()),
                    )
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap(px(6.))
                            .text_size(px(TEXT_SMALL))
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(px(260.))
                                    .truncate()
                                    .text_color(look.muted)
                                    .child(first),
                            )
                            .when_some(label, |s, label| {
                                s.child(div().text_color(look.muted).child("·")).child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(label_color)
                                        .child(label),
                                )
                            }),
                    ),
            )
            .child(pin)
            .children(buttons)
            .children(more)
            .into_any_element()
    }
}

impl Render for HostsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let now = now_ms();
        let sections = self.sections(cx);
        let count: usize = sections.iter().map(|(_, r)| r.len()).sum();
        self.selected = self.selected.min(count.saturating_sub(1));
        let states: HashMap<String, HostState> = {
            let roster = &self.roster.read(cx).roster;
            sections
                .iter()
                .flat_map(|(_, rows)| rows)
                .map(|r| (r.address.clone(), roster.host_state(&r.address)))
                .collect()
        };
        let mut index = 0;
        let mut list = Vec::new();
        for (section, rows) in &sections {
            list.push(
                div()
                    .px(px(12.))
                    .pt(px(10.))
                    .pb(px(4.))
                    .text_size(px(TEXT_LABEL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(look.muted)
                    .child(section.title().to_uppercase())
                    .into_any_element(),
            );
            for row in rows {
                let state = states.get(&row.address).cloned().unwrap_or_default();
                list.push(self.row(index, row, &state, now, &look, cx));
                index += 1;
            }
        }
        if list.is_empty() {
            list.push(
                div()
                    .px(px(12.))
                    .py(px(10.))
                    .text_size(px(TEXT_SMALL))
                    .text_color(look.muted)
                    .child("No host matches")
                    .into_any_element(),
            );
        }
        v_flex()
            .w_full()
            .gap(px(8.))
            .text_size(px(TEXT_BODY))
            .child(
                v_flex()
                    .capture_key_down(cx.listener(Self::on_key))
                    .gap(px(4.))
                    .child(Input::new(&self.filter))
                    .child(
                        v_flex()
                            .id("hosts-list")
                            .max_h(px(440.))
                            .overflow_y_scroll()
                            .children(list),
                    ),
            )
            .when(self.match_exec, |s| {
                s.child(
                    div()
                        .px(px(12.))
                        .text_size(px(TEXT_SMALL))
                        .text_color(look.muted)
                        .child("Targets not shown: your ssh config uses Match exec"),
                )
            })
            .child(div().h(px(1.)).bg(look.divider))
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .child(div().flex_1().child(Input::new(&self.address)))
                    .child(
                        Button::new("hosts-connect")
                            .primary()
                            .label("Connect")
                            .on_click(cx.listener(|this, _, window, cx| this.connect(window, cx))),
                    ),
            )
            .child(
                div()
                    .text_size(px(TEXT_SMALL))
                    .text_color(look.muted)
                    .child("↑↓ select · ↵ attach · Ctrl ↵ new terminal · Ctrl P pin · Esc close"),
            )
    }
}

// ----- attach picker -------------------------------------------------------------------------

/// Opens the attach picker of `host`; `preselect` is a session the owner opened from a cached
/// row (selected once the host lists it, or "has ended").
pub fn open_picker(
    workspace: WeakEntity<Workspace>,
    roster: Entity<RosterState>,
    host: String,
    preselect: Option<u64>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| PickerView::new(workspace, roster, host, preselect, window, cx));
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            let state = view.read(cx).state.clone();
            state.update(cx, |state, cx| state.focus(window, cx));
        }
        overlay_dialog(dialog, cx)
            .w(px(600.))
            .p_0()
            .close_button(false)
            .child(view.clone())
    });
}

pub struct PickerView {
    workspace: WeakEntity<Workspace>,
    roster: Entity<RosterState>,
    host: String,
    label: String,
    state: Entity<CommandState>,
    preselect: Option<u64>,
    _tick: Task<()>,
    _observe: Subscription,
}

impl PickerView {
    fn new(
        workspace: WeakEntity<Workspace>,
        roster: Entity<RosterState>,
        host: String,
        preselect: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = cx.new(|cx| CommandState::new(window, cx));
        let observe = cx.observe(&roster, |_, _, cx| cx.notify());
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        });
        Self {
            workspace,
            roster,
            label: host_label(&host),
            host,
            state,
            preselect,
            _tick: tick,
            _observe: observe,
        }
    }

    fn header(&self, state: &HostState, now: u64, look: &Look) -> impl IntoElement {
        let label = state.label(now);
        let color = if state.label_is_text() {
            look.text
        } else {
            look.muted
        };
        h_flex()
            .px(px(16.))
            .pt(px(14.))
            .pb(px(6.))
            .gap(px(8.))
            .items_center()
            .children(
                state
                    .mark()
                    .map(|m| host_mark(m, look, sweep_at(now, look.reduced_motion))),
            )
            .child(
                div()
                    .text_size(px(TEXT_BODY))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(look.text)
                    .child(format!("Attach on {}", self.label)),
            )
            .children(label.map(|l| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(TEXT_SMALL))
                    .text_color(color)
                    .child(l)
            }))
    }

    /// Selects the preselected session once listed, or says it ended.
    fn apply_preselect(
        &mut self,
        listed: bool,
        groups: &[(PickerGroup, Vec<PickerRow>)],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.preselect else {
            return;
        };
        match hosts_flow::preselect(listed, groups, id) {
            Preselect::Wait => {}
            Preselect::Select(group, row) => {
                self.preselect = None;
                let state = self.state.clone();
                window.defer(cx, move |window, cx| {
                    state.update(cx, |state, cx| {
                        state.set_selected_index(
                            Some(IndexPath::new(row).section(group)),
                            window,
                            cx,
                        );
                    });
                });
            }
            Preselect::Ended => {
                self.preselect = None;
                let name = self
                    .roster
                    .read(cx)
                    .roster
                    .get(&RowKey::Session {
                        host: self.host.clone(),
                        id,
                    })
                    .map_or_else(|| format!("Session {id}"), |r| r.display_name());
                let text = ended_text(&name, &self.label);
                window.defer(cx, move |window, cx| window.push_notification(text, cx));
            }
        }
    }
}

fn picker_item(item: &PickerRow, look: &Look) -> CommandItem {
    let row = &item.row;
    let (title, second, mark) = (row.title(), item.second_line(), row.mark());
    let opened = item.opened;
    let look = look.clone();
    CommandItem::new()
        .label(title.clone())
        .keywords(item.keywords())
        .child(move |_, _| {
            h_flex()
                .w_full()
                .py(px(4.))
                .gap(px(12.))
                .items_center()
                .child(status_mark(mark, &look, 0.))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(
                            div()
                                .truncate()
                                .text_size(px(TEXT_BODY))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(look.text)
                                .child(title.clone()),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(TEXT_SMALL))
                                .text_color(look.muted)
                                .child(second.clone()),
                        ),
                )
                .children(opened.map(|o| {
                    div()
                        .flex_none()
                        .text_size(px(TEXT_SMALL))
                        .text_color(look.muted)
                        .child(o.label())
                }))
        })
}

impl Render for PickerView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let now = now_ms();
        let open: Vec<RowKey> = self
            .workspace
            .upgrade()
            .map(|ws| ws.read(cx).shown_keys(cx))
            .unwrap_or_default();
        let (state, listed, groups) = {
            let roster = &self.roster.read(cx).roster;
            let rows = roster.rows_on(&self.host);
            (
                roster.host_state(&self.host),
                roster.listed(&self.host),
                hosts_flow::picker_groups(&rows, &open),
            )
        };
        let ready = state.is_connected() && listed;
        if ready {
            self.apply_preselect(true, &groups, window, cx);
        }
        let header = self.header(&state, now, &look);
        if !ready {
            // Connecting: the tracking arc; a problem: its label and actions in place of the list.
            let buttons = state_buttons("picker", &self.workspace, &self.host, &state);
            let waiting = state.problem().is_none();
            return v_flex()
                .w_full()
                .pb(px(14.))
                .child(header)
                .child(
                    h_flex()
                        .px(px(16.))
                        .py(px(12.))
                        .gap(px(8.))
                        .items_center()
                        .text_size(px(TEXT_SMALL))
                        .text_color(look.muted)
                        .when(waiting, |s| {
                            s.child(status_mark(
                                crate::roster::Mark::Arc,
                                &look,
                                sweep_at(now, look.reduced_motion),
                            ))
                            .child("Connecting…")
                        })
                        .children(buttons),
                )
                .into_any_element();
        }
        let keys: Vec<Vec<RowKey>> = groups
            .iter()
            .map(|(_, rows)| rows.iter().map(|r| r.row.key.clone()).collect())
            .collect();
        let detached = hosts_flow::open_all_detached(&groups);
        let mut command = Command::new(&self.state)
            .placeholder(format!("Filter sessions on {}…", self.label))
            .bordered(false)
            .max_h(px(420.));
        for (group, rows) in &groups {
            command = command.group(
                CommandGroup::new()
                    .label(group.title())
                    .items(rows.iter().map(|r| picker_item(r, &look))),
            );
        }
        let workspace = self.workspace.clone();
        let label = self.label.clone();
        let hint = look.muted;
        let footer_workspace = self.workspace.clone();
        v_flex()
            .w_full()
            .child(header)
            .child(
                command
                    .on_confirm(move |path, window, cx| {
                        let Some(key) = keys.get(path.section).and_then(|g| g.get(path.row)) else {
                            return;
                        };
                        window.close_dialog(cx);
                        let key = key.clone();
                        let _ = workspace.update(cx, |ws, cx| ws.open_row(&key, window, cx));
                    })
                    .on_cancel(|window, cx| window.close_dialog(cx))
                    .empty(move |_, _, _| {
                        div()
                            .px(px(16.))
                            .py(px(12.))
                            .text_size(px(TEXT_SMALL))
                            .text_color(hint)
                            .child(format!("No sessions on {label}"))
                    })
                    .footer(move |_, _, _| {
                        let (workspace, detached) = (footer_workspace.clone(), detached.clone());
                        h_flex()
                            .px(px(16.))
                            .py(px(8.))
                            .gap(px(12.))
                            .items_center()
                            .justify_between()
                            .text_size(px(TEXT_SMALL))
                            .text_color(hint)
                            .child("↑↓ select · ↵ open · Esc close")
                            .child(
                                Button::new("picker-open-all")
                                    .ghost()
                                    .small()
                                    .label(format!("Open all detached ({})", detached.len()))
                                    .disabled(detached.is_empty())
                                    .on_click(move |_, window, cx| {
                                        window.close_dialog(cx);
                                        let _ = workspace.update(cx, |ws, cx| {
                                            for key in &detached {
                                                ws.open_row(key, window, cx);
                                            }
                                        });
                                    }),
                            )
                    }),
            )
            .into_any_element()
    }
}
