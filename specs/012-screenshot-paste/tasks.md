# Tasks: Screenshot Paste

**Input**: `specs/012-screenshot-paste/` — plan.md, spec.md, research.md, data-model.md,
contracts/, quickstart.md. **Tests**: required (constitution V: parsers, persistence,
concurrency, security; protocol encoding). Windows-only code: compile + clippy via
`scripts/xwin.sh`. Prerequisite: spec 009 merged (streams, capabilities, lineage, handover,
relay); spec 011's host links reuse the relay (T009 covers both).

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = different file, no dependency on an
unfinished task.

## Phase 1: Setup

- [X] T001 Dependencies: `divider-cli` gains `arboard` 3 (features `wayland-data-control`; confirm
  `Get::file_list` exists on Windows, macOS and Linux in the pinned version — if not, record in
  research.md "Decisions" that copied files need FILE arguments on that platform), `png` (version
  already in Cargo.lock), `sha2 = "0.10"`; `divider-desktop`'s `image` gains features `png`, `bmp`,
  `tiff`; run `cargo deny check licenses` — `crates/divider-cli/Cargo.toml`, `crates/divider-desktop/Cargo.toml`.

## Phase 2: Foundational (blocks every story)

- [X] T002 [P] Protocol types: `CAP_PASTE`, `STREAM_PASTE_PUT`, limits, `PasteParams`,
  `PasteResult`, `SessionPasteParams`/`SessionPasteResult`, method `session.paste`,
  `SessionInfo.last_input_ms` (serde default 0), client-side code `PASTE_UNSUPPORTED = 40`; tests:
  round trips, v1/009 `SessionInfo` JSON decodes with `last_input_ms = 0` — `crates/divider-proto/src/rpc.rs`.
- [X] T003 [P] Paste text: quoting (Unix/Windows rules) and per-agent table exactly as
  contracts/paste-text.md; tests for every example row plus bare/quoted boundaries —
  `crates/divider-core/src/paste/text.rs`.
- [X] T004 [P] Paste store paths: root from `paths::home_dir()`, `session_dir(lineage, id)`, name
  sanitiser, UTC timestamp formatting (days-to-civil, no date crate), image extension rule,
  folder creation 0700 (narrowing wider modes), safety check (`lstat`: directory, not symlink /
  reparse point, owner uid) → typed error; tests: sanitiser table (separators, `..`, unicode,
  leading dots, 300-byte names, empty), timestamp for known instants, Unix modes, symlinked root
  refused — `crates/divider-core/src/paste/store.rs`.
- [X] T005 Upload core: `Upload::begin(temp_dir, lineage, expected_size, sha, image_kind)` (counter
  name, `O_CREAT|O_EXCL|O_NOFOLLOW`, 0600), `write(chunk)` (beyond size → error; magic check at
  ≥ 12 bytes or at end), `commit(final_path)` (size + SHA-256 → rename), `Drop` removes the temp
  unless committed; tests: happy path, short, long, bad checksum, bad magic per kind, drop
  mid-way leaves no file, the same content committed twice in one second yields one file —
  `crates/divider-core/src/upload.rs` (depends on T004).
- [X] T006 Stream kind `paste.put`: production registration (009's `register_stream_kind`
  without the `testkit` gate, or a production registry entry), handler doing the refusal checks in
  contracts/protocol.md order, receive loop over `StreamIo`, result `StreamData` + END, ERROR
  messages; capability `paste` in `hello`; `PasteResult.text` from T003 with the session's current
  `status.agent`; log lines without contents (FR-024); in-process tests with raw stream frames
  (testkit): stored file + result, each refusal message, image over 20 MiB refused before credit,
  CANCEL and disconnect remove the temp, session exited mid-upload still commits —
  `crates/divider-core/src/paste/mod.rs`, `crates/divider-core/src/server.rs`.
- [X] T007 `session.paste` and last input: `Cmd::Paste {text, reply}` through the owner's input
  queue (`ghostty_vt::paste::encode`, no readiness/draft/blocked wait, ordered after a pending
  send's Enter), `EXITED`/`NO_SUCH_SESSION`/`INVALID_PARAMS`; `info.last_input_ms` set on owner
  Input frames (not terminal-reply-only input) and on paste; tests: paste during a send's 100 ms
  gap lands after the Enter, bracketed flag follows mode 2004, reply-only input leaves
  `last_input_ms` unchanged, `session.send` does not set it — `crates/divider-core/src/session.rs`,
  `crates/divider-core/src/server.rs`.
- [X] T008 Client API: `paste_upload` (hash, local limit, capability check → `PASTE_UNSUPPORTED`,
  64 KiB chunks with progress, read result, cancel on drop), `paste_text`, `sniff_mime`,
  `paste_limit`, reconnect rule (≤ 30 s, same lineage → one restart); tests against an in-process
  daemon: upload, refusal surfaced as `Error::Stream`, connection killed mid-upload → exactly one
  stored file and one paste after the restart, different lineage → original error —
  `crates/divider-client/src/paste.rs`, `crates/divider-client/src/lib.rs` (depends on T002, T006, T007).
- [X] T009 Relay: forward `session.paste` like `session.send` (mapped ids, 011 link-down rule);
  pipe `paste.put` streams (open far stream with mapped `session`, credit-coupled piping both
  ways, close codes passed through, far disconnect → near ERROR), refuse when the far connection
  lacks `paste`/`streams`; tests with two in-process daemons: paste into a relayed session stores
  under the far daemon's lineage folder, far daemon without the kind → refusal message, near
  CANCEL reaches the far side; the same paste through a spec 011 host link with its fake dialer
  (cross-host helper) — `crates/divider-core/src/relay.rs` (depends on T006, T007).

**Checkpoint**: a client can store a file on any host and paste its path into any session.

## Phase 3: US1 — Paste a screenshot into a remote agent (P1) 🎯 MVP

- [X] T010 [P] [US1] `terminal/paste.rs`: `ClipboardContent` classification (contracts/desktop.md
  table; not `ClipboardItem::text()`), image items (PNG/JPEG/WebP/GIF as is, BMP/TIFF → PNG via
  `image`, others refused with the message), file items (order kept, folders skipped with a
  message, `sniff_mime`), limit check messages; tests: classification table, BMP and TIFF fixtures
  convert to PNG, SVG refused, folder skipped — `crates/divider-desktop/src/terminal/paste.rs`.
- [X] T011 [P] [US1] Setting `image_paste_keys` (default true); test: an existing `desktop.json`
  without the field loads `true`, round trip keeps `false` — `crates/divider-desktop/src/settings.rs`.
- [X] T012 [US1] Paste job queue per pane: FIFO jobs, run on the tokio runtime (`remote::runtime()`)
  against the pane's host `Client`, per item `paste_upload` → `paste_text`, progress events,
  cancel handle, notifications ("Paste failed: …", "Pasted 2 of 3; … failed: …", "Not connected to
  <host>", older-Divider message); tests of the pure queue state machine (order, cancel stops and
  pastes nothing, partial failure text, 300 ms progress threshold) —
  `crates/divider-desktop/src/terminal/paste.rs`, `crates/divider-desktop/src/terminal/state.rs`.
- [X] T013 [US1] Routing: `paste()` uses the classification (Text → `paste_text` as today;
  Image/Files → job; Nothing → no-op), right-click routes unchanged; Ctrl+V/Alt+V (Ctrl+V only on
  macOS) checked in the key handler before the encoder when `image_paste_keys` is on; tests
  (SC-002): with Text/Nothing/setting off the encoder receives the same input as before for
  Ctrl+V and Alt+V; with Image/Files a job is queued and the key is not encoded —
  `crates/divider-desktop/src/terminal/state.rs`, `crates/divider-desktop/src/terminal/element.rs`.
- [X] T014 [US1] Pane header progress text and cancel icon button (accessible label "Cancel
  paste"); Esc cancels and is consumed only while the progress is shown — `crates/divider-desktop/src/ui/pane.rs`,
  `crates/divider-desktop/src/terminal/element.rs`.
- [X] T015 [P] [US1] Command palette entry toggling `image_paste_keys`, worded by state, saved at
  once — `crates/divider-desktop/src/ui/palette_view.rs`.

**Checkpoint**: quickstart §2 rows 1–8, 11–14 pass.

## Phase 4: US2 — Drop files onto a pane (P2)

- [X] T016 [US2] `on_drop::<ExternalPaths>` on the terminal element → file items (T010) → job
  (T012); drag-over state: inner ring + overlay label "Paste N files into <name> on <host>"
  (overlay glass 97 %); headless test: a drop of two files and a folder queues two items in order
  and one notification — `crates/divider-desktop/src/terminal/element.rs`, `crates/divider-desktop/src/ui/pane.rs`.

**Checkpoint**: quickstart §2 rows 9–10 pass.

## Phase 5: US3 — `divider paste` and the TUI hint (P2)

- [X] T017 [US3] `divider paste [--host HOST] [--to SESSION] [FILE]...` per contracts/cli.md:
  inputs (files; else arboard file list; else image → PNG via `png`), limits before connecting,
  host rule (spec 004), target (`--to` or max `last_input_ms`), capability check, upload + paste
  per item, stderr progress after 1 s, Ctrl+C → cancel + exit 130, human/JSON output, exit codes,
  help text with the retention and privacy note; unit tests: target selection (ties, zero values,
  exited sessions skipped), folder argument → exit 2, clipboard classification on a fake source —
  `crates/divider-cli/src/paste.rs`, `crates/divider-cli/src/main.rs`.
- [X] T018 [P] [US3] TUI paste hint: path recogniser (Windows drive, UNC, POSIX; quotes; mixed text
  → none), existence check per contracts/tui.md rows, 10 s hint in the hint bar, dismissed by a key;
  paste still forwarded unchanged; tests + insta snapshots of both hint rows —
  `crates/divider-cli/src/tui/app.rs`.
- [X] T019 [US3] e2e over the throwaway sshd: sessions `cat -v` and a fake agent reporting
  `agent: omp`; `divider paste --host <sshd> --to … shot.png notes.txt` → two files with names per
  contracts/storage.md, modes 0600/0700, nothing under the session cwd (SC-005), the screen shows
  each path once (`@` for omp), JSON output when piped, `last_input_ms` set; `--to` unknown → exit 3;
  no session with input → exit 7 — `crates/divider-cli/tests/e2e.rs`.

**Checkpoint**: quickstart §3 passes.

## Phase 6: US4 — Private, temporary, out of the repository; survives updates (P2)

- [X] T020 [US4] Store housekeeping: `sweep(now, live_ids)` (age 24 h, `.part` 1 h, own-lineage
  markers and 1 h folder deletion, unknown own-lineage folders get a marker, other-lineage empty
  folders ≥ 24 h), `mark_ended(id)`, `purge_own_temps()`, cap: reservation of in-progress sizes,
  eviction oldest-first across lineages, refusal when it cannot fit; missing files ignored; tests
  with injected clock and `File::set_modified`: every rule and boundary (SC-004), two stores
  sweeping the same root concurrently, cap never exceeded after an upload —
  `crates/divider-core/src/paste/store.rs` (depends on T004).
- [X] T021 [US4] Wire housekeeping: sweep at start and at handover resume (with
  `purge_own_temps`), every 10 minutes, cap check in the `paste.put` handler before credit,
  `mark_ended` when a program's exit is seen or a session is removed (first of both); test: an
  exited session's folder disappears 1 h after exit with the fake clock —
  `crates/divider-core/src/server.rs`, `crates/divider-core/src/session.rs`, `crates/divider-core/src/paste/mod.rs`.
- [X] T022 [US4] Handover e2e (SC-007): paste a file with build 1, hand over to build 2: file and
  path unchanged, `last_input_ms` kept, ending the session afterwards removes the folder on
  schedule (fake clock via the daemon's test hook); a 30 MiB upload interrupted by the handover
  ends with exactly one file and one paste and no `.part` left — `crates/divider-cli/tests/e2e.rs`
  (handover module from spec 009).

**Checkpoint**: quickstart §4–§5 pass.

## Phase 7: Polish & verification

- [X] T023 [P] Ignored long test: 100 MiB upload while another session echoes keys; echo within
  2× of its median (SC-003); 1 MiB upload under 500 ms through the local sshd in optimised builds
  (SC-001 test part) — `crates/divider-cli/tests/e2e.rs`.
- [X] T024 `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, tests of the touched
  crates (quickstart §1), `scripts/xwin.sh clippy` for Windows.
- [X] T025 Artifacts for the owner, refreshed in place as 010/011 did: `artifacts/002` (`divider`
  for Linux x86_64/aarch64 musl, macOS x86_64/aarch64, Windows x64 and arm64 with ConPTY,
  `divider-hosts`, `SHA256SUMS`) and `artifacts/001` (`divider-desktop.exe`, ConPTY,
  `divider-hosts`); hand quickstart §2–§6 to the owner.

## Dependencies & order

- Phase 1 → Phase 2. In Phase 2: T002, T003, T004 in parallel; T005 after T004; T006 after T002,
  T003, T005; T007 after T002; T008 after T006, T007; T009 after T006, T007.
- US1 (Phase 3) after Phase 2; US2 needs T010 and T012; US3 needs Phase 2 only (T018 needs
  nothing but spec 005); US4's T020 needs T004 only, T021 needs T006 and T020, T022 needs T008 and
  T021.
- Polish after the stories it measures.

## Parallel examples

- Phase 2 start: T002 (proto), T003 (text), T004 (store paths).
- After Phase 2: T010 + T011 + T015 (desktop, different files), T017 + T018 (CLI, TUI), T020 (store).

## MVP

Phases 1–3: the desktop pastes screenshots into agents on any host (US1). US2–US4 follow in any
order; US4's housekeeping must land before the feature is handed to the owner for daily use.
