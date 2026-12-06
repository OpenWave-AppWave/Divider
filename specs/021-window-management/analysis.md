# Specification Analysis Report (/speckit-analyze, 2026-12-06)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0. The owner is reachable only through the integrator, so findings that needed
an edit were fixed in the artifacts directly; each is marked "Fixed". Owner round 13 (pane
management as a pre-release baseline, file preview as spec 022, reserved keys) arrived during the
work and was applied before this pass.

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| I1 | Inconsistency | HIGH | spec FR-040 vs contracts/platform.md `windowing::hotkey` step 4 | Spec said quake stays off for the whole run after a failed registration; the platform contract retries at every foreground change (needed anyway for pass-through re-registration) | Fixed: FR-040 and research R14 now say one notice per run, retry on foreground change |
| I2 | Inconsistency | MEDIUM | spec Edge Cases "Second copy" vs data-model WindowLock | Spec had the second copy show the "key taken" notice; data model suppresses it (the first copy owns the key) | Fixed: the second copy registers nothing and shows no notice; quickstart §7.8 now tests the conflict with Windows Terminal's Win+` |
| I3 | Inconsistency | LOW | spec Context "research R12" | Wrong research reference for macOS/Linux | Fixed: R16 |
| C1 | Coverage | MEDIUM | spec FR-019 | No task said macOS/Linux title-bar behaviour must survive | Fixed: T014 keeps gpui-kit `TitleBar` explicitly for FR-019 |
| U1 | Underspecification | MEDIUM | spec Edge Cases (first draft) | "Escape or right-click cancels the drag" had no design or task | Fixed during specify: removed (GPUI's drag ends on mouse-up; no cancel gesture is promised) |
| U2 | Underspecification | MEDIUM | research R1, T010 | Opening hidden and activating once (no maximize flash) is unverified on Windows | Accepted with fallback (`show: true`) recorded in research R1 and T010; owner check quickstart §2.1–2.2 |
| U3 | Underspecification | MEDIUM | research R15, T045 | `SetWindowRgn` over a DirectComposition swap chain is unverified | Accepted: fallback = no animation (FR-038 still met for "instant when animations are off"; SC-007 timing unaffected) |
| U4 | Underspecification | MEDIUM | data-model PanelSide, T003 | Sidebar/explorer width and collapsed fields come from the round 13 fix, not merged yet | T003 re-checks names after the baseline lands and updates data-model.md |
| D1 | Dependency | MEDIUM | tasks T024–T042 | US4–US5 depend on the round 13 header drag and on 020's edits to `workspace.rs` | T003 blocks them; implementation starts after the release and the pane fix (tasks header) |
| A1 | Constitution V | MEDIUM | plan Complexity Tracking | UI behaviour is verified by the owner, not by GPUI headless tests | Justified in Complexity Tracking (GPUI cannot build or run on the VPS; headless context lacks window moves, displays, hit tests, hotkeys); all branching logic is in `windowing` with unit tests |
| R1 | Risk | MEDIUM | research R3 | The cause of today's title-bar problems (children inside the caption hit test) is inferred from code, not observed | Owner check quickstart §3.6; the fix (occlusion) is small and local |
| R2 | Risk | MEDIUM | research R12, T033 | Moving live terminal entities relies on rebinding every window-bound hook; a missed hook would act on the old window | T033 lists the hooks found (`terminal/state.rs:209`, `ui/pane.rs:211-309`); T049 review; quickstart §6.1 (focus, output, scrolling after move) |
| R3 | Risk | LOW | research R14 | Foreground activation after the hotkey may be refused by Windows when an elevated program is in front | Documented as a known Windows limit (spec Edge Cases, WT #8888); `AttachThreadInput` fallback |
| S1 | Scope | LOW | spec Clarifications Q2 | "A tab with its panes" read as one card; group tear-off excluded | Listed for the owner (below) |
| T1 | Terminology | LOW | spec "card" vs owner "karta/tab" | Divider's vocabulary (DESIGN.md: one title-bar tab per card) used throughout | Accepted |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T006, T009, T011 |
| FR-002 | T010, T012, T028 |
| FR-003 | T004, T008 |
| FR-004 | T008, T010 |
| FR-005 | T008, T012 |
| FR-006 | T008, T010 |
| FR-007 | T009 |
| FR-008 | T008, T009 |
| FR-009 | T006, T011 |
| FR-010 | T007, T012 |
| FR-011 | T012 |
| FR-012 | T014 |
| FR-013 | T014 |
| FR-014 | T014 |
| FR-015 | T015 |
| FR-016 | T014 (native, no code) |
| FR-017 | T014, T016 |
| FR-018 | T010 |
| FR-019 | T014 |
| FR-020 | T017, T018 |
| FR-021 | T017, T019 |
| FR-022 | — (nothing to build; verified by absence) |
| FR-023 | T017, T025, T026 |
| FR-024 | T020, T021, T022, T030 |
| FR-025 | T019, T027, T028 |
| FR-026 | T024 |
| FR-027 | T029, T046 |
| FR-028 | T013, T028 |
| FR-029 | T023 |
| FR-030 | T031, T034, T039 |
| FR-031 | T032, T034, T035, T036 |
| FR-032 | T033, T036, T037, T038 |
| FR-033 | T031, T039, T040 |
| FR-034 | T040 |
| FR-035 | T042, T045, T046 |
| FR-036 | T045 |
| FR-037 | T045 |
| FR-038 | T042, T044, T045 |
| FR-039 | T041, T042, T043 |
| FR-040 | T043, T046 |
| FR-041 | T043, T046 |
| SC-001 | T008–T012, T051 |
| SC-002 | T008 (≥ 40-case matrix) |
| SC-003 | T014, T015, T051 |
| SC-004 | T018, T019, T051 |
| SC-005 | T020–T026, T051 |
| SC-006 | T033, T036, T037, T051 |
| SC-007 | T042–T046, T051 |
| SC-008 | T028, T029, T051 |

## Constrained-field coverage

| Field | Canonical location | Implementing tasks | Notes |
|---|---|---|---|
| `Monitor.*` | data-model.md Monitor | T004 | one primary enforced |
| `WindowsFile.version/windows/quake` | WindowsFile | T006 | limits 16, unique ids |
| `WindowRecord.*` | WindowRecord | T006, T019 (`focus_mode`), T027 (`sidebar`, `explorer`, `focused`) | |
| `Placement.*` | Placement | T008, T009 | ±1 lp bounds match, min size |
| `PanelSide.width/collapsed` | PanelSide | T006, T027 | names re-checked in T003 |
| `ExplorerRecord.*` | ExplorerRecord | T006, T027, T038 | |
| `LayoutNode.*` | LayoutNode | T005, T027, T028 | depth ≤ 8, leaves ≤ 32 |
| `CardRef.terminal/editor` | CardRef | T005, T027 | files ≤ 64 |
| `QuakeRecord.height/window` | QuakeRecord | T006, T042, T045 | 0.2–0.9 |
| `QuakeSettings.hotkey/pass_through` | QuakeSettings | T041, T042 | ≤ 32 entries |
| `TearOff.source/card/hover` | TearOff | T031, T034 | |

No task restates a constraint that contradicts data-model.md.

## Constitution alignment

All gates pass (plan.md table); one justified deviation (A1). No protocol change, so principle II
needs no version bump; principle VII satisfied by the two platform modules (T049 checks it).

## Unmapped tasks

T001–T003 (setup), T016 and T047 (DESIGN.md), T048 (ADR / research update), T049 (seam review),
T050 (gate), T051 (owner acceptance) — all cross-cutting by design.

## Metrics

- Functional requirements: 41; success criteria: 8
- Tasks: 51 (Setup 3, Foundational 4, US1 6, US2 3, US3 3, US4 11, US5 10, US6 6, Polish 5)
- Coverage: 41/41 FR with a task or explicitly nothing to build (FR-016 native, FR-022 absence);
  8/8 SC
- Ambiguities open: 0; duplications: 0; CRITICAL: 0; HIGH: 1 (fixed)

## Next actions

- No CRITICAL issues. Implementation may start after the 020 release and the round 13 pane fix,
  beginning with T003 (baseline re-check) and the MVP (Phases 1–3).
- For the owner (through the integrator): the open items below.

## Open for the owner

1. X with several windows closes only that window (quit on the last) — confirm, or "X always quits".
2. Tear-off moves one card; tearing off a split group of cards (Windows Terminal-style "tab with
   panes") is not included — ask if wanted.
3. Ctrl+` is released while VS Code is in front; other programs to add to the pass-through list?
4. The quake window has its own layout and does not auto-hide on focus loss — confirm.
5. Editor cards now reopen after a restart (files only, no unsaved text), reversing ADR-029's
   "no tab restore" — confirm.
6. Alt+Space no longer reaches terminal programs on Windows (it opens the system menu) — confirm.
