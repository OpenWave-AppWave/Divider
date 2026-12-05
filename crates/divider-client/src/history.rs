//! Session history search (spec 019 contracts/client-api.md): the
//! `history.search` stream as parsed NDJSON lines, the fan-out over
//! connected hosts, and the jump helper.

use std::collections::HashSet;
use std::time::Duration;

use divider_proto::rpc::{RpcError, capability, code, method};
use tokio::sync::mpsc;

use crate::{Client, Error, stream::Stream};

/// The wire types and rules (`divider_proto::history`).
pub use divider_proto::history::*;

/// The message of `HISTORY_UNSUPPORTED`.
pub const UNSUPPORTED_TEXT: &str = "runs an older Divider without history";

/// Whether `e` is `HISTORY_UNSUPPORTED`.
pub fn is_unsupported(e: &Error) -> bool {
    matches!(e, Error::Rpc(r) if r.code == code::HISTORY_UNSUPPORTED)
}

/// What `history.forget` deletes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForgetTarget {
    Session(String),
    Source(SourceId),
}

impl Client {
    /// `history` and `streams` both negotiated.
    pub fn has_history(&self) -> bool {
        let info = self.info();
        info.has(capability::HISTORY) && info.has(capability::STREAMS)
    }

    fn history_gate(&self) -> Result<(), Error> {
        if self.has_history() {
            return Ok(());
        }
        Err(Error::Rpc(RpcError::new(
            code::HISTORY_UNSUPPORTED,
            format!("the host {UNSUPPORTED_TEXT}"),
        )))
    }

    async fn history_call<P: serde::Serialize + Clone, T: serde::de::DeserializeOwned>(
        &self,
        name: &str,
        params: P,
    ) -> Result<T, Error> {
        self.history_gate()?;
        let link = self.shared.link()?;
        match link.call(name, params.clone()).await {
            Err(Error::Rpc(e)) if e.code == code::HANDOVER => {
                self.shared.next_link(&link).await?.call(name, params).await
            }
            r => r,
        }
    }

    /// Opens `history.search`. Nothing is sent to a daemon without
    /// `history`, nor for a query under 3 characters.
    pub async fn history_search(&self, params: SearchParams) -> Result<SearchStream, Error> {
        self.history_gate()?;
        if let Err(e) = params.validate() {
            let code = match e {
                Invalid::TooShort => code::QUERY_TOO_SHORT,
                Invalid::Bad(_) => code::INVALID_PARAMS,
            };
            return Err(Error::Rpc(RpcError::new(code, e.to_string())));
        }
        let v = serde_json::to_value(&params).expect("params serialize");
        let mut stream = self
            .open_stream(divider_proto::history::STREAM_HISTORY_SEARCH, v)
            .await?;
        // The client sends nothing; its side ends at once.
        stream.finish();
        Ok(SearchStream::new(stream))
    }

    pub async fn history_state(&self) -> Result<HistoryState, Error> {
        self.history_call(method::HISTORY_STATE, serde_json::json!({}))
            .await
    }

    pub async fn history_read(
        &self,
        source: &SourceId,
        from: u64,
        count: u32,
    ) -> Result<ReadResult, Error> {
        let p = ReadParams {
            source: source.clone(),
            from,
            count,
        };
        self.history_call(method::HISTORY_READ, p).await
    }

    pub async fn history_locate(&self, session: &str, line: u64) -> Result<LocateResult, Error> {
        let p = LocateParams {
            session: session.into(),
            line,
        };
        self.history_call(method::HISTORY_LOCATE, p).await
    }

    pub async fn history_forget(&self, target: ForgetTarget) -> Result<ForgetResult, Error> {
        let p = match target {
            ForgetTarget::Session(s) => ForgetParams {
                session: Some(s),
                source: None,
            },
            ForgetTarget::Source(s) => ForgetParams {
                session: None,
                source: Some(s),
            },
        };
        self.history_call(method::HISTORY_FORGET, p).await
    }

    /// `session.record`: the session's recording state after the call.
    pub async fn session_record(&self, session: &str, record: bool) -> Result<bool, Error> {
        let p = RecordParams {
            session: session.into(),
            record,
        };
        let r: RecordResult = self.history_call(method::SESSION_RECORD, p).await?;
        Ok(r.record)
    }
}

/// The `history.search` stream, line by line.
pub struct SearchStream {
    stream: Option<Stream>,
    buf: Vec<u8>,
}

impl SearchStream {
    pub(crate) fn new(stream: Stream) -> SearchStream {
        SearchStream {
            stream: Some(stream),
            buf: Vec::new(),
        }
    }

    /// The next line; `None` after END. A malformed or oversized line
    /// cancels the stream and is a protocol error.
    pub async fn next(&mut self) -> Option<Result<SearchLine, Error>> {
        loop {
            if let Some(nl) = memchr_nl(&self.buf) {
                let line: Vec<u8> = self.buf.drain(..=nl).collect();
                let line = &line[..line.len() - 1];
                if line.iter().all(u8::is_ascii_whitespace) {
                    continue;
                }
                return Some(serde_json::from_slice(line).map_err(|e| {
                    self.stream.take();
                    Error::Protocol(format!("history.search: bad line: {e}"))
                }));
            }
            if self.buf.len() > MAX_LINE_BYTES {
                self.stream.take();
                return Some(Err(Error::Protocol(
                    "history.search: line longer than 64 KiB".into(),
                )));
            }
            let s = self.stream.as_mut()?;
            match s.recv().await {
                Some(Ok(data)) => self.buf.extend_from_slice(&data),
                Some(Err(e)) => {
                    self.stream.take();
                    return Some(Err(e));
                }
                None => {
                    self.stream.take();
                    return None;
                }
            }
        }
    }

    /// CANCEL (also on drop).
    pub fn cancel(self) {}
}

fn memchr_nl(b: &[u8]) -> Option<usize> {
    b.iter().position(|&c| c == b'\n')
}

/// The text of a gap or cut mark in a journal (`None` for time marks).
pub fn mark_text(kind: MarkKind, value: &str) -> Option<&'static str> {
    Some(match (kind, value) {
        (MarkKind::Gap, "not_recording") => "──── not recorded ────",
        (MarkKind::Gap, "disk") => "──── disk almost full ────",
        (MarkKind::Gap, _) => "──── lines lost ────",
        (MarkKind::Cut, _) => "──── earlier lines removed (size limit) ────",
        _ => return None,
    })
}

/// A host's state in one search (data-model.md HostSearch).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostSearch {
    Searching,
    Done {
        hits: u32,
        more: bool,
    },
    Indexing {
        hits: u32,
        more: bool,
        pct: u32,
    },
    Paused {
        hits: u32,
        more: bool,
        reason: PausedReason,
    },
    NotConnected,
    NoHistory,
    Unavailable {
        hits: u32,
        note: String,
    },
    Error {
        message: String,
    },
}

impl HostSearch {
    /// The text the host strip shows.
    pub fn text(&self) -> String {
        let n = |hits: &u32, more: &bool| {
            let plus = if *more { "+" } else { "" };
            format!(
                "{hits}{plus} hit{}",
                if *hits == 1 && !*more { "" } else { "s" }
            )
        };
        match self {
            HostSearch::Searching => "searching…".into(),
            HostSearch::Done { hits, more } => n(hits, more),
            HostSearch::Indexing { hits, more, pct } => {
                format!("{} · indexing {pct} %", n(hits, more))
            }
            HostSearch::Paused { hits, more, reason } => format!(
                "{} · paused: {}",
                n(hits, more),
                match reason {
                    PausedReason::Disk => "disk almost full",
                    PausedReason::Setting => "turned off",
                }
            ),
            HostSearch::NotConnected => "not connected".into(),
            HostSearch::NoHistory => "older Divider: no history".into(),
            HostSearch::Unavailable { note, .. } => note.clone(),
            HostSearch::Error { message } => message.clone(),
        }
    }

    /// The state an `{"end"}` line means.
    pub fn from_end(e: &SearchEnd) -> HostSearch {
        let (hits, more) = (e.hits, e.more);
        match (e.state, &e.note) {
            (IndexState::Unavailable, note) => HostSearch::Unavailable {
                hits,
                note: note.clone().unwrap_or_else(|| "history unavailable".into()),
            },
            (IndexState::Indexing, _) => HostSearch::Indexing {
                hits,
                more,
                pct: e.progress.map_or(0, |p| p.percent()),
            },
            (IndexState::Paused, _) => HostSearch::Paused {
                hits,
                more,
                reason: PausedReason::Disk,
            },
            _ => HostSearch::Done { hits, more },
        }
    }

    pub fn is_final(&self) -> bool {
        !matches!(self, HostSearch::Searching)
    }
}

/// One host of a fan-out; `client = None` = not connected (no attempt).
pub struct HostTarget {
    pub label: String,
    pub client: Option<Client>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostEvent {
    State(HostSearch),
    Source(SourceInfo),
    Hit(Hit),
}

/// A search over several hosts at once (desktop, `divider search
/// --all-hosts`).
pub struct MultiSearch {
    rx: mpsc::UnboundedReceiver<(String, HostEvent)>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

/// How long a host may take to come back after a handover.
const RECONNECT: Duration = Duration::from_secs(30);

impl MultiSearch {
    pub fn start(hosts: Vec<HostTarget>, params: SearchParams) -> MultiSearch {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut tasks = Vec::new();
        for h in hosts {
            let tx = tx.clone();
            let params = params.clone();
            tasks.push(tokio::spawn(async move {
                let label = h.label.clone();
                let send = |e: HostEvent| {
                    let _ = tx.send((label.clone(), e));
                };
                let Some(client) = h.client else {
                    send(HostEvent::State(HostSearch::NotConnected));
                    return;
                };
                send(HostEvent::State(HostSearch::Searching));
                let state = search_host(&client, &params, &send).await;
                send(HostEvent::State(state));
            }));
        }
        MultiSearch { rx, tasks }
    }

    pub async fn next(&mut self) -> Option<(String, HostEvent)> {
        self.rx.recv().await
    }

    pub fn cancel(self) {}
}

impl Drop for MultiSearch {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

/// One host's search, re-run once after a handover with the same lineage;
/// hits already delivered are not repeated.
async fn search_host(
    client: &Client,
    params: &SearchParams,
    send: &impl Fn(HostEvent),
) -> HostSearch {
    let lineage = client.lineage();
    let mut seen_hits: HashSet<(String, u64, u32)> = HashSet::new();
    let mut seen_sources: HashSet<String> = HashSet::new();
    let mut retried = false;
    loop {
        let mut stream = match client.history_search(params.clone()).await {
            Ok(s) => s,
            Err(e) => return error_state(e),
        };
        loop {
            match stream.next().await {
                Some(Ok(SearchLine::Source(s))) => {
                    if seen_sources.insert(s.id.to_string()) {
                        send(HostEvent::Source(s));
                    }
                }
                Some(Ok(SearchLine::Hit(hit))) => {
                    if seen_hits.insert((hit.source.to_string(), hit.pos, hit.part)) {
                        send(HostEvent::Hit(hit));
                    }
                }
                Some(Ok(SearchLine::End(e))) => {
                    let mut st = HostSearch::from_end(&e);
                    if let HostSearch::Done { hits, .. }
                    | HostSearch::Indexing { hits, .. }
                    | HostSearch::Paused { hits, .. }
                    | HostSearch::Unavailable { hits, .. } = &mut st
                    {
                        *hits = seen_hits.len() as u32;
                    }
                    return st;
                }
                Some(Err(Error::Disconnected)) => break,
                Some(Err(e)) => return error_state(e),
                None => {
                    return HostSearch::Done {
                        hits: seen_hits.len() as u32,
                        more: false,
                    };
                }
            }
        }
        if retried {
            return HostSearch::Error {
                message: "disconnected".into(),
            };
        }
        retried = true;
        // Wait for the reconnect; only the same lineage (a handover) re-runs.
        let mut state = client.state();
        let back = tokio::time::timeout(RECONNECT, async {
            loop {
                if *state.borrow() == crate::ConnectionState::Connected {
                    return true;
                }
                if state.changed().await.is_err() {
                    return false;
                }
            }
        })
        .await
        .unwrap_or(false);
        if !back || client.lineage() != lineage {
            return HostSearch::Error {
                message: "disconnected".into(),
            };
        }
    }
}

fn error_state(e: Error) -> HostSearch {
    match e {
        Error::Rpc(r) if r.code == code::HISTORY_UNSUPPORTED => HostSearch::NoHistory,
        Error::Stream { message, .. } => HostSearch::Error { message },
        Error::Disconnected => HostSearch::Error {
            message: "disconnected".into(),
        },
        e => HostSearch::Error {
            message: e.to_string(),
        },
    }
}

/// Row index (0 = top of history) of the row containing `needle` (fold
/// match) nearest to `estimate`, within ±`window` rows; for a logical line
/// wrapped over rows (`wrapped[i]`: row i continues on row i+1) the match
/// is made on the joined line and its first row returned.
pub fn nearest_row(
    rows: &[&str],
    wrapped: &[bool],
    estimate: usize,
    needle: &str,
    window: usize,
) -> Option<usize> {
    let q = fold(needle.trim_end());
    if q.is_empty() || rows.is_empty() {
        return None;
    }
    let lo = estimate.saturating_sub(window);
    let hi = (estimate + window).min(rows.len() - 1);
    let mut best: Option<usize> = None;
    let mut r = lo;
    // Back up to the start of the logical line holding `lo`.
    while r > 0 && wrapped.get(r - 1).copied().unwrap_or(false) {
        r -= 1;
    }
    while r <= hi {
        let start = r;
        let mut line = String::from(rows[r]);
        while wrapped.get(r).copied().unwrap_or(false) && r + 1 < rows.len() {
            r += 1;
            line.push_str(rows[r]);
        }
        if fold(&line).contains(&q) {
            let d = start.abs_diff(estimate);
            if best.is_none_or(|b| d < b.abs_diff(estimate)) {
                best = Some(start);
            }
        }
        r += 1;
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_row_cases() {
        let rows = ["a", "target x", "b", "c", "target x", "long tar", "get end"];
        let wrapped = [false, false, false, false, false, true, false];
        // Exact and shifted.
        assert_eq!(nearest_row(&rows, &wrapped, 1, "target x", 200), Some(1));
        assert_eq!(nearest_row(&rows, &wrapped, 3, "target x", 200), Some(4));
        // A wrapped logical line: its first row.
        assert_eq!(nearest_row(&rows, &wrapped, 6, "long target", 200), Some(5));
        assert_eq!(nearest_row(&rows, &wrapped, 1, "absent", 200), None);
        assert_eq!(nearest_row(&rows, &wrapped, 1, "target x", 0), Some(1));
    }

    #[test]
    fn host_texts() {
        assert_eq!(
            HostSearch::Done {
                hits: 12,
                more: false
            }
            .text(),
            "12 hits"
        );
        assert_eq!(
            HostSearch::Done {
                hits: 100,
                more: true
            }
            .text(),
            "100+ hits"
        );
        assert_eq!(
            HostSearch::Paused {
                hits: 1,
                more: false,
                reason: PausedReason::Disk
            }
            .text(),
            "1 hit · paused: disk almost full"
        );
        assert_eq!(HostSearch::NoHistory.text(), "older Divider: no history");
        let end = SearchEnd {
            hits: 3,
            more: false,
            elapsed_ms: 1,
            state: IndexState::Indexing,
            progress: Some(divider_proto::history::Progress {
                done_bytes: 42,
                total_bytes: 100,
            }),
            note: None,
        };
        assert_eq!(HostSearch::from_end(&end).text(), "3 hits · indexing 42 %");
    }
}
