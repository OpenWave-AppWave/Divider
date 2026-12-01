# Specification Analysis Report (/speckit-analyze, 2026-11-30)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/desktop-ui.md,
quickstart.md), constitution v1.1.0, direction contract, approved mocks. No CRITICAL findings; both
HIGH findings were resolved in the artifacts before implementation (owner reachable only through
the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Coverage | HIGH | spec US1 AS4 ("done mark fades to idle when viewed") | The desktop never calls `Attachment::set_focused`, so the daemon never marks a done session seen; no task covered it | T008 adds a focus sender to `RemoteSource` (pump → `set_focused`); T012 reports the focused pane of the active window |
| H2 | Coverage | HIGH | spec SC-005 (frame budget unchanged) | The new sidebar animation, watchers and cell contrast check could add per-frame work; no task bounded it and the VPS cannot run the benchmark | T011: no watchers and no animation in `--bench`; R6: default-coloured runs skip the contrast check; plan: animation ≤ 24 fps confined to the sidebar view; quickstart §3.4 asks the owner to rerun `--bench` |
| M1 | Inconsistency | MEDIUM | spec FR-002 "across hosts" vs research R9 | Sidebar shows hosts the window is connected to, not every `~/.ssh/config` entry | R9: auto-connecting every host would fire password/2FA prompts at start; hosts join when a pane opens on them |
| M2 | Inconsistency | MEDIUM | direction contract "292 px sidebar" vs approved mock (300) | Width | The owner approved the mock after the contract; contract/desktop-ui.md uses 300 |
| M3 | Constitution | MEDIUM | Principle V (GPUI headless tests) | Not possible on the dev server | Justified in plan Complexity Tracking; logic host-tested, views verified by owner captures |
| M4 | Coverage | MEDIUM | SC-001, SC-003, SC-004, SC-006 | Human / owner measures | quickstart §2 (capture set, timed < 2 min) feeds the integrator's finish review; SC-001 viewer test needs the owner's own viewers |
| M5 | Ambiguity | MEDIUM | spec FR-003 "contrast floor" + mock faint `#5f6780`, recency alpha 0.45 | The mock's faint text and dimmed names fail 4.5:1 on glass | R1 lifts muted/red where needed and limits faint to non-text; R8 dims names only down to the 4.5:1 floor |
| L1 | Terminology | LOW | spec "taskbar/window badge" vs R12 | Title count, not an overlay icon | R12 records the choice (FR-011 allows either) |
| L2 | Inconsistency | LOW | AGENTS.md "DESIGN.md — Pryzmat" | Stale after the rewrite | T021 updates AGENTS.md and adds an ADR |
| L3 | Underspecification | LOW | Ctrl K inside terminals | Global binding takes readline's kill-line | R11 records the trade |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T003, T005, T009, T010 |
| FR-002 | T007, T010, T011 |
| FR-003 | T004, T005, T016 |
| FR-004 | T004, T015, T016 |
| FR-005 | T005, T010, T011, T012, T016, T017, T018 |
| FR-006 | T005, T018 |
| FR-007 | T013, T014 |
| FR-008 | T001 |
| FR-009 | T002, T019, T020 (mocks approved before this plan) |
| FR-010 | T021 |
| FR-011 | T007, T011 |
| SC-002 | T004, T013 |
| SC-005 | T011, T014, T023 + owner `--bench` |
| SC-006 | T019, T020, quickstart §2 |

Unmapped tasks: none. Constitution gates: pass (one justified deviation, M3).
