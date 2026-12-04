# Contract: Stream kinds `fs.read`, `fs.write`, `fs.search`

Extends spec 009 `contracts/streams.md`. All three are opened by the client, need capability
`files` (contracts/protocol.md) and use 009's windows, chunking, priorities (data at `Bulk`) and
cancellation unchanged. Path and name rules: contracts/protocol.md "Paths".

## Common rules

- **JSON lines**: where the daemon sends JSON, it is one UTF-8 JSON object terminated by `\n`
  (JSON never contains a raw newline). A line may span several StreamData frames, and raw bytes
  that follow a header line may start in the same frame; the client splits at the first `\n`.
- **Errors**: REFUSED (before credit) and ERROR (later) carry, as their message, the JSON error
  object `{"code": <70–79 or -32602>, "message": "…", "data": …}` (≤ 4,096 bytes). Clients that
  fail to parse it treat the message as plain text with code `IO_ERROR`.
- **Client direction**: for `fs.read` and `fs.search` the client sends no data; it sends END
  right after the first credit (`Stream::finish`).
- **Cancel**: CANCEL from the client, or the connection ending, stops the work on the daemon
  within one round trip and runs the kind's cleanup; no reply.
- **Handover**: streams end with their connection (009); recovery is per kind below.

## `fs.read` — file content or folder archive (daemon → client)

Params `ReadParams {path, offset = 0, if_match?, archive = false}`.

### Refusals (in order)

| Condition | Code |
|---|---|
| params invalid, path rules | `INVALID_PARAMS` / `INVALID_PATH` |
| path does not exist | `NOT_FOUND` |
| folder without `archive: true`; file with `archive: true`; "other" entry | `WRONG_KIND` |
| `if_match` given and the file's current tag does not match (research R4) | `CONFLICT` (`data.etag`) |
| `offset` > size | `INVALID_PARAMS` |
| cannot open | `PERMISSION_DENIED` / `BUSY` / `IO_ERROR` |

### File

1. Accept (credit = 009 default window).
2. Header line `{"kind":"file","size":S,"etag":"…","binary":B,"mtime_ms":M,"mode":N?}`. Files
   ≤ 16 MiB are read whole and hashed before the header (tag with hash; stat before/after must
   agree, one retry, else ERROR `CONFLICT` "file changed while reading"; at most 4 such
   whole-file reads run at once per daemon, others wait); larger files get a tag without hash.
   `binary` = NUL byte in the first 8 KiB (read before the header).
3. Bytes `[offset, S)`, then END.
4. Larger files: after the last byte the daemon re-stats; size, mtime or identity changed → ERROR
   `CONFLICT` "file changed while downloading" instead of END.

### Folder (`archive: true`)

1. Pre-walk (no links followed): header `{"kind":"archive","files":F,"bytes":B}` (regular files
   and their total size, for progress).
2. A tar stream (ustar with GNU long-name extensions) of the folder's *contents* relative to the
   folder: folders (also empty) with mode, regular files with mode and mtime, symlinks as symlink
   entries; sockets/devices/pipes skipped. Ignored entries are included (a folder download is
   literal). An unreadable entry → ERROR `PERMISSION_DENIED` "cannot read <path>" (no partial
   archive is ever presented as complete).
3. End-of-archive marker, then END. `offset` must be 0 (archives are not resumable).

### Resume (client)

On a disconnect or `HANDOVER`: after reconnecting (≤ 30 s, any `lineage`), reopen with `offset` =
bytes written locally and `if_match` = the first header's `etag`; `CONFLICT` → restart once from
0 (truncating the local part); archives restart from 0.

## `fs.write` — file content or folder archive (client → daemon)

Params (file) `WriteParams {path, size, sha256, if_match = null, upload_id?, mode?, keep_both =
false}`; (folder) `{path, archive: true, bytes, keep_both = false}`.

- `if_match`: a tag → replace exactly that version; `"*"` → replace whatever exists, or create;
  `null` → create only. `keep_both: true` → create, or when the name exists use the first free
  `name (n).ext` (n = 1…999, before the last extension; folders `name (n)`); only with `null`.
- `upload_id`: 32 lowercase hex; enables resume (research R9).
- `mode`: Unix permission bits for a *new* file (masked `0o777`, then `& !umask`); ignored when
  replacing (the target's mode is kept) and on Windows hosts.

### Refusals (in order)

| Condition | Code |
|---|---|
| params invalid: `sha256` not 64 lowercase hex, `upload_id` not 32 hex, `keep_both` with a non-null `if_match`, `archive` with `size`/`sha256`/`upload_id`, name rules | `INVALID_PARAMS` / `INVALID_PATH` |
| parent folder missing / not a folder | `NOT_FOUND` / `WRONG_KIND` |
| target is a folder (file write) or exists as anything (archive, without `keep_both`) | `WRONG_KIND` / `EXISTS` |
| `if_match` = tag and current file differs or is gone | `CONFLICT` (`data.etag`, null when gone) |
| `if_match` = null, no `keep_both`, target exists | `EXISTS` (`data.path`) |
| free space at the temp location < `size` (or `bytes`) + 64 MiB − bytes of a resumable part | `NO_SPACE` (`data {needed, free}`) |
| `upload_id` already used by a running `fs.write` on this daemon | `BUSY` ("the same upload is already running") |
| temp cannot be created | `PERMISSION_DENIED` / `IO_ERROR` |

### File transfer

1. Accept (credit = 009 default window), then the daemon's first data: line `{"offset":O}` — 0
   for a new upload; for an existing resumable part (`upload_dir/<upload_id>.part` with size ≤
   `size`) its length, after re-hashing it (a part longer than `size` is discarded → 0).
2. The client sends bytes `[O, size)` (≤ 64 KiB chunks, within credit), then END.
3. Daemon while receiving: bytes beyond `size` → ERROR `INVALID_PARAMS` "more data than declared".
   Disk full → ERROR `NO_SPACE`.
4. On the client's END: received ≠ size → ERROR "size mismatch (<got> of <size> bytes)";
   SHA-256 ≠ `sha256` → ERROR `IO_ERROR` "checksum mismatch" (part removed); condition re-checked
   (`CONFLICT`/`EXISTS` → ERROR, a resumable part is *kept*); commit (research R5: mode, fsync,
   rename / `ReplaceFileW` / no-replace rename, folder fsync; hard-linked target rewritten in
   place).
5. Success: line `{"entry":Entry,"etag":"…","skipped_links":0}`, then END.
6. Cleanup: CANCEL → temp removed (also a resumable part). Connection end → resumable part kept,
   other temps removed. Parts are swept after 24 h (data-model.md "Sweeps").

### Folder transfer (`archive: true`)

1. Accept, first data `{"offset":0}`.
2. The client sends a tar stream of the folder's contents, then END.
3. Daemon extracts into a temporary folder (research R9) accepting only regular files and folders
   whose relative path is non-empty, has no root/prefix component, no `.`/`..` and only valid
   names (contracts/protocol.md); file modes from the archive masked `0o777 & !umask` (Unix);
   symlinks, hard links and other entry types are skipped and counted. An invalid name → ERROR
   `INVALID_PATH` naming the entry. Free space is re-checked against `bytes` received so far.
4. On END: the end-of-archive marker must have been seen and every entry complete (else ERROR
   "archive incomplete"); no-replace rename of the temporary folder to `path` (or `name (n)`).
5. Success: line `{"entry":Entry,"etag":null,"skipped_links":K}`, then END. Any failure or
   cancel removes the temporary folder. Never resumable.

### Resume (client)

On a disconnect or `HANDOVER`: after reconnecting (≤ 30 s), reopen with the same params (same
`upload_id`); the daemon's `offset` tells where to continue. Archives restart from 0.

### Relation to `paste.put` (spec 012)

`paste.put` keeps its own params, refusal messages (plain text) and result. Its handler runs on the
same receive-verify-commit code (`upload.rs`) with: fixed destination in the paste folder,
012's plain replace (`rename` onto its content-addressed name; research implementation decision 3),
no `upload_id` (never resumable; temp removed on every failure), image magic
check, no free-space reserve beyond 012's cap. A `paste.put` is thereby an `fs.write` subset.

## `fs.search` — content search (daemon → client)

Params `SearchParams {root, query, regex = false, case = "smart", word = false, include = [],
ignored = false}`.

### Refusals

| Condition | Code |
|---|---|
| params invalid; `query` empty or > 1,000 bytes; > 20 `include` globs; invalid glob | `INVALID_PARAMS` |
| `regex` and the pattern does not compile (message = parser error) | `INVALID_PARAMS` |
| root missing / not a folder | `NOT_FOUND` / `WRONG_KIND` |
| 2 searches already on this connection, or 4 on the daemon | `BUSY` |

### Results

1. Accept. The daemon walks `root` (`ignore` rules unless `ignored`; `include` globs restrict
   files; links not followed; `.git` skipped) with up to 4 threads and searches each file
   (binary files skipped; UTF-8, UTF-16 with BOM decoded).
2. For each file with matches, one line:
   `{"file":"src/a.rs","path":"/…/src/a.rs","matches":[{"line":12,"text":"…","ranges":[[4,9]]}],"more":false}`
   — at most 100 matches per file (`more: true` beyond); `text` ≤ 500 bytes, cut at UTF-8
   boundaries around the first match with `…` markers; `ranges` are byte offsets into `text`.
   Order: as found (not sorted).
3. After 10,000 matches in total the search stops (`truncated: true`).
4. Last line `{"done":true,"files":F,"matches":M,"searched":N,"truncated":T,"ms":D}`, then END.
5. CANCEL / connection end: workers stop between files and every 1,000 lines; nothing more is sent.

### Handover

The desktop re-runs the active search once after reconnecting (results replaced).
