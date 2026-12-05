# Tasks: Remote Files

**Input**: `specs/015-remote-files/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required (constitution V: parsers, persistence/data loss, concurrency,
security, protocol encoding). Windows-only code: compile + clippy via `scripts/xwin.sh`.
Prerequisites: spec 009 merged (streams, capabilities, handover); spec 012 merged or not (T005
handles both); spec 011's `Client::capabilities()` if merged (else read `HelloResult.capabilities`).

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = different file, no dependency on an
unfinished task.

## Phase 1: Setup

- [x] T001 Dependencies: `divider-core` gains `ignore = "0.4"`, `notify = "8"` (default features;
  versions already in Cargo.lock), `tar = "0.4"`, `grep-searcher`, `grep-regex`, `grep-matcher`
  (0.1), `nucleo-matcher = "0.3"`, `windows-sys` feature `Win32_Storage_FileSystem`;
  `divider-client` gains `tar = "0.4"`; vendored `gpui-pre-windows` gains the `windows` features of
  contracts/drag-out-windows.md (only those not yet enabled); run `cargo deny check licenses`
  (allow MPL-2.0 for `nucleo-matcher` if a deny config exists; record the outcome in research.md
  R19) — `crates/divider-core/Cargo.toml`, `crates/divider-client/Cargo.toml`, `vendor/gpui-pre-windows/Cargo.toml`.

## Phase 2: Foundational (blocks every story)

- [x] T002 [P] Protocol: `fs.rs` with every type of data-model.md "Protocol" (serde defaults,
  `lossy`/`mode` skip rules, `if_match` absent = null), constants and kind names; `rpc.rs`:
  `capability::FILES`, method names `fs.*`, notification `fs.changed`, codes 70–79 (`FILES_UNSUPPORTED`, `FS_*`),
  `RpcError.data: Option<Value>` (`#[serde(default, skip_serializing_if = "Option::is_none")]`,
  `RpcError::with_data`); tests: round trips of every type, an error without `data` encodes exactly
  as before (v1 bytes), a v1 `RpcError` JSON decodes, `WriteParams` with `keep_both` + tag is
  representable (validated in core) — `crates/divider-proto/src/fs.rs`, `crates/divider-proto/src/rpc.rs`, `crates/divider-proto/src/lib.rs`.
- [x] T003 [P] Paths and names: `~` expansion, absolute check (Unix, Windows drive/UNC), `.`/`..`
  refusal, name rules per platform (table in contracts/protocol.md), lossy detection, identity
  helper, home/root/ancestor-of-home delete guard; tests: tables for both platforms (Windows rules
  tested on every OS through a `Platform` parameter), long names, reserved names with extensions
  and case variants, trailing dot/space, UNC roots — `crates/divider-core/src/fs/path.rs`.
- [x] T004 [P] Platform operations: file identity (Unix `dev`/`ino`; Windows
  `GetFileInformationByHandle`), no-replace rename (`renameat2(RENAME_NOREPLACE)` with `link`+
  `unlink` fallback on `EINVAL`, macOS `renamex_np(RENAME_EXCL)`, Windows `MoveFileExW` without
  replace), replace (`rename`; Windows `ReplaceFileW`, falling back to `MoveFileExW` with replace when
  the target vanished), file and folder fsync, free space (`statvfs` / `GetDiskFreeSpaceExW`),
  `io::Error` → code mapping (sharing violation / `ETXTBSY` → `BUSY`, `ENOSPC` → `NO_SPACE`,
  `EXDEV` → `IO_ERROR` "on another file system"); tests (Unix): no-replace race (two threads, one
  wins), replace keeps the destination inode semantics, identity equality across a hard link,
  mapping table — `crates/divider-core/src/fs/platform.rs`.
- [x] T005 Upload core: if 012's `upload.rs` exists, extend it; otherwise create it with 012's
  documented interface (`Upload::begin/write/commit`, Drop removes the temp) — then add: temp
  location choice (resumable part in `upload_dir` when same device, else beside the target),
  `resume(part)` re-hashing existing bytes, commit modes `Replace(Option<etag>) | Create | KeepBoth`
  with condition re-check (via T006), mode handling (keep target's / new file's), symlink target
  resolution, hard-link in-place rewrite, keep-part-on-disconnect rule; move `paste.put`'s handler
  onto it without changing its wire behaviour; tests: 012's upload tests unchanged, each commit mode,
  keep-both naming (`a (1).txt`, `a (2).txt`, folders `x (1)`), symlink kept and target replaced,
  hard link survives, mode preserved, resume from a part, drop semantics per failure kind —
  `crates/divider-core/src/upload.rs`, `crates/divider-core/src/paste/mod.rs` (depends on T003, T004).
- [x] T006 [P] Version tags: make (stat + SHA-256 prefix for ≤ 16 MiB, racy flag) and match (fast
  path, hash path, no-hash tags); tests with `File::set_modified`: same size + same second rewrite
  detected (SC-008), identical content via rename matches, racy tag forces hashing, big-file tag
  matches on stat only — `crates/divider-core/src/fs/etag.rs`.
- [x] T007 Service wiring: `FsService` in `Server` (home, upload dir creation 0700 with 012's
  safety checks), capability `files` announced with `streams`, RPC dispatch for `fs.*` (methods
  filled by later tasks; unknown → `METHOD_NOT_FOUND` until then), `ConnFiles` per connection
  released on disconnect, `fs.changed` sender (Control priority; never on protocol-1 connections),
  kinds registered in production, error logging without contents (FR-035) —
  `crates/divider-core/src/fs/mod.rs`, `crates/divider-core/src/server.rs` (depends on T002).
- [x] T008 Client base: `has_files`, typed RPC calls of contracts/client-api.md (methods only),
  `FILES_UNSUPPORTED` without sending, parsing of fs stream close messages into `Error::Rpc`
  (fallback `IO_ERROR` text), JSON-lines splitter shared by the stream helpers; tests against an
  in-process daemon: unsupported daemon (capability absent) fails locally, error object parsing —
  `crates/divider-client/src/files.rs`, `crates/divider-client/src/lib.rs` (depends on T002, T007).

## Phase 3: User Story 1 — Browse what agents produced (P1) 🎯 MVP

- [x] T009 [US1] Listing: two-pass `ignored` (research R3), `.git` ignored, links to folders listed,
  sort and paging, `fs.list` and `fs.stat`; tests on a fixture repository: nested `.gitignore`,
  negation (`!keep.log`), `.git/info/exclude`, a global excludes file via `core.excludesFile` in a
  temp `HOME`, `.ignore`, dotfiles not ignored, ignored folder's children ignored, outside a repo
  nothing ignored, 12,000-entry folder paged in three pages, broken link, lossy name (Unix bytes) —
  `crates/divider-core/src/fs/list.rs` (depends on T003, T007).
- [x] T010 [US1] Watching: `WatchHub` (lazy watcher, ref counts, 4,096 cap, refused reasons), event
  → watched-path mapping, 100 ms per-connection batching, 2/s per-path limit, 1,000-path overflow →
  rescan, `need_rescan`/errors → rescan for all, release on disconnect; tests with an injected event
  source (no OS timing): mapping, batching, rate limit, overflow, ref counting across two
  connections, file watch via its parent survives replace-by-rename (three successive atomic saves
  each reported); one real inotify test (create/delete in a temp dir within 1 s) —
  `crates/divider-core/src/fs/watch.rs` (depends on T007).
- [x] T011 [US1] `fs.read` kind, file part: refusals in contracts/streams.md order, header line,
  ≤ 16 MiB snapshot with stat before/after and one retry, streamed large files with the final
  re-stat, `offset` + `if_match` resume, binary sniff; in-process tests over real streams: small
  file content and tag, `CONFLICT` on changed tag, resume from an offset, a file appended during a
  large read → ERROR `CONFLICT`, folder without `archive` → `WRONG_KIND` —
  `crates/divider-core/src/fs/transfer.rs` (depends on T006, T007).
- [x] T012 [US1] Client: `read_file`, `fs_changes()` broadcast, watch-set memory and re-send after
  reconnect followed by one synthetic rescan; tests: reconnect re-sends watches and emits rescan —
  `crates/divider-client/src/files.rs` (depends on T008, T010, T011).
- [x] T013 [P] [US1] Explorer model (pure, no GPUI): root resolution (project → cwd → home;
  following vs pinned), `DirState` updates from listings, Tree item building with placeholders
  ("Loading…", "(empty)", "Show N more", errors), selection re-application, changed paths → folders
  to re-list, rescan/reconnect → all expanded; unit tests for each — `crates/divider-desktop/src/files/explorer.rs` (model part).
- [x] T014 [US1] Explorer card view (built as a plain card next to the sidebar, not a Left dock panel: research implementation decision 8) in `Workspace` (visibility, width, Ctrl+Shift+E,
  palette Show/Hide files), header switch, root line (following/pinned, Open folder… overlay with
  recent roots), gpui-kit `Tree` rows (icons, ignored in the recency floor colour, tooltips and
  accessible names), expand/collapse → list/watch/unwatch, Refresh/F5, disconnected and
  older-daemon states; settings fields with serde defaults; verify every gpui-kit API used in the
  vendored sources first — `crates/divider-desktop/src/files/explorer.rs`, `crates/divider-desktop/src/files/mod.rs`, `crates/divider-desktop/src/ui/workspace.rs`, `crates/divider-desktop/src/settings.rs` (depends on T012, T013).
- [x] T015 [US1] File card: dock panel (title-bar tab, header phrases), view choice (text ≤ 4 MiB
  and ≤ 50,000 lines via `read_file(path, 4 MiB)`, lossy note, binary, too large with "Download to…" wired in T022), read-only
  code input with line numbers and find, scroll to line, watch + reload keeping the line, deleted
  state, reuse rule and "Open to the side"; unit tests for view choice and reuse —
  `crates/divider-desktop/src/files/file_card.rs`, `crates/divider-desktop/src/ui/workspace.rs` (depends on T012, T014).

## Phase 4: User Story 2 — Jump to any file by name (P1)

- [x] T016 [US2] Path index: parallel walk (filters as R7), arena storage, 300,000 cap, `Building`
  snapshots, background refresh after 10 s, patches from watched changes, LRU of 4 and 10-minute idle
  drop (injected clock), `fs.find` with `nucleo-matcher` (fzf syntax, smart case, path config),
  ordering and char positions; tests: fixture ranking (`main` prefers `src/main.rs` over
  `docs/domain.md`), ignored files never indexed, cap flag, refresh picks up a new file, patch from a
  watched folder, eviction — `crates/divider-core/src/fs/index.rs` (depends on T007, T010).
- [x] T017 [US2] Quick open overlay: gpui-kit `Command` (palette metrics), keys (`QUICK_OPEN`
  global, `ctrl-p` in explorer/file-card/empty-state contexts only), palette "Go to file…", request
  sequencing, 250 ms repeat while indexing, recent files on empty query, weight-only emphasis, `:N`,
  Enter / Ctrl+Enter; `keys.rs` constants and collision tests (no `ctrl-k`, `ctrl-p` never in the
  terminal context); unit tests for `:N` parsing and sequence dropping —
  `crates/divider-desktop/src/files/quick_open.rs`, `crates/divider-desktop/src/keys.rs` (depends on T014, T016).

## Phase 5: User Story 3 — Move files between the PC and the host (P1)

- [x] T018 [US3] `fs.write` kind, file part: params validation, refusal order (contracts/streams.md),
  free-space reserve, `{offset}` first line with resume from `upload_dir/<upload_id>.part`, receive
  loop, END checks, commit via T005, result line, cleanup rules (CANCEL removes, disconnect keeps a
  resumable part, commit-time conflict keeps it); in-process tests: create/replace/tag/`*`/null,
  `EXISTS` and `CONFLICT` at open and at commit, keep-both, resume after a dropped connection (offset
  > 0, identical hash), CANCEL removes the part, checksum mismatch, more data than declared,
  `NO_SPACE` with an injected free-space function, a second open with the same `upload_id` while
  the first runs → `BUSY` — `crates/divider-core/src/fs/transfer.rs` (depends on T005, T006, T007).
- [x] T019 [US3] Archives: `fs.read` folder part (pre-walk header, tar of contents with empty folders
  and symlinks, unreadable entry → ERROR) and `fs.write` folder part (extraction into a temporary
  folder with the entry rules, links skipped and counted, end-marker check, no-replace rename /
  keep-both, cleanup); tests: round trip with nested and empty folders, a crafted archive with
  `../x`, `/abs`, `C:\x` (Windows rules), a symlink and a hard link (skipped, counted, nothing
  written outside), truncated archive → error and no folder left — `crates/divider-core/src/fs/transfer.rs` (depends on T011, T018).
- [x] T020 [P] [US3] Sweeps: `upload_dir` parts and `.dir` temporaries older than 24 h removed at
  start, after `--resume` and hourly; tests with `set_modified` — `crates/divider-core/src/fs/transfer.rs` (sweep fn), `crates/divider-core/src/server.rs` (timer) (depends on T007).
- [x] T021 [US3] Client transfers: `upload` (hash first, `upload_id`, conflict → params, folder tar
  builder, progress), `download` (local name sanitising, `.divider-part` temporaries, Windows hidden
  attribute, folder extraction with `safe_entry_path`, conflicts), reconnect rule (≤ 30 s, any
  lineage, ≤ 3 resumes, restart once on `CONFLICT`); tests: upload resume after killing the
  connection at 30 %, download resume and restart on change, `local_name` table, `safe_entry_path`
  table, folder round trip — `crates/divider-client/src/files.rs` (depends on T012, T018, T019).
- [x] T022 [US3] Desktop transfers: `TransferList` (one per host and direction, queued, waiting,
  failed with Retry/Dismiss, finished removal after 60 s), explorer footer view, conflict dialog
  (Replace hidden for folders, apply to all), drop-in on rows/root with overlay label (ignoring
  `%TEMP%\Divider\drag\` paths), Upload files…/folder… pickers, Download to… (picker, local
  conflicts, completion notification with Show in folder), file card's "Download to…"; unit tests
  for queue, conflict decisions and drop target resolution — `crates/divider-desktop/src/files/transfers.rs`, `crates/divider-desktop/src/files/explorer.rs` (depends on T014, T021).
- [x] T023 [US3] CLI `divider files ls|get|put` (contracts/cli.md): host resolution (spec 004),
  relative remote paths → home, progress line, Ctrl+C cancel (exit 130), `--force`, JSON output,
  exit codes; e2e through the throwaway sshd (quickstart §1 scenario): ls with ignored marks, put of
  a 64 MiB file killed at ~30 % and resumed by re-running, folder round trip (empty folder, link
  skipped), existing folder refused, handover during a 30 MiB upload completes once —
  `crates/divider-cli/src/files.rs`, `crates/divider-cli/src/main.rs`, `crates/divider-cli/tests/e2e.rs` (depends on T021).

## Phase 6: User Story 4 — Search the project's contents (P2)

- [x] T024 [US4] `fs.search` kind: refusals (invalid regex message, globs, BUSY limits), parallel
  walk with ignore rules/`include`/`ignored`, grep-searcher per file (binary quit, BOM decoding),
  JSON lines with caps (100 per file, 10,000 total, 500-byte text window on UTF-8 boundaries,
  byte ranges), summary line, cancellation between files and every 1,000 lines; in-process tests:
  literal, regex, case modes, word, include globs, ignored toggle, binary skipped, caps and
  `truncated`, CANCEL stops (no more data after the cancel is processed), third search → `BUSY` —
  `crates/divider-core/src/fs/search.rs` (depends on T007, T016 for shared walker config).
- [x] T025 [US4] Client `search` (`SearchStream`, drop = CANCEL, re-run once after reconnect) and
  the desktop search panel (inputs, toggles with accessible labels, include field, ignored checkbox,
  300 ms debounce / Enter, cancel on edit/Esc, summary, virtualized grouped results, open at line);
  tests: debounce and cancel-on-edit, results grouping — `crates/divider-client/src/files.rs`, `crates/divider-desktop/src/files/search.rs` (depends on T015, T024).

## Phase 7: User Story 5 — Drag files out to Windows Explorer (P2)

- [x] T026 [US5] Vendored patch 3: `can_start_external_drag`, `start_external_drag` posting
  `WM_DIVIDER_DRAG_OUT`, window-procedure handler with `SHDoDragDrop` and `FileDropEvent::Ended`,
  `drag_source.rs` data object (`CF_HDROP`, preferred drop effect, shell private formats via
  `SetData`, free-threaded marshaler, `IDataObjectAsyncCapability`, marker wait rules) with debug
  logging of the path taken (async/sync, thread); `vendor/README.md` lists patch 3; unit-test the
  marker wait function; `scripts/xwin.sh clippy -p divider-desktop` —
  `vendor/gpui-pre-windows/src/drag_source.rs`, `vendor/gpui-pre-windows/src/window.rs`, `vendor/gpui-pre-windows/src/platform.rs`, `vendor/README.md` (depends on T001).
- [x] T027 [US5] Desktop drag-out: row `on_drag` + `external_drag_payload`, 256 MiB limit (file size;
  archive header for folders), temp folder + `.pending`/`.failed` markers, internal download (not in
  the Transfers list, failures notified), cancel when the drag ends on a tree row, `.late` marker
  notification (instead of `WM_DIVIDER_DRAG_LATE`, research implementation decision 11),
  24 h sweep, non-Windows "complete only" rule; unit tests for limit, markers and sweep
  — `crates/divider-desktop/src/files/drag_out.rs`, `crates/divider-desktop/src/files/explorer.rs` (depends on T021, T026).
- [ ] T028 [US5] **Owner check, deferred to the 016 gate** (research implementation decision 7; the code ships compile- and clippy-verified). Owner artifact for the drag-out spike: Windows desktop build into
  `artifacts/015/` with debug logging on; hand quickstart §2 rows 14–17 to the owner (via the
  integrator) — `artifacts/015/` (depends on T027).
- [ ] T029 [US5] **Owner check, deferred to the 016 gate** (needs T028's result). Record the spike result: which path Explorer took (async vs sync), repaint during
  the modal loop, self-drop behaviour; update research.md R13 "Unverified", contracts/drag-out-
  windows.md and quickstart §2 row 15 to the confirmed behaviour; remove the debug logging —
  `specs/015-remote-files/research.md`, `specs/015-remote-files/contracts/drag-out-windows.md`, `specs/015-remote-files/quickstart.md`, `vendor/gpui-pre-windows/src/drag_source.rs` (depends on T028).
- [ ] T030 [US5] **Owner check, deferred to the 016 gate** (needs T029). Spike gate: if the spike shows GPUI does not repaint or Explorer never takes the
  async path, keep only the synchronous rule (no extra code) and say so in the drag-out notification
  text; if drops fail entirely, stop US5 and report to the integrator with the log (round 9 #6 needs
  an owner decision then) — (decision task, no file unless text changes) (depends on T029).

## Phase 8: User Story 6 — Manage files (P2)

- [x] T031 [US6] Operations: `fs.create`, `fs.rename` (identity-based "same file" for case-only
  renames), `fs.move` (into-itself check, `EXDEV` message), `fs.delete` (recursive, links not
  followed, guard, partial `data`); tests: each error, case-only rename on a case-insensitive
  directory when available (skip otherwise; Windows via xwin build only), move into descendant,
  delete stops at a permission error with `deleted` count, home/root refusal —
  `crates/divider-core/src/fs/ops.rs` (depends on T003, T004, T007).
- [x] T032 [US6] Desktop actions: context menu (contracts/desktop.md table), name dialog with inline
  errors, rename with stem selected, delete confirmation wording, move by drag inside the tree with
  confirmation, Copy path / relative path, Find in folder, keyboard (F2, Delete, Shift+F10/Menu);
  unit tests: menu items per kind, stem selection range, drop-target rules (own parent/itself =
  nothing) — `crates/divider-desktop/src/files/explorer.rs`, `crates/divider-desktop/src/files/mod.rs` (depends on T014, T031).

## Phase 9: User Story 7 — Saving never overwrites an unseen change (P2)

- [x] T033 [US7] Client `write_file` (conditional, not resumable, retried once after reconnect) and
  conflict tests end to end: read → external same-size same-second rewrite → save with the old tag
  → `CONFLICT` with the current tag; save with the current tag → replaced, mode unchanged; concurrent
  reader loop never observes a mixed file during 1,000 saves; create-only save when the file
  appeared → `EXISTS`; e2e variant over sshd — `crates/divider-client/src/files.rs`, `crates/divider-cli/tests/e2e.rs` (depends on T018).

## Phase 10: User Story 8 — Files from the TUI (P3)

- [x] T034 [US8] TUI finder: prefix `f` key map entry and help line, hint rows (Normal/Prefix),
  picker overlay (root from the active space, `fs.find` per keystroke, repeat while indexing, bold
  matches, older-daemon message), Enter → `session.create` with the platform editor command in a new
  tab; insta snapshots (indexing, results, older daemon, narrow hint bar) and editor-command unit
  test — `crates/divider-cli/src/tui/finder.rs`, `crates/divider-cli/src/tui/keys.rs`, `crates/divider-cli/src/tui/view.rs` (depends on T012, T016).

## Phase 11: Polish & verification

- [x] T035 [P] Handover e2e: explorer-like client with watches and a running upload and search;
  second build connects (handover); assert watches re-sent and a file created afterwards is
  notified, upload resumed (offset > 0), search re-run once — `crates/divider-cli/tests/e2e.rs` (depends on T012, T021, T025).
- [x] T036 [P] Windows host coverage: `cfg(windows)` paths of T003/T004/T009/T031 build and pass
  clippy under `scripts/xwin.sh clippy`; Windows rule tables run on every OS (T003); quickstart §4
  handed to the owner (owner part: with the 016 gate) — (no new file).
- [x] T037 [P] Relay/link boundary: tests that the 009 instances relay and 011 host links do not
  forward `fs.*` (method → `METHOD_NOT_FOUND`/local handling as specified) and that protocol-1
  connections never receive `fs.changed` — `crates/divider-core/src/relay.rs` tests (depends on T007).
  Done as: `no_files_without_the_capability` (`crates/divider-cli/tests/v2/files.rs`) pins the
  gating; relays and host links cannot forward `fs.*` by construction (research implementation
  decision 5).
- [x] T038 [P] Docs: `vendor/README.md` patch 3 section (what, why, refresh steps); AGENTS.md
  pointer update is left to the integrator; check ADR-026 text against the final contracts —
  `vendor/README.md`, `docs/decisions.md`.
- [x] T039 [P] Logging review: no file contents, search queries or match text in daemon logs
  (grep the log of the e2e run in a test) — `crates/divider-cli/tests/e2e.rs`.
- [x] T040 [P] **Done at the 016 gate** (2026-12-05). Binary size: record the musl `divider` size before/after (aarch64, x86_64) in
  research.md R19 — `specs/015-remote-files/research.md`. Done as: 013 release → `0.0.1-preview.207`,
  aarch64 11.4 → 20.4 MB, x86_64 13.2 → 22.2 MB (014–016 together; R19).
- [x] T041 **Ran at the 016 gate** (2026-12-05). Ignored long tests: 1 GiB upload and download through the local sshd vs `scp` throughput
  and keystroke echo ≤ 2× (SC-005); 50 uploads/downloads with the connection killed at a random
  point, each resumed and byte-identical, re-sent bytes ≤ 2 MiB (SC-006); 100 fault-injected
  transfers and saves (cancel, kill, checksum error, disk full via a small tmpfs or injected
  free-space function) never leaving partial/mixed content under a final name (SC-007);
  100,000-file fixture: daemon-side `fs.list` of 1,000 entries ≤ 100 ms (SC-001 budget minus two
  100 ms round trips), cold index first results ≤ 2 s, warm query ≤ 100 ms, first search results
  ≤ 1 s, cancel ≤ 200 ms (SC-003, SC-004); daemon RSS growth < 60 MB and return within 15 min with
  an injected clock for idle drop (SC-010); record numbers in research.md R7/R20 —
  `crates/divider-cli/tests/e2e.rs`, `specs/015-remote-files/research.md`.
  Done as: `big_transfers_keep_up_with_scp` (e2e.rs, `DIVIDER_BIG_MIB`, run at 512/256 MiB for
  disk), `fifty_cut_transfers_resume_byte_identical`, `hundred_faulty_writes_never_show_partial_content`,
  `hundred_thousand_files_budgets`, `hundred_thousand_files_memory` (v2/files.rs, in-process
  daemon); numbers in research.md R7/R20. All met except SC-005's 80 % throughput (25 % upload,
  46 % download in a release build) → T044.
- [x] T042 `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, tests of the touched
  crates (quickstart §1), `scripts/xwin.sh clippy` — (no file).
- [x] T043 **Done at the 016 gate** (2026-12-05). Artifacts for the owner: Windows desktop and CLI (`scripts/xwin.sh build --release -p
  divider-desktop -p divider-cli`), Linux musl `divider` (aarch64, x86_64) into `artifacts/015/`;
  hand quickstart §2–§5 to the owner — `artifacts/015/`. Done as: the `0.0.1-preview.207` release
  (`artifacts/feed`), with `artifacts/001` (desktop) and `artifacts/002` (all hosts) refreshed from
  it; no separate `artifacts/015` (same binaries; research implementation decision 13).
- [x] T044 SC-005 throughput: profile a large upload and download through ssh (client link → ssh
  stdin → host proxy → daemon and back), find the per-chunk wait, reach ≥ 80 % of `scp`; rerun
  `big_transfers_keep_up_with_scp` at 1 GiB in a release build — research.md R20.
  Done as: no per-chunk wait on the path; software SHA-256 on aarch64, a whole-file flush at the
  end and a 256 KiB window (research implementation decision 14). 1 GiB release: upload 80–81 %,
  download 88–89 % of scp on disk; 88–89 % / 101–102 % with both ends on tmpfs; echo within 2×.

## Dependencies & order

- Phase 1 → Phase 2. In Phase 2: T002, T003, T004, T006 in parallel; T005 after T003, T004 (and T006
  for condition checks); T007 after T002; T008 after T007.
- US1 (Phase 3): T009, T010, T011 after T007 (parallel, different files except T011 shares
  `transfer.rs` with later tasks); T012 after T010, T011; T013 any time (pure); T014 after T012,
  T013; T015 after T014.
- US2: T016 after T010; T017 after T014, T016.
- US3: T018 after T005, T006; T019 after T011, T018; T020 any time after T007; T021 after T018,
  T019; T022 after T014, T021; T023 after T021.
- US4: T024 after T016 (walker config); T025 after T015, T024.
- US5: T026 after T001 (independent of the daemon work); T027 after T021, T026; T028 → T029 → T030
  sequential (owner in the loop: start T026–T028 early so the spike result is back before Phase 11).
- US6: T031 after Phase 2; T032 after T014, T031.
- US7: T033 after T018.
- US8: T034 after T012, T016.
- Polish after the stories it measures; T042, T043 last.

## Parallel examples

- Phase 2 start: T002 (proto), T003 (paths), T004 (platform), T006 (etag).
- After Phase 2: T009 + T010 + T013 + T031 + T026 (different files).
- After T021: T022 (desktop) + T023 (CLI) + T027 (drag-out).

## MVP

Phases 1–4 (browse + quick open) give the owner the explorer, read-only files and Ctrl+P on every
host. US3 (transfers, with the CLI e2e) follows immediately; US4–US8 in any order, but T026–T028
should start early because the drag-out spike needs the owner.
