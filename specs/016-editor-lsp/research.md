# Research: Main Editor with Language Servers

Inputs: docs/research-m2.md Q3 (gpui-kit 0.11), round 9 #2, spec 015 (branch `015-remote-files`:
protocol, streams, client-api, desktop, research R4/R5/R6/R17), spec 009 contracts (streams,
protocol-v2, handover, instances), the gpui-base 0.11.0 sources (read from
`.dev/cargo-home/registry/cache/*/gpui-base-0.11.0.crate`, unpacked under `.dev/tmp/016src/`), LSP
3.17 specification, rust-analyzer `config.rs` (master), gopls settings documentation.

## R1 — Protocol surface

**Decision**: capability `lsp` (requires `streams` and `files`). Bounded operations are RPCs —
`lsp.resolve` (language, server, root of paths; starts nothing), `lsp.list`, `lsp.stop`,
`lsp.lines` (line text for reference lists). Each client's traffic with one language server is one
spec 009 stream of the new kind `lsp`, opened by the client with `{server, root}`; its payload is
LSP 3.17 JSON-RPC, one message per line (JSON lines, as 015's streams), plus three Divider
notifications (`$/divider/status`, `$/divider/documentTaken`, `$/divider/truncated`). Data of `lsp`
streams travels at `Background` priority in both directions (above `Bulk`, below visible terminal
output) — a small additive rule in 009's stream layer: a kind may declare its data priority.

**Rationale**:
- The payload is an open standard (constitution IV); `lsp-types` 0.97 is already in the lock file
  (gpui-base depends on it), so the desktop needs no Divider re-statement of every LSP method;
  the parts Divider defines (kind, params, header, extension notifications, allowed methods, error
  codes) are in `divider-proto` (constitution II).
- JSON lines instead of LSP's `Content-Length` framing: the daemon parses every message anyway
  (ids, URIs, documents, R2), JSON never contains raw newlines, and 015 already uses JSON lines.
- `Background` priority: completions and diagnostics are interactive; under 009's FIFO `Bulk`
  queue a running transfer would put up to its credit window (≤ 1 MiB) in front of every LSP
  message (100 ms at 10 MB/s). Visible terminal output still comes first (principle VI).

**Alternatives**: a raw byte pipe to the server per client (no sharing between clients, no warm
server after reconnect, no URI mapping, server→client requests would need a user); Divider-specific
RPCs per feature (`lsp.hover`, …: re-specifies LSP, more code in three crates); running servers on
the PC against SSHFS-like access (violates ADR-001, toolchains live on the host).

## R2 — The daemon as an LSP multiplexer

**Decision** (`divider-core::lsp::mux`): one server process serves N client streams.

- **Ids**: the daemon rewrites every client request id to its own counter per server and maps the
  response back; `$/cancelRequest` ids are mapped the same way; a stream that ends cancels its
  pending requests at the server and drops their responses.
- **Allowed client methods** (others: requests → `MethodNotFound` -32601 from the daemon,
  notifications dropped and logged once per stream): requests `textDocument/completion`,
  `completionItem/resolve`, `textDocument/hover`, `textDocument/definition`,
  `textDocument/references`, `textDocument/prepareRename`, `textDocument/rename`,
  `textDocument/formatting`, `textDocument/codeAction`, `codeAction/resolve`,
  `workspace/executeCommand`; notifications `textDocument/didOpen`, `didChange`, `didSave`,
  `didClose`, `$/cancelRequest`. `initialize`, `shutdown`, `exit` from a client → `InvalidRequest`.
- **Server → client requests answered by the daemon**: `workspace/configuration` (from host settings,
  R10; `null` per unknown section), `client/registerCapability` / `unregisterCapability` (accepted,
  recorded), `window/workDoneProgress/create` (accepted), `workspace/workspaceFolders` (the root),
  `window/showMessageRequest` (answered `null`; forwarded to clients as `window/showMessage`),
  `window/showDocument` (`{success: false}`), `workspace/applyEdit` (forwarded to the stream that
  sent the last `workspace/executeCommand` within 10 s, its reply forwarded back; else
  `{applied: false, failureReason: "no editor is waiting for this edit"}`); anything else →
  `MethodNotFound`.
- **Server notifications**: `textDocument/publishDiagnostics` → cached (R16) and sent to every
  stream; `$/progress` → sent to every stream, active tokens cached and replayed to streams that
  attach later; `window/showMessage` → every stream; `window/logMessage`, `telemetry/event` → the
  server's log file only; others dropped.
- **Documents** (per server): `uri → {holders, driver, version}`. First `didOpen` → forwarded with
  version 1. `didOpen` of a document already open by another stream → the server gets a full-text
  `didChange` with the newcomer's text, the newcomer becomes the driver, the previous driver gets
  `$/divider/documentTaken`. `didChange` from the driver → forwarded. From a non-driver: forwarded
  (and it becomes the driver) only when its first content change is full text; otherwise dropped and
  answered with `documentTaken`, after which the client sends full text with its next change. Last
  holder's `didClose` (or its stream ending) → `didClose` to the server.
- **Versions**: the daemon replaces client versions with its own counter per document (monotonic
  per server, whichever stream drives) and removes `version` from `publishDiagnostics`; clients
  never rely on versions in results (documentChanges versions are ignored); instead a client
  discards an edit result when its buffer changed after the request (R14).
- **Before ready** (spawn + initialize): notifications are queued (≤ 32 MiB per stream, beyond →
  stream ERROR); requests are answered `ServerNotInitialized` (-32002).
- **Limits**: one message ≤ 16 MiB (beyond: a client message closes the stream with ERROR; a server
  message is dropped, pending request answered `RequestFailed` -32803, logged); ≤ 16 `lsp` streams
  per connection.

**Rationale**: sharing is what keeps a 2-minute rust-analyzer index warm across reconnects and
between the owner's windows; the multiplexing rules are small because only the daemon talks to the
server (R3) and the document rule needs no copy of the text on the daemon. Two clients editing the
same unsaved file at once is rare (edge case), so "last editor drives, the other re-sends full text"
suffices.

**Alternatives**: one server per connection (cold index after every reconnect, N× memory); daemon
keeping document texts (merges diverging buffers it cannot reconcile anyway; more memory); version
mapping tables per stream (complexity for a guarantee the request-time check gives more simply).

## R3 — Initialisation and client capabilities

**Decision**: the daemon initialises each server once with a fixed capability set (a constant in
`divider-proto::lsp`, the union of what Divider clients implement):

- `general.positionEncodings: ["utf-32", "utf-16"]` (R4).
- `textDocument`: `synchronization {didSave: true}`; `completion {completionItem {snippetSupport:
  false, documentationFormat: [markdown, plaintext], resolveSupport {properties: [documentation,
  detail, additionalTextEdits]}, labelDetailsSupport: true}, contextSupport: true}`; `hover
  {contentFormat: [markdown, plaintext]}`; `definition {linkSupport: true}`; `references {}`;
  `rename {prepareSupport: true}`; `formatting {}`; `codeAction {codeActionLiteralSupport {all
  kinds}, isPreferredSupport: true, dataSupport: true, resolveSupport {properties: [edit]}}`;
  `publishDiagnostics {relatedInformation: true, tagSupport [1, 2], versionSupport: false}`;
  `diagnostic {dynamicRegistration: false, relatedDocumentSupport: false}` (pull diagnostics, added
  during implementation, see Decisions 21).
- `workspace`: `applyEdit: true`, `workspaceEdit {documentChanges: true}` (no
  `resourceOperations`: servers do not send file creates/renames/deletes), `configuration: true`,
  `workspaceFolders: true`, `executeCommand {}`, `diagnostics {refreshSupport: true}`; **no**
  `didChangeWatchedFiles` (R8).
- `window {workDoneProgress: true}`; `processId` = the daemon's pid; `clientInfo {name: "Divider",
  version}`; `rootUri` + one workspace folder = the root; `initializationOptions` from settings.
- Not advertised: snippets (gpui-kit inserts plain text only — no snippet code in
  `input/editor/lsp/completions.rs`), semantic tokens (tree-sitter highlights), signature help, inlay
  hints, symbols.

**Rationale**: servers fall back to plain text; the daemon never has to negotiate per client, and
every client handles everything advertised. Pull diagnostics were first left out, but TypeScript 7
(`tsc --lsp`, 7.0.2) publishes no diagnostics at all to a client without them, and rust-analyzer
moves its own diagnostics to pull when the client offers it.

## R4 — Position encodings

**Finding**: gpui-kit's `RopeExt::position_to_offset` / `offset_to_position` treat
`lsp_types::Position.character` as Unicode scalar values (`char_to_byte_idx`, `chars().count()`),
i.e. LSP's `utf-32`, while LSP's mandatory default is `utf-16`.

**Decision**: offer `["utf-32", "utf-16"]`; the server's choice (`capabilities.positionEncoding`,
absent = `utf-16`) is sent to clients in `$/divider/status`. With `utf-32` (rust-analyzer, clangd)
positions pass unchanged; otherwise the client converts every position in both directions with
`divider_client::lsp::encoding` (line-local, `utf-8`/`utf-16`/`utf-32`, clamping past line end),
using the buffer line for open documents and the read text for files edited on disk (R14).
Incremental `didChange` ranges are computed from the text as last sent (R12).

## R5 — URIs and path mapping

**Decision**: one encoder/decoder in `divider-proto::lsp::uri`: `file://` + absolute host path with
every byte outside `A–Z a–z 0–9 - . _ ~ /` percent-encoded (uppercase hex); Windows hosts
`file:///C:/dir/x.rs` (drive letter upper-case, `:` literal, `\` → `/`), UNC `file://server/share/…`.
The decoder accepts any spelling servers produce (`%3A`, lower-case drive letters, `localhost`
authority, unencoded characters). The client builds URIs only from host paths it got from the daemon
(015 rule: no path composition) with the same encoder. The daemon rewrites every string value starting
with `file:` in server messages (and the keys of `WorkspaceEdit.changes`) to the canonical form,
mapping through an alias table: canonical (`realpath`) form of the root and of each open document's
path → the form the client used. Messages from clients are passed unchanged.

**Rationale**: servers canonicalise (rust-analyzer resolves symlinks; Windows servers vary drive
letter case and `%3A`), and a location must match the open tab (FR-019).

## R6 — Languages, grammars and server discovery

**Decision**: one table in `divider-proto::lsp::languages` used by both sides:

| Language id (LSP) | File names | Grammar (gpui-kit feature) | Line comment | Servers (first found) |
|---|---|---|---|---|
| `rust` | `*.rs` | rust | `//` | rust-analyzer |
| `typescript`, `typescriptreact`, `javascript`, `javascriptreact` | `*.ts *.mts *.cts`, `*.tsx`, `*.js *.mjs *.cjs`, `*.jsx` | typescript, tsx, javascript | `//` | typescript-language-server `--stdio` |
| `python` | `*.py *.pyi` | python | `#` | pyright-langserver `--stdio`; basedpyright-langserver `--stdio`; pylsp |
| `go` | `*.go` | go | `//` | gopls (init option `fileWatcher: "fsnotify"`, R8) |
| `c`, `cpp` | `*.c *.h`, `*.cc *.cpp *.cxx *.hpp *.hh` | c, cpp | `//` | clangd |
| `json`, `jsonc` | `*.json`, `*.jsonc tsconfig.json .eslintrc` | json (base) | — / `//` | vscode-json-language-server `--stdio` |
| `yaml` | `*.yml *.yaml` | yaml | `#` | yaml-language-server `--stdio` |
| `toml` | `*.toml Cargo.lock` | toml | `#` | taplo `lsp stdio` |
| `shellscript` | `*.sh *.bash .bashrc .profile .bash_profile` | bash | `#` | bash-language-server `start` |
| `css` | `*.css` | css | — | vscode-css-language-server `--stdio` |
| `html` | `*.html *.htm` | html | — | vscode-html-language-server `--stdio` |
| `markdown` | `*.md *.markdown` | markdown | — | marksman `server` |
| `diff` | `*.diff *.patch` | diff | — | — |

Everything else is plain text (no grammar, no server). Grammar set = 15 gpui-kit features plus
JSON in the base `tree-sitter` feature (desktop only; the server binary carries no grammar). Server
identity = name (`rust-analyzer`, `typescript-language-server`, …), so `c`/`cpp` and the four
TS/JS ids share one server per root.

**Discovery** (daemon): candidates for a language = servers from host settings that list it (in
settings order), then the built-in list minus servers disabled in settings; the first whose
`command[0]` is found (absolute path, or `which::which_in` over the login PATH, R7) wins; none →
`LSP_NO_SERVER` with the commands tried. Results are cached per daemon; a miss is re-checked at most
once a minute (so installing a server works without restarting the daemon).

**Login environment** (Unix): the daemon starts from `sh -s` over SSH or `wsl.exe`, so its PATH
lacks what the owner's shell rc adds (rustup, nvm, Go). It resolves the login environment once:
`$SHELL -l -i -c 'printf "\n__DIVIDER_ENV__\n"; env -0'` (stdin `/dev/null`, `TERM=dumb`,
10 s limit, own process group killed on timeout), parsing after the marker (rc files may print).
Failure → the daemon's environment with `~/.cargo/bin`, `~/.local/bin`, `~/go/bin`,
`/usr/local/bin`, `/opt/homebrew/bin` appended. Servers get that environment minus `DIVIDER_*`
and any vault variable names (spec 010 injects secrets only into sessions; the login environment
never contains them, the filter is defensive). Native Windows: the daemon's environment with
`PATH` re-read from `HKCU\Environment` and the system environment key on each discovery.

**Not used**: project-local binaries (`node_modules/.bin`) are never started as servers (a cloned
repository must not choose the program Divider runs); servers themselves may load project
libraries (tsserver from `node_modules/typescript`), as in every editor (R23).

## R7 — Project roots

**Decision** (daemon, `lsp::root`): for a file, walk from its folder up to its repository root
(nearest ancestor with `.git`, the rule of `session::project_of`), and pick the **outermost** folder
containing one of the server's markers; never the home folder, an ancestor of home, or `/`/a drive
root. No marker → the repository root; no repository → the file's folder. Markers: rust-analyzer
`Cargo.toml`; typescript-language-server `tsconfig.json jsconfig.json package.json`; pyright and
friends `pyproject.toml pyrightconfig.json setup.py setup.cfg requirements.txt`; gopls `go.work
go.mod`; clangd `compile_commands.json .clangd CMakeLists.txt`; others none (repository root).
Settings may replace a server's markers.

**Navigation rule** (client): a document opened by following a location from server S whose path is
outside S's root (a library under `~/.cargo/registry`, `/usr/include`, the Go module cache) is synced
to S instead of being resolved (otherwise each library crate would start its own rust-analyzer).

**Rationale**: "outermost marker within the repository" yields the Cargo workspace root, the
monorepo's root `package.json`, `go.work`, the top `pyproject.toml` — the folders those servers
expect as workspace root (rust-analyzer discovers `Cargo.toml` only in the root and its direct
children).

## R8 — Lifecycle, processes, file watching

**Decision** (`lsp::server`):
- States: `Starting` (spawn, `initialize` ≤ 60 s, `initialized`) → `Ready` → `Restarting`
  (unexpected exit; backoff 1 s, 5 s, 15 s; at most 3 restarts in 5 min) → `Failed` (kept with the
  reason and the last 4 KiB of stderr; a new stream after ≥ 1 min or `lsp.stop` + reopen retries) ·
  `Ready` with no stream for `idle_minutes` (10) → `Stopping` → removed. After a restart the daemon
  sends `$/divider/status {state: "ready", restarted: true}` and clients re-send `didOpen` for their
  documents (the daemon keeps no texts).
- Stop: `shutdown` (≤ 2 s) → `exit` → wait ≤ 2 s → kill the process group / job.
- Limit: 8 running servers (settings `max_servers`); starting a ninth stops the least recently used
  server with no streams, else refuses `LSP_LIMIT`.
- Process: cwd = root, environment R6, stdin/stdout pipes, stderr appended to
  `~/.divider/log/lsp/<server>-<16 hex of root>.log` (0600; at 1 MiB rotated to `.1`, so ≤ 2 MiB).
  Unix: own process group (`process_group(0)`), killed with `killpg(SIGKILL)`; reaped by the server
  task. Windows: `CREATE_NO_WINDOW`, assigned to a job object with kill-on-close (spec 007's
  `session::terminator` job helper); `.cmd`/`.bat` commands run through std's batch-file handling
  (fixed arguments only, so no injection).
- **File watching**: no client-side `didChangeWatchedFiles` (no recursive watches, 015 R6). Verified:
  rust-analyzer switches to its own watcher when the client lacks dynamic registration
  (`config.rs`: `FilesWatcherDef::Client if did_change_watched_files_dynamic_registration() =>
  Client, _ => Server`). gopls relies on the client by default; its experimental `fileWatcher`
  option (`off|fsnotify|poll`) is set to `fsnotify` in the built-in table. [INFERENCE] pyright,
  tsserver and clangd watch through their own file watchers when the client does not; T030 verifies
  each with an agent editing a file that is not open.

**Rationale**: agents edit files the editor does not have open all day; servers must see those
changes. Using servers' own watchers keeps the daemon's watch budget (015) for the explorer.

## R9 — Handover, reconnects, other daemons

| Resource | Lives | At handover (Unix exec-in-place) | No handover (Windows, refused, older) | Restored by |
|---|---|---|---|---|
| Server processes | daemon children, own process groups | commit step (after `--check-handover` succeeded, before `execv`): every server gets `shutdown`/`exit`, then its group is killed and reaped — ≤ 2 s total, in parallel; none survives into B | the old daemon keeps its servers until its own idle timeout | clients re-open `lsp` streams on demand after reconnecting; servers start fresh |
| Server registry, documents, id maps, progress cache | memory | dropped | — | streams re-open, clients re-send `didOpen` (unsaved text included) |
| Diagnostics cache | memory | dropped | — | servers republish after starting; clients clear a server's problems when its new stream reaches `ready` |
| `lsp` streams | per connection | end with their connection (009) | same | client reconnect logic (≤ 30 s, any lineage) |
| Login environment, discovery cache | memory | dropped | — | resolved again on first use |
| Server logs | host disk | untouched | untouched | appended by the next server |

016 adds nothing to the handover state or `--check-handover`. Stopping servers happens only after the
point of no return, so a refused handover keeps them running; if `execv` itself fails the daemon
continues without servers and clients' reconnects restart them. The 009 `instances` relay and spec
011 host links do not forward `lsp.*` (language servers belong to the host, like files): on Windows
the client's own, newest daemon runs servers.

**Reconnect without handover**: the stream ends, the daemon closes that stream's documents and
starts the idle timer if no stream remains; the reconnected client re-opens its stream and
documents and gets cached diagnostics and progress at once — same process, no re-indexing (SC-005).

## R10 — Host settings

**Decision**: the existing `$XDG_CONFIG_HOME/divider/settings.toml` (`divider-core::settings`) gains
an optional `[lsp]` table, read when a server starts and at discovery (malformed → logged, defaults):

```toml
[lsp]
enabled = true          # false: no language servers on this host (LSP_DISABLED)
idle_minutes = 10       # 1–1440
max_servers = 8         # 1–32

[lsp.servers.pyright]                 # built-in name: override; new name: add
command = ["pyright-langserver", "--stdio"]
languages = ["python"]                # required for new servers
markers = ["pyproject.toml"]          # optional, replaces the built-in markers
enabled = true
init_options = { }                    # initializationOptions
settings = { python = { analysis = { typeCheckingMode = "basic" } } }   # workspace/configuration
```

`workspace/configuration` items are answered by looking up `section` (dotted path) in `settings`
(the whole table when no section), else `null`. Format on save is a client preference (desktop
`editor.format_on_save`), not a host setting.

## R11 — The editor on gpui-kit 0.11

Read in gpui-base 0.11.0 (`src/input/…`):
- `InputBaseState<EditorMode>::new` = code editor: line numbers, soft tabs, indent guides, search
  (`searchable`), folding (`folding`, `set_folding`, `set_folded`, unfold-all), `language(..)` /
  `set_highlighter`, documented "handles large text up to about 50K lines".
- Edits: `EventEmitter<InputEditsEvent>` gives each edit (`InputEdit {start_byte, old_end_byte,
  new_end_byte, start/old_end/new_end_position: Point}`) with the rope after it, in order — the
  source for incremental `didChange`. `set_value` replaces text and clears undo; `replace_all`
  replaces text **keeping undo** (used for reload/"Reload from disk", so Undo restores the owner's
  text); `set_readonly`; `set_selected_range`, `add_selection` (multi-cursor; used for Ctrl+D);
  `cursor_position`/`set_cursor_position`; `scroll_offset`/`set_scroll_offset`; `text()` → `Rope`.
- LSP hooks (`editor/lsp/mod.rs`, `Lsp` struct): `CompletionProvider` (completions with trigger
  context, resolve, `is_completion_trigger`), `HoverProvider`, `DefinitionProvider` (Ctrl+click
  underline, `GoToDefinition` action), `CodeActionProvider` (+ `ToggleCodeActions`), document
  colour and range semantic-token providers (unused), `show_document` hook (open other files for
  definition locations), `apply_lsp_edits(&Vec<TextEdit>)`; diagnostics through
  `diagnostics_mut()` (`DiagnosticSet::reset/extend/clear`), drawn as wavy underlines coloured by
  `DiagnosticColors {error, warning, info, hint}`.
- Built-in keys (`base/state.rs`): arrows/home/end/page, word moves, Ctrl+A/C/X/V/Z/Y, Ctrl+F
  search, Ctrl+H replace (macOS Cmd+Shift+F!), Ctrl+[ / ] outdent/indent, Tab/Shift+Tab,
  Ctrl+Alt+Up/Down and Shift+Alt+Up/Down add cursor, Ctrl+. code actions; actions `ShowCompletions`
  and `GoToDefinition` exist without default keys.
- **Gaps we fill in the desktop**: keyboard hover (popover from our `HoverProvider` at
  `cursor_bounds()`), references, rename and formatting UI (no gpui-kit hooks), Ctrl+D (word or
  selection → next match → `add_selection`), Ctrl+/ (line comment token from R6), go to line, save,
  tabs, conflict bar. **Not done**: snippets, signature help, inlay hints, move line (Alt+Up/Down is
  pane focus, 008), semantic tokens. Whether completion acceptance applies `additionalTextEdits`
  (auto-import) is verified in T021; if not, our provider applies them after acceptance via
  `apply_lsp_edits`.
- Theme: syntax colours come from the terminal ANSI-16 palette of DESIGN.md (already ≥ 4.5:1 on the
  content surface and kept apart from status colours); diagnostic colours: error = error token,
  warning = text, info and hint = muted (no new hue; severity is also text in hover and Problems).

## R12 — Buffers, saving, modified state

**Decision** (`desktop/editor/document.rs`, logic testable without GPUI in `editor/model.rs`):
- Load via `read_file(path, 4 MiB)` (015): bytes → strip UTF-8 BOM (remember), detect line endings
  (CRLF if every line break is CRLF; LF if none is; mixed → the more frequent, flag shown), normalise
  to LF in the buffer, detect indentation (first 1,000 lines: tabs vs spaces, most common step 2/4/8,
  default 4 spaces).
- Modified = buffer ≠ saved text (rope comparison, length first), recomputed after each edit batch;
  undo back to the saved text clears it.
- Save: (optional format, R14 rules, 2 s) → bytes = buffer with the original line ending and BOM →
  `write_file(path, bytes, if_match: base_etag)` → new base etag and saved text = the snapshot taken
  when the save started (edits made during the save stay modified) → `didSave`. One save per document
  at a time (queued). Errors: `CONFLICT` → conflict bar (R13); `CONFLICT` with `etag: null` → "Deleted
  on disk" bar; `PERMISSION_DENIED`/`NO_SPACE`/`BUSY`/`IO_ERROR` → notification with the daemon's
  message, still modified; disconnected → "Not connected — your changes are kept".
- LSP sync: `DocSync {stream, sent: Rope, needs_full}`; for each `InputEditsEvent` entry the range is
  computed on `sent` (old text) and converted to the negotiated encoding, then `sent` = the rope after
  that edit; servers with `Full` sync get the whole text once per event batch; `needs_full` (after
  `documentTaken` or a reload) sends one full-text change.

## R13 — Changes on disk and conflicts

**Decision**: per document `DiskState = InSync | ChangedOnDisk {etag, text} | DeletedOnDisk |
Unknown` (disconnected). Each open file is in the window's 015 watch set; `fs.changed` (or rescan /
reconnect) → `read_file`:
- bytes equal to the saved bytes → only `base_etag` updated (touch, our own save);
- not modified → `replace_all` with the new text (undo keeps the old), cursor line and scroll
  restored, header "Reloaded · <age>", `needs_full`;
- modified → `ChangedOnDisk` + bar (no buffer change);
- `NOT_FOUND` → `DeletedOnDisk` (content kept);
- now binary or over 4 MiB/limits → bar "The new version can't be shown in the editor" with Reopen
  and Overwrite on disk.

Bar actions: **Compare** → a read-only compare tab: `similar` (2.7, already in the lock file through
gpui-base) builds a unified patch of disk text vs buffer, rendered by gpui-kit `Diff` in
`DiffMode::Split` (left "On disk", right "Your changes"), header with the same actions; **Reload from
disk** → confirmation "Discard your changes to <name>?" → `replace_all(disk text)` → InSync; **Overwrite
on disk** → `write_file(if_match: <etag of the shown disk version>)`; a new `CONFLICT` replaces the
bar's version. Dismissing hides the bar; the header keeps "Changed on disk" and Ctrl+S hits the
conflict again. Deleted: Save → confirmation "Recreate <name> on <host>?" → `write_file(if_match:
null)`.

**Rationale**: 015 already guarantees conditional, atomic saves with the current tag in `CONFLICT`
(R4/R5 there); the editor only has to react early (watch) and offer the three exits.

**Alternatives**: a merge editor (big; agents' changes are usually whole-file rewrites);
reporting only at save (owner works on a stale buffer for minutes).

## R14 — Edits to several files (rename, code actions)

**Decision** (`editor/workspace_edit.rs`): a `WorkspaceEdit` (`changes` or `documentChanges` text
edits) is planned per file:
1. Request-time check: each open buffer involved must be unchanged since the request was sent
   (buffer revision counter); otherwise the whole result is discarded ("<file> changed while
   renaming; try again").
2. Open buffers: edits converted from the negotiated encoding and applied with `apply_lsp_edits`
   (one undo step per file); a buffer that was not modified before is saved afterwards (VS Code's
   `files.refactoring.autoSave` default), others stay modified.
3. Files not open: `read_file` (≤ 4 MiB, UTF-8, else skipped "too large or not text"), edits applied
   to the text (converted with the read text), `write_file(if_match: read etag)` — `CONFLICT` →
   skipped and reported; up to 4 files at a time.
4. Summary notification: "Renamed foo to bar in 7 files" (+ "2 files changed meanwhile and were
   skipped: a.rs, b.rs").
No rollback of files already saved (as VS Code); every file is either fully edited or untouched.

## R15 — Editor card and tabs

**Decision**: 015's `FileCard` becomes `EditorCard`: a dock card (008 split rules) with rows: tab
strip 32 px (tabs 28 px like the title-bar tabs: active = raised chip with hairline and catch-light,
inactive = muted label, preview = muted label + accessible "preview", modified = drawn 8 px filled
dot in text colour in place of the close button (close shows on hover/focus), tooltip = path on host),
path bar 28 px (relative folder · host on the left; language · Ln/Col · indentation · encoding/line
ending when not UTF-8/LF · server state · state phrase on the right, muted 12 px), optional bar 36 px
(conflict, raised surface), editor body (content surface, Geist Mono 13.5 px). One `Document` per
file per window; opening an open file focuses its tab. New opens go to the most recently focused
editor card (preview unless the action pins); none → a card split right of the focused card;
"Open to the side" → new card split right. Title-bar tab: file icon, active file name, the drawn
modified dot when the active file is modified. Not done: tab drag/reorder, moving tabs between cards,
same file in two cards, tab restore after restart.

**Rationale**: tabs inside one card avoid a new split per file (008 makes each card a split); this
is the only card type with an internal strip, which is the norm for editors and keeps the title bar
one tab per card.

## R16 — Problems and references

**Decision**:
- Daemon diagnostics cache per server: `uri → Vec<Diagnostic JSON>` (≤ 500 per file, ≤ 20,000 per
  server; excess dropped and `$/divider/truncated {uri?}` sent); replayed to a stream after its
  `ready` status.
- Desktop: `ProblemsModel` per window and host: union of its streams' latest diagnostics; Problems
  view in the explorer card (header switch "Files · Search · Problems 12"): severity toggles with
  counts (errors, warnings, info; hints are never listed), file groups sorted by path, rows sorted by
  line, drawn marks (error ×, warning hollow triangle, info hollow square), message (one line,
  ellipsis, tooltip full), `source(code)` muted, `Ln 12, Col 4` muted right; ≤ 10,000 rows shown
  ("Showing 10,000 of N"). Clearing: a server's entries are replaced when its new stream is ready.
- References: Shift+F12 → `textDocument/references {includeDeclaration: true}` → one location →
  jump; several → the explorer card's Search view shows "References to <word> · N in M files" with a
  "Back to search" button, rendered by the search result list (015) — line text from open buffers,
  else `lsp.lines` (≤ 1,000 locations per call, 500-byte lines).
- Definitions: one → open; several → a picker overlay (gpui-kit `Command`, rows `file:line` + line
  text); none → transient "No definition found".

## R17 — Large, binary and non-UTF-8 files

**Decision**:
- Editable: UTF-8, ≤ 4 MiB, ≤ 50,000 lines, longest line ≤ 20,000 chars (gpui-kit's documented
  ceiling; 20,000 = VS Code's tokenisation cap; long minified lines are the usual layout killer).
- Large-file view (`editor/large_view.rs`): ≤ 64 MiB, read with `read_file(path, 64 MiB)` (015's
  `max` cap raised from 16 to 64 MiB on the client; tags above 16 MiB carry no hash), lossy UTF-8,
  line-start index (`Vec<u32>`, 4 B per line), gpui `uniform_list` of lines (cut at 10,000 chars with
  "…" for display), line numbers, Ctrl+F literal find (case toggle; next/previous; "N matches"
  counted up to 100,000), Ctrl+G go to line, click/Shift+click line selection + Ctrl+C,
  "Open in terminal editor" (015's TUI editor command in a new session tab on the host), "Edit
  anyway" when ≤ 4 MiB. Reload on change when ≤ 16 MiB (debounced 1 s), else "Changed on disk —
  Reload".
- Binary (015 header `binary`) or > 64 MiB: 015's summary with "Download to…".
- Not valid UTF-8 (015 lossy): editor read-only (`set_readonly`), header "Not UTF-8 — read-only",
  no LSP.

## R18 — Keys

**Decision** (`keys.rs`, editor context only unless noted; macOS uses Cmd for Ctrl):

| Key | Action | Source |
|---|---|---|
| Ctrl+S / Ctrl+K S | Save / Save all | ours |
| Ctrl+W, Ctrl+F4 | Close tab | ours (terminals keep Ctrl+W) |
| Ctrl+Tab / Ctrl+Shift+Tab, Ctrl+PageDown / PageUp | Next / previous tab | ours |
| Ctrl+F / Ctrl+H (macOS Cmd+F / Cmd+Alt+F) | Find / replace | gpui-kit (macOS replace rebound) |
| Ctrl+G | Go to line | ours |
| Ctrl+D | Add next occurrence | ours |
| Ctrl+/ | Toggle line comment | ours |
| Ctrl+Space | Completions | gpui-kit action `ShowCompletions` |
| Ctrl+. | Code actions | gpui-kit |
| Ctrl+K Ctrl+I | Show hover | ours |
| F12 / Ctrl+click | Go to definition | gpui-kit action / built-in |
| Shift+F12 | Find all references | ours |
| F2 | Rename symbol | ours (explorer keeps F2 = rename file) |
| Shift+Alt+F | Format document | ours |
| F8 / Shift+F8 | Next / previous problem | ours |
| Ctrl+Shift+M | Problems view (global) | ours |
| Ctrl+Shift+[ / ] | Fold / unfold | ours on `set_folded` |
| Alt+Z | Toggle soft wrap | ours |
| Ctrl+Alt+Up/Down | Add cursor above/below | gpui-kit |
| Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z | Undo / redo | gpui-kit |

Kept from 008/015 (not taken by the editor): Ctrl+Shift+P quick open (VS Code's palette key),
Ctrl+Shift+K palette (VS Code's delete line), Alt+arrows pane focus (VS Code's move line),
Ctrl+Shift+W close card, Ctrl+Shift+F search, Ctrl+Shift+E explorer, Ctrl+P quick open. macOS: Cmd+D
in an editor adds the next occurrence (VS Code) instead of splitting (008 `SPLIT_RIGHT`; splitting
stays in the palette and in terminal focus); gpui-kit's Cmd+Shift+F (replace) is rebound to
Cmd+Alt+F so Cmd+Shift+F stays project search; Cmd+Alt+Up/Down (008 focus) add cursors in an editor,
as in VS Code. Tests: editor keys never bound in terminal context, distinct from each other, and
equal to a global key only in the documented macOS cases.

## R19 — CLI

`divider lsp ls [--host HOST]` (table: id, server, root with `~`, state, pid, clients, documents,
memory on Linux; JSON array of `ServerInfo` when piped) and `divider lsp stop [--host HOST] (ID |
--all)` (stops; `not_found` exit 3 for an unknown id). Not in the agent manual. Restart = stop; the
next editor use starts it.

## R20 — Native Windows hosts

Everything Windows-specific in one place per concern: discovery PATH from the registry and `.cmd`
handling (`lsp::discover`), job objects (`lsp::server` via 007's terminator), URIs (`proto::lsp::uri`
with a `Platform` parameter, tested on every OS), CRLF handled by the client's line-ending rule;
`fs.watch` for open files is 015's. No handover on Windows (009): the newest daemon's servers serve
the newest client; an older instance's servers stop at its idle timeout.

## R21 — Dependencies and licences

| Crate | Where | Status | Licence | Why |
|---|---|---|---|---|
| `lsp-types` 0.97 | desktop (not behind `gui`) | in lock (through gpui-base) | MIT | gpui-kit's provider traits take its types; the pure editor logic uses them too |
| `ropey` =2.0.0-beta.1 | desktop (not behind `gui`) | in lock (through gpui-base) | MIT | the pure editor logic (sync, reload, workspace edits) works on the same `Rope` as `EditorState`, so it is tested on the Linux host where the `gui` feature cannot build |
| `which` 8 | core | in lock (8.0.6) | MIT | PATH + PATHEXT lookup with a custom PATH |
| `similar` 2.7 | desktop | in lock (through gpui-base, insta) | Apache-2.0 | unified patch for Compare |
| gpui-kit features `tree-sitter-{rust,toml,yaml,markdown,bash,python,javascript,typescript,tsx,go,c,cpp,html,css,diff}` | desktop | crate in lock, grammars new | MIT | syntax highlighting |
| `windows-sys` features | core | existing | MIT/Apache-2.0 | registry PATH read, job objects (007) |

No LSP framework crate (`tower-lsp`, `async-lsp`): the daemon is a client-side multiplexer, not a
server; framing (`Content-Length`) and routing are ~300 lines on `serde_json::Value` and tokio
pipes. Grammar crates are MIT and only in the desktop binary; T045 records the size increase.

**Measured (T045, 2026-12-05)**: `divider-desktop.exe` 36.9 MB in the 013 release
(`0.0.1-preview.166`) → 58.7 MB in `0.0.1-preview.207` (+21.8 MB, +59 %); the first-install zip
47.5 → 71.9 MB. An upper bound for the grammars: the span also holds 014, 015 and the rest of 016
(a build without the grammar features was not made).

## R22 — Budgets

- Daemon per server: id maps, document table (~100 B per document), diagnostics ≤ 20,000 ×
  ~300 B ≈ 6 MB worst case, progress map; 4 servers + 100 documents typically < 5 MB (SC-009).
  Server processes themselves are the owner's toolchain cost (rust-analyzer often 1–3 GB) and are
  bounded only by `max_servers` and idle shutdown.
- Client per document: rope (≈ file size) + `sent` rope (shared chunks) + saved text; 100 documents
  of 100 KB ≈ 30 MB.
- Wire: incremental changes are bytes per keystroke; full text only on open, reload, restart,
  `documentTaken`.
- Editor frame budget: gpui-kit within its 50K-line design range (SC-001, measured by the owner).

## R23 — Security

- Language servers execute project code (build scripts, proc macros, `node_modules/typescript`) as
  the owner; Divider starts them only when the owner opens a file in the editor (agents already run
  with full permissions, round 1 #14). Commands come only from the owner's PATH or host settings,
  never from the repository.
- The daemon never forwards server requests that need a user decision; `workspace/applyEdit` is
  applied only for a command the owner chose in that client.
- No document text, completion or diagnostic text in daemon logs; server stderr goes to per-server
  0600 logs under `~/.divider/log/lsp/`.
- Message size and queue limits (R2) bound memory against a misbehaving server or client.

## Decisions

(Owner reachable only through the integrator; taken from round 9 #2, round 1 #6, research-m2 Q3,
spec 015 and conservative defaults.)

1. Capability `lsp`; RPCs `lsp.resolve`, `lsp.list`, `lsp.stop`, `lsp.lines`; one 009 stream of kind
   `lsp` per client and server carrying LSP 3.17 as JSON lines; data at `Background` priority (R1).
2. The daemon multiplexes one server per (server name, root) for all clients: id rewriting, method
   allowlist, server requests answered by the daemon, applyEdit routed to the commanding stream,
   last-editor-drives document rule, daemon-owned versions (R2).
3. Fixed client capabilities: utf-32/utf-16 positions, no snippets, no client file watching, no
   resource operations, push diagnostics only (R3, R4).
4. Canonical file URIs from one encoder in `divider-proto`; the daemon maps server URIs (realpath,
   Windows spellings) back to the paths clients use (R5).
5. One language table (ids, file names, grammar, comment token, servers, markers) in `divider-proto`;
   15 grammars + JSON in the desktop; discovery on the login PATH resolved via the login shell;
   never project-local binaries (R6).
6. Root = outermost marker folder within the repository, else repository, else folder; library files
   stay with the server that pointed to them (R7).
7. Lifecycle: 60 s init limit, 3 restarts in 5 min, 10 idle minutes, 8 servers, graceful stop then
   process-group/job kill, 2 MiB logs per server; servers watch files themselves (gopls
   `fileWatcher: "fsnotify"`) (R8).
8. Handover: servers stopped at the commit point, nothing in the handover state, clients re-open
   streams and documents; no relay of `lsp` through other instances or host links (R9).
9. Host `settings.toml [lsp]` for overrides; format on save is a desktop preference, default off
   (R10).
10. Editor = gpui-kit code editor with our providers; keyboard hover, references, rename, format,
    Ctrl+D, Ctrl+/ and go to line added by us; syntax colours from the ANSI-16 palette, diagnostic
    colours from existing tokens (R11).
11. Buffers normalised to LF; original line endings and BOM restored on save; indentation detected;
    modified = differs from saved text (R12).
12. Proactive conflict bar on watched changes; clean buffers reload with undo kept; Compare via
    `similar` + gpui-kit `Diff`; Overwrite conditioned on the shown disk version (R13).
13. Workspace edits: open buffers edited (saved if they were clean), unopened files read-edit-write
    with conflict skip; stale results discarded (R14).
14. Editor card with internal tab strip and preview tab (the one exception to 008's rule); one tab
    per file per window (R15).
15. Problems as the explorer card's third view; references in the Search view; diagnostics cached on
    the daemon and replayed (R16).
16. Limits 4 MiB / 50,000 lines / 20,000-char lines editable; large view ≤ 64 MiB; binary and larger →
    015 summary; non-UTF-8 read-only (R17).
17. VS Code-like keys in editor focus only; 008/015 globals kept; macOS Cmd+D exception (R18).
18. CLI `divider lsp ls|stop`; nothing in the TUI (R19).
19. Not done (Ponytail; recorded so nobody assumes them): tab restore and crash recovery of unsaved
    text, keymap customisation, snippets, signature help, inlay hints, outline/symbols, semantic
    tokens, merge editor, tab reordering, same file in two cards, move line, opening files from
    terminal output, installing servers.
20. ADR-029 records the lasting parts: capability, stream kind and priority, multiplexing and
    document rules, URI canon, discovery and roots, lifecycle and handover behaviour, error codes
    100–105.

### Decisions taken during implementation (owner away)

21. **Pull diagnostics** (supersedes "push diagnostics only" in 3): the client capability
    `textDocument.diagnostic` and `workspace.diagnostics.refreshSupport` are advertised and
    `textDocument/diagnostic` is forwarded; the daemon answers `workspace/diagnostic/refresh` itself
    and sends `$/divider/diagnosticRefresh` to every stream. Pulled results go to the requesting stream
    only (not cached; clients pull again after a reconnect). The desktop pulls 300 ms after an open or
    change and on refresh, keeps pushed and pulled lists apart per server and file and shows them
    merged (rust-analyzer pulls its own diagnostics and pushes `cargo check`'s). Push keeps working.
    Verified live: TypeScript 7.0.2 (pull only; it did not notice a change to an unopened file on
    disk within 60 s — it relies on the client's `didChangeWatchedFiles`, R8) and rust-analyzer
    1.100.1 (pull, and new diagnostics 9 ms after another file changed on disk). Clients other than
    the desktop (none today) get push only.
22. GUI views live in `ui/` with the other views (`ui/editor.rs`, `ui/editor_lsp.rs`,
    `ui/editor_large.rs`); pure logic stays in `editor/` and is tested on the Linux host. Task paths
    such as `editor/card.rs`, `editor/lsp_hub.rs`, `editor/large_view.rs` map to these files.
23. `ServerInfo.log` (the server's log file on the host) was added for "Open server log" in the path
    bar menu.
24. Key context `Editor` (nested in gpui-kit's `Input`); on macOS the editor keeps Cmd+D, Cmd+W and
    Cmd+Alt+arrows (`MAC_EDITOR_EXCEPTIONS`): VS Code's meaning wins in an editor, the global actions
    stay in the palette and in terminals.
25. Known limitations (smaller than planned, recorded so nobody assumes them): references and several
    definitions open a picker overlay, not the Search view; rename uses a dialog, not a popover at the
    symbol; the large view reloads without a debounce; "Open in terminal editor" on Unix hosts only;
    no `additionalTextEdits` (auto-imports) on completion because gpui-kit 0.11 has no
    completion-acceptance hook; Problems has ↑/↓/Enter but no ←/→.
26. Core changes for native Windows hosts found by `scripts/xwin.sh clippy`: the login environment is
    cached on Windows too, `Lookup::Found` boxed in discovery, `sort_by_key` in the multiplexer.
27. Tests: the applyEdit/cancel e2e was racy, not the daemon — the fake server answered completion at
    once, so the daemon (correctly) dropped a `$/cancelRequest` for an answered request; the fake
    server now holds chosen methods unanswered. The real-server test projects carry `[workspace]` so a
    temp dir inside a Cargo workspace does not break rust-analyzer's project load.
28. **Release gate after 016 (2026-12-05)**: `0.0.1-preview.207` published to `artifacts/feed`
    (preview; 166 kept by the feed's pruning rule) and linked into `artifacts/001`/`002`; a 166
    host reports it as available. T042 budgets measured: daemon RSS 16.0 → 18.9 MiB with 4 fake
    servers and 100 documents (< 20 MB); handover 1.16 s with 4 servers vs 2.15 s without (≤ 2 s
    added). The 1 GiB `completion_during_a_large_write_budget` test was **not run**: the VPS disk
    had < 3 GB free (owner rule).
