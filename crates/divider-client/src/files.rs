//! Remote files, client side (spec 015 contracts/client-api.md): typed
//! `fs.*` calls, `fs.changed` with watch re-subscription after reconnects,
//! whole-file reads and conditional saves, streamed search, and resumable
//! uploads and downloads of files and folders with safe local names.

use std::io::{Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use divider_proto::fs::{
    self as pfs, CreateParams, DeleteParams, DeleteResult, FindParams, ListParams, MoveParams,
    PathsParams, ReadParams, RenameParams, SearchLine, StatResult, WriteParams, WriteStart,
    parse_close_message,
};
pub use divider_proto::fs::{
    CaseMode, CreateKind, Entry, EntryKind, FindItem, FindResult, FsChanged, FsInfo, HostPlatform,
    LinkTarget, ListResult, ReadHeader, Refused, SearchFile, SearchMatch, SearchParams,
    SearchSummary, WatchResult, WriteResult,
};
use divider_proto::rpc::{capability, code, method};
use divider_proto::stream::{MAX_DATA, close};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use crate::link::Link;
use crate::stream::Stream;
use crate::{Client, Error, RpcError};

/// Automatic resumes per transfer after a disconnect or handover.
const MAX_RESUMES: u32 = 3;

/// Errors after which a transfer waits for the reconnect and continues.
pub(crate) fn cut(e: &Error) -> bool {
    match e {
        Error::Disconnected => true,
        Error::Rpc(e) => e.code == code::HANDOVER,
        _ => false,
    }
}

/// A stream's refusal or error as the daemon's error object.
pub(crate) fn stream_error(e: Error) -> Error {
    match e {
        Error::Stream { code: c, message } if c == close::REFUSED || c == close::ERROR => {
            Error::Rpc(parse_close_message(&message))
        }
        e => e,
    }
}

pub(crate) fn rpc(code: i64, message: impl Into<String>) -> Error {
    Error::Rpc(RpcError::new(code, message))
}

/// A stream read as JSON lines and raw bytes.
pub(crate) struct Reader {
    pub(crate) s: Stream,
    buf: Vec<u8>,
}

impl Reader {
    pub(crate) fn new(s: Stream) -> Reader {
        Reader { s, buf: Vec::new() }
    }

    /// The next `\n`-terminated JSON line.
    pub(crate) async fn line<T: DeserializeOwned>(&mut self) -> Result<T, Error> {
        loop {
            if let Some(i) = self.buf.iter().position(|b| *b == b'\n') {
                let rest = self.buf.split_off(i + 1);
                let line = std::mem::replace(&mut self.buf, rest);
                return serde_json::from_slice(&line[..i])
                    .map_err(|e| Error::Protocol(format!("bad line from the daemon: {e}")));
            }
            match self.s.recv().await {
                Some(Ok(c)) => self.buf.extend_from_slice(&c),
                Some(Err(e)) => return Err(stream_error(e)),
                None => return Err(Error::Protocol("the stream ended early".into())),
            }
        }
    }

    /// The next raw bytes (what followed the last line first); `None`
    /// after the daemon's END.
    pub(crate) async fn chunk(&mut self) -> Option<Result<Vec<u8>, Error>> {
        if !self.buf.is_empty() {
            return Some(Ok(std::mem::take(&mut self.buf)));
        }
        self.s.recv().await.map(|r| r.map_err(stream_error))
    }

    /// Sends `data` in chunks, telling `sent` after each; a refusal or error
    /// from the daemon wins over the send failure.
    async fn send(&mut self, data: &[u8]) -> Result<(), Error> {
        if let Err(e) = self.s.send(data).await {
            return Err(match self.s.recv().await {
                Some(Err(closed @ Error::Stream { .. })) => stream_error(closed),
                _ => e,
            });
        }
        Ok(())
    }
}

/// `read_file`'s result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadFile {
    Content(FileContent),
    /// Larger than asked for, or binary: only the header was read.
    Skipped {
        size: u64,
        binary: bool,
        etag: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileContent {
    pub bytes: Vec<u8>,
    pub etag: String,
    pub size: u64,
}

/// What a search stream yields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchItem {
    File(SearchFile),
    Done(SearchSummary),
    /// The connection dropped and the search runs again from the start:
    /// earlier results are replaced.
    Restarted,
}

/// A running search; dropping it cancels the search on the daemon.
pub struct SearchStream {
    client: Client,
    params: SearchParams,
    link: Arc<Link>,
    reader: Option<Reader>,
    restarted: bool,
}

impl SearchStream {
    /// The next result; `None` after the summary.
    pub async fn next(&mut self) -> Option<Result<SearchItem, Error>> {
        let reader = self.reader.as_mut()?;
        match reader.line::<SearchLine>().await {
            Ok(SearchLine::File(f)) => Some(Ok(SearchItem::File(f))),
            Ok(SearchLine::Done(s)) => {
                self.reader = None;
                Some(Ok(SearchItem::Done(s)))
            }
            Err(e) if cut(&e) && !self.restarted => {
                self.restarted = true;
                let link = match self.client.shared.next_link(&self.link).await {
                    Ok(l) => l,
                    Err(_) => return Some(Err(e)),
                };
                match self.client.open_search(&link, &self.params) {
                    Ok(r) => {
                        self.link = link;
                        self.reader = Some(r);
                        Some(Ok(SearchItem::Restarted))
                    }
                    Err(e) => Some(Err(e)),
                }
            }
            Err(e) => {
                self.reader = None;
                Some(Err(e))
            }
        }
    }
}

/// How an existing destination is handled (Skip is decided by the caller).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Conflict {
    Fail,
    /// Files only.
    Replace,
    KeepBoth,
}

/// Transfer progress.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: Option<u64>,
    /// Folders: (files done, files).
    pub files: Option<(u64, u64)>,
}

/// An upload's outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uploaded {
    pub result: WriteResult,
    /// Bytes the host already had from an earlier attempt (first open).
    pub resumed_from: u64,
}

/// A download's outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Downloaded {
    pub path: PathBuf,
    /// Names changed to be valid here: (host name, local name).
    pub renamed: Vec<(String, String)>,
    pub skipped_links: u32,
    pub size: u64,
    pub files: u64,
}

/// 32 hex digits: SHA-256 over the length-prefixed source path, size,
/// mtime and destination path (research R9); the same transfer gets the
/// same id after a reconnect, an app restart or a re-run.
pub fn upload_id(src: &Path, size: u64, mtime_ns: u128, dest: &str) -> String {
    let mut h = Sha256::new();
    let src = src.to_string_lossy();
    for part in [src.as_bytes(), dest.as_bytes()] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part);
    }
    h.update(size.to_le_bytes());
    h.update(mtime_ns.to_le_bytes());
    hex(&h.finalize()[..16])
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// A host name made valid for a local file system with `windows` rules
/// (research R14); whether it changed.
pub fn local_name_for(name: &str, windows: bool) -> (String, bool) {
    let mut out: String = name
        .chars()
        .map(|c| {
            let bad = c == '/'
                || c == '\0'
                || (windows && ("<>:\"\\|?*".contains(c) || ('\u{1}'..='\u{1f}').contains(&c)));
            if bad { '_' } else { c }
        })
        .collect();
    if windows {
        out = out.trim_end_matches(['.', ' ']).to_owned();
        let stem = out.split('.').next().unwrap_or("").trim_end();
        if WINDOWS_RESERVED
            .iter()
            .any(|r| r.eq_ignore_ascii_case(stem))
        {
            out.insert(0, '_');
        }
    }
    if out.is_empty() || out == "." || out == ".." {
        out = "_".into();
    }
    let changed = out != name;
    (out, changed)
}

/// `local_name_for` with this machine's rules.
pub fn local_name(name: &str) -> (String, bool) {
    local_name_for(name, cfg!(windows))
}

/// A tar entry path checked for extraction under a folder: relative, no
/// `.`/`..`, root or prefix, not empty; each name made valid here. `None`:
/// skip the entry.
pub fn safe_entry_path(entry: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for c in entry.components() {
        match c {
            Component::Normal(n) => out.push(local_name(n.to_str()?).0),
            _ => return None,
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

/// `name` numbered for "keep both": `a (1).txt`, folders `x (1)`.
fn numbered(name: &str, n: u32, dir: bool) -> String {
    match name.rfind('.') {
        Some(dot) if !dir && dot > 0 => format!("{} ({n}){}", &name[..dot], &name[dot..]),
        _ => format!("{name} ({n})"),
    }
}

/// `dir` + `name` on the host (`/` on Unix, `\` on Windows hosts; `~`
/// folders take `/`, which the daemon accepts on both).
pub fn join_remote(dir: &str, name: &str, platform: HostPlatform) -> String {
    let sep = if platform == HostPlatform::Windows && !dir.starts_with('~') {
        '\\'
    } else {
        '/'
    };
    if dir.ends_with(['/', '\\']) {
        format!("{dir}{name}")
    } else {
        format!("{dir}{sep}{name}")
    }
}

fn mtime_ns(m: &std::fs::Metadata) -> u128 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos())
}

fn unix_mode(m: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(m.permissions().mode() & 0o777)
    }
    #[cfg(windows)]
    {
        let _ = m;
        None
    }
}

fn set_hidden(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN, GetFileAttributesW, INVALID_FILE_ATTRIBUTES, SetFileAttributesW,
        };
        let w: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: a valid NUL-terminated wide path.
        unsafe {
            let a = GetFileAttributesW(w.as_ptr());
            if a != INVALID_FILE_ATTRIBUTES {
                SetFileAttributesW(w.as_ptr(), a | FILE_ATTRIBUTE_HIDDEN);
            }
        }
    }
    #[cfg(unix)]
    let _ = path;
}

/// Downloaded bytes handed to the disk at a time (see [`start_writeback`]).
const WRITEBACK_STEP: u64 = 8 << 20;

/// Starts writing `file`'s bytes `[from, to)` to disk without waiting, so
/// the fsync at the end waits for the tail only: Linux otherwise keeps a
/// large download in dirty pages until that fsync. Other systems write
/// dirty pages back on their own within about a second.
#[cfg(target_os = "linux")]
fn start_writeback(file: &std::fs::File, from: u64, to: u64) {
    use std::os::fd::AsRawFd;
    // Advisory: on an error the final fsync does all the work.
    // SAFETY: plain syscall on an open descriptor; no memory is passed.
    unsafe {
        libc::sync_file_range(
            file.as_raw_fd(),
            from as _,
            (to - from) as _,
            libc::SYNC_FILE_RANGE_WRITE,
        );
    }
}

#[cfg(not(target_os = "linux"))]
fn start_writeback(_: &std::fs::File, _: u64, _: u64) {}

/// SHA-256 of a local file as lowercase hex. A second thread hashes while
/// this one reads the next buffer: the hash is sent before the first byte
/// (`WriteParams.sha256`), so its time adds to every upload.
fn hash_local(path: &Path) -> std::io::Result<String> {
    const BUF: usize = 1 << 20;
    let mut f = std::fs::File::open(path)?;
    let (full_tx, full_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(2);
    let (free_tx, free_rx) = std::sync::mpsc::channel::<Vec<u8>>();
    for _ in 0..3 {
        let _ = free_tx.send(vec![0; BUF]);
    }
    std::thread::scope(|s| {
        let hasher = s.spawn(move || {
            let mut h = Sha256::new();
            for buf in full_rx {
                h.update(&buf);
                let _ = free_tx.send(buf);
            }
            h
        });
        let mut read = Ok(());
        for mut buf in free_rx.iter() {
            buf.resize(BUF, 0);
            match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    buf.truncate(n);
                    if full_tx.send(buf).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    read = Err(e);
                    break;
                }
            }
        }
        drop(full_tx);
        let h = hasher.join().expect("hasher");
        read.map(|()| hex(&h.finalize()))
    })
}

/// The first free local destination for `name` in `dir`.
fn free_local(dir: &Path, name: &str, is_dir: bool) -> Result<PathBuf, Error> {
    for n in 0..=999 {
        let candidate = if n == 0 {
            dir.join(name)
        } else {
            dir.join(numbered(name, n, is_dir))
        };
        if std::fs::symlink_metadata(&candidate).is_err() {
            return Ok(candidate);
        }
    }
    Err(rpc(
        code::FS_EXISTS,
        format!("{name} exists in {}", dir.display()),
    ))
}

/// `<dest>.divider-part` / `.<name>.divider-part` beside `dest`.
fn local_part(dest: &Path, is_dir: bool) -> PathBuf {
    let name = dest.file_name().unwrap_or_default().to_string_lossy();
    let parent = dest.parent().unwrap_or(Path::new("."));
    if is_dir {
        parent.join(format!(".{name}.divider-part"))
    } else {
        parent.join(format!("{name}.divider-part"))
    }
}

impl Client {
    /// The daemon negotiated `files` and `streams`.
    pub fn has_files(&self) -> bool {
        let info = self.info();
        info.has(capability::FILES) && info.has(capability::STREAMS)
    }

    fn files_unsupported(&self) -> Error {
        rpc(
            code::FILES_UNSUPPORTED,
            "the host runs an older Divider without file features",
        )
    }

    async fn fs_call<T: DeserializeOwned>(
        &self,
        name: &str,
        params: impl serde::Serialize,
    ) -> Result<T, Error> {
        if !self.has_files() {
            return Err(self.files_unsupported());
        }
        match self.shared.link()?.call(name, params).await {
            Err(Error::Rpc(e)) if e.code == code::METHOD_NOT_FOUND => Err(self.files_unsupported()),
            r => r,
        }
    }

    pub async fn fs_info(&self) -> Result<FsInfo, Error> {
        self.fs_call(method::FS_INFO, serde_json::json!({})).await
    }

    pub async fn fs_list(&self, path: &str, offset: u32, limit: u32) -> Result<ListResult, Error> {
        let p = ListParams {
            path: path.into(),
            offset,
            limit,
        };
        self.fs_call(method::FS_LIST, p).await
    }

    pub async fn fs_stat(&self, paths: &[String]) -> Result<Vec<Option<Entry>>, Error> {
        let p = PathsParams {
            paths: paths.to_vec(),
        };
        let r: StatResult = self.fs_call(method::FS_STAT, p).await?;
        Ok(r.entries)
    }

    /// Adds `paths` to this connection's watches (re-sent after every
    /// reconnect, followed by one `rescan`).
    pub async fn fs_watch(&self, paths: &[String]) -> Result<WatchResult, Error> {
        let p = PathsParams {
            paths: paths.to_vec(),
        };
        let r: WatchResult = self.fs_call(method::FS_WATCH, p).await?;
        self.shared
            .watches
            .lock()
            .expect("watches")
            .extend(r.watching.iter().cloned());
        Ok(r)
    }

    pub async fn fs_unwatch(&self, paths: &[String]) -> Result<(), Error> {
        {
            let mut w = self.shared.watches.lock().expect("watches");
            for p in paths {
                w.remove(p);
            }
        }
        let p = PathsParams {
            paths: paths.to_vec(),
        };
        let _: serde_json::Value = self.fs_call(method::FS_UNWATCH, p).await?;
        Ok(())
    }

    /// `fs.changed` notifications. A lagging receiver should re-read
    /// everything it watches (as for `rescan`).
    pub fn fs_changes(&self) -> tokio::sync::broadcast::Receiver<FsChanged> {
        self.shared.fs_changes.subscribe()
    }

    pub async fn fs_create(&self, dir: &str, name: &str, kind: CreateKind) -> Result<Entry, Error> {
        let p = CreateParams {
            dir: dir.into(),
            name: name.into(),
            kind,
        };
        self.fs_call(method::FS_CREATE, p).await
    }

    pub async fn fs_rename(&self, path: &str, name: &str) -> Result<Entry, Error> {
        let p = RenameParams {
            path: path.into(),
            name: name.into(),
        };
        self.fs_call(method::FS_RENAME, p).await
    }

    pub async fn fs_move(&self, path: &str, dir: &str) -> Result<Entry, Error> {
        let p = MoveParams {
            path: path.into(),
            dir: dir.into(),
        };
        self.fs_call(method::FS_MOVE, p).await
    }

    pub async fn fs_delete(&self, path: &str) -> Result<u64, Error> {
        let p = DeleteParams { path: path.into() };
        let r: DeleteResult = self.fs_call(method::FS_DELETE, p).await?;
        Ok(r.deleted)
    }

    pub async fn fs_find(&self, root: &str, query: &str, limit: u16) -> Result<FindResult, Error> {
        let p = FindParams {
            root: root.into(),
            query: query.into(),
            limit,
        };
        self.fs_call(method::FS_FIND, p).await
    }

    fn open_fs(
        &self,
        link: &Arc<Link>,
        kind: &str,
        params: impl serde::Serialize,
    ) -> Result<Reader, Error> {
        if !self.has_files() {
            return Err(self.files_unsupported());
        }
        let s = crate::stream::open(
            &self.shared.streams,
            link.clone(),
            kind,
            serde_json::to_value(params).expect("params serialize"),
        )?;
        Ok(Reader::new(s))
    }

    /// Runs `op` on the current link and, after a disconnect or handover,
    /// on the next one, at most `tries` times in all (any lineage: files
    /// are host state).
    async fn with_resumes<T, F, Fut>(&self, tries: u32, mut op: F) -> Result<T, Error>
    where
        F: FnMut(Arc<Link>, u32) -> Fut,
        Fut: Future<Output = Result<T, Error>>,
    {
        let mut link = self.shared.link()?;
        let mut attempt = 0;
        loop {
            match op(link.clone(), attempt).await {
                Err(e) if cut(&e) && attempt + 1 < tries => {
                    attempt += 1;
                    link = self.shared.next_link(&link).await.map_err(|_| e)?;
                }
                r => return r,
            }
        }
    }

    /// After a cut connection: the next link while resumes are left, else
    /// the error.
    async fn resume_link(
        &self,
        link: &Arc<Link>,
        attempt: &mut u32,
        e: Error,
    ) -> Result<Arc<Link>, Error> {
        if !cut(&e) || *attempt >= MAX_RESUMES {
            return Err(e);
        }
        *attempt += 1;
        self.shared.next_link(link).await.map_err(|_| e)
    }

    /// The content of any file of at most `max` bytes, binary included,
    /// reporting `progress(received, size)` after each chunk; a larger
    /// file returns only the header (`Skipped`). Resumes like `read_file`
    /// (two tries; progress starts again). Dropping the future cancels.
    pub async fn read_bytes(
        &self,
        path: &str,
        max: u64,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<ReadFile, Error> {
        let mut link = self.shared.link()?;
        let mut attempt = 0;
        loop {
            match self.read_bytes_once(&link, path, max, &mut progress).await {
                Err(e) if cut(&e) && attempt == 0 => {
                    attempt += 1;
                    link = self.shared.next_link(&link).await.map_err(|_| e)?;
                }
                r => return r,
            }
        }
    }

    async fn read_bytes_once(
        &self,
        link: &Arc<Link>,
        path: &str,
        max: u64,
        progress: &mut impl FnMut(u64, u64),
    ) -> Result<ReadFile, Error> {
        let params = ReadParams {
            path: path.into(),
            ..Default::default()
        };
        let mut r = self.open_fs(link, pfs::STREAM_FS_READ, params)?;
        r.s.finish();
        let ReadHeader::File {
            size, etag, binary, ..
        } = r.line().await?
        else {
            return Err(rpc(code::FS_WRONG_KIND, format!("{path} is a folder")));
        };
        if size > max {
            return Ok(ReadFile::Skipped { size, binary, etag });
        }
        let mut bytes = Vec::with_capacity(size as usize);
        progress(0, size);
        while let Some(c) = r.chunk().await {
            bytes.extend_from_slice(&c?);
            progress(bytes.len() as u64, size);
        }
        Ok(ReadFile::Content(FileContent { bytes, etag, size }))
    }

    /// The content and tag of a file when the header says it is at most
    /// `max` bytes and not binary; otherwise only the header (`Skipped`).
    pub async fn read_file(&self, path: &str, max: u64) -> Result<ReadFile, Error> {
        self.with_resumes(2, |link, _| async move {
            let params = ReadParams {
                path: path.into(),
                ..Default::default()
            };
            let mut r = self.open_fs(&link, pfs::STREAM_FS_READ, params)?;
            r.s.finish();
            let ReadHeader::File {
                size, etag, binary, ..
            } = r.line().await?
            else {
                return Err(rpc(code::FS_WRONG_KIND, format!("{path} is a folder")));
            };
            if size > max || binary {
                return Ok(ReadFile::Skipped { size, binary, etag });
            }
            let mut bytes = Vec::with_capacity(size as usize);
            while let Some(c) = r.chunk().await {
                bytes.extend_from_slice(&c?);
            }
            Ok(ReadFile::Content(FileContent { bytes, etag, size }))
        })
        .await
    }

    /// Saves `bytes` to `path` if it still is the version `if_match` names
    /// (a tag; `"*"`: whatever exists; `None`: create only). Not resumable;
    /// once more from the start after a reconnect.
    pub async fn write_file(
        &self,
        path: &str,
        bytes: &[u8],
        if_match: Option<&str>,
    ) -> Result<WriteResult, Error> {
        let params = WriteParams {
            path: path.into(),
            size: Some(bytes.len() as u64),
            sha256: Some(hex(&Sha256::digest(bytes))),
            if_match: if_match.map(str::to_owned),
            ..Default::default()
        };
        self.with_resumes(2, |link, _| {
            let params = params.clone();
            async move {
                let mut r = self.open_fs(&link, pfs::STREAM_FS_WRITE, params)?;
                let start: WriteStart = r.line().await?;
                r.send(&bytes[start.offset as usize..]).await?;
                r.s.finish();
                r.line().await
            }
        })
        .await
    }

    fn open_search(&self, link: &Arc<Link>, params: &SearchParams) -> Result<Reader, Error> {
        let mut r = self.open_fs(link, pfs::STREAM_FS_SEARCH, params)?;
        r.s.finish();
        Ok(r)
    }

    /// Starts a search; results arrive through the returned stream.
    pub async fn search(&self, params: SearchParams) -> Result<SearchStream, Error> {
        let link = self.shared.link()?;
        let reader = self.open_search(&link, &params)?;
        Ok(SearchStream {
            client: self.clone(),
            params,
            link,
            reader: Some(reader),
            restarted: false,
        })
    }

    /// Uploads local file or folder `local` into host folder `dest_dir`.
    pub async fn upload(
        &self,
        local: &Path,
        dest_dir: &str,
        conflict: Conflict,
        mut progress: impl FnMut(Progress),
    ) -> Result<Uploaded, Error> {
        if !self.has_files() {
            return Err(self.files_unsupported());
        }
        let m = std::fs::metadata(local)?;
        let name = local
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| {
                rpc(
                    code::INVALID_PARAMS,
                    format!("{} has no usable name", local.display()),
                )
            })?
            .to_owned();
        let platform = self.fs_info().await?.platform;
        let dest = join_remote(dest_dir, &name, platform);
        if m.is_dir() {
            if conflict == Conflict::Replace {
                return Err(rpc(code::INVALID_PARAMS, "folders are never replaced"));
            }
            return self.upload_dir(local, &dest, conflict, &mut progress).await;
        }
        let abs = std::fs::canonicalize(local)?;
        let size = m.len();
        let sha = {
            let path = abs.clone();
            tokio::task::spawn_blocking(move || hash_local(&path))
                .await
                .map_err(|e| Error::Protocol(e.to_string()))??
        };
        let params = WriteParams {
            path: dest.clone(),
            size: Some(size),
            sha256: Some(sha),
            if_match: (conflict == Conflict::Replace).then(|| "*".to_owned()),
            upload_id: Some(upload_id(&abs, size, mtime_ns(&m), &dest)),
            mode: unix_mode(&m),
            keep_both: conflict == Conflict::KeepBoth,
            ..Default::default()
        };
        let mut first_offset = None;
        let (mut link, mut attempt) = (self.shared.link()?, 0);
        let result = loop {
            match self
                .upload_attempt(&link, &params, &abs, size, &mut first_offset, &mut progress)
                .await
            {
                Err(e) => link = self.resume_link(&link, &mut attempt, e).await?,
                Ok(r) => break r,
            }
        };
        Ok(Uploaded {
            result,
            resumed_from: first_offset.unwrap_or(0),
        })
    }

    async fn upload_attempt(
        &self,
        link: &Arc<Link>,
        params: &WriteParams,
        abs: &Path,
        size: u64,
        first: &mut Option<u64>,
        progress: &mut impl FnMut(Progress),
    ) -> Result<WriteResult, Error> {
        let mut r = self.open_fs(link, pfs::STREAM_FS_WRITE, params)?;
        let start: WriteStart = r.line().await?;
        first.get_or_insert(start.offset);
        let mut f = std::fs::File::open(abs)?;
        f.seek(std::io::SeekFrom::Start(start.offset))?;
        let mut done = start.offset;
        let mut buf = vec![0u8; MAX_DATA];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            r.send(&buf[..n]).await?;
            done += n as u64;
            progress(Progress {
                done,
                total: Some(size),
                files: None,
            });
        }
        r.s.finish();
        r.line::<WriteResult>().await
    }

    async fn upload_dir(
        &self,
        local: &Path,
        dest: &str,
        conflict: Conflict,
        progress: &mut impl FnMut(Progress),
    ) -> Result<Uploaded, Error> {
        let (files, bytes, local_links) = local_walk(local);
        let params = WriteParams {
            path: dest.into(),
            archive: true,
            bytes: Some(bytes),
            keep_both: conflict == Conflict::KeepBoth,
            ..Default::default()
        };
        let (mut link, mut attempt) = (self.shared.link()?, 0);
        let mut result = loop {
            match self
                .upload_dir_attempt(&link, &params, local, files, bytes, progress)
                .await
            {
                Err(e) => link = self.resume_link(&link, &mut attempt, e).await?,
                Ok(r) => break r,
            }
        };
        result.skipped_links += local_links;
        Ok(Uploaded {
            result,
            resumed_from: 0,
        })
    }

    async fn upload_dir_attempt(
        &self,
        link: &Arc<Link>,
        params: &WriteParams,
        local: &Path,
        files: u64,
        bytes: u64,
        progress: &mut impl FnMut(Progress),
    ) -> Result<WriteResult, Error> {
        let mut r = self.open_fs(link, pfs::STREAM_FS_WRITE, params)?;
        let _: WriteStart = r.line().await?;
        let (tx, mut rx) = mpsc::channel::<std::io::Result<Vec<u8>>>(16);
        let local = local.to_path_buf();
        let builder = tokio::task::spawn_blocking(move || build_tar(&local, tx));
        let mut done = 0u64;
        while let Some(chunk) = rx.recv().await {
            let chunk = chunk?;
            r.send(&chunk).await?;
            done += chunk.len() as u64;
            progress(Progress {
                done: done.min(bytes),
                total: Some(bytes),
                files: Some((0, files)),
            });
        }
        builder
            .await
            .map_err(|e| Error::Protocol(e.to_string()))??;
        r.s.finish();
        r.line::<WriteResult>().await
    }

    /// Downloads host file or folder `remote` into local folder `local_dir`
    /// (or, for a file, to `local_dir` itself when `as_file` is set).
    pub async fn download(
        &self,
        remote: &Entry,
        local_dir: &Path,
        conflict: Conflict,
        progress: impl FnMut(Progress),
    ) -> Result<Downloaded, Error> {
        let (name, changed) = local_name(&remote.name);
        let mut renamed = Vec::new();
        if changed {
            renamed.push((remote.name.clone(), name.clone()));
        }
        self.download_to(remote, local_dir, &name, conflict, renamed, progress)
            .await
    }

    /// `download` to the exact local name `name` in `local_dir`.
    pub async fn download_to(
        &self,
        remote: &Entry,
        local_dir: &Path,
        name: &str,
        conflict: Conflict,
        renamed: Vec<(String, String)>,
        mut progress: impl FnMut(Progress),
    ) -> Result<Downloaded, Error> {
        if !self.has_files() {
            return Err(self.files_unsupported());
        }
        let is_dir = remote.is_dir();
        let existing = local_dir.join(name);
        let dest = if std::fs::symlink_metadata(&existing).is_ok() {
            match (conflict, is_dir) {
                (Conflict::Replace, false) => existing,
                (Conflict::Replace, true) => {
                    return Err(rpc(code::INVALID_PARAMS, "folders are never replaced"));
                }
                (Conflict::Fail, _) => {
                    return Err(rpc(
                        code::FS_EXISTS,
                        format!("{} exists", existing.display()),
                    ));
                }
                (Conflict::KeepBoth, _) => free_local(local_dir, name, is_dir)?,
            }
        } else {
            existing
        };
        if is_dir {
            return self
                .download_dir(remote, &dest, renamed, &mut progress)
                .await;
        }
        let part = local_part(&dest, false);
        let _ = std::fs::remove_file(&part);
        let mut etag: Option<String> = None;
        let mut restarted = false;
        let (mut link, mut attempt) = (self.shared.link()?, 0);
        let size = loop {
            match self
                .download_attempt(
                    &link,
                    remote,
                    &part,
                    &mut etag,
                    &mut restarted,
                    &mut progress,
                )
                .await
            {
                Err(e) => match self.resume_link(&link, &mut attempt, e).await {
                    Ok(l) => link = l,
                    Err(e) => break Err(e),
                },
                Ok(s) => break Ok(s),
            }
        };
        let size = match size {
            Ok(s) => s,
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                return Err(e);
            }
        };
        if conflict != Conflict::Replace && std::fs::symlink_metadata(&dest).is_ok() {
            let _ = std::fs::remove_file(&part);
            return Err(rpc(code::FS_EXISTS, format!("{} exists", dest.display())));
        }
        std::fs::rename(&part, &dest)?;
        Ok(Downloaded {
            path: dest,
            renamed,
            skipped_links: 0,
            size,
            files: 1,
        })
    }

    async fn download_attempt(
        &self,
        link: &Arc<Link>,
        remote: &Entry,
        part: &Path,
        etag: &mut Option<String>,
        restarted: &mut bool,
        progress: &mut impl FnMut(Progress),
    ) -> Result<u64, Error> {
        loop {
            let have = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
            let resumed = etag.is_some() && have > 0;
            let params = ReadParams {
                path: remote.path.clone(),
                offset: if resumed { have } else { 0 },
                if_match: etag.clone(),
                archive: false,
            };
            let mut r = self.open_fs(link, pfs::STREAM_FS_READ, params)?;
            r.s.finish();
            let header: ReadHeader = match r.line().await {
                Err(Error::Rpc(e))
                    if e.code == code::FS_CONFLICT && etag.is_some() && !*restarted =>
                {
                    // Changed on the host since the first attempt: once from 0.
                    *restarted = true;
                    *etag = None;
                    let _ = std::fs::remove_file(part);
                    continue;
                }
                r => r?,
            };
            let ReadHeader::File {
                size, etag: tag, ..
            } = header
            else {
                return Err(rpc(
                    code::FS_WRONG_KIND,
                    format!("{} is a folder", remote.path),
                ));
            };
            etag.get_or_insert(tag);
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(part)?;
            if !resumed {
                f.set_len(0)?;
                set_hidden(part);
            }
            let mut done = f.metadata()?.len();
            let mut flushed = done;
            while let Some(c) = r.chunk().await {
                let c = c?;
                f.write_all(&c)?;
                done += c.len() as u64;
                if done - flushed >= WRITEBACK_STEP {
                    start_writeback(&f, flushed, done);
                    flushed = done;
                }
                progress(Progress {
                    done,
                    total: Some(size),
                    files: None,
                });
            }
            f.sync_all()?;
            if done != size {
                return Err(rpc(code::FS_IO_ERROR, "the download ended early"));
            }
            return Ok(size);
        }
    }

    async fn download_dir(
        &self,
        remote: &Entry,
        dest: &Path,
        mut renamed: Vec<(String, String)>,
        progress: &mut impl FnMut(Progress),
    ) -> Result<Downloaded, Error> {
        let part = local_part(dest, true);
        let (mut link, mut attempt) = (self.shared.link()?, 0);
        let outcome = loop {
            match self
                .download_dir_attempt(&link, remote, &part, progress)
                .await
            {
                Err(e) => match self.resume_link(&link, &mut attempt, e).await {
                    Ok(l) => link = l,
                    Err(e) => break Err(e),
                },
                Ok(o) => break Ok(o),
            }
        };
        let (x, files, bytes) = match outcome {
            Ok(o) => o,
            Err(e) => {
                let _ = std::fs::remove_dir_all(&part);
                return Err(e);
            }
        };
        if std::fs::symlink_metadata(dest).is_ok() {
            let _ = std::fs::remove_dir_all(&part);
            return Err(rpc(code::FS_EXISTS, format!("{} exists", dest.display())));
        }
        std::fs::rename(&part, dest)?;
        unhide(dest);
        renamed.extend(x.renamed);
        Ok(Downloaded {
            path: dest.to_path_buf(),
            renamed,
            skipped_links: x.skipped,
            size: bytes,
            files,
        })
    }
}

impl Client {
    async fn download_dir_attempt(
        &self,
        link: &Arc<Link>,
        remote: &Entry,
        part: &Path,
        progress: &mut impl FnMut(Progress),
    ) -> Result<(LocalExtract, u64, u64), Error> {
        let _ = std::fs::remove_dir_all(part);
        std::fs::create_dir(part)?;
        set_hidden(part);
        let params = ReadParams {
            path: remote.path.clone(),
            archive: true,
            ..Default::default()
        };
        let mut r = self.open_fs(link, pfs::STREAM_FS_READ, params)?;
        r.s.finish();
        let ReadHeader::Archive { files, bytes } = r.line().await? else {
            return Err(rpc(
                code::FS_WRONG_KIND,
                format!("{} is not a folder", remote.path),
            ));
        };
        let (tx, rx) = mpsc::channel::<Vec<u8>>(16);
        let into = part.to_path_buf();
        let extractor = tokio::task::spawn_blocking(move || extract_local(rx, &into));
        let mut done = 0u64;
        let mut failed = None;
        while let Some(c) = r.chunk().await {
            match c {
                Ok(c) => {
                    done += c.len() as u64;
                    progress(Progress {
                        done: done.min(bytes),
                        total: Some(bytes),
                        files: Some((0, files)),
                    });
                    if tx.send(c).await.is_err() {
                        break;
                    }
                }
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        drop(tx);
        let extracted = extractor
            .await
            .map_err(|e| Error::Protocol(e.to_string()))?;
        if let Some(e) = failed {
            return Err(e);
        }
        Ok((extracted?, files, bytes))
    }
}

fn unhide(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN, GetFileAttributesW, INVALID_FILE_ATTRIBUTES, SetFileAttributesW,
        };
        let w: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: a valid NUL-terminated wide path.
        unsafe {
            let a = GetFileAttributesW(w.as_ptr());
            if a != INVALID_FILE_ATTRIBUTES {
                SetFileAttributesW(w.as_ptr(), a & !FILE_ATTRIBUTE_HIDDEN);
            }
        }
    }
    #[cfg(unix)]
    let _ = path;
}

/// Regular files, their bytes and skipped links under `dir`.
fn local_walk(dir: &Path) -> (u64, u64, u32) {
    let (mut files, mut bytes, mut links) = (0, 0, 0);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let Ok(m) = std::fs::symlink_metadata(e.path()) else {
                continue;
            };
            if m.file_type().is_symlink() {
                links += 1;
            } else if m.is_dir() {
                stack.push(e.path());
            } else if m.is_file() {
                files += 1;
                bytes += m.len();
            }
        }
    }
    (files, bytes, links)
}

/// A `Write` handing chunks to an async receiver.
struct ChannelWriter {
    tx: mpsc::Sender<std::io::Result<Vec<u8>>>,
    buf: Vec<u8>,
}

impl Write for ChannelWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= MAX_DATA {
            self.flush()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let chunk = std::mem::take(&mut self.buf);
        self.tx
            .blocking_send(Ok(chunk))
            .map_err(|_| std::io::Error::other("the upload ended"))
    }
}

/// A tar of `dir`'s contents (folders, files; links skipped).
fn build_tar(dir: &Path, tx: mpsc::Sender<std::io::Result<Vec<u8>>>) -> std::io::Result<()> {
    fn add(b: &mut tar::Builder<ChannelWriter>, root: &Path, dir: &Path) -> std::io::Result<()> {
        let mut entries: Vec<_> = std::fs::read_dir(dir)?.collect::<Result<_, _>>()?;
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let path = e.path();
            let rel = path.strip_prefix(root).expect("under root");
            let m = std::fs::symlink_metadata(&path)?;
            if m.is_dir() {
                b.append_dir(rel, &path)?;
                add(b, root, &path)?;
            } else if m.is_file() {
                b.append_path_with_name(&path, rel)?;
            }
        }
        Ok(())
    }
    let mut b = tar::Builder::new(ChannelWriter {
        tx: tx.clone(),
        buf: Vec::new(),
    });
    b.follow_symlinks(false);
    if let Err(e) = add(&mut b, dir, dir) {
        let _ = tx.blocking_send(Err(std::io::Error::new(e.kind(), e.to_string())));
        return Err(e);
    }
    b.into_inner()?.flush()
}

/// Bytes from the stream for the extracting thread.
struct ChannelReader {
    rx: mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
    tail: Vec<u8>,
    consumed: u64,
}

impl Read for ChannelReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.pos >= self.buf.len() {
            match self.rx.blocking_recv() {
                Some(b) => {
                    self.buf = b;
                    self.pos = 0;
                }
                None => return Ok(0),
            }
        }
        let n = out.len().min(self.buf.len() - self.pos);
        out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
        self.pos += n;
        self.consumed += n as u64;
        self.tail.extend_from_slice(&out[..n]);
        if self.tail.len() > 512 {
            let cut = self.tail.len() - 512;
            self.tail.drain(..cut);
        }
        Ok(n)
    }
}

struct LocalExtract {
    skipped: u32,
    renamed: Vec<(String, String)>,
}

/// Extracts a tar into `into`: plain files and folders at safe paths only.
fn extract_local(rx: mpsc::Receiver<Vec<u8>>, into: &Path) -> Result<LocalExtract, Error> {
    let mut reader = ChannelReader {
        rx,
        buf: Vec::new(),
        pos: 0,
        tail: Vec::new(),
        consumed: 0,
    };
    let incomplete = || rpc(code::FS_IO_ERROR, "the folder download is incomplete");
    let mut out = LocalExtract {
        skipped: 0,
        renamed: Vec::new(),
    };
    {
        let mut archive = tar::Archive::new(&mut reader);
        for entry in archive.entries().map_err(|_| incomplete())? {
            let mut entry = entry.map_err(|_| incomplete())?;
            let kind = entry.header().entry_type();
            if !matches!(
                kind,
                tar::EntryType::Regular | tar::EntryType::Continuous | tar::EntryType::Directory
            ) {
                out.skipped += 1;
                continue;
            }
            let raw = entry.path().map_err(|_| incomplete())?.into_owned();
            let Some(rel) = safe_entry_path(&raw) else {
                out.skipped += 1;
                continue;
            };
            if rel != raw {
                out.renamed.push((
                    raw.to_string_lossy().into_owned(),
                    rel.to_string_lossy().into_owned(),
                ));
            }
            let dest = into.join(&rel);
            if kind == tar::EntryType::Directory {
                std::fs::create_dir_all(&dest)?;
                continue;
            }
            if let Some(p) = dest.parent() {
                std::fs::create_dir_all(p)?;
            }
            let mut f = std::fs::File::create(&dest)?;
            std::io::copy(&mut entry, &mut f).map_err(|_| incomplete())?;
            #[cfg(unix)]
            if let Ok(mode) = entry.header().mode() {
                use std::os::unix::fs::PermissionsExt;
                let _ = f.set_permissions(std::fs::Permissions::from_mode(mode & 0o777));
            }
        }
    }
    if !reader.consumed.is_multiple_of(512)
        || reader.tail.len() < 512
        || reader.tail.iter().any(|b| *b != 0)
    {
        return Err(incomplete());
    }
    let mut sink = [0u8; 4096];
    while reader.read(&mut sink).map(|n| n > 0).unwrap_or(false) {}
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_name_table() {
        let w = |n| local_name_for(n, true);
        assert_eq!(w("a.txt"), ("a.txt".into(), false));
        assert_eq!(w("aux.txt"), ("_aux.txt".into(), true));
        assert_eq!(w("CON"), ("_CON".into(), true));
        assert_eq!(w("a:b?.txt"), ("a_b_.txt".into(), true));
        assert_eq!(w("trail. "), ("trail".into(), true));
        assert_eq!(w("..."), ("_".into(), true));
        assert_eq!(w("tab\there"), ("tab_here".into(), true));
        assert_eq!(w("COM10"), ("COM10".into(), false));
        let u = |n| local_name_for(n, false);
        assert_eq!(u("a:b?.txt"), ("a:b?.txt".into(), false));
        assert_eq!(u(""), ("_".into(), true));
        assert_eq!(u("a/b"), ("a_b".into(), true));
    }

    #[test]
    fn safe_entry_path_table() {
        assert_eq!(
            safe_entry_path(Path::new("a/b.txt")),
            Some(PathBuf::from("a/b.txt"))
        );
        for bad in ["/abs", "../x", "a/../b", "./a", ""] {
            assert_eq!(safe_entry_path(Path::new(bad)), None, "{bad:?}");
        }
    }

    #[test]
    fn upload_ids_are_stable_and_distinct() {
        let a = upload_id(Path::new("/a"), 1, 2, "~/x");
        assert_eq!(a.len(), 32);
        assert_eq!(a, upload_id(Path::new("/a"), 1, 2, "~/x"));
        assert_ne!(a, upload_id(Path::new("/a"), 1, 3, "~/x"));
        assert_ne!(a, upload_id(Path::new("/a"), 1, 2, "~/y"));
        // Length prefixes keep ("ab", "c") and ("a", "bc") apart.
        assert_ne!(
            upload_id(Path::new("ab"), 0, 0, "c"),
            upload_id(Path::new("a"), 0, 0, "bc")
        );
    }

    #[test]
    fn stream_errors_become_error_objects() {
        let obj = r#"{"code":73,"message":"changed","data":{"etag":null}}"#;
        match stream_error(Error::Stream {
            code: close::REFUSED,
            message: obj.into(),
        }) {
            Error::Rpc(e) => assert_eq!(
                (e.code, e.data),
                (73, Some(serde_json::json!({"etag": null})))
            ),
            e => panic!("{e}"),
        }
        match stream_error(Error::Stream {
            code: close::ERROR,
            message: "plain".into(),
        }) {
            Error::Rpc(e) => assert_eq!((e.code, e.message.as_str()), (code::FS_IO_ERROR, "plain")),
            e => panic!("{e}"),
        }
        assert!(matches!(
            stream_error(Error::Disconnected),
            Error::Disconnected
        ));
    }

    /// A daemon without `files`: every call fails locally with
    /// `FILES_UNSUPPORTED`; nothing but `hello` reaches it.
    #[tokio::test(flavor = "multi_thread")]
    async fn older_daemon_fails_locally() {
        use divider_proto::rpc::{self as prpc, HelloResult};
        use divider_proto::{Frame, Message};
        use std::sync::Mutex as StdMutex;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let seen: Arc<StdMutex<Vec<String>>> = Arc::default();
        let seen2 = seen.clone();
        let client = Client::connect_with(move || {
            let seen = seen2.clone();
            async move {
                let (ours, mut theirs) = tokio::io::duplex(1 << 16);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while let Ok(n) = theirs.read(&mut chunk).await {
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        while let Ok(Some((frame, len))) = Frame::decode(&buf) {
                            buf.drain(..len);
                            let Frame::Control(json) = frame else {
                                continue;
                            };
                            let Ok(Message::Request { id, method, .. }) = Message::decode(&json)
                            else {
                                continue;
                            };
                            seen.lock().unwrap().push(method.clone());
                            let result = Ok(serde_json::json!(HelloResult {
                                protocol: 2,
                                daemon_version: "0.0.1".into(),
                                instance: "0.0.1-0000000000000000".into(),
                                pid: 1,
                                lost_sessions: 0,
                                other_daemons: Vec::new(),
                                elevated: false,
                                capabilities: vec!["streams".into()],
                                lineage: "x".into(),
                            }));
                            let frame =
                                prpc::control_frame(&Message::Response { id, result }).unwrap();
                            if theirs.write_all(&frame).await.is_err() {
                                return;
                            }
                        }
                    }
                });
                Ok(ours)
            }
        })
        .await
        .unwrap();
        assert!(!client.has_files());
        let unsupported =
            |e: Error| matches!(e, Error::Rpc(r) if r.code == code::FILES_UNSUPPORTED);
        assert!(unsupported(client.fs_list("~", 0, 10).await.unwrap_err()));
        assert!(unsupported(client.read_file("~/a", 10).await.unwrap_err()));
        assert!(unsupported(
            client.write_file("~/a", b"x", None).await.unwrap_err()
        ));
        assert!(unsupported(
            client.search(SearchParams::default()).await.err().unwrap()
        ));
        assert!(unsupported(
            client
                .upload(Path::new("Cargo.toml"), "~", Conflict::Fail, |_| {})
                .await
                .unwrap_err()
        ));
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert_eq!(*seen.lock().unwrap(), ["hello"]);
    }

    #[test]
    fn remote_join_and_numbering() {
        assert_eq!(join_remote("/a", "b", HostPlatform::Unix), "/a/b");
        assert_eq!(join_remote("/", "b", HostPlatform::Unix), "/b");
        assert_eq!(join_remote("C:\\x", "b", HostPlatform::Windows), "C:\\x\\b");
        assert_eq!(join_remote("~", "b", HostPlatform::Windows), "~/b");
        assert_eq!(numbered("a.txt", 2, false), "a (2).txt");
        assert_eq!(numbered("x", 1, true), "x (1)");
    }
}
