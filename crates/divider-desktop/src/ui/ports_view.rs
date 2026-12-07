//! The Ports view (spec 018 contracts/desktop.md "Ports view"): forwarded and listening ports
//! of every watched host, drawn from [`crate::ports`], where the rows and words are decided and
//! tested. Manual changes go through the workspace, which keeps each host's `desktop-ports`.

use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{Sizable as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::ports::{self, HostSection, PortRow};
use crate::roster::RowKey;
use crate::ui::marks::{MARK_SIZE, status_mark};
use crate::ui::theme::{Look, RADIUS_SM, TEXT_BODY, TEXT_LABEL, TEXT_SMALL, overlay_dialog};
use crate::ui::workspace::Workspace;

/// Connection counts and states refresh this often while the view is open.
const TICK: Duration = Duration::from_secs(1);

/// Opens the Ports view; `filter` pre-fills the filter (a pane's `+n`: its session name).
pub fn open(
    workspace: Entity<Workspace>,
    filter: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| PortsView::new(workspace, filter, window, cx));
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            let focus = view.read(cx).filter.focus_handle(cx);
            focus.focus(window, cx);
        }
        overlay_dialog(dialog, cx)
            .title("Ports")
            .w(px(680.))
            .child(view.clone())
    });
}

pub struct PortsView {
    workspace: Entity<Workspace>,
    filter: Entity<InputState>,
    port: Entity<InputState>,
    /// The footer's host (chosen when more than one host is watched).
    host: Option<String>,
    /// The footer's inline error.
    error: Option<String>,
    /// Hosts whose "Other listeners" are expanded.
    expanded: HashSet<String>,
    /// Index of the selected row among the rows shown.
    selected: usize,
    _tasks: Vec<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl PortsView {
    fn new(
        workspace: Entity<Workspace>,
        filter: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| {
            let mut state =
                InputState::new(window, cx).placeholder("Filter by port, session or process");
            if let Some(text) = filter {
                state.set_value(text, window, cx);
            }
            state
        });
        let port = cx.new(|cx| InputState::new(window, cx).placeholder("3000 or 3000:9000"));
        let subscriptions = vec![
            cx.observe(&workspace, |_, _, cx| cx.notify()),
            cx.subscribe_in(&filter, window, |this, _, event: &InputEvent, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.selected = 0;
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &port,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.forward_typed(window, cx),
                    InputEvent::Change if this.error.take().is_some() => cx.notify(),
                    _ => {}
                },
            ),
        ];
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
            filter,
            port,
            host: None,
            error: None,
            expanded: HashSet::new(),
            selected: 0,
            _tasks: vec![tick],
            _subscriptions: subscriptions,
        }
    }

    fn sections(&self, cx: &App) -> Vec<HostSection> {
        let ws = self.workspace.read(cx);
        let hosts = ws.host_ports(cx);
        let roster = &ws.roster_state(cx).roster;
        let name = |host: &str, id: u64| {
            roster
                .get(&RowKey::Session {
                    host: host.to_owned(),
                    id,
                })
                .map(crate::roster::Row::display_name)
        };
        ports::sections(&hosts, &name, &self.filter.read(cx).value())
    }

    /// The rows shown, in order (expanded other listeners included).
    fn shown<'a>(&self, sections: &'a [HostSection]) -> Vec<&'a PortRow> {
        sections
            .iter()
            .flat_map(|s| {
                let other: &[PortRow] = if self.expanded.contains(&s.host) {
                    &s.other
                } else {
                    &[]
                };
                s.rows.iter().chain(other)
            })
            .collect()
    }

    fn footer_host(&self, sections: &[HostSection]) -> Option<String> {
        self.host
            .clone()
            .filter(|h| sections.iter().any(|s| &s.host == h))
            .or_else(|| sections.first().map(|s| s.host.clone()))
    }

    /// "Forward" in the footer: `3000` or `3000:9000` on the chosen host; errors inline.
    fn forward_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let sections = self.sections(cx);
        let Some(host) = self.footer_host(&sections) else {
            return;
        };
        let (remote, local) = match ports::parse_forward(&self.port.read(cx).value()) {
            Ok(parsed) => parsed,
            Err(text) => {
                self.error = Some(text.to_owned());
                cx.notify();
                return;
            }
        };
        let Some(task) = self
            .workspace
            .read(cx)
            .forward_task(&host, remote, local, cx)
        else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |view, window, cx| {
                match result {
                    Ok(Ok(_)) => {
                        view.error = None;
                        view.port.update(cx, |p, cx| p.set_value("", window, cx));
                    }
                    Ok(Err(e)) => view.error = Some(ports::error_text(&e)),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn act(&self, row: &PortRow, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let (host, port, url) = (row.host.clone(), row.port, row.url.clone());
        self.workspace.update(cx, |ws, cx| match action {
            Action::Open => {
                if let Some(url) = url {
                    cx.open_url(&url);
                }
            }
            Action::Copy => {
                if let Some(url) = url {
                    ws.copy_port_url(&url, window, cx);
                }
            }
            Action::Stop => ws.stop_port(&host, port, window, cx),
            Action::Forward => ws.forward_port(&host, port, window, cx),
        });
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = &event.keystroke;
        let ctrl = keys.modifiers.control || keys.modifiers.platform;
        let sections = self.sections(cx);
        let rows = self.shown(&sections);
        let row = rows.get(self.selected).copied();
        match keys.key.as_str() {
            "up" => self.selected = self.selected.saturating_sub(1),
            "down" => self.selected = (self.selected + 1).min(rows.len().saturating_sub(1)),
            "enter" => {
                let Some(row) = row else { return };
                let action = if row.url.is_some() {
                    Action::Open
                } else if row.can_forward {
                    Action::Forward
                } else {
                    return;
                };
                self.act(row, action, window, cx);
            }
            "c" if ctrl => {
                let Some(row) = row.filter(|r| r.url.is_some()) else {
                    return;
                };
                self.act(row, Action::Copy, window, cx);
            }
            // Delete edits the filter while it has text.
            "delete" if self.filter.read(cx).value().is_empty() => {
                let Some(row) = row.filter(|r| r.can_stop) else {
                    return;
                };
                self.act(row, Action::Stop, window, cx);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn row(&self, index: usize, row: &PortRow, look: &Look, cx: &mut Context<Self>) -> AnyElement {
        let selected = index == self.selected;
        let id =
            |part: &str| ElementId::Name(format!("port-{part}-{}-{}", row.host, row.port).into());
        let mark = row.session.and_then(|id| {
            self.workspace
                .read(cx)
                .roster_state(cx)
                .roster
                .get(&RowKey::Session {
                    host: row.host.clone(),
                    id,
                })
                .map(crate::roster::Row::mark)
        });
        let mut second: Vec<String> = Vec::new();
        second.extend(row.name.clone());
        second.extend(row.process.clone());
        second.push(row.state.clone());
        if row.manual {
            second.push("manual".into());
        }
        let button = |action: Action, icon: gpui_kit::assets::IconName, label: &'static str| {
            let row = row.clone();
            Button::new(id(label))
                .ghost()
                .small()
                .icon(icon)
                .tooltip(label)
                .accessibility_label(label)
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.act(&row, action, window, cx);
                }))
        };
        use gpui_kit::assets::IconName as I;
        let mut actions = Vec::new();
        if row.url.is_some() {
            actions.push(button(Action::Open, I::ExternalLink, "Open in browser"));
            actions.push(button(Action::Copy, I::Copy, "Copy URL"));
        }
        if row.can_stop {
            actions.push(button(Action::Stop, I::CircleStop, "Stop forwarding"));
        }
        if row.can_forward {
            actions.push(button(Action::Forward, I::Forward, "Forward"));
        }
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
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .child(
                                div()
                                    .text_size(px(TEXT_BODY))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(look.text)
                                    .child(row.address.clone()),
                            )
                            .when_some(row.mapped.clone(), |s, m| {
                                s.child(
                                    div()
                                        .text_size(px(TEXT_BODY))
                                        .text_color(look.muted)
                                        .child(m),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .min_w_0()
                            .gap(px(6.))
                            .items_center()
                            .text_size(px(TEXT_SMALL))
                            .text_color(look.muted)
                            .when_some(mark, |s, m| s.child(status_mark(m, look, 0.)))
                            .when(mark.is_none(), |s| {
                                s.child(div().size(px(MARK_SIZE)).flex_none())
                            })
                            .child(div().min_w_0().truncate().child(second.join(" · "))),
                    ),
            )
            .children(actions)
            .into_any_element()
    }
}

#[derive(Clone, Copy)]
enum Action {
    Open,
    Copy,
    Stop,
    Forward,
}

impl Render for PortsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let sections = self.sections(cx);
        let count = self.shown(&sections).len();
        self.selected = self.selected.min(count.saturating_sub(1));
        let muted = |text: String| {
            div()
                .px(px(12.))
                .py(px(6.))
                .text_size(px(TEXT_SMALL))
                .text_color(look.muted)
                .child(text)
                .into_any_element()
        };
        let mut index = 0;
        let mut list = Vec::new();
        for section in &sections {
            list.push(
                div()
                    .px(px(12.))
                    .pt(px(10.))
                    .pb(px(4.))
                    .text_size(px(TEXT_LABEL))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(look.muted)
                    .child(section.label.to_uppercase())
                    .into_any_element(),
            );
            if let Some(problem) = &section.problem {
                list.push(muted(problem.clone()));
            }
            for row in &section.rows {
                list.push(self.row(index, row, &look, cx));
                index += 1;
            }
            if section.rows.is_empty() && section.problem.is_none() {
                list.push(muted("No forwarded ports".into()));
            }
            if !section.other.is_empty() {
                let open = self.expanded.contains(&section.host);
                let host = section.host.clone();
                list.push(
                    h_flex()
                        .id(ElementId::Name(format!("ports-other-{host}").into()))
                        .px(px(12.))
                        .py(px(6.))
                        .gap(px(6.))
                        .items_center()
                        .cursor_pointer()
                        .text_size(px(TEXT_SMALL))
                        .text_color(look.muted)
                        .child(
                            gpui_kit::component::Icon::new(if open {
                                gpui_kit::assets::IconName::ChevronDown
                            } else {
                                gpui_kit::assets::IconName::ChevronRight
                            })
                            .xsmall(),
                        )
                        .child(format!("Other listeners ({})", section.other.len()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.expanded.remove(&host) {
                                this.expanded.insert(host.clone());
                            }
                            cx.notify();
                        }))
                        .into_any_element(),
                );
                if open {
                    for row in &section.other {
                        list.push(self.row(index, row, &look, cx));
                        index += 1;
                    }
                }
            }
        }
        if sections.is_empty() {
            list.push(muted("No host is connected".into()));
        }
        let footer_host = self.footer_host(&sections);
        let host_select = (sections.len() > 1).then(|| {
            let label = footer_host
                .as_deref()
                .map(crate::remote::host_label)
                .unwrap_or_default();
            let hosts: Vec<(String, String)> = sections
                .iter()
                .map(|s| (s.host.clone(), s.label.clone()))
                .collect();
            let view = cx.entity().downgrade();
            Button::new("ports-host")
                .ghost()
                .label(label)
                .dropdown_menu(move |menu, _, _| {
                    hosts.iter().fold(menu, |menu, (host, label)| {
                        let (view, host) = (view.clone(), host.clone());
                        menu.item(PopupMenuItem::new(label.clone()).on_click(move |_, _, cx| {
                            let _ = view.update(cx, |v, cx| {
                                v.host = Some(host.clone());
                                cx.notify();
                            });
                        }))
                    })
                })
        });
        let auto = ports::auto_forward();
        let workspace = self.workspace.clone();
        let list_height = window.viewport_size().height * 0.5;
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
                            .id("ports-list")
                            .max_h(list_height)
                            .overflow_y_scroll()
                            .children(list),
                    ),
            )
            .child(div().h(px(1.)).bg(look.divider))
            .child(
                div()
                    .text_size(px(TEXT_SMALL))
                    .text_color(look.muted)
                    .child("Forward a port…"),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .items_center()
                    .children(host_select)
                    .child(div().flex_1().child(Input::new(&self.port)))
                    .child(
                        Button::new("ports-forward")
                            .primary()
                            .label("Forward")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.forward_typed(window, cx);
                            })),
                    ),
            )
            .when_some(self.error.clone(), |s, error| {
                s.child(
                    h_flex()
                        .gap(px(6.))
                        .items_center()
                        .text_size(px(TEXT_SMALL))
                        .text_color(look.muted)
                        .child(
                            gpui_kit::component::Icon::new(gpui_kit::assets::IconName::X)
                                .xsmall()
                                .text_color(look.red_light),
                        )
                        .child(error),
                )
            })
            .child(
                Switch::new("ports-auto")
                    .checked(auto)
                    .label("Forward new ports automatically")
                    .on_click(move |on, window, cx| {
                        workspace.update(cx, |ws, cx| ws.set_ports_auto(*on, window, cx));
                    }),
            )
            .child(
                div()
                    .text_size(px(TEXT_SMALL))
                    .text_color(look.muted)
                    .child("↑↓ select · ↵ open · Ctrl C copy URL · Delete stop · Esc close"),
            )
    }
}
