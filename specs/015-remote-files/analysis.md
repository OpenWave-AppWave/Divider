# Specification Analysis Report (/speckit-analyze, 2026-12-01)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0, dependency contracts (009 streams/protocol-v2/handover/instances, 012
protocol/client-api/data-model on branch `012-screenshot-paste`, 011 research R14 codes, 004 cli,
005 tui, 008 desktop-ui). No CRITICAL findings. HIGH findings were resolved in the artifacts
(owner reachable only through the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Underspecification | HIGH | FR-008, research R6 (first draft) | A file watched by inode goes silent after the first atomic save (rename over it), which is exactly how agents and editors write; the file card would stop reloading | File watches go through the parent folder filtered by name (R6, data-model `WatchHub.os`); T010 tests three successive replace-by-rename saves |
| H2 | Inconsistency | HIGH | Brief/research-m2 Q2 ("index updated from the watcher") vs FR-008 (watches only expanded folders) | A watcher-maintained index needs recursive watches, which the scoped-watch rule forbids (inotify limits, Zed #62545) | Index refreshed by a background re-walk when used after 10 s plus patches from watched folders (R7, FR-009); freshness gap recorded as plan Risk 5 |
| H3 | Ambiguity | HIGH | FR-014 resume vs concurrent use | Two windows uploading the same file produce the same deterministic `upload_id` and would write one part concurrently | Daemon-wide `active_uploads`; second open → `BUSY` (streams.md, data-model); spec edge case reworded; T018 test |
| H4 | Inconsistency | HIGH | Error constants `NOT_FOUND`, `EXISTS`, `BUSY`, `IO_ERROR` in `rpc::code` | Generic names would collide at merge with specs 016–020 written in parallel | Rust names `code::FS_*` (protocol.md, data-model, research R10, T002); wire numbers unchanged |
| H5 | Underspecification | HIGH | FR-029 drag-out vs GPUI API (resolver called once, local paths only, no Windows backend) | "Download to temp first" cannot finish before the pointer leaves the window for files over a few MB; blocking `GetData` on the UI thread would freeze Divider and Explorer | Download starts at drag start; patch posts `SHDoDragDrop` outside GPUI dispatch; delayed `CF_HDROP` via `IDataObjectAsyncCapability` + free-threaded marshaler, synchronous fallback 1 s then refuse; owner spike T028–T030 before finishing (R13, drag-out-windows.md) |
| H6 | Coverage | HIGH | SC-001, SC-006, SC-007 | No task measured them | T041 extended: daemon-side listing time, 50 fault-injected resumes, 100 fault-injected transfers/saves |
| M1 | Underspecification | MEDIUM | `fs.read` whole-file snapshot (≤ 16 MiB in memory) | Many concurrent reads could hold large buffers | At most 4 whole-file reads at once per daemon (streams.md); R20 budget |
| M2 | Underspecification | MEDIUM | File card preview of a 15 MB file | `read_file` would transfer 15 MB to show "too large" | `read_file(path, max)` stops after the header (`ReadFile::Skipped`) (client-api.md, desktop.md, T015) |
| M3 | Ambiguity | MEDIUM | Delete confirmation "number of files" | A recursive count of a big folder can take seconds | Dialog states "everything in it" and the direct item count only for loaded folders (desktop.md; spec Clarifications and US6 #4 reworded) |
| M4 | Inconsistency | MEDIUM | spec US8 (CLI) vs tasks phases | The CLI is the VPS-testable transfer surface, needed by US3's e2e tests | CLI implemented in Phase 5 (T023); Phase 10 keeps the TUI; US8 coverage unchanged |
| M5 | Underspecification | MEDIUM | Drag-out downloads vs one-transfer-per-host queue | A queued drag-out download would never be ready in time | Drag-out downloads bypass the queue (drag-out-windows.md) |
| M6 | Dependency | MEDIUM | 012 `upload.rs` not merged yet | 015's write path builds on it | T005 extends it or creates it with 012's documented interface; `paste.put` wire behaviour unchanged (streams.md "Relation to paste.put") |
| M7 | Dependency | MEDIUM | `RpcError.data` touches a 009 type | Another spec may add the same field | Plan Risk 3: reuse if already added; serde skip keeps v1 bytes identical (T002 test) |
| L1 | Terminology | LOW | "folder" (spec, UI) vs "dir" (wire `kind: "dir"`) | Mixed terms | UI and spec say folder; wire keeps `dir` (data-model) |
| L2 | Constitution | LOW | AGENTS.md "ask the owner ≥ 3 questions" | Owner unreachable for this pass | Round 9 #1/#6 answered the research's file questions; remaining choices in Clarifications and research "Decisions" |
| L3 | Coverage | LOW | Windows host behaviour (FR-033) | Cannot run on the VPS | Rule tables tested on every OS (T003), xwin clippy (T036), owner steps quickstart §4 |
| L4 | Dependency | LOW | Error/exit code ranges (009 10–12, 010 20–22, 011 30–32, 012 40, 014 60) | No overlap; 015 uses 70–79 and no new CLI exit code | protocol.md, cli.md |
| L5 | Dependency | LOW | Numbering: 011 research R14 note calls files "012"; 009 streams.md calls files "015" | Round 11 order makes files 015 | No contract depends on it |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T009, T014 |
| FR-002 | T009, T014 |
| FR-003 | T006, T011 |
| FR-004 | T005, T006, T018, T033 |
| FR-005 | T004, T005, T033 |
| FR-006 | T003, T031 |
| FR-007 | T003 |
| FR-008 | T010, T012 |
| FR-009 | T016 |
| FR-010 | T016, T017 |
| FR-011 | T024, T025 |
| FR-012 | T007, T008, T014 |
| FR-013 | T005, T018, T022 |
| FR-014 | T018, T020, T021, T023 |
| FR-015 | T011, T021 |
| FR-016 | T019, T021 |
| FR-017 | T018 |
| FR-018 | T041 (009 priorities reused) |
| FR-019 | T021, T022 |
| FR-020 | T013, T014 |
| FR-021 | T013, T014 |
| FR-022 | T012, T013, T014 |
| FR-023 | T015 |
| FR-024 | T017 |
| FR-025 | T025 |
| FR-026 | T022 |
| FR-027 | T022 |
| FR-028 | T022 |
| FR-029 | T026, T027, T028, T029, T030 |
| FR-030 | T032 |
| FR-031 | T034 |
| FR-032 | T023 |
| FR-033 | T003, T004, T036 |
| FR-034 | T012, T021, T025, T035 |
| FR-035 | T007, T039 |

| Success criterion | Tasks |
|---|---|
| SC-001 | T041 (daemon side), quickstart §2 rows 1–3 (owner, real RTT) |
| SC-002 | T010, quickstart §2 row 4 |
| SC-003 | T016, T041 |
| SC-004 | T024, T041 |
| SC-005 | T041 |
| SC-006 | T021, T023, T041 |
| SC-007 | T005, T018, T019, T041 |
| SC-008 | T006, T033 |
| SC-009 | T028–T030, quickstart §2 rows 14–17 |
| SC-010 | T041 |

Unmapped tasks: T001 (setup), T037 (relay boundary), T038 (docs), T040 (binary size), T042
(gates), T043 (artifacts) — infrastructure, intended.

## Constitution alignment

No violations. Complexity Tracking in plan.md justifies the new crates (grep family,
nucleo-matcher MPL-2.0), the vendored patch, the two-pass listing and `RpcError.data`.

## Metrics

35 functional requirements, 10 success criteria, 43 tasks; requirements with ≥ 1 task: 100 %;
CRITICAL 0, HIGH 6 (resolved), MEDIUM 7 (resolved), LOW 5.
