---
description: "Task list for spec 001 — GPUI terminal view spike (Windows-first)"
---

# Tasks: GPUI Terminal View Spike (Windows-first)

**Input**: Design documents from `specs/001-gpui-terminal-view/`

**Prerequisites**: plan.md, spec.md, research.md, data-model.md, contracts/, quickstart.md

**Tests**: Constitution V requires tests for logic with branches, parsers, concurrency and
persistence. Host tests (`cargo test -p divider-desktop --no-default-features`) cover the
platform-independent logic; GUI behaviour is verified on Windows through quickstart.md.

**Organization**: grouped by user story. The remote source of US1 (and SC-003) is delivered by
spec 002's client; this spec makes the view and its seam ready for it.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: can run in parallel (different files, no dependency on unfinished tasks)
- **[Story]**: US1–US4 from spec.md

## Phase 1: Setup (shared infrastructure)

- [ ] T001 Create crate `crates/divider-desktop` (lib + bins `divider-desktop` [gui] and `divider-workloads`, feature `gui`, `doctest = false`) in `crates/divider-desktop/Cargo.toml`, `src/lib.rs`, `src/main.rs`, `src/bin/divider-workloads.rs`
- [ ] T002 Vendor `gpui-pre-windows` =0.3.14 into `vendor/gpui-pre-windows` with runtime `D3DCompile` shaders (alpha_correction inlined, no build script) and the Acrylic patch (`Blurred` → `DWMSBT_TRANSIENTWINDOW` on ≥ 22621, legacy otherwise; `Opaque`/`Transparent` reset the system backdrop); wire `[patch.crates-io]` and `exclude = ["vendor"]` in `Cargo.toml`
- [ ] T003 [P] Add `scripts/xwin.sh` (GHOSTTY_VT_PREBUILT_MSVC=1, RC via `scripts/zig-windres`) and `.cargo/config.toml` (`+crt-static` for x86_64-pc-windows-msvc)
- [ ] T004 [P] Bundle fonts with OFL licences in `crates/divider-desktop/assets/fonts/` (Instrument Sans R/M/SB, Monaspace Neon R/B/I/BI v1.400); verify Polish coverage (research R8)
- [ ] T005 [P] Write `vendor/README.md` (what, version, both patches, refresh procedure) and `crates/divider-desktop/NOTICE` (gpui-cn, Herdr, Muxy, Ghostty, gpui-pre-windows/Zed, fonts)

## Phase 2: Foundational (blocks every story)

- [ ] T006 Port gpui-cn 0.9.0 terminal module to `crates/divider-desktop/src/terminal/` (engine side always compiled with `smol::channel`; GPUI side behind `gui`; theme tokens → Pryzmat constants; fixed-grid option in `TerminalConfig`/`Geometry`)
- [ ] T007 [P] Pryzmat palette and terminal 16-colour derivation for dark and light, with contrast tests, in `crates/divider-desktop/src/palette.rs` (FR-011)
- [ ] T008 [P] Replay byte source: raw `.vt` streaming with backpressure and timed asciicast v2 `.cast` (parser with validation: header, non-decreasing time, `"o"` events only), exit status 0 at end, input dropped, resize ignored, in `crates/divider-desktop/src/replay.rs` (data-model.md `ByteSource`; contracts/byte-source.md) + parser tests
- [ ] T009 [P] Command-line parsing per contracts/cli.md (pure, tested: flags, repeats, missing values, unknown flags, `--only` list, `--wt-dump-secs` number) in `crates/divider-desktop/src/cli.rs`
- [ ] T010 GPUI look: `crates/divider-desktop/src/ui/theme.rs` (glass levels, spectrum, Pryzmat → gpui-kit component theme, mode from OS appearance)
- [ ] T011 App bootstrap: font registration, theme install, terminal key bindings, main window with `TitleBar::window_options()` and the glass/opaque background, CLI dispatch, Windows GUI subsystem, usage message box, in `crates/divider-desktop/src/ui/mod.rs` and `src/main.rs`

**Checkpoint**: the window opens and shows a terminal fed by a replay file.

## Phase 3: User Story 1 — Live terminal in the desktop window (P1) 🎯 MVP

**Goal**: a correct, responsive terminal pane: VT rendering, scrollback, keys, mouse, resize,
PuTTY clipboard. Remote bytes plug in later through the same `ByteSource` (spec 002).

**Independent test**: quickstart §2 checks 8–13 with local and replay panes.

- [ ] T012 [US1] `TerminalPane` dock panel hosting a `TerminalState` (title from OSC, tab label, focus handling, resize propagated to the source through the ported geometry → `ByteHandle::resize` path (FR-004), engine options: 10,000-line scrollback, 64 MB byte cap — data-model.md `Terminal.scrollback`) in `crates/divider-desktop/src/ui/pane.rs`
- [ ] T013 [US1] PuTTY clipboard: `route_press` policy with tests in `crates/divider-desktop/src/terminal/clipboard.rs`; wire it into `terminal/state.rs` mouse handlers (copy on select, right-click paste, Shift bypass), Shift+Insert paste binding in `terminal/mod.rs` (FR-005; data-model.md mouse routing table)
- [ ] T014 [P] [US1] Host test: a 100-column pane fed 12,000 lines keeps ≥ 10,000 scrollback rows (`ScrollMetrics.total_rows`) in `crates/divider-desktop/src/terminal/engine.rs` tests or `src/replay.rs` tests (FR-002)
- [ ] T015 [US1] Replay panes: `--replay <file>` panes and "Open replay…" (file picker) in `crates/divider-desktop/src/ui/workspace.rs`
- [ ] T016 [US1] Exited/failed pane state stops input and shows the status pill (ported) — verify in `terminal/state.rs`; disconnected state reuses it for spec 002
- [ ] T016a [US1] FR-001/FR-003 coverage check: run the ported engine/core tests on the host (key encoding with modifiers and Kitty flags, bracketed paste, focus events, mouse reporting, synchronized output, alternate screen) and keep them green in `crates/divider-desktop/src/terminal/core.rs` / `engine.rs`

## Phase 4: User Story 2 — Benchmark and go / no-go gate (P1)

**Goal**: `--bench` runs every scenario unattended and writes JSON + text with pass/fail.

**Independent test**: `divider-desktop.exe --bench` finishes and writes both files (quickstart §3).

- [ ] T017 [P] [US2] Deterministic workload generators (dense_cells, scrolling, unicode — also invalid UTF-8, a 2,000-character line without newline, and an unsupported sequence (sixel DCS) to cover the edge cases —, sync_output, agent_tui cast, scrollback_fill, dump_100mb), screen digest (FNV-1a 64 over final frame text, style runs, cursor), manifest read/write and validation in `crates/divider-desktop/src/workloads.rs` + tests (generators deterministic, digest stable across two replays — US2-2, manifest round trip)
- [ ] T018 [US2] `divider-workloads` tool writing files + `manifest.json` (contracts/workloads.md) in `crates/divider-desktop/src/bin/divider-workloads.rs`
- [ ] T019 [P] [US2] Frame/CPU statistics (mean, P95 nearest-rank, max, dropped refreshes at 144 Hz, CPU machine share and per-core) in `crates/divider-desktop/src/bench/stats.rs` + tests
- [ ] T020 [P] [US2] Scenario table, gates and evaluation, verdict, JSON and text summary naming failed criterion/value/threshold (US2-3) in `crates/divider-desktop/src/bench/mod.rs` and `src/bench/report.rs` + tests (pass, fail, invalid <30 frames, manual SC-002 with/without `--wt-dump-secs`)
- [ ] T021 [P] [US2] Windows process metrics and machine info (GetProcessTimes, PrivateUsage, OS build, CPU name, logical CPUs) in `crates/divider-desktop/src/ui/platform.rs`
- [ ] T022 [US2] Benchmark runner: per scenario build the workspace layout with fixed grids, start replay sources, wait for completion / duration, collect `FrameTimingCollector` events, sample CPU/memory, verify digests and sha256 (regenerate the dump if missing), write the report, exit with the contract code, in `crates/divider-desktop/src/bench/runner.rs`

## Phase 5: User Story 3 — Pryzmat glass baseline (P2)

**Goal**: Acrylic + opaque fallback, glass levels, spectral edge on the focused pane, fonts,
live dark/light.

**Independent test**: quickstart §2 checks 1–5 and 7.

- [ ] T023 [US3] Glass decision (Transparency effects registry value, Remote Desktop, `--opaque`) and re-evaluation on appearance change / activation in `crates/divider-desktop/src/ui/platform.rs` and `src/ui/mod.rs` (FR-010)
- [ ] T024 [US3] Glass title bar: workspace tabs, "+" menu (new local shell, open replay, new workspace), window buttons with Snap Layouts, drag, double-click maximize in `crates/divider-desktop/src/ui/title_bar.rs` (US3-5)
- [ ] T025 [US3] Workspaces with a gpui-kit `DockArea` each (tabs, splits, resize, drag; ≥ 20 panes), level-1/level-2 surfaces in `crates/divider-desktop/src/ui/workspace.rs` (FR-006)
- [ ] T026 [US3] Spectral 2 px top edge only on the focused pane, neutral hairline otherwise, in `crates/divider-desktop/src/ui/pane.rs` (US3-4, One Edge Rule)
- [ ] T027 [US3] Live dark/light: observe the window appearance, reinstall the look and push new terminal colours to every pane within one frame in `crates/divider-desktop/src/ui/mod.rs` (FR-012)

## Phase 6: User Story 4 — Local Windows shell (P3)

**Independent test**: quickstart §2 checks 6 and 11.

- [ ] T028 [US4] Local shell panes through the ported `LocalPty` (pwsh/powershell), default pane at start and "+ → New local shell"; exit affects only that pane, in `crates/divider-desktop/src/ui/workspace.rs`

## Phase 7: Polish & cross-cutting

- [ ] T029 `cargo fmt`, host tests, `scripts/xwin.sh clippy -p divider-desktop -- -D warnings` clean
- [ ] T030 Release build with `scripts/xwin.sh build --release`, copy `divider-desktop.exe`, generated `workloads/` and `NOTICE` to `$DIVIDER_ARTIFACTS/001/`
- [ ] T031 Update quickstart.md/research.md with anything learned while implementing; record disk usage

## Dependencies & execution order

- Setup (T001–T005) → Foundational (T006–T011) → user stories.
- US1 (T012–T016) needs T006, T008, T011. US2 needs T017–T021 (independent of US1 UI) and the
  pane/workspace from T012/T025 for T022. US3 builds on T010/T011; T025 is shared with US1/US2.
  US4 needs T025.
- Polish last.

### Parallel opportunities

T003/T004/T005; T007/T008/T009; T017/T019/T020/T021 (different files, pure logic).

## Implementation strategy

MVP = Setup + Foundational + US1 on replay/local sources, then US2 (the gate is the reason M0
exists), then US3 glass and title bar, then US4. One integration owner (this agent); builds
run once per phase because the build host has little disk.

## Implementation status (2026-11-30, /speckit-implement)

Done (code on branch `001-gpui-terminal-view`): T001–T023, T025–T029 (host tests 84/84,
Windows and host clippy `-D warnings` clean), T030 (release exe + workloads in
`$DIVIDER_ARTIFACTS/001/`).

Partial:
- **T024** — the title bar has the Divider wordmark, one workspace tab, "+ Shell" and
  "Open replay…" buttons and gpui-kit's window buttons (Snap Layouts, drag, double-click
  maximize). Multiple workspace tabs (decision 1) are not built yet: one workspace per window.
- **T031** — nothing was verified on Windows yet: GUI behaviour, glass, timings and the
  digest match on Windows are for the owner (quickstart.md).

Not verifiable here: the GUI has never run (the VPS cannot run Windows binaries and cannot
build GPUI for Linux).

## Phase 8: Remote source (closes FR-007a / US1-1 and analysis finding C2; small change after spec 002 merged)

- [X] T032 [US1] Remote byte source over `divider-client` (`Client::connect`, `create_session`, `attach`): Snapshot/Output fed to the engine (snapshots begin with RIS + erase scrollback), input/resize forwarded, close = detach, one client per host, connection state to the pane, in `crates/divider-desktop/src/remote.rs` + tests (ssh config hosts, status labels, echo probes)
- [X] T033 [US1] `divider_client::askpass_main()` first in `src/main.rs`; `--remote <ssh-host>` in `src/cli.rs` (+ tests); remote pane at start and "Remote…" host picker (ssh config hosts or typed host) in `src/ui/workspace.rs`; connection pill (connecting / reconnecting n / disconnected / detached) in `src/ui/pane.rs`
- [X] T034 [US1] SSH prompts as gpui-kit dialogs (masked password/code, yes/no host key and keep-alive) on the UI thread resolving the client's future, in `src/ui/prompt.rs`
- [X] T035 [US2] SC-003 `echo_latency` scenario when `--bench --remote <host>` is given (P95 ≤ 50 ms over 50 typed tokens under output load; session killed afterwards), in `src/bench/mod.rs` and `src/bench/runner.rs`; SC-003 stays manual without `--remote`
- [X] T036 Ship `divider-hosts/` (from spec 002 artifacts) next to the exe in `$DIVIDER_ARTIFACTS/001/`; quickstart section 4
