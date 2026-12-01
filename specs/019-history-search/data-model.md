# Data Model: Session History Search

Canonical field rules. Contracts reference fields as `Entity.field`. Wire types live in
`crates/divider-proto/src/history.rs` (re-exported from `rpc.rs` like the other method params);
host types in `crates/divider-core/src/history/`.

## Wire

### Capability

`capability::HISTORY = "history"` — stream kind `history.search`; methods `history.state`,
`history.read`, `history.locate`, `history.forget`, `session.record`; fields
`CreateOptions.record`, `SessionInfo.record`. Used by a client only when `history` and
`streams` are both negotiated.

### SourceId (string)

| Form | Meaning | Rule |
|---|---|---|
| `s:<lineage>-<id>` | a Divider session journal | `lineage` = 16 hex (spec 009), `id` = decimal session id at recording time |
| `t:<canonical path>` | an agent transcript file | absolute canonical path on the host, ≤ 4,096 bytes, inside the spec 014 allow-list |

A **hit reference** (CLI, JSON) is `<SourceId>#<pos>` (`pos` = line or message number).

### CreateOptions (added field)

| Field | Type | Rule |
|---|---|---|
| `record` | `Option<bool>` | Absent → the parent's `record` for helpers, else the host setting (`HistorySettings.record`). `true` while `HistorySettings.record = false` → still not recorded (host setting wins; `SessionInfo.record` reports `false`). Sent only to daemons with `history`. |

### SessionInfo (added field)

| Field | Type | Rule |
|---|---|---|
| `record` | bool | Whether the session is being recorded now. `serde(default = true)`; decoders of daemons without `history` see `true`, which clients ignore (they gate on the capability). |

### SearchParams (stream `history.search` open params)

| Field | Type | Rule |
|---|---|---|
| `query` | string | Trimmed; 3–256 bytes; at least 3 characters (Unicode scalar values); no NUL. |
| `limit` | u32 | 1–1,000; default 100. |
| `filters.kind` | `"sessions"` \| `"transcripts"`? | Absent = both. |
| `filters.agent` | `[string]`? | ≤ 8 entries of `claude`, `codex`, `omp`, or any spec 003 agent name for sessions; `shell` = sessions without an agent. |
| `filters.project` | string? | Absolute folder; matches sources whose `project` or `cwd` equals it or is below it. ≤ 4,096 bytes. |
| `filters.since_ms` / `filters.until_ms` | u64? | Unix ms; `since ≤ until`. |
| `filters.source` | SourceId? | Only this source. |

### SourceInfo (stream line `{"source": …}`, `history.read` result)

| Field | Type | Rule |
|---|---|---|
| `id` | SourceId | |
| `kind` | `"session"` \| `"transcript"` | |
| `agent` | string? | Session: spec 003 agent when known; transcript: `claude` \| `codex` \| `omp`. |
| `name` | string | Session: latest name; transcript: title (first user text or the agent's title, ≤ 80 chars) or the file stem. |
| `cwd` | string? | Session start folder / transcript folder. |
| `project` | string? | Spec 004 project root of `cwd` when known. |
| `started_ms` | u64 | First line / first message time. |
| `ended_ms` | u64? | Absent while live. Transcripts: absent. |
| `end_reason` | `"exited"` \| `"killed"` \| `"daemon_stopped"`? | |
| `exit_code` | u32? | |
| `live_session` | u64? | Local session id when the session is live on the answering daemon (own or relayed, mapped). |
| `record` | bool? | Sessions: `SessionMeta.record`. |
| `last_pos` | u64 | Last recorded line / last message number. |
| `first_pos` | u64 | First line still stored (after cuts) / 0 for transcripts. |
| `resume` | `{argv: [string], cwd: string}`? | Present only per research R8 rules. |
| `transcript` | SourceId? | Session linked to a transcript (D14). |
| `parent` | SourceId? | Sub-agent transcript → its top-level transcript when known. |

### Hit (stream line `{"hit": …}`)

| Field | Type | Rule |
|---|---|---|
| `source` | SourceId | A `{"source"}` line for it was sent earlier on this stream. |
| `pos` | u64 | Journal line number, or transcript message number. |
| `part` | u32 | Transcript chunk piece within the message; 0 for journals. |
| `ts_ms` | u64 | Journal: latest time mark ≤ line; transcript: message time (0 when absent). |
| `role` | `"user"` \| `"agent"` \| `"tool"`? | Transcripts only. |
| `text` | string | Redacted; journal: the line (≤ 400 chars window when longer, `…` ends); transcript: ≤ 400 chars around the first match. |
| `ranges` | `[[u32, u32]]` | UTF-8 byte ranges of matches inside `text`, ≤ 16. |
| `on_screen` | bool | Unrecorded text of a live session (provisional `pos`). |
| `source_more` | bool | Set on the 20th hit of a source: further hits of it were not sent. |

### SearchEnd (stream line `{"end": …}`, always last before END)

| Field | Type | Rule |
|---|---|---|
| `hits` | u32 | Hits sent. |
| `more` | bool | The limit stopped the search. |
| `elapsed_ms` | u64 | |
| `state` | `HistoryState.state` | At the end of the search. |
| `progress` | Progress? | When indexing. |
| `note` | string? | E.g. "index unavailable: indexed by another Divider version (live screens only)". |

### HistoryState (`history.state` result)

| Field | Type | Rule |
|---|---|---|
| `record` | bool | `HistorySettings.record`. |
| `transcripts` | bool | `HistorySettings.transcripts`. |
| `indexer` | bool | This daemon holds `index.lock`. |
| `state` | `"idle"` \| `"indexing"` \| `"paused"` \| `"unavailable"` | `unavailable`: no index usable (other version, rebuilding not by this daemon, I/O error). |
| `paused_reason` | `"disk"` \| `"setting"`? | `disk`: free space guard; `setting`: `record = false` and `transcripts = false`. |
| `progress` | `{done_bytes: u64, total_bytes: u64}`? | While indexing. |
| `usage` | `{journals: u64, index: u64, total: u64, limit: u64, free: u64}` | Bytes; `free` = filesystem free space. |
| `days` | u32 | Retention. |
| `sessions` | u32 | Recorded sessions stored. |
| `transcripts_indexed` | u32 | Transcript sources in the index. |
| `skipped` | `{claude: u64, codex: u64, omp: u64}` | Lines skipped since the index was created. |
| `oldest_ms` | u64? | Oldest stored material. |

### Other methods

| Method | Params | Result |
|---|---|---|
| `history.state` | `{}` | HistoryState |
| `history.read` | `{source: SourceId, from: u64, count: u32 (1–2,000)}` | `{source: SourceInfo, lines: [ReadLine], marks: [Mark], more_before: bool, more_after: bool}`; total text ≤ 512 KiB (fewer lines returned when exceeded) |
| `history.locate` | `{session: string (id or name), line: u64}` | `{rows_from_end: u32, seq: u64}` |
| `history.forget` | `{source: SourceId}` or `{session: string}` | `{source: SourceId, bytes: u64}` |
| `session.record` | `{session: string, record: bool}` | `{session: u64, record: bool}` |

`ReadLine = {pos: u64, part: u32, ts_ms: u64, role?: string, text: string}` (journal lines have
`part = 0`, `ts_ms` from marks, no role). `Mark = {line: u64, kind: "time" | "gap" | "cut", value:
string}` — `gap` value: `not_recording` | `disk` | `lost`; `cut` value: `size` | `retention`.

### Error codes (90–99, spec 019)

| Code | Name | When |
|---|---|---|
| 90 | `HISTORY_UNSUPPORTED` | Client-side: `history` or `streams` not negotiated ("<host> runs an older Divider without history"). |
| 91 | `QUERY_TOO_SHORT` | `history.search` refusal text / client-side check (< 3 characters). |
| 92 | `HISTORY_OFF` | `session.record {record: true}` while `HistorySettings.record = false`. |
| 93 | `NO_SUCH_SOURCE` | Unknown, forgotten or expired SourceId; `pos` outside the stored range. |
| 94 | `LINE_GONE` | `history.locate`: the line is no longer in the emulator's history (client opens the viewer). |

## Host

### HistorySettings (`settings.toml` `[history]`)

| Field | Type | Default | Rule |
|---|---|---|---|
| `record` | bool | true | Off: no session is recorded (existing history stays searchable). |
| `transcripts` | bool | true | Off: no transcript indexing; existing transcript entries are deleted at the next retention pass. |
| `days` | u32 | 30 | 1–365; outside → default + log line. |
| `max_gb` | f64 | 2.0 | 0.1–100; outside → default + log line. |

Read at daemon start and on each retention pass (every 60 s), so edits apply without restart.

### SessionMeta (`sessions/<lineage>-<id>/meta.json`, 0600, atomic replace)

| Field | Type | Rule |
|---|---|---|
| `version` | u32 | 1. Other → journal treated as foreign: skipped by indexer and retention logs it. |
| `source` | SourceId | `s:<lineage>-<id>`. |
| `lineage`, `session` | string, u64 | |
| `instance` | string | Daemon build that recorded it (spec 009 instance). |
| `name` | string | Latest name (rewritten on rename, ≤ 1/s). |
| `command` | `[string]` | argv as spawned (spec 004 rules); never the environment. |
| `cwd`, `project` | string? | |
| `agent` | string? | Latest spec 003 agent name seen. |
| `parent` | SourceId? | Helper's parent journal. |
| `started_ms` | u64 | |
| `ended_ms`, `end_reason`, `exit_code` | as SourceInfo | Written at end; crash recovery per research R12. |
| `record` | bool | Current state. |
| `transcript` | SourceId? | D14. |

### Mark file (`marks.tsv`)

Append-only lines `<line>\t<kind>\t<value>\n` with `Mark` semantics; `time` value = Unix ms.
Written in the same flush as the lines they describe.

### Segment (`<first line, 12 digits>.txt`)

UTF-8, one recorded line per `\n`. A new segment starts when the current one would pass 8 MiB.
Line N lives in the segment with the greatest first-line ≤ N.

### Journal (daemon memory, per session; owner thread)

| Field | Type | Rule |
|---|---|---|
| `record` | bool | Mirrors `SessionInfo.record`. |
| `cursor` | `Option<TrackedGridRef>` | First unjournaled history row; `None` = at the active area's top. |
| `next_line` | u64 | Next number; starts at 1. |
| `newlines_since_flush`, `rows_at_flush` | u32, usize | Flush triggers (research R2). |
| `writer` | `BufWriter<File>` + current segment first line and size | Opened lazily at the first recorded line (no files for sessions that never scroll). |
| `last_time_mark_s` | u64 | |
| `gap_pending` | `Option<GapReason>` | Written before the next recorded line. |
| `paused` | bool | Disk guard. |

### SessionState (handover header, spec 009 data-model — added field)

| Field | Type | Rule |
|---|---|---|
| `history` | `{record: bool, next_line: u64, segment: u64?, gap_pending: string?}`? | Absent for sessions of a build without `history`. B opens the segment for append and sets `cursor = None` (everything up to the active top was flushed at freeze). |

### Index (`index.db`, SQLite, WAL, `auto_vacuum=INCREMENTAL`, `user_version = 1`)

```sql
CREATE TABLE source (
  id INTEGER PRIMARY KEY,
  sid TEXT NOT NULL UNIQUE,          -- SourceId
  kind INTEGER NOT NULL,             -- 0 journal, 1 claude, 2 codex, 3 omp
  path TEXT NOT NULL,                -- journal folder or transcript file
  file_id TEXT,                      -- inode:dev / Windows file index of the file being read
  offset INTEGER NOT NULL DEFAULT 0, -- bytes ingested (journal: of the newest segment, with seg)
  seg INTEGER,                       -- journal: first line of the segment being read
  next_pos INTEGER NOT NULL DEFAULT 0,
  head_hash BLOB,                    -- SHA-256 of first 4 KiB (transcripts)
  mtime_ms INTEGER NOT NULL,
  last_ms INTEGER NOT NULL,          -- newest text time (retention/quota order)
  meta TEXT NOT NULL                 -- SourceInfo JSON without live fields
);
CREATE TABLE chunk (
  id INTEGER PRIMARY KEY,            -- = fts rowid = (ts_ms << 20) | n
  src INTEGER NOT NULL REFERENCES source(id),
  pos INTEGER NOT NULL,              -- first line (journal) / message number (transcript)
  part INTEGER NOT NULL DEFAULT 0,
  n INTEGER NOT NULL DEFAULT 1,      -- journal: number of lines
  seg INTEGER, off INTEGER,          -- journal: segment and byte offset of the first line
  role INTEGER,                      -- transcript: 0 user, 1 agent, 2 tool
  text TEXT                          -- transcript text (journal: NULL, read from the segment)
);
CREATE INDEX chunk_src ON chunk(src, pos);
CREATE VIRTUAL TABLE fts USING fts5(text, tokenize='trigram', detail=none,
                                    content='', contentless_delete=1);
CREATE TABLE home (agent INTEGER NOT NULL, path TEXT NOT NULL, PRIMARY KEY (agent, path));
```

Rules: a chunk and its fts row are inserted and deleted in the same transaction; deleting a source
deletes its chunks first (`DELETE FROM fts WHERE rowid IN (SELECT id FROM chunk WHERE src = ?)`).
The `chunk` row of a journal never holds text (single copy in segments).

### Redaction set (daemon memory)

`generation: u64` (from 010's store) + `values: Vec<(name, Secret)>` sorted longest first, values
< 8 bytes dropped. Never serialized, logged or carried in the handover header (010 carries the
grants; B rebuilds the set from them).

### Indexer state (indexer daemon memory)

`queue` of sources with pending bytes (live journals first, then back-fill newest first),
`progress {done_bytes, total_bytes}`, `paused: Option<Reason>`, `skipped` per agent (persisted in
a one-row `meta` table at each commit: `CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT)`).

## Client

### HostSearch (per connected host, per search; desktop and TUI)

| State | Shown as | From |
|---|---|---|
| `Searching` | "searching…" | stream open |
| `Done {hits, more}` | "N hits" / "N+ hits" | `SearchEnd` |
| `Indexing {pct}` | "indexing 42 %" (alongside results) | `SearchEnd.state`/`progress` or `history.state` |
| `Paused {reason}` | "paused: disk almost full" | idem |
| `NotConnected` | "not connected" | 011 `ConnectionState` ≠ Connected (no attempt made) |
| `NoHistory` | "older Divider: no history" | capability missing (`HISTORY_UNSUPPORTED`) |
| `Unavailable {note}` | note text | `SearchEnd.note` |
| `Error {message}` | message | stream ERROR/REFUSED or disconnect |

### Result list (client memory only)

Hits grouped host → source; within the whole list ordered by `ts_ms` desc (merge as hits arrive;
stable for equal times); capped at the requested limit per host. Cleared when the query changes
or the search view closes; never written to disk.

## State transitions

Journal: `NotRecording ⇄ Recording` (`session.record`, creation option, parent inheritance);
`Recording → Paused(disk) → Recording` (guard thresholds); any → `Ended` (finalize/kill:
final flush, `meta.ended_ms`). Source in index: `Pending → Indexed(offset)` (growth → Pending),
`→ Reindex` (truncate/rewrite/file id change), `→ Deleted` (file gone, retention, quota, forget).
