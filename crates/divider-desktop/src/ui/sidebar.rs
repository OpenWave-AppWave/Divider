//! The sidebar (contract "Sidebar"): jump field, then sessions grouped Needs you / Working /
//! Done / Idle with two-line rows, drawn marks, right-aligned ages and recency dimming.
//!
//! Its own view, so the tracking-arc animation re-renders only the sidebar (≤ 24 frames/s, only
//! while working rows are shown and motion is allowed).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::glass::Surface;
use crate::roster::{Group, Mark, Roster, Row, RowKey};
use crate::ui::marks::{status_mark, sweep_at};
use crate::ui::theme::{Look, RADIUS_SM, TEXT_BODY, TEXT_LABEL, TEXT_SMALL};
use crate::ui::vault::keys_badge;

/// Sidebar card width, px (approved mock).
pub const SIDEBAR_WIDTH: f32 = 300.0;
const FRAME: Duration = Duration::from_millis(42);
const IDLE_TICK: Duration = Duration::from_secs(1);
const AGE_REFRESH_MS: u64 = 30_000;

/// Epoch milliseconds now.
#[must_use]
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// The roster as a shared model: the sidebar, tabs, palette and status line read it.
pub struct RosterState {
    pub roster: Roster,
    /// The row whose pane is shown.
    pub selected: Option<RowKey>,
}

/// What the sidebar asks the workspace to do.
pub enum SidebarEvent {
    Open(RowKey),
    Palette,
}

pub struct Sidebar {
    roster: Entity<RosterState>,
    _timer: Task<()>,
    _observe: Subscription,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Sidebar {
    pub fn new(roster: Entity<RosterState>, cx: &mut Context<Self>) -> Self {
        let observe = cx.observe(&roster, |_, _, cx| cx.notify());
        let timer = cx.spawn(async move |this, cx| {
            let mut last = now_ms();
            loop {
                let Ok(animating) = this.read_with(cx, |s: &Sidebar, cx| s.animating(cx)) else {
                    break;
                };
                cx.background_executor()
                    .timer(if animating { FRAME } else { IDLE_TICK })
                    .await;
                let now = now_ms();
                if animating || now.saturating_sub(last) >= AGE_REFRESH_MS {
                    last = now;
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            }
        });
        Self {
            roster,
            _timer: timer,
            _observe: observe,
        }
    }

    fn animating(&self, cx: &App) -> bool {
        !Look::get(cx).reduced_motion && self.roster.read(cx).roster.counts().working > 0
    }

    fn jump_field(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let hint = crate::keys::PALETTE_HINT;
        h_flex()
            .id("jump")
            .mx(px(12.))
            .mt(px(12.))
            .h(px(32.))
            .px(px(14.))
            .items_center()
            .justify_between()
            .rounded(px(RADIUS_SM))
            .bg(look.fill(Surface::Raised).opacity(0.35))
            .border_1()
            .border_color(look.divider)
            .cursor_pointer()
            .hover(|s| s.border_color(look.text.opacity(0.18)))
            .text_size(px(TEXT_BODY))
            .text_color(look.muted)
            .child("Jump to agent or host…")
            .child(div().text_size(px(TEXT_LABEL)).child(hint))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::Palette)))
    }

    fn header(group: Group, count: usize, look: &Look) -> impl IntoElement {
        let color = if group == Group::NeedsYou {
            look.red_light
        } else {
            look.muted
        };
        h_flex()
            .px(px(16.))
            .pt(px(16.))
            .pb(px(6.))
            .justify_between()
            .text_size(px(TEXT_LABEL))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(color)
            .child(group.title())
            .child(
                div()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(look.muted)
                    .child(count.to_string()),
            )
    }

    fn row(
        row: &Row,
        selected: bool,
        now: u64,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let blocked = row.group() == Group::NeedsYou;
        let sweep = sweep_at(now, look.reduced_motion);
        let name = look.name_color(row.recency(now));
        let second = row.second_line();
        let tooltip: SharedString = format!("{}\n{}", row.title(), second).into();
        let key = row.key.clone();
        let (id, badge_id) = match &row.key {
            RowKey::Session { host, id } => (
                ElementId::Name(format!("row-{host}-{id}").into()),
                ElementId::Name(format!("row-keys-{host}-{id}").into()),
            ),
            RowKey::Pane(id) => (
                ElementId::Name(format!("row-pane-{id}").into()),
                ElementId::Name(format!("row-keys-pane-{id}").into()),
            ),
        };
        let badge = keys_badge(badge_id, &row.keys, look);
        let second_color = if blocked {
            look.text.opacity(0.92)
        } else {
            look.muted
        };
        h_flex()
            .id(id)
            .relative()
            .mx(px(6.))
            .mb(px(4.))
            .h(px(46.))
            .px(px(12.))
            .gap(px(10.))
            .items_center()
            .rounded(px(RADIUS_SM))
            .cursor_pointer()
            .when(selected, |s| s.bg(look.hover))
            .when(!selected, |s| s.hover(|s| s.bg(look.text.opacity(0.04))))
            .when(selected && blocked, |s| {
                s.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px(12.))
                        .w(px(2.))
                        .h(px(22.))
                        .rounded(px(1.))
                        .bg(look.red_light),
                )
            })
            .child(status_mark(row.mark(), look, sweep))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .gap(px(6.))
                            .min_w_0()
                            .text_size(px(TEXT_BODY))
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(name)
                                    .child(row.agent.clone()),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(look.muted)
                                    .child(row.project.clone()),
                            )
                            .children(badge)
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(TEXT_SMALL))
                                    .text_color(look.muted)
                                    .child(row.age(now)),
                            ),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(TEXT_SMALL))
                            .text_color(second_color)
                            .child(second),
                    ),
            )
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::Open(key.clone()))))
    }
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let now = now_ms();
        let state = self.roster.read(cx);
        let selected = state.selected.clone();
        let groups: Vec<(Group, Vec<Row>)> = state
            .roster
            .groups()
            .into_iter()
            .map(|(g, rows)| (g, rows.into_iter().cloned().collect()))
            .collect();
        let mut pinned = Vec::new();
        let mut scrolled = Vec::new();
        for (group, rows) in groups {
            let section = v_flex()
                .child(Self::header(group, rows.len(), &look))
                .children(
                    rows.iter()
                        .map(|row| {
                            let is_selected = selected.as_ref() == Some(&row.key);
                            Self::row(row, is_selected, now, &look, cx).into_any_element()
                        })
                        .collect::<Vec<_>>(),
                );
            if group == Group::NeedsYou {
                pinned.push(section);
            } else {
                scrolled.push(section);
            }
        }
        let empty = pinned.is_empty() && scrolled.is_empty();
        look.card(Surface::Sidebar)
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(self.jump_field(&look, cx))
            .children(pinned)
            .child(
                v_flex()
                    .id("sidebar-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pb(px(8.))
                    .children(scrolled)
                    .when(empty, |s| {
                        s.child(
                            div()
                                .px(px(16.))
                                .pt(px(16.))
                                .text_size(px(TEXT_SMALL))
                                .text_color(look.muted)
                                .child("Sessions appear here, grouped by who needs you."),
                        )
                    }),
            )
    }
}

/// The mark a row shows (re-exported for tabs and the palette).
#[must_use]
pub fn mark_of(row: Option<&Row>) -> Mark {
    row.map_or(Mark::Ring, Row::mark)
}
