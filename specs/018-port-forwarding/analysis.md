# Specification Analysis Report (/speckit-analyze, 2026-12-01)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0, dependency contracts (009 streams / protocol-v2 / handover / instances on
`main`; 003 status-rpc; 004 cli/rpc; 005 tui/layout-rpc; 007 terminator; 008/DESIGN.md; planned
010 key vault proxy listeners, 011 client states and host links, 012 stream-kind conventions).
No CRITICAL findings. HIGH findings were resolved in the artifacts (owner reachable only through
the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Inconsistency | HIGH | FR-001 "at least every 2 s" vs detection.md back-off to 5 s | A slow host would violate the requirement as written | FR-001 now states 1–2 s with back-off to ≤ 5 s only when a scan itself is slow; SC-003 bounds the normal case |
| H2 | Ambiguity / noise | HIGH | FR-005 (announced ports forwarded at once) vs FR-014 (notify every new forward) | Agents quoting `http://localhost:8080` from docs would raise spurious notifications | A hint triggers an immediate scan; announced ports are forwarded silently and notified once they listen (FR-005, FR-014, client-api.md "Notify rule", R5, T006, T011) |
| H3 | Coverage | HIGH | spec 010 per-session key proxies (`127.0.0.1:<ephemeral>` owned by `dividerd`) vs FR-003 | The daemon's own sockets would be listed as "outside" and forwardable, exposing the key proxy on the owner's computer | Daemon-owned sockets are excluded and refused by `port.connect` (FR-003, detection.md, protocol.md, T006, T008) |
| H4 | Underspecification | HIGH | FR-018/FR-019 vs 009 streams ("not resumed across reconnects") | What survives a reconnect/handover was undefined (TCP connections vs forwards) | research R9 table: forwards/local ports kept, open connections closed, new ones wait ≤ 10 s; table moved in `Header.ports`; T016, T017 |
| H5 | Inconsistency | HIGH | `set_auto(true)` vs FR-014 | Turning the switch on would notify for every eligible port at once | Silent by rule (FR-014, client-api.md "Switch", quickstart §2 row 14) |
| M1 | Underspecification | MEDIUM | R8 Windows/macOS bind semantics | Specific-address binds can coexist with another program's wildcard listener on those OSes [INFERENCE] | Wildcard probe + exclusive socket options; plan Risk 1; owner check quickstart §2 row 7 |
| M2 | Coverage | MEDIUM | FR-027 on Windows relayed sessions | Job objects belong to the older daemon, so attribution is impossible | Listed `outside`, documented (Clarifications, plan Risk 4) |
| M3 | Coverage | MEDIUM | SC-001, SC-007, SC-008 | Real-link timing, hot reload and one-click opening are measured by the owner | quickstart §2 rows 1–5; automated proxies in T015 (timings on sshd), T008/T011 (bidirectional long-lived streams) |
| M4 | Dependency | MEDIUM | handover to an equal-version build without 018 (009 allows equal versions) | Unknown `Header.ports` | serde ignores it (no `deny_unknown_fields` in `handover.rs`); that daemon announces no `ports`; noted in protocol.md handover table |
| M5 | Ambiguity | MEDIUM | TUI chip keeps a subscription | Keeps the poller running while a TUI is open | Accepted: an open TUI is a watcher (FR-001); cost bounded by SC-003 |
| L1 | Terminology | LOW | "forwarded" for Local / WSL-direct ports | No listener exists there | State phrases `on this computer` / `reachable directly`; notification title "opened" (desktop.md) |
| L2 | Constitution | LOW | AGENTS.md "ask the owner ≥ 3 questions" | Owner unreachable for this pass | Round 9 #4 answered research-m2 question 4; the remaining choices are in Clarifications and research "Decisions" |
| L3 | Dependency | LOW | Error code ranges (009: 10–12, 010: 20–22, 011: 30–3x, 012: 40, 013–014: 50s/60s) | 018 uses 80–82, reserves 83–89; no new CLI exit code | protocol.md, cli.md |
| L4 | Dependency | LOW | 009 streams.md lists 018 as a later stream kind; 012 sets the REFUSED-message style | Consistent: `port.connect` follows 012's "message shown as is" style | — |
| L5 | Scope | LOW | 011 host links / cross-host sessions | Ports are not relayed across hosts | protocol.md "Relay and host links", FR-027 |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T004, T006, T028, T029 |
| FR-002 | T005, T028, T029 |
| FR-003 | T005, T006, T021 |
| FR-004 | T003, T007 |
| FR-005 | T003, T006 |
| FR-006 | T006, T021 |
| FR-007 | T006, T007, T009 |
| FR-008 | T008, T011, T031 |
| FR-009 | T008 |
| FR-010 | T010 |
| FR-011 | T014, T018, T024 |
| FR-012 | T014 |
| FR-013 | T011, T012, T013 |
| FR-014 | T011, T014, T022 |
| FR-015 | T011 |
| FR-016 | T011, T022 |
| FR-017 | T020 |
| FR-018 | T011, T017 |
| FR-019 | T011, T016, T017 |
| FR-020 | T018, T019 |
| FR-021 | T019 |
| FR-022 | T023, T025 |
| FR-023 | T024, T025 |
| FR-024 | T026, T027 |
| FR-025 | T011, T013, T025 |
| FR-026 | T002, T007, T009 |
| FR-027 | T029, T030 |
| FR-028 | T005 |
| SC-001 | T015, quickstart §2.1, §2.4 |
| SC-002 | T014 |
| SC-003 | T031 |
| SC-004 | T017, quickstart §2.10–11 |
| SC-005 | T021, T022, quickstart §2.12–13 |
| SC-006 | T031 |
| SC-007 | T008, T011, quickstart §2.5 |
| SC-008 | quickstart §2.2, §2.6 |

Unmapped tasks: T001 (setup), T032 (docs), T033 (verification) — expected.

## Constitution alignment

All seven principles pass (plan.md table). The one new crate (`listeners`, macOS only) and the
direct use of `socket2` (already in the lockfile) are justified in research R3/R8 and plan
"Complexity Tracking".
