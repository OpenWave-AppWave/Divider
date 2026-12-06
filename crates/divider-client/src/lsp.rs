//! Language servers on a host, client side (spec 016
//! contracts/client-api.md): typed `lsp.*` calls and `LspConn`, one `lsp`
//! stream carrying LSP JSON-RPC as JSON lines at `Background` priority. LSP
//! params and results stay `serde_json::Value`; the desktop converts them.
//! No reconnect logic here: the desktop re-opens after `Closed`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};

pub use divider_proto::lsp::languages;
pub use divider_proto::lsp::uri::{canonical_uri, path_to_uri, uri_to_path};
use divider_proto::lsp::{
    LSP_MESSAGE_MAX, LinesParams, LinesResult, ListResult, ResolveParams, ResolveResult,
    StopParams, StopResult,
};
pub use divider_proto::lsp::{
    LineLocation, LspParams, Reason, Resolved, STREAM_LSP, ServerInfo, ServerState, Status,
};
use divider_proto::rpc::{capability, code, method};
use divider_proto::{Priority, fs::parse_close_message};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::{Client, Error, RpcError};

/// Events queued per conn before the reader waits.
const EVENTS: usize = 1024;

/// Which servers `lsp_stop` stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopTarget {
    Id(u32),
    All,
}

/// What a server or the daemon sent besides responses.
#[derive(Debug)]
pub enum LspEvent {
    Status(Box<Status>),
    DocumentTaken(String),
    /// A file's (`Some(uri)`) or the server's diagnostics were cut.
    Truncated(Option<String>),
    /// `PublishDiagnosticsParams`.
    Diagnostics(Value),
    /// `ProgressParams`.
    Progress(Value),
    /// `ShowMessageParams`.
    Message(Value),
    /// The server asked for diagnostics to be pulled again
    /// (`workspace/diagnostic/refresh`).
    DiagnosticRefresh,
    /// A forwarded `workspace/applyEdit`; answer with `respond`.
    ApplyEdit {
        id: Value,
        params: Value,
    },
    /// The stream ended (`None`: END after `stopped`).
    Closed(Option<Error>),
}

impl LspEvent {
    /// Events of one kind and subject that a newer one replaces when the
    /// queue is full.
    fn latest_key(&self) -> Option<String> {
        match self {
            LspEvent::Diagnostics(p) => Some(format!("d{}", p["uri"])),
            LspEvent::Progress(p) => Some(format!("p{}", p["token"])),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum LspError {
    /// An LSP or Divider error code.
    #[error("{message} (code {code})")]
    Rpc {
        code: i64,
        message: String,
        data: Option<Value>,
    },
    #[error("the language server connection ended")]
    Disconnected,
}

type Pending = Arc<Mutex<HashMap<i64, oneshot::Sender<Result<Value, LspError>>>>>;

enum Outgoing {
    Line(Vec<u8>),
    Close,
}

/// One `lsp` stream to a server on the host.
pub struct LspConn {
    out: mpsc::UnboundedSender<Outgoing>,
    pending: Pending,
    next: AtomicI64,
    events: Option<mpsc::Receiver<LspEvent>>,
}

fn line(v: &Value) -> Vec<u8> {
    let mut b = serde_json::to_vec(v).expect("serializes");
    b.push(b'\n');
    b
}

/// Sends `$/cancelRequest` when a request's future is dropped unanswered.
struct CancelGuard<'a> {
    conn: &'a LspConn,
    id: i64,
    armed: bool,
}

impl Drop for CancelGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.conn.pending.lock().expect("pending").remove(&self.id);
            let _ = self.conn.notify("$/cancelRequest", json!({"id": self.id}));
        }
    }
}

impl LspConn {
    /// Sends a request and waits for its response; dropping the future
    /// sends `$/cancelRequest`.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, LspError> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().expect("pending").insert(id, tx);
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if self.out.send(Outgoing::Line(line(&msg))).is_err() {
            self.pending.lock().expect("pending").remove(&id);
            return Err(LspError::Disconnected);
        }
        let mut guard = CancelGuard {
            conn: self,
            id,
            armed: true,
        };
        let r = rx.await.unwrap_or(Err(LspError::Disconnected));
        guard.armed = false;
        r
    }

    pub fn notify(&self, method: &str, params: Value) -> Result<(), LspError> {
        let msg = json!({"jsonrpc": "2.0", "method": method, "params": params});
        self.out
            .send(Outgoing::Line(line(&msg)))
            .map_err(|_| LspError::Disconnected)
    }

    /// Answers a forwarded server request (`LspEvent::ApplyEdit`).
    pub fn respond(&self, id: Value, result: Result<Value, (i64, String)>) -> Result<(), LspError> {
        let msg = match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err((code, message)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
            }
        };
        self.out
            .send(Outgoing::Line(line(&msg)))
            .map_err(|_| LspError::Disconnected)
    }

    /// The events, in arrival order (once per conn).
    pub fn events(&mut self) -> mpsc::Receiver<LspEvent> {
        self.events.take().expect("events() is taken once")
    }

    /// Detaches (END); the daemon answers END.
    pub fn close(self) {
        let _ = self.out.send(Outgoing::Close);
    }
}

/// The reader/writer task of one conn.
async fn run(
    mut stream: crate::stream::Stream,
    first: Vec<u8>,
    mut out: mpsc::UnboundedReceiver<Outgoing>,
    pending: Pending,
    events: mpsc::Sender<LspEvent>,
) {
    let mut buf = first;
    let mut stash: Vec<LspEvent> = Vec::new();
    let mut closing = false;
    let end: Option<Error> = 'run: loop {
        // Complete lines first.
        let mut start = 0;
        while let Some(i) = buf[start..].iter().position(|b| *b == b'\n') {
            let l = &buf[start..start + i];
            start += i + 1;
            if l.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let Ok(msg) = serde_json::from_slice::<Value>(l) else {
                continue;
            };
            if let Some(ev) = dispatch(msg, &pending) {
                deliver(ev, &events, &mut stash).await;
            }
        }
        buf.drain(..start);
        if buf.len() > LSP_MESSAGE_MAX {
            break 'run Some(Error::Rpc(RpcError::new(
                code::FS_IO_ERROR,
                "message too large",
            )));
        }
        flush_stash(&events, &mut stash);
        tokio::select! {
            data = stream.recv() => match data {
                Some(Ok(d)) => buf.extend_from_slice(&d),
                Some(Err(e)) => break 'run Some(e),
                None => break 'run None,
            },
            o = out.recv(), if !closing => match o {
                Some(Outgoing::Line(b)) => {
                    if let Err(e) = stream.send(&b).await {
                        break 'run Some(e);
                    }
                }
                Some(Outgoing::Close) => {
                    closing = true;
                    stream.finish();
                }
                // The conn was dropped: cancel the stream.
                None => break 'run None,
            },
        }
    };
    for (_, tx) in pending.lock().expect("pending").drain() {
        let _ = tx.send(Err(LspError::Disconnected));
    }
    flush_stash(&events, &mut stash);
    let _ = events.send(LspEvent::Closed(end)).await;
}

/// Queues `ev`; when the queue is full, diagnostics and progress replace
/// an older stashed one of the same subject, others wait.
async fn deliver(ev: LspEvent, events: &mpsc::Sender<LspEvent>, stash: &mut Vec<LspEvent>) {
    flush_stash(events, stash);
    let ev = match events.try_send(ev) {
        Ok(()) => return,
        Err(mpsc::error::TrySendError::Closed(_)) => return,
        Err(mpsc::error::TrySendError::Full(ev)) => ev,
    };
    match ev.latest_key() {
        Some(k) => {
            stash.retain(|e| e.latest_key().as_deref() != Some(&k));
            stash.push(ev);
        }
        None => {
            let _ = events.send(ev).await;
        }
    }
}

fn flush_stash(events: &mpsc::Sender<LspEvent>, stash: &mut Vec<LspEvent>) {
    while !stash.is_empty() {
        match events.try_send(stash.remove(0)) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(ev)) => {
                stash.insert(0, ev);
                return;
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                stash.clear();
                return;
            }
        }
    }
}

/// A response goes to its request; anything else becomes an event.
fn dispatch(msg: Value, pending: &Pending) -> Option<LspEvent> {
    let method = msg.get("method").and_then(Value::as_str);
    let id = msg.get("id");
    match (method, id) {
        (None, Some(id)) => {
            let tx = id
                .as_i64()
                .and_then(|i| pending.lock().expect("pending").remove(&i))?;
            let r = match msg.get("error") {
                Some(e) => Err(LspError::Rpc {
                    code: e.get("code").and_then(Value::as_i64).unwrap_or(0),
                    message: e
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                    data: e.get("data").cloned(),
                }),
                None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
            };
            let _ = tx.send(r);
            None
        }
        (Some(m), id) => {
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            match (m, id) {
                ("workspace/applyEdit", Some(id)) => Some(LspEvent::ApplyEdit {
                    id: id.clone(),
                    params,
                }),
                (divider_proto::lsp::STATUS, None) => serde_json::from_value(params)
                    .ok()
                    .map(|s| LspEvent::Status(Box::new(s))),
                (divider_proto::lsp::DOCUMENT_TAKEN, None) => params
                    .get("uri")
                    .and_then(Value::as_str)
                    .map(|u| LspEvent::DocumentTaken(u.to_owned())),
                (divider_proto::lsp::TRUNCATED, None) => Some(LspEvent::Truncated(
                    params.get("uri").and_then(Value::as_str).map(str::to_owned),
                )),
                (divider_proto::lsp::DIAGNOSTIC_REFRESH, None) => Some(LspEvent::DiagnosticRefresh),
                ("textDocument/publishDiagnostics", None) => Some(LspEvent::Diagnostics(params)),
                ("$/progress", None) => Some(LspEvent::Progress(params)),
                ("window/showMessage", None) => Some(LspEvent::Message(params)),
                _ => None,
            }
        }
        _ => None,
    }
}

fn unsupported() -> Error {
    Error::Rpc(RpcError::new(
        code::LSP_UNSUPPORTED,
        "the host runs an older Divider without language features",
    ))
}

impl Client {
    /// The daemon negotiated `lsp`, `files` and `streams`.
    pub fn has_lsp(&self) -> bool {
        let info = self.info();
        info.has(capability::LSP) && info.has(capability::FILES) && info.has(capability::STREAMS)
    }

    async fn lsp_call<T: DeserializeOwned>(
        &self,
        name: &str,
        params: impl serde::Serialize + Clone,
    ) -> Result<T, Error> {
        if !self.has_lsp() {
            return Err(unsupported());
        }
        let link = self.shared.link()?;
        match link.call(name, params.clone()).await {
            Err(Error::Rpc(e)) if e.code == code::HANDOVER => {
                self.shared.next_link(&link).await?.call(name, params).await
            }
            r => r,
        }
    }

    pub async fn lsp_resolve(&self, paths: &[String]) -> Result<Vec<Resolved>, Error> {
        let r: ResolveResult = self
            .lsp_call(
                method::LSP_RESOLVE,
                ResolveParams {
                    paths: paths.to_vec(),
                },
            )
            .await?;
        Ok(r.items)
    }

    pub async fn lsp_list(&self) -> Result<Vec<ServerInfo>, Error> {
        let r: ListResult = self.lsp_call(method::LSP_LIST, json!({})).await?;
        Ok(r.servers)
    }

    pub async fn lsp_stop(&self, which: StopTarget) -> Result<u32, Error> {
        let p = match which {
            StopTarget::Id(id) => StopParams {
                id: Some(id),
                all: false,
            },
            StopTarget::All => StopParams {
                id: None,
                all: true,
            },
        };
        let r: StopResult = self.lsp_call(method::LSP_STOP, p).await?;
        Ok(r.stopped)
    }

    pub async fn lsp_lines(
        &self,
        locations: &[(String, u32)],
    ) -> Result<Vec<Option<String>>, Error> {
        let p = LinesParams {
            locations: locations
                .iter()
                .map(|(path, line)| LineLocation {
                    path: path.clone(),
                    line: *line,
                })
                .collect(),
        };
        let r: LinesResult = self.lsp_call(method::LSP_LINES, p).await?;
        Ok(r.lines)
    }

    /// Opens an `lsp` stream for `(server, root)`; refusals come back as
    /// `Error::Rpc` with the daemon's code.
    pub async fn open_lsp(&self, server: &str, root: &str) -> Result<LspConn, Error> {
        if !self.has_lsp() {
            return Err(unsupported());
        }
        let link = self.shared.link()?;
        let params = serde_json::to_value(LspParams {
            server: server.into(),
            root: root.into(),
        })
        .expect("serializes");
        let mut stream = crate::stream::open_at(
            &self.shared.streams,
            link,
            STREAM_LSP,
            params,
            Priority::Background,
        )?;
        // The daemon answers with its status first, or refuses.
        let first = match stream.recv().await {
            Some(Ok(d)) => d,
            Some(Err(Error::Stream { message, .. })) => {
                return Err(Error::Rpc(parse_close_message(&message)));
            }
            Some(Err(e)) => return Err(e),
            None => return Err(Error::Disconnected),
        };
        let (otx, orx) = mpsc::unbounded_channel();
        let (etx, erx) = mpsc::channel(EVENTS);
        let pending: Pending = Arc::default();
        tokio::spawn(run(stream, first, orx, pending.clone(), etx));
        Ok(LspConn {
            out: otx,
            pending,
            next: AtomicI64::new(1),
            events: Some(erx),
        })
    }
}

/// Columns between an editor (chars) and LSP position encodings.
pub mod encoding {
    /// An LSP `PositionEncodingKind`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum Encoding {
        Utf8,
        #[default]
        Utf16,
        Utf32,
    }

    impl Encoding {
        /// From `positionEncoding` (absent or unknown: utf-16).
        pub fn from_name(name: Option<&str>) -> Encoding {
            match name {
                Some("utf-8") => Encoding::Utf8,
                Some("utf-32") => Encoding::Utf32,
                _ => Encoding::Utf16,
            }
        }

        fn units(self, c: char) -> u32 {
            match self {
                Encoding::Utf8 => c.len_utf8() as u32,
                Encoding::Utf16 => c.len_utf16() as u32,
                Encoding::Utf32 => 1,
            }
        }
    }

    /// The `enc` column of char index `col` in `line` (no line break),
    /// clamped to the line's end.
    pub fn to_lsp(line: &str, col: usize, enc: Encoding) -> u32 {
        line.chars().take(col).map(|c| enc.units(c)).sum()
    }

    /// The char index of `enc` column `col` in `line`, clamped to the end
    /// (a column inside a character → that character's start).
    pub fn from_lsp(line: &str, col: u32, enc: Encoding) -> usize {
        let mut units = 0;
        for (i, c) in line.chars().enumerate() {
            let next = units + enc.units(c);
            if next > col {
                return i;
            }
            units = next;
        }
        line.chars().count()
    }

    #[cfg(test)]
    mod tests {
        use super::Encoding::{Utf8, Utf16, Utf32};
        use super::*;

        #[test]
        fn tables() {
            let line = "aé中😀b";
            // Columns after each char: a, é, 中, 😀, b.
            let after = [
                (Utf8, [1, 3, 6, 10, 11]),
                (Utf16, [1, 2, 3, 5, 6]),
                (Utf32, [1, 2, 3, 4, 5]),
            ];
            for (enc, cols) in after {
                for (i, want) in cols.iter().enumerate() {
                    assert_eq!(to_lsp(line, i + 1, enc), *want, "{enc:?} {i}");
                    assert_eq!(from_lsp(line, *want, enc), i + 1, "{enc:?} {want}");
                }
                assert_eq!(to_lsp(line, 99, enc), *cols.last().unwrap(), "past the end");
                assert_eq!(from_lsp(line, 999, enc), 5, "clamped");
            }
            // Inside the emoji's surrogate pair / UTF-8 bytes: its start.
            assert_eq!(from_lsp(line, 4, Utf16), 3);
            assert_eq!(from_lsp(line, 7, Utf8), 3);
            assert_eq!(from_lsp(line, 4, Utf8), 2);
            assert_eq!(to_lsp("", 3, Utf16), 0);
            assert_eq!(Encoding::from_name(Some("utf-32")), Utf32);
            assert_eq!(Encoding::from_name(None), Utf16);
        }
    }
}
