//! `divider search` and `divider history …` (spec 019 contracts/cli.md):
//! find text in recorded session output and agent transcripts on a host,
//! read around a hit, recording switches and forget.

use std::io::IsTerminal;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, Subcommand};
use divider_client::history::{
    self as h, ForgetTarget, HistoryState, Hit, HostEvent, HostSearch, HostTarget, IndexState,
    KindFilter, MarkKind, MultiSearch, PausedReason, ReadResult, SearchParams, SourceId,
    SourceInfo, SourceKind, is_unsupported,
};
use divider_client::{Client, Error, code};
use serde_json::json;

use crate::agent::{self, HostArg, exit};

pub const HELP: &str = h::LIMITS_HELP;

#[derive(Args, Debug)]
pub struct SearchArgs {
    #[command(flatten)]
    pub host: HostArg,
    /// Search this computer and every pinned host (no prompts, 10 s each)
    #[arg(long, conflicts_with = "host")]
    pub all_hosts: bool,
    /// Only recorded Divider sessions
    #[arg(long, conflicts_with = "transcripts")]
    pub sessions: bool,
    /// Only agent transcripts
    #[arg(long)]
    pub transcripts: bool,
    /// Only this agent (claude, codex, omp, or `shell` for plain sessions); repeatable
    #[arg(long, value_name = "AGENT")]
    pub agent: Vec<String>,
    /// Only sources in this folder (absolute on the host)
    #[arg(long, value_name = "DIR")]
    pub project: Option<String>,
    /// Newer than: 30m, 2h, 7d or YYYY-MM-DD
    #[arg(long, value_name = "WHEN")]
    pub since: Option<String>,
    /// Older than: 30m, 2h, 7d or YYYY-MM-DD
    #[arg(long, value_name = "WHEN")]
    pub until: Option<String>,
    /// Only this source (a SOURCE or REF)
    #[arg(long = "in", value_name = "REF")]
    pub source: Option<String>,
    /// Most hits (1-1000)
    #[arg(long, default_value_t = h::DEFAULT_LIMIT)]
    pub limit: u32,
    /// JSON output (also when piped)
    #[arg(long)]
    pub json: bool,
    /// Text to find (quote phrases); at least 3 characters
    pub query: String,
}

#[derive(Args, Debug)]
pub struct HistoryArgs {
    #[command(subcommand)]
    pub action: Option<HistoryAction>,
    #[command(flatten)]
    pub host: HostArg,
    /// JSON output (also when piped)
    #[arg(long)]
    pub json: bool,
}

#[derive(Subcommand, Debug)]
pub enum HistoryAction {
    /// Lines around a hit (REF) or a range of a source (SOURCE)
    Show(ShowArgs),
    /// Delete what was recorded from a session (SESSION or SOURCE)
    Forget(ForgetArgs),
    /// Turn recording of a session on or off
    Record(RecordArgs),
}

#[derive(Args, Debug)]
pub struct ShowArgs {
    #[command(flatten)]
    pub host: HostArg,
    /// Lines before and after the hit of a REF
    #[arg(long, default_value_t = 10)]
    pub around: u32,
    /// First line or message of a SOURCE
    #[arg(long)]
    pub from: Option<u64>,
    /// How many lines or messages of a SOURCE (≤ 2000)
    #[arg(long, default_value_t = 200)]
    pub lines: u32,
    #[arg(long)]
    pub json: bool,
    /// `<source>#<pos>` (from search) or a SOURCE
    #[arg(value_name = "REF")]
    pub target: String,
}

#[derive(Args, Debug)]
pub struct ForgetArgs {
    #[command(flatten)]
    pub host: HostArg,
    #[arg(long)]
    pub json: bool,
    /// A session (id or name) or a SOURCE
    pub target: String,
}

#[derive(Args, Debug)]
pub struct RecordArgs {
    /// on or off
    #[arg(value_parser = ["on", "off"])]
    pub state: String,
    #[command(flatten)]
    pub host: HostArg,
    /// The session (id or name)
    pub session: String,
}

fn json_mode(flag: bool) -> bool {
    flag || agent::json_out()
}

fn usage(message: &str) -> ExitCode {
    eprintln!("divider: {message}");
    ExitCode::from(2)
}

/// `30m`, `2h`, `7d` before now, or `YYYY-MM-DD` (UTC midnight), as Unix ms.
pub fn parse_when(s: &str, now_ms: u64) -> Option<u64> {
    let s = s.trim();
    if let Some((n, unit)) = s.split_at_checked(s.len().saturating_sub(1))
        && let Ok(n) = n.parse::<u64>()
    {
        let ms = match unit {
            "m" => 60_000,
            "h" => 3_600_000,
            "d" => 86_400_000,
            _ => return None,
        };
        return Some(now_ms.saturating_sub(n.saturating_mul(ms)));
    }
    let mut it = s.split('-');
    let (y, m, d) = (
        it.next()?.parse::<i64>().ok()?,
        it.next()?.parse::<i64>().ok()?,
        it.next()?.parse::<i64>().ok()?,
    );
    if it.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) || y < 1970 {
        return None;
    }
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400_000).ok()
}

/// "2h ago" for a past time.
fn ago(now_ms: u64, at_ms: u64) -> String {
    format!("{} ago", h::short_ago(now_ms.saturating_sub(at_ms)))
}

/// Bold match ranges (plain when not a terminal or `NO_COLOR`).
fn emphasize(text: &str, ranges: &[(u32, u32)]) -> String {
    if !std::io::stdout().is_terminal() || std::env::var_os("NO_COLOR").is_some() {
        return text.to_owned();
    }
    let mut out = String::new();
    let mut at = 0usize;
    for &(a, b) in ranges {
        let (a, b) = (a as usize, b as usize);
        if a < at || b > text.len() || !text.is_char_boundary(a) || !text.is_char_boundary(b) {
            continue;
        }
        out.push_str(&text[at..a]);
        out.push_str("\x1b[1m");
        out.push_str(&text[a..b]);
        out.push_str("\x1b[22m");
        at = b;
    }
    out.push_str(&text[at..]);
    out
}

/// The header line of a source.
pub fn source_line(s: &SourceInfo, host: &str, now_ms: u64) -> String {
    let mut parts: Vec<String> = Vec::new();
    match s.kind {
        SourceKind::Session => {
            if let Some(a) = &s.agent {
                parts.push(a.clone());
            }
            parts.push(s.name.clone());
            parts.push(host.to_owned());
            parts.push(match (s.live_session, s.ended_ms) {
                (Some(_), _) | (None, None) => "live".into(),
                (None, Some(t)) => format!("ended {}", ago(now_ms, t)),
            });
        }
        SourceKind::Transcript => {
            let agent = s.agent.clone().unwrap_or_default();
            parts.push(format!("{agent} transcript"));
            if let Some(c) = &s.cwd {
                parts.push(c.clone());
            }
            parts.push(host.to_owned());
            if s.parent.is_some() {
                parts.push("sub-agent".into());
            }
            parts.push(s.name.clone());
        }
    }
    parts.push(s.id.to_string());
    parts.join(" · ")
}

/// The gutter and text of a hit.
fn hit_line(hit: &Hit) -> String {
    let gutter = match hit.role {
        None if hit.on_screen => "on screen".to_owned(),
        None => hit.pos.to_string(),
        Some(r) => format!("#{} {}", hit.pos, r.as_str()),
    };
    format!("  {gutter:<5} {}", emphasize(&hit.text, &hit.ranges))
}

/// The host-state words of a finished search.
fn state_text(st: &HostSearch) -> String {
    st.text()
}

/// The pinned hosts of the desktop's `hosts.json` (spec 011).
fn pinned_hosts() -> Vec<String> {
    let env = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from)
    };
    let dir = if cfg!(windows) {
        env("APPDATA").map(|d| d.join("Divider"))
    } else {
        env("XDG_CONFIG_HOME")
            .or_else(|| env("HOME").map(|h| h.join(".config")))
            .map(|d| d.join("divider"))
    };
    let Some(text) = dir.and_then(|d| std::fs::read_to_string(d.join("hosts.json")).ok()) else {
        return Vec::new();
    };
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    v["hosts"]
        .as_object()
        .map(|o| {
            o.iter()
                .filter(|(_, p)| p["pinned"].as_bool() == Some(true))
                .map(|(k, _)| k.clone())
                .filter(|k| k != "local")
                .collect()
        })
        .unwrap_or_default()
}

/// The search params of the arguments, or a usage error.
fn params(a: &SearchArgs, inside_session: bool, now_ms: u64) -> Result<SearchParams, String> {
    let mut p = SearchParams::new(a.query.clone());
    p.limit = a.limit;
    if a.query.trim().chars().count() < h::MIN_QUERY_CHARS {
        return Err("type at least 3 characters".into());
    }
    if !(1..=h::MAX_LIMIT).contains(&a.limit) {
        return Err(format!("--limit is 1-{}", h::MAX_LIMIT));
    }
    p.filters.kind = match (a.sessions, a.transcripts) {
        (true, _) => Some(KindFilter::Sessions),
        (_, true) => Some(KindFilter::Transcripts),
        _ => None,
    };
    p.filters.agent = a.agent.clone();
    if let Some(dir) = &a.project {
        let abs = if h::is_absolute(dir) {
            dir.clone()
        } else if inside_session && a.host.host.is_none() {
            std::env::current_dir()
                .map_err(|e| e.to_string())?
                .join(dir)
                .to_string_lossy()
                .into_owned()
        } else {
            return Err("--project needs an absolute path on HOST".into());
        };
        p.filters.project = Some(abs);
    }
    let when = |s: &Option<String>, name: &str| -> Result<Option<u64>, String> {
        s.as_deref()
            .map(|w| {
                parse_when(w, now_ms)
                    .ok_or_else(|| format!("{name}: use 30m, 2h, 7d or YYYY-MM-DD"))
            })
            .transpose()
    };
    p.filters.since_ms = when(&a.since, "--since")?;
    p.filters.until_ms = when(&a.until, "--until")?;
    if let Some(r) = &a.source {
        let src = match h::parse_ref(r) {
            Some(Ok((s, _))) => s,
            Some(Err(e)) => return Err(e),
            None => SourceId::parse(r)?,
        };
        p.filters.source = Some(src);
    }
    p.validate().map_err(|e| e.to_string())?;
    Ok(p)
}

/// `divider search`.
pub async fn search(
    a: &SearchArgs,
    connect: impl AsyncFn(Option<String>) -> Result<Client, Error>,
) -> ExitCode {
    let now = h::now_ms();
    let inside = std::env::var_os("DIVIDER_SOCKET").is_some();
    let p = match params(a, inside, now) {
        Ok(p) => p,
        Err(e) => return usage(&e),
    };
    // Targets: the given host, or the serving daemon; --all-hosts adds the
    // pinned hosts.
    let mut labels: Vec<Option<String>> = vec![a.host.host.clone()];
    if a.all_hosts {
        if !inside {
            labels = vec![Some("local".into())];
        }
        labels.extend(pinned_hosts().into_iter().map(Some));
    }
    let mut targets = Vec::new();
    let mut failures: Vec<(String, String)> = Vec::new();
    for l in labels {
        let label = l.clone().unwrap_or_else(|| "this host".into());
        let c = if a.all_hosts {
            match tokio::time::timeout(Duration::from_secs(10), connect(l)).await {
                Ok(r) => r,
                Err(_) => Err(Error::Protocol("not reachable within 10 s".into())),
            }
        } else {
            connect(l).await
        };
        match c {
            Ok(client) => targets.push(HostTarget {
                label,
                client: Some(client),
            }),
            Err(e) => failures.push((label, agent::error_message(&e))),
        }
    }
    let n_targets = targets.len() + failures.len();
    let mut ms = MultiSearch::start(targets, p);
    let json = json_mode(a.json);
    let mut sources: Vec<(String, SourceInfo)> = Vec::new();
    let mut hits: Vec<(String, Hit)> = Vec::new();
    let mut states: Vec<(String, HostSearch)> = Vec::new();
    while let Some((host, ev)) = ms.next().await {
        match ev {
            HostEvent::Source(s) => sources.push((host, s)),
            HostEvent::Hit(hit) => hits.push((host, hit)),
            HostEvent::State(s) if s.is_final() => states.push((host, s)),
            HostEvent::State(_) => {}
        }
        if states.len() + failures.len() >= n_targets {
            break;
        }
    }
    for (host, message) in &failures {
        states.push((
            host.clone(),
            HostSearch::Error {
                message: message.clone(),
            },
        ));
    }
    if json {
        let host_json: Vec<_> = states
            .iter()
            .map(|(host, st)| {
                let (state, hits, more, progress, note) = match st {
                    HostSearch::Done { hits, more } => ("done", *hits, *more, None, None),
                    HostSearch::Indexing { hits, more, pct } => {
                        ("indexing", *hits, *more, Some(*pct), None)
                    }
                    HostSearch::Paused { hits, more, .. } => ("paused", *hits, *more, None, None),
                    HostSearch::Unavailable { hits, note } => {
                        ("unavailable", *hits, false, None, Some(note.clone()))
                    }
                    HostSearch::NoHistory => ("no_history", 0, false, None, Some(st.text())),
                    HostSearch::NotConnected => ("not_connected", 0, false, None, None),
                    HostSearch::Error { message } => {
                        ("error", 0, false, None, Some(message.clone()))
                    }
                    HostSearch::Searching => ("searching", 0, false, None, None),
                };
                json!({"host": host, "state": state, "hits": hits, "more": more,
                       "progress": progress, "note": note})
            })
            .collect();
        let src_json: Vec<_> = sources
            .iter()
            .map(|(host, s)| json!({"host": host, "source": s}))
            .collect();
        let hit_json: Vec<_> = hits
            .iter()
            .map(|(host, hit)| json!({"host": host, "ref": h::hit_ref(&hit.source, hit.pos), "hit": hit}))
            .collect();
        println!(
            "{}",
            json!({"hosts": host_json, "sources": src_json, "hits": hit_json})
        );
    } else {
        // Grouped by source, newest first (hits arrive newest first).
        let mut order: Vec<(String, SourceId)> = Vec::new();
        for (host, hit) in &hits {
            let key = (host.clone(), hit.source.clone());
            if !order.contains(&key) {
                order.push(key);
            }
        }
        for (host, src) in &order {
            if let Some((_, info)) = sources.iter().find(|(hh, s)| hh == host && s.id == *src) {
                println!("{}", source_line(info, host, now));
            }
            for (_, hit) in hits.iter().filter(|(hh, x)| hh == host && x.source == *src) {
                println!("{}", hit_line(hit));
            }
        }
        for (host, st) in &states {
            match st {
                HostSearch::Done { .. }
                | HostSearch::Indexing { .. }
                | HostSearch::Paused { .. } => {
                    if !hits.is_empty() {
                        println!("{host}: {}", state_text(st));
                    } else if !matches!(st, HostSearch::Done { .. }) {
                        eprintln!("{host}: {}", state_text(st));
                    }
                }
                HostSearch::NoHistory => eprintln!("{host}: older Divider without history"),
                other => eprintln!("{host}: {}", state_text(other)),
            }
        }
    }
    let ok_hosts = states.iter().filter(|(_, s)| {
        matches!(
            s,
            HostSearch::Done { .. }
                | HostSearch::Indexing { .. }
                | HostSearch::Paused { .. }
                | HostSearch::Unavailable { .. }
        )
    });
    if !hits.is_empty() {
        return ExitCode::SUCCESS;
    }
    if ok_hosts.count() == 0 {
        if let [(host, HostSearch::NoHistory)] = states.as_slice() {
            return agent::fail(
                exit::ERROR,
                &format!("{host} runs an older Divider without history"),
            );
        }
        let why = states
            .iter()
            .map(|(h, s)| format!("{h}: {}", s.text()))
            .collect::<Vec<_>>()
            .join("; ");
        return agent::fail(exit::ERROR, &format!("no host could search ({why})"));
    }
    if !json {
        eprintln!("no matches");
    }
    ExitCode::from(exit::NOT_FOUND)
}

fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

fn mb(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        gb(bytes)
    } else {
        format!("{:.1} MB", bytes as f64 / 1e6)
    }
}

/// The lines of `divider history` (contracts/cli.md).
pub fn state_lines(host: &str, s: &HistoryState) -> Vec<String> {
    let recording = if s.record {
        "recording"
    } else {
        "recording off"
    };
    let state = match (s.state, s.paused_reason) {
        (IndexState::Paused, Some(PausedReason::Disk)) => format!(
            "paused: disk almost full ({} free; resumes at 1.5 GB)",
            gb(s.usage.free)
        ),
        (IndexState::Paused, _) => "paused: recording and transcripts are turned off".into(),
        (IndexState::Indexing, _) => {
            let p = s.progress.unwrap_or_default();
            format!(
                "{recording} · indexing {} % ({} of {})",
                p.percent(),
                mb(p.done_bytes),
                mb(p.total_bytes)
            )
        }
        (IndexState::Unavailable, _) => format!(
            "unavailable: {}",
            s.note
                .clone()
                .unwrap_or_else(|| "history cannot be used".into())
        ),
        (IndexState::Idle, _) => recording.into(),
    };
    let pad = " ".repeat(host.chars().count().max(5) + 1);
    vec![
        format!("{host:<5} {state}"),
        format!(
            "{pad}history {} of {} · disk free {} · kept {} days",
            mb(s.usage.total),
            gb(s.usage.limit),
            gb(s.usage.free),
            s.days
        ),
        format!(
            "{pad}{} sessions · {} transcripts · {} transcript lines skipped",
            s.sessions,
            s.transcripts_indexed,
            s.skipped.claude + s.skipped.codex + s.skipped.omp
        ),
    ]
}

fn host_label(h: &HostArg) -> String {
    h.host.clone().unwrap_or_else(|| "this host".into())
}

fn unsupported(host: &str) -> ExitCode {
    agent::fail(
        exit::ERROR,
        &format!("{host} runs an older Divider without history"),
    )
}

/// `divider history` (state), or its subcommand.
pub async fn history(
    a: &HistoryArgs,
    connect: impl AsyncFn(Option<String>) -> Result<Client, Error>,
) -> ExitCode {
    let host_arg = match &a.action {
        None => &a.host,
        Some(HistoryAction::Show(s)) => &s.host,
        Some(HistoryAction::Forget(f)) => &f.host,
        Some(HistoryAction::Record(r)) => &r.host,
    };
    let host = host_label(host_arg);
    let client = match connect(host_arg.host.clone().or(a.host.host.clone())).await {
        Ok(c) => c,
        Err(e) => return agent::fail(agent::error_code(&e), &agent::error_message(&e)),
    };
    match &a.action {
        None => match client.history_state().await {
            Ok(s) => {
                if json_mode(a.json) {
                    let mut v = serde_json::to_value(&s).expect("state serializes");
                    v["host"] = json!(host);
                    println!("{v}");
                } else {
                    for l in state_lines(&host, &s) {
                        println!("{l}");
                    }
                }
                ExitCode::SUCCESS
            }
            Err(e) if is_unsupported(&e) => unsupported(&host),
            Err(e) => agent::fail(exit::ERROR, &agent::error_message(&e)),
        },
        Some(HistoryAction::Show(s)) => show(&client, &host, s).await,
        Some(HistoryAction::Forget(f)) => forget(&client, &host, f).await,
        Some(HistoryAction::Record(r)) => record(&client, &host, r).await,
    }
}

async fn show(client: &Client, host: &str, s: &ShowArgs) -> ExitCode {
    let (source, from, count, mark) = match h::parse_ref(&s.target) {
        Some(Ok((src, pos))) => {
            let around = s.around.min(h::MAX_READ_COUNT / 2);
            (
                src,
                pos.saturating_sub(u64::from(around)),
                around * 2 + 1,
                Some(pos),
            )
        }
        Some(Err(e)) => return usage(&e),
        None => match SourceId::parse(&s.target) {
            Ok(src) => (
                src,
                s.from.unwrap_or(0),
                s.lines.clamp(1, h::MAX_READ_COUNT),
                None,
            ),
            Err(e) => return usage(&e),
        },
    };
    let r = match client.history_read(&source, from, count).await {
        Ok(r) => r,
        Err(e) if is_unsupported(&e) => return unsupported(host),
        Err(Error::Rpc(e)) if e.code == code::NO_SUCH_SOURCE => {
            return agent::fail(exit::NOT_FOUND, &format!("no such history: {}", s.target));
        }
        Err(e) => return agent::fail(exit::ERROR, &agent::error_message(&e)),
    };
    if json_mode(s.json) {
        println!("{}", serde_json::to_string(&r).expect("read serializes"));
    } else {
        for l in show_lines(&r, mark) {
            println!("{l}");
        }
    }
    ExitCode::SUCCESS
}

/// The text of a gap or cut mark.
pub fn mark_text(kind: MarkKind, value: &str) -> Option<&'static str> {
    Some(match (kind, value) {
        (MarkKind::Gap, "not_recording") => "──── not recorded ────",
        (MarkKind::Gap, "disk") => "──── disk almost full ────",
        (MarkKind::Gap, _) => "──── lines lost ────",
        (MarkKind::Cut, _) => "──── earlier lines removed (size limit) ────",
        _ => return None,
    })
}

/// `history show` lines: journal lines with gap marks, or messages.
pub fn show_lines(r: &ReadResult, mark: Option<u64>) -> Vec<String> {
    let mut out = Vec::new();
    let mut last_pos = None;
    for l in &r.lines {
        if r.source.kind == SourceKind::Session {
            for m in r.marks.iter().filter(|m| m.line == l.pos) {
                if let Some(t) = mark_text(m.kind, &m.value) {
                    out.push(format!("  {t}"));
                }
            }
            let gutter = if Some(l.pos) == mark { '>' } else { ' ' };
            out.push(format!("{gutter} {:>6}  {}", l.pos, l.text));
        } else {
            if last_pos != Some(l.pos) {
                let role = l.role.map_or("", |r| r.as_str());
                let gutter = if Some(l.pos) == mark { '>' } else { '#' };
                out.push(format!(
                    "{gutter}{} {role} {}",
                    l.pos,
                    h::clock_utc(l.ts_ms)
                ));
                last_pos = Some(l.pos);
            }
            for t in l.text.lines() {
                out.push(format!("    {t}"));
            }
        }
    }
    out
}

async fn forget(client: &Client, host: &str, f: &ForgetArgs) -> ExitCode {
    let target = match SourceId::parse(&f.target) {
        Ok(s) => ForgetTarget::Source(s),
        Err(_) => ForgetTarget::Session(f.target.clone()),
    };
    match client.history_forget(target).await {
        Ok(r) => {
            if json_mode(f.json) {
                println!("{}", json!({"source": r.source, "bytes": r.bytes}));
            } else {
                println!("forgot {} ({})", f.target, mb(r.bytes));
            }
            ExitCode::SUCCESS
        }
        Err(e) if is_unsupported(&e) => unsupported(host),
        Err(Error::Rpc(e))
            if e.code == code::NO_SUCH_SOURCE && e.message == h::TRANSCRIPT_FORGET =>
        {
            agent::fail(exit::ERROR, &e.message)
        }
        Err(Error::Rpc(e)) if e.code == code::NO_SUCH_SOURCE || e.code == code::NO_SUCH_SESSION => {
            agent::fail(exit::NOT_FOUND, &format!("no such history: {}", f.target))
        }
        Err(e) => agent::fail(exit::ERROR, &agent::error_message(&e)),
    }
}

async fn record(client: &Client, host: &str, r: &RecordArgs) -> ExitCode {
    let on = r.state == "on";
    match client.session_record(&r.session, on).await {
        Ok(now) => {
            let name = client
                .list_sessions()
                .await
                .ok()
                .and_then(|l| {
                    l.into_iter()
                        .find(|s| s.id.to_string() == r.session || s.name == r.session)
                })
                .map_or_else(
                    || r.session.clone(),
                    |s| format!("{} (id {})", s.name, s.id),
                );
            println!(
                "{name}: {}",
                if now { "recording" } else { "not recording" }
            );
            ExitCode::SUCCESS
        }
        Err(e) if is_unsupported(&e) => unsupported(host),
        Err(Error::Rpc(e)) if e.code == code::HISTORY_OFF => agent::fail(
            exit::ERROR,
            &format!(
                "recording is turned off on {host} ([history] record = false in settings.toml)"
            ),
        ),
        Err(e) => agent::fail(agent::error_code(&e), &agent::error_message(&e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when_parses_relative_and_dates() {
        let now = 1_000_000_000_000;
        assert_eq!(parse_when("30m", now), Some(now - 1_800_000));
        assert_eq!(parse_when("2h", now), Some(now - 7_200_000));
        assert_eq!(parse_when("7d", now), Some(now - 604_800_000));
        assert_eq!(parse_when("2026-12-01", now), Some(1_796_083_200_000));
        assert_eq!(parse_when("1970-01-01", now), Some(0));
        assert!(parse_when("yesterday", now).is_none());
        assert!(parse_when("2026-13-01", now).is_none());
    }

    #[test]
    fn state_text_paused_on_disk() {
        let mut s = HistoryState {
            record: true,
            state: IndexState::Paused,
            paused_reason: Some(PausedReason::Disk),
            days: 30,
            ..Default::default()
        };
        s.usage.free = 900_000_000;
        s.usage.limit = 2_000_000_000;
        let l = state_lines("vps", &s);
        assert_eq!(
            l[0],
            "vps   paused: disk almost full (0.9 GB free; resumes at 1.5 GB)"
        );
        assert!(l[1].contains("of 2.0 GB · disk free 0.9 GB · kept 30 days"));
    }
}
