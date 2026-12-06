# Tasks: Session History Search

**Input**: `specs/019-history-search/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required (constitution V: parsers, persistence, concurrency, security,
lossless journaling).

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = no dependency on an unfinished task
and a different file. Field rules are cited as `data-model.md Entity.field`; the data model is the
canonical source, tasks state only additions. Implementation starts after specs 010, 011 and 014
are merged (spec order; shared `target` dir).

## Phase 1: Setup

- [X] T001 Module skeletons registered: `crates/divider-proto/src/history.rs` (in `lib.rs`);
  `crates/divider-core/src/history.rs` with children `history/{journal,files,redact,index,indexer,
  transcripts,search,disk,tests}.rs` and `history/transcripts/{claude,codex,omp}.rs` (in
  `lib.rs`); `crates/divider-client/src/history.rs`; `crates/divider-cli/src/history.rs`,
  `crates/divider-cli/src/tui/history.rs`; `crates/divider-desktop/src/ui/history.rs`.
- [X] T002 **Gate — cross-builds with bundled SQLite (research R14)**: add `rusqlite = { version
  = "0.43", features = ["bundled"] }` to `crates/divider-core/Cargo.toml`; build `divider-cli` for
  `x86_64`/`aarch64-unknown-linux-musl` (`cargo zigbuild`) and `x86_64`/`aarch64-pc-windows-msvc`
  (`scripts/xwin.sh`). If MSVC fails for lack of `clang-cl`, apply R14 option 1 (`scripts/zig-cc`
  wrapper via `CC_<target>`, or as `clang-cl` on `PATH` inside `scripts/xwin.sh`), else option 3
  (prebuilt static `sqlite3.lib` under `.dev/` + `SQLITE3_LIB_DIR`/`SQLITE3_STATIC`); option 2
  (installing clang) only with the owner's consent (disk). Unit test
  `history::tests::sqlite_has_fts5_trigram` (`PRAGMA compile_options` has `ENABLE_FTS5`; creating
  the data-model.md "Index" fts table succeeds). Record the outcome and binary sizes in
  research.md R14. `cargo deny check licenses` passes. Blocks every core task.
  *Status: passed (R14). No `deny.toml` exists, so licences were checked by hand (MIT + public
  domain).*
- [X] T003 [P] Codex rollout shapes: pin `session_meta`, `response_item` payload types
  (`message`, `function_call`, `function_call_output`, `reasoning`) and injected-context prefixes
  from the upstream `codex-rs` protocol types; write fixture
  `crates/divider-core/src/history/testdata/codex/rollout-sample.jsonl`; update
  contracts/sources.md "Codex" if anything differs.
- [X] T004 [P] Dependency re-check at implementation time: compare research.md contract points
  V1 (010 `GrantStore::env_values()` + generation — add it in `crates/divider-core/src/vault.rs`
  if missing, read-only), H1 (011 `ConnectionState`, `HostPrefs.pinned`, `PromptPolicy::Never`),
  U1/U2 (014 `usage::files::{allowed, open}`, `TrackedFile`, `ClaudeReport.transcript_path`) with
  the merged code; update research.md and the contracts for any difference.

## Phase 2: Foundational (blocks every story)

- [X] T005 [P] Wire types and rules in `crates/divider-proto/src/history.rs` and `rpc.rs`
  (contracts/client-api.md "divider-proto::history"): every data-model.md "Wire" type with serde
  (`SearchLine` as `{"source"|"hit"|"end": …}`), `SourceId` parse/format/validation
  (data-model.md SourceId), constants, `fold`, `find`, capability/method/stream-kind names, codes
  90–94, `CreateOptions.record`, `SessionInfo.record` (`default = true`). Tests: round trips,
  older `SessionInfo` without `record`, `find` ranges on multi-byte text and on chars whose
  lowercase is several chars (`İ`), SourceId rejects relative paths and bad lineage.
- [X] T006 [P] `[history]` settings (data-model.md HistorySettings, bounds and defaults, log on
  out-of-range) — `crates/divider-core/src/settings.rs` (+ tests).
- [X] T007 [P] History folder: `Paths::history()` (`history` / `history-admin` when
  `Paths.elevated`), folder checks of contracts/storage.md "Folder" (not a symlink, owned by the
  user, 0700 on Unix), file creation 0600 helper — `crates/divider-core/src/paths.rs`,
  `crates/divider-core/src/history.rs`. Tests: symlinked folder refused; modes.
- [X] T008 [P] Journal files: segment naming/rotation at 8 MiB, line → segment lookup, range read
  (by line, and by byte offset from the index), marks.tsv append/parse, meta.json atomic
  write/read with `version` (data-model.md SessionMeta, Mark file, Segment) —
  `crates/divider-core/src/history/files.rs`. Tests: rotation boundary, lookup across segments,
  partial trailing line ignored on read, cut segments → `first_pos`.
- [X] T009 [P] Redaction (research R9, contracts/storage.md "Redaction"): redaction set from
  `(generation, Vec<(name, Secret)>)`, values < 8 bytes dropped, longest first; token scanner for
  the listed formats incl. private-key blocks across lines (stateful for journals) —
  `crates/divider-core/src/history/redact.rs`. Tests: each pattern positive + near miss, two
  overlapping values, NAME sanitising, `Debug` of the set prints no value.
- [X] T010 [P] Emulator helpers in `crates/divider-core/src/vt.rs`: plain text of the rows from a
  `TrackedGridRef` to the row above the active top as logical lines (unwrap; a soft-wrapped line
  continuing onto the screen excluded), plain text from a ref to the end of the screen (live
  scan), logical-line walk backwards from the cursor for locate (rows count per logical line),
  terminal-cursor row ref on the primary screen. Tests on real terminals: wrapped line straddling
  the boundary, resize reflow, alternate screen active.
- [X] T011 [P] Index layer (data-model.md "Index", contracts/storage.md "Index"): open/create with
  pragmas, `quick_check` + `user_version` → rename and rebuild signal, rowid allocation
  `(ts_ms << 20) | n` with collision bump, chunk+fts insert/delete in one transaction, source
  delete, query builder (distinct folded trigrams, quoting, ≤ 32 spread), `ORDER BY rowid DESC`
  iterator with a cancel-checking progress handler, read-only connection with `busy_timeout` —
  `crates/divider-core/src/history/index.rs`. Tests: ordering by time with out-of-order inserts,
  query with `"` and multi-byte chars, delete leaves no fts rows (`fts` count), reader during a
  writer transaction, version mismatch detection, cancellation stops iteration.
- [X] T012 [P] `history::disk`: `free_bytes(path)` (statvfs / `GetDiskFreeSpaceExW`, 5 s cache,
  injectable for tests), `lower_thread_priority()` per OS (research R7) —
  `crates/divider-core/src/history/disk.rs`; `windows-sys` feature `Win32_Storage_FileSystem` in
  `crates/divider-core/Cargo.toml`.

## Phase 3: User Story 1 — Find text from any session on a host (P1) 🎯 MVP part 1

- [X] T013 [US1] Journal (research R2, R3; data-model.md Journal): cursor, `next_line`, flush
  triggers (256 newlines / 256 scrollback rows), line rules (controls removed, 64 KiB cap with
  ` «cut»`), time marks once per second, redaction before write, BufWriter flushed ≥ 1/s, lazy
  files, final flush (history + screen, trailing blanks dropped), `gap lost` on cursor loss, I/O
  error pause/retry — `crates/divider-core/src/history/journal.rs`. Tests (real emulator, temp
  folder): **1,000,000-line flood journaled exactly 1..1,000,000** (SC-002 in-process), `yes ''`
  (empty lines), a 1 MB single line (cut), wrapped long lines, `printf '\e[3J'`, `clear`
  (`\e[H\e[2J\e[3J`) and `\ec` after unjournaled lines (history and the screen above the cursor
  recorded first, nothing twice), the same sequences split across two reads, alt-screen program
  leaves nothing, resize mid-output.
- [X] T014 [US1] Session hook in `crates/divider-core/src/session.rs`: in `feed`, split chunks
  into pieces of ≤ 256 newlines and ≤ `256 × cols` bytes and before `ESC [ 3 J` / `ESC [ 2 J` /
  `ESC c` (flush when a chunk ends with a prefix of them, research R2), journal flush between parts; journal
  created at spawn when `record` (CreateOptions.record → parent's → setting); flush at
  `finalize` and on kill; `meta` updates on rename/agent change; `Cmd::HistoryScan {query,
  limit}` answered from the cursor→screen text (redacted, ≤ 50 hits, ≤ 5 ms). Tests: session-level
  flood through a real PTY; helper inherits `record = false`; exit writes `ended_ms`/`exit_code`.
- [X] T015 [US1] Store and lifecycle: `history::Store` (folder, settings reload every 60 s,
  election on `index.lock` at start and every 30 s using the daemon lock helpers, journal registry
  for the in-process indexer channel), crash recovery of research R12 at start —
  `crates/divider-core/src/history.rs`, `crates/divider-core/src/daemon.rs`. Tests: two stores on
  one folder → one indexer; lock released → other takes it within 30 s; recovery marks a dead
  lineage's journal `daemon_stopped`.
- [X] T016 [US1] Indexer, journal part (research R7, contracts/storage.md "Indexer"): dedicated
  low-priority thread, queue (live journals first), journal ingestion by segment offset in chunks
  ≤ 32 lines / 4 KiB with tail re-chunking, polling other daemons' journals every 2 s, batches
  ≤ 1 s / 4 MiB, retention (days) and quota/per-session cap/disk guard of research R13 with an
  injectable clock and free-space source, `optimize` and `incremental_vacuum` —
  `crates/divider-core/src/history/indexer.rs`. Tests: line findable after ingestion; tail
  chunk re-chunk without duplicates; retention deletes old segments/journals and their rows;
  quota evicts ended before live; guard pauses at < 1 GiB and resumes at ≥ 1.5 GiB; usage ≤ 90 %
  after a quota pass; on T011's rebuild signal the old file is renamed, every journal and
  transcript is re-queued newest first and `state = indexing` until done.
- [ ] T017 [US1] Search handler (research R10, contracts/protocol.md "Stream kind"): register
  `history.search` in the daemon's `Kinds` and announce `history` in hello; validation/refusal
  texts; live scan via `Cmd::HistoryScan` over own recording sessions; index scan with filters,
  per-source cap 20, limit/`more`, verification against segment files (missing → dropped);
  NDJSON writer; `SearchEnd` with state/progress/note; 30 s budget; cancellation —
  `crates/divider-core/src/history/search.rs`, `crates/divider-core/src/server.rs`. Tests
  (daemon harness): marker in an ended session found after a daemon restart; on-screen hit
  flagged; limit and `more`; cancel stops within 200 ms (SC-007) on a 100k-chunk index; REFUSED
  texts; non-recording session never appears; schema mismatch → `note` + live hits only;
  **SC-006**: a session holding an env-mode grant (spec 010 test harness) prints the value on
  screen and into history → a byte search of every file under the history folder, every hit of a
  search for the value's first 8 characters and `history.read` of the journal find it 0 times.
  *Status: implemented. Covered: on-screen flag, non-recording session absent, ended session found
  (CLI e2e), cancel within 200 ms on 100k chunks, schema mismatch note, SC-006 in-process
  (journal + index). Not written: marker found after a daemon restart, limit/`more`, REFUSED
  texts through the daemon harness, SC-006 byte search through the env-mode grant harness.*
- [ ] T018 [P] [US1] Client: `history_search`, `SearchStream` (NDJSON splitter ≤ 64 KiB/line,
  malformed → protocol error + CANCEL, drop = CANCEL), capability gate (`HISTORY_UNSUPPORTED`
  without sending), local `QUERY_TOO_SHORT`, `history_state`; `MultiSearch` (one task per host,
  `NotConnected` without connecting, state mapping of data-model.md HostSearch) —
  `crates/divider-client/src/history.rs`, `crates/divider-client/src/lib.rs`. Tests against a fake
  daemon: lines split across frames, gate, state per outcome.
  *Status: implemented and exercised against real daemons (v2 shared store, CLI e2e, flood). Not
  written: the fake-daemon tests (frames split, gate without sending, state per outcome).*
- [X] T019 [US1] CLI `divider search` (contracts/cli.md "search": flags, `--all-hosts` from
  `hosts.json` with `PromptPolicy::Never` and 10 s deadline, grouped terminal output with bold
  matches, JSON shape, exit codes 0/3/1/2) — `crates/divider-cli/src/history.rs`,
  `crates/divider-cli/src/main.rs`. E2E in `crates/divider-cli/tests/local.rs` (private HOME):
  marker found with `ref`; no match → 3; < 3 chars → 2; older daemon → 1 with message.
- [X] T020 [US1] Desktop search overlay (contracts/desktop.md "Entry points", "Search overlay"):
  palette item, Ctrl+Shift+F/⌘⇧F in `keys::WORKSPACE` (+ key tests), Input with 250 ms debounce
  and cancel-on-change, filters row, host strip with HostSearch texts and usage tooltip, virtual
  result list (host headers, two-line source rows with roster marks, mono hit rows with highlight),
  footer, empty states — `crates/divider-desktop/src/ui/history.rs`,
  `crates/divider-desktop/src/ui/palette_view.rs`, `crates/divider-desktop/src/keys.rs`,
  `crates/divider-desktop/src/remote.rs`. GPUI headless tests per contracts/desktop.md "Tests"
  (overlay, merge order, host states); contrast test of the match highlight on the overlay
  surface in `crates/divider-desktop/src/glass.rs`.
  *Status: key is Ctrl+Shift+H (research.md). Logic tests run on the host; the UI is compiled for
  Windows but not yet run (owner's quickstart).*

## Phase 4: User Story 2 — Open a hit (P1) 🎯 MVP part 2

- [X] T021 [US2] Core `history.read` (journal ranges with marks and `ts_ms`, transcript messages
  from chunks; ≤ 2,000 items / 512 KiB; clamping and `NO_SUCH_SOURCE`) and `history.locate`
  (`Cmd::HistoryLocate` in the owner thread using T010's walk; `LINE_GONE`) —
  `crates/divider-core/src/history/search.rs`, `crates/divider-core/src/session.rs`,
  `crates/divider-core/src/server.rs`. Tests: read around a line across a segment boundary; read
  of a cut range; locate of a line still in history returns rows that, applied to a copy of the
  emulator, land on the line; older line → `LINE_GONE`.
- [X] T022 [P] [US2] Client `history_read`, `history_locate`, `nearest_row` (contracts/client-api.md
  "Jump helper") — `crates/divider-client/src/history.rs`. Tests: exact hit, shifted by new
  output, wrapped logical line returns its first row, absent → None.
- [X] T023 [US2] Desktop opening and viewer card (contracts/desktop.md "Opening a hit", "Viewer
  card"): open session + locate + centred scroll + highlight (cleared by key/click/10 s), viewer
  card with readonly `Editor`, windowed loading, gap lines, transcript message headers, position
  text, Alt+Enter — `crates/divider-desktop/src/ui/history.rs`, `crates/divider-desktop/src/ui/
  pane.rs`, `crates/divider-desktop/src/ui/workspace.rs`. First confirm the gpui-kit 0.11 `Editor`
  readonly API (soft wrap, scroll-to-row, selection copy); if it cannot scroll to a row, render
  the viewer with `v_virtual_list` + selectable text and record the deviation in research.md.
  Headless tests: LINE_GONE opens the viewer; position text maps rows to lines.
  *Status: Editor API confirmed; not yet run on Windows.*
- [X] T024 [P] [US2] CLI `divider history show` (REF with `--around`, SOURCE with `--from/--lines`,
  gutter `>`, gap lines, JSON, exit 3) — `crates/divider-cli/src/history.rs` + e2e.

## Phase 5: User Story 3 — Transcripts and Resume (P2)

- [X] T025 [US3] Transcript sources (contracts/sources.md "Homes and files", "Reading"): homes
  (defaults + `CLAUDE_CONFIG_DIR`/`CODEX_HOME` from session spawn env, stored in `home`),
  15 s stat scan with directory-mtime skip, retention-window filter, reading only via 014
  `usage::files::open` + `TrackedFile`, rewrite detection (`file_id`, size, `head_hash`), file gone
  → delete, common extraction/chunking (4 KiB/1 KiB caps, redaction, message numbering) —
  `crates/divider-core/src/history/transcripts.rs`. Tests: append, partial last line, truncate,
  rewrite with same size, symlink escape refused before open, sub-agent `parent`.
- [X] T026 [P] [US3] Claude Code extractor + resume argv — `crates/divider-core/src/history/
  transcripts/claude.rs`, fixture `history/testdata/claude/*.jsonl` (trimmed from real files on
  the VPS, no secrets: replace text with lorem but keep structure). Tests per contracts/sources.md.
- [X] T027 [P] [US3] Codex extractor (needs T003) — `crates/divider-core/src/history/transcripts/
  codex.rs`. Tests incl. injected-context skip.
- [X] T028 [P] [US3] omp extractor + resume argv — `crates/divider-core/src/history/transcripts/
  omp.rs`, fixtures `history/testdata/omp/*.jsonl` (sanitised as T026). Tests incl. known
  non-message types not counted as skipped, `thinking` excluded.
- [X] T029 [US3] Indexer, transcript part: back-fill newest first, ≤ 16 MiB/s reads, live journal
  text before back-fill, progress bytes, skipped counters persisted in `meta`, `transcripts =
  false` → entries deleted at the next pass — `crates/divider-core/src/history/indexer.rs`. Tests:
  ordering of back-fill, progress values, setting off deletes rows. Ignored bench: echo latency
  and RSS during back-fill of a generated 2 GB transcript tree (SC-009).
  *Status: back-fill reads ≤ 4 MiB per round since 2026-12-06 (live text first even behind huge
  files). The ignored bench measures the back-fill rate (5.2 MiB/s); echo latency and RSS under a
  2 GB back-fill are a long run, deferred to the 020 gate.*
- [X] T030 [US3] Resume and links: `SourceInfo.resume` per contracts/sources.md "Resume rules";
  `SessionMeta.transcript` from 014's `ClaudeReport.transcript_path` (D14); desktop Resume
  (button, Ctrl+Enter, disabled reasons, error notification) —
  `crates/divider-core/src/history/search.rs`, `crates/divider-core/src/history/journal.rs`,
  `crates/divider-desktop/src/ui/history.rs`. Tests: resume absent for sub-agent/bad id/missing
  folder; desktop headless: Ctrl+Enter creates a session with the argv and cwd (fake client).

## Phase 6: User Story 4 — Recording controls and disk (P2)

- [X] T031 [US4] `session.record` and creation option: toggle rules of research R2 (flush on off,
  cursor at the terminal cursor row on on, `gap not_recording`), `HISTORY_OFF`, `EXITED`,
  `SessionInfo.record` updates; `CreateOptions.record` resolution incl. helpers —
  `crates/divider-core/src/session.rs`, `crates/divider-core/src/server.rs`. Tests: text printed
  while off (in history and still on screen) never recorded nor found; helper inherits.
- [X] T032 [US4] `history.forget` (live: flush, delete, new journal from the cursor row, gap;
  ended: delete files + rows or leave rows to the indexer; transcript refused; relay forward for
  other daemons' live sessions) — `crates/divider-core/src/history/search.rs`,
  `crates/divider-core/src/history.rs`. Tests: forgotten text never found; files gone; numbering
  continues.
- [X] T033 [US4] `history.state` (data-model.md HistoryState from store + indexer + disk) —
  `crates/divider-core/src/history/search.rs`. Tests: fields while indexing, paused (fake
  free space), unavailable (bad folder).
- [X] T034 [US4] Desktop recording controls (contracts/desktop.md "Recording controls"): pane menu
  check item and forget dialog, "not recording" header text, palette "New terminal on this
  computer (not recorded)", "Do not record" in spec 010's new-session dialog when present, help
  text — `crates/divider-desktop/src/ui/pane.rs`, `crates/divider-desktop/src/ui/palette_view.rs`,
  `crates/divider-desktop/src/ui/history.rs`. Headless tests: toggle calls `session_record`;
  `HISTORY_OFF` disables the item with the message.
  *Status: "Do not record" in spec 010's dialog not added (research.md); not yet run on Windows.*
- [X] T035 [P] [US4] CLI `divider history` (state output, paused text), `history forget`,
  `history record on|off`, `--no-record` on `run`/`new` — `crates/divider-cli/src/history.rs`,
  `crates/divider-cli/src/main.rs`, `crates/divider-cli/src/agent.rs` + e2e (`--no-record` session
  text not found; forget; record off message; JSON); `--help` of `search` and `history` carries
  the limits paragraph of contracts/cli.md (FR-023).
- [X] T036 [P] [US4] Client `history_forget`, `session_record`, `CreateOptions.record` gate —
  `crates/divider-client/src/lib.rs`. Tests: `record` not sent to a daemon without `history`.

## Phase 7: User Story 5 — TUI and agents (P2)

- [X] T037 [US5] TUI history mode (contracts/tui.md "Entering history search", "List",
  "Opening"): `/` in goto, `^B /`, query line with debounce/cancel, Tab kind filter, source/hit
  rows, bottom state/usage row, Enter (locate → copy-mode cursor via `nearest_row`; LINE_GONE →
  viewer), Ctrl+R resume — `crates/divider-cli/src/tui/history.rs`, `crates/divider-cli/src/tui/
  app.rs`, `crates/divider-cli/src/tui/keys.rs`, `crates/divider-cli/src/tui/view.rs`. Insta
  snapshots per contracts/tui.md "Tests".
- [X] T038 [US5] TUI viewer pane and recording controls (contracts/tui.md "Viewer pane",
  "Recording controls"): read-only pane with copy-mode keys, `r` resume, `F` forget prompt,
  `^B W` prompt, `· not recording` title, `!command` → `record: false`, hint bar additions —
  same files. Snapshots + fake-client assertions.
- [X] T039 [P] [US5] Agent manual section (contracts/cli.md "Agent manual") —
  `crates/divider-proto/src/skill.md`; test that `divider --skill` contains "divider search".

## Phase 8: User Story 6 — Several hosts, handover, relay (P3)

- [ ] T040 [US6] `MultiSearch` re-run after reconnect with the same lineage (dedupe by
  `(source, pos, part)`), `NoHistory` for older daemons, desktop host strip for not-connected
  pinned hosts — `crates/divider-client/src/history.rs`, `crates/divider-desktop/src/ui/
  history.rs`. Tests: fake host dropping mid-search and returning with the same lineage → one
  re-run, no duplicate hits; different lineage → error state.
  *Status: re-run and dedupe implemented (`search_host`); the fake-host tests are not written.*
- [X] T041 [US6] Handover (contracts/protocol.md "Handover", research R12): freeze flushes all
  journals and closes the indexer; `SessionState.history` encode/decode; `index.lock` released at
  step 7.4; resume reopens segments, recreates cursors at the active top, re-tries election;
  thaw reopens; `--check-handover` decodes the field — `crates/divider-core/src/handover.rs`,
  `crates/divider-core/src/history.rs`, `crates/divider-core/src/history/journal.rs`. Tests:
  in-process freeze/restore keeps `next_line` and appends to the same segment; thaw path.
- [X] T042 [US6] Relay: forward `history.locate`, `session.record`, `history.forget {session}` for
  relayed sessions (ids mapped; older owner → message), map `live_session` of relayed journals —
  `crates/divider-core/src/relay.rs`. Test: two in-process daemons on one history folder: each
  journals its own sessions, one indexes, a search through either finds both; locate through the
  relay.
  *Status: passes (2026-12-06; the test now prints 600 lines, research.md).*
- [X] T043 [US6] E2E handover flood (SC-002): extend the existing ignored local-host handover test
  — a session printing 1..200,000 while the handover runs; afterwards the journal holds every
  number exactly once in order — `crates/divider-cli/tests/local.rs` (or the 009 handover e2e
  file).
  *Status: passed once (debug, 8.7 s).*

## Phase 9: Polish & cross-cutting

- [X] T044 Benchmarks (ignored tests, numbers recorded in research.md "Implementation notes"):
  SC-003 `cat` 100 MB recorded vs `--no-record`; SC-001 query latency on a generated 1 GB store;
  SC-004 time from scroll-off to findable — `crates/divider-core/src/history/tests.rs`.
  *Status: run in release at 100 MiB. SC-003 is missed (+814 % over the bare emulator, recorded
  as a residual risk); the 1 GB store of SC-001 is a long run, deferred to the 020 gate.*
- [X] T045 [P] Docs: ADR-028 in `docs/decisions.md` (journal + index on the host, FTS5 trigram
  `detail=none`, redaction limits, fan-out over connected hosts only, handover rules).
- [X] T046 Measure: static musl `divider` size before/after; index factor for journal text on a
  generated 100 MB session log; record in research.md R5/R14; if the binary grows > 3 MB, record
  the cause.
- [X] T047 Run the automated part of `specs/019-history-search/quickstart.md`; fix gaps.
  *Status: the history tests of the four crates pass; the quickstart's test commands were fixed
  (no `divider-core --test daemon`, bench and flood filters). x86_64 musl and Windows builds were
  not rebuilt here (disk); `scripts/xwin.sh clippy` was clean before.*
- [X] T048 Verification: `cargo fmt --check`; clippy `-D warnings` for proto/core/client/cli and
  the desktop (host `--no-default-features`, `scripts/xwin.sh` for Windows); `cargo test` for the
  four crates; the ignored handover/bench tests once.
  *Status (2026-12-06): fmt and host clippy (incl. desktop `--no-default-features`) clean; the
  six-crate test run is green except sporadic timing tests outside history under full load
  (`lsp::env::tests::login_shell_and_timeout`, `session::tests::resume_after_a_resize_is_a_snapshot`,
  once each in 5+ runs, pass alone). xwin clippy not re-run after 2026-12-05.*
- [X] T049 Security review of the diff (reviewer agent, `security-review` skill): redaction
  coverage and logging of values, file modes/ACL and symlink checks, allow-list use for every
  transcript open, SQL built only with bound parameters (the trigram query is a bound MATCH
  string), resume argv validation, stream limits (line size, limit, budget); fix findings before
  merge.
  *Status: done 2026-12-05 (no high findings; resume ids starting with `-` refused). The
  2026-12-06 allocation-free redaction path changes no output (redaction tests pass); not
  re-reviewed.*

## Dependencies

- Phase 1 → Phase 2 → stories. **T002 blocks every core task** (no point building on a dependency
  that does not cross-compile). T003 blocks T027 only. T004 blocks T009's integration with 010
  (the module itself is independent), T019's `--all-hosts`, T025, T030.
- US1: T013 → T014; T015 → T016 → T017; T018 → T019, T020. US2 needs T017 (+ T010 for locate).
- US3 needs T016 (indexer) and T025 before T026–T029; T030 needs T017 and T023.
- US4 needs T014 (T031), T016 (T033), T020/T023 (T034).
- US5 needs T018, T021, T031. US6 needs T017 (T040), T014 + 009 handover (T041), T017 (T042).
- Polish last (T045 done with the docs).

## Parallel examples

- Phase 2: T005, T006, T007, T008, T009, T010, T011, T012 together (different files).
- After Phase 2: T013 (journal) alongside T018 (client) and T025/T026/T028 (transcripts).
- T022, T024, T035, T036, T039 are independent of the desktop tasks.

## Implementation strategy

MVP = Phases 1–4: recorded sessions searchable from the CLI and the desktop, hits open in context
(quickstart steps 1–2). Then US3 (transcripts, Resume), US4 (controls, disk), US5 (TUI, skill),
US6 (fan-out polish, handover, relay), polish.
