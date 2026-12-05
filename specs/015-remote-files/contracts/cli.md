# Contract: `divider files`

Extends spec 004 `contracts/cli.md` (target host, errors, JSON when piped). Implemented in
`crates/divider-cli/src/files.rs` on the client library (contracts/client-api.md). Not part of
the agent manual (`divider --skill`).

```text
divider files ls  [--host HOST] [PATH]
divider files get [--host HOST] [--force] REMOTE... LOCAL
divider files put [--host HOST] [--force] LOCAL... REMOTE_DIR
```

## Common

- `--host HOST`: `local`, `wsl:<distro>`, an SSH host (specs 006/011). Without it: inside a
  Divider session the session's daemon (`DIVIDER_SOCKET`), outside one exit 1 `no host given (and
  not inside a Divider session)` (spec 004 rule).
- Remote paths: absolute, or `~`/`~/…`; a relative remote path is taken relative to the remote
  home (`foo` = `~/foo`), like `scp`. The host must offer `files` → else exit 1 `<host> runs an
  older Divider without file features`.
- Progress: on a terminal, one updating stderr line per running item when it lasts over 1 s:
  `uploading notes.zip · 120 of 840 MB · 11 MB/s` / `downloading docs/ · 34 of 120 files`.
  Ctrl+C cancels the running item (CANCEL: no partial file under the final name; an interrupted
  upload's part is removed) and exits 130.
- Disconnects and handovers are resumed automatically (client library rule, ≤ 3 times).

## `ls`

Lists one folder (default `~`), all pages. Human: one line per entry,
`d  2026-12-01 10:15        -  src/` · `f  2026-12-01 10:16    4.2K  main.rs` · `l  …  link -> dir`,
ignored entries followed by `  (ignored)` (muted colour when colours are on). JSON (piped): the
`fs.list` result with all entries (`{"path": …, "entries": [Entry…], "total": n}`). A file PATH →
its single entry.

## `get`

Downloads each REMOTE (file or folder) into LOCAL. LOCAL is an existing folder (items go inside
it), or — with exactly one REMOTE file — a file path. Existing local destinations: files need
`--force` (replaced at the end), folders are never replaced or merged (exit 1 `<path> exists`).
Names invalid on this machine are changed and reported (`renamed "aux.txt" to "_aux.txt"`).
Human: `downloaded REMOTE → LOCALPATH (size)` per item (+ `, 3 links skipped`). JSON:
`{"items": [{"remote": "…", "local": "…", "size": 123, "files": 1, "renamed": [], "skipped_links": 0}]}`.

## `put`

Uploads each LOCAL (file or folder) into REMOTE_DIR (must exist). Existing remote destinations:
files need `--force` (`if_match: "*"`), folders are never replaced or merged (exit 1
`<path> exists on <host>`). Uploads use deterministic `upload_id`s, so re-running the same command
after an interruption continues each file from the bytes already on the host. Human:
`uploaded LOCAL → REMOTEPATH (size)` per item. JSON: `{"items": [{"local": "…", "remote": "…",
"size": 123, "resumed_from": 0, "skipped_links": 0}]}`.

## Exit codes

Existing codes only (spec 004): 0 success; 1 error (connection, I/O, conflicts without `--force`,
`EXISTS`, `CONFLICT`, `NO_SPACE`, `BUSY`, older daemon); 2 usage; 3 `not_found` (a REMOTE path or
REMOTE_DIR missing — `NOT_FOUND`); 130 interrupted. On failure after some items, the JSON error
object (spec 004) carries `"items"` with those completed.

## Help text (excerpt)

```text
Copy files between this machine and HOST through Divider's connection (resumable, checksummed).
  divider files put --host vps ./build.zip ~/drop
  divider files get --host vps ~/project/out .
Folders are copied whole; existing folders are never overwritten. Use --force to replace files.
```
