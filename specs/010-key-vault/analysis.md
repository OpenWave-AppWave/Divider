# Specification Analysis Report (/speckit-analyze, 2026-12-01)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0. The owner is reachable only through the integrator, so CRITICAL and HIGH
findings were resolved in the artifacts directly; each resolution is listed.

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| C1 | Constitution | CRITICAL | constitution I; spec FR-009, plan | "A client MUST NOT substitute its own … credentials … for the host's": the client sends key values to host sessions | The owner accepted this exception (`docs/decisions.md` round 10, last line; round 10 #2); plan.md's Constitution Check and Complexity Tracking reference it, as Governance allows: keys are added only by explicit per-session choice, never replace host credentials, and are owned by the daemon once granted. ADR-021 records it (T044). No constitution amendment |
| C2 | Constitution | CRITICAL | constitution IV; data-model reserved names | "Divider MUST NOT proxy or store provider OAuth tokens": nothing stopped storing `CLAUDE_CODE_OAUTH_TOKEN` and proxying it | `CLAUDE_CODE_OAUTH_TOKEN` reserved (data-model.md Item.env, research decision 14); the plan's Principle IV row states it; T005 validates it |
| H1 | Correctness | HIGH | research R8, data-model CA.cert (first draft: 30 days) | A host daemon runs for months; an expiring CA would break every hidden key at once | CA valid 10 years; its key never leaves memory (research R8, decision 15) |
| H2 | Inconsistency | HIGH | research R8 / T019 (first draft) | Age-based cleanup of `~/.divider/run/vault/*.pem` could delete another daemon's live CA files and break its sessions | No age-based cleanup; each daemon deletes only its own files on clean exit (research R8, T019) |
| H3 | Security | HIGH | contracts/rpc.md, T023 | A malformed grant could come back in a serde error message (or a log line) with its value | T023: `session.create` errors never echo request text; marker-string test |
| H4 | Coverage | HIGH | spec FR-017, T022 | The upstream-certificate refusal path (the guard that keeps keys away from impostors) had no test | T022: wrong name, untrusted root and daemon-CA-issued upstream → 502, value never sent |
| H5 | Coverage | HIGH | spec FR-005 "move between projects" | No CLI or desktop surface moved a key between projects | contracts/cli.md `vault edit --move-to`, contracts/ui.md key editor project field; T016, T017 |
| H6 | Inconsistency | HIGH | data-model Audit entry.reason vs contracts/proxy.md | Data model listed `plain_http` (never produced) and missed `upstream_tls`, `limit` | data-model.md reasons aligned with contracts/proxy.md |
| M1 | Underspecification | MEDIUM | spec FR-020/FR-021 "owner's guide" | No artefact was named as the guide | FR-033: `divider vault --help` carries the limits; contracts/ui.md help panel texts; quickstart "Known limits"; ADR-021 (T044); T016 |
| M2 | Coverage | MEDIUM | spec FR-028 | `divider list` did not show keys | T031: keys column with env label |
| M3 | Coverage | MEDIUM | spec FR-024 | Nothing tested that grants survive the client disconnecting | T026: second connection after the creating CLI left |
| M4 | Ambiguity | MEDIUM | spec FR-033 "unlock-check" | Unclear command | FR-033 reworded to the commands of contracts/cli.md |
| M5 | Coverage | MEDIUM | spec FR-030 (client log) | Who emits client audit events was not assigned | T016, T017, T025 emit through T015; T016 test counts entries |
| M6 | Coverage | MEDIUM | spec FR-027 | Client-side capability gate had no test | T010 test against a fake `hello` |
| M7 | Coverage | MEDIUM | data-model constrained fields | `Vault.identities`, `Vault.projects`, `Project.id` and most Audit entry fields lacked `Entity.field` citations | T007, T013 cite them |
| M8 | Dependency | MEDIUM | research (first draft A1–A8) | The first draft assumed a generic section/veto handover API; spec 009 published exec-in-place with a memory-file header and inherited fds | contracts/handover.md rewritten to 009's published contract (P1–P9); refusal via new optional `capabilities` in `daemon.handover`; T003 re-checks at implementation; T033–T037 updated |
| H7 | Security | HIGH | 009 research R1 (macOS memory file in the run directory) vs spec FR-023/FR-026 | On macOS the handover state file is disk-backed; key values would touch the disk | The vault part goes into its own `shm_open` object on macOS (contracts/handover.md P4, T033); 009's agent was told; if 009 adopts `shm_open` the vault rides its file |
| H8 | Consistency | HIGH | spec FR-026 (first draft: 10 s drain) vs 009 SC-002 (handover < 3 s) | A 10 s drain contradicted 009's handover budget and would also cut tunnelled model traffic at every update | Inspected connections get 2 s; blind tunnels survive as inherited socket pairs (spec FR-026 and edge case, research R13, contracts/proxy.md, T034, T035) |
| L1 | Terminology | LOW | spec "allowed domains" vs data-model `inject.hosts` | Two words for one concept | The spec speaks to the owner (domains); the data model names the field; contracts say "host pattern" for the syntax. Left as is |
| L2 | Scope | LOW | SC-005 "under 30 seconds" | Owner-timed, not automated | quickstart step 2; T027 checks the one-dialog flow |
| L3 | Platform | LOW | SC-002 | Automated compatibility runs on Linux only; macOS is the owner's quickstart | Accepted; macOS gaps documented (research R8) |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T013, T016, T017 |
| FR-002 | T005, T013 |
| FR-003 | T013 |
| FR-004 | T013, T017, T040 |
| FR-005 | T013, T016, T017, T039 |
| FR-006 | T014, T016, T017 |
| FR-007 | T012, T013, T016, T040 |
| FR-008 | T013 |
| FR-009 | T025, T026, T027 |
| FR-010 | T005, T006, T023, T024 |
| FR-011 | T009 |
| FR-012 | T019, T021, T023, T024 |
| FR-013 | T021, T022 |
| FR-014 | T021, T022 |
| FR-015 | T021, T022 |
| FR-016 | T020, T021, T022 |
| FR-017 | T019, T021, T022 |
| FR-018 | T030 |
| FR-019 | T016, T017, T018, T031 |
| FR-020 | T016, T017, T044 |
| FR-021 | T016, T017, T044 |
| FR-022 | T016, T017, T044 |
| FR-023 | T004, T007, T008, T023, T026, T035, T046 |
| FR-024 | T026 |
| FR-025 | T032 |
| FR-026 | T033, T034, T035, T036 |
| FR-027 | T010, T011, T027 |
| FR-028 | T004, T023, T027, T031, T040 |
| FR-029 | T022, T037, T038, T039, T040 |
| FR-030 | T007, T015, T016, T021, T037 |
| FR-031 | T017, T027, T039 |
| FR-032 | T040, T041 |
| FR-033 | T016, T026, T038 |
| FR-034 | T013, T016, T017, T018 |
| SC-001 | T024, T026 |
| SC-002 | T028 |
| SC-003 | T013 |
| SC-004 | T035 |
| SC-005 | T027 (+ quickstart) |
| SC-006 | T020, T022 |
| SC-007 | T022, T037 |
| SC-008 | T022 |
| SC-009 | T013, T016 |

Unmapped tasks: T001–T003 (setup, 009 gate), T042–T046 (verification, size, docs, review).

## Constrained-field coverage

Every field with a rule in data-model.md is cited as `data-model.md Entity.field` by at least one
implementing task: Vault (T013), Identity (T013), ProjectEntry/Project/Location (T006, T013, T025),
Item (T005, T013, T025, T039), Grant (T004, T005, T009, T032, T033, T037), Session proxy (T021,
T034), Certificate authority (T019), Key badge (T004, T023), Audit entry (T007, T015), Import
entry (T014). No task restates a constraint that contradicts the data model.

## Metrics

- Functional requirements: 34; success criteria: 9; tasks: 46.
- Coverage: 43/43 requirements and criteria have ≥ 1 task (100%).
- Findings: 2 CRITICAL, 8 HIGH, 8 MEDIUM, 3 LOW — CRITICAL and HIGH resolved in the artifacts.

## Next actions

- Before T034: T003 (re-check spec 009 as merged against contracts/handover.md P1–P9).
- Owner input needed: none (Principle I exception already accepted in round 10; recovery path
  added per the owner's promise relayed by the integrator, FR-034).
