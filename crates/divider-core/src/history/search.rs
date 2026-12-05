//! `history.search` (research R10, contracts/protocol.md "Stream kind"), and
//! `history.read` / `history.forget {source}` answered from the store.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use divider_proto::history::{
    self as h, ForgetResult, Hit, IndexState, KindFilter, Mark, ReadLine, ReadResult, SearchEnd,
    SearchLine, SearchParams, SourceId, SourceInfo, SourceKind, fold,
};
use divider_proto::rpc::{RpcError, code};

use super::files::{self, SessionMeta};
use super::index::{Candidate, KIND_JOURNAL, Reader, Stop};
use super::indexer::{TranscriptMeta, role_of};
use super::{Store, transcripts};
use crate::streams::StreamIo;
use crate::usage::files::Agent;

/// A search's whole budget.
const BUDGET: Duration = Duration::from_secs(30);
/// Live scans answer within this.
const SCAN_WAIT: Duration = Duration::from_millis(300);

/// A live session's scan answer: its meta and on-screen hits.
pub type Scan = tokio::sync::oneshot::Receiver<(SessionMeta, Vec<Hit>)>;

/// What a search needs from the daemon.
pub struct Ctx {
    pub store: Arc<Store>,
    /// `<lineage>-<id>` → local session id of live sessions (own and
    /// relayed).
    pub live: HashMap<String, u64>,
    pub scans: Vec<Scan>,
}

/// SourceInfo of a journal.
pub fn journal_info(meta: &SessionMeta, dir: &Path, live: &HashMap<String, u64>) -> SourceInfo {
    let (first, last) = files::line_bounds(dir);
    SourceInfo {
        id: meta.source.clone(),
        kind: SourceKind::Session,
        agent: meta.agent.clone(),
        name: meta.name.clone(),
        cwd: meta.cwd.clone(),
        project: meta.project.clone(),
        started_ms: meta.started_ms,
        ended_ms: meta.ended_ms,
        end_reason: meta.end_reason,
        exit_code: meta.exit_code,
        live_session: meta.source.journal_dir().and_then(|d| live.get(d).copied()),
        record: Some(meta.record),
        last_pos: last,
        first_pos: first,
        resume: None,
        transcript: meta.transcript.clone(),
        parent: meta.parent.clone(),
    }
}

/// SourceInfo of a transcript from its index row.
pub fn transcript_info(sid: &SourceId, kind: i64, next_pos: u64, meta: &str) -> SourceInfo {
    let m: TranscriptMeta = serde_json::from_str(meta).unwrap_or_default();
    let agent = transcripts::agent_of(kind).unwrap_or(Agent::Omp);
    let path = sid.transcript_path().unwrap_or("");
    let stem = Path::new(path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = m
        .title
        .clone()
        .map(|t| transcripts::title(&t))
        .filter(|t| !t.is_empty())
        .or(m.first_user.clone())
        .unwrap_or(stem);
    SourceInfo {
        id: sid.clone(),
        kind: SourceKind::Transcript,
        agent: Some(agent.as_str().into()),
        name,
        project: m
            .cwd
            .as_deref()
            .map(|c| crate::session::project_of(Path::new(c))),
        cwd: m.cwd.clone(),
        started_ms: m.started_ms,
        ended_ms: None,
        end_reason: None,
        exit_code: None,
        live_session: None,
        record: None,
        last_pos: next_pos.saturating_sub(1),
        first_pos: 0,
        resume: transcripts::resume(agent, m.top_level, m.id.as_deref(), m.cwd.as_deref()),
        transcript: None,
        parent: m
            .parent
            .as_deref()
            .and_then(|p| SourceId::transcript(p).ok()),
    }
}

fn under(path: Option<&str>, project: &str) -> bool {
    path.is_some_and(|p| {
        let p = p.trim_end_matches(['/', '\\']);
        let q = project.trim_end_matches(['/', '\\']);
        p == q || p.starts_with(&format!("{q}/")) || p.starts_with(&format!("{q}\\"))
    })
}

/// Whether `info` passes the filters that do not depend on a hit.
fn source_passes(p: &SearchParams, info: &SourceInfo) -> bool {
    let f = &p.filters;
    let kind_ok = match f.kind {
        None => true,
        Some(KindFilter::Sessions) => info.kind == SourceKind::Session,
        Some(KindFilter::Transcripts) => info.kind == SourceKind::Transcript,
    };
    let agent_ok = f.agent.is_empty()
        || f.agent.iter().any(|a| match &info.agent {
            Some(x) => x == a,
            None => a == "shell" && info.kind == SourceKind::Session,
        });
    let project_ok = f
        .project
        .as_deref()
        .is_none_or(|pr| under(info.project.as_deref(), pr) || under(info.cwd.as_deref(), pr));
    let source_ok = f.source.as_ref().is_none_or(|s| *s == info.id);
    kind_ok && agent_ok && project_ok && source_ok
}

fn time_passes(p: &SearchParams, ts: u64) -> bool {
    p.filters.since_ms.is_none_or(|s| ts >= s) && p.filters.until_ms.is_none_or(|u| ts <= u)
}

/// Refusal of a `filters.source` that names nothing.
pub fn source_exists(store: &Store, sid: &SourceId) -> bool {
    if sid.is_session() {
        return store.journal_dir(sid).join(files::META).exists();
    }
    matches!(Reader::open(&store.dir), Ok(Some(r)) if r.source(sid.as_str()).is_some())
}

/// Per-search bookkeeping: sources announced, hits per source, the limit.
struct Emit {
    params: SearchParams,
    query: String,
    sent_sources: HashMap<SourceId, u32>,
    hits: u32,
    more: bool,
}

impl Emit {
    /// Lines for one hit (its source first when new); `None` when the
    /// source's cap is reached.
    fn hit(&mut self, info: &SourceInfo, mut hit: Hit) -> Option<Vec<SearchLine>> {
        if self.hits >= self.params.limit {
            self.more = true;
            return None;
        }
        let mut out = Vec::new();
        let n = match self.sent_sources.get_mut(&info.id) {
            Some(n) => n,
            None => {
                out.push(SearchLine::Source(info.clone()));
                self.sent_sources.entry(info.id.clone()).or_insert(0)
            }
        };
        if *n >= h::MAX_HITS_PER_SOURCE {
            return None;
        }
        *n += 1;
        hit.source_more = *n == h::MAX_HITS_PER_SOURCE;
        self.hits += 1;
        out.push(SearchLine::Hit(hit));
        Some(out)
    }
}

fn line_bytes(l: &SearchLine) -> Vec<u8> {
    let mut v = serde_json::to_vec(l).expect("json");
    v.truncate(h::MAX_LINE_BYTES - 1);
    v.push(b'\n');
    v
}

/// Runs an accepted search to its `{"end"}` line and END.
pub async fn run(mut io: StreamIo, params: SearchParams, ctx: Ctx) {
    let started = Instant::now();
    let query = params.query.trim().to_owned();
    io.accept();
    let mut emit = Emit {
        params: params.clone(),
        query: query.clone(),
        sent_sources: HashMap::new(),
        hits: 0,
        more: false,
    };
    // 1. Live screens.
    let q = fold(&query);
    for scan in ctx.scans {
        let Ok(Ok((meta, hits))) = tokio::time::timeout(SCAN_WAIT, scan).await else {
            continue;
        };
        let info = journal_info(&meta, &ctx.store.journal_dir(&meta.source), &ctx.live);
        if !source_passes(&params, &info) {
            continue;
        }
        for hit in hits {
            if !time_passes(&params, hit.ts_ms) || !fold(&hit.text).contains(&q) {
                continue;
            }
            if let Some(lines) = emit.hit(&info, hit) {
                for l in &lines {
                    if io.send(&line_bytes(l)).await.is_err() {
                        return;
                    }
                }
            }
        }
    }
    // 2. The index, on a blocking thread; lines come back over a channel.
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, mut rx) = tokio::sync::mpsc::channel::<SearchLine>(64);
    let store = ctx.store.clone();
    let live = ctx.live.clone();
    let c = cancel.clone();
    let worker =
        tokio::task::spawn_blocking(move || index_scan(&store, emit, &live, &c, started, &tx));
    let aborted = io.aborted();
    tokio::pin!(aborted);
    loop {
        tokio::select! {
            line = rx.recv() => match line {
                Some(l) => {
                    if io.send(&line_bytes(&l)).await.is_err() {
                        cancel.store(true, Ordering::Relaxed);
                        return;
                    }
                }
                None => break,
            },
            () = &mut aborted => {
                cancel.store(true, Ordering::Relaxed);
                return;
            }
        }
    }
    let (hits, more, note) = worker
        .await
        .unwrap_or((0, false, Some("search failed".into())));
    let state = ctx.store.state();
    let end = SearchEnd {
        hits,
        more,
        elapsed_ms: started.elapsed().as_millis() as u64,
        state: if note
            .as_deref()
            .is_some_and(|n| n.contains("another Divider version"))
        {
            IndexState::Unavailable
        } else {
            state.state
        },
        progress: state.progress,
        note,
    };
    if io.send(&line_bytes(&SearchLine::End(end))).await.is_ok() {
        io.finish();
    }
}

/// The index part: candidates newest first, verified, sent as lines.
/// Returns (hits, more, note).
fn index_scan(
    store: &Store,
    mut emit: Emit,
    live: &HashMap<String, u64>,
    cancel: &Arc<AtomicBool>,
    started: Instant,
    tx: &tokio::sync::mpsc::Sender<SearchLine>,
) -> (u32, bool, Option<String>) {
    let mut reader = match Reader::open(&store.dir) {
        Ok(Some(r)) => r,
        Ok(None) => return (emit.hits, emit.more, None),
        Err(note) => return (emit.hits, emit.more, Some(note)),
    };
    let q = fold(&emit.query);
    let mut infos: HashMap<String, Option<(SourceInfo, Vec<Mark>)>> = HashMap::new();
    let mut note = None;
    let query = emit.query.clone();
    let r = reader.scan(&query, cancel, |c: Candidate| {
        if started.elapsed() > BUDGET {
            note = Some("search took too long; showing what was found".to_owned());
            return false;
        }
        let entry = infos.entry(c.source.sid.clone()).or_insert_with(|| {
            let sid = SourceId::parse(&c.source.sid).ok()?;
            let info = if c.source.kind == KIND_JOURNAL {
                let dir = Path::new(&c.source.path);
                let meta = files::read_meta(dir)?;
                (journal_info(&meta, dir, live), files::read_marks(dir))
            } else {
                (
                    transcript_info(&sid, c.source.kind, c.source.next_pos, &c.source.meta),
                    Vec::new(),
                )
            };
            source_passes(&emit.params, &info.0).then_some(info)
        });
        let Some((info, marks)) = entry.as_ref() else {
            return true;
        };
        if emit.sent_sources.get(&info.id).copied().unwrap_or(0) >= h::MAX_HITS_PER_SOURCE {
            return true;
        }
        let mut hits = Vec::new();
        if c.source.kind == KIND_JOURNAL {
            // Verified against the segment file; a missing file drops it.
            let (Some(seg), Some(off)) = (c.chunk.seg, c.chunk.off) else {
                return true;
            };
            let path = Path::new(&c.source.path).join(files::segment_name(seg));
            let Ok(lines) = files::read_lines_at(&path, off, c.chunk.n as usize, usize::MAX) else {
                return true;
            };
            for (i, (_, text)) in lines.iter().enumerate() {
                if !fold(text).contains(&q) {
                    continue;
                }
                let pos = c.chunk.pos + i as u64;
                let ts = match files::time_of(marks, pos) {
                    0 => info.started_ms,
                    t => t,
                };
                let (text, ranges) = h::hit_window(text, &query);
                hits.push(Hit {
                    source: info.id.clone(),
                    pos,
                    part: 0,
                    ts_ms: ts,
                    role: None,
                    text,
                    ranges,
                    on_screen: false,
                    source_more: false,
                });
            }
        } else if let Some(text) = &c.chunk.text
            && fold(text).contains(&q)
        {
            let (text, ranges) = h::hit_window(text, &query);
            hits.push(Hit {
                source: info.id.clone(),
                pos: c.chunk.pos,
                part: c.chunk.part,
                ts_ms: (c.chunk.id as u64) >> 20,
                role: role_of(c.chunk.role),
                text,
                ranges,
                on_screen: false,
                source_more: false,
            });
        }
        for hit in hits {
            if !time_passes(&emit.params, hit.ts_ms) {
                continue;
            }
            match emit.hit(info, hit) {
                Some(lines) => {
                    for l in lines {
                        if tx.blocking_send(l).is_err() {
                            cancel.store(true, Ordering::Relaxed);
                            return false;
                        }
                    }
                }
                None if emit.more => return false,
                None => {}
            }
        }
        !emit.more
    });
    match r {
        Ok(()) | Err(Stop::Cancelled) => {}
        Err(Stop::Error(e)) => note = Some(format!("index error: {e}")),
    }
    (emit.hits, emit.more, note)
}

fn no_source(sid: &SourceId) -> RpcError {
    RpcError::new(code::NO_SUCH_SOURCE, format!("no such history: {sid}"))
}

/// `history.read` (research R11): journal lines with marks and times, or
/// transcript messages from the index.
pub fn read(
    store: &Store,
    p: &h::ReadParams,
    live: &HashMap<String, u64>,
) -> Result<ReadResult, RpcError> {
    if !(1..=h::MAX_READ_COUNT).contains(&p.count) {
        return Err(RpcError::new(
            code::INVALID_PARAMS,
            format!("count is 1-{}", h::MAX_READ_COUNT),
        ));
    }
    if p.source.is_session() {
        let dir = store.journal_dir(&p.source);
        let meta = files::read_meta(&dir).ok_or_else(|| no_source(&p.source))?;
        let info = journal_info(&meta, &dir, live);
        if info.last_pos == 0 || p.from > info.last_pos {
            return Err(no_source(&p.source));
        }
        let from = p.from.max(info.first_pos);
        let lines = files::read_range(&dir, from, p.count as usize, h::MAX_READ_BYTES)
            .map_err(|e| RpcError::new(code::INTERNAL, format!("cannot read history: {e}")))?;
        let marks = files::read_marks(&dir);
        let end = lines.last().map_or(from, |l| l.0 + 1);
        let out: Vec<ReadLine> = lines
            .into_iter()
            .map(|(pos, text)| ReadLine {
                pos,
                part: 0,
                ts_ms: files::time_of(&marks, pos),
                role: None,
                text,
            })
            .collect();
        let marks = marks
            .into_iter()
            .filter(|m| m.line >= from && m.line <= end && m.kind != h::MarkKind::Time)
            .collect();
        return Ok(ReadResult {
            more_before: from > info.first_pos,
            more_after: end <= info.last_pos,
            source: info,
            lines: out,
            marks,
        });
    }
    let reader = match Reader::open(&store.dir) {
        Ok(Some(r)) => r,
        _ => return Err(no_source(&p.source)),
    };
    let row = reader
        .source(p.source.as_str())
        .ok_or_else(|| no_source(&p.source))?;
    let info = transcript_info(&p.source, row.kind, row.next_pos, &row.meta);
    if row.next_pos == 0 || p.from > info.last_pos {
        return Err(no_source(&p.source));
    }
    let to = p.from + u64::from(p.count);
    let chunks = reader
        .chunks(row.id, p.from, to)
        .map_err(|e| RpcError::new(code::INTERNAL, format!("cannot read history: {e}")))?;
    let mut lines: Vec<ReadLine> = Vec::new();
    let mut bytes = 0;
    for c in chunks {
        let text = c.text.unwrap_or_default();
        bytes += text.len();
        if bytes > h::MAX_READ_BYTES && !lines.is_empty() {
            break;
        }
        lines.push(ReadLine {
            pos: c.pos,
            part: c.part,
            ts_ms: (c.id as u64) >> 20,
            role: role_of(c.role),
            text,
        });
    }
    let end = lines.last().map_or(p.from, |l| l.pos + 1);
    Ok(ReadResult {
        more_before: p.from > 0,
        more_after: end <= info.last_pos,
        source: info,
        lines,
        marks: Vec::new(),
    })
}

/// `history.forget {source}` of an ended journal (live ones go through the
/// owning session); transcripts are refused.
pub fn forget_ended(store: &Store, sid: &SourceId) -> Result<ForgetResult, RpcError> {
    if !sid.is_session() {
        return Err(RpcError::new(code::NO_SUCH_SOURCE, h::TRANSCRIPT_FORGET));
    }
    let dir = store.journal_dir(sid);
    if !dir.join(files::META).exists() {
        return Err(no_source(sid));
    }
    let bytes = files::dir_bytes(&dir);
    std::fs::remove_dir_all(&dir)
        .map_err(|e| RpcError::new(code::INTERNAL, format!("cannot forget: {e}")))?;
    store.forgotten(sid);
    Ok(ForgetResult {
        source: sid.clone(),
        bytes,
    })
}
