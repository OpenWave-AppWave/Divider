# Implementation Plan: Remote Files

**Branch**: `015-remote-files` | **Date**: 2026-12-01 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/015-remote-files/spec.md`

## Summary

Each host's daemon gains a file service behind the new capability `files`: one-folder listings
with a gitignore-aware `ignored` flag, stat, scoped non-recursive watches with 100 ms batched
"path changed" notifications and rescan on overflow, create/rename/move/delete, a per-root
in-memory path index matched with `nucleo-matcher` for quick open, and three spec 009 stream
kinds — `fs.read` (file with version tag, or folder as tar), `fs.write` (conditional, verified,
atomic, resumable upload/save, or folder as tar) and `fs.search` (`grep-searcher` results as JSON
lines). Spec 012's `paste.put` keeps its wire contract and runs on the same receive-verify-commit
core. The client library adds typed calls, resumable `upload`/`download` with conflict choices and
safe local extraction, and watch re-subscription after reconnects. The desktop adds an explorer
card (Left dock, lazy gpui-kit Tree, ignored entries dimmed), a reusable read-only file card,
quick open, a search panel, drop-in upload, "Download to…", a transfers list, and drag-out to
Windows Explorer through a third local patch of the vendored `gpui-pre-windows` (temporary local
copy, `SHDoDragDrop`, delayed extraction when Explorer supports it). The TUI gets a `^B f`
find-file picker that opens `$EDITOR`; the CLI gets `divider files ls|get|put`. Error codes 70–79,
ADR-026.

## Technical Context

**Language/Version**: Rust stable ≥ 1.96 (edition 2024)

**Primary Dependencies**: existing — tokio, serde/serde_json, sha2 0.10, gpui-kit 0.11 (Tree,
DockArea Left placement, Command, input in code mode read-only, dialogs, notifications,
`prompt_for_paths`, `reveal_path`, `external_drag_payload`), `windows`/`windows-sys`. **Already in
the lock file, new to these crates**: `ignore` 0.4 (core), `notify` 8 (core), `tar` 0.4 (core,
client). **New**: `grep-searcher`, `grep-regex`, `grep-matcher` 0.1 (core), `nucleo-matcher` 0.3
(core, MPL-2.0). Justification: Complexity Tracking and research R19.

**Storage**: host files only. Upload parts in `~/.divider/upload/` (0700, 24 h sweep). Desktop:
`desktop.json` (`explorer.*`), drag temporaries in `%TEMP%\Divider\drag\` (24 h sweep). No new
persistent daemon state; nothing in the handover state.

**Testing**: cargo test — proto (serde round trips, `RpcError.data` absent/present, v1 decoding),
core unit tests (path/name rules per platform table, `ignored` computation on a fixture repository
with nested `.gitignore`, `.git/info/exclude` and a global excludes file, sorting and paging, etag
racy rule with `File::set_modified`, commit modes incl. symlink target and hard link, no-replace
create races, keep-both naming, archive extraction safety table, watch coalescing with injected
events and overflow, index build/refresh/patch/cap/LRU with a fake clock, search caps and cancel),
core in-process tests over real streams (read/write/search kinds end to end, refusal order,
resume after a cut connection, cancel cleanup, free-space refusal with an injected `statvfs`),
client tests (resume, restart on change, local sanitiser, tar round trips), desktop unit/headless
tests (contracts/desktop.md "Tests"), TUI insta snapshots, CLI e2e through the throwaway sshd
(`files put/get/ls`, handover mid-upload, conflicting saves), ignored long tests (1 GiB transfer
vs terminal echo; 100,000-file index and search timings). Windows code: compile + clippy via
`scripts/xwin.sh`; the drag-out spike and Windows host behaviour are owner steps (quickstart §2,
§4).

**Target Platform**: hosts Linux x86_64/aarch64, macOS, Windows 11 (platform rules in
`divider-core::fs::platform`); desktop Windows (primary, drag-out), macOS, Linux; TUI/CLI
everywhere.

**Project Type**: Rust workspace (proto, core, client, cli, desktop) + vendored
`gpui-pre-windows`.

**Performance Goals**: SC-001 (300 ms folder at 100 ms RTT), SC-002 (≤ 1 s change latency),
SC-003 (quick open ≤ 100 ms + RTT warm, 2 s cold at 100,000 files), SC-004 (first search results
≤ 1 s), SC-005 (≥ 80 % of `scp`, echo ≤ 2×), SC-010 (< 60 MB extra daemon memory).

**Constraints**: client never composes host paths; no partial files under final names; Bulk
priority for all content; listing pages < 1 MiB frames; no recursive OS watches; watches,
indexes, searches end with their connection; 009 compatibility rules; shared cargo target dir (no
parallel builds).

**Scale/Scope**: folders up to millions of entries (paged 5,000), indexes ≤ 300,000 files × ≤ 4,
4,096 watched paths per daemon, ≤ 2 searches per connection (4 per daemon), one transfer per host
and direction in the desktop, unlimited file size (free space reserve 64 MiB), drag-out ≤ 256 MiB.

## Constitution Check

| Principle | Gate | Status |
|---|---|---|
| I. Server owns the workspace | Listing, ignore rules, indexing, search, version tags and commits run in the host's daemon; clients get pages, top-N matches and streamed results only (research-m2 Q1 lesson); the client never builds host paths | ✅ |
| II. One protocol | Everything behind capability `files` (methods, notification, three stream kinds, `RpcError.data`); compatibility rules in contracts/protocol.md; desktop, TUI and CLI use the same client library; drag-out's marker files are a desktop-internal convention, not a protocol side channel | ✅ |
| III. Smallest complete change | Reuses 009 streams, 012's upload core, `ignore`/`notify`/`tar` already in the lock file; no debouncer crate (own 100 ms batching), `nucleo-matcher` without the `nucleo` pool, "path changed" notifications instead of event kinds, single selection, no trash, no copy, no multi-root, no polling fallback, read-only file card (editing is 016) | ✅ |
| IV. Agent-agnostic | Agents keep using the filesystem; conflicts protect any agent's writes; `divider files` is not pushed into the agent manual | ✅ |
| V. Test what can break | Parsers (paths, names, tar entries, JSON lines), persistence/data loss (atomic commit, resume, sweeps, conflict checks), concurrency (watch ref-counting, index refresh, search cancel, no-replace races), security (archive extraction, home/root delete guard, local name sanitising) all tested; UI headless + insta | ✅ |
| VI. Lightweight | Lazy one-folder listing, scoped watches, capped/idle-dropped indexes (≤ 18 MB each), Bulk priority with credit windows, nothing streamed unless a view needs it (SC-010) | ✅ |
| VII. Every machine is a host | One module per concern: `fs/platform` (paths, names, identity, commit, free space), `fs/watch` (notify backends), desktop `drag_out` + one vendored patch; Windows hosts covered by the same tests through `cfg` tables and xwin clippy | ✅ |

Re-checked after design: no change. AGENTS.md's "ask the owner ≥ 3 questions": round 9 #1 and
#6 answered the research's file questions; remaining choices are in spec Clarifications and
research "Decisions" (owner reachable only through the integrator).

## Project Structure

### Documentation (this feature)

```text
specs/015-remote-files/
├── spec.md, plan.md, research.md, data-model.md, quickstart.md, tasks.md, analysis.md
├── checklists/requirements.md
└── contracts/ protocol.md, streams.md, client-api.md, desktop.md, drag-out-windows.md, cli.md, tui.md
```

### Source Code (repository root)

```text
crates/divider-proto/src/
├── fs.rs                  # NEW: Entry, params/results, stream params/lines, limits, CAP/kind names
└── rpc.rs                 # methods fs.*, notification fs.changed, codes 70–79, RpcError.data
crates/divider-core/src/
├── fs/mod.rs              # NEW: FsService, RPC dispatch, error mapping (io::Error → 71–79)
├── fs/path.rs             # NEW: path/name validation, ~ expansion, identity, home/root guard
├── fs/platform.rs         # NEW: unix/windows: identity, no-replace rename, ReplaceFileW, fsync, free space
├── fs/list.rs             # NEW: listing, ignored (two-pass walker), sort, paging, stat
├── fs/etag.rs             # NEW: tag make/match (racy rule, hash ≤ 16 MiB)
├── fs/ops.rs              # NEW: create, rename, move, delete
├── fs/watch.rs            # NEW: WatchHub (notify), per-connection sets, 100 ms batching, rescan
├── fs/index.rs            # NEW: PathIndex, IndexCache, nucleo-matcher queries
├── fs/search.rs           # NEW: fs.search kind (ignore WalkParallel + grep-searcher)
├── fs/transfer.rs         # NEW: fs.read / fs.write kinds, archives (tar), resume, sweeps
├── upload.rs              # 012's core, extended: resume, commit modes, mode handling
├── paste/mod.rs           # 012: paste.put handler moved onto the extended core (no wire change)
└── server.rs              # capability, dispatch, kinds registration, connection cleanup, fs.changed send
crates/divider-client/src/
└── files.rs               # NEW: typed calls, read_file/write_file, search, upload/download, resume, sanitiser, tar
crates/divider-cli/src/
├── files.rs               # NEW: divider files ls|get|put
├── main.rs                # subcommand wiring
└── tui/finder.rs          # NEW: ^B f picker (+ keys.rs, view hint rows)
crates/divider-desktop/src/
├── files/mod.rs           # NEW: wiring, actions, palette commands
├── files/explorer.rs      # NEW: ExplorerModel + explorer card view (Tree, root line, context menu, dialogs)
├── files/file_card.rs     # NEW: read-only file card panel
├── files/quick_open.rs    # NEW: Command overlay
├── files/search.rs        # NEW: search panel
├── files/transfers.rs     # NEW: TransferList + footer view, upload/download flows, conflict dialog
├── files/drag_out.rs      # NEW: temp download, markers, resolver, sweep
├── keys.rs, settings.rs   # keys + collision tests; explorer settings
└── ui/workspace.rs        # Left dock panel, file cards in the split tree, focus → explorer root
vendor/gpui-pre-windows/src/
├── drag_source.rs         # NEW (patch 3): IDataObject + async capability, SHDoDragDrop
└── window.rs, platform.rs # patch 3 hooks; vendor/README.md lists the patch
docs/decisions.md          # ADR-026
```

**Structure Decision**: daemon file logic in `divider-core/src/fs/` with one module per concern
(platform differences confined to `fs/platform.rs` and `fs/path.rs`); the shared upload core stays
`upload.rs` (012); transfers, resume and local-safety rules live once in the client library so the
desktop and CLI share them; desktop UI in a new `files/` module next to `terminal/` and `ui/`; no
new crate.

## Complexity Tracking

| Item | Why needed | Simpler alternative rejected because |
|---|---|---|
| `grep-searcher` + `grep-regex` + `grep-matcher` | Streamed search with binary detection, BOM-aware decoding, mmap, fast literal/regex matching (FR-011) | `regex` + line loop: no binary detection/encoding handling and slower; shelling out to `rg`: not installed on hosts (Windows) |
| `nucleo-matcher` (MPL-2.0) | Path-aware fuzzy ranking for quick open on the daemon (FR-010, brief) | `fuzzy-matcher` ranks paths worse; writing a matcher is more code; full `nucleo` adds an unused worker pool. MPL-2.0 used unmodified is compatible with Apache-2.0 distribution (research R19) |
| `ignore`, `notify`, `tar` in core/client | gitignore semantics, OS change notifications, archives | Already in the lock file; re-implementing any of them is far larger |
| Vendored GPUI patch 3 (≈ 300 lines) | Round 9 #6: drag-out to Windows Explorer in M2; gpui-pre has no Windows backend | No toolkit path exists; virtual files need a new payload type in non-vendored gpui-pre |
| Two-pass listing for `ignored` | Flag ignored entries instead of hiding them (round 9 #1) | A per-folder gitignore matcher stack re-implements the walker's parent handling |
| `RpcError.data` | Machine-readable conflicts (current tag, existing path) | Parsing messages is fragile; new frame fields are impossible (009 merged) |

## Risks

1. **Drag-out depends on unverified Explorer behaviour** (async extraction through the
   free-threaded marshaler, GPUI repainting during the modal loop). Mitigation: spike T028–T030 first;
   the synchronous fallback is defined and small; "Download to…" covers the need.
2. **Spec 012 not merged when 015 starts**: `upload.rs` would not exist. Mitigation: T005 creates
   it with 012's documented interface; if 012 lands later, its `paste.put` moves onto it (012 plan
   risk 7 anticipates this).
3. **Sibling branches change shared files** (`rpc.rs` codes/capabilities, `server.rs`, desktop
   `workspace.rs`, `keys.rs`, `RpcError`): merge conflicts at integration; additive changes only.
   If another spec adds `RpcError.data` first, reuse it.
4. **Watch gaps**: network filesystems, `/mnt/c` in WSL and refused watches give no live updates;
   documented edge cases with Refresh.
5. **Index freshness** relies on 10-second re-walks and watched-folder patches; a file created in
   an unexpanded folder may take up to one re-walk to appear in quick open (US2 #3 says "shortly").
6. **Memory**: 4 capped indexes could reach ~72 MB; typical use is one index under 6 MB; idle drop
   after 10 min (SC-010 measured in T041).
7. **Windows sharing violations and antivirus** can make commits fail transiently (`BUSY`); no
   automatic retry beyond the client's normal error display.
8. **Hard-linked targets are rewritten in place** (not atomic) to keep links; rare in project
   trees, documented.
9. **Server binary size** grows with grep/nucleo crates (~1 MB [INFERENCE], T040 measures).
