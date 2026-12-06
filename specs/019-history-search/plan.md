# Implementation Plan: Session History Search

**Branch**: `019-history-search` | **Date**: 2026-12-01 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/019-history-search/spec.md`

## Summary

Each session's owner thread journals the emulator's plain text as lines leave the screen (and the
final screen at the end) into append-only segment files under `~/.divider/history/sessions/
<lineage>-<id>/`, with monotonic line numbers, time and gap marks, after redacting env-mode key
values held by the daemon (spec 010) and well-known token formats. Output is fed to the emulator
in pieces of at most 256 newlines and `256 × cols` bytes with a flush check between them, so
pruning (≥ 1,000 rows of headroom) cannot drop an unjournaled line, and screen clears and
scrollback erases are flushed first. One daemon
per host user and elevation (holder of `history/index.lock`) runs a low-priority indexer thread
that ingests journals and, read-only, Claude Code / Codex / omp transcripts (through spec 014's
allow-listed reader, incremental by offset with rewrite detection, newest first) into a SQLite
FTS5 trigram index (`detail=none`, contentless, rowid = time) — measured at 0.64 × the text. Every
daemon answers the new stream kind `history.search` (spec 009 streams, Bulk priority,
cancellable) from the shared index plus its live sessions' unjournaled text, verifying candidates
in Rust and streaming NDJSON hits; `history.read`, `history.locate`, `history.state`,
`history.forget` and `session.record` complete the API under capability `history`. Retention
(30 days), quota (2 GiB incl. index; ¼ per session) and a 1 GiB free-space guard run on the host
and are visible. Clients fan out over connected hosts only: the desktop's "Search history"
overlay with a read-only viewer card, jump-to-line in live panes and Resume for transcripts; the
TUI's `/` mode in the goto picker; `divider search` / `divider history` for owners and agents.
Across a handover journals are flushed at freeze and numbering continues in the new build.

## Technical Context

**Language/Version**: Rust stable ≥ 1.96, edition 2024.

**Primary Dependencies**: existing — `tokio`, `serde`/`serde_json`, `memchr` (newline counting,
literal redaction), `sha2` (head hash), `libc` (statvfs, setpriority, QoS), `windows-sys` 0.61
(+ feature `Win32_Storage_FileSystem` for `GetDiskFreeSpaceExW`), `ghostty-vt` 0.9
(`track_grid_ref`, plain formatter), `clap`/`ratatui`/`crossterm` (CLI/TUI), `gpui-kit` 0.11
(desktop). **New**: `rusqlite` 0.43 with `bundled` in `divider-core` only (MIT; research R5, R14).

**Storage**: host — `~/.divider/history/` (`history-admin/` for elevated Windows daemons):
`sessions/<lineage>-<id>/{meta.json, marks.tsv, <first line>.txt…}`, `index.db` (+ WAL),
`index.lock`; settings `[history]` in `settings.toml`. Clients store nothing.

**Testing**: `cargo test`. proto — serde of every new type, `fold`/`find` incl. multi-byte and
non-single-char lowercase, SourceId parse/format. core unit — journal flush rules on a real
emulator (wrapped lines straddling the boundary, ED 3/RIS split, alt screen, resize, 1,000,000-line
flood with no gap, cursor-lost gap, toggle gaps, line cap), segment rotation and lookup, marks,
meta rewrite, redaction (each pattern, env values, wrapped/split cases), index schema/rowid
ordering/query trigram builder/verification, ingestion (append, partial line, truncate, rewrite,
file gone), every extractor on fixtures, retention/quota/per-session cap/disk guard with a fake
free-space source, election and read-only search while another connection writes, crash recovery
marking, schema mismatch rebuild. core integration — real sessions through the daemon test
harness: search stream (live screen hits, index hits, limit/more, cancel within 200 ms,
refusals), `history.read/locate/forget/state`, `session.record`, helpers inherit, two daemons
(relay) sharing one store, handover flood (SC-002) in the existing ignored handover e2e.
client — NDJSON splitter, MultiSearch states and re-run after reconnect, `nearest_row`. CLI e2e
(`tests/local.rs`, private HOME) — search/show/forget/record/`--no-record`, exit codes, JSON.
TUI insta snapshots; desktop GPUI headless tests (contracts/desktop.md). Benchmarks (ignored
tests): SC-003 `cat` 100 MB recorded vs not, SC-001 query latency on a generated 1 GB store,
SC-009 echo latency and RSS during back-fill.

**Target Platform**: hosts Linux x86_64/aarch64 (static musl), macOS, Windows 11 x64/arm64 (native
daemon, spec 007); clients desktop Windows/macOS/Linux, TUI and CLI everywhere.

**Project Type**: Rust workspace (proto, core, client, cli, desktop).

**Performance Goals**: SC-001 (first hit ≤ 1 s, all ≤ 2 s on 1 GB), SC-003 (≤ 10 % output
overhead), SC-004 (findable ≤ 5 s / ≤ 30 s), SC-007 (cancel ≤ 200 ms), SC-009 (echo unaffected,
RSS + ≤ 15 MB).

**Constraints**: never lose a recorded line or delay terminals; nothing secret on disk that the
redaction set knows; history private to the host user; owner VPS root disk 1.6 GB free (guard);
shared `target` dir (no parallel builds); no clang on the VPS for MSVC C builds (R14 gate);
protocol additive behind `history`.

**Scale/Scope**: ≤ 100 sessions per daemon; history ≤ 2 GiB per host user; ~5,000 transcript files
(≈ 2 GB JSONL in 30 days on the owner's VPS → ≈ 220 MB extracted text).

## Constitution Check

| Principle | Gate | Status |
|---|---|---|
| I. Server owns the workspace | Journals, index and transcripts stay on the host; clients only view results; recording survives client loss, daemon restart and handover | ✅ |
| II. One protocol | Everything behind capability `history` (stream kind + 5 methods + 2 fields); CLI/TUI/desktop/agents use the same API; agents get `divider search` | ✅ |
| III. Smallest complete change | One new crate (`rusqlite`, justified R5/R14 vs Tantivy/ripgrep/home-made); journals are plain files; no regex crate (hand-written token scanner); no file watcher crate (stat polling); no ranking, no fuzzy, no export; viewer reuses gpui-kit `Editor`; TUI viewer = copy mode; never cut: redaction, permissions, disk guard, crash recovery | ✅ |
| IV. Agent-agnostic | Terminal text for every program; transcripts via per-agent extractors (adapters second) for the three agents the owner uses; read-only, no agent credentials read (014 allow-list never opens auth files) | ✅ |
| V. Test what can break | Parsers (3 extractors, NDJSON, SourceId), persistence (segments, index, retention, crash), concurrency (election, readers vs writer, handover), security (redaction, permissions, allow-list), lossless journaling flood test | ✅ |
| VI. Lightweight | Indexer is one low-priority thread, throttled back-fill, 4 MiB SQLite cache, idle connections closed; journaling costs a counter per read plus formatting of new text; Bulk priority for results; RSS budget SC-009; binary growth measured (T046) | ✅ |
| VII. Every machine is a host | Platform differences in one place each: `history::disk` (free space, thread priority), `index.lock` via the existing lock helpers (flock / `File::try_lock`), folder ACL via spec 007's `~/.divider`; handover hooks only where 009 has handover; Windows relay case covered by the shared store | ✅ |

Privacy (round 11 #8, constitution I "never lose work" vs storing terminal text): recording is the
owner's explicit decision; per-session off switch, forget, private files, honest help (FR-023).

## Project Structure

### Documentation (this feature)

```text
specs/019-history-search/
├── spec.md, plan.md, research.md, data-model.md, quickstart.md, tasks.md, analysis.md
├── checklists/requirements.md
└── contracts/
    ├── protocol.md     # capability, stream kind history.search, methods, codes, relay, handover
    ├── storage.md      # journal writing, disk guard/limits, index, indexer, redaction, recovery
    ├── sources.md      # transcript homes, reading, extractors, resume rules
    ├── client-api.md   # proto history types, Client methods, SearchStream, MultiSearch, nearest_row
    ├── cli.md          # divider search / history …, --no-record, skill section
    ├── desktop.md      # Search history overlay, opening hits, viewer card, recording controls
    └── tui.md          # / in goto, list, viewer pane, ^B W
```

### Source Code (repository root)

```text
crates/
├── divider-proto/src/
│   ├── history.rs              # SearchParams/Filters, SourceInfo, Hit, SearchEnd, SearchLine,
│   │                           # HistoryState, Read/Locate types, SourceId, fold(), find(), limits
│   ├── rpc.rs                  # capability HISTORY, methods, stream kind name, codes 90–94,
│   │                           # CreateOptions.record, SessionInfo.record
│   └── skill.md                # "Recall past work" section
├── divider-core/src/
│   ├── history.rs              # Store: folder checks, settings, election (index.lock), API for
│   │                           # server/session, crash recovery at start
│   ├── history/journal.rs      # per-session Journal: flush rules (R2), lines/marks/segments,
│   │                           # meta.json, feed splitting helper, final flush
│   ├── history/files.rs        # segment naming/lookup/read ranges, marks.tsv, meta read/write
│   ├── history/redact.rs       # redaction set (010 env values) + token scanner
│   ├── history/index.rs        # SQLite schema, rowid allocation, chunk insert/delete, query
│   ├── history/indexer.rs      # thread: queue, journal + transcript ingestion, retention, quota,
│   │                           # optimize/vacuum, progress, skipped counters
│   ├── history/transcripts.rs  # discovery (014 allow-list globs, homes), TrackedFile reading,
│   │                           # rewrite detection, common extraction and chunking
│   ├── history/transcripts/{claude,codex,omp}.rs   # per-agent extractors + resume argv
│   ├── history/search.rs       # stream kind handler: validation, live scan, index scan + verify,
│   │                           # NDJSON writer, cancellation, read/locate/forget/state handlers
│   ├── history/disk.rs         # free_bytes(), low-priority thread setup (per OS)
│   ├── history/tests.rs, history/testdata/          # unit tests and transcript fixtures
│   ├── vt.rs                   # plain text of a row range (tracked ref → active top), logical
│   │                           # line walk for locate
│   ├── session.rs              # feed splitting + journal hook, ED3/RIS split, finalize/kill
│   │                           # flush, Cmd::{HistoryScan, HistoryLocate, SetRecord, Forget}
│   ├── server.rs               # stream kind + methods registration, create option, inherit
│   ├── handover.rs             # SessionState.history, freeze flush, lock release, resume
│   ├── relay.rs                # forwarding of history.locate / session.record / forget
│   ├── settings.rs             # [history] table with bounds
│   ├── paths.rs                # history / history-admin folder
│   └── daemon.rs               # store open + recovery + election at start
├── divider-client/src/
│   ├── lib.rs                  # history_* methods, session_record, CreateOptions.record gate
│   └── history.rs              # SearchStream (NDJSON), MultiSearch, nearest_row
├── divider-cli/src/
│   ├── history.rs              # search / history / show / forget / record verbs, output
│   ├── main.rs, agent.rs       # subcommands, --no-record on run/new
│   └── tui/{history.rs, app.rs, keys.rs, view.rs}  # / mode, viewer pane, ^B W, ^B /
└── divider-desktop/src/
    ├── ui/history.rs           # search overlay, result list, viewer card
    ├── ui/palette_view.rs      # "Search history…", "New terminal … (not recorded)"
    ├── ui/pane.rs              # menu items, "not recording", locate scroll + highlight
    ├── ui/workspace.rs         # open hit / viewer card / resume
    ├── keys.rs                 # Ctrl+Shift+H (⌘⇧H; Ctrl+Shift+F is 015 search in files)
    └── remote.rs               # history calls through divider-client
```

**Structure Decision**: no new crate of ours. The history store is a `divider-core` module (it
lives with the sessions it records); shared wire types and the fold/find rules go in
`divider-proto` so the daemon's verifier and every client's highlighter agree; fan-out and the
jump helper go in `divider-client`, shared by desktop and CLI/TUI. Only `divider-core` links
SQLite.

## Complexity Tracking

| Tension | Why needed | Simpler alternative rejected because |
|---|---|---|
| New C dependency (`rusqlite` bundled SQLite) and its MSVC cross-build without clang on the VPS (R14) | FTS5 trigram gives substring search with durable incremental updates, deletes and 0.64 × text index size (measured) | Tantivy: worse for code/paths, heavier; ripgrep over files: escaped JSON, GB-scale scans per query; home-made index: re-implements durability. T002 gates the cross-build first |
| A background indexer thread per host user | Ingestion of GBs of transcripts must not run on session threads or the async runtime | Ingest on demand at query time: first query would take minutes |
| Storing terminal text on disk (privacy) | Owner decision round 11 #8 | Not storing: the feature cannot exist; mitigations FR-004/FR-021–FR-023 |
| Feed splitting at 256 newlines in the session hot path | Only way to guarantee no line is pruned before it is journaled (R2) | Timer polling loses lines on floods; libghostty exposes no scroll callback |
