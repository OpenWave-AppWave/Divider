# Specification Analysis Report (/speckit-analyze, 2026-12-01)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0, dependency contracts (003 status-rpc/claude-hooks/data-model, 004 cli/skill,
005 tui, 008 desktop-ui, 009 protocol-v2/streams/handover/instances, 015 protocol/desktop/
data-model/plan on branch `015-remote-files`, sibling code ranges 010–019), gpui-kit 0.11 `diff`
sources. No CRITICAL findings. HIGH findings were resolved in the artifacts (owner reachable only
through the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Inconsistency | HIGH | FR-004 / SC-002 (first draft) vs research R9 | A flat "3 s" promise needed recursive watching or fast polling all the time; the design polled only while an agent worked, so an owner's file created in an unwatched folder could take until F5 | Two tiers: 3 s while a session of the tree is in a turn or the change hits a watched folder/git state, 10 s otherwise (poll `max(10 s, 10 × list time)` when idle); Clarification added, FR-004/SC-002/US1 #3/R9/T013 aligned |
| H2 | Constitution / data safety | HIGH | contracts/git.md invariant 4, FR-006 | `update-ref` runs the owner's `reference-transaction` hook (git ≥ 2.28) and index writes run `post-index-change` (≥ 2.23): every checkpoint would have executed owner hooks | Every git command runs with `-c core.hooksPath=<empty Divider folder>` and `-c maintenance.auto=false` (R2, git.md); T016 tests marker-writing hooks never run; T007 creates the folder |
| H3 | Inconsistency | HIGH | protocol.md `changes.restore` vs `changes.list`, R13 | A namespace from another worktree answered 114 for list but 116 `other_worktree` for restore | 114 everywhere (unknown in this working tree); `other_worktree` reason removed; T032 updated |
| H4 | Underspecification | HIGH | R8 running turn, R9 refresh | A watched running turn re-listed on every notification would build a live tree (full `add -A`) every 2 s on large repositories | Live trees made at most every `max(2 s, 10 × last live-tree time)`; requests in between reuse the last one (R8) |
| H5 | Underspecification | HIGH | FR-007 hook wait vs status publication | Delaying the `status.report` response could delay the status itself or block other requests | Status applied and published at once; only the response waits, on a spawned task (T018 tests ordering and isolation) |
| M1 | Dependency | MEDIUM | 015 `WatchHub` | Refresh needs an in-daemon subscriber that 015 does not define | T005 adds `subscribe_internal` sharing ref-counted OS watches; recorded in plan Complexity Tracking and Risk 1 |
| M2 | Dependency | MEDIUM | 003 status tracker | Turn tracking needs every roll-up change in order, unthrottled | T006 adds an in-daemon observer under the existing publication lock |
| M3 | Dependency | MEDIUM | `RpcError.data` (115 `current`, 116 `reason`, 113 `stderr`) | Introduced by 015 | Reused from 015; if absent at merge, added identically (skipped when absent) |
| M4 | Inconsistency risk | MEDIUM | Ctrl+Shift+G, Alt+R, F7, `^B D` | 016 (editor) and 020 (issue tasks) were not documented when 017 chose keys | `keys.rs` collision tests (T014/T023) and the TUI key map catch clashes at integration; plan Risk 8 |
| M5 | Dependency | MEDIUM | Codes 110–117 | 016 and 020 ranges assumed 100–109 / 120–129 | Integrator numbering; research R14 records the assumption |
| M6 | Performance | MEDIUM | Diff card with a 4 MiB patch | `DiffFile::parse` on the UI thread could drop frames | Parse off the UI thread (T015); owner measurement T036; plan Risk 9 |
| M7 | Coverage | MEDIUM | SC-005 exactness for non-hook sources | OSC 7501/screen turns cannot hold the agent back | Documented edge case and plan Risk 2; SC-005 scoped to hook-reported turns |
| L1 | Terminology | LOW | UI "since last commit" vs wire `scope: head` | Mixed terms | UI and spec say "since the last commit"; wire keeps `head` (data-model) |
| L2 | Constitution | LOW | AGENTS.md "ask the owner ≥ 3 questions" | Owner unreachable for this pass | Round 9 #3 answered the research question; the rest in Clarifications and research "Decisions" |
| L3 | Coverage | LOW | Windows host behaviour (FR-031), LFS | Cannot run on the VPS | autocrlf and fake filter fixtures (T022), xwin clippy (T031), owner steps quickstart §4 |
| L4 | Product | LOW | Ref visibility | Checkpoints show in `git log --all` and graph views | Accepted by ADR-008; descriptive subjects; `--exclude='refs/divider/*'` documented (R5) |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T010, T012, T014 |
| FR-002 | T003, T009, T010, T035 |
| FR-003 | T011, T012, T015 |
| FR-004 | T005, T006, T013 |
| FR-005 | T016, T017 |
| FR-006 | T016, T019 |
| FR-007 | T018, T021 |
| FR-008 | T016 |
| FR-009 | T019, T020 |
| FR-010 | T019, T020 |
| FR-011 | T028 |
| FR-012 | T022 |
| FR-013 | T022 |
| FR-014 | T022, T023 |
| FR-015 | T022, T031 |
| FR-016 | T002, T007, T008, T030 |
| FR-017 | T012 (009 priorities reused) |
| FR-018 | T002, T003, T022 |
| FR-019 | T014 |
| FR-020 | T020 |
| FR-021 | T015 |
| FR-022 | T015 |
| FR-023 | T023 |
| FR-024 | T014, T015, T020 |
| FR-025 | T015, T034 |
| FR-026 | T027 |
| FR-027 | T024, T026 |
| FR-028 | T025 |
| FR-029 | T017, T029 |
| FR-030 | T004, T019, T032 |
| FR-031 | T003, T004, T031 |
| FR-032 | T033 |

| Success criterion | Tasks |
|---|---|
| SC-001 | T035 (daemon side), quickstart §2 rows 2–3 (owner, real RTT) |
| SC-002 | T013, quickstart §2 row 2 |
| SC-003 | T035 |
| SC-004 | T009, T016, T035 |
| SC-005 | T021, T035 |
| SC-006 | T022 |
| SC-007 | T029, T035 |
| SC-008 | T028, T035 |
| SC-009 | T035 |

Unmapped tasks: T001 (prerequisites), T036 (desktop measurement), T037 (gates), T038 (artifacts)
— infrastructure, intended.

## Constitution alignment

No violations. Complexity Tracking in plan.md justifies the persistent scratch index, the
Divider-written diff header, daemon-side refresh, the hook wait, revert backups and the 015 watch
hub extension. No new crate.

## Metrics

32 functional requirements, 9 success criteria, 38 tasks; requirements with ≥ 1 task: 100 %;
CRITICAL 0, HIGH 5 (resolved), MEDIUM 7 (resolved or tracked), LOW 4.
