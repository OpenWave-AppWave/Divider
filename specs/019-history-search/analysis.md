# Specification Analysis Report (/speckit-analyze, 2026-12-01)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0. The owner is reachable only through the integrator, so CRITICAL and HIGH
findings were resolved in the artifacts directly; each resolution is listed.

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Correctness | HIGH | research R2 (first draft), T014 | Flush trigger counted only newlines: one long line wrapping into thousands of rows on a narrow terminal could pass the 1,000-row pruning headroom and lose unjournaled rows | Pieces are bounded by 256 newlines **and** `256 × cols` bytes; unflushed rows stay < 768; residual case (`CSI n S`) recorded as a `gap lost` (R2, T013 tests, T014) |
| H2 | Correctness / data loss | HIGH | research R2 (first draft) | Shell `clear` (ED 2) erases the screen, which never scrolls into history: its lines were silently never recorded; a sequence split across two PTY reads escaped detection | ED 2 and RIS journal the screen above the cursor first; ED 3 flushes history; a chunk ending with a prefix of these sequences flushes immediately; cursor reset after the sequence avoids duplicates (R2, T013, T014) |
| H3 | Privacy | HIGH | research R2 toggle rule (first draft), protocol.md forget | Turning recording back on set the cursor to the active top: lines printed while off but still on screen would scroll into history later and be recorded; forget of a live session would re-record the visible text | Cursor := the terminal cursor's row on re-enable and after forget; live-screen search scans only from the cursor (R2, protocol.md, T031, T032) |
| H4 | Coverage | HIGH | spec SC-006 | No task proved that env-mode values never reach any history file or result | T017 integration test with a 010 grant: byte search of every file under the history folder, search hits and `history.read` → 0 occurrences |
| H5 | Coverage | HIGH | spec FR-019 | The indexer's rebuild path (corrupt / other schema) had a detection task but no rebuild behaviour | T016: rename, re-queue all sources newest first, `state = indexing` |
| H6 | Build risk | HIGH | research R14, plan Complexity | Bundled SQLite for `*-pc-windows-msvc` needs clang-cl under cargo-xwin; the VPS has no clang (`scripts/zig-windres`), so the Windows host binary would not build | T002 is a gate before any core task, with ordered options (zig-cc wrapper → prebuilt static lib → installing clang with owner consent); also flagged for spec 010 (`ring`) |
| M1 | Consistency | MEDIUM | data-model codes, client-api | Code 95 `INDEX_UNAVAILABLE` was defined but never sent | Removed; the state travels in `SearchEnd.state/note` and `HostSearch::Unavailable`; codes 90–94 |
| M2 | Consistency | MEDIUM | protocol.md `history.locate`, data-model `HISTORY_OFF` | `HISTORY_OFF` for locate and for `history.read` contradicted "existing history stays searchable" | `HISTORY_OFF` only for `session.record {record: true}` with recording disabled on the host; locate fails only with `LINE_GONE` |
| M3 | Coverage | MEDIUM | spec FR-023 | Honest-limits text had no CLI/TUI home | `divider search/history --help` paragraph (contracts/cli.md, T035); desktop help text (contracts/desktop.md); TUI users share the CLI help |
| M4 | Ambiguity | MEDIUM | spec clarification on matching vs research D5 | Draft said "ignoring Polish diacritics"; the verifier cannot reproduce SQLite's diacritic folding exactly | D5: case-insensitive, diacritics as typed; spec, quickstart "Known limits" updated |
| M5 | Underspecification | MEDIUM | desktop.md viewer | gpui-kit 0.11 `Editor` may lack scroll-to-row / readonly copy | T023 confirms the API first; fallback `v_virtual_list` recorded in research.md |
| M6 | Dependency | MEDIUM | research V1 | 010 may not expose env-mode values with a generation counter | T004 re-check; 019 adds a read-only accessor if missing (no wire change) |
| L1 | Scope | LOW | FR-014 vs TUI | TUI offers only the kind filter (no agent/project/time) | Accepted: the protocol, CLI and desktop carry the filters; TUI is the simplified client (ADR-005) |
| L2 | Terminology | LOW | spec FR-021 "8 characters" vs research "8 bytes" | Same threshold for ASCII keys | Left: the spec speaks to the owner; implementation uses bytes |
| L3 | Security | LOW | protocol.md | Any client of the host user (including agents inside sessions) can search every recorded session of that user | Accepted: same trust boundary as the user's files (round 1 #14, constitution I); "do not record" sessions contribute nothing |
| L4 | Platform | LOW | SC-002 handover | Handover exactness automated on Linux only | macOS via the owner's quickstart step 6; Windows has no handover (relay shares the store, T042) |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T013, T014 |
| FR-002 | T008, T013 |
| FR-003 | T013, T014, T044 |
| FR-004 | T006, T014, T031, T035 |
| FR-005 | T014, T017, T031 |
| FR-006 | T008, T014, T030 |
| FR-007 | T015, T041 |
| FR-008 | T025, T026, T027, T028 |
| FR-009 | T025 |
| FR-010 | T025–T028 |
| FR-011 | T025, T029, T033 |
| FR-012 | T029 |
| FR-013 | T005, T011, T017 |
| FR-014 | T017, T019, T020 |
| FR-015 | T014, T017 |
| FR-016 | T007 |
| FR-017 | T016 |
| FR-018 | T012, T016 |
| FR-019 | T011, T016 |
| FR-020 | T006 |
| FR-021 | T009, T013, T014, T025, T017 (SC-006) |
| FR-022 | T032, T034, T035, T038 |
| FR-023 | T034, T035 |
| FR-024 | T017, T018 |
| FR-025 | T018, T020, T040 |
| FR-026 | T033, T020, T035, T037 |
| FR-027 | T021, T022, T023, T037 |
| FR-028 | T023, T024, T038 |
| FR-029 | T030, T037, T038 |
| FR-030 | T020, T023 |
| FR-031 | T034 |
| FR-032 | T037, T038 |
| FR-033 | T019, T024, T035 |
| FR-034 | T039 |
| FR-035 | T005, T018, T036 |
| FR-036 | T040, T041, T043 |
| FR-037 | T015, T042 |

| Success criterion | Verified by |
|---|---|
| SC-001 | T044 bench |
| SC-002 | T013 (in-process), T043 (handover e2e) |
| SC-003 | T044 bench |
| SC-004 | T044 |
| SC-005 | T016 |
| SC-006 | T017 |
| SC-007 | T017 |
| SC-008 | T021, T022, T023 |
| SC-009 | T029 bench |
| SC-010 | quickstart step 1 (owner-timed) |

## Constitution alignment

No violations. Principle III: one new dependency (`rusqlite`), justified in research R5/R14 and
plan Complexity Tracking; no regex/watcher crates. Principle II: all features behind capability
`history`, agents use `divider search`. Principle VII: per-OS code confined to `history::disk`
and the existing lock helpers.

## Metrics

- Functional requirements: 37 · Success criteria: 10 · User stories: 6 · Tasks: 49 (1 done: ADR)
- Requirements with ≥ 1 task: 37/37 · Success criteria with a check: 10/10
- CRITICAL: 0 · HIGH: 6 (all resolved) · MEDIUM: 6 (resolved) · LOW: 4 (accepted)

## Next actions

`/speckit-implement` after specs 010, 011 and 014 are merged, starting with gate T002.
