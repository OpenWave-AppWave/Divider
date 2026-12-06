//! Session history in the window (spec 019 contracts/desktop.md): the search overlay's model
//! (debounce, fan-out results, host strip, rows, footer), what Enter / Alt+Enter / Ctrl+Enter
//! open, the viewer card's text, and the jump helper that finds a located line on a terminal's
//! visible rows. `ui::history` draws them; nothing here needs GPUI.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use divider_client::history::{
    self as h, HistoryState, Hit, HostEvent, HostSearch, IndexState, KindFilter, PausedReason,
    ReadResult, Resume, Role, SearchParams, SourceId, SourceInfo, SourceKind,
};

use crate::terminal::frame::TerminalRow;

/// A search starts this long after typing stops.
pub const DEBOUNCE: Duration = Duration::from_millis(250);
/// Lines (or messages) the viewer reads on each side of its target.
pub const VIEW_WINDOW: u32 = 1000;
/// A located line stays highlighted this long (or until the next key or click).
pub const HIGHLIGHT_FOR: Duration = Duration::from_secs(10);
/// The query field's placeholder.
pub const PLACEHOLDER: &str = "Search history on connected hosts…";
/// Under three characters nothing is sent.
pub const TOO_SHORT: &str = "Type at least 3 characters";
/// The help text (overlay "?" tooltip, viewer empty state; FR-023).
pub const HELP: &str = "History keeps the text sessions printed, for 30 days, on each host \
only. Known key values and common token formats are replaced; anything else a program prints \
is kept as shown. Agent transcripts are read where the agents store them and never changed.";
/// The key hint under the results (Cmd on macOS).
pub const KEY_HINT: &str = if cfg!(target_os = "macos") {
    "↑↓ select · ↵ open · ⌥ ↵ open in viewer · ⌘ ↵ resume · Esc close"
} else {
    "↑↓ select · ↵ open · Alt ↵ open in viewer · Ctrl ↵ resume · Esc close"
};

/// The time filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Since {
    #[default]
    Any,
    Day,
    Week,
    Month,
}

impl Since {
    pub const ALL: [Since; 4] = [Since::Any, Since::Day, Since::Week, Since::Month];

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Since::Any => "Any time",
            Since::Day => "Last 24 hours",
            Since::Week => "Last 7 days",
            Since::Month => "Last 30 days",
        }
    }

    /// The `since_ms` filter at `now_ms`.
    #[must_use]
    pub fn since_ms(self, now_ms: u64) -> Option<u64> {
        let days = match self {
            Since::Any => return None,
            Since::Day => 1,
            Since::Week => 7,
            Since::Month => 30,
        };
        Some(now_ms.saturating_sub(days * 86_400_000))
    }
}

/// Tab: all → sessions → transcripts.
#[must_use]
pub fn next_kind(kind: Option<KindFilter>) -> Option<KindFilter> {
    match kind {
        None => Some(KindFilter::Sessions),
        Some(KindFilter::Sessions) => Some(KindFilter::Transcripts),
        Some(KindFilter::Transcripts) => None,
    }
}

/// One session's history only (opened from a pane menu): only its host is searched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OnlySource {
    pub host: String,
    pub source: SourceId,
    /// The chip's "In NAME".
    pub name: String,
}

/// The filters row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filters {
    pub kind: Option<KindFilter>,
    pub since: Since,
    /// The focused pane's project; offered as the "This project" toggle.
    pub project: Option<String>,
    pub this_project: bool,
    pub only: Option<OnlySource>,
}

/// A host in the strip: every host in the sidebar, connected or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostChip {
    pub address: String,
    pub label: String,
    pub connected: bool,
    pub state: Option<HostSearch>,
    /// `history.state`, fetched once per opening.
    pub usage: Option<HistoryState>,
}

impl HostChip {
    /// "label · state" (just the label before any search).
    #[must_use]
    pub fn text(&self) -> String {
        match &self.state {
            Some(s) => format!("{} · {}", self.label, s.text()),
            None if !self.connected => format!("{} · not connected", self.label),
            None => self.label.clone(),
        }
    }

    /// The chip shows the error × mark.
    #[must_use]
    pub fn failed(&self) -> bool {
        matches!(self.state, Some(HostSearch::Error { .. }))
    }

    /// Tooltip / focus text from `history.state`.
    #[must_use]
    pub fn tooltip(&self) -> Option<String> {
        self.usage.as_ref().map(usage_text)
    }

    fn hits(&self) -> (u32, bool) {
        match &self.state {
            Some(
                HostSearch::Done { hits, more }
                | HostSearch::Indexing { hits, more, .. }
                | HostSearch::Paused { hits, more, .. },
            ) => (*hits, *more),
            Some(HostSearch::Unavailable { hits, .. }) => (*hits, false),
            _ => (0, false),
        }
    }

    /// The host cannot search at all (not connected, older Divider).
    fn cannot(&self) -> bool {
        !self.connected
            || matches!(
                self.state,
                Some(HostSearch::NotConnected | HostSearch::NoHistory)
            )
    }
}

fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

/// "History 1.2 GB of 2.0 GB · disk free 1.6 GB · kept 30 days · recording".
#[must_use]
pub fn usage_text(s: &HistoryState) -> String {
    let state = match (s.state, s.paused_reason) {
        (IndexState::Paused, Some(PausedReason::Setting)) => "paused: turned off",
        (IndexState::Paused, _) => "paused: disk almost full",
        (IndexState::Unavailable, _) => "unavailable",
        _ if s.record => "recording",
        _ => "not recording",
    };
    format!(
        "History {} of {} · disk free {} · kept {} days · {state}",
        gb(s.usage.total),
        gb(s.usage.limit),
        gb(s.usage.free),
        s.days
    )
}

/// A row of the result list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResultRow {
    Source {
        host: String,
        source: SourceInfo,
    },
    Hit {
        host: String,
        source: SourceInfo,
        hit: Hit,
    },
    /// "more in this session — open to see all".
    More {
        host: String,
        source: SourceInfo,
        first: Hit,
    },
}

impl ResultRow {
    #[must_use]
    pub fn host(&self) -> &str {
        match self {
            ResultRow::Source { host, .. }
            | ResultRow::Hit { host, .. }
            | ResultRow::More { host, .. } => host,
        }
    }

    #[must_use]
    pub fn source(&self) -> &SourceInfo {
        match self {
            ResultRow::Source { source, .. }
            | ResultRow::Hit { source, .. }
            | ResultRow::More { source, .. } => source,
        }
    }
}

/// The result list, one group per host; `heading` only when more than one host has hits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub heading: Option<String>,
    pub rows: Vec<ResultRow>,
}

/// The overlay's state (data-model.md "Result list": memory only).
#[derive(Debug, Default)]
pub struct SearchModel {
    pub query: String,
    pub filters: Filters,
    hosts: Vec<HostChip>,
    generation: u64,
    due: Option<Instant>,
    sources: HashMap<(String, SourceId), SourceInfo>,
    /// Hits as they arrived, with their host.
    hits: Vec<(String, Hit)>,
}

impl SearchModel {
    /// A model over these hosts (address, label, connected); `query` is the last one of this run.
    #[must_use]
    pub fn new(hosts: Vec<(String, String, bool)>, query: String, filters: Filters) -> Self {
        let hosts = hosts
            .into_iter()
            .map(|(address, label, connected)| HostChip {
                address,
                label,
                connected,
                state: None,
                usage: None,
            })
            .collect();
        SearchModel {
            query,
            filters,
            hosts,
            ..SearchModel::default()
        }
    }

    #[must_use]
    pub fn hosts(&self) -> &[HostChip] {
        &self.hosts
    }

    /// The hosts a search goes to: the source's host only when one session is searched.
    #[must_use]
    pub fn targets(&self) -> Vec<&HostChip> {
        self.hosts
            .iter()
            .filter(|h| {
                self.filters
                    .only
                    .as_ref()
                    .is_none_or(|o| o.host == h.address)
            })
            .collect()
    }

    #[must_use]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Under three characters: nothing is sent.
    #[must_use]
    pub fn is_short(&self) -> bool {
        self.query.trim().chars().count() < h::MIN_QUERY_CHARS
    }

    /// The query changed: what runs is stale, a search starts after the debounce.
    pub fn edited(&mut self, query: &str, now: Instant) {
        if query == self.query && self.due.is_some() {
            return;
        }
        query.clone_into(&mut self.query);
        self.restart(now + DEBOUNCE);
    }

    /// A filter changed: search again now.
    pub fn refilter(&mut self, now: Instant) {
        self.restart(now);
    }

    fn restart(&mut self, at: Instant) {
        self.generation += 1;
        self.sources.clear();
        self.hits.clear();
        for h in &mut self.hosts {
            h.state = None;
        }
        self.due = Some(at);
    }

    /// When the pending search starts.
    #[must_use]
    pub fn due(&self) -> Option<Instant> {
        self.due
    }

    /// At `now`, the parameters of the search to start (and its generation), once the debounce
    /// passed and the query is long enough.
    pub fn poll(&mut self, now: Instant, now_ms: u64) -> Option<(u64, SearchParams)> {
        if self.due.is_none_or(|d| now < d) {
            return None;
        }
        self.due = None;
        if self.is_short() {
            return None;
        }
        Some((self.generation, self.params(now_ms)))
    }

    /// The search parameters of the current query and filters.
    #[must_use]
    pub fn params(&self, now_ms: u64) -> SearchParams {
        let mut p = SearchParams::new(self.query.trim());
        let f = &self.filters;
        p.filters.kind = f.kind;
        p.filters.since_ms = f.since.since_ms(now_ms);
        if f.this_project {
            p.filters.project.clone_from(&f.project);
        }
        p.filters.source = f.only.as_ref().map(|o| o.source.clone());
        p
    }

    /// An event of search `generation` from `host`; older searches are ignored.
    pub fn apply(&mut self, generation: u64, host: &str, event: HostEvent) {
        if generation != self.generation {
            return;
        }
        match event {
            HostEvent::State(s) => {
                if let Some(chip) = self.hosts.iter_mut().find(|h| h.address == host) {
                    chip.state = Some(s);
                }
            }
            HostEvent::Source(s) => {
                self.sources.insert((host.to_owned(), s.id.clone()), s);
            }
            HostEvent::Hit(hit) => self.hits.push((host.to_owned(), hit)),
        }
    }

    /// `history.state` of `host`.
    pub fn set_usage(&mut self, host: &str, state: HistoryState) {
        if let Some(chip) = self.hosts.iter_mut().find(|h| h.address == host) {
            chip.usage = Some(state);
        }
    }

    /// The result list: host → source → hits, each level newest first (stable for equal times).
    #[must_use]
    pub fn groups(&self) -> Vec<Group> {
        // host → source → hit indexes, in arrival order.
        type BySource<'a> = Vec<(&'a SourceId, Vec<usize>)>;
        let mut by_host: Vec<(&str, BySource)> = Vec::new();
        for (i, (host, hit)) in self.hits.iter().enumerate() {
            if !self
                .sources
                .contains_key(&(host.clone(), hit.source.clone()))
            {
                continue;
            }
            let hi = match by_host.iter().position(|(h, _)| *h == host.as_str()) {
                Some(hi) => hi,
                None => {
                    by_host.push((host, Vec::new()));
                    by_host.len() - 1
                }
            };
            let sources = &mut by_host[hi].1;
            match sources.iter_mut().find(|(s, _)| **s == hit.source) {
                Some((_, hits)) => hits.push(i),
                None => sources.push((&hit.source, vec![i])),
            }
        }
        let ts = |i: &usize| self.hits[*i].1.ts_ms;
        let newest = |hits: &[usize]| hits.iter().map(ts).max().unwrap_or(0);
        for (_, sources) in &mut by_host {
            for (_, hits) in sources.iter_mut() {
                hits.sort_by_key(|i| std::cmp::Reverse(ts(i)));
            }
            sources.sort_by_key(|(_, hits)| std::cmp::Reverse(newest(hits)));
        }
        by_host.sort_by_key(|(_, sources)| {
            std::cmp::Reverse(sources.iter().map(|(_, h)| newest(h)).max().unwrap_or(0))
        });
        let headed = by_host.len() > 1;
        by_host
            .into_iter()
            .map(|(host, sources)| {
                let label = self
                    .hosts
                    .iter()
                    .find(|h| h.address == host)
                    .map_or_else(|| host.to_owned(), |h| h.label.clone());
                let mut rows = Vec::new();
                for (id, hits) in sources {
                    let source = self.sources[&(host.to_owned(), id.clone())].clone();
                    rows.push(ResultRow::Source {
                        host: host.to_owned(),
                        source: source.clone(),
                    });
                    let more = hits.iter().any(|i| self.hits[*i].1.source_more);
                    for i in &hits {
                        rows.push(ResultRow::Hit {
                            host: host.to_owned(),
                            source: source.clone(),
                            hit: self.hits[*i].1.clone(),
                        });
                    }
                    if more {
                        rows.push(ResultRow::More {
                            host: host.to_owned(),
                            source,
                            first: self.hits[hits[0]].1.clone(),
                        });
                    }
                }
                Group {
                    heading: headed.then(|| label.to_uppercase()),
                    rows,
                }
            })
            .collect()
    }

    /// The first hit of `source` on `host` in the list (opening a source row).
    #[must_use]
    pub fn first_hit(&self, host: &str, source: &SourceId) -> Option<&Hit> {
        self.hits
            .iter()
            .filter(|(h, hit)| h == host && hit.source == *source)
            .map(|(_, hit)| hit)
            .max_by_key(|hit| hit.ts_ms)
    }

    /// "N hits · M hosts" or "N+ hits (limit reached)"; empty before results.
    #[must_use]
    pub fn footer(&self) -> String {
        if self.is_short() {
            return String::new();
        }
        let shown = self.hits.len();
        let more = self.hosts.iter().any(|h| h.hits().1);
        let hosts = self
            .targets()
            .iter()
            .filter(|h| h.hits().0 > 0)
            .count()
            .max(usize::from(shown > 0));
        if more {
            return format!("{shown}+ hits (limit reached)");
        }
        let s = |n: usize| if n == 1 { "" } else { "s" };
        format!("{shown} hit{} · {hosts} host{}", s(shown), s(hosts))
    }

    /// The result area's text when there is nothing to list.
    #[must_use]
    pub fn empty_text(&self) -> String {
        if self.is_short() {
            return TOO_SHORT.into();
        }
        let targets = self.targets();
        if !targets.is_empty() && targets.iter().all(|h| h.cannot()) {
            return "No host can search right now".into();
        }
        let searching = targets
            .iter()
            .any(|h| !h.cannot() && h.state.as_ref().is_none_or(|s| !s.is_final()));
        if searching {
            return "Searching…".into();
        }
        let n = targets.iter().filter(|h| !h.cannot()).count();
        format!("No matches on {n} host{}", if n == 1 { "" } else { "s" })
    }
}

/// How a row was confirmed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gesture {
    /// Enter.
    Open,
    /// Alt+Enter.
    Viewer,
    /// Ctrl+Enter (Cmd+Enter on macOS).
    Resume,
}

/// What confirming a row does (contracts/desktop.md "Opening a hit").
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Open {
    /// Open the live session's pane; with `locate`, jump to that recorded line.
    Pane {
        host: String,
        session: u64,
        locate: Option<Locate>,
    },
    /// A viewer card on `source`, centred on `target`.
    Viewer {
        host: String,
        source: SourceId,
        target: Option<u64>,
    },
    /// Start a new session with the transcript's resume command.
    Resume { host: String, resume: Resume },
    /// Resume an ended session's linked transcript (its `resume` is read first).
    ResumeLinked { host: String, transcript: SourceId },
    /// Nothing to do, with the reason shown.
    Refused(&'static str),
}

/// A line to find in a live session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Locate {
    /// The recorded line, and where the viewer opens when it cannot be found.
    pub source: SourceId,
    pub pos: u64,
    /// The line's text (to find its row) and the query (to highlight).
    pub needle: String,
    pub query: String,
}

/// Why a transcript cannot be resumed (`None`: it can).
#[must_use]
pub fn resume_refusal(source: &SourceInfo) -> Option<&'static str> {
    if source.resume.is_some() {
        return None;
    }
    Some(match source.kind {
        SourceKind::Session if source.transcript.is_none() => {
            "cannot resume: no agent transcript linked"
        }
        SourceKind::Session => return None,
        SourceKind::Transcript if source.parent.is_some() => "cannot resume: sub-agent transcript",
        SourceKind::Transcript => "cannot resume: folder no longer exists",
    })
}

/// The table of contracts/desktop.md "Opening a hit"; `hit` is the confirmed hit (a source row
/// passes its newest hit).
#[must_use]
pub fn open_action(
    host: &str,
    source: &SourceInfo,
    hit: Option<&Hit>,
    query: &str,
    gesture: Gesture,
) -> Open {
    let viewer = || Open::Viewer {
        host: host.to_owned(),
        source: source.id.clone(),
        target: hit.map(|h| h.pos),
    };
    match gesture {
        Gesture::Viewer => viewer(),
        Gesture::Resume => {
            if let Some(why) = resume_refusal(source) {
                return Open::Refused(why);
            }
            match (&source.resume, &source.transcript) {
                (Some(r), _) => Open::Resume {
                    host: host.to_owned(),
                    resume: r.clone(),
                },
                (None, Some(t)) => Open::ResumeLinked {
                    host: host.to_owned(),
                    transcript: t.clone(),
                },
                (None, None) => Open::Refused("cannot resume this source"),
            }
        }
        Gesture::Open => match (source.kind, source.live_session) {
            (SourceKind::Session, Some(session)) => Open::Pane {
                host: host.to_owned(),
                session,
                locate: hit.filter(|h| !h.on_screen).map(|h| Locate {
                    source: source.id.clone(),
                    pos: h.pos,
                    needle: h.text.trim_matches('…').to_owned(),
                    query: query.trim().to_owned(),
                }),
            },
            _ => viewer(),
        },
    }
}

/// The gutter of a hit row: line number, `#57 you`, or "on screen".
#[must_use]
pub fn hit_gutter(hit: &Hit) -> String {
    if hit.on_screen {
        return "on screen".into();
    }
    match hit.role {
        Some(role) => format!("#{} {}", hit.pos, role_word(role)),
        None => hit.pos.to_string(),
    }
}

fn role_word(role: Role) -> &'static str {
    match role {
        Role::User => "you",
        Role::Agent => "agent",
        Role::Tool => "tool",
    }
}

/// Line 2 of a source row: host · agent · "live" / "ended 2h ago" / "transcript".
#[must_use]
pub fn source_detail(host_label: &str, s: &SourceInfo, now_ms: u64) -> String {
    let mut parts = vec![host_label.to_owned()];
    if let Some(agent) = s.agent.as_deref().filter(|a| !a.is_empty()) {
        parts.push(agent.to_owned());
    }
    parts.push(source_phrase(s, now_ms));
    parts.join(" · ")
}

/// "live", "ended 2h ago", "transcript", "sub-agent transcript".
#[must_use]
pub fn source_phrase(s: &SourceInfo, now_ms: u64) -> String {
    match s.kind {
        SourceKind::Transcript if s.parent.is_some() => "sub-agent transcript".into(),
        SourceKind::Transcript => "transcript".into(),
        SourceKind::Session if s.live_session.is_some() => {
            if s.record == Some(false) {
                "live · not recording".into()
            } else {
                "live".into()
            }
        }
        SourceKind::Session => match s.ended_ms {
            Some(t) => format!("ended {} ago", h::short_ago(now_ms.saturating_sub(t))),
            None => "ended".into(),
        },
    }
}

/// The age at the right of a source row: time since its last activity.
#[must_use]
pub fn source_age(s: &SourceInfo, now_ms: u64) -> String {
    let at = s.ended_ms.unwrap_or(s.started_ms);
    h::short_ago(now_ms.saturating_sub(at))
}

/// The viewer card's content: plain text, and for each editor line the journal line or message
/// it shows (`None` for gap lines).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewerDoc {
    pub source: SourceInfo,
    pub text: String,
    rows: Vec<Option<u64>>,
    /// The editor line of the target.
    pub target_row: Option<usize>,
    pub more_before: bool,
    pub more_after: bool,
}

impl ViewerDoc {
    /// The text of `history.read`; `target` is the line or message to show.
    #[must_use]
    pub fn new(r: &ReadResult, target: Option<u64>) -> Self {
        let mut lines: Vec<String> = Vec::new();
        let mut rows = Vec::new();
        let mut last = None;
        for l in &r.lines {
            if r.source.kind == SourceKind::Session {
                for m in r.marks.iter().filter(|m| m.line == l.pos) {
                    if let Some(t) = h::mark_text(m.kind, &m.value) {
                        lines.push(t.to_owned());
                        rows.push(None);
                    }
                }
                lines.push(l.text.clone());
                rows.push(Some(l.pos));
            } else {
                if last != Some(l.pos) {
                    let role = l.role.map_or("", role_word);
                    lines.push(format!("#{} · {role} · {}", l.pos, h::clock_utc(l.ts_ms)));
                    rows.push(Some(l.pos));
                    last = Some(l.pos);
                }
                for t in l.text.lines() {
                    lines.push(t.to_owned());
                    rows.push(Some(l.pos));
                }
            }
        }
        let target_row = target.and_then(|t| rows.iter().position(|p| *p == Some(t)));
        ViewerDoc {
            source: r.source.clone(),
            text: lines.join("\n"),
            rows,
            target_row,
            more_before: r.more_before,
            more_after: r.more_after,
        }
    }

    /// The first and last line (message) shown.
    #[must_use]
    pub fn span(&self) -> Option<(u64, u64)> {
        let mut it = self.rows.iter().flatten();
        let first = *it.next()?;
        Some((
            first,
            self.rows.iter().flatten().last().copied().unwrap_or(first),
        ))
    }

    /// The journal line (message) of editor line `row`: its own, else the next shown one.
    #[must_use]
    pub fn pos_at(&self, row: usize) -> Option<u64> {
        let from = row.min(self.rows.len().saturating_sub(1));
        self.rows
            .get(from..)?
            .iter()
            .flatten()
            .next()
            .or_else(|| self.rows[..from].iter().flatten().last())
            .copied()
    }

    /// "line 1234 of 5678" / "message 57 of 210" for the editor line `row`.
    #[must_use]
    pub fn position_text(&self, row: usize) -> String {
        let Some(pos) = self.pos_at(row) else {
            return String::new();
        };
        let word = match self.source.kind {
            SourceKind::Session => "line",
            SourceKind::Transcript => "message",
        };
        format!("{word} {pos} of {}", self.source.last_pos.max(pos))
    }

    /// The read of the window before the shown one (`from`, `count`, the line to keep in view).
    #[must_use]
    pub fn earlier(&self) -> Option<(u64, u32, u64)> {
        let (first, _) = self.span().filter(|_| self.more_before)?;
        Some((
            first.saturating_sub(u64::from(VIEW_WINDOW)),
            VIEW_WINDOW * 2,
            first,
        ))
    }

    /// The read of the window after the shown one.
    #[must_use]
    pub fn later(&self) -> Option<(u64, u32, u64)> {
        let (_, last) = self.span().filter(|_| self.more_after)?;
        Some((
            last.saturating_sub(u64::from(VIEW_WINDOW)),
            VIEW_WINDOW * 2,
            last,
        ))
    }

    /// Byte range (in the whole text, as the editor's selection takes it) of the first match of
    /// `query` on the target line, else the target line itself.
    #[must_use]
    pub fn target_range(&self, query: &str) -> Option<std::ops::Range<usize>> {
        let row = self.target_row?;
        let start: usize = self.text.split('\n').take(row).map(|l| l.len() + 1).sum();
        let line = self.text.split('\n').nth(row)?;
        let (a, b) = h::find(line, query, 1)
            .first()
            .map_or((0, line.len()), |&(a, b)| (a as usize, b as usize));
        Some(start + a..start + b)
    }
}

/// `text` cut at the match `ranges` (byte ranges from the daemon): (range, is a match), in order.
/// Ranges that overlap, run backwards or split a character are ignored.
#[must_use]
pub fn spans(text: &str, ranges: &[(u32, u32)]) -> Vec<(std::ops::Range<usize>, bool)> {
    let mut out = Vec::new();
    let mut at = 0;
    for &(a, b) in ranges {
        let (a, b) = (a as usize, b as usize);
        if a < at
            || b <= a
            || b > text.len()
            || !text.is_char_boundary(a)
            || !text.is_char_boundary(b)
        {
            continue;
        }
        if a > at {
            out.push((at..a, false));
        }
        out.push((a..b, true));
        at = b;
    }
    if at < text.len() {
        out.push((at..text.len(), false));
    }
    out
}

/// Where to read a source for the viewer: `VIEW_WINDOW` before the target.
#[must_use]
pub fn read_window(target: Option<u64>) -> (u64, u32) {
    (
        target.map_or(0, |t| t.saturating_sub(u64::from(VIEW_WINDOW))),
        VIEW_WINDOW * 2,
    )
}

/// The located row (`rows_from_end` rows above the terminal's last row) and the viewport offset
/// that centres it; `None` when this terminal's scrollback does not reach it.
#[must_use]
pub fn centred_offset(
    total_rows: usize,
    viewport_rows: usize,
    rows_from_end: u32,
) -> Option<(usize, usize)> {
    let back = usize::try_from(rows_from_end).ok()?;
    let target = total_rows.checked_sub(1)?.checked_sub(back)?;
    let max = total_rows.saturating_sub(viewport_rows);
    Some((target, target.saturating_sub(viewport_rows / 2).min(max)))
}

/// The cells to highlight on the visible `rows`: the first match of `query` on the logical line
/// holding `needle` nearest to row `estimate` (whole line when the query is not on it), as
/// (column, row) of the first and last cell; `None` when no visible row holds the line.
#[must_use]
pub fn match_cells(
    rows: &[Arc<TerminalRow>],
    estimate: usize,
    needle: &str,
    query: &str,
) -> Option<((u16, u16), (u16, u16))> {
    let texts: Vec<&str> = rows.iter().map(|r| &*r.text).collect();
    let wrapped: Vec<bool> = rows.iter().map(|r| r.soft_wrapped).collect();
    let first =
        divider_client::history::nearest_row(&texts, &wrapped, estimate, needle, rows.len())?;
    // The logical line from `first`, and where each row starts in it.
    let mut joined = String::new();
    let mut starts = Vec::new();
    let mut r = first;
    loop {
        starts.push((r, joined.len()));
        joined.push_str(texts[r]);
        if !wrapped[r] || r + 1 >= rows.len() {
            break;
        }
        r += 1;
    }
    let (a, b) = h::find(&joined, query, 1)
        .first()
        .map_or((0, joined.trim_end().len().max(1)), |&(a, b)| {
            (a as usize, b as usize)
        });
    let cell_at = |offset: usize, last: bool| -> Option<(u16, u16)> {
        let &(row, base) = starts.iter().rev().find(|(_, base)| *base <= offset)?;
        let local = offset - base;
        let cells = &rows[row].cells;
        let cell = cells
            .iter()
            .find(|c| {
                !c.spacer && c.text.start <= local && local < c.text.end.max(c.text.start + 1)
            })
            .or_else(|| cells.iter().rev().find(|c| !c.spacer))?;
        let column = if last {
            cell.column + u16::from(cell.width.max(1)) - 1
        } else {
            cell.column
        };
        Some((column, u16::try_from(row).ok()?))
    };
    Some((
        cell_at(a, false)?,
        cell_at(b.saturating_sub(1).max(a), true)?,
    ))
}

/// The forget confirmation's body.
#[must_use]
pub fn forget_body(name: &str, host_label: &str) -> String {
    format!(
        "Divider deletes everything it recorded from {name} on {host_label}. The session keeps \
         running. This cannot be undone."
    )
}

/// The message when `session.record` is refused because the host turned recording off.
#[must_use]
pub fn history_off_text(host_label: &str) -> String {
    format!("Recording is turned off on {host_label}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::frame::CellSpan;
    use divider_client::history::{Mark, MarkKind, ReadLine, SearchEnd};

    fn source(id: &str, kind: SourceKind, live: Option<u64>) -> SourceInfo {
        SourceInfo {
            id: SourceId::parse(id).unwrap(),
            kind,
            agent: None,
            name: "shell".into(),
            cwd: None,
            project: None,
            started_ms: 0,
            ended_ms: None,
            end_reason: None,
            exit_code: None,
            live_session: live,
            record: None,
            last_pos: 0,
            first_pos: 1,
            resume: None,
            transcript: None,
            parent: None,
        }
    }

    const S1: &str = "s:0123456789abcdef-1";
    const S2: &str = "s:0123456789abcdef-2";

    fn hit(src: &str, pos: u64, ts_ms: u64) -> Hit {
        Hit {
            source: SourceId::parse(src).unwrap(),
            pos,
            part: 0,
            ts_ms,
            role: None,
            text: format!("line {pos} marker"),
            ranges: vec![],
            on_screen: false,
            source_more: false,
        }
    }

    fn model() -> SearchModel {
        SearchModel::new(
            vec![
                ("a".into(), "Alpha".into(), true),
                ("b".into(), "Beta".into(), true),
            ],
            String::new(),
            Filters::default(),
        )
    }

    #[test]
    fn short_queries_send_nothing_and_the_debounce_holds_the_search() {
        let mut m = model();
        let t = Instant::now();
        m.edited("ab", t);
        assert_eq!(m.poll(t + DEBOUNCE, 0), None);
        assert_eq!(m.empty_text(), TOO_SHORT);
        m.edited("abc", t);
        assert_eq!(m.poll(t + Duration::from_millis(100), 0), None, "debounce");
        let (g, p) = m.poll(t + DEBOUNCE, 0).expect("starts");
        assert_eq!((g, p.query.as_str()), (m.generation(), "abc"));
        assert_eq!(m.poll(t + DEBOUNCE * 2, 0), None, "starts once");
    }

    #[test]
    fn a_new_query_drops_the_old_results() {
        let mut m = model();
        let t = Instant::now();
        m.edited("abc", t);
        let (g, _) = m.poll(t + DEBOUNCE, 0).unwrap();
        m.apply(
            g,
            "a",
            HostEvent::Source(source(S1, SourceKind::Session, None)),
        );
        m.apply(g, "a", HostEvent::Hit(hit(S1, 1, 10)));
        assert_eq!(m.groups().len(), 1);
        m.edited("abcd", t);
        m.apply(g, "a", HostEvent::Hit(hit(S1, 2, 20)));
        assert!(m.groups().is_empty(), "stale events ignored");
    }

    #[test]
    fn two_hosts_merge_newest_first_with_headers() {
        let mut m = model();
        let t = Instant::now();
        m.edited("marker", t);
        let (g, _) = m.poll(t + DEBOUNCE, 0).unwrap();
        m.apply(
            g,
            "a",
            HostEvent::Source(source(S1, SourceKind::Session, None)),
        );
        m.apply(g, "a", HostEvent::Hit(hit(S1, 1, 10)));
        m.apply(
            g,
            "b",
            HostEvent::Source(source(S1, SourceKind::Session, None)),
        );
        m.apply(
            g,
            "b",
            HostEvent::Source(source(S2, SourceKind::Session, None)),
        );
        m.apply(g, "b", HostEvent::Hit(hit(S1, 5, 20)));
        m.apply(g, "b", HostEvent::Hit(hit(S2, 7, 30)));
        m.apply(g, "b", HostEvent::Hit(hit(S1, 6, 25)));
        let groups = m.groups();
        assert_eq!(
            groups.iter().map(|g| g.heading.clone()).collect::<Vec<_>>(),
            [Some("BETA".to_owned()), Some("ALPHA".to_owned())]
        );
        let b: Vec<String> = groups[0]
            .rows
            .iter()
            .map(|r| match r {
                ResultRow::Source { source, .. } => format!("S{}", source.id),
                ResultRow::Hit { hit, .. } => hit.pos.to_string(),
                ResultRow::More { .. } => "more".into(),
            })
            .collect();
        assert_eq!(
            b,
            [
                format!("S{S2}"),
                "7".into(),
                format!("S{S1}"),
                "6".into(),
                "5".into()
            ]
        );
        // One host with hits: no heading.
        let mut one = model();
        one.edited("marker", t);
        let (g, _) = one.poll(t + DEBOUNCE, 0).unwrap();
        one.apply(
            g,
            "a",
            HostEvent::Source(source(S1, SourceKind::Session, None)),
        );
        one.apply(g, "a", HostEvent::Hit(hit(S1, 1, 10)));
        assert_eq!(one.groups()[0].heading, None);
    }

    #[test]
    fn a_capped_source_gets_a_more_row() {
        let mut m = model();
        let t = Instant::now();
        m.edited("marker", t);
        let (g, _) = m.poll(t + DEBOUNCE, 0).unwrap();
        m.apply(
            g,
            "a",
            HostEvent::Source(source(S1, SourceKind::Session, None)),
        );
        let mut x = hit(S1, 3, 10);
        x.source_more = true;
        m.apply(g, "a", HostEvent::Hit(x));
        assert!(matches!(
            m.groups()[0].rows.last(),
            Some(ResultRow::More { .. })
        ));
    }

    #[test]
    fn host_states_render_for_every_variant() {
        let mut m = SearchModel::new(
            vec![
                ("a".into(), "vps".into(), true),
                ("b".into(), "gpu".into(), false),
            ],
            String::new(),
            Filters::default(),
        );
        assert_eq!(m.hosts()[1].text(), "gpu · not connected");
        let t = Instant::now();
        m.edited("marker", t);
        let (g, _) = m.poll(t + DEBOUNCE, 0).unwrap();
        for (state, text) in [
            (HostSearch::Searching, "vps · searching…"),
            (
                HostSearch::Done {
                    hits: 12,
                    more: false,
                },
                "vps · 12 hits",
            ),
            (
                HostSearch::Indexing {
                    hits: 1,
                    more: false,
                    pct: 42,
                },
                "vps · 1 hit · indexing 42 %",
            ),
            (
                HostSearch::Paused {
                    hits: 0,
                    more: false,
                    reason: PausedReason::Disk,
                },
                "vps · 0 hits · paused: disk almost full",
            ),
            (HostSearch::NoHistory, "vps · older Divider: no history"),
            (
                HostSearch::Error {
                    message: "boom".into(),
                },
                "vps · boom",
            ),
        ] {
            m.apply(g, "a", HostEvent::State(state));
            assert_eq!(m.hosts()[0].text(), text);
        }
        assert!(m.hosts()[0].failed());
        m.apply(g, "a", HostEvent::State(HostSearch::NoHistory));
        m.apply(g, "b", HostEvent::State(HostSearch::NotConnected));
        assert_eq!(m.empty_text(), "No host can search right now");
        m.apply(
            g,
            "a",
            HostEvent::State(HostSearch::Done {
                hits: 0,
                more: false,
            }),
        );
        assert_eq!(m.empty_text(), "No matches on 1 host");
    }

    #[test]
    fn footer_counts_and_limit() {
        let mut m = model();
        let t = Instant::now();
        m.edited("marker", t);
        let (g, _) = m.poll(t + DEBOUNCE, 0).unwrap();
        m.apply(
            g,
            "a",
            HostEvent::Source(source(S1, SourceKind::Session, None)),
        );
        m.apply(g, "a", HostEvent::Hit(hit(S1, 1, 10)));
        m.apply(
            g,
            "a",
            HostEvent::State(HostSearch::from_end(&SearchEnd {
                hits: 1,
                more: false,
                elapsed_ms: 1,
                state: IndexState::Idle,
                progress: None,
                note: None,
            })),
        );
        assert_eq!(m.footer(), "1 hit · 1 host");
        m.apply(
            g,
            "b",
            HostEvent::State(HostSearch::Done {
                hits: 100,
                more: true,
            }),
        );
        assert_eq!(m.footer(), "1+ hits (limit reached)");
    }

    #[test]
    fn filters_reach_the_params_and_one_session_searches_one_host() {
        let mut m = model();
        m.query = "marker".into();
        m.filters = Filters {
            kind: Some(KindFilter::Sessions),
            since: Since::Day,
            project: Some("divider".into()),
            this_project: true,
            only: Some(OnlySource {
                host: "b".into(),
                source: SourceId::parse(S1).unwrap(),
                name: "shell".into(),
            }),
        };
        let p = m.params(100 * 86_400_000);
        assert_eq!(p.filters.kind, Some(KindFilter::Sessions));
        assert_eq!(p.filters.since_ms, Some(99 * 86_400_000));
        assert_eq!(p.filters.project.as_deref(), Some("divider"));
        assert_eq!(p.filters.source, Some(SourceId::parse(S1).unwrap()));
        assert_eq!(m.targets().len(), 1);
        assert_eq!(m.targets()[0].address, "b");
        assert_eq!(next_kind(None), Some(KindFilter::Sessions));
        assert_eq!(next_kind(Some(KindFilter::Transcripts)), None);
    }

    #[test]
    fn opening_follows_the_contract_table() {
        let live = source(S1, SourceKind::Session, Some(4));
        let mut x = hit(S1, 9, 1);
        x.text = "…the marker…".into();
        match open_action("vps", &live, Some(&x), " marker ", Gesture::Open) {
            Open::Pane {
                session: 4,
                locate: Some(l),
                ..
            } => {
                assert_eq!(
                    (l.pos, l.needle.as_str(), l.query.as_str()),
                    (9, "the marker", "marker")
                );
            }
            other => panic!("{other:?}"),
        }
        x.on_screen = true;
        assert!(matches!(
            open_action("vps", &live, Some(&x), "m", Gesture::Open),
            Open::Pane { locate: None, .. }
        ));
        assert!(matches!(
            open_action("vps", &live, Some(&x), "m", Gesture::Viewer),
            Open::Viewer {
                target: Some(9),
                ..
            }
        ));
        let ended = source(S2, SourceKind::Session, None);
        assert!(matches!(
            open_action("vps", &ended, None, "m", Gesture::Open),
            Open::Viewer { .. }
        ));
        assert_eq!(
            open_action("vps", &ended, None, "m", Gesture::Resume),
            Open::Refused("cannot resume: no agent transcript linked")
        );
        let mut linked = ended.clone();
        linked.transcript = Some(SourceId::parse("t:/home/u/.claude/x.jsonl").unwrap());
        assert!(matches!(
            open_action("vps", &linked, None, "m", Gesture::Resume),
            Open::ResumeLinked { .. }
        ));
        let mut t = source("t:/home/u/.claude/x.jsonl", SourceKind::Transcript, None);
        assert_eq!(
            resume_refusal(&t),
            Some("cannot resume: folder no longer exists")
        );
        t.parent = Some(SourceId::parse("t:/home/u/.claude/p.jsonl").unwrap());
        assert_eq!(
            open_action("vps", &t, None, "m", Gesture::Resume),
            Open::Refused("cannot resume: sub-agent transcript")
        );
        t.resume = Some(Resume {
            argv: vec!["claude".into(), "--resume".into()],
            cwd: "/w".into(),
        });
        assert!(matches!(
            open_action("vps", &t, None, "m", Gesture::Resume),
            Open::Resume { .. }
        ));
        assert!(matches!(
            open_action("vps", &t, None, "m", Gesture::Open),
            Open::Viewer { .. }
        ));
    }

    #[test]
    fn viewer_gap_lines_and_position_text() {
        let mut s = source(S1, SourceKind::Session, None);
        s.last_pos = 5678;
        let line = |pos: u64, text: &str| ReadLine {
            pos,
            part: 0,
            ts_ms: 0,
            role: None,
            text: text.into(),
        };
        let r = ReadResult {
            source: s,
            lines: vec![line(1233, "before"), line(1234, "the marker here")],
            marks: vec![Mark {
                line: 1234,
                kind: MarkKind::Gap,
                value: "not_recording".into(),
            }],
            more_before: true,
            more_after: false,
        };
        let doc = ViewerDoc::new(&r, Some(1234));
        assert_eq!(doc.text, "before\n──── not recorded ────\nthe marker here");
        assert_eq!(doc.target_row, Some(2));
        assert_eq!(doc.position_text(2), "line 1234 of 5678");
        assert_eq!(
            doc.position_text(1),
            "line 1234 of 5678",
            "gap row: next line"
        );
        assert_eq!(doc.position_text(0), "line 1233 of 5678");
        let range = doc.target_range("MARKER").unwrap();
        assert_eq!(&doc.text[range], "marker");
        assert_eq!(doc.earlier(), Some((233, 2000, 1233)));
        assert_eq!(doc.later(), None);
    }

    #[test]
    fn spans_cut_at_valid_ranges_only() {
        let text = "żółw marker żółw";
        let m = text.find("marker").unwrap();
        let parts = spans(text, &[(m as u32, (m + 6) as u32), (1, 2), (99, 100)]);
        let shown: Vec<(&str, bool)> = parts
            .iter()
            .map(|(r, hit)| (&text[r.clone()], *hit))
            .collect();
        assert_eq!(
            shown,
            [("żółw ", false), ("marker", true), (" żółw", false)]
        );
    }

    #[test]
    fn viewer_transcript_messages_get_headers() {
        let mut s = source("t:/home/u/.claude/x.jsonl", SourceKind::Transcript, None);
        s.last_pos = 210;
        let r = ReadResult {
            source: s,
            lines: vec![
                ReadLine {
                    pos: 57,
                    part: 0,
                    ts_ms: 14 * 3_600_000 + 3 * 60_000,
                    role: Some(Role::Agent),
                    text: "one\ntwo".into(),
                },
                ReadLine {
                    pos: 57,
                    part: 1,
                    ts_ms: 0,
                    role: Some(Role::Agent),
                    text: "three".into(),
                },
            ],
            marks: vec![],
            more_before: false,
            more_after: false,
        };
        let doc = ViewerDoc::new(&r, Some(57));
        assert_eq!(doc.text, "#57 · agent · 14:03\none\ntwo\nthree");
        assert_eq!(doc.target_row, Some(0));
        assert_eq!(doc.position_text(3), "message 57 of 210");
    }

    #[test]
    fn centred_offset_reaches_only_kept_rows() {
        // 100 rows, 20 visible: the row 10 above the last one is row 89.
        assert_eq!(centred_offset(100, 20, 10), Some((89, 79)));
        assert_eq!(centred_offset(100, 20, 90), Some((9, 0)));
        assert_eq!(
            centred_offset(100, 20, 0),
            Some((99, 80)),
            "clamped to the bottom"
        );
        assert_eq!(
            centred_offset(100, 20, 100),
            None,
            "older than the scrollback"
        );
        assert_eq!(centred_offset(0, 20, 0), None);
    }

    fn row(text: &str, wrapped: bool) -> Arc<TerminalRow> {
        let cells: Vec<CellSpan> = text
            .char_indices()
            .enumerate()
            .map(|(col, (i, c))| CellSpan {
                text: i..i + c.len_utf8(),
                column: u16::try_from(col).unwrap(),
                width: 1,
                spacer: false,
                hyperlink: None,
            })
            .collect();
        Arc::new(TerminalRow {
            text: text.into(),
            cells: cells.into(),
            soft_wrapped: wrapped,
            ..TerminalRow::default()
        })
    }

    #[test]
    fn match_cells_finds_the_query_on_the_nearest_line_even_when_wrapped() {
        let rows = vec![
            row("prompt $ ls    ", false),
            row("an old marker  ", false),
            row("other text     ", false),
            row("abc the mar", true),
            row("ker tail       ", false),
        ];
        // Nearest to row 4: the wrapped line starting at row 3; the match spans both rows.
        assert_eq!(
            match_cells(&rows, 4, "abc the marker tail", "marker"),
            Some(((8, 3), (2, 4)))
        );
        assert_eq!(
            match_cells(&rows, 1, "an old marker", "MARKER"),
            Some(((7, 1), (12, 1)))
        );
        assert_eq!(match_cells(&rows, 1, "nowhere at all", "marker"), None);
    }
}
