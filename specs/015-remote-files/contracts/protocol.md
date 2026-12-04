# Contract: Protocol additions (capability `files`)

Extends spec 009 `contracts/protocol-v2.md` and `streams.md`, spec 002 `contracts/protocol.md`.
Types: `crates/divider-proto/src/fs.rs` (data-model.md "Protocol"). Stream kinds:
contracts/streams.md.

## Capability

`files` — methods `fs.*`, notification `fs.changed`, stream kinds `fs.read`, `fs.write`,
`fs.search`, field `RpcError.data`. Announced by every 015 daemon (Linux, macOS, Windows) together
with `streams`. A client uses any of them only when both `files` and `streams` are in the
negotiated set; otherwise `divider-client` fails with `FILES_UNSUPPORTED` (70, client-side)
without sending anything. `PROTOCOL_VERSION` is not bumped (009 versioning rule). On the daemon
the `fs.*` methods (hence watches and `fs.changed`) answer `METHOD_NOT_FOUND` unless `files` was
negotiated; the stream kinds are registered daemon-wide (009) and not gated per connection
(research implementation decision 4).

## Paths (all methods and kinds)

- A path parameter is an absolute host path (Unix `/…`; Windows `C:\…`, `C:/…` or `\\server\share\…`)
  or `~` / `~/…` / `~\…` (expanded to the user's home). Anything else, a path containing a `.` or
  `..` component, an empty path or NUL → `INVALID_PATH` (77).
- A `name` parameter: 1–255 bytes UTF-8, not `.`/`..`, no `/`, no NUL; on Windows hosts also no
  `\ < > : " | ? *`, no U+0001–U+001F, no trailing `.` or space, not `CON PRN AUX NUL COM1–COM9
  LPT1–LPT9` (any case, with or without extension) → else `INVALID_PATH` with the rule broken.
- Results carry absolute paths in the host's native form as the OS reports them.
- "Same file" decisions use file identity (Unix `dev`+`ino`; Windows volume serial + file index),
  never string comparison.

## Methods

Every method may also answer `INVALID_PARAMS` (-32602), `PERMISSION_DENIED` (74), `IO_ERROR`
(79) and `HANDOVER` (10, 009 rule: the client retries after reconnecting).

### `fs.info` → `FsInfo`

`{}` → `{home, platform}`; `platform` is `"unix"` (Linux, macOS, WSL) or `"windows"`.

### `fs.list`

`{path, offset = 0, limit = 5000}` (limit 1–5,000) → `{path, entries, total, ignored}`.

- Reads one folder; never its subfolders. `entries` = page `[offset, offset + limit)` of the
  sorted listing: folders and links to folders first, then the rest, each by case-insensitive name
  (Unicode lowercase) then exact name.
- `ignored` per entry: research R3 (all entries minus those the git filters keep, at depth 1;
  `.git` always ignored; dotfiles not ignored by being hidden). Result `ignored`: the folder itself
  is ignored (then every entry is).
- A link to a folder lists the target's entries (`path` stays under the link).
- Errors: `NOT_FOUND`, `WRONG_KIND` (not a folder).

### `fs.stat`

`{paths}` (1–1,000) → `{entries}`, same order, `null` for paths that do not exist. `ignored` is
computed (R3) for each entry. Errors only for invalid paths (`INVALID_PATH` names the first).

### `fs.watch`, `fs.unwatch`, notification `fs.changed`

- `fs.watch {paths}` adds paths to this connection's watch set: a folder → its direct entries
  (non-recursive); a file → itself. → `{watching, refused: [{path, reason}]}`; `reason` is
  `"limit"` (4,096 watched paths per daemon), `"not found"` or the OS error text (e.g. inotify
  `ENOSPC`). Watching a path already in the set is a no-op.
- `fs.unwatch {paths}` removes them (unknown paths ignored) → `{}`.
- `fs.changed {paths, rescan}` (daemon → client, Control priority): `paths` are watched paths
  whose listing (folder) or content/metadata/existence (file) changed since the last notification;
  sent at most every 100 ms per connection, a path at most twice per second, ≤ 1,000 paths per
  notification (more → `rescan: true` and `paths` empty). `rescan: true`: notifications were lost
  (OS queue overflow, watcher error); the client re-reads every path it watches. A watched path
  that disappears is reported once and stays in the set (it is reported again if it reappears and
  the OS still watches it; clients unwatch deleted files).
- The set is per connection and ends with it. OS watches are shared and reference-counted.
- Protocol-1 connections and connections without `files` never receive `fs.changed`.

### `fs.create`

`{dir, name, kind: "file" | "dir"}` → `Entry`. File: empty, default mode (`0o666 & !umask`).
Created with no-replace semantics (`O_EXCL`, `mkdir`). Errors: `NOT_FOUND` (dir), `WRONG_KIND`
(dir is not a folder), `EXISTS`, `INVALID_PATH`.

### `fs.rename`

`{path, name}` → `Entry` (the new one). Within the same folder. Allowed when the destination does
not exist or is the same file (case-only rename on case-insensitive filesystems). Errors:
`NOT_FOUND`, `EXISTS` (`data: {path}`), `INVALID_PATH`, `BUSY` (Windows sharing violation).

### `fs.move`

`{path, dir}` → `Entry`. Destination `dir/<name of path>`. Errors: `NOT_FOUND`, `WRONG_KIND`
(`dir` not a folder), `EXISTS` (`data: {path}`), `INVALID_PATH` (`dir` is `path` or inside it),
`IO_ERROR` "<dir> is on another file system" (no copy fallback), `BUSY`.

### `fs.delete`

`{path}` → `{deleted}`. Permanent; folders recursively (links are removed, never followed). Stops
at the first failure: error with `data: {deleted, failed: path}`. Refused (`INVALID_PATH`): the
user's home, a filesystem root (`/`, `C:\`, a UNC share root), any ancestor of the home. Errors:
`NOT_FOUND`, `BUSY`, `PERMISSION_DENIED`.

### `fs.find`

`{root, query, limit = 50}` (limit 1–200) → `FindResult` (data-model.md).

- Index per `root` (research R7): non-ignored regular files only (links are neither followed nor
  listed), `.git` skipped, at most 300,000 (`capped`). First use starts the walk; until it ends
  results come from what was found so far and `complete` is `false`. A query on an index whose last
  walk ended more than 10 s ago starts a background re-walk (results still from the current index).
- `query`: fzf syntax via nucleo (`foo bar` = both atoms, `'exact`, `^prefix`, `suffix$`,
  `!negate`); smart case; path-aware scoring. Empty query → `items: []`, counts filled.
- `items` sorted by score descending, then shorter `rel`, then `rel`; `rel` uses the host
  separator; `positions` are char indices into `rel`.
- Errors: `NOT_FOUND`, `WRONG_KIND` (root not a folder).

## Error codes (added)

Rust constants carry an `FS_` prefix (`code::FS_NOT_FOUND`, …; `code::FILES_UNSUPPORTED`), so
generic names stay free for other specs; the names below are documentation names.

| Code | Name | `data` |
|---|---|---|
| 70 | `FILES_UNSUPPORTED` | — (client side only) |
| 71 | `NOT_FOUND` | — |
| 72 | `EXISTS` | `{path}` the existing destination |
| 73 | `CONFLICT` | `{etag}` current tag, or `null` when the file no longer exists |
| 74 | `PERMISSION_DENIED` | — |
| 75 | `WRONG_KIND` | — |
| 76 | `NO_SPACE` | `{needed, free}` bytes, when known |
| 77 | `INVALID_PATH` | — |
| 78 | `BUSY` | — |
| 79 | `IO_ERROR` | — |

`RpcError.data` (new, optional) carries the object; messages are complete sentences shown to the
owner as is ("a.txt already exists in /home/kc/x", "file changed on disk since it was read").

## Compatibility

- A daemon never sends `fs.changed` or `data`-bearing errors that protocol 1 does not define to a
  protocol-1 connection (009 rule); `RpcError.data` is skipped when absent, so errors to old
  clients are unchanged byte for byte.
- Clients check `files` + `streams`; older daemons answer nothing new (the explorer shows
  "<host> runs an older Divider without file features").
- The 009 `instances` relay and 011 host links do not forward `fs.*` methods or kinds: files belong
  to the host; each client talks to the daemon of the host it shows.
- Handover (009): nothing is added to the handover state; `fs.*` calls pending at the freeze are
  answered `HANDOVER` like other calls, streams end with the connection (contracts/streams.md
  "Handover").

## Logging

Each operation logs method, path(s), sizes, outcome and duration; never file contents, search
queries or match text (FR-035).
