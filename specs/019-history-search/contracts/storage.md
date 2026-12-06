# Contract: Host storage — journals, index, retention, disk guard, redaction

Implements FR-001–FR-007, FR-013–FR-023, FR-036, FR-037. Research R2–R7, R9, R12, R13. Module
`crates/divider-core/src/history/`. Layout and records: data-model.md "Host".

## Folder

`<Paths.root>/history` (`~/.divider/history`); elevated Windows daemons use `history-admin`.
Before first use and at every daemon start: the folder (and `sessions/`) must be a directory, not
a symlink, owned by the daemon's user; created with 0700 on Unix; on Windows it inherits
`~/.divider`'s protected ACL (spec 007). A failing check disables history for this daemon run
(`HistoryState.state = unavailable`, log line, note in searches) — never writes elsewhere.
Every file is created 0600 on Unix (`OpenOptions::mode`).

## Journal writing (per session, owner thread)

1. Recording starts when `SessionInfo.record` is true and the daemon's history is usable.
2. Flush points and line rules: research R2, R3 (tested individually).
3. Each flush: redact (below) → append lines to the current segment (rotate at 8 MiB) → append
   marks (`time` at most once per second, pending `gap`) → `BufWriter::flush` at least once per
   second and at each flush point → notify the indexer (in-process channel, if this daemon indexes).
4. `meta.json` written at the first recorded line, on rename (≤ 1 per second), agent change,
   recording toggle, transcript link, and at end; always write-temp + rename.
5. At end (finalize or kill): final flush incl. the screen, `ended_ms`, `end_reason`, `exit_code`.
6. Errors (I/O, disk full): the session continues untouched; recording for it pauses with a `gap
   lost` pending and one log line; retried at the next flush ≥ 10 s later.

## Disk guard and limits

- Free space check (one function `history::disk::free_bytes(path)`: `statvfs` on Unix,
  `GetDiskFreeSpaceExW` on Windows; cached 5 s) before each flush batch and each indexer batch:
  `< 1 GiB` → paused (journals keep a pending `gap disk`; indexer idles); `≥ 1.5 GiB` → resumed.
- Per-session cap = `max_gb / 4`: checked at segment rotation; oldest segments of that session
  deleted, `cut size` mark.
- Retention and quota: research R13, run by the indexer every 60 s and after each batch; non-indexer
  daemons run the per-session cap and the guard on their own journals only.
- Deleting a journal or segment also deletes its chunks and fts rows in one transaction (indexer);
  a non-indexer daemon deletes the files only and the indexer removes the rows at its next journal
  scan (≤ 2 s). Searches never show such hits meanwhile: journal hits are verified against the
  segment file, and a missing file drops the candidate.

## Index

- Schema and rules: data-model.md "Index". Created by the indexer with `PRAGMA page_size=4096;
  PRAGMA auto_vacuum=INCREMENTAL; PRAGMA journal_mode=WAL; PRAGMA user_version=1`.
- Connections: indexer — read-write, `synchronous=NORMAL`, `cache_size=-4096`; searches — read-only
  (`SQLITE_OPEN_READ_ONLY`), `busy_timeout=2000`, closed after 60 s idle.
- Open-time checks (indexer): `PRAGMA quick_check` = ok and `user_version` = 1, else rename to
  `index.db.old`, build anew, delete the old file when done (research R6).
- Rowids: `(ts_ms << 20) | n` (research R5); `ts_ms` = chunk time (journal: time mark of the first
  line; transcript: message time, or the file mtime when absent).
- Query: AND of the query's distinct folded trigrams, each a quoted FTS5 string, ≤ 32 trigrams;
  `ORDER BY rowid DESC`; candidates verified (`divider_proto::history::fold` substring) before
  becoming hits; unverified candidates are dropped silently.
- Maintenance: `optimize` after a back-fill pass and once a day; `incremental_vacuum` after a
  retention/quota pass that deleted rows.

## Indexer

- Election: `index.lock` (research R6); attempted at start and every 30 s.
- Ingestion: research R7; transcripts per contracts/sources.md; journals by segment byte offset in
  chunks of ≤ 32 lines / 4 KiB (whole lines; the open tail chunk re-chunked on growth).
- Priority and throttling: research R7 (low-priority thread, ≤ 16 MiB/s back-fill reads, live
  journal text before back-fill).
- `history.state.progress`: `done_bytes / total_bytes` over the current back-fill queue.

## Redaction

Applied (research R9) to journal lines before writing, transcript text before storing, and live
screen text before matching. Order: env-mode values (longest first) → token formats. Replacement
strings: `«key:NAME»` (NAME = the key's display name from spec 010, control characters removed,
≤ 64 chars) and `«secret»`. The redaction set refreshes when 010's grant-store generation changes
(checked at each flush batch / indexer batch / search). Tests: value split across two PTY reads but
one logical line (caught), value in a wrapped line (caught, unwrap joins rows), value across an
explicit newline (not caught, documented), each token format positive + near miss, a private key
block in a transcript message and across journal lines.

## Crash recovery

At start, for each `sessions/*/meta.json` without `ended_ms` whose lineage is not alive (research
R12): `ended_ms` = newest file mtime in the folder, `end_reason = "daemon_stopped"`.

## Never

- No history file outside the history folder; nothing in logs except counts, paths and errors.
- No raw output, environment, key value or placeholder in `meta.json`.
- No deletion or modification of transcript files.
