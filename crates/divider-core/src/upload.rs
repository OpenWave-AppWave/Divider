//! Receive, verify, rename (spec 012 contracts/storage.md; spec 015 extends
//! it): an upload is written to a private temporary file, checked for its
//! declared size, SHA-256 and image kind, and only then renamed to its
//! final name. A dropped, failed or cancelled upload leaves no file.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

/// Written bytes handed to the disk at a time (see [`start_writeback`]).
const WRITEBACK_STEP: u64 = 8 << 20;

/// Starts writing `file`'s bytes `[from, to)` to disk without waiting, so
/// the fsync at the end waits for the tail only: Linux otherwise keeps a
/// large upload in dirty pages until that fsync. Other systems write dirty
/// pages back on their own within about a second.
#[cfg(target_os = "linux")]
fn start_writeback(file: &File, from: u64, to: u64) {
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
fn start_writeback(_: &File, _: u64, _: u64) {}

/// Image kinds a paste may declare (their magic bytes are checked).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageKind {
    Png,
    Jpeg,
    Webp,
    Gif,
}

impl ImageKind {
    pub fn from_mime(mime: &str) -> Option<ImageKind> {
        match mime {
            "image/png" => Some(ImageKind::Png),
            "image/jpeg" => Some(ImageKind::Jpeg),
            "image/webp" => Some(ImageKind::Webp),
            "image/gif" => Some(ImageKind::Gif),
            _ => None,
        }
    }

    /// The kind whose magic bytes start `head`, if any.
    pub fn sniff(head: &[u8]) -> Option<ImageKind> {
        [
            ImageKind::Png,
            ImageKind::Jpeg,
            ImageKind::Webp,
            ImageKind::Gif,
        ]
        .into_iter()
        .find(|k| k.matches(head))
    }

    pub fn matches(self, head: &[u8]) -> bool {
        match self {
            ImageKind::Png => head.starts_with(b"\x89PNG\r\n\x1a\n"),
            ImageKind::Jpeg => head.starts_with(b"\xff\xd8\xff"),
            ImageKind::Gif => head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a"),
            ImageKind::Webp => head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP",
        }
    }

    /// The file name extension, with its dot.
    pub fn ext(self) -> &'static str {
        match self {
            ImageKind::Png => ".png",
            ImageKind::Jpeg => ".jpg",
            ImageKind::Webp => ".webp",
            ImageKind::Gif => ".gif",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ImageKind::Png => "PNG",
            ImageKind::Jpeg => "JPEG",
            ImageKind::Webp => "WebP",
            ImageKind::Gif => "GIF",
        }
    }
}

/// Bytes of an image looked at for its magic.
const MAGIC_LEN: usize = 12;

/// Why an upload failed; `Display` is the message the client sees.
#[derive(Debug)]
pub enum UploadError {
    TooMuch,
    NotKind(ImageKind),
    Size {
        got: u64,
        want: u64,
    },
    Checksum,
    /// The commit condition failed: the target's current tag (`None` when
    /// it no longer exists).
    Conflict(Option<String>),
    /// The destination exists (create only).
    Exists(PathBuf),
    Io(std::io::Error),
}

impl std::fmt::Display for UploadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UploadError::TooMuch => f.write_str("more data than declared"),
            UploadError::NotKind(k) => write!(f, "not a {} image", k.name()),
            UploadError::Size { got, want } => {
                write!(f, "size mismatch ({got} of {want} bytes)")
            }
            UploadError::Checksum => f.write_str("checksum mismatch"),
            UploadError::Conflict(_) => f.write_str("file changed on disk since it was read"),
            UploadError::Exists(p) => write!(
                f,
                "{} already exists in {}",
                p.file_name().unwrap_or_default().to_string_lossy(),
                p.parent().unwrap_or(p).display()
            ),
            UploadError::Io(e) => write!(f, "{e}"),
        }
    }
}

/// How a verified upload lands on its target (spec 015 research R5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Commit {
    /// Replace the version with this tag (`None` = `"*"`: whatever exists,
    /// or create).
    Replace(Option<String>),
    /// Create only.
    Create,
    /// Create, or the first free `name (n).ext`.
    KeepBoth,
}

/// One upload in progress.
pub struct Upload {
    temp: PathBuf,
    file: File,
    want: u64,
    got: u64,
    /// Bytes whose writeback was started.
    flushed: u64,
    hasher: Sha256,
    sha: [u8; 32],
    kind: Option<ImageKind>,
    head: Vec<u8>,
    committed: bool,
    /// Kept when dropped (a resumable part after a disconnect or a
    /// commit-time conflict).
    keep: bool,
}

/// `O_CREAT|O_EXCL|O_NOFOLLOW`, mode 0600.
fn create_private(path: &Path) -> std::io::Result<File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    o.open(path)
}

impl Upload {
    fn with(
        temp: PathBuf,
        file: File,
        size: u64,
        sha: [u8; 32],
        kind: Option<ImageKind>,
    ) -> Upload {
        Upload {
            temp,
            file,
            want: size,
            got: 0,
            flushed: 0,
            hasher: Sha256::new(),
            sha,
            kind,
            head: Vec::new(),
            committed: false,
            keep: false,
        }
    }

    /// Creates `<temp_dir>/<prefix>-<n>.part` (`n` from `counter`, the next
    /// one when a file of that name exists).
    pub fn begin(
        temp_dir: &Path,
        prefix: &str,
        counter: &AtomicU64,
        size: u64,
        sha: [u8; 32],
        kind: Option<ImageKind>,
    ) -> std::io::Result<Upload> {
        loop {
            let n = counter.fetch_add(1, Ordering::Relaxed);
            let temp = temp_dir.join(format!("{prefix}-{n}.part"));
            match create_private(&temp) {
                Ok(file) => return Ok(Upload::with(temp, file, size, sha, kind)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }

    /// An upload into exactly `temp`. With `resume`, an existing part no
    /// longer than `size` is continued: its bytes are re-hashed and
    /// `offset()` tells the client where to go on; a longer one is
    /// discarded.
    pub fn open(temp: PathBuf, size: u64, sha: [u8; 32], resume: bool) -> std::io::Result<Upload> {
        if resume
            && let Ok(m) = std::fs::symlink_metadata(&temp)
            && m.is_file()
            && m.len() <= size
        {
            let mut hasher = Sha256::new();
            let mut f = File::open(&temp)?;
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                let n = f.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
            }
            let file = std::fs::OpenOptions::new().append(true).open(&temp)?;
            let mut u = Upload::with(temp, file, size, sha, None);
            u.hasher = hasher;
            u.got = m.len();
            u.flushed = m.len();
            return Ok(u);
        }
        match std::fs::remove_file(&temp) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let file = create_private(&temp)?;
        Ok(Upload::with(temp, file, size, sha, None))
    }

    pub fn temp_path(&self) -> &Path {
        &self.temp
    }

    /// Bytes already received (from a resumed part, then written).
    pub fn offset(&self) -> u64 {
        self.got
    }

    /// Keeps the temporary file when dropped (resumable parts).
    pub fn keep_part(&mut self) {
        self.keep = true;
    }

    /// Removes the temporary file when dropped (cancel, bad data).
    pub fn discard(&mut self) {
        self.keep = false;
    }

    /// SHA-256 of the bytes so far.
    pub fn digest(&self) -> [u8; 32] {
        self.hasher.clone().finalize().into()
    }

    pub fn write(&mut self, chunk: &[u8]) -> Result<(), UploadError> {
        if self.got + chunk.len() as u64 > self.want {
            return Err(UploadError::TooMuch);
        }
        if let Some(kind) = self.kind
            && self.head.len() < MAGIC_LEN
        {
            let take = (MAGIC_LEN - self.head.len()).min(chunk.len());
            self.head.extend_from_slice(&chunk[..take]);
            if self.head.len() >= MAGIC_LEN && !kind.matches(&self.head) {
                return Err(UploadError::NotKind(kind));
            }
        }
        self.file.write_all(chunk).map_err(UploadError::Io)?;
        self.hasher.update(chunk);
        self.got += chunk.len() as u64;
        if self.got - self.flushed >= WRITEBACK_STEP {
            start_writeback(&self.file, self.flushed, self.got);
            self.flushed = self.got;
        }
        Ok(())
    }

    /// Checks size, checksum and kind, and flushes the data to disk.
    fn verify(&mut self) -> Result<(), UploadError> {
        if self.got != self.want {
            return Err(UploadError::Size {
                got: self.got,
                want: self.want,
            });
        }
        if let Some(kind) = self.kind
            && !kind.matches(&self.head)
        {
            return Err(UploadError::NotKind(kind));
        }
        let digest: [u8; 32] = self.hasher.clone().finalize().into();
        if digest != self.sha {
            return Err(UploadError::Checksum);
        }
        self.file.sync_data().map_err(UploadError::Io)
    }

    /// Checks size, checksum and kind, then renames to `dest` (replacing a
    /// file of the same name: same content in the same second).
    pub fn commit(mut self, dest: &Path) -> Result<(), UploadError> {
        self.verify()?;
        std::fs::rename(&self.temp, dest).map_err(UploadError::Io)?;
        self.committed = true;
        Ok(())
    }

    /// Verifies, then lands on `target` as `how` says (spec 015 research
    /// R5): a link is followed to its final target (the link stays);
    /// replacing keeps the target's mode and rewrites a hard-linked target
    /// in place; a new file gets `new_mode` (Unix bits, masked by the
    /// umask; default `0o666`). The condition is checked here, right before
    /// the rename. Returns the final path. On failure the upload stays
    /// usable for `keep_part`.
    pub fn commit_to(
        &mut self,
        target: &Path,
        how: &Commit,
        new_mode: Option<u32>,
    ) -> Result<PathBuf, UploadError> {
        use crate::fs::{etag, platform};
        self.verify()?;
        let link = std::fs::symlink_metadata(target)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        let target = if link {
            std::fs::canonicalize(target).unwrap_or_else(|_| target.to_path_buf())
        } else {
            target.to_path_buf()
        };
        let io = UploadError::Io;
        let current = std::fs::metadata(&target).ok();
        let final_path = match how {
            Commit::Replace(tag) => {
                if let Some(tag) = tag
                    && !etag::matches(tag, &target).map_err(io)?
                {
                    return Err(UploadError::Conflict(etag::current(&target).ok().flatten()));
                }
                match &current {
                    Some(m) if m.is_dir() => {
                        return Err(UploadError::Io(std::io::Error::new(
                            std::io::ErrorKind::IsADirectory,
                            "the target is a folder",
                        )));
                    }
                    Some(m) => {
                        if let Some(mode) = platform::mode_of(m) {
                            set_mode(&self.temp, mode)?;
                        }
                        let (_, links) = platform::identity(&target, true).map_err(io)?;
                        if links > 1 {
                            self.rewrite_in_place(&target)?;
                        } else {
                            platform::replace(&self.temp, &target).map_err(io)?;
                        }
                    }
                    None => {
                        set_new_mode(&self.temp, new_mode)?;
                        platform::replace(&self.temp, &target).map_err(io)?;
                    }
                }
                target
            }
            Commit::Create => {
                set_new_mode(&self.temp, new_mode)?;
                match platform::rename_noreplace(&self.temp, &target) {
                    Ok(()) => target,
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                        return Err(UploadError::Exists(target));
                    }
                    Err(e) => return Err(UploadError::Io(e)),
                }
            }
            Commit::KeepBoth => {
                set_new_mode(&self.temp, new_mode)?;
                let name = target.file_name().unwrap_or_default().to_string_lossy();
                let parent = target.parent().unwrap_or(Path::new("."));
                let mut landed = None;
                for n in 0..=999 {
                    let candidate = if n == 0 {
                        target.clone()
                    } else {
                        parent.join(numbered(&name, n, false))
                    };
                    match platform::rename_noreplace(&self.temp, &candidate) {
                        Ok(()) => {
                            landed = Some(candidate);
                            break;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(e) => return Err(UploadError::Io(e)),
                    }
                }
                landed.ok_or(UploadError::Exists(target))?
            }
        };
        self.committed = true;
        if let Some(dir) = final_path.parent() {
            let _ = platform::sync_dir(dir);
        }
        Ok(final_path)
    }

    /// A hard-linked target is rewritten in place (links survive; not
    /// atomic, documented).
    fn rewrite_in_place(&mut self, target: &Path) -> Result<(), UploadError> {
        let io = UploadError::Io;
        let mut src = File::open(&self.temp).map_err(io)?;
        let mut dst = std::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(target)
            .map_err(io)?;
        std::io::copy(&mut src, &mut dst).map_err(io)?;
        dst.sync_all().map_err(io)?;
        let _ = std::fs::remove_file(&self.temp);
        Ok(())
    }
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) -> Result<(), UploadError> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).map_err(UploadError::Io)
}

#[cfg(windows)]
fn set_mode(_: &Path, _: u32) -> Result<(), UploadError> {
    Ok(())
}

/// A new file's mode: `mode & 0o777` (default `0o666`) without the umask.
fn set_new_mode(path: &Path, mode: Option<u32>) -> Result<(), UploadError> {
    let mode = mode.unwrap_or(0o666) & 0o777 & !crate::fs::platform::umask();
    set_mode(path, mode)
}

/// `name` numbered for "keep both": `a (1).txt` (before the last
/// extension), folders and names without an extension `x (1)`.
pub fn numbered(name: &str, n: u32, dir: bool) -> String {
    match name.rfind('.') {
        Some(dot) if !dir && dot > 0 => format!("{} ({n}){}", &name[..dot], &name[dot..]),
        _ => format!("{name} ({n})"),
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if !self.committed && !self.keep {
            let _ = std::fs::remove_file(&self.temp);
        }
    }
}

/// `sha256` as 64 lowercase hex digits → bytes.
pub fn parse_sha256(hex: &str) -> Option<[u8; 32]> {
    if hex.len() != 64 || !hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR rest of the image";

    fn sha(data: &[u8]) -> [u8; 32] {
        Sha256::digest(data).into()
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("divider-upload-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn files(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn begin(d: &Path, data: &[u8], kind: Option<ImageKind>) -> Upload {
        Upload::begin(
            d,
            "lin",
            &AtomicU64::new(1),
            data.len() as u64,
            sha(data),
            kind,
        )
        .unwrap()
    }

    #[test]
    fn happy_path_commits_by_rename() {
        let d = dir("ok");
        let mut u = begin(&d, PNG, Some(ImageKind::Png));
        assert_eq!(files(&d), ["lin-1.part"]);
        for c in PNG.chunks(5) {
            u.write(c).unwrap();
        }
        u.commit(&d.join("a.png")).unwrap();
        assert_eq!(files(&d), ["a.png"]);
        assert_eq!(std::fs::read(d.join("a.png")).unwrap(), PNG);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(d.join("a.png"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn short_long_and_bad_checksum_leave_nothing() {
        let d = dir("bad");
        let mut u = begin(&d, b"hello", None);
        u.write(b"hel").unwrap();
        let e = u.commit(&d.join("x")).unwrap_err();
        assert_eq!(e.to_string(), "size mismatch (3 of 5 bytes)");
        let mut u = begin(&d, b"hello", None);
        u.write(b"hell").unwrap();
        assert_eq!(
            u.write(b"oo").unwrap_err().to_string(),
            "more data than declared"
        );
        drop(u);
        let mut u = Upload::begin(&d, "lin", &AtomicU64::new(1), 5, sha(b"other"), None).unwrap();
        u.write(b"hello").unwrap();
        assert_eq!(
            u.commit(&d.join("x")).unwrap_err().to_string(),
            "checksum mismatch"
        );
        assert!(files(&d).is_empty());
    }

    #[test]
    fn bad_magic_per_kind() {
        let d = dir("magic");
        for (kind, msg) in [
            (ImageKind::Png, "not a PNG image"),
            (ImageKind::Jpeg, "not a JPEG image"),
            (ImageKind::Webp, "not a WebP image"),
            (ImageKind::Gif, "not a GIF image"),
        ] {
            let data = b"plain text, long enough";
            let mut u = begin(&d, data, Some(kind));
            assert_eq!(u.write(data).unwrap_err().to_string(), msg);
        }
        // Shorter than the magic window: checked at the end.
        let mut u = begin(&d, b"GIF8", Some(ImageKind::Gif));
        u.write(b"GIF8").unwrap();
        assert_eq!(
            u.commit(&d.join("x")).unwrap_err().to_string(),
            "not a GIF image"
        );
        // Every real header passes.
        let webp = b"RIFF\x10\0\0\0WEBPVP8 ";
        for (kind, head) in [
            (ImageKind::Png, PNG),
            (ImageKind::Jpeg, b"\xff\xd8\xff\xe0 JFIF data".as_slice()),
            (ImageKind::Webp, webp.as_slice()),
            (ImageKind::Gif, b"GIF89a header".as_slice()),
        ] {
            assert_eq!(ImageKind::sniff(head), Some(kind));
            let mut u = begin(&d, head, Some(kind));
            u.write(head).unwrap();
        }
        assert!(files(&d).is_empty());
    }

    #[test]
    fn dropped_midway_leaves_no_file_and_names_skip_existing() {
        let d = dir("drop");
        std::fs::write(d.join("lin-1.part"), b"someone else's").unwrap();
        let counter = AtomicU64::new(1);
        let mut u = Upload::begin(&d, "lin", &counter, 10, sha(b"0123456789"), None).unwrap();
        assert_eq!(u.temp_path(), d.join("lin-2.part"));
        u.write(b"01234").unwrap();
        drop(u);
        assert_eq!(files(&d), ["lin-1.part"]);
    }

    #[test]
    fn same_content_twice_is_one_file() {
        let d = dir("twice");
        for _ in 0..2 {
            let mut u = begin(&d, PNG, Some(ImageKind::Png));
            u.write(PNG).unwrap();
            u.commit(&d.join("t-sha.png")).unwrap();
        }
        assert_eq!(files(&d), ["t-sha.png"]);
    }

    fn upload(temp: PathBuf, data: &[u8]) -> Upload {
        let mut u = Upload::open(temp, data.len() as u64, sha(data), false).unwrap();
        u.write(data).unwrap();
        u
    }

    #[test]
    fn commit_modes() {
        let d = dir("modes");
        let t = d.join("a.txt");
        // Create, then create again → exists (temp kept by the caller's choice).
        upload(d.join("p1"), b"one")
            .commit_to(&t, &Commit::Create, None)
            .unwrap();
        let mut u = upload(d.join("p2"), b"two");
        let e = u.commit_to(&t, &Commit::Create, None).unwrap_err();
        assert!(matches!(e, UploadError::Exists(_)), "{e}");
        u.keep_part();
        drop(u);
        assert!(d.join("p2").exists());
        std::fs::remove_file(d.join("p2")).unwrap();
        // Replace by tag: the current one matches, an old one conflicts.
        let tag = crate::fs::etag::current(&t).unwrap().unwrap();
        upload(d.join("p3"), b"three")
            .commit_to(&t, &Commit::Replace(Some(tag.clone())), None)
            .unwrap();
        assert_eq!(std::fs::read(&t).unwrap(), b"three");
        let mut u = upload(d.join("p4"), b"four");
        match u.commit_to(&t, &Commit::Replace(Some(tag)), None) {
            Err(UploadError::Conflict(Some(now))) => {
                assert_eq!(Some(now), crate::fs::etag::current(&t).unwrap());
            }
            r => panic!("{r:?}"),
        }
        drop(u);
        // "*" replaces whatever exists, or creates.
        upload(d.join("p5"), b"five")
            .commit_to(&t, &Commit::Replace(None), None)
            .unwrap();
        upload(d.join("p6"), b"new")
            .commit_to(&d.join("fresh"), &Commit::Replace(None), None)
            .unwrap();
        // A tag for a file that is gone → conflict with no current tag.
        let gone = d.join("gone");
        std::fs::write(&gone, "x").unwrap();
        let tag = crate::fs::etag::current(&gone).unwrap().unwrap();
        std::fs::remove_file(&gone).unwrap();
        let mut u = upload(d.join("p7"), b"x");
        assert!(matches!(
            u.commit_to(&gone, &Commit::Replace(Some(tag)), None),
            Err(UploadError::Conflict(None))
        ));
        drop(u);
        assert_eq!(files(&d), ["a.txt", "fresh"]);
    }

    #[test]
    fn keep_both_names() {
        assert_eq!(numbered("a.txt", 1, false), "a (1).txt");
        assert_eq!(numbered("x.tar.gz", 2, false), "x.tar (2).gz");
        assert_eq!(numbered(".env", 1, false), ".env (1)");
        assert_eq!(numbered("x.d", 1, true), "x.d (1)");
        let d = dir("both");
        let t = d.join("a.txt");
        for _ in 0..3 {
            upload(d.join("p"), b"x")
                .commit_to(&t, &Commit::KeepBoth, None)
                .unwrap();
        }
        assert_eq!(files(&d), ["a (1).txt", "a (2).txt", "a.txt"]);
    }

    #[cfg(unix)]
    #[test]
    fn modes_links_and_hard_links() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let d = dir("links");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let t = d.join("run.sh");
        std::fs::write(&t, "old").unwrap();
        std::fs::set_permissions(&t, std::fs::Permissions::from_mode(0o750)).unwrap();
        upload(d.join("p"), b"new")
            .commit_to(&t, &Commit::Replace(None), None)
            .unwrap();
        assert_eq!(mode(&t), 0o750, "replacing keeps the mode");
        let umask = crate::fs::platform::umask();
        upload(d.join("p"), b"x")
            .commit_to(&d.join("exec"), &Commit::Create, Some(0o755))
            .unwrap();
        assert_eq!(mode(&d.join("exec")), 0o755 & !umask);
        // A link stays a link; its target gets the content.
        std::os::unix::fs::symlink(&t, d.join("link")).unwrap();
        upload(d.join("p"), b"via link")
            .commit_to(&d.join("link"), &Commit::Replace(None), None)
            .unwrap();
        assert!(
            std::fs::symlink_metadata(d.join("link"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read(&t).unwrap(), b"via link");
        // A hard link survives (same inode, both names see the content).
        std::fs::hard_link(&t, d.join("hard")).unwrap();
        let ino = std::fs::metadata(&t).unwrap().ino();
        upload(d.join("p"), b"in place")
            .commit_to(&t, &Commit::Replace(None), None)
            .unwrap();
        assert_eq!(std::fs::metadata(&t).unwrap().ino(), ino);
        assert_eq!(std::fs::read(d.join("hard")).unwrap(), b"in place");
        assert!(!d.join("p").exists());
    }

    #[test]
    fn resume_from_a_part() {
        let d = dir("resume");
        let data = b"0123456789";
        let part = d.join("id.part");
        let mut u = Upload::open(part.clone(), 10, sha(data), true).unwrap();
        u.write(&data[..4]).unwrap();
        u.keep_part(); // a disconnect
        drop(u);
        let mut u = Upload::open(part.clone(), 10, sha(data), true).unwrap();
        assert_eq!(u.offset(), 4);
        u.write(&data[4..]).unwrap();
        u.commit_to(&d.join("out"), &Commit::Create, None).unwrap();
        assert_eq!(std::fs::read(d.join("out")).unwrap(), data);
        // A part longer than the size is discarded.
        std::fs::write(&part, b"far too long for it").unwrap();
        let u = Upload::open(part.clone(), 5, sha(b"short"), true).unwrap();
        assert_eq!(u.offset(), 0);
        drop(u);
        assert!(!part.exists(), "dropped without keep: removed");
        // Without resume an existing part is replaced.
        std::fs::write(&part, b"01").unwrap();
        assert_eq!(
            Upload::open(part, 10, sha(data), false).unwrap().offset(),
            0
        );
    }

    #[test]
    fn sha256_hex_parsing() {
        let h = hex(&sha(b"x"));
        assert_eq!(parse_sha256(&h), Some(sha(b"x")));
        assert_eq!(parse_sha256(&h.to_uppercase()), None);
        assert_eq!(parse_sha256(&h[1..]), None);
        assert_eq!(parse_sha256(&format!("{}g", &h[1..])), None);
    }
}
