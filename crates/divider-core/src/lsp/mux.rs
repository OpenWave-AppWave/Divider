//! One language server shared by many client streams
//! (contracts/lsp-stream.md): request ids rewritten and routed back, the
//! method allowlist, server requests answered by the daemon, the document
//! rule (last editor drives, daemon versions, no text kept), canonical URIs
//! with the alias table, and the diagnostics and progress caches replayed
//! to streams that attach later. Pure: messages in, `Out` actions out; the
//! server task (`server.rs`) does the I/O.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use divider_proto::fs::HostPlatform;
use divider_proto::lsp::{
    self, ALLOWED_REQUESTS, DIAG_PER_FILE, DIAG_PER_SERVER, LSP_QUEUE_MAX, uri,
};
use divider_proto::rpc::{RpcError, code};
use serde_json::{Map, Value, json};

/// A client stream attached to the server.
pub type StreamRef = u64;

/// How long a `workspace/executeCommand` makes its stream the target of
/// `workspace/applyEdit`.
pub const APPLY_EDIT_WINDOW: Duration = Duration::from_secs(10);

/// LSP error codes the daemon answers with.
pub const SERVER_NOT_INITIALIZED: i64 = -32002;
pub const REQUEST_FAILED: i64 = -32803;

/// What the server task does next.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    Server(Value),
    Stream(StreamRef, Value),
    /// End stream with ERROR.
    Fail(StreamRef, RpcError),
    /// A line for the server's log file.
    Log(String),
}

/// Requests the daemon itself sends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonReq {
    Initialize,
    Shutdown,
}

#[derive(Debug)]
enum Pending {
    Client { stream: StreamRef, id: Value },
    Daemon(DaemonReq),
}

#[derive(Default)]
struct StreamState {
    queued: Vec<Value>,
    queued_bytes: usize,
    docs: HashSet<String>,
    dropped: HashSet<String>,
}

struct Doc {
    holders: BTreeSet<StreamRef>,
    driver: Option<StreamRef>,
    version: i64,
}

pub struct Mux {
    platform: HostPlatform,
    root_uri: String,
    root_name: String,
    /// `[lsp.servers.<name>.settings]` as JSON.
    settings: Value,
    ready: bool,
    streams: BTreeMap<StreamRef, StreamState>,
    docs: HashMap<String, Doc>,
    pending: HashMap<i64, Pending>,
    /// Server requests forwarded to a stream: daemon id → (stream, server's id).
    forwarded: HashMap<i64, (StreamRef, Value)>,
    next_req: i64,
    progress: BTreeMap<String, Value>,
    diagnostics: BTreeMap<String, Vec<Value>>,
    total: usize,
    truncated_files: HashSet<String>,
    truncated_server: bool,
    /// Real URI (prefix) → the URI the client used; longest first.
    aliases: Vec<(String, String)>,
    registrations: Vec<Value>,
    last_command: Option<(StreamRef, Instant)>,
    out: Vec<Out>,
}

fn method_of(msg: &Value) -> Option<&str> {
    msg.get("method").and_then(Value::as_str)
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn result(id: Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

fn text_document_uri(msg: &Value) -> Option<String> {
    msg.pointer("/params/textDocument/uri")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

impl Mux {
    /// `root` and `root_real` are host paths: the one clients use and its
    /// canonical (symlink-free) form.
    pub fn new(platform: HostPlatform, root: &str, root_real: &str, settings: Value) -> Mux {
        let root_uri = uri::path_to_uri(root, platform);
        let real_uri = uri::path_to_uri(root_real, platform);
        let root_name = root
            .trim_end_matches(['/', '\\'])
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(root)
            .to_owned();
        let mut mux = Mux {
            platform,
            root_uri: root_uri.clone(),
            root_name,
            settings,
            ready: false,
            streams: BTreeMap::new(),
            docs: HashMap::new(),
            pending: HashMap::new(),
            forwarded: HashMap::new(),
            next_req: 1,
            progress: BTreeMap::new(),
            diagnostics: BTreeMap::new(),
            total: 0,
            truncated_files: HashSet::new(),
            truncated_server: false,
            aliases: Vec::new(),
            registrations: Vec::new(),
            last_command: None,
            out: Vec::new(),
        };
        if real_uri != root_uri {
            mux.add_alias(real_uri, root_uri);
        }
        mux
    }

    /// The actions produced so far.
    pub fn take(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    pub fn root_uri(&self) -> &str {
        &self.root_uri
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn streams(&self) -> usize {
        self.streams.len()
    }

    pub fn has_stream(&self, s: StreamRef) -> bool {
        self.streams.contains_key(&s)
    }

    pub fn documents(&self) -> usize {
        self.docs.len()
    }

    pub fn diagnostics(&self) -> usize {
        self.total
    }

    pub fn registrations(&self) -> &[Value] {
        &self.registrations
    }

    fn add_alias(&mut self, real: String, client: String) {
        self.aliases.retain(|(r, _)| *r != real);
        self.aliases.push((real, client));
        self.aliases.sort_by_key(|a| std::cmp::Reverse(a.0.len()));
    }

    /// A request of the daemon's own (`initialize`, `shutdown`).
    pub fn daemon_request(&mut self, method: &str, params: Value, req: DaemonReq) {
        let id = self.next_id();
        self.pending.insert(id, Pending::Daemon(req));
        self.out.push(Out::Server(
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
        ));
    }

    /// A notification of the daemon's own.
    pub fn daemon_notify(&mut self, method: &str, params: Value) {
        self.out.push(Out::Server(notification(method, params)));
    }

    fn next_id(&mut self) -> i64 {
        let id = self.next_req;
        self.next_req += 1;
        id
    }

    /// Sends `msg` to every attached stream.
    pub fn broadcast(&mut self, msg: &Value) {
        for s in self.streams.keys() {
            self.out.push(Out::Stream(*s, msg.clone()));
        }
    }

    /// Attaches stream `s`; `status` is its first message. After `ready`,
    /// cached diagnostics (path order) and active progress follow.
    pub fn attach(&mut self, s: StreamRef, status: Value) {
        self.streams.entry(s).or_default();
        self.out.push(Out::Stream(s, status));
        if self.ready {
            self.replay(s);
        }
    }

    fn replay(&mut self, s: StreamRef) {
        for (u, diags) in &self.diagnostics {
            self.out.push(Out::Stream(
                s,
                notification(
                    "textDocument/publishDiagnostics",
                    json!({"uri": u, "diagnostics": diags}),
                ),
            ));
        }
        for p in self.progress.values() {
            self.out
                .push(Out::Stream(s, notification("$/progress", p.clone())));
        }
    }

    /// The server answered `initialize`: queued notifications go out (in
    /// stream order). The caller then sends status `ready`, after which
    /// `replay_all` is not needed (caches are empty after a start).
    pub fn set_ready(&mut self) {
        self.ready = true;
        let queued: Vec<(StreamRef, Vec<Value>)> = self
            .streams
            .iter_mut()
            .map(|(s, st)| {
                st.queued_bytes = 0;
                (*s, std::mem::take(&mut st.queued))
            })
            .collect();
        for (s, msgs) in queued {
            for m in msgs {
                self.client(s, m, 0, Instant::now());
            }
        }
    }

    /// The server exited or is being stopped: pending client requests are
    /// answered `LSP_SERVER_EXITED` with `message`; documents, caches and
    /// forwarded requests are forgotten.
    pub fn reset(&mut self, message: &str) {
        self.ready = false;
        for (_, p) in self.pending.drain() {
            if let Pending::Client { stream, id } = p {
                self.out.push(Out::Stream(
                    stream,
                    error(id, code::LSP_SERVER_EXITED, message),
                ));
            }
        }
        self.forwarded.clear();
        self.docs.clear();
        for st in self.streams.values_mut() {
            st.docs.clear();
        }
        let root = self.root_uri.clone();
        self.aliases.retain(|(_, client)| *client == root);
        self.diagnostics.clear();
        self.total = 0;
        self.truncated_files.clear();
        self.truncated_server = false;
        self.progress.clear();
        self.registrations.clear();
    }

    /// Stream `s` ends (END, CANCEL, connection end).
    pub fn detach(&mut self, s: StreamRef) {
        let Some(st) = self.streams.remove(&s) else {
            return;
        };
        let mine: Vec<i64> = self
            .pending
            .iter()
            .filter(|(_, p)| matches!(p, Pending::Client { stream, .. } if *stream == s))
            .map(|(id, _)| *id)
            .collect();
        for id in mine {
            self.pending.remove(&id);
            if self.ready {
                self.out.push(Out::Server(notification(
                    "$/cancelRequest",
                    json!({"id": id}),
                )));
            }
        }
        let forwarded: Vec<i64> = self
            .forwarded
            .iter()
            .filter(|(_, (stream, _))| *stream == s)
            .map(|(id, _)| *id)
            .collect();
        for id in forwarded {
            if let Some((_, server_id)) = self.forwarded.remove(&id) {
                self.out
                    .push(Out::Server(result(server_id, json!({"applied": false}))));
            }
        }
        for u in st.docs {
            self.close_doc(s, &u);
        }
        if self.last_command.is_some_and(|(c, _)| c == s) {
            self.last_command = None;
        }
    }

    fn reply(&mut self, s: StreamRef, msg: Value) {
        self.out.push(Out::Stream(s, msg));
    }

    /// A message from client stream `s` (`size`: its encoded length).
    pub fn client(&mut self, s: StreamRef, mut msg: Value, size: usize, now: Instant) {
        if !self.streams.contains_key(&s) {
            return;
        }
        let id = msg.get("id").cloned();
        let method = method_of(&msg).map(str::to_owned);
        match (method, id) {
            (Some(m), Some(id)) => self.client_request(s, msg, &m, id, now),
            (Some(m), None) => {
                if !self.ready {
                    let st = self.streams.get_mut(&s).expect("attached");
                    st.queued_bytes += size;
                    if st.queued_bytes > LSP_QUEUE_MAX {
                        st.queued.clear();
                        self.out.push(Out::Fail(
                            s,
                            RpcError::new(
                                code::LSP_LIMIT,
                                "too much queued before the server was ready",
                            ),
                        ));
                        return;
                    }
                    st.queued.push(msg);
                    return;
                }
                self.client_notification(s, &mut msg, &m);
            }
            (None, Some(id)) => {
                // A response to a forwarded server request.
                let Some(daemon_id) = id.as_i64() else {
                    return;
                };
                match self.forwarded.get(&daemon_id) {
                    Some((stream, _)) if *stream == s => {
                        let (_, server_id) = self.forwarded.remove(&daemon_id).expect("present");
                        msg["id"] = server_id;
                        self.out.push(Out::Server(msg));
                    }
                    _ => {}
                }
            }
            (None, None) => {}
        }
    }

    fn client_request(&mut self, s: StreamRef, mut msg: Value, m: &str, id: Value, now: Instant) {
        if matches!(m, "initialize" | "shutdown" | "exit" | "initialized") {
            return self.reply(
                s,
                error(
                    id,
                    code::INVALID_REQUEST,
                    "the daemon manages the server's lifecycle",
                ),
            );
        }
        if !ALLOWED_REQUESTS.contains(&m) {
            return self.reply(
                s,
                error(id, code::METHOD_NOT_FOUND, &format!("{m} is not supported")),
            );
        }
        if !self.ready {
            return self.reply(
                s,
                error(
                    id,
                    SERVER_NOT_INITIALIZED,
                    "the language server is starting",
                ),
            );
        }
        let daemon_id = self.next_id();
        self.pending
            .insert(daemon_id, Pending::Client { stream: s, id });
        if m == "workspace/executeCommand" {
            self.last_command = Some((s, now));
        }
        msg["id"] = json!(daemon_id);
        self.out.push(Out::Server(msg));
    }

    fn client_notification(&mut self, s: StreamRef, msg: &mut Value, m: &str) {
        match m {
            "$/cancelRequest" => {
                let Some(cid) = msg.pointer("/params/id").cloned() else {
                    return;
                };
                let found = self.pending.iter().find_map(|(d, p)| match p {
                    Pending::Client { stream, id } if *stream == s && *id == cid => Some(*d),
                    _ => None,
                });
                if let Some(d) = found {
                    self.out.push(Out::Server(notification(
                        "$/cancelRequest",
                        json!({"id": d}),
                    )));
                }
            }
            "textDocument/didOpen" => self.did_open(s, msg),
            "textDocument/didChange" => self.did_change(s, msg),
            "textDocument/didSave" => {
                if let Some(u) = text_document_uri(msg)
                    && self.streams[&s].docs.contains(&u)
                {
                    self.out.push(Out::Server(msg.clone()));
                }
            }
            "textDocument/didClose" => {
                if let Some(u) = text_document_uri(msg)
                    && self
                        .streams
                        .get_mut(&s)
                        .is_some_and(|st| st.docs.remove(&u))
                {
                    self.close_doc(s, &u);
                }
            }
            other => {
                let st = self.streams.get_mut(&s).expect("attached");
                if st.dropped.insert(other.to_owned()) {
                    crate::log!("lsp: dropped client notification {other}");
                }
            }
        }
    }

    fn taken(&mut self, s: StreamRef, u: &str) {
        self.out.push(Out::Stream(
            s,
            notification(lsp::DOCUMENT_TAKEN, json!({"uri": u})),
        ));
    }

    /// Rules 1 and 2.
    fn did_open(&mut self, s: StreamRef, msg: &mut Value) {
        let Some(u) = text_document_uri(msg) else {
            return;
        };
        self.streams
            .get_mut(&s)
            .expect("attached")
            .docs
            .insert(u.clone());
        match self.docs.get_mut(&u) {
            None => {
                self.docs.insert(
                    u.clone(),
                    Doc {
                        holders: BTreeSet::from([s]),
                        driver: Some(s),
                        version: 1,
                    },
                );
                msg["params"]["textDocument"]["version"] = json!(1);
                self.alias_document(&u);
                self.out.push(Out::Server(msg.clone()));
            }
            Some(doc) => {
                doc.version += 1;
                doc.holders.insert(s);
                let previous = doc.driver.replace(s);
                let version = doc.version;
                let text = msg
                    .pointer("/params/textDocument/text")
                    .cloned()
                    .unwrap_or(json!(""));
                self.out.push(Out::Server(notification(
                    "textDocument/didChange",
                    json!({
                        "textDocument": {"uri": u, "version": version},
                        "contentChanges": [{"text": text}],
                    }),
                )));
                if let Some(p) = previous.filter(|p| *p != s) {
                    self.taken(p, &u);
                }
            }
        }
    }

    /// Rules 3, 4 and 5.
    fn did_change(&mut self, s: StreamRef, msg: &mut Value) {
        let Some(u) = text_document_uri(msg) else {
            return;
        };
        let Some(doc) = self.docs.get_mut(&u).filter(|d| d.holders.contains(&s)) else {
            return;
        };
        if doc.driver != Some(s) {
            let full = msg
                .pointer("/params/contentChanges/0")
                .is_some_and(|c| c.get("range").is_none());
            if !full {
                self.taken(s, &u);
                return;
            }
            if let Some(p) = doc.driver.replace(s) {
                doc.version += 1;
                let version = doc.version;
                msg["params"]["textDocument"]["version"] = json!(version);
                self.out.push(Out::Server(msg.clone()));
                self.taken(p, &u);
                return;
            }
        }
        doc.version += 1;
        msg["params"]["textDocument"]["version"] = json!(doc.version);
        self.out.push(Out::Server(msg.clone()));
    }

    /// Rule 6: `s` no longer holds `u`.
    fn close_doc(&mut self, s: StreamRef, u: &str) {
        let Some(doc) = self.docs.get_mut(u) else {
            return;
        };
        doc.holders.remove(&s);
        if doc.holders.is_empty() {
            self.docs.remove(u);
            self.aliases.retain(|(_, c)| c != u);
            self.out.push(Out::Server(notification(
                "textDocument/didClose",
                json!({"textDocument": {"uri": u}}),
            )));
        } else if doc.driver == Some(s) {
            doc.driver = None;
        }
    }

    /// An opened document whose real path differs gets an alias.
    fn alias_document(&mut self, u: &str) {
        let Some(path) = uri::uri_to_path(u, self.platform) else {
            return;
        };
        let Some(real) = real_path(std::path::Path::new(&path)) else {
            return;
        };
        let real_uri = uri::path_to_uri(&real, self.platform);
        if real_uri != u {
            self.add_alias(real_uri, u.to_owned());
        }
    }

    /// Canonical spelling, then the alias table.
    fn map_uri(&self, u: &str) -> Option<String> {
        let c = uri::canonical_uri(u, self.platform)?;
        for (real, client) in &self.aliases {
            if c == *real {
                return Some(client.clone());
            }
            if let Some(rest) = c.strip_prefix(real.as_str())
                && rest.starts_with('/')
            {
                return Some(format!("{client}{rest}"));
            }
        }
        Some(c)
    }

    fn rewrite(&self, v: &mut Value) {
        match v {
            Value::String(s) if s.starts_with("file:") => {
                if let Some(m) = self.map_uri(s) {
                    *s = m;
                }
            }
            Value::Array(a) => a.iter_mut().for_each(|x| self.rewrite(x)),
            Value::Object(o) => {
                if o.keys().any(|k| k.starts_with("file:")) {
                    let old = std::mem::take(o);
                    let mut new = Map::new();
                    for (k, mut x) in old {
                        self.rewrite(&mut x);
                        let k = if k.starts_with("file:") {
                            self.map_uri(&k).unwrap_or(k)
                        } else {
                            k
                        };
                        new.insert(k, x);
                    }
                    *o = new;
                } else {
                    o.values_mut().for_each(|x| self.rewrite(x));
                }
            }
            _ => {}
        }
    }

    /// A message from the server; a response to a daemon request is
    /// returned (`Ok(result)` or `Err(error object)`).
    pub fn server(
        &mut self,
        mut msg: Value,
        now: Instant,
    ) -> Option<(DaemonReq, Result<Value, Value>)> {
        let id = msg.get("id").cloned();
        let method = method_of(&msg).map(str::to_owned);
        match (method, id) {
            (None, Some(id)) => {
                let pending = id.as_i64().and_then(|i| self.pending.remove(&i))?;
                match pending {
                    Pending::Daemon(req) => {
                        let r = match msg.get("error") {
                            Some(e) => Err(e.clone()),
                            None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                        };
                        return Some((req, r));
                    }
                    Pending::Client { stream, id } => {
                        if self.streams.contains_key(&stream) {
                            self.rewrite(&mut msg);
                            msg["id"] = id;
                            self.out.push(Out::Stream(stream, msg));
                        }
                    }
                }
            }
            (Some(m), Some(id)) => self.server_request(&m, id, msg, now),
            (Some(m), None) => self.server_notification(&m, msg),
            (None, None) => {}
        }
        None
    }

    /// A server message over the size limit was dropped; `id` if its id
    /// could be read (a pending client request is answered).
    pub fn server_oversize(&mut self, id: Option<i64>) {
        if let Some(Pending::Client { stream, id }) = id.and_then(|i| self.pending.remove(&i)) {
            self.out.push(Out::Stream(
                stream,
                error(
                    id,
                    REQUEST_FAILED,
                    "the language server's answer was too large",
                ),
            ));
        }
    }

    fn configuration(&self, section: Option<&str>) -> Value {
        let Some(section) = section.filter(|s| !s.is_empty()) else {
            return self.settings.clone();
        };
        let mut v = &self.settings;
        for part in section.split('.') {
            match v.get(part) {
                Some(x) => v = x,
                None => return Value::Null,
            }
        }
        v.clone()
    }

    fn server_request(&mut self, m: &str, id: Value, mut msg: Value, now: Instant) {
        let answer = match m {
            "workspace/configuration" => {
                let items = msg
                    .pointer("/params/items")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                Value::Array(
                    items
                        .iter()
                        .map(|i| self.configuration(i.get("section").and_then(Value::as_str)))
                        .collect(),
                )
            }
            "client/registerCapability" | "client/unregisterCapability" => {
                if let Some(p) = msg.get("params") {
                    self.registrations.push(p.clone());
                }
                Value::Null
            }
            "window/workDoneProgress/create" => Value::Null,
            "workspace/workspaceFolders" => {
                json!([{"uri": self.root_uri, "name": self.root_name}])
            }
            "window/showMessageRequest" => {
                let p = msg.get("params").cloned().unwrap_or(json!({}));
                let shown = json!({"type": p.get("type").cloned().unwrap_or(json!(3)),
                    "message": p.get("message").cloned().unwrap_or(json!(""))});
                self.broadcast(&notification("window/showMessage", shown));
                Value::Null
            }
            "window/showDocument" => json!({"success": false}),
            "workspace/diagnostic/refresh" => {
                self.broadcast(&notification(lsp::DIAGNOSTIC_REFRESH, json!({})));
                Value::Null
            }
            "workspace/applyEdit" => {
                let target = self
                    .last_command
                    .filter(|(s, at)| {
                        now.saturating_duration_since(*at) <= APPLY_EDIT_WINDOW
                            && self.streams.contains_key(s)
                    })
                    .map(|(s, _)| s);
                let Some(s) = target else {
                    self.out.push(Out::Server(result(
                        id,
                        json!({"applied": false, "failureReason": "no editor is waiting for this edit"}),
                    )));
                    return;
                };
                let daemon_id = self.next_id();
                self.forwarded.insert(daemon_id, (s, id));
                self.rewrite(&mut msg);
                msg["id"] = json!(daemon_id);
                self.out.push(Out::Stream(s, msg));
                return;
            }
            _ => {
                self.out.push(Out::Server(error(
                    id,
                    code::METHOD_NOT_FOUND,
                    &format!("{m} is not supported by Divider"),
                )));
                return;
            }
        };
        self.out.push(Out::Server(result(id, answer)));
    }

    fn server_notification(&mut self, m: &str, mut msg: Value) {
        match m {
            "textDocument/publishDiagnostics" => {
                self.rewrite(&mut msg);
                let Some(u) = msg.pointer("/params/uri").and_then(Value::as_str) else {
                    return;
                };
                let u = u.to_owned();
                let diags = match msg.pointer_mut("/params/diagnostics") {
                    Some(Value::Array(a)) => std::mem::take(a),
                    _ => Vec::new(),
                };
                let kept = self.store_diagnostics(&u, diags);
                self.broadcast(&notification(
                    "textDocument/publishDiagnostics",
                    json!({"uri": u, "diagnostics": kept}),
                ));
            }
            "$/progress" => {
                let Some(p) = msg.get("params").cloned() else {
                    return;
                };
                let token = p.get("token").map(Value::to_string).unwrap_or_default();
                match p.pointer("/value/kind").and_then(Value::as_str) {
                    Some("begin") => {
                        self.progress.insert(token, p.clone());
                    }
                    Some("report") => {
                        if let Some(stored) = self.progress.get_mut(&token)
                            && let (Some(Value::Object(dst)), Some(Value::Object(src))) =
                                (stored.get_mut("value"), p.get("value"))
                        {
                            for (k, v) in src {
                                if k != "kind" {
                                    dst.insert(k.clone(), v.clone());
                                }
                            }
                        }
                    }
                    Some("end") => {
                        self.progress.remove(&token);
                    }
                    _ => {}
                }
                self.broadcast(&msg);
            }
            "window/showMessage" => self.broadcast(&msg),
            "window/logMessage" => {
                let text = msg
                    .pointer("/params/message")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                self.out.push(Out::Log(text.to_owned()));
            }
            "telemetry/event" => {
                let p = msg.get("params").cloned().unwrap_or(Value::Null);
                self.out.push(Out::Log(format!("telemetry: {p}")));
            }
            _ => {}
        }
    }

    /// Caches a file's diagnostics within the caps; returns those kept.
    fn store_diagnostics(&mut self, u: &str, mut diags: Vec<Value>) -> Vec<Value> {
        for d in &mut diags {
            if let Some(o) = d.as_object_mut() {
                o.remove("version");
            }
        }
        if let Some(old) = self.diagnostics.remove(u) {
            self.total -= old.len();
        }
        let file_cut = diags.len() > DIAG_PER_FILE;
        diags.truncate(DIAG_PER_FILE);
        let room = DIAG_PER_SERVER - self.total;
        let server_cut = diags.len() > room;
        diags.truncate(room);
        self.total += diags.len();
        if !diags.is_empty() {
            self.diagnostics.insert(u.to_owned(), diags.clone());
        }
        if file_cut {
            if self.truncated_files.insert(u.to_owned()) {
                self.broadcast(&notification(lsp::TRUNCATED, json!({"uri": u})));
            }
        } else {
            self.truncated_files.remove(u);
        }
        if server_cut {
            if !self.truncated_server {
                self.truncated_server = true;
                self.broadcast(&notification(lsp::TRUNCATED, json!({})));
            }
        } else {
            self.truncated_server = false;
        }
        diags
    }
}

/// `path` without symlinks as a host path string (Windows: without the
/// `\\?\` prefix `canonicalize` adds).
pub fn real_path(path: &std::path::Path) -> Option<String> {
    let real = std::fs::canonicalize(path).ok()?;
    let s = crate::fs::path::display(&real);
    Some(match s.strip_prefix(r"\\?\UNC\") {
        Some(unc) => format!(r"\\{unc}"),
        None => s.strip_prefix(r"\\?\").map(str::to_owned).unwrap_or(s),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: StreamRef = 1;
    const B: StreamRef = 2;

    fn mux() -> Mux {
        let mut m = Mux::new(
            HostPlatform::Unix,
            "/w/p",
            "/w/p",
            json!({"python": {"analysis": {"mode": "basic"}}}),
        );
        m.attach(A, json!({"status": "a"}));
        m.attach(B, json!({"status": "b"}));
        m.set_ready();
        m.take();
        m
    }

    fn now() -> Instant {
        Instant::now()
    }

    fn req(id: Value, method: &str, params: Value) -> Value {
        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
    }

    fn open(u: &str, text: &str) -> Value {
        notification(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": u, "languageId": "rust", "version": 99, "text": text}}),
        )
    }

    fn change(u: &str, full: bool) -> Value {
        let c = if full {
            json!({"text": "all"})
        } else {
            json!({"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 0}}, "text": "x"})
        };
        notification(
            "textDocument/didChange",
            json!({"textDocument": {"uri": u, "version": 7}, "contentChanges": [c]}),
        )
    }

    fn to_server(out: &[Out]) -> Vec<&Value> {
        out.iter()
            .filter_map(|o| match o {
                Out::Server(v) => Some(v),
                _ => None,
            })
            .collect()
    }

    fn to_stream(out: &[Out], s: StreamRef) -> Vec<&Value> {
        out.iter()
            .filter_map(|o| match o {
                Out::Stream(t, v) if *t == s => Some(v),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn ids_routing_and_cancel() {
        let mut m = mux();
        m.client(A, req(json!(1), "textDocument/hover", json!({})), 0, now());
        m.client(B, req(json!(1), "textDocument/hover", json!({})), 0, now());
        m.client(
            B,
            req(json!("s"), "textDocument/completion", json!({})),
            0,
            now(),
        );
        let out = m.take();
        let ids: Vec<i64> = to_server(&out)
            .iter()
            .map(|v| v["id"].as_i64().unwrap())
            .collect();
        assert_eq!(ids.len(), 3);
        assert!(ids[0] != ids[1] && ids[1] != ids[2]);
        // Responses go back with the client's id, to the right stream.
        m.server(
            result(json!(ids[1]), json!({"contents": "file:///w/p/a.rs"})),
            now(),
        );
        m.server(result(json!(ids[0]), json!(null)), now());
        let out = m.take();
        assert_eq!(to_stream(&out, B)[0]["id"], json!(1));
        assert_eq!(to_stream(&out, A)[0]["id"], json!(1));
        // Unknown ids are ignored.
        m.server(result(json!(999), json!(null)), now());
        assert!(m.take().is_empty());
        // Cancel maps to the daemon id; unknown ids ignored.
        m.client(
            B,
            notification("$/cancelRequest", json!({"id": "s"})),
            0,
            now(),
        );
        m.client(
            B,
            notification("$/cancelRequest", json!({"id": 42})),
            0,
            now(),
        );
        let out = m.take();
        assert_eq!(
            to_server(&out),
            [&notification("$/cancelRequest", json!({"id": ids[2]}))]
        );
    }

    #[test]
    fn allowlist_and_before_ready() {
        let mut m = mux();
        m.client(A, req(json!(1), "initialize", json!({})), 0, now());
        m.client(
            A,
            req(json!(2), "textDocument/semanticTokens/full", json!({})),
            0,
            now(),
        );
        m.client(A, notification("initialized", json!({})), 0, now());
        m.client(
            A,
            notification("workspace/didChangeWatchedFiles", json!({})),
            0,
            now(),
        );
        let out = m.take();
        assert!(to_server(&out).is_empty());
        let codes: Vec<i64> = to_stream(&out, A)
            .iter()
            .map(|v| v["error"]["code"].as_i64().unwrap())
            .collect();
        assert_eq!(codes, [code::INVALID_REQUEST, code::METHOD_NOT_FOUND]);
        // Before ready: requests refused, notifications queued then flushed.
        let mut m = Mux::new(HostPlatform::Unix, "/w/p", "/w/p", json!({}));
        m.attach(A, json!({}));
        m.client(A, req(json!(1), "textDocument/hover", json!({})), 0, now());
        m.client(A, open("file:///w/p/a.rs", "t"), 10, now());
        let out = m.take();
        assert_eq!(
            to_stream(&out, A)[1]["error"]["code"],
            json!(SERVER_NOT_INITIALIZED)
        );
        assert!(to_server(&out).is_empty());
        m.set_ready();
        let out = m.take();
        assert_eq!(to_server(&out)[0]["method"], "textDocument/didOpen");
        // Too much queued: the stream fails.
        let mut m = Mux::new(HostPlatform::Unix, "/w/p", "/w/p", json!({}));
        m.attach(A, json!({}));
        m.client(A, open("file:///w/p/a.rs", "t"), LSP_QUEUE_MAX + 1, now());
        assert!(matches!(&m.take()[1], Out::Fail(A, e) if e.code == code::LSP_LIMIT));
    }

    #[test]
    fn documents_rules() {
        let u = "file:///w/p/a.rs";
        let mut m = mux();
        // 1: first open forwarded with version 1.
        m.client(A, open(u, "a"), 0, now());
        let out = m.take();
        assert_eq!(to_server(&out)[0]["params"]["textDocument"]["version"], 1);
        // 3: the driver's change, next version.
        m.client(A, change(u, false), 0, now());
        assert_eq!(
            to_server(&m.take())[0]["params"]["textDocument"]["version"],
            2
        );
        // 5: a stream that does not hold the document.
        m.client(B, change(u, true), 0, now());
        assert!(m.take().is_empty());
        // 2: B opens it: full-text change, B drives, A is told.
        m.client(B, open(u, "b text"), 0, now());
        let out = m.take();
        let s = to_server(&out);
        assert_eq!(s[0]["method"], "textDocument/didChange");
        assert_eq!(s[0]["params"]["contentChanges"][0]["text"], "b text");
        assert_eq!(s[0]["params"]["textDocument"]["version"], 3);
        assert_eq!(to_stream(&out, A)[0]["method"], lsp::DOCUMENT_TAKEN);
        // 4: A's incremental change is dropped and A told; a full one wins.
        m.client(A, change(u, false), 0, now());
        let out = m.take();
        assert!(to_server(&out).is_empty());
        assert_eq!(to_stream(&out, A)[0]["method"], lsp::DOCUMENT_TAKEN);
        m.client(A, change(u, true), 0, now());
        let out = m.take();
        assert_eq!(to_server(&out)[0]["params"]["textDocument"]["version"], 4);
        assert_eq!(to_stream(&out, B)[0]["method"], lsp::DOCUMENT_TAKEN);
        // didSave only from holders.
        let save = notification("textDocument/didSave", json!({"textDocument": {"uri": u}}));
        m.client(A, save.clone(), 0, now());
        assert_eq!(to_server(&m.take()).len(), 1);
        // 6: A closes (driver gone); B's next incremental change is refused.
        m.client(
            A,
            notification("textDocument/didClose", json!({"textDocument": {"uri": u}})),
            0,
            now(),
        );
        assert!(to_server(&m.take()).is_empty());
        m.client(B, change(u, false), 0, now());
        assert_eq!(to_stream(&m.take(), B)[0]["method"], lsp::DOCUMENT_TAKEN);
        m.client(B, change(u, true), 0, now());
        assert_eq!(to_server(&m.take()).len(), 1);
        // Detaching the last holder closes it at the server.
        m.detach(B);
        let out = m.take();
        assert_eq!(to_server(&out)[0]["method"], "textDocument/didClose");
        assert_eq!(m.documents(), 0);
        // 7: a reset clears the table.
        m.client(A, open(u, "a"), 0, now());
        m.reset("gone");
        assert_eq!(m.documents(), 0);
    }

    #[test]
    fn server_requests() {
        let mut m = mux();
        m.server(
            req(
                json!(5),
                "workspace/configuration",
                json!({"items": [
                    {"section": "python.analysis"}, {"section": "nope"}, {}
                ]}),
            ),
            now(),
        );
        let out = m.take();
        assert_eq!(
            to_server(&out)[0]["result"],
            json!([{"mode": "basic"}, null, {"python": {"analysis": {"mode": "basic"}}}])
        );
        for (method, want) in [
            ("client/registerCapability", json!(null)),
            ("window/workDoneProgress/create", json!(null)),
            (
                "workspace/workspaceFolders",
                json!([{"uri": "file:///w/p", "name": "p"}]),
            ),
            ("window/showDocument", json!({"success": false})),
            ("workspace/diagnostic/refresh", json!(null)),
        ] {
            m.server(req(json!(6), method, json!({"registrations": []})), now());
            assert_eq!(to_server(&m.take())[0]["result"], want, "{method}");
        }
        assert_eq!(m.registrations().len(), 1);
        m.server(
            req(json!(9), "workspace/diagnostic/refresh", json!(null)),
            now(),
        );
        let out = m.take();
        assert_eq!(to_stream(&out, A)[0]["method"], lsp::DIAGNOSTIC_REFRESH);
        assert_eq!(to_stream(&out, B)[0]["method"], lsp::DIAGNOSTIC_REFRESH);
        m.server(
            req(
                json!(7),
                "window/showMessageRequest",
                json!({"type": 1, "message": "hi", "actions": []}),
            ),
            now(),
        );
        let out = m.take();
        assert_eq!(to_server(&out)[0]["result"], json!(null));
        assert_eq!(to_stream(&out, A)[0]["method"], "window/showMessage");
        assert_eq!(to_stream(&out, B)[0]["params"]["message"], "hi");
        m.server(req(json!(8), "workspace/somethingNew", json!({})), now());
        assert_eq!(
            to_server(&m.take())[0]["error"]["code"],
            code::METHOD_NOT_FOUND
        );
        m.server(
            notification(
                "window/logMessage",
                json!({"type": 4, "message": "log line"}),
            ),
            now(),
        );
        assert_eq!(m.take(), [Out::Log("log line".into())]);
    }

    #[test]
    fn apply_edit_routing() {
        let mut m = mux();
        let edit = || {
            req(
                json!("srv-1"),
                "workspace/applyEdit",
                json!({"edit": {"changes": {"file:///w/p/a.rs": []}}}),
            )
        };
        // No command waiting: refused by the daemon.
        m.server(edit(), now());
        assert_eq!(to_server(&m.take())[0]["result"]["applied"], false);
        // B ran a command: B gets the edit with a daemon id; its answer goes back.
        let t = now();
        m.client(
            B,
            req(
                json!(3),
                "workspace/executeCommand",
                json!({"command": "x"}),
            ),
            0,
            t,
        );
        m.take();
        m.server(edit(), t + Duration::from_secs(1));
        let out = m.take();
        let fwd = to_stream(&out, B)[0].clone();
        assert_eq!(fwd["method"], "workspace/applyEdit");
        m.client(
            A,
            json!({"jsonrpc": "2.0", "id": fwd["id"], "result": {"applied": true}}),
            0,
            t,
        );
        assert!(m.take().is_empty(), "only the target stream may answer");
        m.client(
            B,
            json!({"jsonrpc": "2.0", "id": fwd["id"], "result": {"applied": true}}),
            0,
            t,
        );
        assert_eq!(
            to_server(&m.take())[0],
            &result(json!("srv-1"), json!({"applied": true}))
        );
        // After 10 s: refused again. A pending forward is refused at detach.
        m.server(edit(), t + Duration::from_secs(11));
        assert_eq!(to_server(&m.take())[0]["result"]["applied"], false);
        m.client(
            A,
            req(json!(4), "workspace/executeCommand", json!({})),
            0,
            t,
        );
        m.server(edit(), t);
        m.take();
        m.detach(A);
        let out = m.take();
        assert!(
            to_server(&out)
                .iter()
                .any(|v| *v == &result(json!("srv-1"), json!({"applied": false})))
        );
    }

    #[test]
    fn diagnostics_cache_caps_and_replay() {
        let mut m = mux();
        let diag = |n: usize| -> Vec<Value> {
            (0..n)
                .map(|i| json!({"message": i, "range": {}, "version": 3}))
                .collect()
        };
        let publish = |u: &str, n: usize| {
            notification(
                "textDocument/publishDiagnostics",
                json!({"uri": u, "version": 9, "diagnostics": diag(n)}),
            )
        };
        m.server(publish("file:///w/p/b.rs", 2), now());
        let out = m.take();
        let p = to_stream(&out, A)[0];
        assert!(p["params"].get("version").is_none());
        assert!(p["params"]["diagnostics"][0].get("version").is_none());
        // Over 500 in a file: kept 500, truncated once.
        m.server(publish("file:///w/p/a.rs", 600), now());
        m.server(publish("file:///w/p/a.rs", 601), now());
        let out = m.take();
        let truncs: Vec<_> = to_stream(&out, A)
            .into_iter()
            .filter(|v| v["method"] == lsp::TRUNCATED)
            .collect();
        assert_eq!(truncs.len(), 1);
        assert_eq!(truncs[0]["params"]["uri"], "file:///w/p/a.rs");
        assert_eq!(m.diagnostics(), 502);
        // Over 20,000 for the server.
        for i in 0..45 {
            m.server(publish(&format!("file:///w/p/f{i}.rs"), 500), now());
        }
        assert_eq!(m.diagnostics(), DIAG_PER_SERVER);
        let out = m.take();
        assert!(
            to_stream(&out, A)
                .iter()
                .any(|v| v["method"] == lsp::TRUNCATED && v["params"] == json!({}))
        );
        // Replay on attach, path order, then progress.
        m.server(notification("$/progress", json!({"token": "t", "value": {"kind": "begin", "title": "Indexing", "percentage": 1}})), now());
        m.server(
            notification(
                "$/progress",
                json!({"token": "t", "value": {"kind": "report", "percentage": 45}}),
            ),
            now(),
        );
        m.server(
            notification(
                "$/progress",
                json!({"token": 2, "value": {"kind": "begin", "title": "x"}}),
            ),
            now(),
        );
        m.server(
            notification("$/progress", json!({"token": 2, "value": {"kind": "end"}})),
            now(),
        );
        m.take();
        m.attach(3, json!({"status": "ready"}));
        let out = m.take();
        let got = to_stream(&out, 3);
        assert_eq!(got[0], &json!({"status": "ready"}));
        let uris: Vec<&str> = got[1..]
            .iter()
            .filter(|v| v["method"] == "textDocument/publishDiagnostics")
            .map(|v| v["params"]["uri"].as_str().unwrap())
            .collect();
        let mut sorted = uris.clone();
        sorted.sort_unstable();
        assert_eq!(uris, sorted);
        let last = got.last().unwrap();
        assert_eq!(last["method"], "$/progress");
        assert_eq!(last["params"]["value"]["percentage"], 45);
        assert_eq!(last["params"]["value"]["title"], "Indexing");
        assert_eq!(last["params"]["value"]["kind"], "begin");
        // An empty publish clears the file.
        m.server(publish("file:///w/p/b.rs", 0), now());
        assert_eq!(m.diagnostics(), DIAG_PER_SERVER - 2);
    }

    #[test]
    fn uris_canonical_and_aliased() {
        let mut m = Mux::new(HostPlatform::Unix, "/home/kc/link", "/data/real", json!({}));
        m.attach(A, json!({}));
        m.set_ready();
        m.client(
            A,
            req(json!(1), "textDocument/definition", json!({})),
            0,
            now(),
        );
        let id = to_server(&m.take())[0]["id"].clone();
        m.server(
            result(
                id,
                json!([
                    {"uri": "file:///data/real/src/a%20b.rs"},
                    {"uri": "file://localhost/data/real"},
                    {"uri": "file:///data/realx/c.rs"},
                    {"uri": "file:///other/%7e.rs"},
                    {"changes": {"file:///data/real/k.rs": [{"newText": "file:///data/real"}]}}
                ]),
            ),
            now(),
        );
        let out = m.take();
        let r = &to_stream(&out, A)[0]["result"];
        assert_eq!(r[0]["uri"], "file:///home/kc/link/src/a%20b.rs");
        assert_eq!(r[1]["uri"], "file:///home/kc/link");
        assert_eq!(
            r[2]["uri"], "file:///data/realx/c.rs",
            "a prefix must end at a folder"
        );
        assert_eq!(r[3]["uri"], "file:///other/~.rs");
        assert!(r[4]["changes"].get("file:///home/kc/link/k.rs").is_some());
    }

    #[test]
    fn detach_cancels_pending() {
        let mut m = mux();
        m.client(
            A,
            req(json!(1), "textDocument/references", json!({})),
            0,
            now(),
        );
        let id = to_server(&m.take())[0]["id"].clone();
        m.detach(A);
        assert_eq!(
            to_server(&m.take()),
            [&notification("$/cancelRequest", json!({"id": id.clone()}))]
        );
        m.server(result(id, json!([])), now());
        assert!(m.take().is_empty(), "the late answer is dropped");
        // A reset answers pending requests with LSP_SERVER_EXITED.
        m.client(B, req(json!(9), "textDocument/hover", json!({})), 0, now());
        m.take();
        m.reset("rust-analyzer exited; restarting");
        let out = m.take();
        assert_eq!(
            to_stream(&out, B)[0]["error"]["code"],
            code::LSP_SERVER_EXITED
        );
        assert_eq!(to_stream(&out, B)[0]["id"], 9);
    }

    #[test]
    fn daemon_requests() {
        let mut m = Mux::new(HostPlatform::Unix, "/w/p", "/w/p", json!({}));
        m.daemon_request("initialize", json!({}), DaemonReq::Initialize);
        let id = to_server(&m.take())[0]["id"].clone();
        let r = m.server(result(id, json!({"capabilities": {}})), now());
        assert_eq!(
            r,
            Some((DaemonReq::Initialize, Ok(json!({"capabilities": {}}))))
        );
        m.daemon_request("shutdown", Value::Null, DaemonReq::Shutdown);
        let id = to_server(&m.take())[0]["id"].clone();
        let r = m.server(error(id, -1, "no"), now());
        assert!(matches!(r, Some((DaemonReq::Shutdown, Err(_)))));
    }
}
