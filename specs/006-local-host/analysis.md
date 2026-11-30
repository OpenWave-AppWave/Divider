# Specification Analysis Report (/speckit-analyze, 2026-11-30)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0. No CRITICAL findings; the HIGH finding was resolved in the artifacts before
implementation (owner reachable only through the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Coverage | HIGH | spec SC-002 | No task measured local session-open time | T009 now times a warm and a cold local session open against the SC-002 bounds |
| M1 | Inconsistency | MEDIUM | decisions round 7 #2 ("keeper started by the daemon") vs research R9 (started by the Windows client) | Who starts the keeper | R9 explains: only a Windows-side `CreateProcess` can give breakaway flags; the lifetime decision runs in the distro next to the daemon (`divider keep`), which keeps the owner's intent (no `.wslconfig`, alive while sessions run) |
| M2 | Coverage | MEDIUM | SC-001 "spec 002 suite passes against the local host" | The SSH-specific cases (host keys, passwords, askpass, linger offer, unsupported platform via fake `uname`) do not apply locally | T009 reruns every case that applies: install once, concurrency, transport kill → resume, exact reattach (6 + 100 cycles), lost sessions, status feed, hooks |
| M3 | Coverage | MEDIUM | SC-003/SC-004/SC-005 | WSL timing and throughput cannot run on the Linux VPS | quickstart §4 rows 2–4 and 8 give the owner's procedure; the transport logic is tested against a fake `wsl.exe` (T014) |
| L1 | Inconsistency | LOW | decisions round 6 #5 ("one-shot ConPTY panes removed") vs spec FR-007 (PowerShell pane MAY remain until 007) | Desktop Windows pane | The later spec (and round 7's split) wins: the pane stays, labelled not persistent |
| L2 | Coverage | LOW | Edge case macOS privacy prompts | Not testable on the VPS | quickstart §3 row 6 asks the owner to note the attributed app |
| L3 | Terminology | LOW | spec "WSL bridge" vs contracts "WSL transport" | Same thing | contracts use "transport"; the bridge is `wsl.exe` |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T004, T005, T007, T009 |
| FR-002 | T008, T009 |
| FR-003 | T002, T010, T014 |
| FR-004 | T005, T006, T011, T014 |
| FR-005 | T012, T013, T014, T015 |
| FR-006 | T002, T016, T017, T018 |
| FR-007 | T019, T020, T021 |
| FR-008 | T004, T009 |
| FR-009 | T011, T017, T021 |
| SC-001 | T009 |
| SC-002 | T009 |
| SC-003–SC-005 | quickstart §4 (owner) |
| SC-006 | T011, T012 (no config access), quickstart §4 row 11 |

Constitution: no violations (plan Constitution Check). Unmapped tasks: T001 (setup), T022–T024
(polish). Ambiguities left: none blocking.
