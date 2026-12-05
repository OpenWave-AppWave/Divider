# Contract: `divider-client` additions (`files.rs`)

Extends specs 002/009/011/012 client contracts; uses 009's `Client::open_stream` and the
capability set from `hello`. Types from `divider_proto::fs`.

```rust
impl Client {
    /// `FILES_UNSUPPORTED` (70) without sending when `files`/`streams` are not negotiated.
    pub fn has_files(&self) -> bool;

    pub async fn fs_info(&self) -> Result<FsInfo, Error>;
    pub async fn fs_list(&self, path: &str, offset: u32, limit: u32) -> Result<ListResult, Error>;
    pub async fn fs_stat(&self, paths: &[String]) -> Result<Vec<Option<Entry>>, Error>;
    pub async fn fs_watch(&self, paths: &[String]) -> Result<WatchResult, Error>;
    pub async fn fs_unwatch(&self, paths: &[String]) -> Result<(), Error>;
    /// `fs.changed` notifications of this connection (one receiver per `Client`; a reconnect
    /// delivers one synthetic `{paths: [], rescan: true}` after watches were re-sent).
    pub fn fs_changes(&self) -> tokio::sync::broadcast::Receiver<FsChanged>;
    pub async fn fs_create(&self, dir: &str, name: &str, kind: CreateKind) -> Result<Entry, Error>;
    pub async fn fs_rename(&self, path: &str, name: &str) -> Result<Entry, Error>;
    pub async fn fs_move(&self, path: &str, dir: &str) -> Result<Entry, Error>;
    pub async fn fs_delete(&self, path: &str) -> Result<u64, Error>;
    pub async fn fs_find(&self, root: &str, query: &str, limit: u16) -> Result<FindResult, Error>;

    /// File content with its tag when the header says size ≤ `max` (≤ 16 MiB) and not binary;
    /// otherwise stops after the header (CANCEL) and returns `ReadFile::Skipped`.
    pub async fn read_file(&self, path: &str, max: u64) -> Result<ReadFile, Error>;
    /// Conditional save (`if_match`: tag, "*" or None = create only); not resumable; retried
    /// once from the start after a reconnect. Returns the new tag.
    pub async fn write_file(&self, path: &str, bytes: &[u8], if_match: Option<&str>) -> Result<WriteResult, Error>;

    /// Streams search results; dropping the returned value cancels the search.
    pub async fn search(&self, params: SearchParams) -> Result<SearchStream, Error>;

    /// Upload a local file or folder into `dest_dir` on the host.
    pub async fn upload(&self, local: &Path, dest_dir: &str, conflict: Conflict,
                        progress: impl FnMut(Progress)) -> Result<WriteResult, Error>;
    /// Download a host file or folder into `local_dir` on this machine.
    pub async fn download(&self, remote: &Entry, local_dir: &Path, conflict: Conflict,
                          progress: impl FnMut(Progress)) -> Result<Downloaded, Error>;
}

pub enum ReadFile { Content(FileContent), Skipped { size: u64, binary: bool, etag: String } }
pub struct FileContent { pub bytes: Vec<u8>, pub etag: String, pub size: u64 }
pub struct SearchStream { /* next().await -> Option<Result<SearchItem, Error>> */ }
pub enum SearchItem { File(SearchFile), Done(SearchSummary) }
pub enum Conflict { Fail, Replace, KeepBoth }   // Skip is decided by the caller before calling
pub struct Progress { pub done: u64, pub total: Option<u64>, pub files: Option<(u64, u64)> }
pub struct Downloaded { pub path: PathBuf, pub renamed: Vec<(String, String)>, pub skipped_links: u32 }

/// 32 hex: SHA-256 over (len-prefixed) source absolute path, size, mtime_ns, destination path.
pub fn upload_id(src: &Path, size: u64, mtime_ns: u128, dest: &str) -> String;
/// Local file-name sanitiser (Windows rules on Windows; '/' and NUL elsewhere).
pub fn local_name(name: &str) -> (String, bool);
/// Validates a tar entry path for extraction under a root (no root/prefix, '.', '..', invalid
/// names); `None` = skip/refuse.
pub fn safe_entry_path(entry: &Path) -> Option<PathBuf>;
```

## Behaviour

- Errors: daemon codes 71–79 map to `Error::Rpc(RpcError {code, message, data})`; stream
  REFUSED/ERROR messages are parsed as error objects (contracts/streams.md) into the same
  variant; unparsable messages become `IO_ERROR` with the text.
- `upload`:
  - file: `size`, `mtime` from local metadata; SHA-256 computed first (read once; progress
    reported as "checking" — `total` known); `upload_id`; `if_match` = `"*"` for `Replace`,
    `null` otherwise, `keep_both` for `KeepBoth`; `mode` from local Unix permissions (absent on
    Windows clients); reads the daemon's `{offset}` and sends from there; returns the result line.
  - folder: local walk (no links followed; links counted as skipped), `bytes` = total file size;
    tar built on the fly (ustar + GNU long names, relative paths with `/`); `Replace` is not
    allowed for folders (`INVALID_PARAMS` client-side).
  - The local file changing during the upload is caught by the SHA-256 check (daemon ERROR
    "checksum mismatch").
- `download`:
  - file: local name from `local_name`; destination conflict per `conflict` (`Fail` → `EXISTS`
    client-side, `Replace` → overwrite at the end, `KeepBoth` → `name (n).ext`); writes
    `<dest>.divider-part` (Windows: hidden attribute) and renames at END.
  - folder: extracts the tar into `.<name>.divider-part/` beside the destination with
    `safe_entry_path` and `local_name` per component; links skipped and counted; renamed into
    place after the end-of-archive marker; `Replace` not allowed for folders.
- Reconnect rule (upload, download, search, write_file): on `Error::Disconnected` or
  `Error::Rpc(HANDOVER)`, wait for the supervisor to reconnect (≤ 30 s, any lineage — files are
  host state), then: upload → reopen with the same `upload_id`; download → reopen with `offset` +
  `if_match` (one restart from 0 on `CONFLICT`); search → run again once; write_file → once from
  the start. At most 3 automatic resumes per transfer; then the original error.
- Watches: the client library remembers the connection's watch set and re-sends `fs.watch` after
  every reconnect, then emits one `rescan` to `fs_changes()` subscribers (so views re-read).
- Unit/in-process tests: every method against an in-process daemon; upload resume after killing
  the connection at 30 % (one file, identical hash, offset > 0 on the second open); download
  resume and restart on change; archive round trip with empty folders and a symlink (skipped,
  counted); `local_name` table (Windows rules) and `safe_entry_path` table (absolute, `..`,
  prefix, empty, invalid names).
