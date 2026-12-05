//! History search in the TUI (spec 019 contracts/tui.md): `/` in the goto
//! picker or `^B /`, the hit list, opening hits (copy mode on the line, or
//! the read-only viewer), resume, and the recording prompt (`^B W`).

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use divider_client::history::{
    self as h, ForgetTarget, HistoryState, HostSearch, KindFilter, LocateResult, ReadResult,
    SearchLine, SearchParams, SourceInfo, SourceKind, is_unsupported, nearest_row,
};
use divider_client::{CreateOptions, CreateParams, Error, code};

use super::app::{App, Mode, Msg, Target};
use super::pane::At;

/// The search runs this long after the last key.
pub const DEBOUNCE: Duration = Duration::from_millis(250);
/// Lines read around a viewer's target.
const WINDOW: u32 = 1000;

pub enum HistoryMsg {
    Line {
        seq: u64,
        line: SearchLine,
    },
    Done {
        seq: u64,
        state: HostSearch,
    },
    State(Result<HistoryState, Error>),
    Read {
        target: Option<u64>,
        result: Result<ReadResult, Error>,
    },
    Located {
        session: u64,
        needle: String,
        result: Result<LocateResult, Error>,
        fallback: h::SourceId,
        pos: u64,
    },
    Recorded {
        name: String,
        result: Result<bool, Error>,
    },
    Forgot {
        name: String,
        result: Result<h::ForgetResult, Error>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    Source(SourceInfo),
    Hit(h::Hit),
}

#[derive(Default)]
pub struct HistoryView {
    pub query: String,
    pub kind: Option<KindFilter>,
    pub rows: Vec<Row>,
    pub cursor: usize,
    pub sent: u64,
    pub due: Option<Instant>,
    pub state: Option<HostSearch>,
    pub usage: Option<HistoryState>,
    pub problem: Option<String>,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for HistoryView {
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

impl HistoryView {
    /// Tab: all → sessions → transcripts.
    pub fn cycle(&mut self) {
        self.kind = match self.kind {
            None => Some(KindFilter::Sessions),
            Some(KindFilter::Sessions) => Some(KindFilter::Transcripts),
            Some(KindFilter::Transcripts) => None,
        };
    }

    pub fn kind_label(&self) -> &'static str {
        match self.kind {
            None => "all",
            Some(KindFilter::Sessions) => "sessions",
            Some(KindFilter::Transcripts) => "transcripts",
        }
    }

    fn source_of(&self, id: &h::SourceId) -> Option<&SourceInfo> {
        self.rows.iter().find_map(|r| match r {
            Row::Source(s) if s.id == *id => Some(s),
            _ => None,
        })
    }

    /// The bottom row: host state and usage.
    pub fn status(&self) -> String {
        let mut parts = Vec::new();
        if let Some(s) = &self.state {
            parts.push(s.text());
        }
        if let Some(u) = &self.usage {
            parts.push(format!(
                "history {:.1} GB / {:.1} GB",
                u.usage.total as f64 / 1e9,
                u.usage.limit as f64 / 1e9
            ));
            parts.push(format!("free {:.1} GB", u.usage.free as f64 / 1e9));
            if u.state == h::IndexState::Paused {
                parts.push("paused: disk almost full".into());
            }
        }
        parts.join(" · ")
    }
}

/// The viewer: a read-only window of a source.
pub struct Viewer {
    pub source: SourceInfo,
    /// (position, text) per displayed line; position `None` for headers
    /// and gap lines.
    pub lines: Vec<(Option<u64>, String)>,
    pub top: usize,
    pub cursor: usize,
    pub confirm_forget: bool,
}

impl Viewer {
    pub fn new(r: ReadResult, target: Option<u64>) -> Viewer {
        let mut lines = Vec::new();
        let mut last = None;
        for l in &r.lines {
            if r.source.kind == SourceKind::Session {
                for m in r.marks.iter().filter(|m| m.line == l.pos) {
                    if let Some(t) = crate::history::mark_text(m.kind, &m.value) {
                        lines.push((None, t.to_owned()));
                    }
                }
                lines.push((Some(l.pos), format!("{:>6}  {}", l.pos, l.text)));
            } else {
                if last != Some(l.pos) {
                    let role = l.role.map_or("", |r| r.as_str());
                    lines.push((
                        Some(l.pos),
                        format!("#{} · {role} · {}", l.pos, h::clock_utc(l.ts_ms)),
                    ));
                    last = Some(l.pos);
                }
                for t in l.text.lines() {
                    lines.push((Some(l.pos), format!("    {t}")));
                }
            }
        }
        let cursor = target
            .and_then(|t| lines.iter().position(|(p, _)| *p == Some(t)))
            .unwrap_or(0);
        Viewer {
            source: r.source,
            lines,
            top: cursor.saturating_sub(5),
            cursor,
            confirm_forget: false,
        }
    }
}

/// `^B W`: the recording prompt of the focused session.
pub struct RecordPrompt {
    pub session: u64,
    pub name: String,
    pub record: bool,
    pub confirm_forget: bool,
}

impl App {
    pub(super) fn open_history(&mut self) {
        let mut v = HistoryView::default();
        match self.client.clone() {
            None => v.problem = Some("not connected yet".into()),
            Some(c) if !c.has_history() => {
                v.problem = Some(format!(
                    "this host {}",
                    divider_client::history::UNSUPPORTED_TEXT
                ));
            }
            Some(c) => {
                let tx = self.tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(Msg::History(HistoryMsg::State(c.history_state().await)));
                });
            }
        }
        self.mode = Mode::History(Box::new(v));
    }

    /// Starts the search for the current query (cancelling the previous).
    fn history_search(&mut self) {
        let Mode::History(v) = &mut self.mode else {
            return;
        };
        v.due = None;
        if let Some(t) = v.task.take() {
            t.abort();
        }
        v.rows.clear();
        v.cursor = 0;
        v.state = None;
        if v.query.trim().chars().count() < h::MIN_QUERY_CHARS {
            return;
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        v.sent += 1;
        v.state = Some(HostSearch::Searching);
        let mut p = SearchParams::new(v.query.clone());
        p.filters.kind = v.kind;
        let (seq, tx) = (v.sent, self.tx.clone());
        v.task = Some(tokio::spawn(async move {
            let state = match client.history_search(p).await {
                Err(e) if is_unsupported(&e) => HostSearch::NoHistory,
                Err(e) => HostSearch::Error {
                    message: e.to_string(),
                },
                Ok(mut s) => loop {
                    match s.next().await {
                        Some(Ok(SearchLine::End(e))) => break HostSearch::from_end(&e),
                        Some(Ok(line)) => {
                            let _ = tx.send(Msg::History(HistoryMsg::Line { seq, line }));
                        }
                        Some(Err(e)) => {
                            break HostSearch::Error {
                                message: e.to_string(),
                            };
                        }
                        None => {
                            break HostSearch::Done {
                                hits: 0,
                                more: false,
                            };
                        }
                    }
                },
            };
            let _ = tx.send(Msg::History(HistoryMsg::Done { seq, state }));
        }));
    }

    pub(super) fn history_deadline(&self) -> Option<Instant> {
        match &self.mode {
            Mode::History(v) => v.due,
            _ => None,
        }
    }

    pub(super) fn history_tick(&mut self, now: Instant) {
        if self.history_deadline().is_some_and(|t| now >= t) {
            self.history_search();
        }
    }

    pub(super) fn on_history(&mut self, m: HistoryMsg) {
        match m {
            HistoryMsg::Line { seq, line } => {
                if let Mode::History(v) = &mut self.mode
                    && seq == v.sent
                {
                    match line {
                        SearchLine::Source(s) => v.rows.push(Row::Source(s)),
                        SearchLine::Hit(hit) => {
                            // Under its source (sources arrive before their hits).
                            let at = v
                                .rows
                                .iter()
                                .rposition(|r| match r {
                                    Row::Source(s) => s.id == hit.source,
                                    Row::Hit(x) => x.source == hit.source,
                                })
                                .map_or(v.rows.len(), |i| i + 1);
                            v.rows.insert(at, Row::Hit(hit));
                        }
                        SearchLine::End(_) => {}
                    }
                }
            }
            HistoryMsg::Done { seq, state } => {
                if let Mode::History(v) = &mut self.mode
                    && seq == v.sent
                {
                    v.state = Some(state);
                }
            }
            HistoryMsg::State(r) => {
                if let Mode::History(v) = &mut self.mode {
                    v.usage = r.ok();
                }
            }
            HistoryMsg::Read { target, result } => match result {
                Ok(r) => self.mode = Mode::Viewer(Box::new(Viewer::new(r, target))),
                Err(e) => self.note(format!("cannot read history: {e}")),
            },
            HistoryMsg::Located {
                session,
                needle,
                result,
                fallback,
                pos,
            } => match result {
                Ok(l) => {
                    if !self.copy_at(session, &needle, l) {
                        self.view_source(&fallback, Some(pos));
                    }
                }
                Err(Error::Rpc(e)) if e.code == code::LINE_GONE => {
                    self.view_source(&fallback, Some(pos));
                }
                Err(e) => self.note(format!("cannot find the line: {e}")),
            },
            HistoryMsg::Recorded { name, result } => match result {
                Ok(r) => {
                    let word = if r { "recording" } else { "not recording" };
                    self.note(format!("{name}: {word}"));
                }
                Err(Error::Rpc(e)) if e.code == code::HISTORY_OFF => {
                    self.note(format!("recording is turned off on {}", self.host));
                }
                Err(e) => self.note(format!("{name}: {e}")),
            },
            HistoryMsg::Forgot { name, result } => match result {
                Ok(r) => self.note(format!("forgot {name} ({:.1} MB)", r.bytes as f64 / 1e6)),
                Err(e) => self.note(format!("cannot forget {name}: {e}")),
            },
        }
    }

    /// Copy mode on the located row of the session's pane (nearest text
    /// match around the estimate); `false` when the row is not found.
    fn copy_at(&mut self, session: u64, needle: &str, l: LocateResult) -> bool {
        let Some(id) = self.focus() else {
            return false;
        };
        let Some(p) = self.panes.get_mut(&id).filter(|p| p.session == session) else {
            return false;
        };
        let total = p.total_rows();
        if total == 0 {
            return false;
        }
        let estimate = total.saturating_sub(1).saturating_sub(l.rows_from_end) as usize;
        let (cols, _) = p.size();
        let rows: Vec<String> = (0..total)
            .map(|r| {
                p.text(
                    At { row: r, col: 0 },
                    At {
                        row: r,
                        col: cols.saturating_sub(1),
                    },
                )
            })
            .collect();
        let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
        let wrapped = vec![false; refs.len()];
        let Some(row) = nearest_row(&refs, &wrapped, estimate, needle, 200) else {
            return false;
        };
        let row = row as u32;
        p.copy_cursor = Some(At { row, col: 0 });
        p.selection = Some((
            At { row, col: 0 },
            At {
                row,
                col: cols.saturating_sub(1),
            },
        ));
        p.reveal(row);
        p.mark_dirty();
        self.mode = Mode::Copy;
        true
    }

    fn view_source(&mut self, source: &h::SourceId, target: Option<u64>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let from = target.map_or(0, |t| t.saturating_sub(u64::from(WINDOW)));
        let (tx, source) = (self.tx.clone(), source.clone());
        tokio::spawn(async move {
            let result = client.history_read(&source, from, WINDOW * 2).await;
            let _ = tx.send(Msg::History(HistoryMsg::Read { target, result }));
        });
    }

    /// Enter on a row (contracts/tui.md "Opening").
    fn open_row(&mut self, v: &HistoryView) {
        let Some(row) = v.rows.get(v.cursor) else {
            return;
        };
        let (source, hit) = match row {
            Row::Source(s) => (s.clone(), None),
            Row::Hit(hit) => match v.source_of(&hit.source) {
                Some(s) => (s.clone(), Some(hit.clone())),
                None => return,
            },
        };
        match (source.live_session, hit) {
            (Some(id), Some(hit)) if hit.on_screen => self.open(id),
            (Some(id), Some(hit)) => {
                self.open(id);
                let Some(client) = self.client.clone() else {
                    return;
                };
                let tx = self.tx.clone();
                let needle = hit.text.trim_matches('…').to_owned();
                tokio::spawn(async move {
                    let result = client.history_locate(&id.to_string(), hit.pos).await;
                    let _ = tx.send(Msg::History(HistoryMsg::Located {
                        session: id,
                        needle,
                        result,
                        fallback: hit.source,
                        pos: hit.pos,
                    }));
                });
            }
            (_, hit) => self.view_source(&source.id, hit.map(|x| x.pos)),
        }
    }

    /// Resume of a transcript (or an ended session's linked transcript).
    fn resume(&mut self, source: &SourceInfo) {
        let Some(r) = source.resume.clone() else {
            let why = if source.parent.is_some() {
                "cannot resume: sub-agent transcript"
            } else {
                "cannot resume this source"
            };
            return self.note(why);
        };
        let Some(client) = self.client.clone() else {
            return;
        };
        let params = CreateParams {
            name: None,
            command: r.argv,
            cwd: Some(r.cwd),
            cols: self.geo.main.width.saturating_sub(2).max(10),
            rows: self.geo.main.height.saturating_sub(2).max(3),
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = client.create_session(params).await;
            let _ = tx.send(Msg::Created {
                target: Target::NewTab,
                result,
            });
        });
    }

    pub(super) fn history_key(&mut self, mut v: Box<HistoryView>, ev: &KeyEvent) {
        let ctrl = ev.modifiers.contains(KeyModifiers::CONTROL);
        let mut changed = false;
        match ev.code {
            KeyCode::Esc => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Enter => return self.open_row(&v),
            KeyCode::Char('r') if ctrl => {
                let src = match v.rows.get(v.cursor) {
                    Some(Row::Source(s)) => Some(s.clone()),
                    Some(Row::Hit(hit)) => v.source_of(&hit.source).cloned(),
                    None => None,
                };
                if let Some(s) = src {
                    self.resume(&s);
                }
                return;
            }
            KeyCode::Up => v.cursor = v.cursor.saturating_sub(1),
            KeyCode::Down => v.cursor = (v.cursor + 1).min(v.rows.len().saturating_sub(1)),
            KeyCode::Tab => {
                v.cycle();
                changed = true;
            }
            KeyCode::Backspace => changed = v.query.pop().is_some(),
            KeyCode::Char(c) if !ctrl && !ev.modifiers.contains(KeyModifiers::ALT) => {
                v.query.push(c);
                changed = true;
            }
            _ => {}
        }
        if changed {
            v.due = Some(Instant::now() + DEBOUNCE);
            if let Some(t) = v.task.take() {
                t.abort();
            }
        }
        self.mode = Mode::History(v);
    }

    pub(super) fn viewer_key(&mut self, mut v: Box<Viewer>, ev: &KeyEvent) {
        let last = v.lines.len().saturating_sub(1);
        if v.confirm_forget {
            v.confirm_forget = false;
            if ev.code == KeyCode::Char('y') {
                self.forget(
                    ForgetTarget::Source(v.source.id.clone()),
                    v.source.name.clone(),
                );
                self.mode = Mode::Normal;
                return;
            }
            self.mode = Mode::Viewer(v);
            return;
        }
        let page = usize::from(self.geo.main.height.saturating_sub(4)).max(1);
        match ev.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                self.mode = Mode::Normal;
                return;
            }
            KeyCode::Up | KeyCode::Char('k') => v.cursor = v.cursor.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => v.cursor = (v.cursor + 1).min(last),
            KeyCode::PageUp => v.cursor = v.cursor.saturating_sub(page),
            KeyCode::PageDown => v.cursor = (v.cursor + page).min(last),
            KeyCode::Char('g') => v.cursor = 0,
            KeyCode::Char('G') => v.cursor = last,
            KeyCode::Char('y') | KeyCode::Enter => {
                if let Some((_, t)) = v.lines.get(v.cursor) {
                    let text = t.trim_start().to_owned();
                    self.copy_text(text);
                }
            }
            KeyCode::Char('r') => {
                let s = v.source.clone();
                self.resume(&s);
            }
            KeyCode::Char('F') if v.source.kind == SourceKind::Session => {
                v.confirm_forget = true;
            }
            _ => {}
        }
        if v.cursor < v.top {
            v.top = v.cursor;
        } else if v.cursor >= v.top + page {
            v.top = v.cursor + 1 - page;
        }
        self.mode = Mode::Viewer(v);
    }

    /// `^B W` on the focused session.
    pub(super) fn open_record_prompt(&mut self) {
        let Some(session) = self
            .focus()
            .and_then(|id| self.panes.get(&id))
            .map(|p| p.session)
        else {
            return self.note("no session here");
        };
        let info = self.sessions.get(&session);
        let name = info.map_or_else(|| session.to_string(), |s| s.name.clone());
        let record = info.is_none_or(|s| s.record);
        self.mode = Mode::Record(RecordPrompt {
            session,
            name,
            record,
            confirm_forget: false,
        });
    }

    pub(super) fn record_key(&mut self, mut p: RecordPrompt, ev: &KeyEvent) {
        self.mode = Mode::Normal;
        if p.confirm_forget {
            if ev.code == KeyCode::Char('y') {
                self.forget(ForgetTarget::Session(p.session.to_string()), p.name);
            }
            return;
        }
        match ev.code {
            KeyCode::Char('o') => {
                let Some(client) = self.client.clone() else {
                    return;
                };
                let (tx, name, want) = (self.tx.clone(), p.name.clone(), !p.record);
                if let Some(s) = self.sessions.get_mut(&p.session) {
                    s.record = want;
                }
                let session = p.session.to_string();
                tokio::spawn(async move {
                    let result = client.session_record(&session, want).await;
                    let _ = tx.send(Msg::History(HistoryMsg::Recorded { name, result }));
                });
            }
            KeyCode::Char('f') => {
                p.confirm_forget = true;
                self.mode = Mode::Record(p);
            }
            _ => {}
        }
    }

    fn forget(&mut self, target: ForgetTarget, name: String) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = client.history_forget(target).await;
            let _ = tx.send(Msg::History(HistoryMsg::Forgot { name, result }));
        });
    }

    /// `^B C !cmd`: a new tab that is not recorded.
    pub(super) fn create_unrecorded(&mut self, command: Vec<String>) {
        let Some(client) = self.client.clone() else {
            return self.note("not connected yet");
        };
        let cwd = self
            .layout
            .space()
            .map(|s| s.project.clone())
            .filter(|p| !p.is_empty());
        let params = CreateParams {
            name: None,
            command,
            cwd,
            cols: self.geo.main.width.saturating_sub(2).max(10),
            rows: self.geo.main.height.saturating_sub(2).max(3),
        };
        let mut options = CreateOptions::default();
        options.record = Some(false);
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let result = client.create_session_with(params, options).await;
            let _ = tx.send(Msg::Created {
                target: Target::NewTab,
                result,
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_filter_cycles() {
        let mut v = HistoryView::default();
        assert_eq!(v.kind_label(), "all");
        v.cycle();
        assert_eq!(v.kind_label(), "sessions");
        v.cycle();
        assert_eq!(v.kind_label(), "transcripts");
        v.cycle();
        assert_eq!(v.kind_label(), "all");
    }
}
