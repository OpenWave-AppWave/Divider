# Data Model: Main Editor with Language Servers

Wire shapes are normative in contracts/protocol.md and contracts/lsp-stream.md; this file names
the types and their rules. Every Divider JSON object ignores unknown fields (serde default).

## Protocol (`crates/divider-proto/src/lsp.rs`, re-exported from `rpc.rs`)

### Constants

`capability::LSP = "lsp"`; stream kind `STREAM_LSP = "lsp"`; limits `LSP_MESSAGE_MAX = 16 MiB`,
`LSP_QUEUE_MAX = 32 MiB`, `LSP_STREAMS_PER_CONN = 16`, `RESOLVE_PATHS_MAX = 100`, `LINES_MAX = 1_000`,
`LINE_TEXT_MAX = 500`, `DIAG_PER_FILE = 500`, `DIAG_PER_SERVER = 20_000`, `INIT_TIMEOUT = 60 s`,
`IDLE_DEFAULT = 10 min`, `MAX_SERVERS_DEFAULT = 8`, `RESTARTS = 3 per 5 min`; codes 100–105 in
`rpc::code`: `LSP_UNSUPPORTED` (100, client side), `LSP_NO_SERVER` (101), `LSP_START_FAILED` (102),
`LSP_SERVER_EXITED` (103), `LSP_LIMIT` (104), `LSP_DISABLED` (105); 106–109 reserved.

### Language table (`lsp::languages`)

`Language {id: &'static str, names: &'static [&'static str] /* "*.rs", "Cargo.lock" */, grammar:
Option<&'static str>, line_comment: Option<&'static str>, servers: &'static [&'static str]}` and
`BuiltinServer {name, command: &'static [&'static str], markers: &'static [&'static str],
init_options: Option<&'static str /* JSON */>}` — contents: research R6/R7.
`language_for(file_name) -> Option<&'static Language>` (exact names before `*.ext`, extension
matched case-insensitively). Used by the daemon (discovery, roots) and the desktop (grammar,
comment token, LSP `languageId`).

### URIs (`lsp::uri`)

`path_to_uri(path: &str, platform: Platform) -> String`, `uri_to_path(uri: &str, platform) ->
Option<String>`, `canonical_uri(uri, platform) -> Option<String>` (decode + re-encode). `Platform`
= 015's `"unix" | "windows"`. Rules: research R5.

### Client capabilities (`lsp::client_capabilities() -> serde_json::Value`)

The fixed set of research R3; one constant used by the daemon's `initialize`.

### RPC params and results

| Method | Params | Result |
|---|---|---|
| `lsp.resolve` | `{paths: [string]}` (1–100) | `{items: [Resolved]}` (same order) |
| `lsp.list` | `{}` | `{servers: [ServerInfo]}` |
| `lsp.stop` | `{id: u32}` or `{all: true}` | `{stopped: u32}` |
| `lsp.lines` | `{locations: [{path, line: u32}]}` (1–1,000) | `{lines: [string \| null]}` |

`Resolved {path, language: string?, server: string?, root: string?, available: bool, reason:
"unknown_language" \| "no_server" \| "disabled" \| "no_root" ?, tried: [string]}` — `server`/`root` set when a
server is configured for the language (even if not `available`); `tried` = command names looked up
when `no_server`.

`ServerInfo {id: u32, name, root, languages: [string], state: ServerState, pid: u32?, started_ms:
u64, streams: u32, documents: u32, diagnostics: u32, rss: u64? /* Linux */, message: string?, log:
string? /* the server's log file on the host */}`;
`ServerState = "starting" | "ready" | "restarting" | "failed" | "stopping"`.

### Stream `lsp`

Params `LspParams {server: string, root: string}`. Daemon lines: LSP JSON-RPC messages and the
extension notifications:

| Method | Params |
|---|---|
| `$/divider/status` | `{state: ServerState \| "stopped", server: ServerInfo, capabilities?: object, positionEncoding?: "utf-8" \| "utf-16" \| "utf-32", serverInfo?: {name, version?}, restarted?: bool, message?: string}` |
| `$/divider/documentTaken` | `{uri}` |
| `$/divider/truncated` | `{uri?: string}` (diagnostics dropped for that file, or for the server when absent) |

## Daemon (`crates/divider-core/src/lsp/`)

### LspService (one per daemon, `Arc` in `Server`)

| Field | Type | Rule |
|---|---|---|
| `servers` | `Mutex<HashMap<ServerKey, Arc<LspServer>>>` | `ServerKey = (name, root)`; ≤ `max_servers` running. |
| `next_id` | `AtomicU32` | `ServerInfo.id`, never reused while the daemon runs. |
| `env` | `Mutex<Option<LoginEnv>>` | Resolved login environment (R6); dropped on handover with the process. |
| `discovery` | `Mutex<HashMap<String /* language */, (Option<Found>, Instant)>>` | Misses re-checked after 60 s. |
| `log_dir` | PathBuf | `~/.divider/log/lsp/` (0700). |

`LoginEnv {vars: Vec<(OsString, OsString)>, path: OsString, fallback: bool}`.
`Found {name, command: Vec<String> /* command[0] resolved to an absolute path */, markers,
init_options: Value, settings: Value}`.

### LspServer

| Field | Type | Rule |
|---|---|---|
| `id`, `name`, `root` | u32, String, String | `root` as the client gave it (absolute host path). |
| `root_real` | PathBuf | `canonicalize(root)`; alias source (R5). |
| `state` | `ServerState` + `message` | Transitions below. |
| `child` | process handle | Own process group (Unix) / job object (Windows). |
| `to_server` | mpsc of encoded messages | Writer task frames `Content-Length`. |
| `capabilities` | `Value` | From the `initialize` result. |
| `encoding` | `Encoding` | `positionEncoding` of the result, default utf-16. |
| `streams` | `HashMap<StreamRef, StreamState>` | Attached client streams. |
| `docs` | `HashMap<String /* canonical uri */, Doc>` | Open documents. |
| `pending` | `HashMap<i64, Pending>` | Daemon request id → origin. |
| `next_req` | i64 | Daemon's request counter for this server. |
| `progress` | `HashMap<Value /* token */, Value /* last begin merged with reports */>` | Removed on `end`. |
| `diagnostics` | `HashMap<String, Vec<Value>>` + `total` | Caps 500/20,000. |
| `aliases` | `Vec<(String /* real prefix */, String /* client prefix */)>` | Root and each open document whose real path differs. |
| `registrations` | `Vec<Value>` | Recorded `client/registerCapability`. |
| `restarts` | `VecDeque<Instant>` | ≤ 3 within 5 min. |
| `idle_since` | `Option<Instant>` | Set when `streams` becomes empty. |
| `last_command` | `Option<(StreamRef, Instant)>` | Last `workspace/executeCommand` (applyEdit routing, 10 s). |

`StreamState {sender, queued: Vec<Value> + bytes /* before Ready, ≤ 32 MiB */, docs:
HashSet<String>}`. `Doc {holders: SmallSet<StreamRef>, driver: Option<StreamRef>, version: i32}`.
`Pending = Client {stream, client_id: Value} | Daemon(oneshot::Sender<Result<Value>>)`.

States: `Starting` (spawn; `initialize` sent; ≤ 60 s) → `Ready` (on result; `initialized` sent;
queued messages flushed; status `ready` to every stream; cached diagnostics/progress replayed) →
on unexpected exit `Restarting` (backoff 1/5/15 s; pending client requests answered
`LSP_SERVER_EXITED`; docs cleared) → `Starting` (status `ready` with `restarted: true` after init)
· 4th exit within 5 min or init failure/timeout → `Failed` (streams get status `failed` with the
message; new streams after ≥ 60 s or `lsp.stop` retry) · no streams for `idle_minutes` or
`lsp.stop` or daemon exit/handover commit → `Stopping` (`shutdown` ≤ 2 s, `exit`, ≤ 2 s, kill group
/ job, reap) → removed; streams still attached get status `stopped` and END.

### Settings (`settings.rs`, additive)

`Settings.lsp: LspSettings {enabled: bool = true, idle_minutes: u32 = 10 (1–1440), max_servers: u32 =
8 (1–32), servers: BTreeMap<String, ServerOverride>}`; `ServerOverride {command: Option<Vec<String>>,
languages: Vec<String>, markers: Option<Vec<String>>, enabled: bool = true, init_options:
Option<toml::Value>, settings: Option<toml::Value>}` (TOML → JSON when sent). Out-of-range numbers →
clamped and logged.

### ConnLsp (per connection, in `server.rs` connection state)

`streams: u8` (≤ 16). Streams end with the connection (009); each end detaches from its server
(documents closed, pending cancelled, idle timer started when it was the last).

## Client library (`crates/divider-client/src/lsp.rs`)

| Type | Rule |
|---|---|
| `LspConn` | One `lsp` stream: `request(method, params) -> Result<Value, LspError>` (ids per conn, `$/cancelRequest` on drop of the future), `notify(method, params)`, `respond(id, result)` (for forwarded `workspace/applyEdit`), `events() -> mpsc::Receiver<LspEvent>`; JSON-lines codec with the 16 MiB cap. |
| `LspEvent` | `Status(Status) \| DocumentTaken(String) \| Truncated(Option<String>) \| Diagnostics(PublishDiagnosticsParams JSON) \| Progress(Value) \| Message(Value) \| ApplyEdit {id, params} \| Closed(Option<Error>)` |
| `LspError` | `Rpc {code, message, data}` (LSP or Divider code) `\| Disconnected` |
| `encoding` | `to_lsp(line: &str, char_col: usize, enc) -> u32`, `from_lsp(line, col, enc) -> usize /* chars */`, clamping past line end. |

## Desktop (`crates/divider-desktop/src/editor/`)

Pure logic in `editor/text.rs`, `editor/sync.rs`, `editor/model.rs`, `editor/workspace_edit.rs`,
`editor/problems.rs`, `editor/edits.rs`, `editor/large.rs` (built without the `gui` feature, on
`ropey` and `lsp-types`, so the Linux host tests them — GPUI's Linux backend cannot build there); the
GPUI views live with the other views in `ui/`: `ui/editor.rs` (documents, card, registry, actions),
`ui/editor_lsp.rs` (hub and providers), `ui/editor_large.rs` (large view).

### Document (`Entity` per file per window)

| Field | Type | Rule |
|---|---|---|
| `host`, `path` | String | Path from the daemon (never composed). |
| `language` | `Option<&'static Language>` | From the file name. |
| `view` | `Editor(Entity<EditorState>) \| Large(LargeView) \| Summary {binary, size} \| Error(String)` | Choice: research R17. |
| `read_only` | `Option<ReadOnly>` | `ReadOnly::NotUtf8` only (content reasons; large files use `view: Large`, disconnection is `DiskState::Unknown`). |
| `base_etag` | `Option<String>` | Version the buffer is based on; `None` for a deleted file. |
| `saved` | `Rope` | Text as last loaded/saved (LF). |
| `format` | `TextFormat {eol: Lf \| Crlf, mixed: bool, bom: bool, indent: Tabs \| Spaces(u8)}` | Detected on load, restored on save. |
| `revision` | u64 | +1 per edit batch (stale-result check, R14). |
| `modified` | bool | `buffer != saved`. |
| `disk` | `DiskState` | `InSync \| ChangedOnDisk {etag, text: Option<String> /* None: not editable */} \| DeletedOnDisk \| Unknown` |
| `bar` | `Option<Bar>` | `Conflict \| Deleted \| NotEditable`; `dismissed: bool`. |
| `saving` | `Option<Task>` + queued flag | One save at a time. |
| `reloaded_at` | `Option<Instant>` | "Reloaded · 3s". |
| `sync` | `Option<DocSync>` | `{conn: LspKey, sent: Rope, needs_full: bool, via_navigation: bool}`. |
| `diagnostics` | `Vec<Diagnostic>` | Latest for this URI (also fed to `diagnostics_mut`). |

Text rules (`editor/text.rs`): `decode(bytes) -> (String, TextFormat, lossy)`, `encode(&str,
TextFormat) -> Vec<u8>`, `detect_indent(&str) -> Indent`, `exceeds_limits(&str) -> Option<Reason>`
(4 MiB, 50,000 lines, 20,000 chars per line). Sync rules (`editor/sync.rs`): `edits_to_changes(sent:
&Rope, edits: &[(InputEdit-like, Rope)], enc) -> Vec<ContentChange>` (ranges on the old text, in the
negotiated encoding), `full_change(&Rope)`.

### EditorCard (dock panel `Entity`)

`tabs: Vec<Entity<Document>>`, `active: usize`, `preview: Option<usize>`, `id` (dock item id).
Window-level `EditorRegistry {docs: HashMap<(host, path), WeakEntity<Document>>, cards:
Vec<WeakEntity<EditorCard>>, last_focused: Option<WeakEntity<EditorCard>>}` enforces one document per
file per window and chooses the target card.

### LspHub (per window and host)

| Field | Type | Rule |
|---|---|---|
| `conns` | `HashMap<LspKey, ConnState>` | `LspKey = (server, root)`. |
| `resolved` | `HashMap<String /* path */, Resolved>` | Cached per path until reconnect. |
| `ConnState` | `{conn: LspConn, status: Status, capabilities, encoding, docs: HashSet<path>}` | Opened on the first document; closed when its last document closes. |

Reconnect: every `ConnState` is re-opened and each document re-sends `didOpen` with its current text
(also after `restarted: true`).

### ProblemsModel (per window and host)

`by_server: HashMap<LspKey, HashMap<String /* path */, Vec<Problem>>>`, `filters {errors, warnings,
info}`, derived sorted rows (≤ 10,000 shown). `Problem {path, range, severity: Error | Warning |
Info | Hint, message, source, code}` (hints kept for the editor, never listed). A server's map is
replaced when its stream reports `ready` and then by each publish.

### Other view models

- `CompareTab {doc: WeakEntity<Document>, disk_etag, patch: String /* similar unified diff */}`.
- `ReferencesResult {word, items: Vec<(path, Vec<(line, text, ranges)>)>}` shown by 015's search list.
- `LargeView {text: String, lines: Vec<u32>, find: Option<FindState>, selection: Option<Range<u32>>, etag}`.

### Settings (`desktop.json`, serde defaults)

| Field | Type | Default |
|---|---|---|
| `editor.format_on_save` | bool | false |
| `editor.soft_wrap` | bool | false (Alt+Z toggles and persists) |

### Keys (`keys.rs`)

`EDITOR` table (contracts/desktop.md "Keys") bound in the `Editor` key context only; `PROBLEMS =
pick("cmd-shift-m", "ctrl-shift-m")` added to `WORKSPACE`; collision tests (research R18).
