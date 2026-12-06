# Research: Session History Search (spec 019)

Inputs: `docs/research-extras.md` ("Search"), `docs/decisions.md` round 11 #8 (and round 9 #5,
round 10), the current code, specs 009 (merged), 010, 011, 014 (branches), and measurements on the
development VPS (2026-12-01). Every choice below is final for this spec unless marked
[UNVERIFIED]; unverified points have a gate task in tasks.md.

## Current code the design reuses

| Code | What it gives 019 |
|---|---|
| `divider-core/src/vt.rs` `plain_text`, `whole_screen`, `active_area` | The emulator's plain-text formatter (`Format::Plain`, `with_unwrap(true)`): logical lines, wrapped rows joined, no escapes. The journal is this text, cut at the history/screen boundary. |
| `vt.rs` `SCROLLBACK_LINES = 10_000`, `SCROLLBACK_LIMIT = 11_000` | libghostty prunes whole pages once history passes 11,000 rows and keeps at least 10,000: at least 1,000 rows of headroom between "scrolled into history" and "pruned". R2 relies on it. |
| `ghostty_vt::Terminal::track_grid_ref` | A reference that follows a row through scrolling, pruning and reflow, and reports `has_value() == false` once its row was pruned. Used as the journal cursor. |
| `session.rs` `Owner::feed` (one thread per session owns ring, emulator, status) | The single place every output byte passes; the journal hooks in after `term.vt_write`. |
| `session.rs` `finalize`, `server.rs` kill path | End of program / removal: final-screen flush points. Today an exited session lives only in RAM until `kill` (`session.rs` ~935–960, `server.rs` ~577). |
| `streams.rs` `Kinds`, `Opener`, `StreamIo` (spec 009) | Registration of a production stream kind and its credit-aware `send`, `abort`, cancellation flag. |
| `handover.rs` `SessionState` (spec 009) | Per-session state crossing the exec; 019 adds one optional field. |
| `relay.rs` forwarding table (spec 009) | `history.locate` and `session.record` join the per-session forwarded methods. |
| `settings.rs` (`settings.toml`, defaults on error) | A `[history]` table, same loading rules. |
| `paths.rs` `Paths { root, elevated, state }` | `history` / `history-admin` folder next to `state`. |
| spec 014 `usage/files.rs` (`allowed`, `open`, `TrackedFile`) | Allow-listed transcript paths per agent, canonicalise-then-match, tail reader with truncation detection. 019 enumerates the same globs and opens only through `files::open`. |
| spec 004 CLI (`--host`, JSON when piped, `{"error": …}`, exit codes) | Conventions of `divider search` / `divider history`. |
| spec 005 TUI picker, copy mode, prompt line | `/` mode inside the goto picker; viewer = a read-only pane in copy mode. |
| spec 008 command palette (`ui/palette_view.rs`, gpui-kit `Command`) | "Search history" mode of the palette. |

Nothing is written to disk by the daemon about session output today.

## R1 — Journal source: emulator text, not raw bytes

Agent TUIs repaint lines in place (spinners, status bars, Ink's redraws); raw PTY bytes are
cursor motions and colour codes that never form the text the owner saw. The emulator already
resolves them, and `Format::Plain` + unwrap gives one logical line per printed line. The journal
therefore records what *scrolls into history* (finished lines), plus the final screen.

Consequences, accepted:
- Alternate-screen programs (vim, htop, some agent UIs) never scroll into the primary history;
  nothing of them is recorded. Transcripts cover the agents (R8).
- In-place repaint of the bottom region is never recorded until it scrolls off, which is exactly
  what the owner calls "printed".
- Ink-style full redraws on resize may scroll a duplicate of the visible region into history;
  those duplicates are recorded as printed (rare, harmless).

## R2 — Detecting lines that leave the screen, without losing any

Per session (owner thread):

- **Cursor**: a `TrackedGridRef` at the first history row not yet journaled (or "at the active
  area's top" when everything is journaled). `next_line: u64` = number of the next line to record.
- **Flush**: format the rows from the cursor to the row above the active area's top with the plain
  formatter (selection = that range, unwrap on), split into logical lines, drop the last logical
  line if its last row is a soft-wrapped row continuing onto the screen (it is not finished yet),
  append the rest, move the cursor.
- **When to flush** — after feeding a piece of output in which the number of newline bytes since
  the last flush reaches 256, plus the cases below. A single PTY read can contain up to 64 KiB of
  newlines, or one long line that wraps into thousands of rows on a narrow terminal — more than
  the pruning headroom (1,000 rows). So `feed` splits a chunk into pieces of at most 256 newlines
  and at most `256 × cols` bytes (every cell needs ≥ 1 byte, so a piece adds ≤ 512 rows; memchr
  count; a no-op for ordinary chunks), feeds the pieces in order and checks between them; the
  flush runs when 256 newlines were fed or `term.scrollback_rows()` grew by ≥ 256 since the last
  flush (a cheap `get`). Unflushed rows stay below 256 + 512 = 768, so every flush happens ≥ 232
  rows before a prune could reach the cursor. Scrolling sequences that add many rows in few bytes
  (`CSI n S` with a huge n) can still
  outrun it; the cursor-lost rule below records the gap.
- **Before erasing**: if a chunk contains `ESC [ 3 J` (ED 3), `ESC [ 2 J` (ED 2) or `ESC c` (RIS)
  while the primary screen is active, the chunk is split before the sequence and history is
  flushed first; for ED 2 and RIS the screen's logical lines from the active top to the terminal
  cursor's row (trailing blanks dropped) are journaled too, because a cleared screen never
  scrolls into history (shell `clear`). After the sequence is fed, cursor := active top, so rows
  a terminal might move into history on ED 2 are not journaled twice. A chunk that *ends* with a
  prefix of these sequences (`ESC`, `ESC [`, `ESC [ 2`, `ESC [ 3`) triggers the history flush
  right away (no bytes are held back), so a sequence split across two reads is still covered.
  Agent UIs that clear the whole screen on resize add one journaled copy of their visible area;
  accepted (rare, it was on screen).
- **Program end / removal**: flush history, then the screen's logical lines (trailing blank lines
  dropped).
- **Recording toggled off**: flush, then stop. **Toggled on** (and after `history.forget` of a
  live session): cursor := the row holding the terminal cursor on the primary screen (its last
  row when the alternate screen is active), so everything printed while off — in history *and*
  still on screen — is never recorded; a `gap not_recording` mark is written. Live-screen search
  scans only from the cursor too.
- **Handover freeze** (009 step 6.2): flush, write buffered bytes, `fsync` not required (same
  process continues after `exec`; the page cache survives).
- **Cursor lost** (`has_value() == false`: should not happen given the rule above, e.g. after a
  `scrollback_max_lines` change): cursor := oldest history row, `gap` mark "lines lost".

Cost: formatting is proportional to new text; the check after each piece is a counter compare.
Benchmark gate in tasks (SC-003: ≤ 10 % on `cat` 100 MB).

Rejected: polling on a timer (a flood outruns any interval and loses lines to pruning); hooking
libghostty's page list (no such API in `ghostty-vt` 0.9); journaling the raw ring (R1).

## R3 — Line numbers, gaps, times

- `line` numbers start at 1, count recorded logical lines, never reuse. Lines that were never
  recorded (not recording, paused for disk, lost) do not consume numbers; a **mark** records the
  gap after the last recorded line (`gap` with reason). The owner never sees renumbering.
- Line text: control characters except TAB removed; capped at 65,536 bytes (cut on a UTF-8
  boundary + ` «cut»`).
- Times: a `time` mark `(line, unix_ms)` is written at the first flush of each second that
  records lines. A line's time is that of the latest time mark at or before it ("recorded at",
  ±1 s). No per-line timestamp is stored.
- Screen hits of live sessions (R10) get provisional numbers `next_line + i` and are flagged
  `on_screen`; they are not promised to keep that number.

## R4 — Journal storage: append-only text segments

```
~/.divider/history/                     (0700; Windows: elevated daemons use history-admin/)
  sessions/<lineage>-<id>/              one per recorded session (spec 009 lineage + session id)
    meta.json                           SessionMeta (data-model.md), atomic rewrite on change
    marks.tsv                           append: "<line>\t<kind>\t<value>\n" (time, gap, cut)
    000000000001.txt                    segment: lines from 1, '\n'-terminated, ≤ 8 MiB
    000000052318.txt                    next segment, named by its first line number
  index.db, index.db-wal, index.db-shm  R5 (0600)
  index.lock                            R6
```

- Segments make trimming the oldest text of a session (per-session cap, retention) a file delete,
  and finding line N a directory listing plus a forward scan inside one ≤ 8 MiB file (the indexer
  stores byte offsets of chunk starts, so the viewer seeks).
- Writes go through a per-session `BufWriter` flushed to the OS at every flush point and at least
  every 1 s; a crash loses at most that second (FR-007, edge case). No fsync per line.
- Files are created with mode 0600 (Unix) and inherit `~/.divider`'s ACL on Windows (spec 007
  created it private); the folder is checked to be a real directory owned by the user, not a
  symlink, before use (same check as spec 012's paste folder).
- Why not lines in SQLite: the journal must work when the index is locked by another daemon,
  being rebuilt or corrupt (R6); plain files are the rebuild source and stay readable with `less`.

## R5 — Index: SQLite FTS5, trigram tokenizer, `detail=none`, contentless

Measured on this VPS (2026-12-01; Python's sqlite3 3.45.1, 60 omp transcripts of the last 30
days, 104 MB of JSONL, extracted per R8 to 10.6 MB of text in 15,220 chunks ≤ 4 KiB):

| FTS5 table | Index size | Query `handover` (88 hits) / `the` (5,539) |
|---|---|---|
| `tokenize=trigram`, `detail=full` | 29.4 MB (2.8 × text) | 1.5 ms / — |
| `tokenize=trigram`, `detail=none`, `content=''`, `contentless_delete=1` | **6.8 MB (0.64 × text)** | 1.5 ms / 3.1 ms (all candidates verified as real matches) |

Choice: `CREATE VIRTUAL TABLE fts USING fts5(text, tokenize='trigram', detail=none, content='',
contentless_delete=1)`.

- `detail=none` stores no positions, so phrase queries are unavailable; the query is the AND of
  the query's distinct trigrams (`"abc" AND "bcd" AND …`, each quoted, `"` doubled; at most 32
  trigrams, spread evenly over long queries). That yields a superset of chunks; every candidate is
  verified by the daemon (R10), which it must do anyway to find the matching line inside a chunk.
- `content=''` + `contentless_delete=1` (SQLite ≥ 3.43): the FTS table holds no text; rows are
  deleted by rowid. Text lives once: journal text in segment files (chunk rows hold line range and
  byte offset), transcript text in the `chunk` table (the only extracted copy).
- Case: the trigram tokenizer folds case by default (`case_sensitive 0`), applied to both the
  indexed text and the query. Diacritics are **not** removed (D5): the daemon's verifier and the
  clients' highlighter use one Rust fold (`divider_proto::history::fold`: per character, the
  lowercase mapping when it is a single character, otherwise the character), which matches
  SQLite's simple case folding except for rare multi-character foldings; there the verifier is
  authoritative (a false candidate is dropped, never shown).
- **Ordering**: rowids are assigned as `(unix_ms << 20) | n` (n = per-millisecond counter, bumped
  on collision); `ORDER BY rowid DESC` is FTS5's native fast order, so results are exactly newest
  first, also during back-filling (rowid follows the text's own time, not insertion order).
- Minimum query: 3 characters (one trigram); shorter → `QUERY_TOO_SHORT`.
- Maintenance: after each back-fill pass and daily, `INSERT INTO fts(fts) VALUES('optimize')`
  under the indexer's low priority; `PRAGMA auto_vacuum=INCREMENTAL` set at creation and
  `incremental_vacuum` after deletions, so retention shrinks the file.
- Memory: `cache_size=-4096` (4 MiB), `mmap_size=0`, `temp_store=FILE` (no big sorts are issued);
  connections closed after 60 s idle (SC-009 budget).
- Total disk ≈ text × 1.7 (text + 0.64 index + chunk metadata) for transcripts; journal text
  (contentless chunks) measured in T046: index = 0.38 × the journal text, so ≈ 1.4 × in total.

Rejected: Tantivy (word tokenizer is poor for code and paths, segment management, larger binary
— research-extras); ripgrep over raw JSONL (escaped JSON, GB-scale folders, no incremental state);
a home-made trigram index (re-implementing SQLite's durability and merging).

Crate: `rusqlite` with feature `bundled` (current 0.43, MIT; bundled SQLite ≥ 3.45 is required by
rusqlite itself, so `contentless_delete` and trigram are present; FTS5 is compiled in by
`libsqlite3-sys`'s bundled build). Only `divider-core` links it. T002 checks
`PRAGMA compile_options` contains `ENABLE_FTS5` in a unit test.

## R6 — One indexer per host user, any number of readers

- The indexer is the daemon holding `history/index.lock` (`flock` on Unix, `File::try_lock` on
  Windows as spec 007's daemon lock). A daemon tries at start and every 30 s; the holder ingests
  every journal under `history/sessions/` and every transcript.
- Every daemon writes only its own sessions' journals (paths keyed by lineage + id never collide),
  and searches by opening `index.db` read-only (WAL readers never block the writer;
  `busy_timeout` 2 s).
- The indexer learns of new journal text through an in-process channel for its own sessions and
  by polling journal sizes every 2 s for other daemons' sessions.
- **Schema**: `PRAGMA user_version = SCHEMA` (1). A reader that sees another version ends its
  searches with `SearchEnd.state = "unavailable"` and the note "indexed by another Divider
  version" while still scanning its
  live screens; an indexer that sees another version (or a corrupt file: `quick_check` at open
  fails) renames it to `index.db.old` (deleted after the new one is built) and rebuilds from
  journals and transcripts, newest first. Rebuild = upgrade; no migrations.
- Handover (R12) releases the lock before the exec; B takes it again on resume. If another daemon
  took it meanwhile, B simply does not index.

## R7 — Ingestion

- `source` rows (data-model.md) hold `(path, file_id, offset, size, head_hash)`; `head_hash` =
  SHA-256 of the first 4 KiB (existing `sha2`). Size < offset, different `file_id` or different
  head hash → the source is re-indexed from 0 (rewritten/truncated file). File gone → its chunks
  and row are deleted at the next scan.
- Transcripts are read through spec 014's `usage::files::open` + `TrackedFile` tail reader
  (partial last line kept, ≤ 4 MiB per line, longer skipped to the next newline).
- **Discovery**: every 15 s a scan of the allow-listed globs (stat only; a directory whose mtime
  did not change since the last scan is not listed again). Homes: defaults plus every
  `CLAUDE_CONFIG_DIR` / `CODEX_HOME` seen in a Divider session's spawn environment (remembered in
  the index's `home` table so they survive restarts), each canonicalised and checked as 014 does.
- **Back-fill order**: sources sorted by mtime, newest first; sources older than the retention
  window are not indexed. Progress = bytes done / bytes known.
- **Batches**: one transaction per ≤ 1 s or ≤ 4 MiB of text; a dedicated thread at low priority
  (Linux: per-thread `setpriority(PRIO_PROCESS, gettid, 10)`; macOS: `pthread_set_qos_class_self_np(
  QOS_CLASS_UTILITY)`; Windows: `SetThreadPriority(THREAD_PRIORITY_BELOW_NORMAL)`), reading at
  most 16 MiB/s during back-fill; live journal text is ingested first, back-fill after.
- **Journal chunks**: up to 32 lines or 4 KiB of text, whole lines only; ingested from segment
  files by byte offset; a session's last partial chunk is re-chunked when more lines arrive
  (delete + insert of that one chunk).
- Unknown/malformed transcript lines: skipped, counted per agent in `HistoryState.skipped`.

## R8 — Transcript extractors

Common rules: never open anything outside spec 014's allow-list; skip unknown `type`s; text parts
joined with `\n`; tool call = `<tool name> <arguments as compact JSON>` cut at 4 KiB; tool result
= first 1 KiB; hidden reasoning (`thinking`), system prompts, attachments, images, usage records
are not indexed; each message's pieces are split into chunks ≤ 4 KiB (`pos` = message number,
`part` = piece). Volume (omp sample above): extracted text is 10 % of the JSONL; on this VPS that
is ≈ 180 MB for omp's 1.8 GB of the last 30 days and ≈ 35 MB for Claude Code's 340 MB.

| Agent | Files (014 allow-list) | Messages | Conversation id, folder, title | Resume |
|---|---|---|---|---|
| Claude Code | `<home>/projects/*/*.jsonl`; sub-agents `<home>/projects/*/*/subagents/*.jsonl` | `type` `user` / `assistant`: `message.content` string or array of `text`, `tool_use` (`name`, `input`), `tool_result` (`content`); `timestamp` | `sessionId`, `cwd` (first line having them); title = first user text, 80 chars | `claude --resume <sessionId>` (top-level files only) |
| Codex | `<home>/sessions/*/*/*/rollout-*.jsonl` | `response_item` payloads: `message` (role, `content[].text` of `input_text`/`output_text`), `function_call` (`name`, `arguments`), `function_call_output` (`output`); `timestamp` | first line `session_meta.payload.id`, `.cwd` | `codex resume <id>` |
| omp | `<home>/sessions/*/*.jsonl`; sub-agents `<home>/sessions/*/*/*.jsonl` | `type == "message"`: `message.role` `user` / `assistant` / `toolResult`; content parts `text`, `toolCall` (`name`, `arguments`), `thinking` (skipped); `timestamp` | `type == "session"` line: `id`, `cwd`; `type == "title"`: `title` | `omp --resume <id>` (top-level files only) |

Verified on this VPS: Claude Code and omp line shapes (record types and content part types
listed above, from real files); `claude --resume <id>` and `omp --resume=<id prefix|path>` in their
`--help`. Codex is not installed here: its shapes come from spec 014 research and upstream
[UNVERIFIED]; T003 pins them with fixtures from the upstream source before the extractor is
written.

Resume validation: the id matches `[A-Za-z0-9_-]{1,128}` (else no resume), the folder exists and
is a directory on the host; the command is an argv (never a shell string) resolved on the
daemon's `PATH` at `session.create` like `divider run claude` (spec 004). Sub-agent transcripts
and transcripts without an id are view-only.

## R9 — Redaction

- **Env-mode values** (spec 010): the daemon's grant store exposes the env-mode values currently
  held by any session (contract point V1 below). The history module keeps a redaction set
  (values ≥ 8 bytes, longest first, with the key's display name), rebuilt when the store's
  generation changes; matching is `memchr::memmem` per value (≤ 32 grants per session; a host
  rarely holds more than a few dozen) — no new dependency. Replacement: `«key:NAME»`.
- **Token formats** (fixed list, hand-written scanner, no regex dependency): `sk-ant-`, `sk-proj-`,
  `sk-` + ≥ 32 token chars, `ghp_`/`gho_`/`ghu_`/`ghs_`/`ghr_` + 36, `github_pat_` + ≥ 22,
  `glpat-` + 20, `xox[abprs]-` + ≥ 10, `AKIA`/`ASIA` + 16 uppercase alphanumerics, `AIza` + 35,
  `-----BEGIN [A-Z ]*PRIVATE KEY-----` … `-----END … -----` (multi-line in transcripts; a journal
  line containing the BEGIN marker is replaced up to the END line). Replacement: `«secret»`.
  Token chars: `[A-Za-z0-9_-]`. Tests per pattern with a positive and a near-miss.
- **Where**: (a) journal lines before they are written; (b) transcript text before chunks are
  stored; (c) live-screen text before it is matched and returned. Viewer text comes from (a)/(b),
  so it is already clean. Search queries are not redacted (a query is the owner's own text).
- **Limits** (FR-023): values printed split across lines, encoded (base64, URL-escaped) or shorter
  than 8 bytes are not caught; transcript text written while no session held the key keeps it
  (values never persist on the host — 010 — so there is nothing to compare later); proxy-mode
  placeholders are not secrets and are left alone.
- Values are never logged; the redaction set holds 010's `Secret` type (zeroized on drop).

## R10 — Search execution and streaming

Stream kind `history.search` (contracts/protocol.md), opened by the client with params
`{query, filters, limit}`. The daemon:

1. Validates (≥ 3 chars after trimming, ≤ 256 bytes, limit 1–1000, filters) → otherwise REFUSED
   with a message (the client shows it).
2. **Live screens**: for each own live recording session matching the filters, the unjournaled
   text (cursor → end of screen) is formatted, redacted and matched in the owner thread (a
   `Cmd::HistoryScan` request answered with up to 50 hits per session; at most 5 ms per session).
3. **Index** (blocking thread, read-only connection): `SELECT rowid FROM fts WHERE fts MATCH ?
   ORDER BY rowid DESC`, stepping rows; for each candidate the chunk/source rows are read, filters
   applied, the chunk text read (transcripts: `chunk.text`; journals: the segment range) and
   verified line by line (journal) / per message (transcript). Each verified hit is emitted.
   A progress handler (every 1,000 VM steps) checks the stream's cancel flag (`StreamIo::
   is_aborted`) and a 30 s budget.
4. Output: NDJSON — one `{"source": …}` before a source's first hit, `{"hit": …}` per hit, and a
   final `{"end": …}` (counts, `more`, `indexing`, `paused`, elapsed). Then END. Hits are sent as
   produced (credit permitting; Bulk priority so terminals win).
5. Cancellation: client CANCEL or connection end → the flag is set; the step loop and the progress
   handler stop within one step batch (SC-007 ≤ 200 ms).

Hit text: the matching line (journal) or a window of ≤ 400 characters around the first match in
the message (transcript), with `…` at cut ends; match ranges as UTF-8 byte offsets into that
text. Per source at most 20 hits are sent (`source_more` in the source's last hit), so one noisy
session cannot fill the limit.

## R11 — Opening hits: locate and read

- **Live line** (`history.locate {session, line}`): the owner thread walks history rows back from
  the cursor counting logical lines (row wrap flags) until it reaches `line`; answers
  `{rows_from_end, seq}` (physical rows from the last row of screen+history at output position
  `seq`) or `LINE_GONE` when the line is older than the emulator's history. Clients: after attach
  (snapshot applied) their emulator equals the daemon's at `seq`; if their position equals `seq`
  they scroll to the row directly, otherwise (output arrived) they search their own scrollback for
  the hit text within ±200 rows of the estimate (shared helper `divider_client::history::
  nearest_row`) and pick the nearest occurrence; not found → open the viewer.
- **Viewer** (`history.read {source, from, count}`): journal lines `[from, from+count)` (count ≤
  2,000, ≤ 512 KiB) with marks in range; transcript messages by `pos` with role and time. Clients
  page while scrolling. JSON-RPC (Control priority) is enough at these sizes.

## R12 — Handover, relay, several daemons

- **Handover (009, Linux/macOS)**: step 6.2 (freeze) flushes every journal (R2) and the indexer
  commits its batch and closes its connections; `SessionState.history = {record, next_line,
  segment_first_line, gap_pending}` goes into the header; the cursor itself is not carried: after
  the flush everything up to the active top is journaled, so B recreates the cursor at the
  restored terminal's active top. The index lock is released just before the exec; B re-tries it
  on resume. `--check-handover` decodes the field. Running `history.search` streams end with A's
  connections (009); the client re-runs the search once after reconnecting with the same lineage.
  On a thaw (handover refused/failed) the indexer reopens and journals continue.
- **Relay (009 instances, Windows and non-handover cases)**: both daemons journal their own
  sessions into the same folder; one indexes (R6); `history.search` on either covers every
  indexed journal and transcript, plus the live screens of the answering daemon's own sessions
  (relayed sessions' unjournaled screen text is not scanned — their journaled text is). Hits for a
  relayed session carry the local id the relay assigned (mapped through the relay's id table) so
  "jump" works; `history.locate` and `session.record` are forwarded like `session.read`.
- **Crash**: no ended marker → at start, a daemon marks journals whose lineage is not alive and
  whose `meta.ended_ms` is empty as ended at their last write time with reason `daemon stopped`.
  Lineage liveness: a lineage is alive when some running daemon serves it (own lineage, or listed
  by the relay discovery of 009).

## R13 — Retention, quota, disk guard

Runs in the indexer daemon every 60 s and after each batch (every daemon also enforces the
per-session cap and the disk guard on its own journals, since journals grow without the indexer):

1. Usage = Σ journal files + `index.db*` (stat sizes).
2. Retention (default 30 days): delete segments whose last time mark is older; delete journals of
   ended sessions whose `ended_ms` is older; delete transcript sources whose file mtime is older.
3. Per-session cap (¼ of the limit): delete that session's oldest segment(s); a `cut` mark records
   the first remaining line.
4. Quota (default 2 GiB): while usage > limit, delete the oldest material by last activity —
   ended journals and transcript sources first, then oldest segments of live journals — until
   usage ≤ 90 % of the limit; then `incremental_vacuum`.
5. Disk guard: free space of the history folder's filesystem (`statvfs` / `GetDiskFreeSpaceExW`,
   one function in `history::disk`) checked before every flush batch (cached 5 s): < 1 GiB →
   paused (journals add a `gap` "disk almost full" mark once; indexer stops); ≥ 1.5 GiB → resume.

On this VPS the root filesystem has 1.6 GB free (98 % used), so the guard will pause history
soon after the first back-fill starts; that is the designed behaviour and the owner sees it
(quickstart).

## R14 — Cross-compilation of bundled SQLite (gate T002: passed)

- **musl via `cargo zigbuild`**: `libsqlite3-sys` compiles `sqlite3.c` with the `cc` crate, which
  cargo-zigbuild points at `zig cc -target <arch>-linux-musl`. Widely used; ghostty-vt-sys already
  builds C this way here. Expected to work; macOS targets the same way.
- **MSVC via `cargo xwin`** (Windows host binary `divider.exe`, spec 007): cargo-xwin's default
  C compiler is `clang-cl` ([README](https://github.com/rust-cross/cargo-xwin): "Prerequisite:
  install clang"). **This VPS has no clang/clang-cl** (`scripts/zig-windres` says so; `which
  clang-cl` is empty), so a bundled SQLite build for `*-pc-windows-msvc` will fail as the toolchain
  stands. Options, in order:
  1. `CC_<target>` pointing at a `scripts/zig-cc` wrapper (`zig cc -target <arch>-windows-gnu`,
     drop MSVC-only flags) — the repo already links a GNU-ABI ghostty library into MSVC binaries
     with lld (`GHOSTTY_VT_PREBUILT_MSVC`), and `sqlite3.c` needs only Win32 APIs. Whether
     cargo-xwin respects a pre-set `CC_<target>` is unverified; if it overrides it, the wrapper
     is installed as `clang-cl` first on `PATH` for the xwin build (translating `/flags`).
  2. Install `clang` + `lld` from the distribution (≈ 300 MB; the root disk has 1.6 GB free — the
     owner must agree).
  3. Build `sqlite3.c` once with zig into a static `sqlite3.lib` checked under `.dev/` and link it
     with `libsqlite3-sys`'s `SQLITE3_LIB_DIR` + `SQLITE3_STATIC` (no `bundled` for MSVC targets).
  T002 runs the musl and both MSVC builds of `divider-cli` with `rusqlite` before any other task;
  the chosen option is recorded here. The same blocker affects any `cc`-built dependency on MSVC
  (spec 010's `ring`).
- **Size**: measured in T046 (Implementation notes): the static aarch64 binary grew by 2.7 MB.

**T002 result (2026-12-05).** `divider-cli` (debug) with `rusqlite` 0.43 `bundled`, built before
any history code existed:

| Target | Result | Binary |
|---|---|---|
| `aarch64-unknown-linux-musl` (`cargo zigbuild`) | builds | 38.8 MB |
| `x86_64-unknown-linux-musl` (`cargo zigbuild`) | builds | 43.4 MB |
| `x86_64-pc-windows-msvc` (`scripts/xwin.sh`) | builds | 39.2 MB |
| `aarch64-pc-windows-msvc` (`scripts/xwin.sh`) | builds | 34.9 MB |
| `aarch64-apple-darwin` | builds | 77.3 MB |

No option of the list was needed: `scripts/xwin.sh` already makes `zig cc` the C compiler of the
MSVC targets (`scripts/zig-cc-msvc`, added for spec 010's `ring`). Those builds proved compiling,
not linking (nothing called SQLite yet). **Link proof**: with the finished history code,
`scripts/xwin.sh build -p divider-cli` (debug, x86_64) links `divider.exe` (43.2 MB; SQLite's
`sqlite_master` strings present), and `scripts/xwin.sh clippy` of core, client, cli, desktop and
launcher is clean. There is no `deny.toml`; licences checked by hand: `rusqlite`,
`libsqlite3-sys` MIT, SQLite public domain.

## Decisions taken while the owner was away

D1 **What is recorded** — main-screen plain text: lines leaving the screen, before erase/reset,
final screen at end/removal (R1, R2). Alternate screen excluded. Why: matches "text of Divider
sessions" (round 11 #8) and research-extras; raw bytes are useless for agent TUIs.

D2 **Default and switches** — recording on by default; "do not record" at creation (`--no-record`,
desktop/TUI switch) and toggle any time; helpers inherit the parent's state at creation; host
setting `[history] record = false` disables recording for all sessions. Text recorded before
turning it off stays until "Forget" — deleting silently on a toggle would surprise, and forgetting
is one explicit action away. Why: round 11 #8 "nie zapisuj per sesja"; inheriting keeps a private
session's helpers private (security over convenience).

D3 **Limits** — 30 days by recording time and 2 GiB per host user and elevation, counting journals
and index together (the owner thinks in "disk used by history"); one session ≤ ¼ of the limit;
free space never below 1 GiB (pause, resume at 1.5 GiB). Settings: `days` 1–365, `max_gb`
0.1–100. Why: round 11 #8 and the owner's nearly full VPS (research risk 4).

D4 **Transcripts** — Claude Code, Codex, omp incl. sub-agents, read-only, default homes plus homes
seen in sessions, modified within the retention window, newest first; indexed parts per R8
(measured: ≈ 10 % of the JSONL). Gemini/others out (round 11 #8 names three). Setting
`[history] transcripts = true`.

D5 **Matching** — literal, case-insensitive, ≥ 3 characters, newest first, no ranking. Diacritics
must match: research-extras calls the matching grep-like; removing diacritics would need a fold
identical to SQLite's in the verifier and highlighter (R5) and gives surprising hits in code. The
owner can type the diacritic.

D6 **Redaction** — env-mode values held by any session on the host (≥ 8 bytes) and a fixed list of
token formats, before disk and before results (R9); honest limits in help (FR-023). Optional
user-defined patterns: not in v1 (research said "optional"; no request).

D7 **Forget** — Divider sessions' recorded text can be deleted (CLI, TUI, desktop). Transcripts are
never modified (round 11 #8 "read-only"); per-project or per-transcript exclusion is out of scope.

D8 **Hosts covered** — desktop/TUI: currently connected hosts only, never a connection or prompt for
a search (round 9 #5). CLI: the serving daemon by default; `--host H` that host; `--all-hosts` =
`local` + pinned hosts from spec 011 `hosts.json` (when present), connected with
`PromptPolicy::Never` and a 10 s deadline each — explicit foreground request, still no prompts.

D9 **Live screens** — searches also scan the unrecorded tail of the answering daemon's live
recording sessions (R10), so "it's on my screen right now" works.

D10 **Resume** — top-level transcripts only; `session.create` on the hit's host with the agent's
resume argv in the transcript's folder (R8). The new session is a normal top-level session (not a
helper), recording per default.

D11 **Storage and privacy** — `~/.divider/history` (0700/0600), `history-admin` for elevated
Windows daemons; clients keep nothing on disk (results only in memory); no export RPC; the index
file never leaves the host (round 11 #8).

D12 **Hit granularity** — journal: one line; transcript: one message. Limit default 100, max 1,000;
≤ 20 hits per source per search. Context only through the viewer / `history show`.

D13 **CLI exit codes** — 0 hits found, 3 (`not_found`) no hits, 1 errors (incl. older host), 2
usage. No new exit code: "not found" already exists (spec 004).

D14 **Linking journals and transcripts** — when spec 014 reports a Claude session's
`transcript_path`, the journal's meta keeps it, so a session hit can offer "Open transcript" /
"Resume". No de-duplication of hits between the two (they show different text).

## Implementation notes (decisions taken while building, 2026-12-05)

Daemon and CLI/TUI:

- **`clear` / `ESC c` record the whole screen** up to its last non-blank line, not "up to the
  cursor row" (R2): `clear` homes the cursor before erasing, so the cursor rule would record
  nothing.
- **A single line longer than 2,048 rows** is recorded in part with ` «cut»`; the rest is dropped.
- **omp's title line** is left out of the rewrite check (omp rewrites it in place; otherwise every
  title change would re-index the whole file).
- **Unknown Claude/Codex record types** are skipped silently; only malformed lines count as
  skipped (the counters are meant to reveal format breaks, not new record kinds).
- **`nearest_row`** takes the rows' soft-wrap flags as an extra argument (contracts/client-api.md
  had only the texts), so a wrapped logical line is matched whole and its first row returned.
- **The TUI viewer** is a full-screen overlay, not a pane in a new tab.
- **`--since YYYY-MM-DD`** means UTC midnight, not local midnight (the host and the client may sit
  in different zones; UTC is the one both agree on).
- **Resume ids** must start with a letter or digit (security review): an id that started with `-`
  would reach the agent as a flag after `--resume`.
- **Back-fill reads at most 4 MiB of one transcript per indexer round** (2026-12-06), the rest
  stays at the front of the queue. Before, one round read a whole file: a 200 MB omp transcript
  held live journal text back for ~10 s and was read unthrottled, against R7 ("live journal text
  first", ≤ 16 MiB/s). Found by T042 on the dev VPS, whose real `~/.omp` (2 GB) the in-process
  test daemons index.
- **T042 prints 600 lines, not 200**: fewer than 256 newlines are never flushed while the session
  is idle (R2 by design) and are served as on-screen hits only, so the test's "recorded hit" never
  came. The test was wrong, not the product.

Measurements (T043, T044, T046; 2026-12-06, dev VPS, Linux aarch64, 16 cores):

- **Builds**: benchmarks in release (`DIVIDER_BENCH_MB=100`, in-process, no PTY); the handover
  flood (T043) in debug (a release build of the e2e suite does not fit on the disk next to the
  debug target).
- **SC-003 output overhead, NOT met**: 100 MiB of build/test/log-like lines through a 120 × 40
  terminal: bare emulator 0.25 s, recorded 2.33 s (+814 %; before the allocation-free
  `clean_line`/redaction path of this change 3.0 s, +1,120 %). Where the time goes (100 MiB):
  emulator 0.33 s, ghostty's plain formatter ≈ 1.0 s, wrap flags 0.1 s, clean + redaction 1.2 s
  before / ≈ 0.5 s after (inferred from the totals). Recording runs at ≈ 43 MB/s on the session's
  owner thread; a session that prints faster is slowed down to that. The reference here is the
  bare emulator, not a whole non-recording session with its PTY, so the end-to-end ratio is
  lower, but the gate is still missed by a wide margin. The formatter is the floor; meeting 10 %
  would need a different capture design (owner decision, see Residual risks).
- **Index (T046)**: a generated 100 MiB session log gives a 98.4 MiB journal and a 37.6 MiB index
  (0.38 × the text); ingestion 7.9 MiB/s on the indexer thread. A full-speed flood outruns the
  indexer (43 vs 7.9 MB/s), so during a long flood the newest lines become findable later than
  SC-004's 5 s; ordinary output (and anything still unflushed, which searches see as on-screen
  hits) is unaffected.
- **SC-001 query latency** on that 100 MiB store: rare string (9 hits) first hit 1.3 ms, all
  2.8 ms; a string with 1 hit 2.6 ms; a string with no hit (every candidate verified) 3.9 ms. The
  1 GB store of SC-001 is a long run, deferred to the 020 gate.
- **SC-009 back-fill**: 100 MiB of generated Claude transcripts (163 files) in 19.3 s = 5.2 MiB/s
  (CPU-bound, under the 16 MiB/s throttle); index 100.3 MiB (1.0 × the JSONL: the generated
  messages are all text). Echo latency and RSS during a 2 GB back-fill are a long run, deferred to
  the 020 gate.
- **SC-002 across a handover (T043)**: 1..200,000 printed while a handover runs: the journal holds
  every number once, in order (passed, 8.7 s, debug).
- **Binary size (T046)**: static `divider` for `aarch64-unknown-linux-musl`, release, stripped:
  preview.225 (`artifacts/002`) 17,572,728 B → this branch 20,262,656 B, **+2.69 MB (+15 %)**,
  under the 3 MB budget. The delta also holds everything merged since preview.225, not only
  SQLite + history. x86_64 musl (20.2 MB in preview.225) was not rebuilt (disk).
- **Journal ingestion in batches**: one indexer round ingests ≤ 4 MiB of a journal; a journal with
  more left is queued again as live (2026-12-06). Before, the rest waited for the next 2 s scan
  (2 MiB/s), and the T044 bench indexed only the first 4 MiB of its journal.
- **One journal batch per indexer round, ≤ 4 MiB or ≤ 1 s** (2026-12-06; R7 named both limits,
  only the size was implemented). A round used to ingest one batch of every live journal; with
  10 busy recording sessions a handover's `Stop` waited behind ten batches, the old daemon spent
  ≥ 9 s in `history.release` and the new build's client gave up after 10 s (the spec 009 test
  `handover_of_ten_busy_sessions_is_quick_and_complete` failed in two full runs). Now the journal
  scan only queues journals, each round ingests one batch, and the handover of 10 busy sessions
  takes ≈ 3 s in a debug build (was 5–10 s).

Desktop (contracts/desktop.md deviations):

- **Key: Ctrl+Shift+H (⌘⇧H)**, not Ctrl+Shift+F: spec 015's "Search in files" owns Ctrl+Shift+F
  globally and keeps it (renaming a shipped key would break muscle memory). H = history; it is
  free in the workspace, editor and terminal tables (`keys` tests).
- **Filters row and host strip sit above the query field**: gpui-kit `Command` draws its header
  there and has no slot between the field and the list.
- **Viewer windows** move with "Load earlier / later lines" buttons in the header instead of on
  reaching the scroll edge: the gpui-kit 0.11 `Editor` exposes no scroll-edge event. The Editor
  API itself was confirmed (T023): `set_readonly`, `soft_wrap`, `searchable` (Ctrl+F),
  `set_cursor_position` scrolls the line into view, `set_selected_range` marks the match; the line
  is brought into view, not exactly centred.
- **Jump to line**: `history.locate` gives rows from the end; the terminal scrolls so that row is
  centred, then the match is searched on the visible rows (`crate::history::match_cells`, wrap
  flags included) and selected with the terminal selection mix. Not found, or older than this
  window's scrollback → viewer card. The highlight goes with the next key or click, after 10 s,
  and also when new output moves the scrolled view (the selection model drops on scroll changes).
- **Forget dialog** names the session and host but not the size: no call returns a journal's size
  before forgetting; the notification after it reports the bytes deleted.
- **"Do not record" in spec 010's "New session in project…" dialog** is not added; the palette's
  "New terminal on this computer (not recorded)" and the pane menu cover starting and stopping
  recording.
- **"Search this session's history…"** builds the source id from the client's lineage and the
  session id (`s:<lineage>-<id>`); a relayed helper's journal under another lineage is not covered
  by that filter.
- **Resume** creates the session first (`session.create` with the transcript's argv and folder)
  and then attaches a pane, so a refusal shows as a notification ("Could not resume on vps: …").

## Dependencies (contract points)

| # | Spec | Provides | 019 uses / adds |
|---|---|---|---|
| P1 | 009 (merged) | `capabilities` in hello; `capability::{STREAMS, HANDOVER, INSTANCES}` | adds `capability::HISTORY = "history"`; clients gate on `history ∧ streams` |
| P2 | 009 | `streams::Kinds` registration, `StreamIo::{send, finish, abort, is_aborted}`, Bulk priority; client `Client::open_stream` / `Stream::{recv, cancel}` | stream kind `history.search` (daemon accepts; client opens) |
| P3 | 009 | handover steps 6.2 freeze, 6.3 state, 6.4 `--check-handover`, thaw; `SessionState` header | journal flush + indexer close at freeze; `SessionState.history`; release `index.lock` at 7.4; resume re-takes |
| P4 | 009 | relay forwarding table; `SessionInfo.instance`; id mapping | forwards `history.locate`, `session.record`; maps hit `live_session` ids |
| P5 | 009 | error 10 `HANDOVER`, connection end cancels streams | client re-runs a search once after reconnect with the same lineage |
| V1 | 010 (branch) | daemon `GrantStore` holding env-mode values (`Secret`) per session | **assumed** accessor `GrantStore::env_values() -> (generation: u64, Vec<(display name, Secret)>)`; if 010 lands without it, 019 adds it (read-only, no wire change). Without 010: token patterns only |
| H1 | 011 (branch) | client `ConnectionState`, `HostPrefs.pinned` (`hosts.json`), `PromptPolicy::Never`, `problem()` | desktop/TUI fan-out over connected hosts; CLI `--all-hosts` |
| U1 | 014 (branch) | `usage::files::{allowed, open}`, `TrackedFile`, agent homes table | transcript discovery and reading through the same allow-list |
| U2 | 014 | `ClaudeReport.transcript_path` per session | `SessionMeta.transcript` (D14) |
| N1 | 013 (branch) | host clean-up prunes old builds in `~/.divider/bin` | must not touch `~/.divider/history` (it does not; recorded here) |

Error codes 90–99 are allocated to 019 (90–94 used).

## Residual risks (ranked)

1. **Secrets in history** — redaction catches literal held values and listed formats only (R9);
   mitigated by honest help text, "do not record", forget, private files, index never leaving the
   host.
2. **MSVC build of bundled SQLite** without clang on the VPS (R14) — gate T002 before any other
   work; options listed.
3. **Disk on the owner's VPS** (1.6 GB free) — the guard pauses history; the owner may lower
   `max_gb` or free space; visible in every surface.
4. **Undocumented transcript formats** — tolerant extractors, fixtures from real files, skip
   counters visible.
5. **Journal overhead on floods** — SC-003 is missed: recording caps a flooding session at
   ≈ 43 MB/s (+814 % over the bare emulator, Implementation notes). Owner decision
   (2026-12, after the benchmark): accept the cap; SC-003 is waived for floods, `--no-record`
   remains the escape hatch.
6. **Locate drift** when output arrives between locate and scroll — text search around the
   estimate (R11); fallback to the viewer.
7. **Indexing lags behind floods** — journal ingestion runs at ≈ 8 MB/s, so after a long flood
   the newest recorded lines take longer than SC-004's 5 s to become findable.

## ADR-028 (draft, added to `docs/decisions.md`)

See `docs/decisions.md` ADR-028 (Polish, like the other ADRs).

## Long runs at the 020 release gate (2026-12-06)

- **SC-001 on a 1 GB store** (`bench_index_size_ingest_and_query`, `DIVIDER_BENCH_MB=1024`,
  release; the output now goes to sessions of ≤ 256 MiB, as one session keeps ≤ ¼ of the limit):
  1,007.7 MiB journal ingested in 176 s (5.7 MiB/s), index 345 MiB (0.34 × the text). Rare string
  (88 hits): first hit 0.8 ms, all 6.6 ms; 4-hit string: first 2.9 ms, all 10.6 ms; no-hit string
  2.2 ms. Budgets (1 s / 2 s) met.
- **SC-009 during a 2 GB back-fill** (`transcript_backfill_keeps_echo_and_memory`, e2e through
  the local sshd, debug build, first 90 s of the back-fill of 2,048 MiB in 3,161 generated Claude
  transcripts): echo median 2.12 ms idle → 2.11 ms (p95 2.66 ms); daemon RSS 24.0 → peak 35.0 MiB
  (+11.1 MiB, ≤ 15 MB). Budgets met.
- **SC-002 handover flood** (`history_journal_survives_a_handover_flood`): passed again.
