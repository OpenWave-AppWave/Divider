# Specification Analysis Report (/speckit-analyze, 2026-12-01)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0. No CRITICAL findings. HIGH findings were resolved in the artifacts before
implementation (owner reachable only through the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Constitution / decision conflict | HIGH | brief ("omp `omp usage --json` ≤ every 5 min") vs round 11 #4, research R6 | Verified on the VPS: omp's live Anthropic report comes from `api.anthropic.com/api/oauth/usage`; Divider polling `omp usage --json` would make Divider trigger the forbidden endpoint | FR-007; contracts/sources.md: live probe only `--provider <non-Anthropic>`, Anthropic via `omp usage --history` (local, verified offline); T016 test asserts the argv |
| H2 | Security | HIGH | research (`~/.claude.json` `oauthAccount` suggestion) vs FR-008 | That file is not a settings file and may hold a Console API key | Identity from `claude auth status --json` (verified: no token in output); `~/.claude.json` on the never-read list; T013, T036 |
| H3 | Inconsistency | HIGH | spec US2 / FR-010 ("marked as API-price estimate") vs contracts/ui.md row text | The row showed only `≈$1.20`; the API-price mark lived only in a tooltip, so the decision's "marked" was not visible | `*` mark on rows and TUI titles plus a visible legend line; spec US2 test, ui.md, data-model `Row.usage`, research R13; T019, T026, T033 |
| H4 | Inconsistency | HIGH | spec US3 AS3 vs contracts/claude-statusline.md | AS3 claimed token counts continue for sessions started without hooks; without hooks Divider learns no transcript path | AS3 split: switch off → tokens via `divider hook claude` reports; no hooks → no usage for that session |
| H5 | Ambiguity | HIGH | spec FR-006 / US1 AS3 ("signed in") | Being "signed in" cannot be checked without reading credentials | Condition is "tool used on that host within 7 days" (session files), contracts/sources.md "Due"; T017 |
| H6 | Ambiguity | HIGH | spec FR-012 ("not computed") vs FR-021 | Session totals are computed for live agent sessions regardless of subscribers | FR-012 now: not pushed without the flag, probes not run without a watcher |
| H7 | Performance | HIGH | contracts/claude-statusline.md "exits ≤ 500 ms after" vs SC-003 (≤ 50 ms p95) | Holding stdout open while waiting for the report could delay Claude Code's status line | stdout closed when the owner's command closes it; 500 ms only as the cap for a slow daemon; T030 measures p95 |
| M1 | Underspecification | MEDIUM | omp history entries lack `orgId` (verified) | Could not produce the org+email key | Email-only identity row (research R8), joined/folded into the org account on the host; duplicate chip across hosts accepted over a wrong merge |
| M2 | Coverage | MEDIUM | Codex rollout limits before the app-server identity is known | Windows without an account key | Provisional `merge: host` account per `CODEX_HOME`, rekeyed on `account/read` (same rule as Claude, contracts/rpc.md effects; T005, T014, T015) |
| M3 | Underspecification | MEDIUM | `AccountUsage.scope` vs `LimitWindow.scope` | Same name, two meanings | Account field renamed `merge` everywhere |
| M4 | Unverified input | MEDIUM | Codex rollout/app-server shapes, Gemini chat files | Not installed on the VPS | T002 builds fixtures from pinned upstream types; Gemini parser dropped if the format is absent (T024); owner check in quickstart §5.3 |
| M5 | Unverified input | MEDIUM | Windows shell for the owner's status line command | Claude Code's exact choice for status lines on Windows unknown | Git Bash → cmd fallback in contracts/claude-statusline.md; owner verifies in quickstart §3.4 (T040) |
| M6 | Coverage | MEDIUM | SC-005 is a 24 h measure | No 24 h real run planned | Fake-clock 24 h simulation (T017) + 30 min live count (T039) |
| M7 | Underspecification | MEDIUM | Owner's `padding`/`refreshInterval`, empty status line row | Visible differences from running without Divider | Recorded as limits in contracts/claude-statusline.md and research R2; switch available |
| L1 | Constitution | LOW | Workflow "ask the owner ≥ 3 questions" | Owner unreachable | Round 11 #3–#5 are the three answers for this feature; remaining choices in research "Decisions taken while the owner was away" |
| L2 | Constitution | LOW | Principle II "version bump" | Additions without a version bump | Spec 009 capability rule (`usage`); compatibility section in contracts/rpc.md |
| L3 | Terminology | LOW | brief "account chips" vs ui.md "Limits block" | Two names | The block holds one chip (line) per account; both terms used consistently in ui.md |
| L4 | Dependency | LOW | 010 `SessionInfo.keys`, 011 watch set not merged | Optional inputs | plan.md "Dependencies" gives the behaviour without them; T001 records state |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T005, T009, T012 |
| FR-002 | T027, T028, T030 |
| FR-003 | T004, T027, T030 |
| FR-004 | T021, T022, T023, T024, T025 |
| FR-005 | T014 |
| FR-006 | T015, T016, T017 |
| FR-007 | T016, T036 |
| FR-008 | T007, T013, T036 |
| FR-009 | T005, T013, T015, T016 |
| FR-010 | T006, T025, T026, T031, T033 |
| FR-011 | T003, T009, T010 |
| FR-012 | T009, T017 |
| FR-013 | T011, T018 |
| FR-014 | T018, T019, T020 |
| FR-015 | T026 |
| FR-016 | T033 |
| FR-017 | T031, T032 |
| FR-018 | T019, T026, T033 (no colour/notification paths; snapshot tests) |
| FR-019 | T005, T008, T035 |
| FR-020 | T034 |
| FR-021 | T007, T025 |
| SC-001 | T030, T039 |
| SC-002 | T021, T022, T023, T024 |
| SC-003 | T030 |
| SC-004 | T011 |
| SC-005 | T017, T039 |
| SC-006 | T007, T036 |
| SC-007 | T031 |
| SC-008 | T032 |

Unmapped tasks: T001 (preconditions), T002 (fixtures), T037 (docs), T038 (gates, artifacts),
T040 (owner verification).

## Metrics

21 functional requirements, 8 success criteria, 40 tasks; every requirement and criterion has at
least one task; 0 CRITICAL, 7 HIGH (resolved), 7 MEDIUM, 4 LOW.
