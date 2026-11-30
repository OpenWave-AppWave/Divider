# Specification Analysis Report (/speckit-analyze, 2026-11-30)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.0.0. Read-only analysis; remediations for CRITICAL/HIGH were applied before
implementation (owner away — see research.md "Decisions taken while the owner was away").

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| C1 | Constitution | CRITICAL | constitution V; plan.md | "UI is verified by GPUI headless integration tests" — none planned; GPUI cannot build for Linux on the VPS and Windows binaries cannot run there | Justified in plan.md Complexity Tracking; UI-independent logic extracted into tested pure modules; manual verification in quickstart.md |
| C2 | Coverage | HIGH | spec FR-007(a), US1-1, SC-003 | Remote source, 3 s connect and echo latency have no implementing task | By the clarification, the remote pane comes from spec 002's client; tasks.md states it, contracts/byte-source.md defines the seam, report lists SC-003 as manual |
| C3 | Coverage | MEDIUM | FR-003, FR-004 | Keyboard/mouse encoding and resize propagation had no explicit task (inherited from the port) | Added T016a (ported engine/core tests kept green) and FR-004 to T012 |
| C4 | Coverage | MEDIUM | spec Edge Cases | Invalid UTF-8, very long lines and unsupported sequences not exercised | Added to the `unicode` workload (T017), digest-checked in the benchmark |
| C5 | Coverage | MEDIUM | FR-008 "keystroke echo latency" | Not measurable without a remote echo path | Manual item SC-003 in the report (contracts/bench-report.md) |
| A1 | Ambiguity | MEDIUM | SC-001 "output flood", SC-004 "dropped frames", SC-006 "CPU" | Metric definitions | Defined in research.md R5/R6 and contracts/bench-report.md (decisions 3–5) |
| A2 | Ambiguity | LOW | US3-5 "title bar holds the dock tabs" | Dock tab groups cannot be hoisted into the title bar | Title-bar tabs are workspace tabs (decision 1) |
| I1 | Inconsistency | LOW | constitution VI (120 Hz) vs spec (144 Hz) | Different budgets | Spec is stricter; plan notes it; no change |
| T1 | Terminology | LOW | data-model.md "Workspace" | Not a spec entity | Introduced by decision 1; defined in data-model.md |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T006, T016a, T017 (digests) |
| FR-002 | T012, T014 |
| FR-003 | T006, T016a |
| FR-004 | T006, T012 |
| FR-005 | T013 |
| FR-006 | T025 |
| FR-007 | T008 (b), T028 (c); (a) spec 002 |
| FR-008 | T019–T022 |
| FR-009 | T017, T022 |
| FR-010 | T002, T023, T024 |
| FR-011 | T004, T007, T010, T026 |
| FR-012 | T027 |
| FR-013 | T003, T030 |
| FR-014 | T005 |

Metrics: 14 functional requirements, 14 covered (FR-007a deferred by clarification);
33 tasks; 1 critical (justified), 1 high (resolved by scope note), 0 unresolved.
