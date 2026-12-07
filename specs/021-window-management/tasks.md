# Tasks: Window Management

**Input**: `specs/021-window-management/` — plan.md, spec.md, research.md, data-model.md,
contracts/ (desktop.md, storage.md, platform.md), quickstart.md. **Tests**: required for the
GPUI-free logic (constitution V: persistence, branching geometry, parsers, state machines); the
GUI is verified by the owner with quickstart.md (plan.md Complexity Tracking).

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = different file and no dependency on an
unfinished task. Field rules are cited as `data-model.md Entity.field`; the data model is
canonical, tasks only state additions. All paths are under `crates/divider-desktop/` unless
written otherwise. Implementation starts after the 020 release **and** after the round 13 pane
fix is merged (baseline). Never build while another checkout builds (shared target dir).

Verification for every checkpoint (VPS): `. scripts/dev-env.sh`, `cargo fmt --check`,
`cargo test -p divider-desktop --no-default-features`,
`cargo clippy -p divider-desktop --no-default-features --all-targets -- -D warnings`,
`scripts/xwin.sh clippy -p divider-desktop`. Owner: the named quickstart section on Windows.

## Phase 1: Setup

- [x] T001 Module skeletons: `src/windowing/{mod,placement,state,layout,tearoff,quake,hotkey,tests}.rs`
  registered as `pub mod windowing` in `src/lib.rs` (built without `gui`); `src/ui/{shell,window,
  tearoff,quake}.rs` registered in `src/ui/mod.rs`.
- [x] T002 [P] Dependencies in `Cargo.toml`: `windows-sys` features `Win32_Graphics_Gdi`,
  `Win32_UI_Input_KeyboardAndMouse`, `Win32_UI_Accessibility`; `raw-window-handle = "0.6"` as an
  optional dependency enabled by the `gui` feature (contracts/platform.md).
- [x] T003 [P] Baseline re-check against merged `main`: the round 13 pane fix (header drag code in
  `src/ui/dock_chrome.rs::header`, sidebar and explorer `visible`/`width` fields, keys) and specs
  020/022's changes to `src/ui/workspace.rs`; data-model.md PanelSide/LayoutNode, research.md D0–D4
  and these tasks updated. Owner answers (round 12 follow-up) applied to spec, data model, ADR-029/032.

## Phase 2: Foundational (blocks every story)

- [x] T004 [P] Geometry and monitors: `Rect`, `Point`, `Size`, `Monitor` (data-model.md
  `Monitor.uuid`, `Monitor.bounds`, `Monitor.work_area`, `Monitor.primary` — one primary enforced)
  with containment/intersection helpers — `src/windowing/mod.rs`. Tests in `src/windowing/tests.rs`.
- [x] T005 [P] Layout tree: `LayoutNode`, `CardRef` (reusing `crate::updater::PaneRef`),
  normalisation per data-model.md `LayoutNode.Split.axis`, `LayoutNode.Split.children`,
  `LayoutNode.Split.children[].size`, `LayoutNode.depth`, `LayoutNode.leaves`, `CardRef.terminal`,
  `CardRef.editor` (files ≤ 64, active clamp), leaf-order indexing and card removal with
  re-normalisation — `src/windowing/layout.rs`. Tests: single-child split collapse, bad sizes,
  depth 9 flattened, 40 leaves cut to 32, removal keeps weights proportional.
- [x] T006 State file types and I/O: `WindowsFile`, `WindowRecord`, `Placement`, `PanelSide`,
  `ExplorerRecord`, `QuakeRecord` with serde exactly as contracts/storage.md (data-model.md
  `WindowsFile.version`, `WindowsFile.windows` (≤ 16, unique ids), `WindowsFile.quake`,
  `WindowRecord.id`, `WindowRecord.placement`, `WindowRecord.focus_mode`, `WindowRecord.sidebar`,
  `WindowRecord.explorer`, `WindowRecord.layout`, `WindowRecord.focused`, `PanelSide.width`,
  `PanelSide.collapsed`, `ExplorerRecord.visible`, `ExplorerRecord.side`, `ExplorerRecord.host`,
  `ExplorerRecord.root`, `ExplorerRecord.mode`, `QuakeRecord.height`, `QuakeRecord.window`);
  `load(path)` (missing / invalid / newer → defaults + one log line) and `save(path)` via
  `divider_launcher::state::write_atomic`; `windows_path()` and `lock_path()` beside
  `crate::settings::path()` — `src/windowing/state.rs`. Tests: round trip of the storage.md
  example, garbage file, `version: 2`, unknown fields ignored, duplicate ids, 20 records cut to 16,
  out-of-range widths and heights clamped. Depends on T004, T005.
- [x] T007 [P] `WindowLock` (data-model.md WindowLock): open + `File::try_lock` for the process
  lifetime, `held()` — `src/windowing/state.rs`. Test: a second handle in the same test cannot lock
  while the first lives, can after it drops.

**Checkpoint**: `windowing` compiles without `gui`; all tests green.

## Phase 3: User Story 1 — The window opens where I left it (P1) 🎯 MVP

**Goal**: one window, restored and always fully on screen. **Independent test**: quickstart §2.

- [x] T008 [P] [US1] `placement::resolve` per data-model.md Placement "Resolution" steps 1–5
  (`Placement.monitor_uuid`, `Placement.monitor_bounds` ±1 lp, `Placement.offset`,
  `Placement.size`, `Placement.maximized`; min `min(400×300, work_area)`) returning `Opening` —
  `src/windowing/placement.rs`. Tests: the ≥ 40-case matrix of research R6 (negative origins,
  portrait, 100–175 %, taskbar bottom/left/top/auto-hide, larger than work area, partly off-screen,
  monitor gone, renumbered uuid with equal bounds, no saved state, maximized) asserting the result
  lies inside one work area (SC-002).
- [x] T009 [P] [US1] `placement::capture(window_bounds, monitor, was_maximized)` mapping
  `Windowed` / `Maximized` / `Fullscreen` and ignoring minimized snapshots (data-model.md
  Placement "Capture", spec FR-007), with a small GPUI-free mirror enum of `WindowBounds` —
  `src/windowing/placement.rs`. Tests: full screen keeps the pre-full-screen maximized flag;
  minimized does not overwrite.
- [x] T010 [US1] Window opening in `src/ui/window.rs`: `monitors(cx)` from `cx.displays()` /
  `primary_display()` / `visible_bounds()` / `uuid()`; `window_options(opening)` =
  `TitleBar::window_options()` + `window_bounds` + `display_id` + `window_min_size` 400×300 +
  `show: false`; activate once after the root view exists (research R1; fallback `show: true`
  noted in research.md if the owner sees a problem). Depends on T008.
- [x] T011 [US1] Snapshotting in `src/ui/window.rs`: `cx.observe_window_bounds` → `capture` →
  record dirty; debounce 1 s on a GPUI timer; flush on `should_close` and `on_app_quit`; save
  failure → one notification "Window layout not saved: …" (contracts/storage.md). Depends on T006,
  T009, T010.
- [x] T012 [US1] Start sequence in `src/ui/mod.rs` `run()`: take `WindowLock` (T007); only for
  `Kind::Live` without replays or `--remote` read `windows.json` and open the front record's
  placement for the single window; lock not held → default window, no reads/writes (FR-010);
  demo/bench/replay/remote untouched (FR-011); no file → legacy `restart.json` path as today.
- [x] T013 [US1] Restart to update without `restart.json`: `Workspace::restart` flushes the window
  state and starts the launcher; delete `updater::write_restart` and its callers; keep
  `take_restart`/`Restore` for the legacy read (data-model.md LegacyRestart); delete or update the
  updater tests that pinned the writer — `src/ui/workspace.rs`, `src/updater.rs`,
  `src/updater/tests.rs`.

**Checkpoint**: verification commands green; owner quickstart §2 (except §2 multi-window parts).

## Phase 4: User Story 2 — The title bar behaves like Windows (P2)

**Goal**: native caption behaviour on empty title-bar space only. **Independent test**: quickstart §3.

- [x] T014 [US2] Title bar in `src/ui/workspace.rs` `title_bar`: every interactive child (each tab,
  the tab strip's scroll container's tabs, `+`, Hosts, glass) gets `.occlude()`; the app mark and
  the flexible spacer stay non-occluding (caption); bar height 44 px via `.h(px(44.))`; the
  maximize control keeps gpui-kit's `WindowControlArea::Max` (research R3–R4). Accessible names on
  the window buttons come from gpui-kit; check and add tooltips "Minimize" / "Maximize" /
  "Restore" / "Close" only if missing. gpui-kit's `TitleBar` stays, so macOS traffic lights and
  Linux client-side decorations keep working unchanged (FR-019).
- [x] T015 [P] [US2] Alt+Space reaches the system on Windows: the terminal key handler does not
  consume `alt-space` under `cfg(windows)` (research R5) — `src/terminal/state.rs` (or the key
  encoder in `src/terminal/keys.rs` if the decision is pure there, with a unit test that
  `alt-space` is passed through on Windows and encoded elsewhere).
- [x] T016 [US2] Document the hit regions and the Alt+Space change in `DESIGN.md` "Layout"
  (title-bar regions) — `DESIGN.md`.

**Checkpoint**: verification green; owner quickstart §3 on Windows 10, §3.5 on Windows 11.

## Phase 5: User Story 3 — Full screen and focus mode (P3)

**Goal**: F11 and Shift+F11 per window. **Independent test**: quickstart §4.

- [x] T017 [P] [US3] Keys `NEW_WINDOW` (`ctrl-shift-n` / `cmd-shift-n`), `FULL_SCREEN` (`f11` /
  `ctrl-cmd-f`), `FOCUS_MODE` (`shift-f11` / `cmd-shift-f11`) in `src/keys.rs`, added to
  `keys::WORKSPACE`; unit test that `WORKSPACE` has no duplicates and contains none of the round 13
  keys (`ctrl-shift-enter`, `alt-shift-{left,right,up,down}`, `ctrl-alt-{left,right,up,down}`;
  `ctrl-shift-w` only as `CLOSE_PANE`).
- [x] T018 [US3] Actions `ToggleFullScreen`, `ToggleFocusMode` with bindings in
  `src/ui/workspace.rs`; full screen via `Window::toggle_fullscreen()`; title bar variant while
  `is_fullscreen()`: window buttons replaced by a ghost "Exit full screen" button
  (contracts/desktop.md "Title bar"); palette commands "Toggle full screen", "Toggle focus mode" —
  `src/ui/workspace.rs`, `src/palette.rs`.
- [x] T019 [US3] Focus mode rendering: no sidebar card and no status line when on; the flag lives in
  the window's record (data-model.md `WindowRecord.focus_mode`) and is saved through T011 —
  `src/ui/workspace.rs`, `src/ui/window.rs`.

**Checkpoint**: verification green; owner quickstart §4.

## Phase 6: User Story 4 — Several windows (P4)

**Goal**: many windows on one set of connections, each remembered. **Independent test**:
quickstart §5. T020–T022 are behaviour-preserving refactors verified with one window first.

- [x] T020 [US4] `Shell` global, step 1 — `src/ui/shell.rs`: move from `Workspace` the roster entity,
  host watchers and their event loop (`watchers`, `host_events`, `start_hosts`, `watch`,
  `host_command`), forwarders and port notices, `PrefsFile` and its save timer; `Workspace` reads
  and calls through `Shell` and re-renders on its events; `on_app_quit` (forwarders close, prefs
  flush) moves with them — `src/ui/shell.rs`, `src/ui/workspace.rs`, `src/ui/sidebar.rs`,
  `src/ui/ports_view.rs`, `src/ui/hosts_view.rs`.
- [x] T021 [US4] `Shell` step 2: `Updates` (schedule, state, restore record), `VaultState` (one
  lock state, idle lock) — the Updates panel and Keys dialogs stay per window and read `Shell` —
  `src/ui/shell.rs`, `src/ui/workspace.rs`, `src/ui/updates_view.rs`, `src/ui/vault.rs`.
- [x] T022 [US4] ~~`EditorRegistry` app-wide~~ — replaced by research D2: the registry stays per
  window (documents bind their `InputState` to it); the explorer (host, root) stays per window;
  only "one window per document" (T024) is app-wide — `src/ui/workspace.rs`.
- [x] T023 [US4] Prompter routing: SSH, host-key and vault prompts open in the active Divider window
  (most recently active when in background), FR-029 — `src/ui/shell.rs`, `src/ui/prompt.rs`.
- [x] T024 [US4] Window registry in `Shell`: `WindowId → {Entity<Workspace>, kind}`; the item
  lookup of research D3 (ask every window) with "focus where it is" applied in `open_row`,
  `add_attached`, `open_document`, palette jump, port links and history "open in pane"
  (FR-026) — `src/ui/shell.rs`, `src/ui/workspace.rs`.
- [x] T025 [P] [US4] `placement::cascade` (research R6 step 6: +25 px, clamped, wraps to the work
  area's top-left) — `src/windowing/placement.rs`. Tests: cascade at the work area's edge, on a
  negative-origin monitor.
- [x] T026 [US4] "New window": action for `keys::NEW_WINDOW` and palette command; opens through
  `ui/window.rs` with `cascade` and one new terminal on this computer (FR-023) —
  `src/ui/window.rs`, `src/ui/workspace.rs`, `src/palette.rs`. Depends on T024, T025.
- [x] T027 [US4] Layout capture: `DockArea::dump()` + each card's `PanelInfo` (`dump` of
  `TerminalPane` → `CardRef.terminal` via `updater::pane_ref`, `EditorCard` → `CardRef.editor`;
  diff/history/replay → skipped) → `LayoutNode`; `WindowRecord.sidebar`, `.explorer`, `.focused`
  filled; saved on dock `LayoutChanged`, card focus and explorer changes through T011 —
  `src/ui/window.rs`, `src/ui/pane.rs`, `src/ui/editor.rs`, `src/ui/files.rs`.
- [x] T028 [US4] Restore every window (contracts/desktop.md "Restore at start"): records back to
  front; layout rebuilt with `DockLayout`; editor cards and explorer at once; terminal cards
  through `updater::Restore` generalised to one instance per window (≤ 60 s, one notice per
  window); focused card; front window activated last — `src/ui/mod.rs`, `src/ui/window.rs`,
  `src/updater.rs` (+ `src/updater/tests.rs` for the per-window `Restore`).
- [x] T029 [US4] Close semantics (FR-027, research R10): `should_close` asks about this window's
  unsaved documents (existing `editor::confirm_close`), then with another normal window open
  forgets the record, unregisters its items and closes; on the last normal window flushes the
  state and calls `cx.quit()`; palette command "Quit Divider" closes all and remembers all —
  `src/ui/window.rs`, `src/ui/workspace.rs`, `src/palette.rs`.
- [x] T030 [US4] Shared notices: port notifications and update prompts show in the active window
  only; status line counts and host states identical in every window — `src/ui/shell.rs`,
  `src/ports.rs`.

**Checkpoint**: verification green; owner quickstart §5 and a re-run of §2–§4 with two windows.

## Phase 7: User Story 5 — Tear cards off and put them back (P5)

**Goal**: move cards between windows by drag or palette. **Independent test**: quickstart §6.

- [x] T031 [P] [US5] `tearoff::classify_drop`, torn-off bounds and `layout::group_of` (the card's
  split group, research D1) (data-model.md `TearOff.source`, `TearOff.card`, `TearOff.hover` and
  the decision rules; research R6 step 7) — `src/windowing/tearoff.rs`, `src/windowing/layout.rs`.
  Tests: inside viewport, over another window, over nothing with 1 and 2 cards, a group that is
  the whole layout, cursor near a work-area edge, cursor on a monitor with a negative origin.
- [x] T032 [P] [US5] Window helpers `hwnd`, `cursor_screen`, `top_window_at`,
  `monitor_work_area_at` with non-Windows fallbacks (contracts/platform.md) — `src/ui/platform.rs`.
- [x] T033 [US5] `rebind(window, cx)` on `TerminalPane` and `TerminalState`: re-create
  `on_focus_in/out`, `on_focus`/`on_blur` and the remote event pump (its receiver kept in the pane
  so re-spawning drops nothing), drop the old ones (research R12) — `src/ui/pane.rs`,
  `src/terminal/state.rs`.
- [x] T034 [US5] Drag recording and release in `src/ui/tearoff.rs`: the pane-header `on_drag`
  (baseline) and a new title-bar tab `on_drag` record `TearOff` in `Shell`; a window-level mouse
  listener on each workspace root clears it on every mouse-up, and while outside the viewport
  updates `TearOff.hover` (Windows: `cursor_screen` + `top_window_at` matched against registry
  HWNDs; macOS/X11: GPUI bounds of registered windows, active first; Wayland: none) and, on
  release, runs `classify_drop` — `src/ui/tearoff.rs`, `src/ui/pane.rs`, `src/ui/workspace.rs`.
- [x] T035 [US5] Drop highlight: the hovered target window draws a 2 px `text` 40 % hairline around
  its content area while `TearOff.hover` names it (contracts/desktop.md "Tear-off") —
  `src/ui/workspace.rs`.
- [x] T036 [US5] Terminal transfer (data-model.md CardTransfer `Terminal`): remove the panel from the
  source `DockArea`, add it beside the target's focused card (right, or below when that card is
  taller than wide), `rebind`, workspace bookkeeping (`track_pane`), item index update, focus,
  activate the target — `src/ui/tearoff.rs`, `src/ui/workspace.rs`.
- [x] T037 [US5] Editor transfer (CardTransfer `Editor`): move the `Document`s; build the card in the
  target window with a fresh `InputState` per document from its current text, selections and
  scroll; dirty state and etag kept; undo history not kept — `src/ui/tearoff.rs`,
  `src/ui/editor.rs`.
- [x] T038 [US5] Diff and explorer transfers (CardTransfer `Diff`, `Explorer`): diff card rebuilt
  from host, path, scope, mode; explorer state applied to the target's explorer (shown) and the
  source's hidden — `src/ui/tearoff.rs`, `src/changes/diff_card.rs`, `src/ui/files.rs`.
- [x] T039 [US5] New-window target: open a window at the `classify_drop` bounds on the cursor's
  monitor with only the transferred card; last-card rule (FR-033); the empty content area line
  "Drag a card here or press +" for a window left without cards — `src/ui/tearoff.rs`,
  `src/ui/window.rs`, `src/ui/workspace.rs`.
- [x] T040 [US5] Palette commands "Move card to new window" (disabled for the only card), "Move
  card to window…" (second step lists "Window n — <focused card>", "Quake window") and the same
  two for "group" (research D1), using the same transfers (FR-034) — `src/palette.rs`,
  `src/ui/palette_view.rs`, `src/ui/tearoff.rs`.

**Checkpoint**: verification green; owner quickstart §6.

## Phase 8: User Story 6 — Quake window on Ctrl+` (P6)

**Goal**: system-wide drop-down workspace on Windows. **Independent test**: quickstart §7.

- [x] T041 [P] [US6] `QuakeSettings` in `desktop.json` (data-model.md `QuakeSettings.hotkey`,
  `QuakeSettings.pass_through`, default `["Code.exe"]` only) with serde defaults —
  `src/settings.rs` (+ tests: defaults, empty entries dropped, > 32 cut).
- [x] T042 [P] [US6] Pure quake logic: `Hotkey` parse (data-model.md QuakeSettings "Parsed hotkey"),
  `passes_through(image_name, list)` (case-insensitive file name), `quake_frame` (data-model.md
  `QuakeRecord.height` clamp 0.2–0.9), `reveal_height`, `QuakeState::toggle` with reversal during
  animation (data-model.md QuakeState) — `src/windowing/quake.rs`. Tests for each, including
  `ctrl-\`` / `win-\`` / `ctrl-alt-f12` / invalid strings and full paths vs file names.
- [x] T043 [US6] Hotkey thread (contracts/platform.md `windowing::hotkey`): `RegisterHotKey` with
  `VkKeyScanW` mapping, `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` pass-through toggling, retry on
  the next foreground change after a failed registration, `Unavailable` once, `stop`;
  `Err(Unsupported)` off Windows — `src/windowing/hotkey.rs`. Test (all platforms): off Windows
  `start` returns `Unsupported`.
- [x] T044 [P] [US6] Window helpers `place`, `set_reveal`, `hide`, `show_no_activate`,
  `bring_to_front` (with the `AttachThreadInput` fallback), `is_foreground` — `src/ui/platform.rs`.
- [x] T045 [US6] Quake window in `src/ui/quake.rs`: opened hidden with `is_movable: false`,
  `is_minimizable: false`, `is_resizable: true`; title bar without window controls or caption;
  first summon adds one new terminal on this computer; toggle per `QuakeState` with frame on the
  mouse's monitor (`monitor_work_area_at`), 200 ms reveal/conceal via `set_reveal` on a GPUI timer,
  instant with `platform::reduced_motion()`; `should_close` hides; bottom-edge resize stores
  `QuakeRecord.height`; its record saved with the others — `src/ui/quake.rs`, `src/ui/workspace.rs`.
- [x] T046 [US6] Wiring in `Shell`: start the hotkey thread only when the lock is held and on
  Windows; `Pressed` → toggle; `Unavailable` → the contracts/desktop.md notice once; palette "Toggle
  quake window" when registered; stop on quit; the quake window excluded from the normal-window
  count of T029 and closed on quit — `src/ui/shell.rs`, `src/palette.rs`.

**Checkpoint**: verification green; owner quickstart §7.

## Phase 9: Polish & cross-cutting

- [x] T047 [P] `DESIGN.md`: full-screen title bar, focus mode, empty content-area line, drop
  highlight, quake window, and the quake reveal as the second allowed motion ("Motion") — `DESIGN.md`.
- [x] T048 [P] ADR-032 status line with the implementation outcome and any difference from the
  contracts; research.md "Decisions taken during implementation" — `docs/decisions.md`,
  `specs/021-window-management/research.md`.
- [x] T049 [P] Platform seam check: no `windows_sys` use for this feature outside
  `src/windowing/hotkey.rs` and `src/ui/platform.rs` (grep in review) — `src/`.
- [ ] T050 Final gate: verification commands of this file, then the full `cargo test` of the
  workspace (`cargo test --workspace`) to catch fallout of the `Shell` refactor in shared code;
  artifacts for the owner with `scripts/xwin.sh build --release -p divider-desktop` only when the
  shared target dir is free.
- [ ] T051 Owner acceptance: quickstart.md §1–§8 on Windows 10 (and §3.5 on Windows 11); failures
  become fixes on this branch and notes in research.md.

## Dependencies & Execution Order

- Phase 1 → Phase 2 → stories in MVP order US1 → US2 → US3 → US4 → US5 → US6 → Polish.
- US2 and US3 depend only on Phase 2 and US1's `ui/window.rs` (T010–T011); they could run in
  parallel with each other (different areas of `workspace.rs` are still one file: serialise edits).
- US4 depends on US1 (state file, opening) and T003; T020 → T021 → T022 strictly in order
  (one file, behaviour-preserving steps).
- US5 depends on US4 (registry, item index, `Shell`) and T003 (baseline header drag).
- US6 depends on US4 (`Shell`, window opening); T041–T044 can start right after Phase 2.

### Parallel opportunities

- Phase 2: T004, T005, T007 together; T006 after T004–T005.
- US1: T008 ∥ T009, then T010 → T011 → T012 → T013.
- US4: T025 any time after Phase 2.
- US5: T031 ∥ T032 ∥ T033 before T034.
- US6: T041 ∥ T042 ∥ T044 (and T043) before T045 → T046.

## Parallel Example: User Story 6

```text
T041 QuakeSettings              (src/settings.rs)
T042 pure quake logic + tests   (src/windowing/quake.rs)
T044 Win32 window helpers       (src/ui/platform.rs)
then T043 hotkey thread → T045 quake window → T046 Shell wiring
```

## Implementation Strategy

- **MVP = US1** (restore and clamp in one window): stop after Phase 3, ship to the owner, check
  quickstart §2. Then US2 (title bar) — together they remove every complaint about the single
  window.
- Then US3, US4, US5, US6 in order, each ending at its checkpoint with the owner's quickstart
  section. US4's `Shell` extraction lands first as a no-behaviour-change step so a regression is
  attributable.
- Commit after each task group with Conventional Commits (`feat(021): …`, `refactor(021): …`).
