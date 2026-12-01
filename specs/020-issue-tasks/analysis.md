# Specification Analysis Report (/speckit-analyze, 2026-12-01)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0, dependency contracts (009 handover/instances/protocol-v2 as merged; 010
rpc/handover/cli/ui/data-model on branch `010-key-vault`; 004 cli/rpc; 005 tui; 008 desktop-ui;
011 tui; 015 desktop/protocol). No CRITICAL findings. HIGH findings were resolved in the artifacts
(owner reachable only through the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Inconsistency | HIGH | handover.md P2, research R13 (first draft) | Records were flushed in prepare, before 009's freeze; a prompt paste that completes *during* the freeze would set `delivered` only in memory, and B would type the prompt a second time (breaks FR-018, SC-002) | Flush moved after the freeze and before the state is written (`task::flush()`); T034 tests a paste completing during the freeze |
| H2 | Underspecification | HIGH | FR-026, US2 #6 (first draft) | "Desktop or CLI supplies the token automatically on connecting" would make every CLI command ask for the vault password | Desktop arms automatically after connecting and after unlocking; the CLI arms on `task retry` (FR-026, cli.md, rpc.md client API) |
| H3 | Coverage | HIGH | tasks.md (first draft) | Tracker account settings were in Polish, but US1's desktop flow cannot run without an account | Moved into US1 as T018 |
| H4 | Coverage | HIGH | FR-020 (TUI part), SC-005 (owner's computer) | No task covered the TUI's `KEY title` on session rows, nor a token byte-search on the client side | T030 extended; T038 added |
| H5 | Inconsistency | HIGH | research R1 vs research-extras recommendation ("desktop and CLI post; the daemon never does") | Owner chose automatic write-back (round 11 #7), which the recommendation cannot deliver with clients closed | D1: calls run on the host; recorded with rationale and the 010 trust comparison; ADR-031 states it |
| M1 | Ambiguity | MEDIUM | FR-021 "finished" vs spec 003 per-turn `done` | Posting on every `done` would spam the tracker | Settle rule (R9): quiet 5 min after the prompt's turn, exit or "Finish now"; repeat only with new commits |
| M2 | Underspecification | MEDIUM | Fresh worktree + agent trust dialogs | Claude Code asks to trust a new folder; 004's `send` refuses while blocked | Delivery waits without limit while blocked (FR-018, R8); quickstart §2.5 |
| M3 | Inconsistency | MEDIUM | CLI sketch `[--worktree]` (research) vs ADR-008 default | Opt-in flag would make CLI defaults differ from desktop/TUI | Worktree on everywhere; `--no-worktree`; `--worktree` accepted (D7) |
| M4 | Dependency | MEDIUM | 010 vault items are project-bound | A tracker token has no natural project | Account references the item by id; quickstart suggests a "Trackers" project; no 010 change (R2) |
| M5 | Dependency | MEDIUM | `RpcError.data` (015), git runner (017) | Parallel specs may add them first | T002/T003/T008 reuse when present; Rust names prefixed `TRACKER_*`/`TASK_*` to avoid collisions (015 H4) |
| M6 | Underspecification | MEDIUM | Duplicate posts after uncertain outcomes | Crash/handover/timeout after the tracker stored a comment | `in_flight` flag flushed before each attempt; marker check / status check before retry (FR-025, R10) |
| M7 | Security | MEDIUM | Prompt injection via invisible text and hidden HTML | Cheapest attacks are invisible to the owner in the preview | Tag/bidi/zero-width characters removed and counted; HTML comments counted and shown (FR-011, prompt.md) |
| L1 | Constitution | LOW | AGENTS.md "ask ≥ 3 questions" | Owner unreachable | Round 11 #6–7 answered the core questions; the rest in Clarifications and D1–D15 |
| L2 | Coverage | LOW | SC-001 (30 s from dialog to agent) | Measured only by the owner | quickstart §2 |
| L3 | Dependency | LOW | Code ranges (009 10–12, 010 20–22, 011 30s, 012 40s, 013 50s, 014 60s, 015 70s, 018 80s, 019 90s) | No overlap; 020 uses 120–123 and 125–129, 124 left unused (CLI exit 124 = timeout) | rpc.md |
| L4 | Dependency | LOW | TUI prefix keys | `t`/`T` free in 005, 010 (`S`, `V`), 011 (`a`, `R`), 015 (`f`), 018 (`P`), 019 (`/`, `W`) | tui.md |
| L5 | Terminology | LOW | "task" (this feature) vs OSC 7501 "task" text on sidebar line 2 | Two meanings | Sidebar shows `KEY title` only when the session has no status message; spec says "task" for the Divider record |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T012, T026 |
| FR-002 | T016, T018 |
| FR-003 | T009, T014, T016 |
| FR-004 | T007 |
| FR-005 | T003, T037, T038 |
| FR-006 | T007, T016, T022 |
| FR-007 | T012, T017, T026, T028, T029, T030 |
| FR-008 | T005, T027, T029 |
| FR-009–FR-012 | T011, T013 |
| FR-013 | T017, T029, T030 |
| FR-014–FR-017 | T008, T015, T019 |
| FR-018 | T010, T019 |
| FR-019 | T006, T015 |
| FR-020 | T015, T017, T030 |
| FR-021 | T021, T025 |
| FR-022 | T020 |
| FR-023–FR-025 | T022, T025 |
| FR-026 | T022, T023, T024, T029 |
| FR-027 | T023, T032, T033 |
| FR-028–FR-031 | T008, T031, T032, T033 |
| FR-032 | T034, T037 |
| FR-033 | T035, T036, T037 |
| FR-034 | T014, T016, T017 |
| FR-035 | T017, T018, T028, T032 |
| FR-036 | T030, T033 |
| FR-037 | T029 |
| SC-001 | quickstart §2 |
| SC-002, SC-004 | T019, T025, T037, T040 |
| SC-003 | T025, quickstart §3–4 |
| SC-005 | T037, T038 |
| SC-006 | T013 |
| SC-007 | T008, T031 |
| SC-008 | T040 |

Unmapped tasks: none (T001, T002, T039, T041 are setup, docs and gates).

## Constitution alignment

No violations. Complexity Tracking (plan.md) records the new crate (requested by the assignment)
and tracker tokens in host memory (required by automatic write-back), both with rejected
alternatives.

## Metrics

Functional requirements 37 · success criteria 8 · tasks 41 · requirements with ≥ 1 task 100 % ·
CRITICAL 0 · HIGH 5 (resolved) · MEDIUM 7 (resolved) · LOW 5.
