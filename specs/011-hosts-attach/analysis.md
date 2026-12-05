# Specification Analysis Report (/speckit-analyze, 2026-12-01)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0. No CRITICAL findings. HIGH findings were resolved in the artifacts before
implementation (owner reachable only through the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Coverage | HIGH | spec FR-023 vs contracts/cli.md `list` | The helper's origin was visible only in JSON; FR-023 says B's listings show it | FR-023 names CLI, TUI and desktop; contracts cli.md (`· from ORIGIN`), tui.md (` ← ORIGIN`), desktop.md ("from ORIGIN"); tasks T030, T033, T034 |
| H2 | Inconsistency | HIGH | spec FR-007, US2 AS4, Clarifications vs research R5 / contracts/hosts.md | Spec said retries double from 1 s; design adds a 250 ms first retry (009 handover reconnect) | Spec now says "one quick retry within 1 s, then doubling from 1 s to 2 min" in all three places |
| H3 | Coverage | HIGH | tasks T004, T007, T013, T020, T026, T027 | Constrained fields without explicit `data-model.md Entity.field` citations (`LinkInfo.attempt`, `ConnectionState.Reconnecting`, `HostState.*`, `HostLink.*`, `CreateOptions.origin`, `RemoteHelper.info/host/lineage/remote`) | Citations added to the implementing tasks |
| H4 | Ambiguity | HIGH | data-model `Problem.fix` | "may be empty for Offline … in practice never empty" — untestable | Canonical rule: never empty, ≤ 200 characters, command per class fixed by contracts/hosts.md |
| H5 | Coverage | HIGH | spec FR-024 (links survive a handover of the far daemon) | No task verified it | T022: redial to a far daemon with the same lineage keeps every mapped id |
| M1 | Coverage | MEDIUM | SC-003 (reconnecting shown within 45 s) | Detection time is ssh keepalive (15 s × 3); no automated end-to-end timing | Backoff and cap tested in T007; timing verified by the owner in quickstart §2 step 3 |
| M2 | Underspecification | MEDIUM | `run --on` to an alias leading back to the same daemon | Would create a link to itself and duplicate sessions | Spec edge case, contracts/rpc.md step 5 (same lineage → local create), T020/T022 |
| M3 | Inconsistency | MEDIUM | plan.md "Dependencies / Spec 010" | Claimed the daemon refuses `grants` without 010's types | Clarified: T020/T026 check the raw params for a `grants` key |
| M4 | Underspecification | MEDIUM | contracts/tui.md 2 s refresh vs `host.list` 3 s resolution wait | Overlapping calls on first open | Targets are cached per alias (R2); only the first call waits; acceptable |
| M5 | Underspecification | MEDIUM | spec edge "two desktop windows" | `hosts.json` last write wins | Accepted (one owner; pins rarely change concurrently); recorded in the edge case |
| L1 | Terminology | LOW | brief "auth needed" vs spec "sign-in needed" | Two names for one state | Spec, contracts and UI use "sign-in needed" (`sign_in` on the wire); brief wording mapped here |
| L2 | Constitution | LOW | Principle II "version bump" | New fields/methods without a version bump | Spec 009's capability rule (`hosts`) plus the compatibility section of contracts/rpc.md; same practice as 009/010 |
| L3 | Constitution | LOW | Workflow "ask the owner ≥ 3 questions" | Owner unreachable | Clarifications answered from rounds 4/9/10 and research-m2 §Q6; recorded in spec and research |
| L4 | UX | LOW | contracts/tui.md marks | Sign-in needed uses `○`, the idle mark | Always paired with the `sign in needed` text; shape vocabulary of DESIGN.md has no spare mark |
| L5 | Terminology | LOW | 009 documents say files = spec 011, ports = 014 | Numbering predates round 9's split | research R14 item 7; no contract depends on it |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T003, T009, T011 |
| FR-002, FR-003 | T003 |
| FR-004 | T009, T011, T035 |
| FR-005 | T013, T016, T017, T019, T020, T024 |
| FR-006 | T007, T014, T015, T018 |
| FR-007 | T007, T014, T020 |
| FR-008 | T002, T006, T016 |
| FR-009 | T012, T016 |
| FR-010 | T012, T015, T018 |
| FR-011 | T012, T013, T018, T023 |
| FR-012 | T023, T025 |
| FR-013 | T020, T021, T024 |
| FR-014 | T020, T022, T024 |
| FR-015 | T033 |
| FR-016 | T026, T030 |
| FR-017 | T008, T021 |
| FR-018 | T020, T027, T030, T034 |
| FR-019 | T027, T028 |
| FR-020 | T027, T028, T032 |
| FR-021 | T027, T028, T030, T032 |
| FR-022 | T020, T026, T030, T032 |
| FR-023 | T026, T030, T033, T034 |
| FR-024 | T022, T029 |
| FR-025 | T031, T035 |
| SC-001 | T003 |
| SC-002 | T018 |
| SC-003 | T007 (+ quickstart §2) |
| SC-004 | T025 |
| SC-005, SC-006 | T028, T032 |
| SC-007 | T006, T030, T032 |

Unmapped tasks: T001 (preconditions), T005 (relay constructor, infrastructure for T020), T010
(client RPC helpers, infrastructure), T036–T038 (docs, verification, artifacts).

## Constrained-field coverage

| Field | Canonical location | Implementing tasks |
|---|---|---|
| `SshConfigScan.aliases/files/match_exec` | data-model "SshConfigScan" | T003, T009 |
| `SshTarget.*` | data-model "SshTarget" | T009 |
| `PromptPolicy`, `SignInKind`, `ConnectionState.Reconnecting` | data-model "Client" | T007 |
| `Problem.class/kind/fatal/message/fix` | data-model "Problem" | T006 |
| `HostInfo.kind/target`, `LinkInfo.*`, `RemoteRef.*` | data-model "Protocol" | T004 (T027, T034 for `reachable`) |
| `SessionInfo.origin`, `CreateOptions.on/origin`, `ListParams.host` | data-model "Protocol" | T004, T026, T030, T033, T034 |
| `HostLink.*`, `Mapped id` | data-model "Daemon" | T020 |
| `RemoteHelper.*` | data-model "RemoteHelper" | T026, T027 |
| `HostState.*` | data-model "HostState" | T013 |
| `HostPrefs.*`, `CachedSession` | data-model "HostPrefs" | T012 |
| `Row.cached`, `Row.remote` | data-model "Row" | T013, T033 |

No task restates a constraint that contradicts data-model.md.

## Metrics

- Requirements: 25 functional, 7 success criteria
- Tasks: 38
- Coverage: 100% of FR and SC have ≥ 1 task
- Ambiguities: 1 (resolved, H4); duplications: 0; critical issues: 0

## Constitution alignment

No violation. Complexity Tracking in plan.md justifies daemon host links, the four prompt policies
and the cached session list. Principle I: the daemon on A uses A's own credentials to reach B as a
client; no client substitutes its machine state for a host's. Principle VII: SSH and WSL dialing
stay in `divider-client`, injected into the daemon by `divider-cli`.

## Next actions

No CRITICAL or open HIGH items. Implementation can start once spec 009 is merged (T001); re-check
plan.md "Dependencies" against the merged 009 code first.
