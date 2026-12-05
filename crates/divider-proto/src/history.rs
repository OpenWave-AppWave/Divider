//! Session history search (spec 019 contracts/protocol.md, data-model.md
//! "Wire"): the `history.search` stream's params and NDJSON lines, the
//! `history.*` / `session.record` methods' params and results, source ids,
//! and the one case fold shared by the daemon's verifier and every client's
//! highlighter. Every object ignores unknown fields.

use std::fmt;

use serde::{Deserialize, Serialize};

pub const STREAM_HISTORY_SEARCH: &str = "history.search";

pub const MIN_QUERY_CHARS: usize = 3;
pub const MAX_QUERY_BYTES: usize = 256;
pub const DEFAULT_LIMIT: u32 = 100;
pub const MAX_LIMIT: u32 = 1000;
/// Hits of one source per search; the 20th carries `source_more`.
pub const MAX_HITS_PER_SOURCE: u32 = 20;
/// Longest NDJSON line of a search stream.
pub const MAX_LINE_BYTES: usize = 64 * 1024;
/// Characters of a hit's text window.
pub const HIT_CHARS: usize = 400;
/// Match ranges per hit.
pub const MAX_RANGES: usize = 16;
/// `history.read` limits.
pub const MAX_READ_COUNT: u32 = 2000;
pub const MAX_READ_BYTES: usize = 512 * 1024;
/// Longest transcript path and `filters.project`.
pub const MAX_PATH: usize = 4096;
pub const MAX_AGENTS: usize = 8;

/// Case fold of the verifier and the highlighters: per character, its
/// lowercase mapping when that is a single character, else the character.
/// Every character maps to exactly one, so offsets map one to one.
pub fn fold(s: &str) -> String {
    s.chars().map(fold_char).collect()
}

fn fold_char(c: char) -> char {
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

/// Whether `text` contains `query` under [`fold`] (`query` already folded).
pub fn contains_folded(text: &str, folded_query: &str) -> bool {
    !folded_query.is_empty() && fold(text).contains(folded_query)
}

/// UTF-8 byte ranges (into `text`) of every non-overlapping match of
/// `query` under [`fold`], at most `max`.
pub fn find(text: &str, query: &str, max: usize) -> Vec<(u32, u32)> {
    let q = fold(query);
    if q.is_empty() || max == 0 {
        return Vec::new();
    }
    // (folded offset, original offset) of every character, plus the ends.
    let mut map = Vec::with_capacity(text.len() + 1);
    let mut folded = String::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        map.push((folded.len(), i));
        folded.push(fold_char(c));
    }
    map.push((folded.len(), text.len()));
    let orig = |f: usize| {
        let i = map.partition_point(|&(fo, _)| fo < f);
        map[i].1 as u32
    };
    folded
        .match_indices(&q)
        .take(max)
        .map(|(at, m)| (orig(at), orig(at + m.len())))
        .collect()
}

/// The text shown for a hit: `text` itself when it has at most
/// [`HIT_CHARS`] characters, else a window of that many around the first
/// match with `…` at cut ends; with the match ranges inside it.
pub fn hit_window(text: &str, query: &str) -> (String, Vec<(u32, u32)>) {
    let chars = text.chars().count();
    if chars <= HIT_CHARS {
        return (text.to_owned(), find(text, query, MAX_RANGES));
    }
    let first = find(text, query, 1).first().map_or(0, |r| r.0 as usize);
    let first_char = text[..first].chars().count();
    let start = first_char
        .saturating_sub(HIT_CHARS / 4)
        .min(chars - HIT_CHARS);
    let end = start + HIT_CHARS;
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(text.chars().skip(start).take(end - start));
    if end < chars {
        out.push('…');
    }
    let ranges = find(&out, query, MAX_RANGES);
    (out, ranges)
}

/// A history source (data-model.md SourceId): `s:<lineage>-<id>` for a
/// session journal, `t:<absolute path>` for an agent transcript.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SourceId(String);

impl SourceId {
    pub fn session(lineage: &str, id: u64) -> SourceId {
        SourceId(format!("s:{lineage}-{id}"))
    }

    pub fn transcript(path: &str) -> Result<SourceId, String> {
        SourceId::parse(&format!("t:{path}"))
    }

    pub fn parse(s: &str) -> Result<SourceId, String> {
        let bad = || format!("bad history source {s:?}");
        if let Some(rest) = s.strip_prefix("s:") {
            let (lineage, id) = rest.split_once('-').ok_or_else(bad)?;
            let hex = lineage.len() == 16 && lineage.bytes().all(|b| b.is_ascii_hexdigit());
            let num = !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit());
            if !hex || !num || id.parse::<u64>().is_err() {
                return Err(bad());
            }
        } else if let Some(path) = s.strip_prefix("t:") {
            if path.len() > MAX_PATH || !is_absolute(path) || path.contains('\0') {
                return Err(bad());
            }
        } else {
            return Err(bad());
        }
        Ok(SourceId(s.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn is_session(&self) -> bool {
        self.0.starts_with("s:")
    }

    /// `(lineage, session id)` of a journal.
    pub fn session_parts(&self) -> Option<(&str, u64)> {
        let (lineage, id) = self.0.strip_prefix("s:")?.split_once('-')?;
        Some((lineage, id.parse().ok()?))
    }

    /// The folder name of a journal: `<lineage>-<id>`.
    pub fn journal_dir(&self) -> Option<&str> {
        self.0.strip_prefix("s:")
    }

    pub fn transcript_path(&self) -> Option<&str> {
        self.0.strip_prefix("t:")
    }
}

/// An absolute path on any host: `/…`, `C:\…`, `C:/…` or `\\…`.
pub fn is_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    path.starts_with('/')
        || path.starts_with("\\\\")
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/'))
}

impl TryFrom<String> for SourceId {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        SourceId::parse(&s)
    }
}

impl From<SourceId> for String {
    fn from(s: SourceId) -> String {
        s.0
    }
}

impl fmt::Display for SourceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// `<source>#<pos>`: a hit reference (CLI, JSON).
pub fn hit_ref(source: &SourceId, pos: u64) -> String {
    format!("{source}#{pos}")
}

/// Parses a hit reference; `None` when `s` has no `#<pos>` suffix.
pub fn parse_ref(s: &str) -> Option<Result<(SourceId, u64), String>> {
    let (source, pos) = s.rsplit_once('#')?;
    let pos = pos.parse::<u64>().ok()?;
    Some(SourceId::parse(source).map(|s| (s, pos)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KindFilter {
    Sessions,
    Transcripts,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchFilters {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<KindFilter>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceId>,
}

/// `StreamOpen` params of `history.search`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchParams {
    pub query: String,
    #[serde(default = "default_limit")]
    pub limit: u32,
    #[serde(default)]
    pub filters: SearchFilters,
}

fn default_limit() -> u32 {
    DEFAULT_LIMIT
}

/// Why a search is refused (contracts/protocol.md "Refusals").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invalid {
    TooShort,
    Bad(String),
}

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Invalid::TooShort => f.write_str("type at least 3 characters"),
            Invalid::Bad(d) => write!(f, "bad search: {d}"),
        }
    }
}

impl SearchParams {
    pub fn new(query: impl Into<String>) -> SearchParams {
        SearchParams {
            query: query.into(),
            limit: DEFAULT_LIMIT,
            filters: SearchFilters::default(),
        }
    }

    /// The trimmed query, after the data-model.md rules.
    pub fn validate(&self) -> Result<&str, Invalid> {
        let q = self.query.trim();
        if q.len() > MAX_QUERY_BYTES {
            return Err(Invalid::Bad(format!(
                "query is longer than {MAX_QUERY_BYTES} bytes"
            )));
        }
        if q.contains('\0') {
            return Err(Invalid::Bad("query contains NUL".into()));
        }
        if q.chars().count() < MIN_QUERY_CHARS {
            return Err(Invalid::TooShort);
        }
        if !(1..=MAX_LIMIT).contains(&self.limit) {
            return Err(Invalid::Bad(format!("limit is 1-{MAX_LIMIT}")));
        }
        let f = &self.filters;
        if f.agent.len() > MAX_AGENTS || f.agent.iter().any(|a| a.is_empty() || a.len() > 64) {
            return Err(Invalid::Bad(format!("agent: at most {MAX_AGENTS} names")));
        }
        if let Some(p) = &f.project
            && (p.len() > MAX_PATH || !is_absolute(p))
        {
            return Err(Invalid::Bad("project must be an absolute folder".into()));
        }
        if let (Some(s), Some(u)) = (f.since_ms, f.until_ms)
            && s > u
        {
            return Err(Invalid::Bad("since is after until".into()));
        }
        Ok(q)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Session,
    Transcript,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    Exited,
    Killed,
    DaemonStopped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Agent,
    Tool,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::User => "user",
            Role::Agent => "agent",
            Role::Tool => "tool",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resume {
    pub argv: Vec<String>,
    pub cwd: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceInfo {
    pub id: SourceId,
    pub kind: SourceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default)]
    pub started_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_reason: Option<EndReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_session: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<bool>,
    #[serde(default)]
    pub last_pos: u64,
    #[serde(default)]
    pub first_pos: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<Resume>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<SourceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<SourceId>,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hit {
    pub source: SourceId,
    pub pos: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub part: u32,
    #[serde(default)]
    pub ts_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    pub text: String,
    #[serde(default)]
    pub ranges: Vec<(u32, u32)>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub on_screen: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub source_more: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IndexState {
    #[default]
    Idle,
    Indexing,
    Paused,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PausedReason {
    Disk,
    Setting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Progress {
    pub done_bytes: u64,
    pub total_bytes: u64,
}

impl Progress {
    pub fn percent(&self) -> u32 {
        if self.total_bytes == 0 {
            return 0;
        }
        (self.done_bytes.min(self.total_bytes) * 100 / self.total_bytes) as u32
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SearchEnd {
    pub hits: u32,
    pub more: bool,
    pub elapsed_ms: u64,
    pub state: IndexState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One NDJSON line of a `history.search` stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchLine {
    Source(SourceInfo),
    Hit(Hit),
    End(SearchEnd),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Usage {
    pub journals: u64,
    pub index: u64,
    pub total: u64,
    pub limit: u64,
    pub free: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Skipped {
    #[serde(default)]
    pub claude: u64,
    #[serde(default)]
    pub codex: u64,
    #[serde(default)]
    pub omp: u64,
}

/// `history.state` result.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HistoryState {
    pub record: bool,
    pub transcripts: bool,
    pub indexer: bool,
    pub state: IndexState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused_reason: Option<PausedReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    pub usage: Usage,
    pub days: u32,
    pub sessions: u32,
    pub transcripts_indexed: u32,
    #[serde(default)]
    pub skipped: Skipped,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_ms: Option<u64>,
    /// Why history is unavailable (folder check, I/O error).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadParams {
    pub source: SourceId,
    #[serde(default)]
    pub from: u64,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadLine {
    pub pos: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub part: u32,
    #[serde(default)]
    pub ts_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<Role>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarkKind {
    Time,
    Gap,
    Cut,
}

/// `gap` values: `not_recording`, `disk`, `lost`; `cut`: `size`,
/// `retention`; `time`: Unix ms.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub line: u64,
    pub kind: MarkKind,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadResult {
    pub source: SourceInfo,
    pub lines: Vec<ReadLine>,
    #[serde(default)]
    pub marks: Vec<Mark>,
    pub more_before: bool,
    pub more_after: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocateParams {
    pub session: String,
    pub line: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocateResult {
    pub rows_from_end: u32,
    pub seq: u64,
}

/// `history.forget`: exactly one of the two.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ForgetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ForgetResult {
    pub source: SourceId,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordParams {
    pub session: String,
    pub record: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordResult {
    pub session: u64,
    pub record: bool,
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// `40s`, `5m`, `3h`, `2d`: a past duration, coarse.
pub fn short_ago(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86_400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86_400),
    }
}

/// `HH:MM` (UTC) of a time.
pub fn clock_utc(ms: u64) -> String {
    let m = (ms / 60_000) % 1440;
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// Message of `history.forget` on a transcript.
pub const TRANSCRIPT_FORGET: &str = "transcripts belong to the agent; Divider never deletes them";

/// Help text of every surface (FR-023).
pub const LIMITS_HELP: &str =
    "History keeps the text sessions print, on this host only, for 30 days (settings: [history] in
settings.toml). Values of env-mode keys held by sessions and common token formats are replaced
by «key:NAME» / «secret»; anything else a program prints is kept as shown, and agent transcripts
written before a key was given to a session keep it. Use --no-record or `divider history record
off` for sessions that print secrets, and `divider history forget` to delete a session's text.";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fold_and_find_keep_original_offsets() {
        assert_eq!(fold("ÀbC"), "àbc");
        // İ lowercases to two chars: kept as is, so offsets stay aligned.
        assert_eq!(fold("İx"), "İx");
        let text = "żółw İstanbul ŻÓŁW";
        let r = find(text, "żółw", 16);
        assert_eq!(r.len(), 2);
        for (a, b) in &r {
            assert_eq!(fold(&text[*a as usize..*b as usize]), "żółw");
        }
        assert_eq!(find("İİİ abc", "İİ", 16), vec![(0, 4)]);
        assert_eq!(find("aaaa", "aa", 16), vec![(0, 2), (2, 4)]);
        assert_eq!(find("aaaa", "aa", 1).len(), 1);
        assert!(find("abc", "zzz", 16).is_empty());
        // No diacritic folding (D5).
        assert!(find("żółw", "zolw", 16).is_empty());
    }

    #[test]
    fn hit_window_cuts_around_the_first_match() {
        let long = format!("{}needle{}", "x".repeat(1000), "y".repeat(1000));
        let (t, r) = hit_window(&long, "NEEDLE");
        assert!(t.starts_with('…') && t.ends_with('…'));
        assert_eq!(t.chars().count(), HIT_CHARS + 2);
        assert_eq!(&t[r[0].0 as usize..r[0].1 as usize], "needle");
        let (t, r) = hit_window("short needle", "needle");
        assert_eq!((t.as_str(), r), ("short needle", vec![(6, 12)]));
    }

    #[test]
    fn source_ids_parse_and_reject() {
        let s = SourceId::parse("s:4f1c9a7e2b3d5f60-7").unwrap();
        assert_eq!(s.session_parts(), Some(("4f1c9a7e2b3d5f60", 7)));
        assert!(SourceId::parse("t:/root/.omp/agent/sessions/a/b.jsonl").is_ok());
        assert!(SourceId::parse("t:C:\\Users\\a\\x.jsonl").is_ok());
        for bad in [
            "t:relative/x.jsonl",
            "s:xyz-1",
            "s:4f1c9a7e2b3d5f6-1",
            "s:4f1c9a7e2b3d5f60-",
            "s:4f1c9a7e2b3d5f60-a",
            "x:/a",
            "",
        ] {
            assert!(SourceId::parse(bad).is_err(), "{bad}");
        }
        assert!(serde_json::from_value::<SourceId>(json!("t:rel")).is_err());
        let (src, pos) = parse_ref("s:4f1c9a7e2b3d5f60-7#1234").unwrap().unwrap();
        assert_eq!((src.as_str(), pos), ("s:4f1c9a7e2b3d5f60-7", 1234));
        assert!(parse_ref("s:4f1c9a7e2b3d5f60-7").is_none());
    }

    #[test]
    fn search_lines_round_trip() {
        let hit = SearchLine::Hit(Hit {
            source: SourceId::session("4f1c9a7e2b3d5f60", 7),
            pos: 12,
            part: 0,
            ts_ms: 5,
            role: None,
            text: "abc".into(),
            ranges: vec![(0, 3)],
            on_screen: true,
            source_more: false,
        });
        let v = serde_json::to_value(&hit).unwrap();
        assert_eq!(v["hit"]["source"], "s:4f1c9a7e2b3d5f60-7");
        assert_eq!(v["hit"]["ranges"], json!([[0, 3]]));
        assert_eq!(serde_json::from_value::<SearchLine>(v).unwrap(), hit);
        let end: SearchLine =
            serde_json::from_value(json!({"end": {"hits": 1, "more": false, "elapsed_ms": 3,
                "state": "indexing", "progress": {"done_bytes": 1, "total_bytes": 4}, "x": 1}}))
            .unwrap();
        let SearchLine::End(e) = end else { panic!() };
        assert_eq!(e.progress.unwrap().percent(), 25);
    }

    #[test]
    fn params_validate() {
        let mut p = SearchParams::new("  ab ");
        assert_eq!(p.validate(), Err(Invalid::TooShort));
        p.query = "żół".into();
        assert_eq!(p.validate(), Ok("żół"));
        p.limit = 0;
        assert!(matches!(p.validate(), Err(Invalid::Bad(_))));
        p.limit = 10;
        p.filters.project = Some("rel".into());
        assert!(p.validate().is_err());
        p.filters.project = None;
        p.filters.since_ms = Some(5);
        p.filters.until_ms = Some(4);
        assert!(p.validate().is_err());
        p.query = "x".repeat(300);
        p.filters = SearchFilters::default();
        assert!(matches!(p.validate(), Err(Invalid::Bad(_))));
        let parsed: SearchParams = serde_json::from_value(json!({"query": "abc"})).unwrap();
        assert_eq!(parsed.limit, DEFAULT_LIMIT);
        assert_eq!(Invalid::TooShort.to_string(), "type at least 3 characters");
    }
}
