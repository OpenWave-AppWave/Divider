//! The large-file view (spec 016 contracts/desktop.md "Large-file view"):
//! a read-only virtualized list of lines with find, go to line and
//! whole-line selection. The rules are in `crate::editor::large`.

use std::ops::Range;

use gpui_kit::base::{h_flex, v_flex};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Selectable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::editor::large::{self, LineIndex, LineSelection};
use crate::ui::theme::{Look, MONO_FAMILY, MONO_SIZE, TEXT_SMALL};

gpui_kit::actions!(
    divider_large,
    [
        /// Show the find bar.
        LargeFind,
        /// Copy the selected lines.
        LargeCopy,
        LargeUp,
        LargeDown,
        LargeExtendUp,
        LargeExtendDown,
        LargePageUp,
        LargePageDown,
        LargeHome,
        LargeEnd,
    ]
);

pub const CONTEXT: &str = "LargeView";

/// The view's keys (macOS uses Cmd for Ctrl).
pub fn key_bindings() -> Vec<KeyBinding> {
    let ctx = Some(CONTEXT);
    let mac = cfg!(target_os = "macos");
    vec![
        KeyBinding::new(if mac { "cmd-f" } else { "ctrl-f" }, LargeFind, ctx),
        KeyBinding::new(if mac { "cmd-c" } else { "ctrl-c" }, LargeCopy, ctx),
        KeyBinding::new("up", LargeUp, ctx),
        KeyBinding::new("down", LargeDown, ctx),
        KeyBinding::new("shift-up", LargeExtendUp, ctx),
        KeyBinding::new("shift-down", LargeExtendDown, ctx),
        KeyBinding::new("pageup", LargePageUp, ctx),
        KeyBinding::new("pagedown", LargePageDown, ctx),
        KeyBinding::new("home", LargeHome, ctx),
        KeyBinding::new("end", LargeEnd, ctx),
    ]
}

const PAGE: usize = 30;

pub struct LargeView {
    text: String,
    index: LineIndex,
    selection: Option<LineSelection>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    query: Entity<InputState>,
    finding: bool,
    case: bool,
    matches: Vec<Range<usize>>,
    current: Option<usize>,
    find_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for LargeView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl LargeView {
    pub fn new(text: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Find"));
        let subscriptions =
            vec![
                cx.subscribe_in(&query, window, |this, _, ev: &InputEvent, _, cx| match ev {
                    InputEvent::Change => this.search(cx),
                    InputEvent::PressEnter { shift, .. } => this.step(!*shift, cx),
                    _ => {}
                }),
            ];
        let index = LineIndex::new(&text);
        Self {
            text,
            index,
            selection: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            query,
            finding: false,
            case: false,
            matches: Vec::new(),
            current: None,
            find_task: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn lines(&self) -> usize {
        self.index.lines()
    }

    /// The first visible line (kept across reloads).
    fn top(&self) -> usize {
        self.selection.map_or(0, |s| s.head)
    }

    /// New text from disk: the line position stays.
    pub fn set_text(&mut self, text: String, cx: &mut Context<Self>) {
        let line = self.top();
        self.index = LineIndex::new(&text);
        self.text = text;
        self.go_to(line.min(self.lines().saturating_sub(1)), cx);
        self.search(cx);
    }

    /// Selects and shows line `line` (0-based).
    pub fn go_to(&mut self, line: usize, cx: &mut Context<Self>) {
        let line = line.min(self.lines().saturating_sub(1));
        self.selection = Some(LineSelection::at(line));
        self.scroll.scroll_to_item(line, ScrollStrategy::Center);
        cx.notify();
    }

    fn move_by(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        let last = self.lines().saturating_sub(1);
        let head = self.selection.map_or(0, |s| s.head);
        let to = head.saturating_add_signed(delta).min(last);
        self.selection = Some(match (self.selection, extend) {
            (Some(s), true) => s.extend(to),
            _ => LineSelection::at(to),
        });
        self.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.selection {
            cx.write_to_clipboard(ClipboardItem::new_string(s.text(&self.index, &self.text)));
        }
    }

    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finding = true;
        self.query.update(cx, |q, cx| q.focus(window, cx));
        cx.notify();
    }

    /// Counts matches off the UI thread (texts up to 64 MiB).
    fn search(&mut self, cx: &mut Context<Self>) {
        let needle = self.query.read(cx).value().to_string();
        if needle.is_empty() {
            self.matches.clear();
            self.current = None;
            self.find_task = None;
            cx.notify();
            return;
        }
        let (text, case) = (self.text.clone(), self.case);
        let found = cx.background_spawn(async move { large::find_all(&text, &needle, case) });
        self.find_task = Some(cx.spawn(async move |this, cx| {
            let matches = found.await;
            let _ = this.update(cx, |v, cx| {
                v.matches = matches;
                v.current = None;
                v.step(true, cx);
            });
        }));
    }

    /// Enter / Shift+Enter: the next or previous match from the selection.
    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            self.current = None;
            cx.notify();
            return;
        }
        let n = self.matches.len();
        let next = match self.current {
            Some(i) if forward => (i + 1) % n,
            Some(i) => (i + n - 1) % n,
            None => {
                let from = self.index.start(self.top());
                self.matches
                    .iter()
                    .position(|m| m.start >= from)
                    .unwrap_or(0)
            }
        };
        self.current = Some(next);
        let line = self.index.line_of(self.matches[next].start);
        self.selection = Some(LineSelection::at(line));
        self.scroll.scroll_to_item(line, ScrollStrategy::Center);
        cx.notify();
    }

    fn row(&self, n: usize, look: &Look, digits: usize, cx: &mut Context<Self>) -> AnyElement {
        let line = self.index.line(&self.text, n);
        let start = self.index.start(n);
        let shown = large::shown(line);
        let selected = self.selection.is_some_and(|s| s.contains(n));
        // Matches inside this line, as byte ranges of the shown text.
        let first = self.matches.partition_point(|m| m.start < start);
        let mut segments: Vec<AnyElement> = Vec::new();
        let mut at = 0;
        for m in self.matches[first..]
            .iter()
            .take_while(|m| m.start < start + line.len())
        {
            let (a, b) = (m.start - start, (m.end - start).min(line.len()));
            if a < at || b > shown.len() || !shown.is_char_boundary(a) || !shown.is_char_boundary(b)
            {
                continue;
            }
            segments.push(div().child(shown[at..a].to_owned()).into_any_element());
            segments.push(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .bg(look.text.opacity(0.22))
                    .child(shown[a..b].to_owned())
                    .into_any_element(),
            );
            at = b;
        }
        segments.push(div().child(shown[at..].to_owned()).into_any_element());
        h_flex()
            .id(("large-line", n))
            .h(px(20.))
            .w_full()
            .gap(px(12.))
            .when(selected, |s| s.bg(look.text.opacity(0.10)))
            .child(
                div()
                    .flex_none()
                    .w(px(digits as f32 * 8.5 + 8.))
                    .text_right()
                    .text_color(look.muted)
                    .child((n + 1).to_string()),
            )
            .child(h_flex().whitespace_nowrap().children(segments))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |v, ev: &MouseDownEvent, window, cx| {
                    v.selection = Some(match (v.selection, ev.modifiers.shift) {
                        (Some(s), true) => s.extend(n),
                        _ => LineSelection::at(n),
                    });
                    v.focus.focus(window, cx);
                    cx.notify();
                }),
            )
            .into_any_element()
    }
}

impl Render for LargeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = Look::get(cx).clone();
        let count = self.lines();
        let digits = count.to_string().len();
        let find_bar = self.finding.then(|| {
            let words = if self.query.read(cx).value().is_empty() {
                String::new()
            } else {
                large::count_words(self.matches.len())
            };
            h_flex()
                .h(px(36.))
                .px(px(10.))
                .gap(px(6.))
                .items_center()
                .flex_none()
                .child(div().w(px(260.)).child(Input::new(&self.query).small()))
                .child(
                    Button::new("large-case")
                        .ghost()
                        .xsmall()
                        .label("Aa")
                        .tooltip("Match case")
                        .when(self.case, |b| b.selected(true))
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.case = !v.case;
                            v.search(cx);
                        })),
                )
                .child(
                    Button::new("large-prev")
                        .ghost()
                        .xsmall()
                        .label("Previous")
                        .on_click(cx.listener(|v, _, _, cx| v.step(false, cx))),
                )
                .child(
                    Button::new("large-next")
                        .ghost()
                        .xsmall()
                        .label("Next")
                        .on_click(cx.listener(|v, _, _, cx| v.step(true, cx))),
                )
                .child(
                    div()
                        .text_size(px(TEXT_SMALL))
                        .text_color(look.muted)
                        .child(words),
                )
        });
        let list = uniform_list(
            "large-lines",
            count,
            cx.processor(move |v, range: Range<usize>, _, cx| {
                let look = Look::get(cx).clone();
                range
                    .map(|n| v.row(n, &look, digits, cx))
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.scroll)
        .flex_1()
        .px(px(10.));
        v_flex()
            .size_full()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .font_family(MONO_FAMILY)
            .text_size(px(MONO_SIZE))
            .on_action(cx.listener(|v, _: &LargeFind, window, cx| v.open_find(window, cx)))
            .on_action(cx.listener(|v, _: &LargeCopy, _, cx| v.copy(cx)))
            .on_action(cx.listener(|v, _: &LargeUp, _, cx| v.move_by(-1, false, cx)))
            .on_action(cx.listener(|v, _: &LargeDown, _, cx| v.move_by(1, false, cx)))
            .on_action(cx.listener(|v, _: &LargeExtendUp, _, cx| v.move_by(-1, true, cx)))
            .on_action(cx.listener(|v, _: &LargeExtendDown, _, cx| v.move_by(1, true, cx)))
            .on_action(
                cx.listener(|v, _: &LargePageUp, _, cx| v.move_by(-(PAGE as isize), false, cx)),
            )
            .on_action(
                cx.listener(|v, _: &LargePageDown, _, cx| v.move_by(PAGE as isize, false, cx)),
            )
            .on_action(cx.listener(|v, _: &LargeHome, _, cx| v.go_to(0, cx)))
            .on_action(cx.listener(|v, _: &LargeEnd, _, cx| v.go_to(usize::MAX, cx)))
            .children(find_bar)
            .child(list)
    }
}
