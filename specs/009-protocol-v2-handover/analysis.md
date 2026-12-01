# Specification Analysis Report (/speckit-analyze, 2026-12-01)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0. No CRITICAL findings. HIGH findings were resolved in the artifacts before
implementation (owner reachable only through the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Inconsistency | HIGH | spec FR-019, US3 AS5 vs contracts/streams.md "Closing" | Spec closed a stream on frames for an unknown id; the contract ignores them (a CANCEL at Control priority can overtake Bulk data, so such frames are normal) | Spec FR-019 and US3 AS5 now say "ignored"; violations on a known stream still close it |
| H2 | Coverage | HIGH | SC-002 (handover < 3 s, 10 busy sessions) | No task measured it | T019 measures with 10 busy sessions, asserts in optimised builds (debug builds hash and restore slowly, as in spec 002's SC-004 practice) |
| H3 | Ambiguity | HIGH | brief "old daemon exits" vs research R1 (exec keeps the pid) | The same process continues as the new build | research R1 + "Decisions taken during implementation" §1: the criterion is "no process of the old build remains" (`/proc/<pid>/exe` is the new build, old instance not reported, old pid file gone); T019 asserts exactly that |
| H4 | Coverage | HIGH | FR-007 "no new daemon of a handed-over build may start" | Not tested | T019: after the handover a build-1 proxy (and a build-1 `divider` inside a session) reaches the new daemon; the old instance lock stays held (T014) |
| M1 | Underspecification | MEDIUM | spec edge case "session being ended" | Dying sessions are not in the session map | data-model `Daemon.dying`; T014 freezes (kills) them |
| M2 | Coverage | MEDIUM | SC-007 Windows | Relay verified on Linux only | T024 (in-process, same code on Windows), xwin clippy, quickstart §3 on the owner's PC |
| M3 | Underspecification | MEDIUM | FR-008 retries | Retrying `wait` restarts its timeout | contracts/handover.md "Guarantees"; acceptable (a wait is idempotent) |
| M4 | Coverage | MEDIUM | macOS exec/memory file | Cannot run on the VPS | compile in T030 (artifacts); quickstart §4 on the owner's Mac; plan Risks 1 |
| L1 | Terminology | LOW | "instance" vs "build" | Spec uses build, contracts use instance | data-model defines instance = `<version>-<sha16>` of a build |
| L2 | Constitution | LOW | AGENTS.md "ask the owner ≥ 3 questions" | Owner unreachable | Clarifications session answered from round 9 + conservative defaults, recorded in spec and research |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T014, T016, T019 |
| FR-002 | T010, T012, T013, T019 |
| FR-003 | T011, T012, T019 |
| FR-004 | T012, T013, T019 |
| FR-005 | T011, T012, T019 |
| FR-006 | T006, T019 |
| FR-007 | T014, T019 |
| FR-008 | T012, T017 |
| FR-009 | T013, T014, T021 |
| FR-010 | T016, T021 |
| FR-011 | T014, T018 |
| FR-012–FR-014 | T022–T025 |
| FR-015–FR-019 | T002, T003, T007–T009 |
| FR-020–FR-022 | T004–T006, T026, T027 |
| SC-001 | T019, T020 |
| SC-002 | T019 |
| SC-003 | T019 (ignored) |
| SC-004, SC-005 | T009 |
| SC-006 | T026, T029 |
| SC-007 | T024, T025 |

Unmapped tasks: T001 (setup check), T027–T030 (polish, verification, artifacts).

## Constitution alignment

No violation. Complexity Tracking in plan.md justifies the relay and the stoppable reader.
