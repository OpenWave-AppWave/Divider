# Analysis: Smart File Tabs (speckit-analyze, 2026-12-08)

Cross-check of spec.md, plan.md, tasks.md, data-model.md, contracts/desktop.md and the constitution.

## Coverage

| Requirement | Tasks | Notes |
|---|---|---|
| FR-001 recency | T003 | |
| FR-002 switcher | T004, T006 | 150 ms delay in T006 |
| FR-003 positional | T005 | unchanged actions |
| FR-004 search | T007–T009 | palette command in T009 |
| FR-005 names | T010, T011 | |
| FR-006 auto-close | T012–T014 | |
| FR-007 pins | T003, T014 | |
| FR-008 path links | T015, T016 | |
| FR-009 groups | T017, T018 | |
| FR-010 counter | T019, T020 | |
| FR-011 open turn | T020 | group override from T017 |
| FR-012 sets | T021–T023 | |
| FR-013 set chip / Back | T022, T023 | |
| FR-014 persistence | T024 | |
| FR-015 unchanged | T005, T015 (URL precedence test) | terminals/diff cards untouched |

All 15 FRs and 8 stories have tasks; SC-003/004/007 map to unit tests in T007–T024.

## Findings

| ID | Severity | Finding | Resolution |
|---|---|---|---|
| A1 | Medium | spec said `settings.toml`; desktop settings are `desktop.json` | Fixed in spec, research, plan, data-model, quickstart |
| A2 | Low | "pin" meant preview→kept in spec 016 code | Renamed `Tabs::keep` (T003); spec uses "kept" for 016 meaning |
| A3 | Low | US7 says "tab group"; FR-009 groups by repo | Group override `GroupKey::Agent` (T017) makes the turn one group |
| A4 | Medium | Re-entrancy: workspace switching sets calls cards, cards open docs through the registry | Cards never read the workspace; registry is a separate entity; workspace calls cards from its own update (allowed: different entities) |
| A5 | Low | Relative paths use the session's starting folder, not a live cwd | Recorded in Assumptions and research R7 |
| A6 | Low | Agent counter refresh relies on status changes | Recorded as plan risk R-3 |

No constitution violations; no protocol change, codes 160–169 unused (research R11).
