//! Drawing (contracts/tui.md "Regions"): tab bar, sidebar, panes, hint bar,
//! overlays. Every clickable thing records its rectangle in `App::hits`.
//! Nothing here sets a background colour.

use divider_client::ports::PortInfo;
use divider_client::{
    GrantMode, HostInfo, LinkState, MergedAccount, MergedWindow, SessionInfo, SessionState,
    SessionUsage, usage_fmt,
};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Widget};
use unicode_width::UnicodeWidthStr;

use super::app::{
    App, AttachPicker, Click, Filter, Mode, PromptKind, USAGE_HOST, agent_name, changed,
    display_name,
};
use super::keys::{self, Action, Dir};
use super::layout::PaneId;
use super::pane::PaneState;
use super::theme::{Depth, Mark};

/// The open-eye glyph env mode shows next to its text (contracts/ui.md).
const OPEN_EYE: &str = "◉";

/// A mode as every key row shows it: `hidden`, or the open eye and
/// `env — agent can read this` (never colour alone).
fn mode_label(mode: GrantMode) -> String {
    match mode {
        GrantMode::Hidden => mode.label().to_owned(),
        GrantMode::Env => format!("{OPEN_EYE} {}", mode.label()),
    }
}

/// `s` cut or padded to exactly `w` columns, the last one blank.
fn pad(s: &str, w: usize) -> String {
    let s = fit(s, w.saturating_sub(1));
    let n = w.saturating_sub(s.width());
    format!("{s}{}", " ".repeat(n))
}

/// `text` broken into lines of at most `w` columns at spaces.
fn wrap(text: &str, w: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        if !line.is_empty() && line.width() + 1 + word.width() > w {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// One piece of a row: text, style, and what clicking it does.
struct Seg {
    text: String,
    style: Style,
    click: Option<Click>,
}

fn seg(text: impl Into<String>, style: Style) -> Seg {
    Seg {
        text: text.into(),
        style,
        click: None,
    }
}

fn button(text: impl Into<String>, style: Style, click: Click) -> Seg {
    Seg {
        text: text.into(),
        style,
        click: Some(click),
    }
}

/// `s` cut to `w` columns with an ellipsis.
pub fn fit(s: &str, w: usize) -> String {
    if s.width() <= w {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if used + cw + 1 > w {
            break;
        }
        out.push(c);
        used += cw;
    }
    if w > 0 {
        out.push('…');
    }
    out
}

/// `s` cut from the left to `w` columns (`…` first): paths keep their
/// file name.
pub fn fit_left(s: &str, w: usize) -> String {
    if s.width() <= w {
        return s.to_owned();
    }
    let mut kept: Vec<char> = Vec::new();
    let mut used = 0;
    for c in s.chars().rev() {
        let cw = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if used + cw + 1 > w {
            break;
        }
        kept.push(c);
        used += cw;
    }
    if w == 0 {
        return String::new();
    }
    std::iter::once('…').chain(kept.into_iter().rev()).collect()
}

/// `now`, `5m`, `3h`, `2d`.
pub fn age(now_ms: u64, then_ms: u64) -> String {
    let s = now_ms.saturating_sub(then_ms) / 1000;
    match s {
        0..60 => "now".into(),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

/// The windows a compact usage line shows: the shortest unscoped one and
/// the weekly unscoped one if different (contracts/ui.md).
pub fn shown_windows(a: &MergedAccount) -> Vec<&MergedWindow> {
    let unscoped = || a.windows.iter().filter(|w| w.window.scope.is_none());
    let mut out: Vec<&MergedWindow> = unscoped()
        .min_by_key(|w| w.window.minutes)
        .into_iter()
        .collect();
    if let Some(wk) = unscoped().find(|w| w.window.minutes == 10080)
        && out.first().is_none_or(|f| f.window.minutes != 10080)
    {
        out.push(wk);
    }
    out
}

/// The sidebar footer rows (contracts/ui.md "TUI"): per account
/// `claude 5h 62% ↻1h14m · wk 81%`, as (text, is a number) pieces; then
/// the legend when `legend`. At most 3 accounts; the second window is
/// dropped before anything is cut.
pub fn usage_rows(accounts: &[MergedAccount], legend: bool, w: usize) -> Vec<Vec<(String, bool)>> {
    let short = |a: &MergedAccount| match a.provider.as_str() {
        "anthropic" => "claude".to_owned(),
        "openai" => "codex".to_owned(),
        p => p.to_owned(),
    };
    let mut rows = Vec::new();
    for a in accounts.iter().take(3) {
        let mut name = short(a);
        if accounts.iter().filter(|b| short(b) == name).count() > 1 {
            let plan = a.plan.as_deref().map(divider_client::usage::pretty_plan);
            name = format!("{name} {}", plan.unwrap_or_else(|| a.label.clone()));
        }
        let shown = shown_windows(a);
        let part = |m: &MergedWindow, reset: bool| -> Vec<(String, bool)> {
            let label = usage_fmt::window_label(m.window.minutes, None);
            if m.is_reset {
                return vec![(format!("{label} reset"), false)];
            }
            let mut p = vec![
                (format!("{label} "), false),
                (format!("{}%", m.window.used_pct.round() as u32), true),
            ];
            if reset && let Some(r) = m.window.resets_ms {
                let now = m.window.observed_ms + m.age_ms;
                p.push((format!(" ↻{}", usage_fmt::reset_in(now, r)), false));
            }
            p
        };
        let stale = shown
            .first()
            .filter(|m| m.is_stale)
            .map(|m| (format!(" ({})", usage_fmt::duration(m.age_ms)), false));
        let mut full = vec![(format!("{name} "), false)];
        if let Some(first) = shown.first() {
            full.extend(part(first, true));
        }
        let mut row = full.clone();
        if let Some(second) = shown.get(1) {
            row.push((" · ".into(), false));
            row.extend(part(second, false));
        }
        row.extend(stale.clone());
        if row.iter().map(|(t, _)| t.width()).sum::<usize>() > w {
            row = full;
            row.extend(stale);
        }
        rows.push(row);
    }
    if legend {
        rows.push(vec![("* ≈$ at API price".into(), false)]);
    }
    rows
}

/// ` · 41k ≈$1.20*` for a pane title (`*`: API-price estimate).
pub fn title_usage(u: &SessionUsage) -> String {
    let t = usage_fmt::tokens(u.tokens.total());
    match u.cost_usd {
        Some(c) => format!(
            " · {t} {}{}",
            usage_fmt::dollars(c),
            if usage_fmt::api_price_mark(u) {
                "*"
            } else {
                ""
            }
        ),
        None => format!(" · {t} no price"),
    }
}

/// A rectangle of `w`×`h` centred in `r`.
fn centred(r: Rect, w: u16, h: u16) -> Rect {
    let (w, h) = (w.min(r.width), h.min(r.height));
    Rect {
        x: r.x + (r.width - w) / 2,
        y: r.y + (r.height - h) / 2,
        width: w,
        height: h,
    }
}

impl App {
    pub fn draw(&mut self, f: &mut Frame) {
        let area = f.area();
        // What the pointer was over in the last frame (for on-demand rows).
        let hovered = self.hover.and_then(|(x, y)| {
            self.hits.iter().rev().find_map(|(r, c)| match c {
                Click::Session(id) if super::app::contains(*r, x, y) => Some(*id),
                _ => None,
            })
        });
        self.arrange(area);
        self.hits.clear();
        let buf = f.buffer_mut();
        self.draw_main(buf);
        if let Some(s) = self.geo.sidebar {
            self.draw_sidebar(s, buf, hovered);
        }
        self.draw_tabbar(buf);
        let mut cursor = None;
        match &self.mode {
            Mode::Picker(_) => cursor = self.draw_picker(buf),
            Mode::Attach(_) => cursor = self.draw_attach(buf),
            Mode::Finder(_) => cursor = self.draw_finder(buf),
            Mode::Changes(_) => self.draw_changes(buf),
            Mode::Ports(_) => self.draw_ports(buf),
            Mode::History(_) => cursor = self.draw_history(buf),
            Mode::Viewer(_) => self.draw_viewer(buf),
            Mode::Help => self.draw_help(buf),
            Mode::Keys(_) => self.draw_checklist(buf),
            Mode::Grants(_) => self.draw_grants(buf),
            Mode::TaskPicker(_) => cursor = self.draw_task_picker(buf),
            Mode::Tasks(_) => self.draw_tasks(buf),
            _ => {}
        }
        if let Some(c) = self.draw_hint(buf) {
            cursor = Some(c);
        }
        if cursor.is_none() && matches!(self.mode, Mode::Normal | Mode::Prefix) {
            cursor = self.pane_cursor();
        }
        if let Some(c) = cursor {
            f.set_cursor_position(c);
        }
    }

    fn pane_cursor(&self) -> Option<(u16, u16)> {
        let id = self.focus()?;
        let (_, _, inner) = self.geo.panes.iter().find(|(p, _, _)| *p == id)?;
        let p = self.panes.get(&id)?;
        if p.state != PaneState::Live || p.scrolled() > 0 {
            return None;
        }
        let (x, y) = p.cursor()?;
        Some((inner.x + x, inner.y + y))
    }

    /// Writes segments from `x` on row `y` up to `end`; returns the next x.
    fn segs(&mut self, buf: &mut Buffer, mut x: u16, y: u16, end: u16, segs: Vec<Seg>) -> u16 {
        for s in segs {
            if x >= end {
                break;
            }
            let room = usize::from(end - x);
            let text = fit(&s.text, room);
            let (nx, _) = buf.set_stringn(x, y, &text, room, s.style);
            if let Some(c) = s.click {
                self.hits.push((Rect::new(x, y, nx - x, 1), c));
            }
            x = nx;
        }
        x
    }

    fn mark_of(&self, session: u64) -> Mark {
        self.sessions.get(&session).map_or(Mark::Exited, Mark::of)
    }

    fn draw_tabbar(&mut self, buf: &mut Buffer) {
        let r = self.geo.tabbar;
        if r.height == 0 {
            return;
        }
        let t = self.theme;
        // Right side first: it is never dropped.
        let mut right = Vec::new();
        let count = |m: Mark| self.sessions.values().filter(|s| Mark::of(s) == m).count();
        let (blocked, done) = (count(Mark::Blocked), count(Mark::Done));
        let ports = self.ports.chip_count();
        if ports > 0 {
            let label = if ports == 1 {
                "1 port".to_owned()
            } else {
                format!("{ports} ports")
            };
            right.push(button(label, t.muted(), Click::Action(Action::Ports)));
            right.push(seg("  ", t.text()));
        }
        if blocked > 0 {
            right.push(button(
                format!("◆ {blocked}"),
                t.red_light(),
                Click::Action(Action::Inbox),
            ));
            right.push(seg("  ", t.text()));
        }
        if done > 0 {
            right.push(button(
                format!("✓ {done}"),
                t.mark(Mark::Done),
                Click::Action(Action::Inbox),
            ));
            right.push(seg("  ", t.text()));
        }
        if let Some(tab) = self.layout.tab()
            && self.geo.narrow
        {
            let leaves = tab.root.leaves();
            if leaves.len() > 1 {
                let i = leaves.iter().position(|l| l.id == tab.focus).unwrap_or(0);
                right.push(button(
                    format!("{}/{}", i + 1, leaves.len()),
                    t.strong(),
                    Click::Action(Action::NextPane),
                ));
                right.push(seg("  ", t.text()));
            }
        }
        let (state, style) = match &self.conn {
            None if self.failed.is_some() => ("disconnected".to_owned(), t.error()),
            None => ("connecting…".to_owned(), t.muted()),
            Some(divider_client::ConnectionState::Connected) => ("connected".to_owned(), t.muted()),
            Some(divider_client::ConnectionState::Connecting) => {
                ("connecting…".to_owned(), t.muted())
            }
            Some(divider_client::ConnectionState::Reconnecting {
                attempt, next_in, ..
            }) => (
                format!(
                    "reconnecting ({attempt}) · {}",
                    divider_client::short_duration(next_in.as_millis() as u64)
                ),
                t.error(),
            ),
            Some(divider_client::ConnectionState::SignIn { .. }) => {
                ("sign in needed (^B R)".to_owned(), t.text())
            }
            Some(divider_client::ConnectionState::Disconnected { .. }) => {
                ("disconnected".to_owned(), t.error())
            }
        };
        right.push(seg(state, style));
        right.push(seg(" ", t.text()));
        let right_w: u16 = right.iter().map(|s| s.text.width() as u16).sum();
        let right_x = r.right().saturating_sub(right_w).max(r.x);
        self.segs(buf, right_x, r.y, r.right(), right);

        let mut left = vec![
            button(" ≡ ", t.strong(), Click::Action(Action::Sidebar)),
            seg(format!("{} · ", self.host), t.muted()),
        ];
        if let Some(space) = self.layout.space() {
            left.push(seg(format!("{}  ", space.label()), t.strong()));
            for (i, tab) in space.tabs.iter().enumerate() {
                let leaves = tab.root.leaves();
                let mark = leaves
                    .iter()
                    .map(|l| self.mark_of(l.session))
                    .min()
                    .unwrap_or(Mark::Idle);
                let name = self
                    .sessions
                    .get(&tab.focused().session)
                    .map_or_else(|| "ended".into(), display_name);
                let active = i == space.active;
                let name_style = if active { t.strong() } else { t.muted() };
                left.push(button(
                    format!("{} ", mark.glyph()),
                    t.mark(mark),
                    Click::Tab(i),
                ));
                left.push(button(fit(&name, 20), name_style, Click::Tab(i)));
                left.push(seg("  ", t.text()));
            }
        }
        left.push(button("+", t.strong(), Click::Action(Action::NewTab)));
        let end = right_x.saturating_sub(1);
        self.segs(buf, r.x, r.y, end, left);
    }

    fn draw_sidebar(&mut self, area: Rect, buf: &mut Buffer, hovered: Option<u64>) {
        let t = self.theme;
        if self.geo.narrow {
            Clear.render(area, buf);
        }
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(t.faint())
            .title(Span::styled(" Sessions ", t.muted()));
        let inner = block.inner(area);
        block.render(area, buf);
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let w = usize::from(inner.width);
        let shown = self
            .focus()
            .and_then(|id| self.layout.tab()?.root.leaf(id).map(|l| l.session));
        // (left segments, right text + style, click)
        type Row = (Vec<Seg>, Option<(String, Style)>, Option<Click>);
        let mut rows: Vec<Row> = Vec::new();
        for (si, space) in self.layout.spaces.iter().enumerate() {
            let members: Vec<&SessionInfo> = self
                .sessions
                .values()
                .filter(|s| self.space_of(s) == space.project)
                .collect();
            let roll = members.iter().map(|s| Mark::of(s)).min();
            let head_style = if si == self.layout.active {
                t.strong()
            } else {
                t.muted().add_modifier(Modifier::BOLD)
            };
            rows.push((
                vec![seg(space.label(), head_style)],
                roll.map(|m| (m.glyph().to_owned(), t.mark(m))),
                Some(Click::Space(si)),
            ));
            for (depth, s) in tree(&members) {
                let mark = Mark::of(s);
                let indent = match depth {
                    0 => String::new(),
                    d => format!("{}└ ", "  ".repeat(d - 1)),
                };
                let mut name_style = if mark == Mark::Exited {
                    t.faint()
                } else {
                    t.strong()
                };
                if shown == Some(s.id) {
                    name_style = name_style.add_modifier(Modifier::UNDERLINED);
                }
                let agent = agent_name(s);
                // A helper on another host whose link is down: last known info.
                let unreachable = s.remote.as_ref().is_some_and(|r| !r.reachable);
                let (glyph, glyph_style) = if unreachable {
                    ("◌", t.faint())
                } else {
                    (mark.glyph(), t.mark(mark))
                };
                let mut left = vec![
                    seg(indent, t.muted()),
                    seg(format!("{glyph} "), glyph_style),
                    seg(display_name(s), name_style),
                ];
                if let Some(origin) = &s.origin {
                    left.push(seg(format!(" ← {origin}"), t.muted()));
                }
                if !agent.is_empty() {
                    left.push(seg(format!(" {agent}"), t.muted()));
                }
                if let Some(r) = &s.remote {
                    let at = if unreachable {
                        format!(" @{} unreachable", r.host)
                    } else {
                        format!(" @{}", r.host)
                    };
                    left.push(seg(at, t.muted()));
                }
                if !s.keys.is_empty() {
                    let n = s.keys.len();
                    let badge = match t.depth {
                        Depth::TrueColor => format!(" ⚿{n}"),
                        Depth::Ansi256 => format!(" k:{n}"),
                    };
                    left.push(seg(badge, t.muted()));
                    if s.keys.iter().any(|k| k.mode == GrantMode::Env) {
                        left.push(seg(" env", t.strong()));
                    }
                }
                rows.push((
                    left,
                    Some((age(self.now_ms, changed(s)), t.muted())),
                    Some(Click::Session(s.id)),
                ));
                let on_demand = hovered == Some(s.id) || shown == Some(s.id);
                if mark == Mark::Blocked
                    && on_demand
                    && let Some(msg) = s.status.message.as_deref().filter(|m| !m.is_empty())
                {
                    rows.push((
                        vec![seg(format!("  {}", msg.replace('\n', " ")), t.text())],
                        None,
                        Some(Click::Session(s.id)),
                    ));
                }
                // Spec 020: a task session without a status message shows
                // its issue.
                let message = s.status.message.as_deref().is_some_and(|m| !m.is_empty());
                if let Some(task) = s.task.as_ref().filter(|_| !message) {
                    rows.push((
                        vec![seg(format!("  {} {}", task.key, task.title), t.muted())],
                        None,
                        Some(Click::Session(s.id)),
                    ));
                }
            }
        }
        // The usage footer (spec 014) takes the last rows when there is room.
        let legend = self
            .usage
            .sessions()
            .any(|(_, u)| usage_fmt::api_price_mark(u));
        let footer = usage_rows(&self.usage.accounts(), legend, w);
        let footer_h = if footer.is_empty() {
            0
        } else {
            footer.len() + 1
        };
        let list_h = if footer_h > 0 && usize::from(inner.height) >= footer_h + 3 {
            let top = inner.y + inner.height - footer_h as u16;
            buf.set_stringn(inner.x, top, "─".repeat(w), w, t.faint());
            for (i, row) in footer.into_iter().enumerate() {
                let mut x = inner.x;
                for (text, number) in row {
                    let room = usize::from(inner.right().saturating_sub(x));
                    let text = fit(&text, room);
                    let style = if number { t.text() } else { t.muted() };
                    buf.set_stringn(x, top + 1 + i as u16, &text, room, style);
                    x += text.width() as u16;
                }
            }
            inner.height - footer_h as u16
        } else {
            inner.height
        };
        let max_scroll = rows.len().saturating_sub(usize::from(list_h));
        self.sidebar_scroll = self
            .sidebar_scroll
            .min(u16::try_from(max_scroll).unwrap_or(u16::MAX));
        for (i, (left, right, click)) in rows
            .into_iter()
            .skip(usize::from(self.sidebar_scroll))
            .take(usize::from(list_h))
            .enumerate()
        {
            let y = inner.y + i as u16;
            let mut end = inner.right();
            if let Some((text, style)) = &right {
                let rw = text.width().min(w) as u16;
                end = inner.right() - rw;
                buf.set_stringn(end, y, text, usize::from(rw), *style);
                end = end.saturating_sub(1);
            }
            self.segs(buf, inner.x, y, end.max(inner.x), left);
            if let Some(c) = click {
                self.hits.push((Rect::new(inner.x, y, inner.width, 1), c));
            }
        }
    }

    fn draw_main(&mut self, buf: &mut Buffer) {
        let t = self.theme;
        let main = self.geo.main;
        if self.geo.panes.is_empty() {
            let prefix = self.prefix.label();
            let (title, line) = if !self.is_ready() {
                let what = match &self.failed {
                    Some(e) => format!("cannot connect: {e}"),
                    None => "this can take a moment the first time (installing Divider)".into(),
                };
                (format!("Connecting to {}…", self.host), what)
            } else if self.sessions.is_empty() {
                (
                    "No sessions yet".to_owned(),
                    format!("Press {prefix} c or click + for a shell"),
                )
            } else {
                let space = self.layout.space().map_or_else(String::new, |s| s.label());
                (
                    format!("No open panes in {space}"),
                    format!(
                        "Click a session on the left, {prefix} g to find one, or {prefix} c for a shell"
                    ),
                )
            };
            let r = centred(main, main.width, 2);
            buf.set_stringn(
                r.x + r.width.saturating_sub(title.width() as u16) / 2,
                r.y,
                &title,
                usize::from(r.width),
                t.strong(),
            );
            if r.height > 1 {
                let line = fit(&line, usize::from(r.width));
                buf.set_stringn(
                    r.x + r.width.saturating_sub(line.width() as u16) / 2,
                    r.y + 1,
                    &line,
                    usize::from(r.width),
                    t.muted(),
                );
            }
            return;
        }
        let focus = self.focus();
        let panes = self.geo.panes.clone();
        for (id, outer, inner) in panes {
            let focused = Some(id) == focus;
            let title = self.pane_title(id, outer.width);
            let block = Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(t.faint())
                .title(title);
            block.render(outer, buf);
            if focused {
                for i in 0..outer.width {
                    if let Some(c) = buf.cell_mut((outer.x + i, outer.y))
                        && matches!(c.symbol(), "─" | "╭" | "╮")
                    {
                        c.set_style(t.catch_light(i, outer.width));
                    }
                }
            }
            if let Some(p) = self.panes.get_mut(&id) {
                p.render(inner, buf, &t);
            }
        }
    }

    fn pane_title(&self, id: PaneId, width: u16) -> Line<'static> {
        let t = self.theme;
        let Some(leaf) = self.layout.tab().and_then(|tab| tab.root.leaf(id)) else {
            return Line::default();
        };
        let pane = self.panes.get(&id);
        let mut spans = vec![Span::raw(" ")];
        let (mut usage_at, mut usage) = (None, None);
        match self.sessions.get(&leaf.session) {
            Some(s) => {
                let mark = Mark::of(s);
                spans.push(Span::styled(format!("{} ", mark.glyph()), t.mark(mark)));
                spans.push(Span::styled(display_name(s), t.strong()));
                if let Some(task) = &s.task {
                    spans.push(Span::styled(format!(" · {}", task.key), t.muted()));
                }
                if let Some(origin) = &s.origin {
                    spans.push(Span::styled(format!(" ← {origin}"), t.muted()));
                }
                let agent = agent_name(s);
                if !agent.is_empty() {
                    spans.push(Span::styled(format!(" · {agent}"), t.muted()));
                }
                if !s.record {
                    spans.push(Span::styled(" · not recording", t.muted()));
                }
                if let Some(r) = &s.remote {
                    spans.push(Span::styled(format!(" · on {}", r.host), t.muted()));
                }
                let when = age(self.now_ms, changed(s));
                let phrase = match mark {
                    Mark::Blocked => Some((format!("Waiting for you · {when}"), t.red_light())),
                    Mark::Working => Some((format!("Working · {when}"), t.text())),
                    Mark::Done => Some((format!("Done · {when}"), t.mark(Mark::Done))),
                    Mark::Error => Some((format!("Error · {when}"), t.error())),
                    Mark::Exited if s.state == SessionState::Exited => Some((
                        format!(
                            "exited {}",
                            s.exit_code.map_or("?".into(), |c| c.to_string())
                        ),
                        t.faint(),
                    )),
                    _ => None,
                };
                if let Some((text, style)) = phrase {
                    spans.push(Span::styled(" · ", t.muted()));
                    spans.push(Span::styled(text, style));
                }
                usage_at = Some(spans.len());
                usage = self.usage.session(USAGE_HOST, s.id).map(title_usage);
            }
            None => spans.push(Span::styled("◌ ", t.faint())),
        }
        let state = match pane.map(|p| &p.state) {
            Some(PaneState::Attaching) => Some(("attaching…".to_owned(), t.muted())),
            Some(PaneState::Ended) => Some((
                format!("ended — {} x closes", self.prefix.label()),
                t.faint(),
            )),
            Some(PaneState::Detached) => {
                Some(("detached — click to reattach".to_owned(), t.muted()))
            }
            Some(PaneState::Unreachable) => {
                Some(("host unreachable — click to reattach".to_owned(), t.text()))
            }
            Some(PaneState::Failed(e)) => Some((format!("cannot attach: {e}"), t.error())),
            Some(PaneState::Exited(code))
                if self
                    .sessions
                    .get(&leaf.session)
                    .is_none_or(|s| s.state != SessionState::Exited) =>
            {
                Some((
                    format!("exited {}", code.map_or("?".into(), |c| c.to_string())),
                    t.faint(),
                ))
            }
            _ => None,
        };
        if let Some((text, style)) = state {
            spans.push(Span::styled(" · ", t.muted()));
            spans.push(Span::styled(text, style));
        }
        if matches!(
            &self.conn,
            Some(divider_client::ConnectionState::Reconnecting { .. })
        ) {
            spans.push(Span::styled(" · reconnecting…", t.error()));
        }
        if let Some(n) = pane.map(|p| p.scrolled()).filter(|n| *n > 0) {
            spans.push(Span::styled(format!(" · scrolled ↑{n}"), t.muted()));
        }
        spans.push(Span::raw(" "));
        // The usage suffix goes first when the title is too long.
        if let (Some(at), Some(u)) = (usage_at, usage) {
            let used: usize = spans.iter().map(|s| s.content.width()).sum();
            if used + u.width() + 2 <= usize::from(width) {
                spans.insert(at, Span::styled(u, t.muted()));
            }
        }
        Line::from(spans)
    }

    /// The hint bar, or the prompt line in its place (returns the cursor).
    fn draw_hint(&mut self, buf: &mut Buffer) -> Option<(u16, u16)> {
        let r = self.geo.hint;
        if r.height == 0 || r.y == self.geo.tabbar.y {
            return None;
        }
        let t = self.theme;
        if let Mode::Prompt(p) = &self.mode {
            let shown = if p.secret {
                "•".repeat(p.text.chars().count())
            } else {
                p.text.clone()
            };
            let label = format!(" {}: ", p.label);
            let hint = match p.kind {
                PromptKind::Ssh(_) => "enter answer · esc cancel",
                PromptKind::VaultPassword(_) => "enter unlock · esc cancel",
                PromptKind::TaskVault(_) => "enter unlock · esc cancel",
                _ => "enter ok · esc cancel",
            };
            let segs = vec![seg(label, t.muted()), seg(shown, t.text())];
            let error = p.error.clone();
            let hw = hint.width() as u16 + 1;
            let end = r.right().saturating_sub(hw);
            let x = self.segs(buf, r.x, r.y, end, segs);
            if let Some(e) = error {
                self.segs(buf, x, r.y, end, vec![seg(format!("  {e}"), t.error())]);
            }
            self.segs(
                buf,
                end,
                r.y,
                r.right(),
                vec![button(hint, t.muted(), Click::Cancel)],
            );
            return Some((x.min(end.saturating_sub(1)), r.y));
        }
        let pre = self.prefix.label();
        let item = |key: String, label: &str, click: Option<Click>| (key, label.to_owned(), click);
        let act = |a: Action| Some(Click::Action(a));
        let cancel = Some(Click::Cancel);
        let items: Vec<(String, String, Option<Click>)> = match &self.mode {
            Mode::Normal => vec![
                item(pre.clone(), "prefix", Some(Click::Prefix)),
                item(format!("{pre} v"), "split", act(Action::SplitRight)),
                item(format!("{pre} ←→"), "move", act(Action::Focus(Dir::Right))),
                item(format!("{pre} c"), "new tab", act(Action::NewTab)),
                item(format!("{pre} g"), "goto", act(Action::Goto)),
                item(format!("{pre} i"), "inbox", act(Action::Inbox)),
                item(format!("{pre} f"), "file", act(Action::Find)),
                item(format!("{pre} ["), "scroll", act(Action::Copy)),
                item(format!("{pre} ?"), "keys", act(Action::Help)),
                item(format!("{pre} q"), "quit", act(Action::Quit)),
            ],
            Mode::Prefix => {
                let mut v = vec![item("PREFIX".into(), "", cancel.clone())];
                for a in [
                    Action::SplitRight,
                    Action::SplitDown,
                    Action::Focus(Dir::Left),
                    Action::NewTab,
                    Action::Close,
                    Action::Zoom,
                    Action::Goto,
                    Action::Inbox,
                    Action::Task,
                    Action::Ports,
                    Action::History,
                    Action::Record,
                    Action::Find,
                    Action::Changes,
                    Action::Attach,
                    Action::Sidebar,
                    Action::Copy,
                    Action::Help,
                ] {
                    if let Some(b) = keys::binding(a) {
                        v.push(item(b.key_label.into(), b.hint, act(a)));
                    }
                }
                v.push(item(pre.clone(), "send it", None));
                v.push(item("esc".into(), "cancel", cancel.clone()));
                v.push(item("q".into(), "quit", act(Action::Quit)));
                v
            }
            Mode::Copy => vec![
                item("COPY".into(), "", None),
                item("←↓↑→".into(), "move", None),
                item("v".into(), "select", None),
                item("y".into(), "copy", None),
                item("q".into(), "leave", cancel.clone()),
            ],
            Mode::Picker(_) => vec![
                item("↑↓".into(), "move", None),
                item("enter".into(), "open", None),
                item("tab".into(), "filter", None),
                item("esc".into(), "close", cancel.clone()),
            ],
            Mode::Ports(l) => vec![
                item("↑↓".into(), "move", None),
                item("enter".into(), "open session", None),
                if l.copied_shown(std::time::Instant::now()) {
                    item("y".into(), "copied", None)
                } else {
                    item("y".into(), "copy URL", None)
                },
                item("tab".into(), "other listeners", None),
                item("esc".into(), "close", cancel.clone()),
            ],
            Mode::Changes(_) => vec![
                item("↑↓".into(), "move", None),
                item("enter".into(), "open", None),
                item("r".into(), "refresh", None),
                item("esc".into(), "close", cancel.clone()),
            ],
            Mode::Finder(_) => vec![
                item("↑↓".into(), "move", None),
                item("enter".into(), "open in $EDITOR", None),
                item("esc".into(), "close", cancel.clone()),
            ],
            Mode::History(_) => vec![
                item("↑↓".into(), "move", None),
                item("enter".into(), "open", None),
                item("^R".into(), "resume", None),
                item("tab".into(), "filter", None),
                item("esc".into(), "close", cancel.clone()),
            ],
            Mode::Viewer(v) if v.confirm_forget => vec![item(
                format!("forget everything recorded from {}?", v.source.name),
                "y/N",
                None,
            )],
            Mode::Viewer(_) => vec![
                item("↑↓".into(), "move", None),
                item("y".into(), "copy line", None),
                item("r".into(), "resume", None),
                item("F".into(), "forget", None),
                item("q".into(), "close", cancel.clone()),
            ],
            Mode::Record(r) if r.confirm_forget => vec![item(
                format!("forget everything recorded from {}?", r.name),
                "y/N",
                cancel.clone(),
            )],
            Mode::Record(r) => vec![
                item(format!("history of {}:", r.name), "", None),
                item(
                    "o".into(),
                    if r.record {
                        "recording on/off (now on)"
                    } else {
                        "recording on/off (now off)"
                    },
                    None,
                ),
                item("f".into(), "forget recorded history", None),
                item("esc".into(), "cancel", cancel.clone()),
            ],
            Mode::Attach(_) => vec![
                item("↑↓".into(), "move", None),
                item("enter".into(), "open", None),
                item("⌫".into(), "back", None),
                item("tab".into(), "filter", None),
                item("esc".into(), "close", cancel.clone()),
            ],
            Mode::Keys(_) => vec![
                item("↑↓".into(), "move", None),
                item("space".into(), "tick", None),
                item("enter".into(), "start", None),
                item("esc".into(), "cancel", cancel.clone()),
            ],
            Mode::Grants(g) => vec![
                item("↑↓".into(), "move", None),
                item("r".into(), "revoke", None),
                item("R".into(), "revoke all in session", None),
                item(
                    "a".into(),
                    if g.audit.is_some() { "keys" } else { "audit" },
                    None,
                ),
                item("L".into(), "lock vault", None),
                item("esc".into(), "close", cancel.clone()),
            ],
            Mode::TaskPicker(p) => match p.form.as_deref() {
                Some(f) if f.keys.is_some() => vec![
                    item("↑↓".into(), "move", None),
                    item("space".into(), "tick", None),
                    item("enter".into(), "done", cancel.clone()),
                ],
                Some(f) if f.edit.is_some() => vec![
                    item("enter".into(), "ok", None),
                    item("esc".into(), "cancel", cancel.clone()),
                ],
                Some(_) => vec![
                    item("↑↓".into(), "field", None),
                    item("enter".into(), "edit", None),
                    item("space".into(), "toggle", None),
                    item("e".into(), "edit prompt", None),
                    item("s".into(), "start", None),
                    item("PgUp/PgDn".into(), "scroll", None),
                    item("esc".into(), "back", cancel.clone()),
                ],
                None if p.account.is_none() => vec![
                    item("↑↓".into(), "move", None),
                    item("enter".into(), "choose", None),
                    item("esc".into(), "close", cancel.clone()),
                ],
                None => vec![
                    item("↑↓".into(), "move", None),
                    item("enter".into(), "open", None),
                    item("tab".into(), "mine/search", None),
                    item("esc".into(), "close", cancel.clone()),
                ],
            },
            Mode::Tasks(_) => vec![
                item("↑↓".into(), "move", None),
                item("enter".into(), "open", None),
                item("f".into(), "finish", None),
                item("r".into(), "retry", None),
                item("d".into(), "deliver", None),
                item("w".into(), "write-back", None),
                item("x".into(), "remove", None),
                item("C".into(), "clean up", None),
                item("y".into(), "copy URL", None),
                item("esc".into(), "close", cancel.clone()),
            ],
            Mode::Help => vec![
                item("esc".into(), "close", cancel.clone()),
                item(format!("{pre} q"), "quit", act(Action::Quit)),
            ],
            Mode::Prompt(_) => unreachable!("drawn above"),
        };
        let width = |(k, l, _): &(String, String, Option<Click>)| {
            k.width() + if l.is_empty() { 0 } else { 1 + l.width() }
        };
        let note = self
            .note
            .as_ref()
            .map(|(n, _)| (n.clone(), t.error()))
            .or_else(|| {
                self.paste_hint
                    .as_ref()
                    .map(|(h, _)| (h.clone(), t.muted()))
            });
        let room = usize::from(r.width).saturating_sub(1);
        let (first, last) = (&items[0], &items[items.len() - 1]);
        // Spec 005: the keys hint stays like the way out; other hints go from the right.
        let pinned = |it: &(String, String, Option<Click>)| {
            matches!(it.2, Some(Click::Action(Action::Help)))
        };
        let middle = &items[1..items.len() - 1];
        let mut used = width(first)
            + 3
            + width(last)
            + note.as_ref().map_or(0, |(n, _)| n.width() + 3)
            + middle
                .iter()
                .filter(|it| pinned(it))
                .map(|it| width(it) + 3)
                .sum::<usize>();
        let mut full = note.is_some();
        let mut keep = vec![first.clone()];
        for it in middle {
            if !pinned(it) {
                if full || used + width(it) + 3 > room {
                    full = true;
                    continue;
                }
                used += width(it) + 3;
            }
            keep.push(it.clone());
        }
        // The update notice goes first when the bar is too narrow.
        let update = match (&self.mode, &note, &self.update_notice) {
            (Mode::Normal, None, Some(n)) if used + n.width() <= room => Some(n.clone()),
            _ => None,
        };
        let piece = |text: String, style: Style, click: &Option<Click>| Seg {
            text,
            style,
            click: click.clone(),
        };
        let mut segs = vec![seg(" ", t.text())];
        for (i, (k, l, c)) in keep.iter().enumerate() {
            if i > 0 {
                segs.push(seg("   ", t.text()));
            }
            segs.push(piece(k.clone(), t.strong(), c));
            if !l.is_empty() {
                segs.push(piece(format!(" {l}"), t.muted(), c));
            }
        }
        if let Some((n, style)) = note {
            segs.push(seg("   ", t.text()));
            segs.push(seg(n, style));
        }
        if let Some(n) = update {
            segs.push(seg(n, t.muted()));
        }
        // "quit" (or its mode's way out) is always shown, at the right.
        let (k, l, c) = last.clone();
        let tail_w = width(last) as u16 + 1;
        let end = r.right().saturating_sub(tail_w);
        self.segs(buf, r.x, r.y, end.saturating_sub(1), segs);
        self.segs(
            buf,
            end,
            r.y,
            r.right(),
            vec![
                piece(k, t.strong(), &c),
                piece(format!(" {l}"), t.muted(), &c),
            ],
        );
        None
    }

    /// The picker frame (spec 005): a centred box titled `title` with room
    /// for `lines` list lines; returns its inside.
    fn picker_box(&mut self, buf: &mut Buffer, title: &str, lines: u16) -> Rect {
        let t = self.theme;
        let body = self.geo.body;
        let w = 72.min(body.width.saturating_sub(4)).max(20.min(body.width));
        let h = (lines + 4).clamp(6, body.height.saturating_sub(2).max(3));
        let area = centred(body, w, h);
        Clear.render(area, buf);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(t.faint())
            .title(Span::styled(title.to_owned(), t.strong()));
        let inner = block.inner(area);
        block.render(area, buf);
        inner
    }

    /// The filter chips on the first line of a picker.
    fn filter_chips(&mut self, buf: &mut Buffer, inner: Rect, filter: Filter) {
        let t = self.theme;
        let mut chips = Vec::new();
        for f in Filter::CYCLE {
            let style = if f == filter { t.strong() } else { t.muted() };
            chips.push(button(f.label(), style, Click::Filter(f)));
            chips.push(seg("  ", t.text()));
        }
        self.segs(buf, inner.x, inner.y, inner.right(), chips);
    }

    /// `/ query` on row `y`; returns where the query cursor is.
    fn picker_query(&mut self, buf: &mut Buffer, inner: Rect, y: u16, query: &str) -> u16 {
        let t = self.theme;
        let typed = if query.is_empty() {
            seg("type to filter", t.faint())
        } else {
            seg(query, t.text())
        };
        let qx = self.segs(
            buf,
            inner.x,
            y,
            inner.right(),
            vec![seg("/ ", t.muted()), typed],
        );
        if query.is_empty() { inner.x + 2 } else { qx }
    }

    /// The goto/inbox overlay; returns where the query cursor is.
    fn draw_picker(&mut self, buf: &mut Buffer) -> Option<(u16, u16)> {
        let t = self.theme;
        let Mode::Picker(p) = &self.mode else {
            return None;
        };
        let (filter, query, cursor) = (p.filter, p.query.clone(), p.cursor);
        let rows: Vec<SessionInfo> = self
            .picker_rows(filter, &query)
            .into_iter()
            .cloned()
            .collect();
        let title = if filter == Filter::Inbox {
            " Inbox "
        } else {
            " Goto "
        };
        let inner = self.picker_box(buf, title, rows.len() as u16 * 2);
        if inner.height < 3 {
            return None;
        }
        self.filter_chips(buf, inner, filter);
        let qx = self.picker_query(buf, inner, inner.y + 1, &query);
        let list = Rect {
            y: inner.y + 2,
            height: inner.height - 2,
            ..inner
        };
        if rows.is_empty() {
            buf.set_stringn(
                list.x,
                list.y,
                "nothing here",
                usize::from(list.width),
                t.muted(),
            );
        } else {
            self.session_rows(buf, list, &rows, cursor, |_, id| Click::Session(id));
        }
        Some((qx, inner.y + 1))
    }

    /// The find-file picker (spec 015 contracts/tui.md); returns where the
    /// query cursor is.
    fn draw_finder(&mut self, buf: &mut Buffer) -> Option<(u16, u16)> {
        use super::finder::{footer, short_root};
        let t = self.theme;
        let Mode::Finder(f) = &self.mode else {
            return None;
        };
        let root = f
            .root
            .as_deref()
            .map(|r| short_root(r, f.home.as_deref()))
            .unwrap_or_default();
        let title = if root.is_empty() {
            " Find file ".to_owned()
        } else {
            format!(" Find file · {root} ")
        };
        let (query, cursor, problem) = (f.query.clone(), f.cursor, f.problem.clone());
        let items = f.result.items.clone();
        let foot = footer(&f.result);
        let waiting = f.shown == 0;
        let inner = self.picker_box(buf, &title, items.len().max(1) as u16 + 2);
        if inner.height < 3 {
            return None;
        }
        if let Some(p) = problem {
            buf.set_stringn(
                inner.x,
                inner.y,
                fit(&p, usize::from(inner.width)),
                usize::from(inner.width),
                t.text(),
            );
            return None;
        }
        let qx = self.picker_query(buf, inner, inner.y, &query);
        let list = Rect {
            y: inner.y + 1,
            height: inner.height.saturating_sub(2),
            ..inner
        };
        let start = cursor.saturating_sub(usize::from(list.height).saturating_sub(1));
        for (row, (i, item)) in items.iter().enumerate().skip(start).enumerate() {
            let y = list.y + row as u16;
            if y >= list.bottom() {
                break;
            }
            let selected = i == cursor;
            let base = if selected {
                t.text().add_modifier(Modifier::REVERSED)
            } else {
                t.text()
            };
            let mut segs = vec![seg(if selected { "› " } else { "  " }, t.text())];
            // Matched characters by weight, colour unchanged (DESIGN.md).
            for (ci, ch) in item.rel.chars().enumerate() {
                let style = if item.positions.contains(&(ci as u32)) {
                    base.add_modifier(Modifier::BOLD)
                } else {
                    base
                };
                segs.push(seg(ch.to_string(), style));
            }
            self.segs(buf, list.x, y, list.right(), segs);
        }
        let shown_foot = if waiting { "…".to_owned() } else { foot };
        buf.set_stringn(
            inner.x,
            inner.bottom() - 1,
            fit(&shown_foot, usize::from(inner.width)),
            usize::from(inner.width),
            t.muted(),
        );
        Some((qx, inner.y))
    }

    /// The ports list (spec 018 contracts/tui.md).
    fn draw_ports(&mut self, buf: &mut Buffer) {
        let t = self.theme;
        let Mode::Ports(l) = &self.mode else {
            return;
        };
        let (others, selected) = (l.others, l.selected);
        let host = super::ports::hint_host(&self.host);
        let (own, other): (Vec<PortInfo>, Vec<PortInfo>) = {
            let (a, b) = self.ports.rows(others);
            (
                a.into_iter().cloned().collect(),
                b.into_iter().cloned().collect(),
            )
        };
        let hidden = self.ports.ports.values().any(|p| p.session.is_none());
        let rows: Vec<&PortInfo> = own.iter().chain(&other).collect();
        let cursor = super::ports::PortsList {
            others,
            selected,
            copied: None,
        }
        .cursor(&rows);
        // Rows and the other-listeners line; the box adds a blank line and the hint.
        let lines = (rows.len() + usize::from(hidden)).max(1) as u16;
        let inner = self.picker_box(buf, &format!(" Ports on {host} "), lines);
        if inner.height == 0 {
            return;
        }
        let say = |buf: &mut Buffer, text: &str| {
            buf.set_stringn(inner.x, inner.y, text, usize::from(inner.width), t.muted());
        };
        if self.ports.unsupported {
            return say(buf, "this host's Divider cannot list ports");
        }
        if rows.is_empty() && !hidden {
            return say(buf, "no ports");
        }
        let row = |p: &PortInfo, mark: Option<Mark>, name: String, selected: bool| {
            let mut segs = vec![
                seg(if selected { "›" } else { " " }, t.text()),
                seg(
                    pad(&p.port.to_string(), 7),
                    if selected {
                        t.strong().add_modifier(Modifier::UNDERLINED)
                    } else {
                        t.strong()
                    },
                ),
                match mark {
                    Some(m) => seg(format!("{} ", m.glyph()), t.mark(m)),
                    None => seg("  ", t.text()),
                },
                seg(pad(&fit(&name, 12), 13), t.text()),
                seg(pad(&fit(&super::ports::process(p), 12), 13), t.muted()),
                seg(super::ports::place(p), t.text()),
            ];
            if let Some(note) = super::ports::note(p) {
                segs.push(seg(format!(" · {note}"), t.muted()));
            }
            segs
        };
        let mut lines: Vec<(Vec<Seg>, Option<Click>)> = Vec::new();
        for (i, p) in own.iter().enumerate() {
            let id = p.session.unwrap_or_default();
            let segs = row(
                p,
                Some(self.mark_of(id)),
                self.session_name(id),
                i == cursor,
            );
            lines.push((segs, Some(Click::Session(id))));
        }
        if hidden {
            lines.push((vec![seg(" ── Other listeners (Tab) ──", t.muted())], None));
        }
        for (i, p) in other.iter().enumerate() {
            let segs = row(p, None, String::new(), own.len() + i == cursor);
            lines.push((segs, None));
        }
        let list_h = usize::from(inner.height.saturating_sub(2)).max(1);
        let start = cursor
            .saturating_add(usize::from(cursor >= own.len() && hidden))
            .saturating_sub(list_h - 1);
        for (y, (segs, click)) in (inner.y..).zip(lines.into_iter().skip(start).take(list_h)) {
            self.segs(buf, inner.x, y, inner.right(), segs);
            if let Some(c) = click {
                self.hits.push((Rect::new(inner.x, y, inner.width, 1), c));
            }
        }
        if let Some(p) = rows.get(cursor)
            && inner.height >= 2
        {
            let hint = format!(
                " Forward from your computer: divider forward --host {host} {}",
                p.port
            );
            buf.set_stringn(
                inner.x,
                inner.bottom() - 1,
                fit(&hint, usize::from(inner.width)),
                usize::from(inner.width),
                t.muted(),
            );
        }
    }
    /// The changes overview (spec 017 contracts/tui.md).
    fn draw_changes(&mut self, buf: &mut Buffer) {
        use super::changes::{Row, file_counts, file_name, letter, rows, turn_text};
        let t = self.theme;
        let Mode::Changes(o) = &self.mode else {
            return;
        };
        let all = rows(o);
        let (cursor, problem) = (o.cursor, o.problem.clone());
        let title = match (&o.drill, &o.loaded) {
            (Some((turn, _)), Some(l)) => format!(
                " Turn {turn} · {} ",
                l.turns.as_ref().map_or("", |n| n.name.as_str())
            ),
            (None, Some(l)) => {
                let h = &l.list.head;
                let branch = match (&h.branch, &h.commit, h.unborn) {
                    (_, _, true) => "no commits yet".to_owned(),
                    (Some(b), _, _) => b.clone(),
                    (None, Some(c), _) => format!("detached at {}", &c[..c.len().min(7)]),
                    (None, None, _) => "detached".to_owned(),
                };
                format!(" Changes · {} · {branch} ", l.list.root)
            }
            _ => " Changes ".to_owned(),
        };
        let waiting = o.loaded.is_none() && problem.is_none();
        let inner = self.picker_box(buf, &title, all.len().max(1) as u16);
        if inner.height == 0 {
            return;
        }
        let w = usize::from(inner.width);
        if let Some(p) = problem.or_else(|| waiting.then(|| "…".to_owned())) {
            buf.set_stringn(inner.x, inner.y, fit(&p, w), w, t.text());
            return;
        }
        let now = self.now_ms;
        let start = cursor.saturating_sub(usize::from(inner.height).saturating_sub(1));
        for (row, (i, r)) in all.iter().enumerate().skip(start).enumerate() {
            let y = inner.y + row as u16;
            if y >= inner.bottom() {
                break;
            }
            let selected = i == cursor;
            let rev = |s: Style| {
                if selected {
                    s.add_modifier(Modifier::REVERSED)
                } else {
                    s
                }
            };
            let segs = match r {
                Row::Header(h) => vec![seg(h.clone(), t.strong())],
                Row::Note(n) => vec![seg(fit(n, w), t.muted())],
                Row::File(e) => {
                    let right = file_counts(e);
                    let room = w.saturating_sub(right.width() + 4);
                    let name = fit_left(&file_name(e), room);
                    let pad = w.saturating_sub(2 + name.width() + right.width());
                    vec![
                        seg(format!("{} ", letter(e)), rev(t.muted())),
                        seg(name, rev(t.text())),
                        seg(" ".repeat(pad), rev(t.text())),
                        seg(right, rev(t.muted())),
                    ]
                }
                Row::Turn(turn) => {
                    let (main, extra) = turn_text(turn, now);
                    let mark = if turn.state == divider_client::changes::TurnState::Running {
                        "◔ "
                    } else {
                        "  "
                    };
                    let mut v = vec![seg(mark, t.text()), seg(main, rev(t.text()))];
                    if !extra.is_empty() {
                        v.push(seg(format!("  {extra}"), t.muted()));
                    }
                    v
                }
            };
            self.segs(buf, inner.x, y, inner.right(), segs);
        }
    }

    /// Picker rows of sessions: mark, name, origin, agent, space, age; a
    /// blocked row adds its message. `click` makes row `i` (session `id`)
    /// clickable.
    fn session_rows(
        &mut self,
        buf: &mut Buffer,
        list: Rect,
        rows: &[SessionInfo],
        cursor: usize,
        click: impl Fn(usize, u64) -> Click,
    ) {
        let t = self.theme;
        let cursor = cursor.min(rows.len() - 1);
        // Two lines per blocked row: keep the cursor's row in view.
        let lines = |s: &SessionInfo| if Mark::of(s) == Mark::Blocked { 2 } else { 1 };
        let mut start = 0;
        while rows[start..=cursor].iter().map(lines).sum::<u16>() > list.height {
            start += 1;
        }
        let mut y = list.y;
        for (i, s) in rows.iter().enumerate().skip(start) {
            if y >= list.bottom() {
                break;
            }
            let mark = Mark::of(s);
            let selected = i == cursor;
            let name_style = if selected {
                t.strong().add_modifier(Modifier::UNDERLINED)
            } else {
                t.strong()
            };
            let when = age(self.now_ms, changed(s));
            let ww = when.width() as u16;
            buf.set_stringn(list.right() - ww, y, &when, usize::from(ww), t.muted());
            let mut left = vec![
                seg(if selected { "› " } else { "  " }, t.text()),
                seg(format!("{} ", mark.glyph()), t.mark(mark)),
                seg(display_name(s), name_style),
            ];
            if let Some(origin) = &s.origin {
                left.push(seg(format!(" ← {origin}"), t.muted()));
            }
            let agent = agent_name(s);
            if !agent.is_empty() {
                left.push(seg(format!(" · {agent}"), t.muted()));
            }
            left.push(seg(format!(" · {}", self.space_label(s)), t.muted()));
            self.segs(buf, list.x, y, list.right() - ww - 1, left);
            self.hits
                .push((Rect::new(list.x, y, list.width, 1), click(i, s.id)));
            y += 1;
            if mark == Mark::Blocked && y < list.bottom() {
                let msg = s
                    .status
                    .message
                    .clone()
                    .unwrap_or_else(|| "waiting for you".into());
                buf.set_stringn(
                    list.x + 4,
                    y,
                    fit(
                        &msg.replace('\n', " "),
                        usize::from(list.width.saturating_sub(4)),
                    ),
                    usize::from(list.width.saturating_sub(4)),
                    t.text(),
                );
                self.hits
                    .push((Rect::new(list.x, y, list.width, 1), click(i, s.id)));
                y += 1;
            }
        }
    }

    /// The attach picker (contracts/tui.md "Attach picker"); returns where
    /// the query cursor is.
    fn draw_attach(&mut self, buf: &mut Buffer) -> Option<(u16, u16)> {
        let t = self.theme;
        let Mode::Attach(p) = &self.mode else {
            return None;
        };
        if let Some(step) = &p.on {
            let title = format!(" Attach · {} ", step.label);
            let (filter, query, cursor) = (step.filter, p.query.clone(), p.cursor);
            let rows: Vec<SessionInfo> = self
                .host_session_rows(step, &query)
                .into_iter()
                .cloned()
                .collect();
            let instead = match &step.sessions {
                None if !step.own => Some(("loading…".to_owned(), t.muted())),
                Some(Err(e)) => Some((format!("cannot list sessions: {e}"), t.error())),
                _ if rows.is_empty() => Some(("nothing here".to_owned(), t.muted())),
                _ => None,
            };
            let inner = self.picker_box(buf, &title, rows.len() as u16 * 2);
            if inner.height < 3 {
                return None;
            }
            self.filter_chips(buf, inner, filter);
            let qx = self.picker_query(buf, inner, inner.y + 1, &query);
            let list = Rect {
                y: inner.y + 2,
                height: inner.height - 2,
                ..inner
            };
            match instead {
                Some((text, style)) => {
                    let w = usize::from(list.width);
                    buf.set_stringn(list.x, list.y, fit(&text, w), w, style);
                }
                None => self.session_rows(buf, list, &rows, cursor, |i, _| Click::AttachRow(i)),
            }
            return Some((qx, inner.y + 1));
        }
        let rows: Vec<HostInfo> = p.host_rows().into_iter().cloned().collect();
        let AttachPicker {
            query,
            cursor,
            connecting,
            expanded,
            problem,
            loading,
            ..
        } = p;
        let (query, cursor, connecting, expanded, problem, loading) = (
            query.clone(),
            *cursor,
            connecting.clone(),
            expanded.clone(),
            problem.clone(),
            *loading,
        );
        // The sign-in row that shows its fix (one more line).
        let fix_of = |h: &HostInfo| {
            h.link
                .problem
                .as_ref()
                .filter(|_| h.link.state == LinkState::SignIn)
                .filter(|_| expanded.as_deref() == Some(h.host.as_str()))
                .map(|pr| pr.fix.clone())
        };
        let lines = |h: &HostInfo| 1 + u16::from(fix_of(h).is_some());
        let inner = self.picker_box(buf, " Attach ", rows.iter().map(lines).sum());
        if inner.height < 2 {
            return None;
        }
        let qx = self.picker_query(buf, inner, inner.y, &query);
        let list = Rect {
            y: inner.y + 1,
            height: inner.height - 1,
            ..inner
        };
        let w = usize::from(list.width);
        let instead = match problem {
            Some(text) => Some((text, t.error())),
            None if rows.is_empty() && loading => Some(("loading…".to_owned(), t.muted())),
            None if rows.is_empty() => Some(("nothing here".to_owned(), t.muted())),
            None => None,
        };
        if let Some((text, style)) = instead {
            buf.set_stringn(list.x, list.y, fit(&text, w), w, style);
            return Some((qx, inner.y));
        }
        let label_w = rows
            .iter()
            .map(|h| h.label.width())
            .max()
            .unwrap_or(0)
            .min(20)
            + 2;
        let cursor = cursor.min(rows.len() - 1);
        let mut start = 0;
        while rows[start..=cursor].iter().map(lines).sum::<u16>() > list.height {
            start += 1;
        }
        let mut y = list.y;
        for (i, h) in rows.iter().enumerate().skip(start) {
            if y >= list.bottom() {
                break;
            }
            let selected = i == cursor;
            let (state, text) = if connecting.as_deref() == Some(h.host.as_str()) {
                (LinkState::Connecting, "connecting…".to_owned())
            } else {
                (h.link.state, h.link.text())
            };
            // Shape first, colour second (DESIGN.md TUI); no red-light.
            let mark = match state {
                LinkState::Connecting | LinkState::Reconnecting => Some(Mark::Working),
                LinkState::Offline => Some(Mark::Exited),
                LinkState::SignIn => Some(Mark::Idle),
                LinkState::Error => Some(Mark::Error),
                LinkState::Connected | LinkState::Idle => None,
            };
            let state_style = match state {
                LinkState::Error => t.error(),
                LinkState::Connected | LinkState::Idle => t.muted(),
                _ => t.text(),
            };
            let target = h
                .target
                .as_ref()
                .map_or_else(String::new, |x| x.to_string());
            let tw = target.width().min(w / 3) as u16;
            if tw > 0 {
                let x = list.right() - tw;
                buf.set_stringn(
                    x,
                    y,
                    fit(&target, usize::from(tw)),
                    usize::from(tw),
                    t.muted(),
                );
            }
            let mut name_style = t.strong();
            if selected {
                name_style = name_style.add_modifier(Modifier::UNDERLINED);
            }
            let left = vec![
                seg(if selected { "› " } else { "  " }, t.text()),
                match mark {
                    Some(m) => seg(format!("{} ", m.glyph()), t.mark(m)),
                    None => seg("  ", t.text()),
                },
                seg(pad(&h.label, label_w), name_style),
                seg(text, state_style),
            ];
            let end = if tw > 0 {
                list.right() - tw - 1
            } else {
                list.right()
            };
            self.segs(buf, list.x, y, end, left);
            self.hits
                .push((Rect::new(list.x, y, list.width, 1), Click::AttachRow(i)));
            y += 1;
            if let Some(fix) = fix_of(h)
                && y < list.bottom()
            {
                let line = format!("on {} run: {fix}", self.host);
                let room = usize::from(list.width.saturating_sub(4));
                buf.set_stringn(list.x + 4, y, fit(&line, room), room, t.text());
                self.hits
                    .push((Rect::new(list.x, y, list.width, 1), Click::AttachRow(i)));
                y += 1;
            }
        }
        Some((qx, inner.y))
    }

    fn draw_help(&mut self, buf: &mut Buffer) {
        let t = self.theme;
        let pre = self.prefix.label();
        let mut lines: Vec<(String, String)> =
            vec![(format!("{pre} then"), "one of the keys below".into())];
        for b in keys::BINDINGS.iter().filter(|b| !b.key_label.is_empty()) {
            lines.push((b.key_label.into(), b.help.into()));
        }
        lines.push((format!("{pre} {pre}"), format!("send {pre} to the program")));
        lines.push(("esc".into(), "cancel the prefix".into()));
        lines.push((
            "mouse".into(),
            "click tabs, + and sessions; drag borders to resize".into(),
        ));
        lines.push((
            "".into(),
            "drag in a pane to copy; wheel scrolls its history".into(),
        ));
        lines.push((
            "vault".into(),
            "manage keys with `divider vault` in any tab".into(),
        ));
        // One column, or two side by side when the screen is short and wide.
        let body = self.geo.body;
        let rows = body.height.saturating_sub(2).max(1);
        let columns: u16 = if lines.len() as u16 > rows && body.width >= 110 {
            2
        } else {
            1
        };
        let per = (lines.len() as u16).div_ceil(columns);
        let width = (64 * columns).min(body.width);
        let area = centred(body, width, (per + 2).min(body.height));
        Clear.render(area, buf);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(t.faint())
            .title(Span::styled(" Keys ", t.strong()));
        let inner = block.inner(area);
        block.render(area, buf);
        let col_w = inner.width / columns;
        for (i, (k, h)) in lines.iter().enumerate() {
            let (col, row) = (i as u16 / per, i as u16 % per);
            if row >= inner.height {
                continue;
            }
            let (x, y) = (inner.x + col * col_w, inner.y + row);
            let room = usize::from(col_w.saturating_sub(15));
            buf.set_stringn(x + 1, y, k, 12, t.strong());
            buf.set_stringn(x + 14, y, fit(h, room), room, t.muted());
        }
    }

    /// The `S` checklist: the project's keys, Space ticks, Enter starts.
    fn draw_checklist(&mut self, buf: &mut Buffer) {
        let t = self.theme;
        let Mode::Keys(c) = &self.mode else {
            return;
        };
        let title = format!(" Keys · {} ", c.project);
        let head = format!("  new tab in {}", c.cwd);
        let mut lines: Vec<(Vec<Seg>, Option<Click>)> = Vec::new();
        for (i, r) in c.rows.iter().enumerate() {
            let selected = i == c.cursor;
            let mut name_style = if r.needs_domains {
                t.faint()
            } else {
                t.strong()
            };
            if selected {
                name_style = name_style.add_modifier(Modifier::UNDERLINED);
            }
            let tick = if r.picked { "[x] " } else { "[ ] " };
            let quiet = if r.needs_domains { t.faint() } else { t.text() };
            let (mode, mode_style) = if r.needs_domains {
                ("needs domains".to_owned(), t.faint())
            } else if r.mode == GrantMode::Env {
                (mode_label(r.mode), t.strong())
            } else {
                (mode_label(r.mode), t.muted())
            };
            lines.push((
                vec![
                    seg(if selected { "› " } else { "  " }, t.text()),
                    seg(tick, quiet),
                    seg(r.name.clone(), name_style),
                    seg(format!("  {}  ", r.env), quiet),
                    seg(mode, mode_style),
                ],
                Some(Click::KeyRow(i)),
            ));
        }
        if c.rows.is_empty() {
            lines.push((
                vec![seg(
                    "  no keys in this project — add one with `divider vault add`",
                    t.muted(),
                )],
                None,
            ));
        }
        if c.rows.iter().any(|r| r.needs_domains) {
            lines.push((Vec::new(), None));
            lines.push((
                vec![seg(
                    "  needs domains: give it allowed domains with `divider vault edit`",
                    t.muted(),
                )],
                None,
            ));
        }
        let body = self.geo.body;
        let w = 76.min(body.width.saturating_sub(4)).max(20.min(body.width));
        let h = (lines.len() as u16 + 4).min(body.height);
        let area = centred(body, w, h);
        Clear.render(area, buf);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(t.faint())
            .title(Span::styled(title, t.strong()));
        let inner = block.inner(area);
        block.render(area, buf);
        if inner.height == 0 {
            return;
        }
        self.segs(
            buf,
            inner.x,
            inner.y,
            inner.right(),
            vec![seg(head, t.muted())],
        );
        for (i, (segs, click)) in lines.into_iter().enumerate() {
            let y = inner.y + 2 + i as u16;
            if y >= inner.bottom() {
                break;
            }
            self.segs(buf, inner.x, y, inner.right(), segs);
            if let Some(c) = click {
                self.hits.push((Rect::new(inner.x, y, inner.width, 1), c));
            }
        }
    }

    /// The `V` view: the host's grants (or its audit log) and the last
    /// revoke's notice.
    fn draw_grants(&mut self, buf: &mut Buffer) {
        let t = self.theme;
        let Mode::Grants(g) = &self.mode else {
            return;
        };
        let audit = g.audit.is_some();
        let title = if audit {
            format!(" Audit · {} ", self.host)
        } else {
            format!(" Keys · {} ", self.host)
        };
        let header;
        let mut rows: Vec<Vec<Seg>> = Vec::new();
        let empty;
        match &g.audit {
            Some(entries) => {
                header = format!(
                    "  {}{}{}{}{}detail",
                    pad("when", 6),
                    pad("event", 15),
                    pad("session", 14),
                    pad("key", 16),
                    pad("mode", 8)
                );
                empty = "no audit entries";
                for e in entries {
                    let event = serde_json::to_value(e.event)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_default();
                    let session = e
                        .session
                        .map_or_else(String::new, |id| self.session_name(id));
                    let detail = [
                        e.domain.clone(),
                        e.method.clone(),
                        e.status.map(|s| s.to_string()),
                        e.reason.clone(),
                        e.count.map(|n| format!("{n} key(s)")),
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" ");
                    // Short here; the open eye still marks env mode.
                    let mode = match e.mode {
                        Some(GrantMode::Env) => format!("{OPEN_EYE} env"),
                        Some(GrantMode::Hidden) => "hidden".to_owned(),
                        None => String::new(),
                    };
                    rows.push(vec![
                        seg(pad(&age(self.now_ms, e.t), 6), t.muted()),
                        seg(pad(&event, 15), t.text()),
                        seg(pad(&session, 14), t.text()),
                        seg(pad(e.key.as_deref().unwrap_or(""), 16), t.strong()),
                        seg(pad(&mode, 8), t.text()),
                        seg(detail, t.muted()),
                    ]);
                }
            }
            None => {
                header = format!(
                    "  {}{}{}{}{}last use",
                    pad("session", 14),
                    pad("key", 16),
                    pad("mode", 29),
                    pad("source", 11),
                    pad("uses", 6)
                );
                empty = "no session holds a key on this host";
                for r in &g.rows {
                    let source = serde_json::to_value(r.source)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_default();
                    let last = if r.last_use_ms == 0 {
                        "never".to_owned()
                    } else {
                        age(self.now_ms, r.last_use_ms)
                    };
                    let mode_style = if r.mode == GrantMode::Env {
                        t.strong()
                    } else {
                        t.muted()
                    };
                    rows.push(vec![
                        seg(pad(&self.session_name(r.session), 14), t.text()),
                        seg(pad(&r.name, 16), t.strong()),
                        seg(pad(&mode_label(r.mode), 29), mode_style),
                        seg(pad(&source, 11), t.muted()),
                        seg(pad(&r.uses.to_string(), 6), t.text()),
                        seg(last, t.muted()),
                    ]);
                }
            }
        }
        let (cursor, loading) = (g.cursor, g.loading);
        let body = self.geo.body;
        let w = 100
            .min(body.width.saturating_sub(4))
            .max(20.min(body.width));
        let notice = g
            .notice
            .as_deref()
            .map(|n| wrap(n, usize::from(w.saturating_sub(6))))
            .unwrap_or_default();
        let extra = if notice.is_empty() {
            0
        } else {
            notice.len() as u16 + 1
        };
        let h = (rows.len().max(1) as u16 + 3 + extra).clamp(6, body.height.max(1));
        let area = centred(body, w, h);
        Clear.render(area, buf);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(t.faint())
            .title(Span::styled(title, t.strong()));
        let inner = block.inner(area);
        block.render(area, buf);
        if inner.height < 2 {
            return;
        }
        self.segs(
            buf,
            inner.x,
            inner.y,
            inner.right(),
            vec![seg(header, t.muted())],
        );
        let list_h = inner.height.saturating_sub(1 + extra).max(1);
        let list_y = inner.y + 1;
        if rows.is_empty() {
            let text = if loading { "loading…" } else { empty };
            self.segs(
                buf,
                inner.x,
                list_y,
                inner.right(),
                vec![seg(format!("  {text}"), t.muted())],
            );
        }
        let cursor = cursor.min(rows.len().saturating_sub(1));
        let start = cursor.saturating_sub(usize::from(list_h) - 1);
        for (i, mut segs) in rows.into_iter().enumerate().skip(start) {
            let y = list_y + (i - start) as u16;
            if y >= list_y + list_h {
                break;
            }
            let selected = i == cursor;
            segs.insert(0, seg(if selected { "› " } else { "  " }, t.text()));
            self.segs(buf, inner.x, y, inner.right(), segs);
            self.hits
                .push((Rect::new(inner.x, y, inner.width, 1), Click::GrantRow(i)));
        }
        let room = usize::from(inner.width.saturating_sub(2));
        for (y, line) in (list_y + list_h + 1..inner.bottom()).zip(notice) {
            buf.set_stringn(inner.x + 2, y, &line, room, t.text());
        }
    }

    /// A session's shown name, or `#id` when it is not listed.
    fn session_name(&self, id: u64) -> String {
        self.sessions
            .get(&id)
            .map_or_else(|| format!("#{id}"), display_name)
    }
}

/// Sessions with each helper right under its parent: (depth, session).
/// Roots: needs you first, then most recent.
impl App {
    /// History search (spec 019 contracts/tui.md "List"); returns where the
    /// query cursor is.
    fn draw_history(&mut self, buf: &mut Buffer) -> Option<(u16, u16)> {
        use super::history::Row;
        let t = self.theme;
        let Mode::History(v) = &self.mode else {
            return None;
        };
        let rows = v.rows.clone();
        let (query, cursor, kind) = (v.query.clone(), v.cursor, v.kind_label());
        let problem = v.problem.clone();
        let status = v.status();
        let short = v.query.trim().chars().count() < 3;
        let lines = (rows.len() as u16 + 3).max(4);
        let title = format!(" History · {} ", self.host);
        let inner = self.picker_box(buf, &title, lines);
        if inner.height < 3 {
            return None;
        }
        let w = usize::from(inner.width);
        let tab = format!("Tab: {kind}");
        buf.set_stringn(
            inner.right().saturating_sub(tab.width() as u16),
            inner.y,
            &tab,
            w,
            t.muted(),
        );
        let q = format!("/ {query}");
        buf.set_stringn(inner.x, inner.y, fit(&q, w), w, t.text());
        let qx = inner.x + (q.width() as u16).min(inner.width.saturating_sub(1));
        let body_y = inner.y + 1;
        let body_h = inner.height.saturating_sub(2);
        let say = |buf: &mut Buffer, text: &str| {
            buf.set_stringn(inner.x, body_y, text, w, t.muted());
        };
        if let Some(p) = problem {
            say(buf, &p);
        } else if short {
            say(buf, "type at least 3 characters");
        } else if rows.is_empty() {
            say(buf, "no matches yet");
        }
        let start = cursor.saturating_sub(usize::from(body_h).saturating_sub(1));
        let now = self.now_ms;
        for (i, (y, row)) in (body_y..body_y + body_h)
            .zip(rows.iter().enumerate().skip(start))
            .map(|(y, (i, r))| (i, (y, r)))
        {
            let selected = i == cursor;
            let pointer = seg(if selected { "›" } else { " " }, t.text());
            let segs = match row {
                Row::Source(s) => {
                    let (glyph, style) = match (s.kind, s.live_session) {
                        (divider_client::history::SourceKind::Transcript, _) => ("▤", t.muted()),
                        (_, Some(id)) => {
                            let m = self.mark_of(id);
                            (m.glyph(), t.mark(m))
                        }
                        _ => ("◌", t.faint()),
                    };
                    let what = match s.kind {
                        divider_client::history::SourceKind::Transcript => {
                            format!(
                                "{} transcript · {}",
                                s.agent.clone().unwrap_or_default(),
                                s.cwd.clone().unwrap_or_default()
                            )
                        }
                        _ => format!("{} · {}", s.name, s.project.clone().unwrap_or_default()),
                    };
                    let right = match (s.live_session, s.ended_ms) {
                        (Some(_), _) => "live".to_owned(),
                        (None, Some(e)) => format!("ended {}", age(now, e)),
                        (None, None) => age(now, s.started_ms),
                    };
                    let left = format!("{glyph} {what}");
                    let gap = w.saturating_sub(left.width() + right.width() + 2);
                    vec![
                        pointer,
                        seg(format!("{glyph} "), style),
                        seg(fit(&what, w.saturating_sub(right.width() + 4)), t.strong()),
                        seg(" ".repeat(gap), t.text()),
                        seg(right, t.muted()),
                    ]
                }
                Row::Hit(hit) => {
                    let gutter = match hit.role {
                        None if hit.on_screen => "on screen".to_owned(),
                        None => hit.pos.to_string(),
                        Some(r) => format!("#{} {}", hit.pos, r.as_str()),
                    };
                    let mut segs = vec![pointer, seg(format!("    {gutter:<6} "), t.muted())];
                    let mut at = 0usize;
                    let text = &hit.text;
                    for &(a, b) in &hit.ranges {
                        let (a, b) = (a as usize, b as usize);
                        if a < at
                            || b > text.len()
                            || !text.is_char_boundary(a)
                            || !text.is_char_boundary(b)
                        {
                            continue;
                        }
                        segs.push(seg(text[at..a].to_owned(), t.text()));
                        segs.push(seg(
                            text[a..b].to_owned(),
                            t.text().add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                        ));
                        at = b;
                    }
                    segs.push(seg(text[at..].to_owned(), t.text()));
                    segs
                }
            };
            self.segs(buf, inner.x, y, inner.right(), segs);
        }
        buf.set_stringn(inner.x, inner.bottom() - 1, fit(&status, w), w, t.muted());
        Some((qx, inner.y))
    }

    /// The history viewer (spec 019 contracts/tui.md "Viewer pane").
    fn draw_viewer(&mut self, buf: &mut Buffer) {
        let t = self.theme;
        let Mode::Viewer(v) = &self.mode else {
            return;
        };
        let area = self.geo.body;
        Clear.render(area, buf);
        let title = format!(" history: {} ", v.source.name);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(t.faint())
            .title(Span::styled(title, t.strong()));
        let inner = block.inner(area);
        block.render(area, buf);
        let w = usize::from(inner.width);
        let lines: Vec<(bool, String)> = v
            .lines
            .iter()
            .enumerate()
            .skip(v.top)
            .take(usize::from(inner.height))
            .map(|(i, (pos, text))| {
                (
                    i == v.cursor,
                    if pos.is_none() {
                        format!("  {text}")
                    } else {
                        text.clone()
                    },
                )
            })
            .collect();
        for (y, (selected, text)) in (inner.y..).zip(lines) {
            let style = if selected {
                t.text().add_modifier(Modifier::REVERSED)
            } else {
                t.text()
            };
            buf.set_stringn(inner.x, y, fit(&text, w), w, style);
        }
    }
}

fn tree<'a>(sessions: &[&'a SessionInfo]) -> Vec<(usize, &'a SessionInfo)> {
    let known = |id: u64| sessions.iter().any(|s| s.id == id);
    let order = |s: &&&SessionInfo| (Mark::of(s).group(), std::cmp::Reverse(changed(s)), s.id);
    let mut roots: Vec<&&SessionInfo> = sessions
        .iter()
        .filter(|s| !s.parent.is_some_and(known))
        .collect();
    roots.sort_by_key(order);
    let mut out = Vec::new();
    let mut stack: Vec<(usize, &SessionInfo)> = roots.into_iter().rev().map(|s| (0, *s)).collect();
    while let Some((depth, s)) = stack.pop() {
        out.push((depth, s));
        let mut kids: Vec<&&SessionInfo> =
            sessions.iter().filter(|c| c.parent == Some(s.id)).collect();
        kids.sort_by_key(order);
        stack.extend(kids.into_iter().rev().map(|c| (depth + 1, *c)));
    }
    out
}

mod task;

#[cfg(test)]
mod tests;
