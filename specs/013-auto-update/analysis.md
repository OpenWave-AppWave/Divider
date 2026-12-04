# Specification Analysis Report (/speckit-analyze, 2026-12-01)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0. No CRITICAL findings. HIGH findings were resolved in the artifacts before
implementation (owner reachable only through the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Inconsistency | HIGH | data-model "Release.id", T004, T038 vs `main` `paths.rs` `instance_id()` | Spec 009 (merged meanwhile) accepts an install directory as the daemon instance only when it starts with the compiled version; a manifest version differing from the binary's `DIVIDER_VERSION` would make the daemon `<version>-dev` and break handover validation | Invariant added (data-model "Version"), research "What exists" explains it; T004 moves `instance_id()` to `VERSION`; release.sh exports one `DIVIDER_VERSION` per release |
| H2 | Inconsistency | HIGH | contracts/cli.md exit codes, research R12 / decision 18 | Exit 13 was chosen ad hoc; the integrator allocated code ranges per spec (013: 50–59) | `untrusted` = 50 everywhere (cli.md, research, ADR-024, T037/T038); no RPC error code added (`daemon.retire` reports refusals in its result) |
| H3 | Inconsistency | HIGH | spec FR-020 vs contracts/desktop-install.md step 5 | Spec said the launcher is replaced "while it is not running"; the contract renames it at apply time, possibly during its 30-s wait | FR-020 now requires in-place replacement that does not disturb a running launcher and keeps the old one on failure (Windows allows renaming a running exe) |
| H4 | Underspecification | HIGH | tasks T038 | The end-to-end test could not show a "newer" build without a second cargo build, and its `--check` assertion was unsatisfiable (both binaries report the same version) | Debug-only `DIVIDER_UPDATE_TEST_RUNNING` (data-model `Version.running`, client-api `running()`); B = test binary + appended bytes at the same version; assertions rewritten |
| H5 | Inconsistency | HIGH | quickstart §1/§3/§4 | Test releases C (broken) and D (corrupted) were not ordered against the owner's position after earlier steps, so the rollback test could see "up to date" | Explicit order A < B < D < E < C; feed-E added for the vault step; T042 lists it |
| H6 | Coverage | HIGH | spec FR-028 vs tasks | "Cleanup after a daemon takes over sessions" had no task for the `--resume` path | T034 schedules prune after fresh start and after `--resume` (contracts/host-cleanup.md "Triggers") |
| M1 | Coverage | MEDIUM | SC-004 (typing during download) | No automated timing test | Design keeps all I/O and `curl` off the UI thread with progress ≤ 4 Hz (T018); verified by the owner in quickstart §3 step 5 |
| M2 | Coverage | MEDIUM | SC-005 (10 busy sessions, 5 s) | T038 uses one session | The handover of 10 busy sessions is spec 009's SC-001/SC-002 tests (unchanged by 013); 013 adds only the connect; quickstart §3 step 7 |
| M3 | Underspecification | MEDIUM | research R7, data-model "Launcher states" | Power loss during the 30-s wait would mark a good version failed | Two unconfirmed "started" lines are needed before a rollback from the record alone; an in-process crash/exit/hang still rolls back at once |
| M4 | Ambiguity | MEDIUM | contracts/desktop-install.md "Restoring panes" vs spec 011 "no background prompts" | Reopening panes of hosts outside the startup policy might prompt at start | Treated as an owner action (the owner had those panes open and chose the restart), policy `Initial` — recorded in the contract |
| M5 | Inconsistency | MEDIUM | plan/research references to `.dev/worktrees/009/…` | Spec 009 was merged to `main` (`c6f1881`) during this work | References point at `specs/009-protocol-v2-handover/` on `main`; plan notes the rebase before implementation; contract points re-checked (handover.md step 7.3, instances.md hello) |
| M6 | Underspecification | MEDIUM | contracts/feed.md, data-model "Package" | Adding a package kind later would break format-1 parsers | Unknown `kind`/`platform` packages are ignored; anything else needs `format: 2` (feed.md "Compatibility") |
| M7 | Risk | MEDIUM | research R10, plan risk 4 | Handed-over builds stay while their endpoint is served (long-running servers keep several builds) | Accepted; the prune report and quickstart §5 step 6 show it; correct by construction (old sessions still call those binaries) |
| L1 | Terminology | LOW | spec "release list" vs contracts "manifest" | Two names | Spec uses plain language; Key Entities maps "Release list (manifest)" |
| L2 | Constitution | LOW | Workflow "ask the owner ≥ 3 questions" | Owner unreachable | Round 11 #9–11 answer the main questions; the rest in spec Clarifications and research "Decisions taken while the owner was away" |
| L3 | Scope | LOW | spec Clarifications (desktop platforms) | macOS/Linux desktop packages not delivered | Stated explicitly with the reason (no such builds exist); format and launcher are platform-neutral |
| L4 | UX | LOW | contracts/desktop-ui.md | Update failures in `muted`, not `error` colour | Deliberate: DESIGN.md reserves status colours for agents; the text carries the reason |
| L5 | Security | LOW | research R3 | Primary key unencrypted on the VPS | Accepted for unattended releases (the VPS account is already the repository's trust root); backup key offline enables rotation |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T008 |
| FR-002 | T006, T030 |
| FR-003 | T007, T014 |
| FR-004 | T010, T014 |
| FR-005 | T009, T018 (`failed` skip), T014 |
| FR-006 | T006, T014 |
| FR-007 | T007, T015 |
| FR-008 | T007, T008, T010, T014 |
| FR-009 | T018 |
| FR-010 | T010, T018, T019 |
| FR-011 | T019, T022, T023 |
| FR-012 | T024, T025 |
| FR-013 | T026 |
| FR-014 | T022 |
| FR-015 | T018 |
| FR-016 | T019, T020, T030 (zip) |
| FR-017 | T016, T017, T020 |
| FR-018 | T016, T022, T024 |
| FR-019 | T016, T019, T021 |
| FR-020 | T019 |
| FR-021 | existing bootstrap + spec 009 (no code); verified by T038 and quickstart §3 step 7 |
| FR-022 | T027 |
| FR-023 | T028 |
| FR-024 | T011, T037, T038 |
| FR-025 | T037, T038 |
| FR-026 | T039 |
| FR-027 | T033 |
| FR-028 | T033, T034, T037 |
| FR-029 | T005, T035, T036 |
| FR-030 | T029, T030 |
| FR-031 | T029, T030 |
| FR-032 | T030, T032 |
| FR-033 | T002, T031, T032 |

| Success criterion | Verified by |
|---|---|
| SC-001 | quickstart §3 steps 5–7 |
| SC-002 | T014 |
| SC-003 | T017 (logic), quickstart §4 step 1 |
| SC-004 | quickstart §3 step 5 (M1) |
| SC-005 | spec 009 tests, T038, quickstart §3 step 7 (M2) |
| SC-006 | T033, quickstart §5 step 6 |
| SC-007 | T036 (logic), quickstart §6 |
| SC-008 | T032, quickstart §7 |
| SC-009 | T021 |

Unmapped tasks: T001, T003, T040–T042 (setup and polish). Constitution alignment: no violations;
the protocol addition (`retire`) follows spec 009's capability rule; new crate and dependencies are
justified in plan.md "Technical Context" and "Complexity Tracking".
