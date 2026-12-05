# Tasks: Main Editor with Language Servers

**Input**: `specs/016-editor-lsp/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required (constitution V: parsers, concurrency, data loss, security,
protocol encoding). Windows-only code and GPUI views: compile + clippy via `scripts/xwin.sh`; pure
desktop logic is tested on the Linux host with `--no-default-features`.
Prerequisites: spec 009 merged (streams, capabilities, handover); **spec 015 merged** (files
capability, `files.rs` client, explorer/search/file card in the desktop) — 016 edits 015's modules;
spec 011's `Client::capabilities()` if merged (else read `HelloResult.capabilities`).

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = different file, no dependency on an
unfinished task.

Status 2026-12-05: T001–T044 done on `016-editor-lsp`, with the smaller-than-planned parts listed in
research.md Decisions 25 (picker instead of the Search view for references, rename dialog, no
auto-import edits, large view without reload debounce, Problems without ←/→) and pull diagnostics
added (Decisions 21). T021's Windows run waits for the owner; T045 done at the release gate
(`0.0.1-preview.207`, Decisions 28).

## Phase 1: Setup

- [x] T001 Dependencies: `divider-core` gains `which = "8"` (in Cargo.lock) and the `windows-sys`
  features for registry reads (`Win32_System_Registry`) if not enabled; `divider-desktop` gains
  `lsp-types = "0.97"`, `ropey = "=2.0.0-beta.1"`, `similar = "2.7"` as non-optional dependencies
  (versions already locked through gpui-base) and the gpui-kit features `tree-sitter-rust`, `-toml`,
  `-yaml`, `-markdown`, `-bash`, `-python`, `-javascript`, `-typescript`, `-tsx`, `-go`, `-c`, `-cpp`,
  `-html`, `-css`, `-diff` under the `gui` feature; run `cargo deny check licenses` if configured and
  record the outcome in research.md R21 — `crates/divider-core/Cargo.toml`, `crates/divider-desktop/Cargo.toml`.

## Phase 2: Foundational (blocks every story)

- [x] T002 [P] Protocol types: `lsp.rs` with every type of data-model.md "Protocol" (params/results,
  `ServerInfo`, `ServerState`, `Status`, extension method names, limits), `client_capabilities()`
  (research R3, exact JSON), `rpc.rs`: `capability::LSP`, method names `lsp.*`, `STREAM_LSP`, codes
  100–105 (`code::LSP_*`); tests: serde round trips, `Resolved` with each `reason`, unknown fields
  ignored, `client_capabilities()` contains `positionEncodings ["utf-32","utf-16"]`, `snippetSupport:
  false` and no `didChangeWatchedFiles` — `crates/divider-proto/src/lsp.rs`, `crates/divider-proto/src/rpc.rs`, `crates/divider-proto/src/lib.rs`.
- [x] T003 [P] Language table: `Language`, `BuiltinServer`, the tables of research R6/R7,
  `language_for`; tests: every listed name/extension (case-insensitive extensions, exact names before
  extensions, `Cargo.lock` → toml, `.bashrc` → shellscript, unknown → None), server names unique,
  every grammar name is one of the 15 enabled features or `json` — `crates/divider-proto/src/lsp/languages.rs`.
- [x] T004 [P] URIs: `path_to_uri`, `uri_to_path`, `canonical_uri` per `Platform` (research R5);
  tests (both platforms on every OS): spaces, `%`, `#`, `?`, Unicode, `~` literal, drive letters
  (`C:`/`c:`), `%3A`/`%3a`, `localhost` authority, UNC, backslashes, round trips, rejection of
  non-file and relative URIs — `crates/divider-proto/src/lsp/uri.rs`.
- [x] T005 [P] 009 per-kind data priority: stream kind registration (daemon) and `open_stream`
  (client) accept a data priority (`Bulk` default, `Background` for `lsp`); StreamData and END of such
  a stream are queued at that priority; tests: an `lsp`-priority stream's data overtakes queued `Bulk`
  data of another stream, defaults unchanged for existing kinds, no wire change (frames identical) —
  `crates/divider-core/src/streams.rs`, `crates/divider-client/src/stream.rs`.
- [x] T006 [P] Framing: `Content-Length` reader/writer over async pipes (headers case-insensitive,
  `Content-Type` ignored, 16 MiB cap, malformed header → error); tests: split headers, several
  messages per chunk, partial bodies, oversize, CRLF variants — `crates/divider-core/src/lsp/framing.rs`.
- [x] T007 [P] Host settings: `[lsp]` section (data-model.md "Settings"), clamping with a log line,
  TOML → JSON for `init_options`/`settings`; tests: absent section = defaults, overrides of a
  built-in, a new server without `languages` rejected (logged, ignored), out-of-range numbers clamped,
  malformed file → defaults — `crates/divider-core/src/settings.rs`.
- [x] T008 [P] Login environment: Unix resolution (`$SHELL -l -i -c` with marker, `env -0`
  parsing, 10 s limit with process-group kill, fallback PATH), Windows registry PATH with `%VAR%`
  expansion, filtering (`DIVIDER_*`, `SSH_ASKPASS*`, vault grant names); tests: parser with rc noise
  before the marker and binary-safe values, timeout → fallback (a fake shell script that sleeps),
  filtering table — `crates/divider-core/src/lsp/env.rs`.
- [x] T009 Discovery: candidates (settings first, disabled built-ins skipped, overrides merged),
  `which_in` with the login PATH (absolute commands checked directly), per-language cache with 60 s
  miss re-check and settings-mtime invalidation, `LSP_DISABLED`; tests with a temp PATH folder and a
  fake clock: order, overrides, disabled, miss then install then found after 60 s, `tried` list —
  `crates/divider-core/src/lsp/discover.rs` (depends on T003, T007, T008).
- [x] T010 [P] Roots: contracts/servers.md "Roots" incl. `no_root`; tests on temp trees: Cargo
  workspace (outermost `Cargo.toml` within the repo), monorepo `package.json`, `go.work` over `go.mod`,
  no marker → repo root, no repo → folder, file in home → `no_root`, markers above the repo ignored,
  settings markers replace built-ins — `crates/divider-core/src/lsp/root.rs` (depends on T003).
- [x] T011 Fake language server (test support): a scripted JSON-RPC server (initialize result with
  configurable capabilities/positionEncoding, echo of requests as results, publishDiagnostics on
  didOpen/didChange per script, `$/progress`, server→client requests on demand, crash after N
  messages, ignore `shutdown`, spawn a child process, record every received message to a file) run by
  re-executing a test binary (plan.md) — `crates/divider-core/src/testkit.rs`.
- [x] T012 Server process and lifecycle: spawn (cwd, env, pipes, stderr → log with 1 MiB rotation,
  Unix process group, Windows job object via 007's helper, `.cmd` through std), `initialize` (≤ 60 s) →
  `initialized` → `didChangeConfiguration`, states and restart policy (1/5/15 s, 3 per 5 min,
  `Failed` with stderr tail, retry after 60 s), idle stop, `max_servers` eviction, graceful stop then
  group kill + reap; tests with T011 and a fake clock: init order, init timeout, crash ×1–4, idle stop,
  eviction picks the oldest idle, refusal when none idle, a server ignoring `shutdown` and its child
  are both gone after stop, log rotation — `crates/divider-core/src/lsp/server.rs` (depends on T006,
  T008, T011).
- [x] T013 Multiplexer: contracts/lsp-stream.md in full — id rewriting and response routing,
  `$/cancelRequest` mapping, allowlist and refusals, queueing before ready (32 MiB), server-request
  answers (configuration lookup by dotted section, registrations, progress create, workspace folders,
  showMessageRequest → showMessage, showDocument), applyEdit routing (10 s) and fallback, documents
  rules 1–7 with daemon versions, URI rewrite + alias table, diagnostics cache (500/20,000,
  `truncated`), progress cache, attach replay order, detach cleanup; tests with T011 and two streams
  for every rule, oversize client/server messages — `crates/divider-core/src/lsp/mux.rs` (depends on
  T002, T004, T006, T012).
- [x] T014 Service wiring: `LspService` in `Server`, capability `lsp` announced with `files` and
  `streams`, RPC dispatch (`lsp.resolve`, `lsp.list` with Linux RSS, `lsp.stop`, `lsp.lines` with its
  read limits), stream kind `lsp` registration at `Background` priority with the refusal order,
  ≤ 16 streams per connection, connection-end cleanup, `HANDOVER` for pending calls, logging without
  content; tests in-process: each RPC, refusal order table, `lsp.lines` cut at 500 bytes on a UTF-8
  boundary / binary → null / 8 MiB budget, protocol-1 and no-`lsp` connections get nothing —
  `crates/divider-core/src/lsp/mod.rs`, `crates/divider-core/src/server.rs` (depends on T005, T009,
  T010, T013).
- [x] T015 [P] Client library: `has_lsp`, `lsp_resolve/list/stop/lines`, `open_lsp`, `LspConn`
  (JSON lines, ids, cancel on drop, `respond`, bounded events with latest-wins for diagnostics/
  progress), `encoding` module; tests: contracts/client-api.md "Tests" against an in-process daemon
  with T011 — `crates/divider-client/src/lsp.rs`, `crates/divider-client/src/lib.rs` (depends on T002,
  T014 for the in-process tests).
- [x] T016 [P] 015 `read_file` cap 64 MiB (client-only); test: a 20 MiB file returns content with a
  hash-less tag, `max` below size → `Skipped` — `crates/divider-client/src/files.rs`.

## Phase 3: User Story 1 — Edit and save a file on a host (P1) 🎯 MVP

- [x] T017 [P] [US1] Text rules (pure): `decode`/`encode` (BOM, LF/CRLF/mixed with dominant, lossy),
  `detect_indent`, `exceeds_limits` (4 MiB / 50,000 lines / 20,000 chars per line); tests:
  contracts/desktop.md "Tests" text items, byte-exact round trips — `crates/divider-desktop/src/editor/text.rs`.
- [x] T018 [US1] Document model (pure): open rules (one document per file per window, preview
  replacement, pin on edit, target card choice, navigation origin), modified tracking against saved
  text, save queue (one at a time, snapshot at start, edits during save stay modified), save result
  handling (success, `CONFLICT` with/without etag, other errors, disconnected), close decisions; tests
  with injected I/O — `crates/divider-desktop/src/editor/model.rs` (depends on T017).
- [x] T019 [P] [US1] Theme: syntax highlight colours from the ANSI-16 palette (keyword, string,
  number, comment, type, function, constant, punctuation mapped per research R11), `DiagnosticColors`
  (error/text/muted), gpui-kit editor theme fields; test in `glass.rs`: error colour as a 1 px mark on
  the content surface ≥ 3:1 at 70 % and solid — `crates/divider-desktop/src/ui/theme.rs`, `crates/divider-desktop/src/glass.rs`.
- [x] T020 [US1] Editor card and documents (GPUI): `editor::open`, `EditorRegistry`, `EditorCard`
  (tab strip with preview/modified/close, path bar, bar row), `Document` entity on gpui-kit
  `InputBaseState<EditorMode>` (language from T003 → grammar, indentation, soft wrap, folding), title-
  bar tab, save flow (Ctrl+S, Save all, notifications), 015 callers switched to `editor::open`
  (explorer, quick open, search), 015's `files/file_card.rs` removed — `crates/divider-desktop/src/editor/mod.rs`,
  `crates/divider-desktop/src/editor/card.rs`, `crates/divider-desktop/src/editor/document.rs`,
  `crates/divider-desktop/src/files/explorer.rs`, `crates/divider-desktop/src/files/quick_open.rs`,
  `crates/divider-desktop/src/files/search.rs`, `crates/divider-desktop/src/files/file_card.rs`,
  `crates/divider-desktop/src/ui/workspace.rs` (depends on T018, T019).
- [x] T021 [US1] Verify gpui-kit editor behaviours used by 016 in the vendored sources and a Windows
  smoke build: `InputEditsEvent` order and positions with multi-cursor edits, `replace_all` keeps undo,
  `set_readonly`, `add_selection`, `apply_lsp_edits` as one undo step, completion acceptance and
  `additionalTextEdits`, rebinding macOS Cmd+Shift+F; record findings in research.md R11 and pick the
  documented fallbacks where needed — `specs/016-editor-lsp/research.md` (depends on T020).
- [x] T022 [US1] Keys: `EDITOR` table and `Editor` key context (contracts/desktop.md "Keys"), actions
  save/save all/close tab/next-previous tab/go to line/Ctrl+D/Ctrl+/ (line comment from T003)/fold-
  unfold/soft wrap, `PROBLEMS` in `WORKSPACE`, palette commands; tests: no editor key in terminal
  context, pairwise distinct, editor ∩ `WORKSPACE` = ∅ (Windows/Linux) or the documented macOS set,
  `PROBLEMS` not `ctrl-k` — `crates/divider-desktop/src/keys.rs`, `crates/divider-desktop/src/editor/actions.rs` (depends on T020).
- [x] T023 [US1] Close and quit: dialogs for tab, card, window and app (incl. 013's restart path)
  with Save / Don't save / Cancel and file lists; settings `editor.format_on_save`, `editor.soft_wrap`
  (serde defaults); tests: settings round trip with old files, close decision table in T018's model —
  `crates/divider-desktop/src/editor/card.rs`, `crates/divider-desktop/src/settings.rs` (depends on T020).

## Phase 4: User Story 2 — An agent changes a file the owner has open (P1)

- [x] T024 [US2] Disk changes (model + GPUI): watch set membership per document, `fs.changed`/rescan/
  reconnect → `read_file` → equal bytes / reload (`replace_all`, cursor line and scroll restored,
  "Reloaded") / conflict bar / deleted / not-editable bar; bar actions Reload (confirm), Overwrite
  (conditioned on the shown etag, newer conflict updates the bar), Hide, Recreate; tests in the pure
  model: state table of contracts/desktop.md "Changes on disk", 100 random interleavings of owner
  edits, saves and agent writes (incl. same-size same-second rewrites, deletes) with an in-memory host
  model checking no lost text and no blind overwrite (SC-003) — `crates/divider-desktop/src/editor/model.rs`,
  `crates/divider-desktop/src/editor/document.rs` (depends on T018, T020).
- [x] T025 [US2] Compare tab: unified patch with `similar` (disk vs buffer, 3 lines of context),
  gpui-kit `Diff` split view with headers, bar actions, auto-close on resolution; test (pure): patch
  of known texts parses with `DiffFile::parse` semantics (hunk headers, no-newline-at-end marker) —
  `crates/divider-desktop/src/editor/compare.rs` (depends on T024).

## Phase 5: User Story 3 — Language intelligence from the host (P1)

- [x] T026 [P] [US3] Sync (pure): `edits_to_changes` from `InputEditsEvent`-like batches on the
  `sent` rope in utf-8/utf-16/utf-32, full-text changes, `needs_full` handling; tests: single and
  multi-cursor batches, inserts/deletes across lines, emoji and CJK columns, replace of whole text —
  `crates/divider-desktop/src/editor/sync.rs` (depends on T015 for `encoding`).
- [x] T027 [US3] LspHub and providers (GPUI): resolve (cache, navigation rule), conns per (server,
  root), `didOpen`/`didChange`/`didSave`/`didClose`, status handling (ready → capabilities/encoding,
  `restarted` → re-open, failed/stopped, reconnect → re-open and re-send), server state in the path
  bar and its menu (Restart, Open server log, Copy root path), diagnostics → `diagnostics_mut`,
  `CompletionProvider` (triggers, resolve, text edits, additional edits), `HoverProvider`,
  `DefinitionProvider` + `show_document` hook + multi-location picker, `CodeActionProvider` (resolve,
  edit, command, forwarded applyEdit) — `crates/divider-desktop/src/editor/lsp_hub.rs` (depends on T015,
  T020, T021, T026).
- [x] T028 [P] [US3] Workspace edits (pure): planning per research R14 (stale revision check, open
  clean → edit + save, open modified → edit only, unopened → read/edit/conditional write with conflict
  skip, non-text operations refused, 4 at a time), position conversion with the read text, summary
  strings; tests per contracts/desktop.md "Tests", plus a 20-file rename (10 open, 10 not; conflicts
  injected on random unopened files) run 10 times against an in-memory host model: every file holds the
  new text or is reported skipped (SC-007) — `crates/divider-desktop/src/editor/workspace_edit.rs`
  (depends on T015, T017).
- [x] T029 [US3] Actions (GPUI): keyboard hover popover (Ctrl+K Ctrl+I, diagnostics first), references
  (single jump, Search-view result set with "Back to search", `lsp.lines` for line text), rename
  (prepareRename, popover, 30 s, apply via T028), format document (Shift+Alt+F) and format on save
  (2 s limit, skip note), "No definition found" notes — `crates/divider-desktop/src/editor/actions.rs`,
  `crates/divider-desktop/src/files/search.rs` (depends on T027, T028).
- [x] T030 [US3] Server file watching check: an ignored e2e test per
  installed real server (rust-analyzer, gopls with `fileWatcher`, pyright, typescript-language-server,
  clangd — each skipped when not on PATH) edits a non-open file and asserts new diagnostics for an open
  one within 10 s; record results in research.md R8; a server that does not watch gets its own watcher
  option in the built-in table (T003) — `crates/divider-cli/tests/e2e.rs`, `specs/016-editor-lsp/research.md`
  (depends on T014).

## Phase 6: User Story 4 — See every problem in the project (P2)

- [x] T031 [P] [US4] Problems model (pure): merge per (server, root), replace on `ready`, filters,
  sort by path/position, 10,000-row cap, truncation rows, F8/Shift+F8 navigation order; tests —
  `crates/divider-desktop/src/editor/problems.rs` (depends on T002).
- [x] T032 [US4] Problems view (GPUI): explorer header switch "Files · Search · Problems N",
  Ctrl+Shift+M, severity toggles with drawn marks (×, hollow triangle, hollow square), grouped
  virtualized list, activation → `editor::open` with range, empty states, keyboard; F8/Shift+F8 in the
  editor with hover popover — `crates/divider-desktop/src/editor/problems_view.rs`,
  `crates/divider-desktop/src/ui/marks.rs`, `crates/divider-desktop/src/files/explorer.rs` (depends on
  T027, T031).

## Phase 7: User Story 5 — Language servers are managed by the host (P2)

- [x] T033 [US5] Handover commit: after `--check-handover` succeeded and the answer was sent, stop
  every language server (parallel `shutdown`/`exit`, kill at 1.5 s, reap, close pipes/jobs) before
  `execv`; `execv` failure keeps the daemon running without servers; tests: a handover with a running
  fake server (and its child) leaves no process of it and B serves a new stream with a new server;
  a refused handover leaves the server running — `crates/divider-core/src/handover.rs`,
  `crates/divider-core/src/lsp/mod.rs` (depends on T014).
- [x] T034 [P] [US5] CLI `divider lsp ls|stop` (contracts/cli.md): table (insta, failed row), JSON
  piped, exit codes, older-daemon message — `crates/divider-cli/src/lsp.rs`, `crates/divider-cli/src/main.rs`
  (depends on T015).
- [x] T035 [US5] e2e through the throwaway sshd (quickstart §1): settings with the fake server,
  `lsp ls` JSON, SSH cut → same pid and cached diagnostics replayed after reconnect (SC-005), handover
  → no fake-server process left and a new one on the next stream, `lsp stop --all` — `crates/divider-cli/tests/e2e.rs`
  (depends on T033, T034).

## Phase 8: User Story 6 — Large, binary and non-UTF-8 files (P2)

- [x] T036 [US6] Large-file view: line index, `uniform_list` rows (10,000-char cut), find bar (literal,
  case, next/previous, count to 100,000; search off the UI thread for > 1 MiB), go to line, line
  selection and copy, "Open in terminal editor" (015 editor command), "Edit anyway" (≤ 4 MiB), reload
  on change ≤ 16 MiB else Reload button; pure tests for the line index, find counting and line
  selection — `crates/divider-desktop/src/editor/large_view.rs` (depends on T016, T020).
- [x] T037 [US6] View choice integration: summary (binary, > 64 MiB) with "Download to…", not-UTF-8
  read-only editor without LSP, not-editable bar when a watched file becomes binary/too large
  (Reopen); tests in the pure model — `crates/divider-desktop/src/editor/model.rs`, `crates/divider-desktop/src/editor/document.rs`
  (depends on T024, T036).

## Phase 9: User Story 7 — Familiar keys (P2)

- [x] T038 [US7] Key audit: every row of contracts/desktop.md "Keys" bound and in the palette, macOS
  bindings (Cmd+Alt+F replace, Cmd+D exception), terminal context free of editor keys; extend T022's
  tests with the full table — `crates/divider-desktop/src/keys.rs`, `crates/divider-desktop/src/editor/mod.rs`
  (depends on T022, T029, T032).

## Phase 10: Polish & cross-cutting

- [x] T039 [P] Windows: `scripts/xwin.sh clippy` clean for core (`lsp::discover` registry PATH,
  `lsp::server` job objects and `.cmd`), client and desktop editor views — (depends on T014, T038).
- [x] T040 [P] Relay boundary: tests that the 009 `instances` relay and 011 host links do not forward
  `lsp.*` methods or the `lsp` kind — `crates/divider-core/src/relay.rs` (depends on T014).
- [x] T041 [P] Logs: assert daemon logs contain method names/sizes but no document text, completion
  labels or diagnostic messages (fake server sending marker strings) — `crates/divider-core/src/lsp/mod.rs`
  (depends on T014).
- [x] T042 [P] Budgets: ignored tests — daemon memory with 4 fake servers and 100 documents (< 20 MB,
  SC-009), completion round trip during a 1 GiB `fs.write` on the same connection vs without (≤ 2×,
  SC-004), handover commit duration with 4 servers (≤ 2 s added) — `crates/divider-cli/tests/e2e.rs`
  (depends on T035).
- [x] T043 Docs: ADR-029 (written with this spec) updated if the implementation changed a recorded
  decision; M2 status line in `docs/decisions.md` "Plan"; 015's `contracts/desktop.md` "File card"
  marked as superseded by 016 (one line); `divider lsp` in the CLI help — `docs/decisions.md`,
  `specs/015-remote-files/contracts/desktop.md`, `crates/divider-cli/src/main.rs`.
- [x] T044 Gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, tests of proto,
  core, client, cli, desktop (`--no-default-features`), `scripts/xwin.sh clippy` — (depends on all).
- [x] T045 Artifacts for the owner: Windows desktop build and Linux `divider` into `artifacts/016/`;
  record desktop binary size growth from the grammars in research.md R21 — (depends on T044).
  Done as: the `0.0.1-preview.207` release (`artifacts/feed`; `artifacts/001` desktop and
  launcher, `artifacts/002` hosts), no separate `artifacts/016`; size in R21 (Decisions 28).

## Dependencies

- Phase 2: T002, T003, T004, T005, T006, T007, T008, T010, T011, T016 in parallel; T009 after T003,
  T007, T008; T012 after T006, T008, T011; T013 after T002, T004, T006, T012; T014 after T005, T009,
  T010, T013; T015 after T002 (tests after T014).
- US1: T017 any time; T018 after T017; T019 any time; T020 after T018, T019 (and 015 merged); T021,
  T022, T023 after T020.
- US2: T024 after T018, T020; T025 after T024.
- US3: T026 after T015; T027 after T015, T020, T021, T026; T028 after T015, T017; T029 after T027,
  T028; T030 after T014.
- US4: T031 after T002; T032 after T027, T031.
- US5: T033 after T014; T034 after T015; T035 after T033, T034.
- US6: T036 after T016, T020; T037 after T024, T036.
- US7: T038 after T022, T029, T032.
- Polish after the stories they cover; T044, T045 last.

## Parallel examples

- Phase 2 start: T002 (proto types), T003 (languages), T004 (URIs), T005 (priority), T006 (framing),
  T007 (settings), T008 (env), T010 (roots), T011 (fake server), T016 (read cap).
- After Phase 2: T017 + T019 + T026 + T028 + T031 + T034 (different files, pure or CLI).
- After T027: T029 + T032; T033 + T036 independently.

## MVP

Phases 1–4 (edit, save, conflicts) give the owner a safe editor on every host even without language
servers; Phase 5 (LSP) follows immediately; US4–US7 in any order. Start T011–T014 early: every LSP
story and the e2e tests depend on the daemon manager.
