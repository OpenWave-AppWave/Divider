//! Language features of the editor (spec 016 contracts/desktop.md
//! "Language features"): the window's `LspHub` (resolve, one `lsp` stream
//! per server and root, document sync, status, diagnostics, problems,
//! forwarded edits) and the gpui-kit providers (completion, hover,
//! definition, code actions). Positions are converted between the editor's
//! character columns and the server's encoding here.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::Result;
use divider_client::lsp::encoding::Encoding;
use divider_client::lsp::{Resolved, ServerState, Status, path_to_uri, uri_to_path};
use divider_client::{Client, HostPlatform, LspConn, LspEvent};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{
    CodeActionProvider, CompletionProvider, DefinitionProvider, EditorState, HoverProvider, Rope,
};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use ropey::LineType;
use serde_json::{Value, json};

use crate::editor::problems::{self, ProblemsModel, server_key};
use crate::editor::sync::{self, DocSync};
use crate::editor::workspace_edit::{self, OpenDoc};
use crate::ui::editor::{Document, EditorRegistry};
use crate::ui::files::run;

/// A server and root.
pub type Key = (String, String);

/// `no_server` answers are asked again after this long.
const RESOLVE_AGAIN: Duration = Duration::from_secs(60);

/// Diagnostics are pulled this long after a document opened or changed.
const PULL_AFTER: Duration = Duration::from_millis(300);

/// The server answers `textDocument/diagnostic` (pull diagnostics).
fn pulls_diagnostics(capabilities: &Value) -> bool {
    capabilities
        .get("diagnosticProvider")
        .is_some_and(|d| !d.is_null() && *d != json!(false))
}

/// One `lsp` stream.
struct Conn {
    conn: Option<Arc<LspConn>>,
    status: Option<Status>,
    encoding: Encoding,
    capabilities: Value,
    progress: HashMap<String, String>,
    /// Stopped from the CLI or another window: no re-open until Restart.
    stopped: bool,
    opening: bool,
}

impl Conn {
    fn ready(&self) -> bool {
        self.conn.is_some()
            && self
                .status
                .as_ref()
                .is_some_and(|s| s.state == ServerState::Ready)
    }
}

/// The language servers of a window's host.
pub struct LspHub {
    pub client: Option<Client>,
    pub host: String,
    conns: HashMap<Key, Conn>,
    resolved: HashMap<String, (Resolved, Instant)>,
    docs: Vec<WeakEntity<Document>>,
    pub problems: ProblemsModel,
    /// From the host paths the daemon gave (Unix `/…`, Windows `C:\…`).
    platform: HostPlatform,
    registry: WeakEntity<EditorRegistry>,
    _tasks: Vec<Task<()>>,
    /// Per server key and path, the last pushed and pulled diagnostics of
    /// servers that answer pulls (shown merged).
    diags: HashMap<(String, String), [Vec<Value>; 2]>,
    /// The pending pull per document path; a newer one drops (cancels) it.
    pulls: HashMap<String, Task<()>>,
}

impl EventEmitter<()> for LspHub {}

/// The platform a host path belongs to.
pub fn platform_of(path: &str) -> HostPlatform {
    if path.starts_with('/') {
        HostPlatform::Unix
    } else {
        HostPlatform::Windows
    }
}

/// A server column on `rope`'s line → the char column (what gpui-kit's
/// positions count).
pub fn char_pos(rope: &Rope, line: u32, character: u32, enc: Encoding) -> (u32, u32) {
    if enc == Encoding::Utf32 {
        return (line, character);
    }
    let text = line_text(rope, line);
    (
        line,
        divider_client::lsp::encoding::from_lsp(&text, character, enc) as u32,
    )
}

fn line_text(rope: &Rope, line: u32) -> String {
    let n = rope.len_lines(LineType::LF);
    if (line as usize) >= n {
        return String::new();
    }
    let t = rope.line(line as usize, LineType::LF).to_string();
    t.trim_end_matches('\n').to_owned()
}

/// Converts every `range` object in `v` (LSP ranges of this document)
/// from the server's encoding to char columns.
pub(crate) fn ranges_to_chars(v: &mut Value, rope: &Rope, enc: Encoding) {
    if enc == Encoding::Utf32 {
        return;
    }
    match v {
        Value::Object(o) => {
            for (k, x) in o.iter_mut() {
                if matches!(k.as_str(), "start" | "end" | "position")
                    && let (Some(l), Some(c)) = (x["line"].as_u64(), x["character"].as_u64())
                {
                    let (l, c) = char_pos(rope, l as u32, c as u32, enc);
                    *x = json!({"line": l, "character": c});
                } else {
                    ranges_to_chars(x, rope, enc);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| ranges_to_chars(x, rope, enc)),
        _ => {}
    }
}

/// Aborts the runtime task when dropped: a dropped LSP request future sends
/// `$/cancelRequest` (a newer completion request cancels the older one).
struct AbortOnDrop(tokio::task::AbortHandle);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// An LSP request on the client runtime, as a gpui task; dropping the task
/// cancels the request.
pub(crate) fn request(
    conn: &Arc<LspConn>,
    method: &str,
    params: Value,
    cx: &App,
) -> Task<Result<Value>> {
    let (conn, method) = (conn.clone(), method.to_owned());
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = crate::remote::runtime().spawn(async move {
        let _ = tx.send(conn.request(&method, params).await);
    });
    let guard = AbortOnDrop(handle.abort_handle());
    cx.background_spawn(async move {
        let _guard = guard;
        match rx.await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => Err(anyhow::anyhow!(e.to_string())),
            Err(_) => Err(anyhow::anyhow!("the request was dropped")),
        }
    })
}

/// The providers installed in one document's editor.
pub struct Providers {
    conn: Arc<LspConn>,
    uri: String,
    enc: Encoding,
    triggers: Vec<String>,
    code_action_resolve: bool,
    hub: WeakEntity<LspHub>,
    path: String,
}

impl Providers {
    fn position(&self, text: &Rope, offset: usize) -> Value {
        sync::position(text, offset.min(text.len()), self.enc)
    }
}

impl CompletionProvider for Providers {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: lsp_types::CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<lsp_types::CompletionResponse>> {
        let params = json!({
            "textDocument": {"uri": self.uri},
            "position": self.position(text, offset),
            "context": trigger,
        });
        let t = request(&self.conn, "textDocument/completion", params, cx);
        let (rope, enc) = (text.clone(), self.enc);
        cx.background_spawn(async move {
            let mut v = t.await?;
            ranges_to_chars(&mut v, &rope, enc);
            if v.is_null() {
                return Ok(lsp_types::CompletionResponse::Array(Vec::new()));
            }
            Ok(serde_json::from_value(v)?)
        })
    }

    fn is_completion_trigger(&self, _offset: usize, new_text: &str, _: &mut App) -> bool {
        if self.triggers.iter().any(|t| new_text.ends_with(t.as_str())) {
            return true;
        }
        new_text
            .chars()
            .last()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    }
}

impl HoverProvider for Providers {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<lsp_types::Hover>>> {
        let params =
            json!({"textDocument": {"uri": self.uri}, "position": self.position(text, offset)});
        let t = request(&self.conn, "textDocument/hover", params, cx);
        let (rope, enc) = (text.clone(), self.enc);
        cx.background_spawn(async move {
            let mut v = t.await?;
            if v.is_null() {
                return Ok(None);
            }
            ranges_to_chars(&mut v, &rope, enc);
            Ok(Some(serde_json::from_value(v)?))
        })
    }
}

/// `Location | Location[] | LocationLink[]` as links.
pub(crate) fn links(v: Value) -> Vec<lsp_types::LocationLink> {
    let items = match v {
        Value::Array(a) => a,
        Value::Null => Vec::new(),
        one => vec![one],
    };
    items
        .into_iter()
        .filter_map(|i| {
            if i.get("targetUri").is_some() {
                return serde_json::from_value(i).ok();
            }
            let l: lsp_types::Location = serde_json::from_value(i).ok()?;
            Some(lsp_types::LocationLink {
                origin_selection_range: None,
                target_uri: l.uri,
                target_range: l.range,
                target_selection_range: l.range,
            })
        })
        .collect()
}

impl DefinitionProvider for Providers {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<lsp_types::LocationLink>>> {
        let params =
            json!({"textDocument": {"uri": self.uri}, "position": self.position(text, offset)});
        let t = request(&self.conn, "textDocument/definition", params, cx);
        let (rope, enc, uri) = (text.clone(), self.enc, self.uri.clone());
        cx.background_spawn(async move {
            let v = t.await?;
            let mut out = links(v);
            for l in &mut out {
                // Ranges in this document become char columns; other files
                // are opened by line (`show_document`).
                if l.target_uri.as_str() == uri {
                    let mut r = serde_json::to_value(&*l)?;
                    ranges_to_chars(&mut r, &rope, enc);
                    *l = serde_json::from_value(r)?;
                }
            }
            Ok(out)
        })
    }
}

impl CodeActionProvider for Providers {
    fn id(&self) -> SharedString {
        "divider-lsp".into()
    }

    fn code_actions(
        &self,
        state: Entity<EditorState>,
        range: std::ops::Range<usize>,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<lsp_types::CodeAction>>> {
        let rope = state.read(cx).text().clone();
        let (start, end) = (
            self.position(&rope, range.start),
            self.position(&rope, range.end),
        );
        let diagnostics: Vec<Value> = self
            .hub
            .upgrade()
            .map(|h| {
                h.read(cx)
                    .problems
                    .of_file(&self.path)
                    .into_iter()
                    .filter(|p| {
                        let line = |v: &Value| v["line"].as_u64().unwrap_or(0) as u32;
                        p.start.0 <= line(&end) && p.end.0 >= line(&start)
                    })
                    .map(|p| {
                        json!({"range": {"start": {"line": p.start.0, "character": p.start.1},
                            "end": {"line": p.end.0, "character": p.end.1}},
                            "message": p.message, "severity": match p.severity {
                                problems::Severity::Error => 1, problems::Severity::Warning => 2,
                                problems::Severity::Info => 3, problems::Severity::Hint => 4 }})
                    })
                    .collect()
            })
            .unwrap_or_default();
        let params = json!({
            "textDocument": {"uri": self.uri},
            "range": {"start": start, "end": end},
            "context": {"diagnostics": diagnostics},
        });
        let t = request(&self.conn, "textDocument/codeAction", params, cx);
        cx.background_spawn(async move {
            let v = t.await?;
            let items = v.as_array().cloned().unwrap_or_default();
            Ok(items
                .into_iter()
                .filter_map(|i| {
                    if i.get("command").is_some_and(Value::is_string) {
                        // A bare Command: wrap it.
                        let cmd: lsp_types::Command = serde_json::from_value(i).ok()?;
                        return Some(lsp_types::CodeAction {
                            title: cmd.title.clone(),
                            command: Some(cmd),
                            ..Default::default()
                        });
                    }
                    serde_json::from_value(i).ok()
                })
                .collect())
        })
    }

    fn perform_code_action(
        &self,
        state: Entity<EditorState>,
        action: lsp_types::CodeAction,
        _push_to_history: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<Result<()>> {
        let _ = state;
        let (conn, hub, resolve) = (
            self.conn.clone(),
            self.hub.clone(),
            self.code_action_resolve,
        );
        let title = action.title.clone();
        let handle = window.window_handle();
        cx.spawn(async move |cx| {
            let mut action = serde_json::to_value(&action)?;
            if action.get("edit").is_none() && resolve && action.get("data").is_some() {
                let rx = {
                    let (conn, a) = (conn.clone(), action.clone());
                    run(async move { conn.request("codeAction/resolve", a).await })
                };
                if let Ok(Ok(v)) = rx.await {
                    action = v;
                }
            }
            if let Some(edit) = action.get("edit").cloned() {
                let _ = handle.update(cx, |_, window, cx| {
                    if let Some(hub) = hub.upgrade() {
                        hub.update(cx, |h, cx| {
                            h.apply_edit(edit, format!("{title}: changed"), None, window, cx)
                        });
                    }
                });
            }
            if let Some(cmd) = action.get("command").cloned().filter(Value::is_object) {
                let params = json!({"command": cmd["command"], "arguments": cmd.get("arguments").cloned().unwrap_or(json!([]))});
                let rx = run(async move { conn.request("workspace/executeCommand", params).await });
                let _ = rx.await;
            }
            Ok(())
        })
    }
}

impl LspHub {
    pub fn new(registry: WeakEntity<EditorRegistry>) -> LspHub {
        LspHub {
            client: None,
            host: String::new(),
            conns: HashMap::new(),
            resolved: HashMap::new(),
            docs: Vec::new(),
            problems: ProblemsModel::default(),
            platform: HostPlatform::Unix,
            registry,
            diags: HashMap::new(),
            pulls: HashMap::new(),
            _tasks: Vec::new(),
        }
    }

    /// Each open document's revision (stale workspace edits are dropped by it).
    pub fn revisions(&self, cx: &App) -> HashMap<String, u64> {
        self.docs
            .iter()
            .filter_map(WeakEntity::upgrade)
            .map(|d| {
                let d = d.read(cx);
                (d.path.clone(), d.revision)
            })
            .collect()
    }

    /// The position encoding of the server whose root holds `path` (UTF-16 when none).
    pub fn encoding_for(&self, path: &str) -> Encoding {
        self.conns
            .iter()
            .filter(|((_, root), c)| c.status.is_some() && path.starts_with(root.as_str()))
            .max_by_key(|((_, root), _)| root.len())
            .map_or(Encoding::Utf16, |(_, c)| c.encoding)
    }

    pub fn platform(&self) -> HostPlatform {
        self.platform
    }

    /// The window's host changed (or reconnected with another client).
    pub fn set_client(&mut self, client: Option<Client>, host: String, cx: &mut Context<Self>) {
        if host == self.host && client.is_some() == self.client.is_some() {
            self.client = client;
            return;
        }
        self.client = client;
        self.host = host;
        self.conns.clear();
        self.diags.clear();
        self.pulls.clear();
        self.resolved.clear();
        self.problems = ProblemsModel::default();
        cx.notify();
    }

    pub fn has_servers(&self) -> bool {
        !self.conns.is_empty()
    }

    fn uri(path: &str, platform: HostPlatform) -> String {
        path_to_uri(path, platform)
    }

    /// A document with a language starts sync (contracts/desktop.md
    /// "Language features" 1–2); `origin`: the server whose location opened it.
    pub fn attach(
        &mut self,
        doc: &Entity<Document>,
        origin: Option<Key>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.client.clone() else {
            return;
        };
        self.docs.retain(|d| d.upgrade().is_some());
        if !self.docs.iter().any(|d| d.entity_id() == doc.entity_id()) {
            self.docs.push(doc.downgrade());
        }
        if !client.has_lsp() {
            let words = crate::editor::older_host(&crate::remote::host_label(&self.host));
            doc.update(cx, |d, cx| d.set_words(Some((words, false, None)), cx));
            return;
        }
        let path = doc.read(cx).path.clone();
        self.platform = platform_of(&path);
        if let Some(key) =
            origin.filter(|(_, root)| crate::editor::model::stays_with_origin(&path, root))
        {
            return self.use_server(doc, key, window, cx);
        }
        let cached = self
            .resolved
            .get(&path)
            .filter(|(r, at)| r.available || at.elapsed() < RESOLVE_AGAIN)
            .map(|(r, _)| r.clone());
        if let Some(r) = cached {
            return self.resolved_for(doc, r, window, cx);
        }
        let p = vec![path.clone()];
        let rx = run(async move { client.lsp_resolve(&p).await });
        let doc = doc.downgrade();
        self._tasks.push(cx.spawn_in(window, async move |hub, cx| {
            let Ok(Ok(mut items)) = rx.await else { return };
            let Some(r) = items.pop() else { return };
            let _ = hub.update_in(cx, |hub, window, cx| {
                hub.resolved.insert(path, (r.clone(), Instant::now()));
                if let Some(doc) = doc.upgrade() {
                    hub.resolved_for(&doc, r, window, cx);
                }
            });
        }));
    }

    fn resolved_for(
        &mut self,
        doc: &Entity<Document>,
        r: Resolved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host = crate::remote::host_label(&self.host);
        if let Some(words) = crate::editor::resolved_words(&r, &host) {
            doc.update(cx, |d, cx| d.set_words(Some(words), cx));
            return;
        }
        match (r.available, r.server, r.root) {
            (true, Some(server), Some(root)) => self.use_server(doc, (server, root), window, cx),
            _ => doc.update(cx, |d, cx| d.set_words(None, cx)),
        }
    }

    fn use_server(
        &mut self,
        doc: &Entity<Document>,
        key: Key,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        doc.update(cx, |d, _| d.lsp_key = Some(key.clone()));
        if !self.conns.contains_key(&key) {
            self.conns.insert(
                key.clone(),
                Conn {
                    conn: None,
                    status: None,
                    encoding: Encoding::Utf16,
                    capabilities: Value::Null,
                    progress: HashMap::new(),
                    stopped: false,
                    opening: false,
                },
            );
        }
        let ready = self.conns.get(&key).is_some_and(Conn::ready);
        if ready {
            self.open_doc(doc, &key, cx);
        } else {
            self.ensure_conn(&key, window, cx);
        }
        self.refresh_words(&key, cx);
    }

    fn ensure_conn(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let Some(c) = self.conns.get_mut(key) else {
            return;
        };
        if c.conn.is_some() || c.opening || c.stopped {
            return;
        }
        c.opening = true;
        let (server, root) = key.clone();
        let rx = run(async move { client.open_lsp(&server, &root).await });
        let key = key.clone();
        self._tasks.push(cx.spawn_in(window, async move |hub, cx| {
            let opened = rx.await;
            let conn = match opened {
                Ok(Ok(mut conn)) => {
                    let events = conn.events();
                    Some((Arc::new(conn), events))
                }
                Ok(Err(e)) => {
                    let text = match &e {
                        divider_client::Error::Rpc(r) => r.message.clone(),
                        e => e.to_string(),
                    };
                    let _ = hub.update(cx, |hub, cx| {
                        if let Some(c) = hub.conns.get_mut(&key) {
                            c.opening = false;
                        }
                        hub.set_words_for(
                            &key,
                            Some((format!("{} failed", key.0), true, Some(text))),
                            cx,
                        );
                    });
                    None
                }
                Err(_) => None,
            };
            let Some((conn, mut events)) = conn else {
                return;
            };
            let _ = hub.update(cx, |hub, _| {
                if let Some(c) = hub.conns.get_mut(&key) {
                    c.conn = Some(conn);
                    c.opening = false;
                }
            });
            // Events arrive on the client runtime; hand them to the UI thread.
            let (tx, rx) = smol::channel::unbounded();
            crate::remote::runtime().spawn(async move {
                while let Some(ev) = events.recv().await {
                    if tx.send(ev).await.is_err() {
                        return;
                    }
                }
            });
            while let Ok(ev) = rx.recv().await {
                let closed = matches!(ev, LspEvent::Closed(_));
                if hub
                    .update_in(cx, |hub, window, cx| hub.event(&key, ev, window, cx))
                    .is_err()
                    || closed
                {
                    break;
                }
            }
        }));
    }

    fn docs_of(&self, key: &Key, cx: &App) -> Vec<Entity<Document>> {
        self.docs
            .iter()
            .filter_map(WeakEntity::upgrade)
            .filter(|d| d.read(cx).lsp_key.as_ref() == Some(key))
            .collect()
    }

    fn event(&mut self, key: &Key, ev: LspEvent, window: &mut Window, cx: &mut Context<Self>) {
        let platform = self.platform();
        match ev {
            LspEvent::Status(s) => {
                let ready = s.state == ServerState::Ready;
                let stopped = s.state == ServerState::Stopped;
                if let Some(c) = self.conns.get_mut(key) {
                    if ready {
                        c.encoding = Encoding::from_name(s.position_encoding.as_deref());
                        c.capabilities = s.capabilities.clone().unwrap_or(Value::Null);
                    }
                    c.stopped = stopped;
                    c.status = Some(*s);
                }
                if ready {
                    // A (re)started server: its problems are replaced and every
                    // document is sent again.
                    self.problems.reset_server(&server_key(&key.0, &key.1));
                    let sk = server_key(&key.0, &key.1);
                    self.diags.retain(|(s, _), _| *s != sk);
                    for d in self.docs_of(key, cx) {
                        self.open_doc(&d, key, cx);
                    }
                }
                self.refresh_words(key, cx);
            }
            LspEvent::Diagnostics(mut p) => {
                let Some(uri) = p["uri"].as_str().map(str::to_owned) else {
                    return;
                };
                let list = match p.get_mut("diagnostics") {
                    Some(Value::Array(a)) => std::mem::take(a),
                    _ => Vec::new(),
                };
                self.diagnostics(key, &uri, false, list, cx);
            }
            LspEvent::DiagnosticRefresh => {
                for d in self.docs_of(key, cx) {
                    let path = d.read(cx).path.clone();
                    self.pull_later(path, key.clone(), cx);
                }
            }
            LspEvent::Truncated(uri) => {
                let path = uri.and_then(|u| uri_to_path(&u, platform));
                self.problems.truncated(&server_key(&key.0, &key.1), path);
                cx.notify();
            }
            LspEvent::DocumentTaken(uri) => {
                if let Some(d) = self
                    .docs_of(key, cx)
                    .into_iter()
                    .find(|d| Self::uri(&d.read(cx).path, platform) == uri)
                {
                    d.update(cx, |d, _| {
                        if let Some(s) = d.sync.as_mut() {
                            s.needs_full = true;
                        }
                    });
                }
            }
            LspEvent::Progress(p) => {
                if let Some(c) = self.conns.get_mut(key) {
                    let token = p["token"].to_string();
                    match p.pointer("/value/kind").and_then(Value::as_str) {
                        Some("end") => {
                            c.progress.remove(&token);
                        }
                        _ => {
                            let mut v = p["value"].clone();
                            if let (Some(old), Value::Object(o)) = (c.progress.get(&token), &mut v)
                                && !o.contains_key("title")
                            {
                                o.insert(
                                    "title".into(),
                                    json!(old.split(' ').next().unwrap_or("")),
                                );
                            }
                            if let Some(w) = crate::editor::progress_words(&v) {
                                c.progress.insert(token, w);
                            }
                        }
                    }
                }
                self.refresh_words(key, cx);
            }
            LspEvent::Message(m) => {
                let text = m["message"].as_str().unwrap_or("").to_owned();
                if m["type"].as_u64() == Some(1) {
                    window.push_notification(Notification::error(format!("{}: {text}", key.0)), cx);
                } else if m["type"].as_u64() == Some(2) {
                    window
                        .push_notification(Notification::warning(format!("{}: {text}", key.0)), cx);
                }
            }
            LspEvent::ApplyEdit { id, params } => {
                let conn = self.conns.get(key).and_then(|c| c.conn.clone());
                let label = params["label"].as_str().unwrap_or(&key.0).to_owned();
                let edit = params["edit"].clone();
                self.apply_edit(edit, format!("{label}: changed"), None, window, cx);
                if let Some(conn) = conn {
                    let _ = conn.respond(id, Ok(json!({"applied": true})));
                }
            }
            LspEvent::Closed(err) => {
                let stopped = self
                    .conns
                    .get(key)
                    .and_then(|c| c.status.as_ref())
                    .is_some_and(|s| s.state == ServerState::Stopped);
                if let Some(c) = self.conns.get_mut(key) {
                    c.conn = None;
                    c.status = None;
                }
                for d in self.docs_of(key, cx) {
                    d.update(cx, |d, _| d.sync = None);
                }
                // A cut connection: open again once the client is back
                // (the server is the same process; documents are re-sent).
                if err.is_some() && !stopped && !self.docs_of(key, cx).is_empty() {
                    let key = key.clone();
                    self._tasks.push(cx.spawn_in(window, async move |hub, cx| {
                        cx.background_executor().timer(Duration::from_secs(2)).await;
                        let _ =
                            hub.update_in(cx, |hub, window, cx| hub.ensure_conn(&key, window, cx));
                    }));
                }
                self.refresh_words(key, cx);
            }
        }
    }

    /// One server's diagnostics of a file (`pulled`: a `textDocument/diagnostic`
    /// answer, else `publishDiagnostics`) to the document and Problems. For
    /// servers that answer pulls, pushed and pulled lists are kept apart and
    /// shown merged (rust-analyzer pulls its own and pushes `cargo check`'s).
    fn diagnostics(
        &mut self,
        key: &Key,
        uri: &str,
        pulled: bool,
        list: Vec<Value>,
        cx: &mut Context<Self>,
    ) {
        let platform = self.platform();
        let Some(path) = uri_to_path(uri, platform) else {
            return;
        };
        let sk = server_key(&key.0, &key.1);
        let list = if self
            .conns
            .get(key)
            .is_some_and(|c| pulls_diagnostics(&c.capabilities))
        {
            let slot = self.diags.entry((sk.clone(), path.clone())).or_default();
            slot[usize::from(pulled)] = list;
            let merged = problems::merge(&slot[0], &slot[1]);
            if slot.iter().all(Vec::is_empty) {
                self.diags.remove(&(sk.clone(), path.clone()));
            }
            merged
        } else {
            list
        };
        let p = json!({"uri": uri, "diagnostics": list});
        let Some((_, found)) = problems::parse_publish(&p, platform) else {
            return;
        };
        let enc = self.conns.get(key).map_or(Encoding::Utf16, |c| c.encoding);
        if let Some(d) = self
            .docs_of(key, cx)
            .into_iter()
            .find(|d| d.read(cx).path == path)
        {
            d.update(cx, |d, cx| d.set_diagnostics(&p, enc, cx));
        }
        self.problems.publish(&sk, path, found);
        cx.emit(());
        cx.notify();
    }

    /// Pulls `path`'s diagnostics after `PULL_AFTER` when its server answers
    /// `textDocument/diagnostic`; a newer pull of the path drops (and
    /// cancels) the older one. Pushed diagnostics keep arriving beside it.
    pub fn pull_later(&mut self, path: String, key: Key, cx: &mut Context<Self>) {
        if !self
            .conns
            .get(&key)
            .is_some_and(|c| c.ready() && pulls_diagnostics(&c.capabilities))
        {
            return;
        }
        let uri = Self::uri(&path, self.platform());
        let task = cx.spawn(async move |hub, cx| {
            cx.background_executor().timer(PULL_AFTER).await;
            let params = json!({"textDocument": {"uri": uri}});
            let Ok(Some(req)) = hub.update(cx, |hub, cx| {
                let conn = hub.conns.get(&key).filter(|c| c.ready())?.conn.clone()?;
                Some(request(&conn, "textDocument/diagnostic", params, cx))
            }) else {
                return;
            };
            // Errors (e.g. `ServerCancelled` while the server is busy) wait
            // for the next change or refresh.
            let Ok(mut r) = req.await else { return };
            // No `previousResultId` is sent, so the answer is a full report.
            if r["kind"] != "full" {
                return;
            }
            let items = match r.get_mut("items") {
                Some(Value::Array(a)) => std::mem::take(a),
                _ => Vec::new(),
            };
            let _ = hub.update(cx, |hub, cx| hub.diagnostics(&key, &uri, true, items, cx));
        });
        self.pulls.insert(path, task);
    }

    /// `didOpen` with the document's current text, and the providers.
    fn open_doc(&mut self, doc: &Entity<Document>, key: &Key, cx: &mut Context<Self>) {
        let platform = self.platform();
        let Some(c) = self.conns.get(key) else { return };
        let Some(conn) = c.conn.clone() else { return };
        let caps = c.capabilities.clone();
        let enc = c.encoding;
        let hub = cx.entity().downgrade();
        let registry = self.registry.clone();
        doc.update(cx, |d, cx| {
            let Some(editor) = d.editor() else { return };
            let text = editor.read(cx).text().to_string();
            let uri = Self::uri(&d.path, platform);
            let language = d.language.map_or("plaintext", |l| l.id);
            let _ = conn.notify(
                "textDocument/didOpen",
                json!({"textDocument": {"uri": uri, "languageId": language, "version": 1, "text": text}}),
            );
            let full_only = caps["textDocumentSync"].as_u64() == Some(1)
                || caps.pointer("/textDocumentSync/change").and_then(Value::as_u64) == Some(1);
            d.sync = Some(DocSync::new(&text, enc, full_only));
            let triggers = caps
                .pointer("/completionProvider/triggerCharacters")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|t| t.as_str().map(str::to_owned)).collect())
                .unwrap_or_default();
            let p = Rc::new(Providers {
                conn: conn.clone(),
                uri: uri.clone(),
                enc,
                triggers,
                code_action_resolve: caps.pointer("/codeActionProvider/resolveProvider") == Some(&json!(true)),
                hub: hub.clone(),
                path: d.path.clone(),
            });
            let show = crate::ui::editor::show_document_handler(
                registry.clone(),
                d.host.clone(),
                d.client.clone(),
                uri,
                Some(key.clone()),
                platform,
            );
            editor.update(cx, |e, _| {
                let lsp = e.lsp_mut();
                if !caps["completionProvider"].is_null() {
                    lsp.completion_provider = Some(p.clone());
                }
                if caps.get("hoverProvider").is_some_and(|h| !h.is_null() && *h != json!(false)) {
                    lsp.hover_provider = Some(p.clone());
                }
                if caps.get("definitionProvider").is_some_and(|h| !h.is_null() && *h != json!(false)) {
                    lsp.definition_provider = Some(p.clone());
                }
                if caps.get("codeActionProvider").is_some_and(|h| !h.is_null() && *h != json!(false)) {
                    lsp.code_action_providers = vec![p.clone()];
                }
                lsp.show_document = Some(show);
            });
        });
        let path = doc.read(cx).path.clone();
        self.pull_later(path, key.clone(), cx);
    }

    /// Sends `didChange` for one edit batch.
    pub fn changed(&self, doc: &mut Document, edits: &[(sync::Edit, &Rope)], revision: u64) {
        let platform = self.platform();
        let Some(key) = doc.lsp_key.clone() else {
            return;
        };
        let Some(conn) = self
            .conns
            .get(&key)
            .filter(|c| c.ready())
            .and_then(|c| c.conn.clone())
        else {
            return;
        };
        let Some(s) = doc.sync.as_mut() else { return };
        let changes = s.changes(edits);
        if changes.is_empty() {
            return;
        }
        let _ = conn.notify(
            "textDocument/didChange",
            json!({"textDocument": {"uri": Self::uri(&doc.path, platform), "version": revision}, "contentChanges": changes}),
        );
    }

    pub fn saved(&self, doc: &Document) {
        self.notify_doc(doc, "textDocument/didSave");
    }

    /// The document `doc` closed: `didClose`; the stream closes with its last
    /// document. Called while `doc` is being updated, so it is not read.
    pub fn closed(&mut self, doc: EntityId, path: &str, key: Option<Key>, cx: &mut Context<Self>) {
        let platform = self.platform();
        let Some(key) = key else { return };
        let uri = Self::uri(path, platform);
        if let Some(conn) = self.conns.get(&key).and_then(|c| c.conn.clone()) {
            let _ = conn.notify(
                "textDocument/didClose",
                json!({"textDocument": {"uri": uri}}),
            );
        }
        self.docs
            .retain(|d| d.entity_id() != doc && d.upgrade().is_some());
        self.pulls.remove(path);
        // Pulled diagnostics belong to open documents; pushed ones stay.
        let sk = server_key(&key.0, &key.1);
        if self
            .diags
            .get(&(sk, path.to_owned()))
            .is_some_and(|s| !s[1].is_empty())
        {
            self.diagnostics(&key, &uri, true, Vec::new(), cx);
        }
        if self.docs_of(&key, cx).is_empty() {
            // The last holder drops the conn (and its stream) with its editor.
            self.conns.remove(&key);
        }
    }

    fn notify_doc(&self, doc: &Document, method: &str) {
        let platform = self.platform();
        let Some(key) = &doc.lsp_key else { return };
        if let Some(conn) = self
            .conns
            .get(key)
            .filter(|c| c.ready())
            .and_then(|c| c.conn.clone())
        {
            let _ = conn.notify(
                method,
                json!({"textDocument": {"uri": Self::uri(&doc.path, platform)}}),
            );
        }
    }

    fn set_words_for(
        &mut self,
        key: &Key,
        words: Option<(String, bool, Option<String>)>,
        cx: &mut Context<Self>,
    ) {
        for d in self.docs_of(key, cx) {
            let w = words.clone();
            d.update(cx, |d, cx| d.set_words(w, cx));
        }
    }

    fn refresh_words(&mut self, key: &Key, cx: &mut Context<Self>) {
        let words = match self.conns.get(key) {
            None => None,
            Some(c) if c.stopped => Some((format!("{} stopped", key.0), false, None)),
            Some(c) => {
                let state = c.status.as_ref().map_or(ServerState::Starting, |s| s.state);
                let progress = c.progress.values().next().map(String::as_str);
                let (w, err) = crate::editor::state_words(&key.0, state, progress);
                let tip = c.status.as_ref().and_then(|s| s.message.clone());
                Some((w, err, tip))
            }
        };
        self.set_words_for(key, words, cx);
    }

    /// The conn and encoding of a document, when its server is ready.
    pub fn conn_of(&self, doc: &Document) -> Option<(Arc<LspConn>, Encoding, Value)> {
        let c = self
            .conns
            .get(doc.lsp_key.as_ref()?)
            .filter(|c| c.ready())?;
        Some((c.conn.clone()?, c.encoding, c.capabilities.clone()))
    }

    /// The server's state for the path bar menu: id, root, log path.
    pub fn server_of(&self, doc: &Document) -> Option<(u32, String, Option<String>)> {
        let key = doc.lsp_key.as_ref()?;
        let s = self.conns.get(key)?.status.as_ref()?;
        Some((s.server.id, key.1.clone(), s.server.log.clone()))
    }

    /// "Restart language server": stop it, then open again.
    pub fn restart(
        &mut self,
        key: Key,
        id: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.client.clone() else {
            return;
        };
        if let Some(c) = self.conns.get_mut(&key) {
            c.stopped = false;
            c.conn = None;
            c.status = None;
        }
        let rx = run(async move {
            if let Some(id) = id {
                let _ = client.lsp_stop(divider_client::StopTarget::Id(id)).await;
            }
        });
        self._tasks.push(cx.spawn_in(window, async move |hub, cx| {
            let _ = rx.await;
            let _ = hub.update_in(cx, |hub, window, cx| {
                if let Some(c) = hub.conns.get_mut(&key) {
                    c.stopped = false;
                }
                hub.ensure_conn(&key, window, cx);
            });
        }));
    }

    /// Applies a `WorkspaceEdit` (research R14): open buffers edited (and
    /// saved when they were clean), other files read, edited and written if
    /// unchanged; a notification sums up. `revisions`: the open documents'
    /// revisions when the request was sent (stale results are discarded).
    pub fn apply_edit(
        &mut self,
        edit: Value,
        head: String,
        revisions: Option<HashMap<String, u64>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let platform = self.platform();
        let files = match workspace_edit::files_of(&edit, platform) {
            Ok(f) => f,
            Err(e) => {
                window.push_notification(Notification::error(e), cx);
                return;
            }
        };
        let docs: Vec<Entity<Document>> =
            self.docs.iter().filter_map(WeakEntity::upgrade).collect();
        let open = |path: &str| -> Option<OpenDoc> {
            let d = docs.iter().find(|d| d.read(cx).path == path)?.read(cx);
            let revision = d.revision;
            Some(OpenDoc {
                revision_at_request: revisions
                    .as_ref()
                    .and_then(|r| r.get(path).copied())
                    .unwrap_or(revision),
                revision,
                modified: d.is_modified(cx),
            })
        };
        let plan = match workspace_edit::plan(files, open) {
            Ok(p) => p,
            Err(name) => {
                window.push_notification(
                    Notification::warning(format!("{name} changed meanwhile; try again")),
                    cx,
                );
                return;
            }
        };
        let mut changed = plan.open.len();
        for (f, save) in plan.open {
            if let Some(d) = docs.iter().find(|d| d.read(cx).path == f.path) {
                let enc = self.conn_of(d.read(cx)).map_or(Encoding::Utf16, |c| c.1);
                d.update(cx, |d, cx| {
                    d.apply_text_edits(&f.edits, enc, save, window, cx)
                });
            }
        }
        let Some(client) = self.client.clone() else {
            return;
        };
        if plan.unopened.is_empty() {
            window.push_notification(
                Notification::info(workspace_edit::summary(&head, changed, &[])),
                cx,
            );
            return;
        }
        let enc_unopened = Encoding::Utf16;
        let unopened = plan.unopened;
        let rx = run(async move {
            let mut skipped = Vec::new();
            let mut done = 0;
            let mut set = tokio::task::JoinSet::new();
            let mut queue = unopened.into_iter();
            loop {
                while set.len() < 4 {
                    let Some(f) = queue.next() else { break };
                    let client = client.clone();
                    set.spawn(async move {
                        let name = f
                            .path
                            .rsplit(['/', '\\'])
                            .next()
                            .unwrap_or(&f.path)
                            .to_owned();
                        let read = client
                            .read_file(&f.path, crate::editor::text::EDIT_MAX_BYTES as u64)
                            .await;
                        let Ok(divider_client::ReadFile::Content(c)) = read else {
                            return Err(name);
                        };
                        let (text, format, lossy) = crate::editor::text::decode(&c.bytes);
                        if lossy {
                            return Err(name);
                        }
                        let new = workspace_edit::apply(&text, &f.edits, enc_unopened);
                        let bytes = crate::editor::text::encode(&new, format);
                        client
                            .write_file(&f.path, &bytes, Some(&c.etag))
                            .await
                            .map(|_| ())
                            .map_err(|_| name)
                    });
                }
                let Some(r) = set.join_next().await else {
                    break;
                };
                match r {
                    Ok(Ok(())) => done += 1,
                    Ok(Err(name)) => skipped.push(name),
                    Err(_) => {}
                }
            }
            (done, skipped)
        });
        cx.spawn_in(window, async move |_, cx| {
            let Ok((done, skipped)) = rx.await else {
                return;
            };
            changed += done;
            let _ = cx.update(|window, cx| {
                window.push_notification(
                    Notification::info(workspace_edit::summary(&head, changed, &skipped)),
                    cx,
                );
            });
        })
        .detach();
    }
}
