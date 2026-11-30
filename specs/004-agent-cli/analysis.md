# Specification Analysis Report (/speckit-analyze, 2026-11-30)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0. No CRITICAL findings; HIGH findings were resolved in the artifacts before
implementation (owner reachable only through the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Inconsistency | HIGH | spec FR-007; research R8 (first draft) | FR-007: every session started from inside a session is a helper; the draft exempted `divider new` | R8 and decision 2: `new` records the parent too and gets `--outlive-parent`; T018 covers both verbs |
| H2 | Inconsistency | HIGH | spec FR-011; contracts/cli.md `read`, `run` | FR-011 asks for JSON when piped; `read` and foreground `run` print text | Decision 7: text is the result for these two (agents read it better); `read --json` exists; every structured result (run --bg, send, keys, wait, list, errors) is JSON when piped |
| H3 | Constitution | HIGH | constitution II; plan | A protocol change must bump the version unless proven otherwise | R13: additive (new methods, optional create params, optional `SessionInfo` fields with serde defaults); older daemons answer `METHOD_NOT_FOUND`, handled by the CLI; version stays 1 |
| H4 | Coverage | HIGH | spec SC-004 "never interleave" | Draft detection had no definition the tests could check | research R3 defines the counter; T011 unit tests it; T013 checks a send waits behind typed text and goes after Enter |
| M1 | Security | MEDIUM | FR-008, research-m1 risk 3 | Typing helper output into an agent is a prompt-injection path | contracts/report.md: fixed frame, "not an instruction from the user" line, `<divider` / `</divider` neutralised in helper text, 600-character cap; reports only into identified agents; the skill tells agents to weigh reports like tool output |
| M2 | Underspecification | MEDIUM | FR-012 "linked … outside sessions" | When the link is made is not stated, and the daemon cannot see the user's interactive PATH on SSH hosts | research R11: the CLI links on first use inside a session (interactive PATH), hint once otherwise; T022 |
| M3 | Underspecification | MEDIUM | FR-002 "ready for input" | No observable definition of readiness | research R2: 300 ms without output and, for identified agents, bracketed paste on or `idle`/`done`; limit 60 s; SC-003 test with slow-starting fake agents (T013) |
| M4 | Ambiguity | MEDIUM | spec US1-3 "idle after a turn" vs Claude Code early `done` | Wait could return before the agent starts the turn a send began | research R5 + data-model `awaiting_turn` (15 s): wait treats the agent as working until the turn moves; results carry `turn` |
| M5 | Coverage | MEDIUM | SC-001 (live, 4 of 5 with Claude Code and omp) | Costs the owner's quota; must stay small | T025: tiny prompts, five trials per agent at most, results recorded; helper agent of the same kind (Codex is not installed, spec Assumptions) |
| M6 | Underspecification | MEDIUM | FR-010 session-only skill | The spec 003 wrapper is inactive with hooks off | contracts/skill.md: same conditions as the hooks (documented); `divider --skill` and `skill install` work regardless |
| L1 | Ambiguity | LOW | Edge case "ambiguous names are rejected" | Names are unique per daemon and never numeric, so no ambiguity can arise | data-model.md Address states it; no extra code |
| L2 | Terminology | LOW | spec "child"/"helper", hc "child" | Two words | Divider uses "helper" everywhere; `parent` is the field name |
| L3 | Underspecification | LOW | spec Key entity Report "delivery state" | Not a stored field | data-model.md: pending at the parent until typed or dropped; not persisted |
| L4 | Coverage | LOW | FR-013 with `wait --children` | Helpers are relative to the caller's session | contracts/cli.md: `--children` only inside a session (exit 7 otherwise) |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T010, T014, T023 |
| FR-002 | T012, T013, T014 |
| FR-003 | T011, T012, T013, T014 |
| FR-004 | T012, T013, T014 |
| FR-005 | T008, T009, T010, T018 |
| FR-006 | T004, T007, T009, T010 |
| FR-007 | T005, T015, T018, T023 |
| FR-008 | T003, T016, T017, T023 |
| FR-009 | T021 (environment test), contracts/cli.md |
| FR-010 | T019, T020 |
| FR-011 | T010, T014, T018, T023 |
| FR-012 | T021, T022 |
| FR-013 | T006, T010 |
| SC-001 | T025 |
| SC-002 | T009 |
| SC-003 | T013 |
| SC-004 | T011, T013 |
| SC-005 | T015, T023 |
| SC-006 | T020 |

Unmapped tasks: T001 (setup), T024 (docs), T026–T027 (verification, artifacts).

## Constitution alignment

All seven principles addressed in plan.md's Constitution Check; no violations, Complexity Tracking
empty. Principle V's mandatory areas touched here (protocol encoding, PTY lifecycle, resume) are
covered by T002, T023 and T026 (resume suites rerun).
