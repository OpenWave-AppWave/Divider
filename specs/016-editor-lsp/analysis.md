# Specification Analysis Report (/speckit-analyze, 2026-12-01)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0, dependency contracts (009 streams/protocol-v2/handover/instances on `main`; 015
spec/protocol/streams/client-api/desktop/research on branch `015-remote-files`; 004 cli; 005 tui;
008 desktop-ui; 018 protocol/research for stream priorities), gpui-base 0.11.0 sources. No CRITICAL
findings. HIGH findings were resolved in the artifacts (owner reachable only through the integrator).

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Underspecification | HIGH | FR-010, gpui-kit `RopeExt` | gpui-kit treats LSP columns as Unicode scalars (utf-32) while LSP defaults to utf-16: completions, diagnostics and edits would land in wrong columns on non-ASCII lines | Offer `["utf-32","utf-16"]`, server's choice sent in status, client converts (research R4, client-api `encoding`, T015, T026 tables with emoji/CJK) |
| H2 | Inconsistency | HIGH | US3 #5 (definition into libraries) vs root rule | A library file opened from "Go to definition" resolves to its own root (`~/.cargo/registry/…/Cargo.toml`) and would start one rust-analyzer per crate | Navigation rule: documents opened from server S outside S's root stay with S (research R7, desktop.md "Opening files" `origin`, T018) |
| H3 | Underspecification | HIGH | FR-027, 009 handover.md | Servers are daemon children: left running they keep pipes that close at `execv` and become unreaped children of B; stopping them during *prepare* would kill them on a refused handover | Stop in the commit step (after `--check-handover` and the answer, before `execv`), kill + reap ≤ 2 s, nothing in the handover state (research R9, servers.md "Handover", T033 incl. refused case) |
| H4 | Underspecification | HIGH | FR-016 "on PATH" | The daemon starts from `sh -s` over SSH/`wsl.exe`; its PATH lacks rustup, nvm and Go folders, so "no server found" would be the norm | Login environment resolved once through `$SHELL -l -i -c` with a marker and fallback; Windows PATH from the registry (research R6, servers.md, T008) |
| H5 | Coverage | HIGH | Context ("agents write the same files"), R3 (no client file watching) | Servers must notice agent edits to files the editor has not opened; without client-side `didChangeWatchedFiles` some servers would go stale | Verified rust-analyzer falls back to its own watcher; gopls gets `fileWatcher: "fsnotify"`; T030 checks pyright/tsserver/clangd and adds their watcher option if needed; plan Risk 2 |
| H6 | Underspecification | HIGH | SC-004, 009 priorities | `lsp` data at 009's FIFO `Bulk` would queue behind a running transfer's window (≤ 1 MiB) | Additive 009 rule: a kind may declare its data priority; `lsp` uses `Background` (protocol.md, research R1, T005, T042 measures) |
| H7 | Coverage | HIGH | Constitution V, AGENTS.md toolchain | The Linux host cannot build the desktop's `gui` feature, so editor logic inside GPUI views would be untested | Pure modules (`text`, `sync`, `model`, `workspace_edit`, `problems`) on non-optional `ropey`/`lsp-types` (both locked), tested with `--no-default-features` (data-model, T017, T018, T024, T026, T028, T031) |
| H8 | Underspecification | HIGH | FR-020, ADR-009 multi-client | Two clients sending incremental changes for the same document against different buffers corrupt the server's copy | Last-editor-drives rule with `$/divider/documentTaken` and full-text resync; daemon-owned versions (lsp-stream.md "Documents", T013 two-stream tests) |
| M1 | Underspecification | MEDIUM | FR-011 | A rename result applied after the buffer changed, or a partially failing multi-file edit, could corrupt text | Request-time revision check (discard), per-file all-or-nothing, conditional writes with conflict skip and summary (research R14, T028 with the SC-007 20-file run) |
| M2 | Dependency | MEDIUM | FR-024 vs 015 `read_file` (≤ 16 MiB) | The large-file view needs up to 64 MiB | Client-only cap raised to 64 MiB, hash-less tags above 16 MiB (client-api.md, T016) |
| M3 | Inconsistency | MEDIUM | Keys: gpui-kit macOS Cmd+Shift+F = replace vs 015 search; 008 Cmd+D split; Cmd+Alt+arrows focus | Editor context would shadow workspace keys on macOS | Replace rebound to Cmd+Alt+F; Cmd+D and Cmd+Alt+Up/Down documented exceptions inside editors (research R18, FR-026, US7 #3, T022/T038 tests) |
| M4 | Underspecification | MEDIUM | Root rule | A loose file in `~` would make home the root and index the whole home folder | `no_root` (servers.md "Roots", protocol `Resolved.reason`, T010) |
| M5 | Inconsistency | MEDIUM | Spec edge case (failed server) vs daemon retry | Spec promised a retry on opening a new file after 1 minute; the hub reuses the failed conn | Spec: failed until Restart; daemon still retries for new streams after 60 s (other clients) |
| M6 | Underspecification | MEDIUM | Completion | gpui-kit has no snippet engine; snippet completions would insert `$1` placeholders literally | `snippetSupport: false` (research R3) |
| M7 | Underspecification | MEDIUM | SC-006 | Find over a 64 MiB large view on the UI thread blocks the window | Search off the UI thread above 1 MiB (T036) |
| M8 | Inconsistency | MEDIUM | `divider lsp stop` vs desktop reconnect logic | Automatic re-open would undo a deliberate stop | `stopped` not caused by the window's Restart → "stopped" state, no automatic re-open (desktop.md LspHub 5, quickstart §5) |
| L1 | Terminology | LOW | "file card" (015) vs "editor card" | Mixed terms | Spec and contracts: 015's file card becomes the editor card |
| L2 | Constitution | LOW | AGENTS.md "ask the owner ≥ 3 questions" | Owner unreachable for this pass | Round 9 #2 answered the research's editor question; remaining choices in Clarifications and research "Decisions" |
| L3 | Coverage | LOW | FR-028 (Windows hosts), GPUI views | Cannot run on the VPS | URI tables tested for both platforms on every OS, xwin clippy (T039), owner steps quickstart §2, §4 |
| L4 | Dependency | LOW | Error code ranges (009 10–12, 010 20s, 011 30s, 012 40s, 013 50s, 014 60s, 015 70–79, 018 80s, 019 90s) | No overlap | 016 uses 100–105, reserves 106–109; no new CLI exit code |
| L5 | Dependency | LOW | 018 port streams | 018 keeps `Bulk` for forwarded connections | The per-kind priority rule is available to 018 but not required by it |
| L6 | Ambiguity | LOW | Problems positions for files not open | Columns of unopened files are shown in the server's encoding (utf-16) | Accepted: off by a few columns only on non-ASCII lines; exact once the file is opened |

## Coverage summary

| Requirement | Tasks |
|---|---|
| FR-001 | T020 |
| FR-002 | T020, T022 |
| FR-003 | T003, T017, T019, T020, T021 |
| FR-004 | T018, T020 |
| FR-005 | T017, T018, T020 |
| FR-006 | T018, T023 |
| FR-007 | T024 |
| FR-008 | T024, T025 |
| FR-009 | T026, T027 |
| FR-010 | T021, T027, T029 |
| FR-011 | T028, T029 |
| FR-012 | T027 |
| FR-013 | T014, T015, T027 |
| FR-014 | T031, T032 |
| FR-015 | T013 |
| FR-016 | T003, T009, T010, T014 |
| FR-017 | T012, T014 |
| FR-018 | T005, T013, T014 |
| FR-019 | T004, T013 |
| FR-020 | T013 |
| FR-021 | T007 |
| FR-022 | T008, T012 |
| FR-023 | T034, T035 |
| FR-024 | T016, T036 |
| FR-025 | T037 |
| FR-026 | T022, T038 |
| FR-027 | T027, T033, T035, T040 |
| FR-028 | T004, T008, T012, T039 |
| FR-029 | T014, T041 |

| Success criterion | Tasks |
|---|---|
| SC-001 | quickstart §2 rows 1–3 (owner, frame budget on Windows) |
| SC-002 | T024 (state machine), quickstart §2 rows 13–14 (latency) |
| SC-003 | T024 (100 interleavings) |
| SC-004 | T005, T042 |
| SC-005 | T033, T035 |
| SC-006 | T036, quickstart §2 row 21 |
| SC-007 | T028, quickstart §2 row 9 |
| SC-008 | quickstart §2 (owner) |
| SC-009 | T012 (idle stop), T042 (memory) |

Unmapped tasks: T001 (setup), T011 (test support), T030 (server behaviour verification for H5), T043
(docs), T044 (gates), T045 (artifacts) — infrastructure, intended.

## Constitution alignment

No violations. Complexity Tracking in plan.md justifies the daemon-side multiplexer, the 009 per-kind
priority, login-environment resolution, the 15 grammars, the large-file view and `lsp.lines`.

## Metrics

29 functional requirements, 9 success criteria, 45 tasks; requirements with ≥ 1 task: 100 %;
CRITICAL 0, HIGH 8 (resolved), MEDIUM 8 (resolved), LOW 6.
