# Specification Analysis Report (/speckit-analyze, 2026-12-01)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0. No CRITICAL findings. HIGH findings were resolved in the artifacts before
implementation (owner reachable only through the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Coverage | HIGH | spec FR-007 "works with cmd or PowerShell as the server's default shell"; tasks T024–T026 | The Windows bootstrap cannot run on the VPS; only its encoding was tested at first | T026 adds a fake-`ssh` test that plays the Windows side of the conversation (request with `files`, exact payload bytes, PROXY) and the fallback decisions; quickstart §3.4 row 4 runs both default shells on the PC |
| H2 | Security | HIGH | spec FR-008/SC-005; plan R1/R2 | A same-user unelevated process could open an elevated pipe if only the DACL guarded it, or squat a pipe name before the daemon | contracts/endpoint.md: High mandatory label (no-write-up/no-read-up) on elevated pipes, `first_pipe_instance`, explicit owner, and a client-side server identity check (same SID, same elevation); T006 |
| H3 | Inconsistency | HIGH | plan constraint "desktop must not depend on divider-core" vs one endpoint module | Endpoint client code would have been needed in `divider-client` too | `Client::connect_with(Dial)` (contracts/client-api.md, T009): the client library has no endpoint code; callers pass a closure over `divider_core::ipc::connect` |
| M1 | Coverage | MEDIUM | SC-001 "spec 002 suite adapted to Windows passes" | The e2e suite runs on Linux only | quickstart §3.1 rows 2–4 (10 trials, exact reattach) are the Windows adaptation; Unix suites gate regressions (T010, T030) |
| M2 | Ambiguity | MEDIUM | spec edge case "Ctrl+Break reaches the right process tree" | No VT encoding for Ctrl+Break | contracts/sessions.md: `divider keys … ctrl+break` sends the win32-input-mode sequence ConPTY understands [inference]; quickstart §3.2 row 3 |
| M3 | Coverage | MEDIUM | US2 AS3 Claude Code status | Spec 003's `claude` wrapper is a POSIX script | research R13: argv injection, PowerShell function, bash function; T023 tests each on Linux; quickstart §3.3 |
| M4 | Underspecification | MEDIUM | spec edge case "programs that need a real console window" | No task | Documented limitation: such programs run inside ConPTY (OpenConsole); differences are reported by the owner in quickstart §3.2 row 1 notes; no code |
| M5 | Coverage | MEDIUM | spec edge case "Defender/SmartScreen" | No detection possible on the VPS | contracts/bootstrap-windows.md "Daemon start": timeout message names quarantine; local install writes bytes (no Mark-of-the-Web); quickstart §3.7 |
| L1 | Inconsistency | LOW | docs/research-local-host.md §1 (daemon WMI fallback) vs research R4 | WMI launcher not built | R4 records why (no known client inside a non-breakaway job) as a risk |
| L2 | Terminology | LOW | `Paths::socket` holds a pipe name on Windows | Name kept to avoid churn | data-model.md and contracts/endpoint.md define it as "the endpoint" |
| L3 | Coverage | LOW | spec "Windows on ARM: arm64 build" | Depends on VPS disk | T031 builds arm64 when it fits; otherwise the x64 bundle is the arm64 fallback (R7) and the gap is reported |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T004–T008, T017, T018 |
| FR-002 | T007, T014 |
| FR-003 | T001, T011, T013 |
| FR-004 | T020 |
| FR-005 | T012, T013, T021 |
| FR-006 | T019 |
| FR-007 | T016, T024–T026 |
| FR-008 | T005, T006, T027, T028 |
| FR-009 | T017, T018 |
| SC-001, SC-002 | quickstart §3.1; T013, T020 |
| SC-003 | quickstart §3.2 |
| SC-004 | quickstart §3.4; T026 |
| SC-005 | T006, T027; quickstart §3.5 |
| SC-006 | T012; quickstart §3.6 |

Constitution: no violations (plan.md Constitution Check). Unmapped tasks: T001 (packaging), T029–T032
(polish).
