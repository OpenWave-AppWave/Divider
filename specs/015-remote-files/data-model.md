# Data Model: Remote Files

Wire shapes are normative in contracts/protocol.md and contracts/streams.md; this file names the
types and their rules. All JSON objects ignore unknown fields (serde default), so later specs can
add fields.

## Protocol (`crates/divider-proto/src/fs.rs`, re-exported from `rpc.rs`)

### Constants

`capability::FILES = "files"`; stream kinds `STREAM_FS_READ = "fs.read"`, `STREAM_FS_WRITE =
"fs.write"`, `STREAM_FS_SEARCH = "fs.search"`; limits `LIST_PAGE_MAX = 5_000`, `FIND_LIMIT_MAX =
200`, `INDEX_MAX_FILES = 300_000`, `SEARCH_MAX_MATCHES = 10_000`, `SEARCH_MAX_PER_FILE = 100`,
`SEARCH_LINE_MAX = 500`, `HASH_MAX = 16 MiB`, `FREE_RESERVE = 64 MiB`, `WATCH_MAX = 4_096`;
codes 70–79 in `rpc::code` as `FILES_UNSUPPORTED`, `FS_NOT_FOUND`, `FS_EXISTS`, `FS_CONFLICT`,
`FS_PERMISSION_DENIED`, `FS_WRONG_KIND`, `FS_NO_SPACE`, `FS_INVALID_PATH`, `FS_BUSY`,
`FS_IO_ERROR` (research R10; the prefix keeps generic names free for other specs).

### RpcError (changed, additive)

| Field | Type | Rule |
|---|---|---|
| `code` | i64 | as before |
| `message` | string | as before |
| `data` | any? | New, JSON-RPC 2.0 member. Absent when `None` (serde skip); older decoders ignore it. |

### Entry

| Field | Type | Rule |
|---|---|---|
| `name` | string | File name; U+FFFD replacements when `lossy`. |
| `path` | string | Absolute host path. |
| `kind` | `"file"` \| `"dir"` \| `"symlink"` \| `"other"` | From `symlink_metadata`. Windows junctions are `symlink`. |
| `target` | `"file"` \| `"dir"` \| `"missing"` \| `"other"`? | Only for `symlink`. |
| `size` | u64 | Bytes for files (and links to files); 0 otherwise. |
| `mtime_ms` | u64 | Unix milliseconds; 0 when unavailable. |
| `ignored` | bool | research R3. Serde default false. |
| `lossy` | bool | Name not valid Unicode; operations refused. Serde default false, skipped when false. |
| `mode` | u32? | Unix permission bits; absent on Windows. |

### Method params and results

| Method | Params | Result |
|---|---|---|
| `fs.info` | `{}` | `FsInfo {home: string, platform: "unix" \| "windows"}` |
| `fs.list` | `{path, offset?: u32 = 0, limit?: u32 = 5000}` | `{path, entries: [Entry], total: u32, ignored: bool}` |
| `fs.stat` | `{paths: [string]}` (1–1,000) | `{entries: [Entry \| null]}` (null = does not exist) |
| `fs.watch` | `{paths: [string]}` (1–1,000) | `{watching: [string], refused: [{path, reason}]}` |
| `fs.unwatch` | `{paths: [string]}` | `{}` |
| `fs.create` | `{dir, name, kind: "file" \| "dir"}` | `Entry` |
| `fs.rename` | `{path, name}` | `Entry` |
| `fs.move` | `{path, dir}` | `Entry` |
| `fs.delete` | `{path}` | `{deleted: u64}` (entries removed, recursive) |
| `fs.find` | `{root, query, limit?: u16 = 50}` | `FindResult` |

`FindResult {items: [FindItem], matched: u32, indexed: u32, complete: bool, capped: bool}`;
`FindItem {rel: string, path: string, score: u32, positions: [u32]}` (`positions` = char indices
into `rel`, ascending).

Notification `fs.changed {paths: [string], rescan: bool}` (daemon → client; `paths` are paths
the client watches).

### Stream params

| Kind | Params | First daemon data | Last daemon data |
|---|---|---|---|
| `fs.read` | `ReadParams {path, offset?: u64 = 0, if_match?: string, archive?: bool = false}` | `ReadHeader` line | — (raw bytes / tar until END) |
| `fs.write` | `WriteParams {path, size?: u64, sha256?: string, if_match?: string \| null, upload_id?: string, mode?: u32, keep_both?: bool, archive?: bool, bytes?: u64}` | `WriteStart {offset: u64}` line | `WriteResult {entry: Entry, etag: string?, skipped_links: u32}` line |
| `fs.search` | `SearchParams {root, query, regex?: bool, case?: "smart" \| "sensitive" \| "insensitive", word?: bool, include?: [string], ignored?: bool}` | — | `SearchSummary` line |

- `ReadHeader`: `{kind: "file", size, etag, binary, mtime_ms, mode?}` or `{kind: "archive",
  files: u64, bytes: u64}`.
- `if_match` (write): a tag (replace that version), `"*"` (replace or create), `null` (create
  only). Field absent = `null` (safe default).
- `SearchFile {file: rel, path, matches: [{line: u32, text: string, ranges: [[u32, u32]]}],
  more: bool}`; `SearchSummary {done: true, files: u32, matches: u32, searched: u64, truncated:
  bool, ms: u32}`.

## Daemon (`crates/divider-core/src/fs/`)

### FsService (one per daemon, `Arc` in `Server`)

| Field | Type | Rule |
|---|---|---|
| `home` | PathBuf | `paths::home_dir()`. |
| `hub` | `WatchHub` | OS watches. |
| `indexes` | `Mutex<IndexCache>` | ≤ 4 `PathIndex`, LRU, idle drop 10 min. |
| `searches` | `AtomicUsize` | Running searches (≤ 4). |
| `upload_dir` | PathBuf | `~/.divider/upload/` (0700, created on first use; owner/symlink checks as 012's paste folder). |

### WatchHub

| Field | Type | Rule |
|---|---|---|
| `watcher` | `notify::RecommendedWatcher` | Created lazily on the first watch. |
| `paths` | `HashMap<PathBuf, WatchRef>` | Watched paths: `WatchRef {count: u32, conns: SmallSet<ConnId>}`. |
| `os` | `HashMap<PathBuf, u32>` | OS watches (folders only: a watched folder itself, or the parent of a watched file), ref-counted; added at 0→1, removed at 1→0. |
| `pending` | `HashMap<ConnId, (BTreeSet<String>, bool)>` | Changed paths and rescan flag, flushed every 100 ms. |
| `last_sent` | `HashMap<(ConnId, PathBuf), Instant>` | Rate limit 2/s per path. |

Event mapping: an event path `p` → `p` if watched (file or folder itself), else `parent(p)` if
watched; `need_rescan()` or a watcher error → rescan for every connection with watches.

### ConnFiles (per connection, in `server.rs` connection state)

`watches: HashSet<PathBuf>`, `searches: u8` (≤ 2). Dropped at disconnect: every watch released,
searches cancelled with the connection's streams (009).

### PathIndex

| Field | Type | Rule |
|---|---|---|
| `root` | PathBuf | Canonical form as requested (after `~` expansion). |
| `arena` | String | Relative paths concatenated. |
| `offsets` | `Vec<u32>` | Start of each path; end = next start. |
| `complete` | bool | First walk finished. |
| `capped` | bool | Walk stopped at 300,000 files. |
| `walked_at` | Instant | End of the last walk. |
| `used_at` | Instant | Last query. |
| `refreshing` | bool | A background re-walk is running (one at a time). |

States: `Building` (first walk; queries see a snapshot of found files) → `Ready` →
(`used` after 10 s) `Refreshing` (old arena serves queries; swapped on completion) → `Ready`;
any state → dropped (idle 10 min, LRU eviction). Patches from watched changes insert/remove
single paths in `Ready` (re-sorting not needed: matching scans all entries).

### Write (extends 012's `upload::Upload`)

| Field | Type | Rule |
|---|---|---|
| `target` | PathBuf | Resolved through symlinks (research R5). |
| `temp` | PathBuf | `upload_dir/<upload_id>.part` (resumable) or `<dir>/.<name>.<16 hex>.divider-tmp`. |
| `resumable` | bool | `upload_id` given and `temp` on the target's device. |
| (daemon-wide) `active_uploads` | `Mutex<HashSet<String>>` in `FsService` | `upload_id`s of running writes; a second open with the same id → `BUSY`. |
| `expected_size`, `received` | u64 | Data beyond size → ERROR. |
| `hasher` | Sha256 | Over every byte, including re-hashed resumed bytes. |
| `expected_sha` | [u8; 32] | From params. |
| `condition` | `Replace(Some(etag)) \| Replace(None) /* "*" */ \| Create \| KeepBoth` | From `if_match`/`keep_both`. |
| `mode` | `Option<u32>` | New-file mode (Unix). |

States: `Open` (validated) → `Receiving` → on END `Verifying` (size, SHA-256) → `Committing`
(condition re-checked, mode set, fsync, rename/replace, dir fsync) → `Done(entry, etag)`;
failures → `Failed(error)`: temp removed unless `resumable` and the failure is a disconnect,
cancel-by-disconnect or a commit-time `CONFLICT`/`EXISTS`. Client CANCEL removes the temp even when
resumable. `Drop` without commit applies the same rule.

### ArchiveWrite

`temp_dir` (`upload_dir/<16 hex>.dir` or `<dir>/.<name>.<16 hex>.divider-tmp`), `entries: u64`,
`skipped_links: u32`. Commit = no-replace rename of `temp_dir` to the target (or `name (n)` with
`keep_both`); any failure removes `temp_dir` recursively. Never resumable.

### Search

`cancel: Arc<AtomicBool>`, `matches: AtomicU32`, `files: AtomicU32`, `searched: AtomicU64`,
output channel to the stream (bounded, so slow clients pause the walkers).

### Sweeps

At daemon start (and after `--resume`) and hourly: delete `upload_dir/*.part` and `*.dir` older
than 24 h (mtime). Partial temps beside targets (`.divider-tmp`) are removed on every exit path of
their transfer; a daemon crash can leave one (documented; their names say what they are).

## Client library (`crates/divider-client/src/files.rs`)

| Type | Fields / rule |
|---|---|
| `Transfer` | `id` (client-local), `direction: Up \| Down`, `source`, `dest`, `kind: File \| Folder`, `total: Option<u64>`, `done: u64`, `state` |
| `TransferState` | `Queued → Running → (Waiting for reconnect → Running)* → Done(result) \| Failed(error) \| Cancelled` |
| `upload_id(src_abs, size, mtime_ns, dest)` | 32 lowercase hex of SHA-256 over the four values (length-prefixed) |
| `Conflict` | `Replace \| KeepBoth \| Skip` |
| `LocalName` | sanitised local name + `changed: bool` (research R14) |

Local temporary files: `<dest>.divider-part` (files), `.<name>.divider-part` folder (archives);
removed on failure and cancel; kept on disconnect while the transfer waits (≤ 30 s), then removed
if it fails.

## Desktop (`crates/divider-desktop/src/files/`)

### ExplorerModel (`Entity`)

| Field | Type | Rule |
|---|---|---|
| `host` | String | Host address (spec 006/011). |
| `root` | `Root` | `Following {session: RowKey, path}` or `Pinned {path}`. |
| `dirs` | `HashMap<String, DirState>` | Keyed by absolute path. |
| `expanded` | `HashSet<String>` | Expanded folders (watched). |
| `selected` | `Option<String>` | Re-applied after each `TreeState::set_items`. |
| `connected` | bool | False → tree kept, marked disconnected. |

`DirState {entries: Vec<Entry>, total: u32, shown: u32 /* paging */, live: bool /* watch accepted */, loading: bool, error: Option<String>}`.

Root resolution when `Following`: focused pane's session → `SessionInfo.project` if non-empty,
else `cwd`, else `fs.info.home`. A focused non-session pane (file card) keeps the current root.

### FileCard (`Entity`, dock panel)

| Field | Type | Rule |
|---|---|---|
| `host`, `path` | String | |
| `etag` | `Option<String>` | From the last read. |
| `view` | `Text {content, lossy} \| Binary {size} \| TooLarge {size} \| Error(String)` | Text when ≤ 4 MiB and ≤ 50,000 lines and not binary. |
| `state` | `Live \| Reloaded(at) \| Deleted \| Disconnected` | Header phrase. |
| `line` | `Option<u32>` | Scroll target (quick open `:N`, search match). |

### QuickOpen / SearchPanel / TransferList / DragOut

- `QuickOpen {root, query, items, matched, complete, capped, seq}`: `seq` increases per request;
  answers with a lower `seq` than shown are dropped; while `!complete` the current query repeats
  every 250 ms.
- `SearchPanel {query, regex, case, word, include, ignored, results: Vec<SearchFile>, summary,
  running: Option<Stream>}`; a new query cancels `running` first.
- `TransferList {items: Vec<Transfer>}` per window; finished rows removed 60 s after `Done`.
- `DragOut {dir: PathBuf /* %TEMP%\Divider\drag\<16 hex> */, item, transfer}`; markers `.pending`
  / `.failed` inside `dir` (research R13).

### Settings (`desktop.json`, serde defaults for older files)

| Field | Type | Default |
|---|---|---|
| `explorer.visible` | bool | true |
| `explorer.width` | f32 | 280 (clamped 200–480) |
| `explorer.recent_roots` | `{host: [string]}` | empty; ≤ 10 per host, newest first |

### Keys (`keys.rs`)

`QUICK_OPEN = pick("cmd-p", "ctrl-shift-p")`, `QUICK_OPEN_LOCAL = "ctrl-p"` (non-terminal
contexts only), `SEARCH = pick("cmd-shift-f", "ctrl-shift-f")`, `EXPLORER = pick("cmd-shift-e",
"ctrl-shift-e")`; added to `WORKSPACE` and its collision tests (none may be `ctrl-k` or collide
with terminal bindings).

## TUI (`crates/divider-cli/src/tui/finder.rs`)

`Finder {root, query, items, complete, selected}`; opened by prefix + `f`; Enter →
`session.create` with the editor command (research R15) in a new tab of the active space.
