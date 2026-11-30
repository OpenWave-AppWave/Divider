# Specification Analysis Report (/speckit-analyze, 2026-11-30)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0. No CRITICAL findings; HIGH findings were resolved in the artifacts before
implementation (owner reachable only through the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Inconsistency | HIGH | spec US1-2, US2, US4, FR-005/008/009 vs DESIGN.md (spec 008, ADR-016) | The spec names the replaced "Pryzmat" look (spectral edge, amber, status bands); DESIGN.md now defines "Obserwatorium" (catch-light, red-light, drawn marks) | spec.md updated to Obserwatorium terms with a note in Clarifications; research R10 and data-model Theme/Status mark follow DESIGN.md |
| H2 | Constitution | HIGH | constitution II (protocol change ⇒ version bump unless proven otherwise); plan | `layout.get/set` and `SessionInfo.project` change the protocol | research R5 compatibility note: additive (new methods → `METHOD_NOT_FOUND` on older daemons, handled by running without persistence; new optional field with serde default); version stays 1; contracts/layout-rpc.md |
| H3 | Constitution | HIGH | constitution I ("client MUST NOT substitute its own filesystem"); spec FR-002 spaces from the repository | A client-side `git` lookup would read the wrong machine with `--host` | research R6: the daemon computes `project` at spawn; T004 |
| H4 | Coverage | HIGH | FR-004 / constitution VI | No task verified that hidden panes stop streaming | T011 asserts `attached: 0` for the hidden tab's sessions |
| M1 | Coverage | MEDIUM | SC-006 (same final screen as desktop) | No task compared screens | T011 App-level test: pane emulator text = daemon `session.read` (same engine as the desktop's; spec 001 digests already tie desktop to the engine) |
| M2 | Coverage | MEDIUM | SC-004 200 ms | T016 checked presence, not time | T016 measures against a parallel `status.subscribe` |
| M3 | Coverage | MEDIUM | FR-002 renamable spaces | Rename was only in the key map contract | T008 lists the action; data-model Space.name |
| M4 | Coverage | MEDIUM | FR-003 prefix twice | Only in the story's independent test | T017 test |
| M5 | Security | MEDIUM | layout blob is untrusted input (disk via daemon, another client) | A crafted layout could nest deeply or reference arbitrary ids | data-model "Validation on restore": version check, depth ≤ 16, ratios clamped, unknown sessions pruned by `(id, created)`; daemon caps size 256 KiB and validates the key (no path traversal) |
| M6 | Security | MEDIUM | OSC 52 forwarding from panes | A program could write the owner's clipboard | Same policy as Windows Terminal/Ghostty defaults (write allowed, read never: OSC 52 queries are not forwarded); documented in research R11 |
| M7 | Underspecification | MEDIUM | spec "goto picker opens one in the focused pane" vs spaces per project | Opening a session of another project into the current tab mixes spaces | contracts/tui.md "Opening a session": switch to the session's space, then its focused pane (or a new tab) |
| L1 | Ambiguity | LOW | spec "inbox one key away" on small screens | Keyboard needs prefix + `i` | contracts/tui.md: one click on the inbox chip; prefix `i` from the keyboard (a prefix-free key would be stolen from the program) |
| L2 | Underspecification | LOW | Edge case "connection drop with --host" | Resume is spec 002's; the TUI only shows it | contracts/tui.md tab-bar state and pane title `reconnecting…`; no new resume code |
| L3 | Terminology | LOW | "status band" (spec) vs "status mark" (DESIGN.md) | Two words | "mark" everywhere (H1) |
| L4 | Process | LOW | AGENTS.md "ask the owner ≥ 3 questions" | Owner unreachable | Decisions recorded in research.md "Decisions taken during implementation" for review |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T009, T010, T011 |
| FR-002 | T006, T008, T011 |
| FR-003 | T007, T017 |
| FR-004 | T008, T011 |
| FR-005 | T012, T013, T014, T015, T023 |
| FR-006 | T014, T016 |
| FR-007 | T017, T018, T019, T020 |
| FR-008 | T012, T021 |
| FR-009 | T022 |
| FR-010 | T002, T003, T005, T006, T008, T011 |
| FR-011 | T024, T025 |
| SC-001, SC-002 | T027 |
| SC-003 | informal (owner), enabled by T019/T020 |
| SC-004 | T014, T016 |
| SC-005 | T011 |
| SC-006 | T011 |
| Context: `--host` everywhere | T026 |

Unmapped tasks: T001 (setup), T028–T030 (docs, verification, artifacts). Constitution alignment:
no violations after H2/H3.
