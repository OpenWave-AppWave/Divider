# Contract: Client API additions

`crates/divider-client` (shared by desktop, TUI, CLI; only the desktop uses these in 022) and the
desktop-internal preview cache API.

## `files.rs`

```rust
/// The content of any file of at most `max` bytes, binary included, reporting
/// `progress(received, size)` after each chunk; a larger file returns only the
/// header (`ReadFile::Skipped`). Resumes like `read_file` (two tries).
pub async fn read_bytes(&self, path: &str, max: u64, progress: impl FnMut(u64, u64)) -> Result<ReadFile, Error>;
```

- Same `fs.read` stream as `read_file`; differs only in not skipping `binary` files and in progress.
- Cancel = drop the future (the stream is CANCELled, 009).
- `read_file` stays as is (text editor path).

## `media.rs` (new)

```rust
pub struct MediaProbe { pub info: MediaInfo, pub poster: Option<Vec<u8>>, pub poster_error: Option<String> }

impl Client {
    /// True when `media`, `files` and `streams` were negotiated.
    pub fn has_media(&self) -> bool;
    /// Opens `media.probe` (contracts/media-stream.md). Errors: `MEDIA_UNSUPPORTED` (client-side,
    /// nothing sent), refusals/ERRORs with their codes; a cut connection retries once.
    pub async fn media_probe(&self, path: &str, poster: bool) -> Result<MediaProbe, Error>;
}
```

`code::MEDIA_*` constants re-exported from `divider-proto` like the other code groups.

## Desktop preview cache (`divider-desktop::preview::cache`, internal)

```rust
/// Ensures a local copy of the current version of `(host, path)` exists in the cache and returns
/// its path. The version is `(size, mtime_ms)` from `fs_stat` (015 `Entry` carries no etag).
/// Cache hit → touches the entry and returns at once. Miss → 015's
/// `Client::download_to(entry, entry_dir, safe_name, Conflict::Replace, vec![], progress)` (resumable
/// across reconnects; it writes its own partial file and renames it on success), a second `fs_stat`
/// (changed meanwhile → the entry is stored under the new version's key), `mark_downloaded`, then a
/// sweep that never removes the entry just made. Refuses when `!openable_externally(name)` or the
/// size exceeds `OPEN_MAX`.
pub async fn ensure_local(client: &Client, host: &str, path: &str,
                          progress: impl FnMut(u64, u64)) -> Result<PathBuf, CacheError>;
pub enum CacheError { NotAllowed, TooLarge, Download(divider_client::Error), Io(std::io::Error) }
/// At app start (background): plan_sweep over the root, then delete.
pub fn sweep_now(busy: &[PathBuf]) -> io::Result<u64 /* bytes freed */>;
```

The UI opens the returned path with `cx.open_with_system(&path)`. Dropping the future cancels the
download and removes the partial file (a cancelled Play is not resumable by design: the next Play
starts again; 015's own resume covers reconnects during one Play).
