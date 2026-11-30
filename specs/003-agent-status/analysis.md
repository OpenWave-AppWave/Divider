# Specification Analysis Report (/speckit-analyze, 2026-11-30)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.0.0. No CRITICAL findings; HIGH findings were resolved in the artifacts before
implementation (owner reachable only through the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Constitution | HIGH | constitution II; plan | A protocol change must bump the version "unless proven otherwise" | research.md R10 proves the change additive (new methods/notifications, optional fields, unknown-field tolerance on both sides); version stays 1; compatibility note in contracts/status-rpc.md |
| H2 | Coverage | HIGH | spec SC-006 (memory) | No task checked the 1 MB per-session bound | T004 now asserts 256 maximum-size records stay under 1 MiB |
| H3 | Underspecification | HIGH | FR-007 "typed in its shell" | A PATH prepend alone is defeated by startup files that prepend `~/.local/bin` (observed on this VPS) | research.md R9: exported bash function `BASH_FUNC_claude%%` plus argv injection for an absolute-path session program; zsh/fish limitation recorded (decision 5) |
| M1 | Coverage | MEDIUM | FR-013 | Environment had no test | T008 reads the session environment back |
| M2 | Coverage | MEDIUM | Edge case "agent killed by signal mid-turn" | No explicit test | T010 adds it |
| M3 | Coverage | MEDIUM | FR-010 (desktop focus) | The desktop does not set focus yet | Protocol (`session.focus`) and client API (`set_focused`) delivered; the desktop/TUI wire it in their specs (spec Assumptions: 005, M2); CLI attach sets it |
| M4 | Ambiguity | MEDIUM | SC-005 "recorded Gemini CLI sessions" | Gemini CLI is not installed or logged in here and live runs are approved only for claude/omp | Synthesized annotated screens from herdr's maintained manifests (research.md "Recorded streams"); flagged as a risk in the final report |
| M5 | Ambiguity | MEDIUM | SC-006 "5 % CPU" | Base unspecified | research.md R8: scanner cost relative to the emulator on the same bytes, measured in release mode |
| L1 | Inconsistency | LOW | plan (toml 0.8) vs lockfile | `toml 1` is already locked for the desktop build | plan/T001 use `toml 1` without default features |
| L2 | Terminology | LOW | spec "inferred" vs contracts `source: "screen"` | Two words for one thing | contracts state `screen` = inferred; the CLI prints "(inferred)" |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T003, T004, T005, T009, T012 |
| FR-002 | T005, T009, T013 |
| FR-003 | T004, T006, T009, T010 |
| FR-004 | T002, T009, T015 |
| FR-005 | T007, T017, T018, T020 |
| FR-006 | T006 |
| FR-007 | T021–T025 |
| FR-008 | T006, T010 |
| FR-009 | T026, T027 |
| FR-010 | T011, T016 |
| FR-011 | T014, T030 |
| FR-012 | T015, T019 |
| FR-013 | T008 |
| SC-001 | T012, T029 |
| SC-002 | T013 |
| SC-003 | T020 |
| SC-004 | T014, T030 |
| SC-005 | T026 |
| SC-006 | T004, T005, T030 |
| SC-007 | T025, T029 |

All 13 FRs and 7 SCs have tasks; every task maps to a requirement or to verification/delivery.
Constitution gates (I–VII) pass per plan.md.
