//! Stream kinds `fs.read` and `fs.write` (spec 015 contracts/streams.md):
//! file content with its version tag or a folder as a tar archive, both
//! ways; conditional, verified, atomic, resumable uploads; and the 24 h
//! sweep of upload parts.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use divider_proto::fs::{
    EntryKind, FREE_RESERVE, HASH_MAX, ReadHeader, ReadParams, WriteParams, WriteResult,
    WriteStart, close_message,
};
use divider_proto::rpc::{RpcError, code};
use divider_proto::stream::close;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;

use super::FsService;
use super::etag::{self, Stat};
use super::path::{Platform, check_name, display};
use super::platform::{self, io_error};
use crate::log;
use crate::streams::StreamIo;
use crate::upload::{Commit, Upload, UploadError, numbered, parse_sha256};

/// Bytes per chunk read from disk.
const CHUNK: usize = 64 * 1024;
/// Upload parts and archive temporaries older than this are swept.
pub const PART_MAX_AGE: Duration = Duration::from_secs(24 * 3600);
/// Bytes looked at for the binary flag.
const SNIFF: usize = 8 * 1024;

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError::new(code::INVALID_PARAMS, message)
}

fn wrong_kind(message: impl Into<String>) -> RpcError {
    RpcError::new(code::FS_WRONG_KIND, message)
}

fn conflict(message: &str, current: Option<String>) -> RpcError {
    RpcError::new(code::FS_CONFLICT, message).with_data(json!({ "etag": current }))
}

fn line(v: &impl Serialize) -> Vec<u8> {
    let mut b = serde_json::to_vec(v).expect("serializes");
    b.push(b'\n');
    b
}

fn refuse(io: StreamIo, what: &str, e: &RpcError) {
    log!("fs: {what} refused: {}", e.message);
    io.refuse(&close_message(e));
}

fn fail(io: &mut StreamIo, what: &str, e: &RpcError) {
    log!("fs: {what} failed: {}", e.message);
    io.abort(close::ERROR, &close_message(e));
}

/// 16 random hex digits for temporary names.
fn random16() -> String {
    let mut b = [0u8; 8];
    let _ = getrandom::getrandom(&mut b);
    crate::upload::hex(&b)
}

fn sniff_binary(head: &[u8]) -> bool {
    head[..head.len().min(SNIFF)].contains(&0)
}

// ---------------------------------------------------------------- fs.read

/// The `fs.read` handler.
pub async fn read(svc: Arc<FsService>, params: Value, io: StreamIo) {
    let p: ReadParams = match serde_json::from_value(params) {
        Ok(p) => p,
        Err(e) => return refuse(io, "read", &invalid(format!("bad fs.read params: {e}"))),
    };
    let path = match svc.resolve(&p.path) {
        Ok(path) => path,
        Err(e) => return refuse(io, "read", &e),
    };
    let what = format!("read {}", path.display());
    let m = match std::fs::metadata(&path) {
        Ok(m) => m,
        Err(e) => return refuse(io, &what, &io_error(&e, &path)),
    };
    if m.is_dir() {
        if !p.archive {
            return refuse(
                io,
                &what,
                &wrong_kind(format!("{} is a folder", path.display())),
            );
        }
        if p.offset != 0 {
            return refuse(io, &what, &invalid("archives start at offset 0"));
        }
        return read_archive(path, io, what).await;
    }
    if p.archive {
        return refuse(
            io,
            &what,
            &wrong_kind(format!("{} is not a folder", path.display())),
        );
    }
    if !m.is_file() {
        return refuse(
            io,
            &what,
            &wrong_kind(format!("{} is not a regular file", path.display())),
        );
    }
    if let Some(tag) = &p.if_match {
        let now = path.clone();
        let tag = tag.clone();
        let checked = tokio::task::spawn_blocking(move || {
            etag::matches(&tag, &now).map(|ok| {
                (
                    ok,
                    (!ok).then(|| etag::current(&now).ok().flatten()).flatten(),
                )
            })
        })
        .await
        .expect("tag check");
        match checked {
            Ok((true, _)) => {}
            Ok((false, current)) => {
                return refuse(
                    io,
                    &what,
                    &conflict("file changed on disk since it was read", current),
                );
            }
            Err(e) => return refuse(io, &what, &io_error(&e, &path)),
        }
    }
    if p.offset > m.len() {
        return refuse(
            io,
            &what,
            &invalid(format!(
                "offset {} is beyond the file's {} bytes",
                p.offset,
                m.len()
            )),
        );
    }
    if let Err(e) = std::fs::File::open(&path) {
        return refuse(io, &what, &io_error(&e, &path));
    }
    if m.len() <= HASH_MAX {
        read_small(svc, path, p.offset, io, what).await
    } else {
        read_large(path, p.offset, io, what).await
    }
}

/// Reads a file whole (stat before and after must agree, one retry).
fn snapshot(path: &Path) -> Result<(Vec<u8>, Stat), RpcError> {
    for _ in 0..2 {
        let before = Stat::of(path).map_err(|e| io_error(&e, path))?;
        let bytes = std::fs::read(path).map_err(|e| io_error(&e, path))?;
        if Stat::of(path).ok() == Some(before) && bytes.len() as u64 == before.size {
            return Ok((bytes, before));
        }
    }
    Err(conflict("file changed while reading", None))
}

fn file_header(stat: &Stat, sha16: Option<&str>, binary: bool, path: &Path) -> ReadHeader {
    ReadHeader::File {
        size: stat.size,
        etag: etag::make(stat, sha16, SystemTime::now()),
        binary,
        mtime_ms: (stat.mtime_ns / 1_000_000) as u64,
        mode: std::fs::metadata(path)
            .ok()
            .and_then(|m| platform::mode_of(&m)),
    }
}

async fn read_small(
    svc: Arc<FsService>,
    path: PathBuf,
    offset: u64,
    mut io: StreamIo,
    what: String,
) {
    let Ok(_permit) = svc.whole_reads.acquire().await else {
        return;
    };
    let p = path.clone();
    let snap = tokio::task::spawn_blocking(move || snapshot(&p))
        .await
        .expect("snapshot");
    let (bytes, stat) = match snap {
        Ok(s) => s,
        Err(e) => return refuse(io, &what, &e),
    };
    let sha16 = etag::sha16(&Sha256::digest(&bytes));
    let header = file_header(&stat, Some(&sha16), sniff_binary(&bytes), &path);
    if io.send(&line(&header)).await.is_err() {
        return;
    }
    if io.send(&bytes[offset as usize..]).await.is_ok() {
        io.finish();
        log!("fs: {what}: {} bytes", bytes.len() as u64 - offset);
    }
}

async fn read_large(path: PathBuf, offset: u64, mut io: StreamIo, what: String) {
    let (tx, mut rx) = mpsc::channel::<Result<Vec<u8>, RpcError>>(16);
    let p = path.clone();
    let reader = tokio::task::spawn_blocking(move || -> Result<(), RpcError> {
        use std::io::Seek;
        let start = Stat::of(&p).map_err(|e| io_error(&e, &p))?;
        let mut f = std::fs::File::open(&p).map_err(|e| io_error(&e, &p))?;
        let mut head = vec![0u8; SNIFF];
        let n = read_full(&mut f, &mut head).map_err(|e| io_error(&e, &p))?;
        head.truncate(n);
        let header = file_header(&start, None, sniff_binary(&head), &p);
        if tx.blocking_send(Ok(line(&header))).is_err() {
            return Ok(());
        }
        f.seek(std::io::SeekFrom::Start(offset))
            .map_err(|e| io_error(&e, &p))?;
        let mut left = start.size - offset;
        while left > 0 {
            let mut buf = vec![0u8; CHUNK.min(left as usize)];
            let n = read_full(&mut f, &mut buf).map_err(|e| io_error(&e, &p))?;
            if n == 0 {
                break;
            }
            buf.truncate(n);
            left -= n as u64;
            if tx.blocking_send(Ok(buf)).is_err() {
                return Ok(());
            }
        }
        if left > 0 || Stat::of(&p).ok() != Some(start) {
            return Err(conflict("file changed while downloading", None));
        }
        Ok(())
    });
    let mut sent = 0u64;
    loop {
        tokio::select! {
            chunk = rx.recv() => match chunk {
                Some(Ok(c)) => {
                    if io.send(&c).await.is_err() {
                        return;
                    }
                    sent += c.len() as u64;
                }
                Some(Err(e)) => return fail(&mut io, &what, &e),
                None => break,
            },
            () = io.closed() => return,
        }
    }
    match reader.await.expect("reader") {
        Ok(()) => {
            io.finish();
            log!("fs: {what}: {sent} bytes");
        }
        Err(e) => fail(&mut io, &what, &e),
    }
}

fn read_full(f: &mut impl Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// A `Write` handing chunks to an async receiver.
struct ChannelWriter {
    tx: mpsc::Sender<Result<Vec<u8>, RpcError>>,
    buf: Vec<u8>,
}

impl Write for ChannelWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= CHUNK {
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
            .map_err(|_| std::io::Error::other("the stream ended"))
    }
}

/// Regular files and their total size under `dir` (links not followed).
fn prewalk(dir: &Path) -> (u64, u64) {
    let (mut files, mut bytes) = (0, 0);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let Ok(m) = std::fs::symlink_metadata(e.path()) else {
                continue;
            };
            if m.is_dir() {
                stack.push(e.path());
            } else if m.is_file() {
                files += 1;
                bytes += m.len();
            }
        }
    }
    (files, bytes)
}

/// Writes `dir`'s contents to `b` (folders, files, links as links).
fn tar_dir(b: &mut tar::Builder<ChannelWriter>, root: &Path, dir: &Path) -> Result<(), RpcError> {
    let cannot = |p: &Path| {
        RpcError::new(
            code::FS_PERMISSION_DENIED,
            format!("cannot read {}", p.display()),
        )
    };
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(|_| cannot(dir))?
        .collect::<Result<_, _>>()
        .map_err(|_| cannot(dir))?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let path = e.path();
        let rel = path.strip_prefix(root).expect("under root");
        let m = std::fs::symlink_metadata(&path).map_err(|_| cannot(&path))?;
        let ft = m.file_type();
        if ft.is_dir() {
            b.append_dir(rel, &path).map_err(|_| cannot(&path))?;
            tar_dir(b, root, &path)?;
        } else if ft.is_file() || ft.is_symlink() {
            b.append_path_with_name(&path, rel)
                .map_err(|_| cannot(&path))?;
        }
        // Sockets, devices and pipes are skipped.
    }
    Ok(())
}

async fn read_archive(dir: PathBuf, mut io: StreamIo, what: String) {
    let (tx, mut rx) = mpsc::channel::<Result<Vec<u8>, RpcError>>(16);
    let d = dir.clone();
    let writer = tokio::task::spawn_blocking(move || -> Result<(), RpcError> {
        let (files, bytes) = prewalk(&d);
        if tx
            .blocking_send(Ok(line(&ReadHeader::Archive { files, bytes })))
            .is_err()
        {
            return Ok(());
        }
        let mut b = tar::Builder::new(ChannelWriter {
            tx: tx.clone(),
            buf: Vec::new(),
        });
        b.follow_symlinks(false);
        tar_dir(&mut b, &d, &d)?;
        let mut w = b
            .into_inner()
            .map_err(|e| RpcError::new(code::FS_IO_ERROR, e.to_string()))?;
        w.flush()
            .map_err(|e| RpcError::new(code::FS_IO_ERROR, e.to_string()))
    });
    let mut sent = 0u64;
    loop {
        tokio::select! {
            chunk = rx.recv() => match chunk {
                Some(Ok(c)) => {
                    if io.send(&c).await.is_err() {
                        return;
                    }
                    sent += c.len() as u64;
                }
                Some(Err(e)) => return fail(&mut io, &what, &e),
                None => break,
            },
            () = io.closed() => return,
        }
    }
    match writer.await.expect("archive writer") {
        Ok(()) => {
            io.finish();
            log!("fs: {what} (archive): {sent} bytes");
        }
        Err(e) => fail(&mut io, &what, &e),
    }
}

// --------------------------------------------------------------- fs.write

/// Removes an archive's temporary folder unless it was renamed into place.
struct TempDir(Option<PathBuf>);

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Some(p) = self.0.take() {
            let _ = std::fs::remove_dir_all(p);
        }
    }
}

/// Releases a running `upload_id`.
struct Active(Arc<FsService>, Option<String>);

impl Drop for Active {
    fn drop(&mut self) {
        if let Some(id) = self.1.take() {
            self.0.active_uploads.lock().expect("uploads").remove(&id);
        }
    }
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn same_device(a: &Path, b: &Path) -> bool {
    matches!(
        (platform::identity(a, true), platform::identity(b, true)),
        (Ok((x, _)), Ok((y, _))) if x.dev == y.dev
    )
}

fn upload_error(e: UploadError, target: &Path) -> RpcError {
    match e {
        UploadError::Conflict(current) => {
            conflict("file changed on disk since it was read", current)
        }
        UploadError::Exists(p) => {
            RpcError::new(code::FS_EXISTS, UploadError::Exists(p.clone()).to_string())
                .with_data(json!({"path": display(&p)}))
        }
        UploadError::Checksum => RpcError::new(code::FS_IO_ERROR, "checksum mismatch"),
        e @ (UploadError::TooMuch | UploadError::Size { .. } | UploadError::NotKind(_)) => {
            invalid(e.to_string())
        }
        UploadError::Io(e) => io_error(&e, target),
    }
}

/// The `fs.write` handler.
pub async fn write(svc: Arc<FsService>, params: Value, io: StreamIo) {
    let p: WriteParams = match serde_json::from_value(params) {
        Ok(p) => p,
        Err(e) => return refuse(io, "write", &invalid(format!("bad fs.write params: {e}"))),
    };
    let target = match svc.resolve(&p.path) {
        Ok(t) => t,
        Err(e) => return refuse(io, "write", &e),
    };
    let what = format!("write {}", target.display());
    let name = match target.file_name().and_then(|n| n.to_str()) {
        Some(n) => n.to_owned(),
        None => {
            return refuse(
                io,
                &what,
                &RpcError::new(code::FS_INVALID_PATH, "the path has no file name"),
            );
        }
    };
    if let Err(e) = check_name(&name, Platform::HOST) {
        return refuse(io, &what, &RpcError::new(code::FS_INVALID_PATH, e));
    }
    if p.keep_both && p.if_match.is_some() {
        return refuse(io, &what, &invalid("keep_both needs if_match null"));
    }
    let parent = target.parent().unwrap_or(Path::new("/")).to_path_buf();
    match std::fs::metadata(&parent) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => {
            return refuse(
                io,
                &what,
                &wrong_kind(format!("{} is not a folder", parent.display())),
            );
        }
        Err(e) => return refuse(io, &what, &io_error(&e, &parent)),
    }
    if p.archive {
        if p.size.is_some() || p.sha256.is_some() || p.upload_id.is_some() || p.if_match.is_some() {
            return refuse(
                io,
                &what,
                &invalid("archives take path, bytes and keep_both only"),
            );
        }
        return write_archive(svc, target, parent, p, io, what).await;
    }
    let (Some(size), Some(sha)) = (p.size, p.sha256.as_deref().and_then(parse_sha256)) else {
        return refuse(
            io,
            &what,
            &invalid("size and sha256 (64 lowercase hex digits) are required"),
        );
    };
    if p.upload_id.as_deref().is_some_and(|id| !is_hex(id, 32)) {
        return refuse(io, &what, &invalid("upload_id is 32 lowercase hex digits"));
    }
    let existing = std::fs::metadata(&target).ok();
    if existing.as_ref().is_some_and(|m| m.is_dir()) {
        return refuse(
            io,
            &what,
            &wrong_kind(format!("{} is a folder", target.display())),
        );
    }
    let commit = match (p.if_match.as_deref(), p.keep_both) {
        (Some("*"), _) => Commit::Replace(None),
        (Some(tag), _) => {
            let (t, tag2) = (target.clone(), tag.to_owned());
            let checked = tokio::task::spawn_blocking(move || {
                etag::matches(&tag2, &t).map(|ok| {
                    (
                        ok,
                        (!ok).then(|| etag::current(&t).ok().flatten()).flatten(),
                    )
                })
            })
            .await
            .expect("tag check");
            match checked {
                Ok((true, _)) => Commit::Replace(Some(tag.to_owned())),
                Ok((false, current)) => {
                    return refuse(
                        io,
                        &what,
                        &conflict("file changed on disk since it was read", current),
                    );
                }
                Err(e) => return refuse(io, &what, &io_error(&e, &target)),
            }
        }
        (None, true) => Commit::KeepBoth,
        (None, false) => {
            if std::fs::symlink_metadata(&target).is_ok() {
                return refuse(
                    io,
                    &what,
                    &upload_error(UploadError::Exists(target.clone()), &target),
                );
            }
            Commit::Create
        }
    };
    // Where the bytes go: a resumable part in the upload folder when it is
    // on the target's device, else a temporary beside the target.
    let resumable_part = p.upload_id.as_ref().and_then(|id| {
        let dir = svc.upload_dir().ok()?;
        same_device(&dir, &parent).then(|| dir.join(format!("{id}.part")))
    });
    let temp = resumable_part
        .clone()
        .unwrap_or_else(|| parent.join(format!(".{name}.{}.divider-tmp", random16())));
    let part_len = resumable_part
        .as_ref()
        .and_then(|t| std::fs::metadata(t).ok())
        .map(|m| m.len())
        .filter(|&l| l <= size)
        .unwrap_or(0);
    let temp_dir = temp.parent().unwrap_or(&parent).to_path_buf();
    if let Err(e) = svc.check_space(&temp_dir, size.saturating_sub(part_len)) {
        return refuse(io, &what, &e);
    }
    let active = match &p.upload_id {
        Some(id) => {
            if !svc
                .active_uploads
                .lock()
                .expect("uploads")
                .insert(id.clone())
            {
                return refuse(
                    io,
                    &what,
                    &RpcError::new(code::FS_BUSY, "the same upload is already running"),
                );
            }
            Active(svc.clone(), Some(id.clone()))
        }
        None => Active(svc.clone(), None),
    };
    let resumable = resumable_part.is_some();
    let mut upload = match Upload::open(temp, size, sha, resumable) {
        Ok(u) => u,
        Err(e) => return refuse(io, &what, &io_error(&e, &temp_dir)),
    };
    // A disconnect (the task is dropped) keeps a resumable part.
    if resumable {
        upload.keep_part();
    }
    receive_file(io, upload, target, commit, p.mode, what, active).await;
}

async fn receive_file(
    mut io: StreamIo,
    upload: Upload,
    target: PathBuf,
    commit: Commit,
    mode: Option<u32>,
    what: String,
    active: Active,
) {
    let offset = upload.offset();
    if io.send(&line(&WriteStart { offset })).await.is_err() {
        return;
    }
    // Disk writes and hashing run on a blocking thread, overlapped with
    // receiving and off the runtime the terminals share. Dropped with this
    // task (a disconnect), the thread writes what it was handed, then drops
    // the upload before its `upload_id` is free again (a resume can follow).
    let (tx, mut rx) = mpsc::channel::<Vec<u8>>(16);
    let writer = tokio::task::spawn_blocking(move || {
        let mut upload = upload;
        let mut written = Ok(());
        while let Some(chunk) = rx.blocking_recv() {
            written = upload.write(&chunk);
            if written.is_err() {
                break;
            }
        }
        (upload, written, active)
    });
    while let Some(chunk) = io.recv().await {
        if tx.send(chunk).await.is_err() {
            break;
        }
    }
    drop(tx);
    let (mut upload, written, _active) = writer.await.expect("writer");
    if let Err(e) = written {
        upload.discard();
        return fail(&mut io, &what, &upload_error(e, &target));
    }
    if io.is_aborted() {
        // The client's CANCEL: nothing is kept.
        upload.discard();
        log!("fs: {what} cancelled");
        return;
    }
    let t = target.clone();
    let (upload, landed) = tokio::task::spawn_blocking(move || {
        let r = upload.commit_to(&t, &commit, mode);
        (upload, r)
    })
    .await
    .expect("commit");
    let mut upload = upload;
    let final_path = match landed {
        Ok(p) => p,
        Err(e) => {
            // A conflict at commit time keeps a resumable part so the owner
            // can still choose "replace"; anything else drops it.
            if !matches!(e, UploadError::Conflict(_) | UploadError::Exists(_)) {
                upload.discard();
            }
            return fail(&mut io, &what, &upload_error(e, &target));
        }
    };
    let size = upload.offset();
    let sha = upload.digest();
    drop(upload);
    let result = tokio::task::spawn_blocking(move || -> std::io::Result<WriteResult> {
        let mut entry = super::list::entry(&final_path)?;
        entry.ignored = super::list::Ignorer::default().ignored(&final_path);
        let stat = Stat::of(&final_path)?;
        let sha16 = (stat.size <= HASH_MAX).then(|| etag::sha16(&sha));
        Ok(WriteResult {
            entry,
            etag: Some(etag::make(&stat, sha16.as_deref(), SystemTime::now())),
            skipped_links: 0,
        })
    })
    .await
    .expect("result");
    match result {
        Ok(r) => {
            if io.send(&line(&r)).await.is_ok() {
                io.finish();
            }
            log!("fs: {what}: {size} bytes from {offset}");
        }
        Err(e) => fail(&mut io, &what, &io_error(&e, &target)),
    }
}

/// Bytes from the stream for the extracting thread.
struct ChannelReader {
    rx: mpsc::Receiver<Vec<u8>>,
    buf: Vec<u8>,
    pos: usize,
    /// The last 512 bytes consumed (end-of-archive check).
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

/// An archive entry's path as validated components (contracts/streams.md):
/// non-empty, relative, no `.`/`..`, every name valid on `platform`.
pub fn entry_components(raw: &[u8], platform: Platform) -> Result<Vec<String>, String> {
    let s = std::str::from_utf8(raw).map_err(|_| "an entry name is not UTF-8".to_owned())?;
    if s.starts_with('/') || s.is_empty() {
        return Err(format!("archive entry {s:?} is not a relative path"));
    }
    let parts: Vec<String> = s
        .split('/')
        .filter(|c| !c.is_empty())
        .map(str::to_owned)
        .collect();
    if parts.is_empty() {
        return Err(format!("archive entry {s:?} is empty"));
    }
    for c in &parts {
        check_name(c, platform).map_err(|e| format!("archive entry {s:?}: {e}"))?;
    }
    Ok(parts)
}

/// What the extraction did.
struct Extracted {
    skipped_links: u32,
}

/// Extracts a tar stream into `into` (regular files and folders only).
fn extract(reader: &mut ChannelReader, into: &Path) -> Result<Extracted, RpcError> {
    let umask = platform::umask();
    let incomplete = || RpcError::new(code::FS_IO_ERROR, "archive incomplete");
    let mut skipped = 0u32;
    {
        let mut archive = tar::Archive::new(&mut *reader);
        let entries = archive.entries().map_err(|_| incomplete())?;
        for entry in entries {
            let mut entry = entry.map_err(|_| incomplete())?;
            let kind = entry.header().entry_type();
            let parts = entry_components(&entry.path_bytes(), Platform::HOST)
                .map_err(|e| RpcError::new(code::FS_INVALID_PATH, e))?;
            let dest = parts.iter().fold(into.to_path_buf(), |p, c| p.join(c));
            match kind {
                tar::EntryType::Directory => {
                    std::fs::create_dir_all(&dest).map_err(|e| io_error(&e, &dest))?;
                }
                tar::EntryType::Regular | tar::EntryType::Continuous => {
                    if let Some(parent) = dest.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| io_error(&e, parent))?;
                    }
                    let mut o = std::fs::OpenOptions::new();
                    o.write(true).create_new(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        let mode = entry.header().mode().unwrap_or(0o644);
                        o.mode(mode & 0o777 & !umask);
                    }
                    let mut f = o.open(&dest).map_err(|e| io_error(&e, &dest))?;
                    std::io::copy(&mut entry, &mut f).map_err(|e| match e.kind() {
                        std::io::ErrorKind::UnexpectedEof => incomplete(),
                        _ => io_error(&e, &dest),
                    })?;
                    if entry.size() > 0
                        && f.metadata().map(|m| m.len()).unwrap_or(0) != entry.size()
                    {
                        return Err(incomplete());
                    }
                }
                _ => skipped += 1,
            }
        }
    }
    if !reader.consumed.is_multiple_of(512)
        || reader.tail.len() < 512
        || reader.tail.iter().any(|b| *b != 0)
    {
        return Err(incomplete());
    }
    // Whatever follows the end marker (the second zero block, padding).
    let mut sink = [0u8; 4096];
    while reader.read(&mut sink).map(|n| n > 0).unwrap_or(false) {}
    let _ = umask;
    Ok(Extracted {
        skipped_links: skipped,
    })
}

async fn write_archive(
    svc: Arc<FsService>,
    target: PathBuf,
    parent: PathBuf,
    p: WriteParams,
    mut io: StreamIo,
    what: String,
) {
    let name = target
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if std::fs::symlink_metadata(&target).is_ok() && !p.keep_both {
        return refuse(
            io,
            &what,
            &upload_error(UploadError::Exists(target.clone()), &target),
        );
    }
    let bytes = p.bytes.unwrap_or(0);
    let temp = match svc.upload_dir() {
        Ok(dir) if same_device(&dir, &parent) => dir.join(format!("{}.dir", random16())),
        _ => parent.join(format!(".{name}.{}.divider-tmp", random16())),
    };
    if let Err(e) = svc.check_space(temp.parent().unwrap_or(&parent), bytes) {
        return refuse(io, &what, &e);
    }
    if let Err(e) = std::fs::create_dir(&temp) {
        return refuse(io, &what, &io_error(&e, &temp));
    }
    let mut guard = TempDir(Some(temp.clone()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o700));
    }
    if io.send(&line(&WriteStart { offset: 0 })).await.is_err() {
        return;
    }
    let (tx, rx) = mpsc::channel::<Vec<u8>>(16);
    let into = temp.clone();
    let extractor = tokio::task::spawn_blocking(move || {
        let mut reader = ChannelReader {
            rx,
            buf: Vec::new(),
            pos: 0,
            tail: Vec::new(),
            consumed: 0,
        };
        let r = extract(&mut reader, &into);
        // Unblock the sender if extraction stopped early.
        reader.rx.close();
        r
    });
    let mut received = 0u64;
    let mut checked = 0u64;
    while let Some(chunk) = io.recv().await {
        received += chunk.len() as u64;
        if received - checked >= FREE_RESERVE {
            checked = received;
            if let Err(e) = svc.check_space(&temp, 0) {
                drop(tx);
                let _ = extractor.await;
                return fail(&mut io, &what, &e);
            }
        }
        if tx.send(chunk).await.is_err() {
            break; // the extractor stopped: its error follows
        }
    }
    let cancelled = io.is_aborted();
    drop(tx);
    let extracted = extractor.await.expect("extractor");
    if cancelled {
        log!("fs: {what} cancelled");
        return;
    }
    let extracted = match extracted {
        Ok(x) => x,
        Err(e) => return fail(&mut io, &what, &e),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = 0o777 & !platform::umask();
        let _ = std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(mode));
    }
    let mut landed = None;
    for n in 0..=if p.keep_both { 999 } else { 0 } {
        let candidate = if n == 0 {
            target.clone()
        } else {
            parent.join(numbered(&name, n, true))
        };
        match platform::rename_noreplace(&temp, &candidate) {
            Ok(()) => {
                landed = Some(candidate);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return fail(&mut io, &what, &io_error(&e, &candidate)),
        }
    }
    let Some(final_path) = landed else {
        return fail(
            &mut io,
            &what,
            &upload_error(UploadError::Exists(target.clone()), &target),
        );
    };
    guard.0 = None;
    let _ = platform::sync_dir(&parent);
    match super::list::entry(&final_path) {
        Ok(mut entry) => {
            entry.ignored = super::list::Ignorer::default().ignored(&final_path);
            debug_assert_eq!(entry.kind, EntryKind::Dir);
            let r = WriteResult {
                entry,
                etag: None,
                skipped_links: extracted.skipped_links,
            };
            if io.send(&line(&r)).await.is_ok() {
                io.finish();
            }
            log!("fs: {what} (archive): {received} bytes");
        }
        Err(e) => fail(&mut io, &what, &io_error(&e, &final_path)),
    }
}

// ----------------------------------------------------------------- sweeps

/// Removes upload parts (`*.part`) and archive temporaries (`*.dir`) in
/// `dir` last modified more than 24 h before `now`; how many.
pub fn sweep(dir: &Path, now: SystemTime) -> usize {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for e in rd.flatten() {
        let path = e.path();
        let name = e.file_name();
        let name = name.to_string_lossy();
        let Ok(m) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let old = m
            .modified()
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > PART_MAX_AGE);
        if !old {
            continue;
        }
        let gone = if name.ends_with(".part") && m.is_file() {
            std::fs::remove_file(&path).is_ok()
        } else if name.ends_with(".dir") && m.is_dir() {
            std::fs::remove_dir_all(&path).is_ok()
        } else {
            false
        };
        removed += usize::from(gone);
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_entry_rules() {
        use Platform::{Unix, Windows};
        assert_eq!(
            entry_components(b"a/b/c.txt", Unix).unwrap(),
            ["a", "b", "c.txt"]
        );
        assert_eq!(entry_components(b"a//b/", Unix).unwrap(), ["a", "b"]);
        for bad in [&b"../x"[..], b"/abs", b"a/../b", b"./a", b"", b"a/\xff"] {
            assert!(entry_components(bad, Unix).is_err(), "{bad:?}");
        }
        assert!(entry_components(b"C:\\x", Windows).is_err());
        assert!(entry_components(b"aux.txt", Windows).is_err());
        assert!(
            entry_components(b"C:\\x", Unix).is_ok(),
            "a plain name on Unix"
        );
    }

    #[test]
    fn sweep_removes_old_parts_only() {
        let d = crate::fs::test_dir("sweep");
        let now = SystemTime::now();
        let old = now - PART_MAX_AGE - Duration::from_secs(60);
        for (name, t) in [("a.part", old), ("b.part", now), ("keep.txt", old)] {
            std::fs::write(d.join(name), "x").unwrap();
            std::fs::File::options()
                .write(true)
                .open(d.join(name))
                .unwrap()
                .set_modified(t)
                .unwrap();
        }
        std::fs::create_dir(d.join("x.dir")).unwrap();
        std::fs::write(d.join("x.dir/f"), "").unwrap();
        // Folder mtimes: set through a file handle is not portable; sweep
        // with a later "now" instead.
        assert_eq!(sweep(&d, now), 1);
        assert!(!d.join("a.part").exists() && d.join("b.part").exists());
        assert_eq!(sweep(&d, now + PART_MAX_AGE + Duration::from_secs(120)), 2);
        assert!(d.join("keep.txt").exists() && !d.join("x.dir").exists());
    }
}
