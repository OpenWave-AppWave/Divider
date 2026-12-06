//! Drawing of the task picker and the tasks view (spec 020
//! contracts/tui.md): the spec 005 picker frame, the task form over the
//! whole pane area, notes in text colour (external) and muted (the rest).

use divider_client::draft;
use divider_client::task::SessionState;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::Span;
use ratatui::widgets::{Block, BorderType, Clear, Widget};
use unicode_width::UnicodeWidthStr;

use super::{Seg, age, centred, fit, pad, seg, wrap};
use crate::tui::app::{App, Mode};
use crate::tui::task_picker::{Field, Issues, TaskForm, TaskPicker};
use crate::tui::tasks_view::{git_text, write_back_text};
use crate::tui::theme::Mark;

impl App {
    /// The `^B t` overlay; returns where the typing cursor is.
    pub(super) fn draw_task_picker(&mut self, buf: &mut Buffer) -> Option<(u16, u16)> {
        // Drawing needs `&mut self` (click regions): work on the moved-out
        // picker and put it back.
        let Mode::TaskPicker(picker) = std::mem::replace(&mut self.mode, Mode::Normal) else {
            unreachable!("drawn only in its mode")
        };
        let cursor = if picker.form.is_some() {
            self.draw_task_form(buf, &picker)
        } else if picker.account.is_none() {
            self.draw_task_accounts(buf, &picker);
            None
        } else {
            self.draw_task_issues(buf, &picker)
        };
        self.mode = Mode::TaskPicker(picker);
        cursor
    }

    fn draw_task_accounts(&mut self, buf: &mut Buffer, p: &TaskPicker) {
        let t = self.theme;
        let accounts = p.trackers.accounts();
        let inner = self.picker_box(buf, &p.title(), accounts.len() as u16);
        let w = usize::from(inner.width);
        for (i, a) in accounts.iter().enumerate() {
            let y = inner.y + i as u16;
            if y >= inner.bottom() {
                break;
            }
            let selected = i == p.cursor;
            let name = if selected {
                t.strong().add_modifier(Modifier::UNDERLINED)
            } else {
                t.strong()
            };
            let source = match a.vault_item() {
                Some(_) if a.tracker() == divider_client::task::Tracker::Jira => {
                    format!("{} · token from vault", a.source_label())
                }
                _ => a.source_label(),
            };
            let segs = vec![
                seg(if selected { "› " } else { "  " }, t.text()),
                seg(pad(a.name(), 16), name),
                seg(pad(a.tracker().label(), 8), t.text()),
                seg(source, t.muted()),
            ];
            self.segs(buf, inner.x, y, inner.x + w as u16, segs);
        }
    }

    fn draw_task_issues(&mut self, buf: &mut Buffer, p: &TaskPicker) -> Option<(u16, u16)> {
        let t = self.theme;
        let rows = p.rows();
        let inner = self.picker_box(buf, &p.title(), rows.len().max(1) as u16 + 1);
        if inner.height < 3 {
            return None;
        }
        // Line 1: the tabs (and GitHub's repository filter).
        let tab = |on: bool| if on { t.strong() } else { t.muted() };
        let mut chips = vec![
            seg("assigned to me", tab(p.mine)),
            seg("  ", t.text()),
            seg("search", tab(!p.mine)),
        ];
        if p.tracker() == Some(divider_client::task::Tracker::Github) {
            let scope = match (
                p.this_repo,
                p.repo.as_ref().and_then(|r| r.github.as_deref()),
            ) {
                (true, Some(repo)) => format!("   ^A only {repo}"),
                (true, None) => "   ^A all repositories (no GitHub origin here)".into(),
                (false, _) => "   ^A all repositories".into(),
            };
            chips.push(seg(scope, t.muted()));
        }
        self.segs(buf, inner.x, inner.y, inner.right(), chips);
        // Line 2: the query.
        let qx = if p.mine {
            self.segs(
                buf,
                inner.x,
                inner.y + 1,
                inner.right(),
                vec![seg("type or tab to search", t.faint())],
            );
            None
        } else {
            Some(self.picker_query(buf, inner, inner.y + 1, &p.query))
        };
        let list = Rect {
            y: inner.y + 2,
            height: inner.height - 2,
            ..inner
        };
        let say = |buf: &mut Buffer, text: &str, style| {
            buf.set_stringn(
                list.x,
                list.y,
                fit(text, usize::from(list.width)),
                usize::from(list.width),
                style,
            );
        };
        if let Some(b) = &p.busy {
            say(buf, b, t.muted());
        } else {
            match &p.issues {
                Issues::Loading => say(buf, "Loading issues…", t.muted()),
                Issues::Failed(e) => say(buf, e, t.error()),
                Issues::Short => say(buf, "type at least 2 characters", t.muted()),
                Issues::Ready(r) if r.is_empty() => say(buf, "no issues", t.muted()),
                Issues::Ready(_) => {}
            }
        }
        if p.busy.is_none() && matches!(p.issues, Issues::Ready(_)) {
            let w = usize::from(list.width);
            let h = usize::from(list.height);
            let start = p.cursor.saturating_sub(h.saturating_sub(1));
            let key_w = rows
                .iter()
                .map(|r| r.issue.key.width())
                .max()
                .unwrap_or(0)
                .min(14)
                + 2;
            for (i, r) in rows.iter().enumerate().skip(start).take(h) {
                let y = list.y + (i - start) as u16;
                let selected = i == p.cursor;
                let ago = draft::updated_ms(&r.updated)
                    .map(|ms| age(self.now_ms, ms))
                    .unwrap_or_default();
                let tail = format!("  {}  {ago}", r.status);
                let title_w = w.saturating_sub(2 + key_w + tail.width());
                let title = if selected {
                    t.strong().add_modifier(Modifier::UNDERLINED)
                } else {
                    t.text()
                };
                let segs = vec![
                    seg(if selected { "› " } else { "  " }, t.text()),
                    seg(pad(&r.issue.key, key_w), t.muted()),
                    seg(pad(&r.title, title_w), title),
                    seg(tail, t.muted()),
                ];
                self.segs(buf, list.x, y, list.right(), segs);
            }
        }
        qx.map(|x| (x, inner.y + 1))
    }

    /// Step 3: the form over the whole pane area, the prompt below it.
    fn draw_task_form(&mut self, buf: &mut Buffer, p: &TaskPicker) -> Option<(u16, u16)> {
        let t = self.theme;
        let f = p.form.as_deref()?;
        // The whole body: the form replaces the panes and sidebar while open.
        let area = self.geo.body;
        Clear.render(area, buf);
        let block = Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(t.faint())
            .title(Span::styled(
                fit(&p.title(), usize::from(area.width).saturating_sub(2)),
                t.strong(),
            ));
        let inner = block.inner(area);
        block.render(area, buf);
        if inner.height == 0 || inner.width < 4 {
            return None;
        }
        let w = usize::from(inner.width);
        let mut lines: Vec<Vec<Seg>> = Vec::new();
        let d = &f.draft;
        for (i, note) in draft::notes(d.tracker(), &self.host, &d.issue.notes)
            .iter()
            .enumerate()
        {
            let style = if i == 0 { t.text() } else { t.muted() };
            for l in wrap(note, w) {
                lines.push(vec![seg(l, style)]);
            }
        }
        if f.starting {
            lines.push(vec![seg("Starting…", t.muted())]);
        } else if let Some(e) = &f.error {
            for l in wrap(e, w) {
                lines.push(vec![seg(l, t.error())]);
            }
        }
        lines.push(Vec::new());
        let mut cursor = None;
        let fields_at = lines.len();
        for (i, field) in f.fields().iter().enumerate() {
            let selected = i == f.field;
            let label_style = if selected {
                t.strong().add_modifier(Modifier::UNDERLINED)
            } else {
                t.muted()
            };
            let (value, style) = match (&f.edit, selected) {
                (Some(text), true) => (text.clone(), t.strong()),
                _ => (f.value(*field), self.field_style(f, *field)),
            };
            if selected && f.edit.is_some() {
                let x = inner.x + 2 + 15 + value.width() as u16;
                cursor = Some((x.min(inner.right() - 1), fields_at + i));
            }
            lines.push(vec![
                seg(if selected { "› " } else { "  " }, t.text()),
                seg(pad(field.label(), 15), label_style),
                seg(value, style),
            ]);
        }
        lines.push(Vec::new());
        let head = lines.len();
        if let Some(c) = &f.keys {
            lines.push(vec![seg(format!("── keys · {} ──", c.project), t.muted())]);
            for (i, r) in c.rows.iter().enumerate() {
                let selected = i == c.cursor;
                let quiet = if r.needs_domains { t.faint() } else { t.text() };
                let mut name = if r.needs_domains {
                    t.faint()
                } else {
                    t.strong()
                };
                if selected {
                    name = name.add_modifier(Modifier::UNDERLINED);
                }
                let mode = if r.needs_domains {
                    "needs domains".to_owned()
                } else {
                    super::mode_label(r.mode)
                };
                lines.push(vec![
                    seg(if selected { "› " } else { "  " }, t.text()),
                    seg(if r.picked { "[x] " } else { "[ ] " }, quiet),
                    seg(r.name.clone(), name),
                    seg(format!("  {}  ", r.env), quiet),
                    seg(mode, t.muted()),
                ]);
            }
            if c.rows.is_empty() {
                lines.push(vec![seg("  no keys in this project", t.muted())]);
            }
        } else {
            let edited = if d.prompt_edited() { " · edited" } else { "" };
            lines.push(vec![seg(format!("── prompt{edited} ──"), t.muted())]);
            let prompt: Vec<String> = d
                .prompt
                .lines()
                .flat_map(|l| {
                    let wrapped = wrap(l, w);
                    if wrapped.is_empty() {
                        vec![String::new()]
                    } else {
                        wrapped
                    }
                })
                .collect();
            let room = usize::from(inner.height).saturating_sub(head + 1);
            let max = prompt.len().saturating_sub(room);
            let skip = usize::from(f.scroll).min(max);
            for l in prompt.into_iter().skip(skip) {
                lines.push(vec![seg(l, t.text())]);
            }
        }
        for (i, segs) in lines.into_iter().enumerate() {
            let y = inner.y + i as u16;
            if y >= inner.bottom() {
                break;
            }
            self.segs(buf, inner.x, y, inner.right(), segs);
        }
        cursor
            .filter(|(_, row)| (*row as u16) < inner.height)
            .map(|(x, row)| (x, inner.y + row as u16))
    }

    fn field_style(&self, f: &TaskForm, field: Field) -> ratatui::style::Style {
        let t = self.theme;
        match field {
            Field::Branch if !f.draft.worktree => t.faint(),
            Field::Base if f.draft.base.is_empty() => t.muted(),
            Field::Finish if f.draft.finish_status.is_none() => t.muted(),
            Field::Keys if f.draft.keys.is_empty() => t.muted(),
            _ => t.text(),
        }
    }

    /// The `^B T` view.
    pub(super) fn draw_tasks(&mut self, buf: &mut Buffer) {
        let t = self.theme;
        let Mode::Tasks(v) = &self.mode else {
            return;
        };
        let body = self.geo.body;
        let width = 110
            .min(body.width.saturating_sub(4))
            .max(20.min(body.width));
        let height =
            (v.rows.len().max(1) as u16 + 4).clamp(6, body.height.saturating_sub(2).max(3));
        let area = centred(body, width, height);
        let inner = Block::bordered().inner(area);
        let w = usize::from(inner.width);
        let list_h = usize::from(inner.height.saturating_sub(2)).max(1);
        let mut lines: Vec<Vec<Seg>> = Vec::new();
        if let Some(e) = &v.error {
            lines.push(vec![seg(e.clone(), t.error())]);
        } else if v.rows.is_empty() {
            let text = if v.loading {
                "Loading tasks…"
            } else {
                "no tasks"
            };
            lines.push(vec![seg(text, t.muted())]);
        }
        let start = v.cursor.saturating_sub(list_h.saturating_sub(1));
        let key_w = v
            .rows
            .iter()
            .map(|t| t.issue.key.width())
            .max()
            .unwrap_or(0)
            .min(14)
            + 2;
        for (i, task) in v.rows.iter().enumerate().skip(start).take(list_h) {
            let selected = i == v.cursor;
            let (glyph, style) = match task.session_state {
                SessionState::Lost => ("◌", t.faint()),
                SessionState::Exited => (Mark::Exited.glyph(), t.faint()),
                SessionState::Running => {
                    let m = task
                        .session
                        .and_then(|id| self.sessions.get(&id))
                        .map_or(Mark::Idle, Mark::of);
                    (m.glyph(), t.mark(m))
                }
            };
            let wb = write_back_text(task);
            let git = git_text(task);
            let branch = task.branch.clone().unwrap_or_else(|| "-".into());
            let fixed = 2 + 2 + key_w + 20 + 20 + 14;
            let title_w = w.saturating_sub(fixed).max(8);
            let title = if selected {
                t.strong().add_modifier(Modifier::UNDERLINED)
            } else {
                t.text()
            };
            lines.push(vec![
                seg(if selected { "› " } else { "  " }, t.text()),
                seg(format!("{glyph} "), style),
                seg(pad(&task.issue.key, key_w), t.muted()),
                seg(pad(&task.title, title_w), title),
                seg(pad(&branch, 20), t.muted()),
                seg(pad(&wb, 20), t.text()),
                seg(fit(&git, 14), t.muted()),
            ]);
        }
        let footer = match (&v.confirm, &v.notice) {
            (Some(c), _) => Some((c.text(), t.strong())),
            (None, Some(n)) => Some((n.clone(), t.muted())),
            _ => None,
        };
        Clear.render(area, buf);
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(t.faint())
            .title(Span::styled(format!(" Tasks · {} ", self.host), t.strong()))
            .render(area, buf);
        if inner.height == 0 {
            return;
        }
        for (i, segs) in lines.into_iter().enumerate() {
            let y = inner.y + i as u16;
            if y >= inner.bottom().saturating_sub(1) {
                break;
            }
            self.segs(buf, inner.x, y, inner.right(), segs);
        }
        if let Some((text, style)) = footer
            && inner.height >= 2
        {
            buf.set_stringn(inner.x, inner.bottom() - 1, fit(&text, w), w, style);
        }
    }
}
