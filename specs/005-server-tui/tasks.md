# Tasks: Divider TUI (server and over SSH)

**Status (2026-11-30)**: T001–T030 implemented; verification and artifacts per the final report. Checkboxes are left as the plan.

**Input**: `specs/005-server-tui/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required (constitution V: persistence, parsers, input encoding, UI by
`insta` snapshots).

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = no dependency on an unfinished task
and a different file.

## Phase 1: Setup

- [ ] T001 Dependencies in `crates/divider-cli/Cargo.toml`: `ratatui 0.30` (default features off,
  `crossterm`), `toml 1` (as `divider-core`), `unicode-width 0.2`, `ghostty-vt =0.9.0` moved from
  Unix dev-dependencies to dependencies (all targets); dev: `insta`. Module skeleton
  `crates/divider-cli/src/tui/{mod,app,layout,pane,keys,view,theme,config}.rs` registered in
  `main.rs` (research R1, R16).

## Phase 2: Foundational (blocks every story)

- [ ] T002 [P] Protocol in `crates/divider-proto/src/rpc.rs` (contracts/layout-rpc.md):
  `layout.get`/`layout.set` method names, `LayoutKey`/`LayoutParams`/`LayoutResult`;
  `SessionInfo.project` (data-model.md SessionInfo.project; `serde(default)`, skipped when empty);
  round-trip test and an older `SessionInfo` without the field.
- [ ] T003 [P] Daemon layout store `crates/divider-core/src/layout.rs` + `Paths::state` in
  `paths.rs`: key validation (data-model.md Layout blob.key), size limit (data-model.md Layout
  blob.layout), atomic 0600 write, corrupt file → `null` (logged); dispatch in `server.rs`; tests
  (validation, round trip, survives a new `Daemon` on the same root).
- [ ] T004 [P] Project detection in `crates/divider-core/src/session.rs` (research R6): nearest
  `.git` ancestor of the start directory, else the directory; set in `SessionInfo.project` at
  spawn; tests with a temp tree (plain dir, repo, worktree `.git` file, nested repo, `$HOME`).
- [ ] T005 `divider-client` `get_layout`/`set_layout` in `crates/divider-client/src/lib.rs`
  (contracts/layout-rpc.md Client API).

**Checkpoint**: protocol additions, store, project and client compile and are tested.

## Phase 3: User Story 1 — Workspace of live panes (P1) 🎯 MVP

**Goal**: `divider tui [--host]` with live panes in spaces/tabs/splits; close = detach, quit =
detach all; layout restored per host.
**Independent test**: in a pty against a test daemon: open three sessions in two splits and a
second tab, quit, restart → same layout and sessions still running (SC-005).

- [ ] T006 [P] [US1] Split tree and layout model `crates/divider-cli/src/tui/layout.rs`
  (data-model.md Space, Tab, Split tree operations): split, close, focus by direction, next pane,
  resize, zoom, geometry with dividers, saved schema (data-model.md Saved layout) with restore
  validation and pruning by `(session, created)`; unit tests for every operation and the restore
  rules.
- [ ] T007 [P] [US1] Pane emulator `crates/divider-cli/src/tui/pane.rs` (research R2, R3;
  data-model.md Pane view): terminal creation (history, default colours), feed snapshot/output,
  replies out (not during snapshot), render into a ratatui buffer with the cell cache and mode
  2026 hold, colour mapping, width-mismatch guard; key/paste/mouse encoding through the pane's
  encoders; resize. Tests: render of known bytes (text, colours, wide chars), Ctrl/Alt/arrows in
  normal and application mode, kitty-mode key, bracketed paste, mouse SGR when tracking.
- [ ] T008 [US1] App core `crates/divider-cli/src/tui/app.rs` (contracts/tui.md Regions, Opening a
  session, Key map actions): messages (terminal events, attach events, status, sessions,
  connection, prompts, ticks), actions (new tab/split with shell in the space directory, focus,
  zoom, close = detach, resize, tabs, spaces, rename space (prompt; data-model.md Space.name),
  quit), attachment reconcile for visible panes only (research R7) with generation guard, pane
  states (data-model.md Pane view.state), resize propagation, layout save debounce + on quit and
  restore at start (research R5), session list refresh every 2 s / on unknown ids.
- [ ] T009 [US1] Terminal loop `crates/divider-cli/src/tui/mod.rs`: raw mode, alternate screen,
  mouse capture, bracketed paste, focus reporting, kitty keyboard flags when supported, panic hook
  and guard restoring the terminal (contracts/cli.md), crossterm reader thread, frame pacing
  (input → immediate, output ≤ 60 fps), connect with in-TUI prompts (research R12).
- [ ] T010 [US1] `divider tui` command in `crates/divider-cli/src/main.rs` (contracts/cli.md):
  `--host`, `--prefix`, default host (session daemon, else `local`), terminal check (exit 2),
  dispatched before the CLI's stdin reader starts.
- [ ] T011 [US1] End to end `crates/divider-cli/tests/tui.rs`: the binary in a pty with a private
  HOME and daemon: create (prefix c), split (prefix v), type into a pane and see the echo, close a
  pane (session still listed), second tab → the first tab's sessions report `attached: 0` (FR-004),
  quit (all sessions running), restart → restored layout (SC-005). App-level test against a real
  daemon: a pane's emulator text equals `session.read` of the same session after a workload
  (SC-006).

**Checkpoint**: MVP usable on the server and over `--host`.

## Phase 4: User Story 2 — Sidebar: who needs me (P1)

**Goal**: sessions grouped by space with marks, roll-up, helper tree; goto picker and inbox;
focus counts as viewing.
**Independent test**: a session reporting `blocked` via OSC 7501 shows `◆` in the sidebar within
200 ms of the status event; the inbox lists it; focusing a `done` pane turns it `○`.

- [ ] T012 [P] [US2] Theme and marks `crates/divider-cli/src/tui/theme.rs` (data-model.md Theme,
  Status mark; research R10): tokens night/dawn (test against DESIGN.md front matter), colour depth
  detection, nearest xterm-256 mapping, mark/colour per session state, urgency order and roll-up.
- [ ] T013 [US2] Sidebar and picker views in `crates/divider-cli/src/tui/view.rs`
  (contracts/tui.md Regions, Picker): space headers with roll-up, rows with mark/name/agent/age,
  helper indentation, blocked message on demand, scrolling; picker overlay with filters, query,
  ordering; inbox preset; tab-bar inbox chips.
- [ ] T014 [US2] App wiring in `app.rs`: status feed applied immediately (SC-004), unknown id →
  list refresh, open-session rule (contracts/tui.md Opening a session), focus → `set_focused` for
  the focused visible pane only, host focus lost → all unfocused (research R8), killed/exited
  panes (`ended`, `exited n`), detached by another client.
- [ ] T015 [US2] Snapshot tests (`insta`, `TestBackend`) in `view.rs`/`app.rs`: wide screen with
  two spaces, blocked/working/done/idle/exited rows, helper, live pane content; picker; inbox.
- [ ] T016 [US2] End to end in `tests/tui.rs`: a session printing an OSC 7501 `blocked` record →
  `◆` and its message appear in the TUI output within 200 ms of the daemon's status event (SC-004,
  measured against a parallel `status.subscribe`); a `done` session focused in a pane → `seen`.

## Phase 5: User Story 3 — Discoverable keys, mouse-first (P1)

**Goal**: prefix state machine, hint bar per mode, `?` overlay, configurable prefix, full mouse.
**Independent test**: snapshot of the hint bar in each mode; prefix twice reaches the program;
clicks on tab/`+`/row/divider/hint items do their action.

- [ ] T017 [P] [US3] Key map `crates/divider-cli/src/tui/keys.rs` (data-model.md Key map, Input
  mode; research R4): prefix chord parsing and display (`^B`, `M-a`, `F12`), bindings table,
  crossterm → ghostty key conversion; tests (parse errors, display, table has no duplicate keys,
  every action reachable, prefix twice → the prefix byte reaches the pane (FR-003)).
- [ ] T018 [P] [US3] Config `crates/divider-cli/src/tui/config.rs` (data-model.md Config): path
  per platform, defaults, malformed file error naming the path; tests.
- [ ] T019 [US3] Hint bar, help overlay and prompt line in `view.rs` (contracts/tui.md Hint bar,
  Prompt): items per mode from the bindings table, truncation keeping quit, clickable regions,
  `?` overlay; snapshot tests per mode and at 80 columns.
- [ ] T020 [US3] Mouse in `app.rs` (contracts/tui.md Mouse): hit regions for tab chips, `+`, `≡`,
  inbox and pane chips, sidebar headers/rows, panes (focus, program mouse vs TUI), divider drag,
  hint items; tests driving mouse events through the App with `TestBackend`.

## Phase 6: User Story 4 — Obserwatorium look in a terminal (P2)

**Goal**: no painted background, truecolor + 256 fallback, rounded borders, catch-light on the
focused pane; shipped schemes.
**Independent test**: buffer of a full frame has no cell with a chrome background colour; 256-colour
mode uses only indexed colours; theme files equal the palette.

- [ ] T021 [P] [US4] Frame rules in `view.rs`/`pane.rs`: rounded borders, catch-light gradient
  (truecolor) / bold (256), chrome never sets `bg`; tests over a rendered buffer (no chrome bg,
  only `Indexed` colours in 256 mode, focused pane only has the gradient).
- [ ] T022 [P] [US4] Terminal schemes `assets/themes/` (contracts/themes.md) generated by a host
  test in `crates/divider-desktop/src/palette.rs` (`DIVIDER_WRITE_THEMES=1` writes), README.
- [ ] T023 [US4] Small-screen behaviour in `app.rs`/`view.rs` (research R9): < 100 columns hides
  the sidebar (toggle overlay), collapses splits to the focused pane with a `n/m` chip, inbox chip;
  snapshot at 80×24.

## Phase 7: User Story 5 — Scrollback and copy (P3)

**Goal**: wheel history, copy mode, mouse selection, OSC 52.
**Independent test**: after `seq 1 300`, wheel up shows earlier lines without input reaching the
program; selecting copies the exact text as OSC 52.

- [ ] T024 [US5] Scrollback and selection in `pane.rs` (research R11): viewport scroll, any key
  returns to live, alternate-scroll arrows, selection model in viewport cells, text extraction via
  the formatter, OSC 52 encoding (base64), forwarding program clipboard writes; tests.
- [ ] T025 [US5] Copy mode in `app.rs`/`keys.rs` (contracts/tui.md Copy mode) and mouse drag
  selection; tests through the App.

## Phase 8: CLI host flags

- [ ] T026 [P] `--host` on `list`, `connect`, `new`, `attach`, `detach`, `rename`, `kill`,
  `status` in `crates/divider-cli/src/main.rs` + `target.rs` (contracts/cli.md, research R14);
  parsing tests (both forms, both given → error, too many positionals); help text.

## Phase 9: Polish & cross-cutting

- [ ] T027 SC-001/SC-002 measurements (ignored tests in `tests/tui.rs`, research R15) on the host
  and through the throwaway sshd; numbers into research.md.
- [ ] T028 Docs: ADR-018 (TUI: module, rendering, layout blob, project) in `docs/decisions.md`;
  pointers in spec 002/003 contracts are unnecessary (additive); `DESIGN.md` TUI section updated to
  the implemented rules; `AGENTS.md` SPECKIT block → this plan; research "Decisions taken during
  implementation".
- [ ] T029 Verification: `cargo fmt --check`; `cargo clippy --all-targets -- -D warnings` for
  proto/core/client/cli; desktop host clippy `--no-default-features` and
  `scripts/xwin.sh clippy -p divider-desktop -- -D warnings`; `cargo test` for proto, core,
  client, cli, desktop (host); long ignored resume tests once (daemon paths changed).
- [ ] T030 Artifacts: rebuild `artifacts/002` (all platforms, `divider-hosts/`, `SHA256SUMS`),
  copy `divider-hosts` into `artifacts/001`, delete release dirs.

## Dependencies

- Setup (T001) → Foundational (T002–T005) → US1 (T006–T011) → US2, US3 (parallel files except
  `app.rs`/`view.rs`, so in practice sequential) → US4 → US5 → T026 (independent, any time after
  T001) → Polish.
- `app.rs` and `view.rs` are touched by US1–US5 tasks: those run in story order.

## Parallel examples

- Foundational: T002, T003, T004 in parallel (proto, core layout store, core session).
- US1: T006 (layout.rs) and T007 (pane.rs) in parallel, then T008–T011.
- US2/US3: T012 (theme.rs), T017 (keys.rs), T018 (config.rs) in parallel.
- US4: T021 and T022 in parallel.

## Implementation strategy

MVP = Phase 1–3 (live panes, persistence). Then the sidebar and keys (P1 stories), look (P2),
scrollback (P3), host flags, measurements, docs, verification, artifacts. Commit at each phase
boundary (`feat(005): …`).
