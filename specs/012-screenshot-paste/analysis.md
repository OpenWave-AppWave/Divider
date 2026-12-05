# Specification Analysis Report (/speckit-analyze, 2026-12-01)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0, dependency contracts (009 streams/protocol-v2/handover/instances, 011 rpc,
004 rpc/cli, 003 status-rpc). No CRITICAL findings. HIGH findings were resolved in the artifacts
(owner reachable only through the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Inconsistency | HIGH | decision "`~/.divider/paste/<session>/`" vs spec 002 "session ids restart at 1 with each daemon" and 009 (several daemons per user) | Per-id folders collide between daemons and restarts; one daemon's "session ended" rule would delete another's files | Folder `<lineage>-<session id>` (research R4, storage.md); the end rule applies only to the own lineage (FR-020); recorded in Decisions #4 and ADR-023 |
| H2 | Coverage | HIGH | FR-022 (relayed and cross-host sessions) vs 009 instances.md (forwards methods only) | Streams were not forwarded by the relay; pastes into Windows sessions of an older build or 011 helpers would land on the wrong daemon/host | contracts/protocol.md "Relay forwarding" pipes `paste.put` to the owning daemon; T009 tests instances and 011 host links; plan Complexity Tracking |
| H3 | Ambiguity | HIGH | FR-021 "survives handover" vs 009 streams ("not resumed across reconnects") | What happens to an upload in flight was undefined | Client library restarts once on the same lineage (client-api.md); B purges own `.part` at resume (storage.md); T008, T022 |
| H4 | Inconsistency | HIGH | desktop paste today (`ClipboardItem::text()`) vs FR-009/FR-010 | `text()` returns concatenated external paths, so files would be misread as text and Ctrl+V never taken over for copied files | Classification reads entries directly (research R11, desktop.md table); T010 test |
| H5 | Underspecification | HIGH | FR-007 vs 004 R2 (send waits for the owner's draft) | A paste waiting behind a draft would deadlock against the owner's own draft | `session.paste` skips readiness/draft/blocked, ordered only after a send's Enter (research R7, protocol.md); T007 test |
| M1 | Underspecification | MEDIUM | FR-019 cap with concurrent uploads | Finished-file total alone lets parallel uploads overshoot | Uploads in progress are reserved against the cap (storage.md); T020 |
| M2 | Coverage | MEDIUM | SC-001, SC-006 | Real-link latency and agent attachment can only be measured by the owner | Quickstart §2 rows 1, 5; automated proxy in T023 |
| M3 | Ambiguity | MEDIUM | `session.paste` retry after a network drop | Answer lost after the write → path twice | Accepted and documented (research R10, plan Risk 5): visible, harmless, never with Enter |
| M4 | Inconsistency | MEDIUM | research-extras CLI sketch `divider paste [--host H] [SESSION] [FILE]` vs contracts/cli.md | Positional SESSION and FILE are ambiguous | `--to SESSION`, files positional (Decisions #9) |
| M5 | Underspecification | MEDIUM | Esc during an upload | Esc is the agents' interrupt key | Consumed only while progress is shown (desktop.md); otherwise to the program |
| L1 | Terminology | LOW | "end of session" | Program exit vs removal | Defined as the first of both (storage.md, FR-018) |
| L2 | Coverage | LOW | Edge "same image twice in one second" | Not tested | T005 test added |
| L3 | Constitution | LOW | AGENTS.md "ask the owner ≥ 3 questions" | Owner unreachable for this pass | Round 11 #1–2 answered the research's questions; remaining choices in Clarifications and research "Decisions" |
| L4 | Dependency | LOW | 009 streams.md and quickstart §5 name 012 as the first production kind | Consistent | — |
| L5 | Dependency | LOW | Exit/error code ranges (009: 10–12, 010: 20–22, 011: 30–32) | 012 uses 40 (client-side) and no new CLI exit code | protocol.md, cli.md |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T002, T006, T008 |
| FR-002 | T005, T006, T008 |
| FR-003 | T005, T006 |
| FR-004 | T004, T006, T019 |
| FR-005 | T004 |
| FR-006 | T003, T006 |
| FR-007 | T007, T008 |
| FR-008 | T002, T007, T017 |
| FR-009 | T011, T013, T015 |
| FR-010 | T010, T013 |
| FR-011 | T016 |
| FR-012 | T003, T006 |
| FR-013 | T012, T017 |
| FR-014 | T010 |
| FR-015 | T010, T012, T014 |
| FR-016 | T017, T019 |
| FR-017 | T018 |
| FR-018 | T020, T021 |
| FR-019 | T020, T021 |
| FR-020 | T020 |
| FR-021 | T007, T008, T021, T022 |
| FR-022 | T009 |
| FR-023 | T002, T006, T008, T012, T017 |
| FR-024 | T006 |
| SC-001 | T023, quickstart §2.1 |
| SC-002 | T013 |
| SC-003 | T023 |
| SC-004 | T020, T021 |
| SC-005 | T004, T019 |
| SC-006 | quickstart §2.1, §2.5 |
| SC-007 | T022 |

Unmapped tasks: T001 (setup), T024–T025 (verification, artifacts).

## Constitution alignment

No violation. New dependencies (arboard, png in the CLI) and the relay stream piping are justified
in plan.md Complexity Tracking. Principle II: every addition behind capability `paste`.
Principle VII: platform differences confined to `paste/store.rs` (paths, permissions),
`paste/text.rs` (quoting) and one clipboard module per client.
