//! Receive, verify, rename (spec 012 contracts/storage.md; spec 015 extends
//! it): an upload is written to a private temporary file, checked for its
//! declared size, SHA-256 and image kind, and only then renamed to its
//! final name. A dropped, failed or cancelled upload leaves no file.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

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
    Size { got: u64, want: u64 },
    Checksum,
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
            UploadError::Io(e) => write!(f, "{e}"),
        }
    }
}

/// One upload in progress.
pub struct Upload {
    temp: PathBuf,
    file: File,
    want: u64,
    got: u64,
    hasher: Sha256,
    sha: [u8; 32],
    kind: Option<ImageKind>,
    head: Vec<u8>,
    committed: bool,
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
                Ok(file) => {
                    return Ok(Upload {
                        temp,
                        file,
                        want: size,
                        got: 0,
                        hasher: Sha256::new(),
                        sha,
                        kind,
                        head: Vec::new(),
                        committed: false,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }

    pub fn temp_path(&self) -> &Path {
        &self.temp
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
        Ok(())
    }

    /// Checks size, checksum and kind, then renames to `dest` (replacing a
    /// file of the same name: same content in the same second).
    pub fn commit(mut self, dest: &Path) -> Result<(), UploadError> {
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
        let digest: [u8; 32] = std::mem::take(&mut self.hasher).finalize().into();
        if digest != self.sha {
            return Err(UploadError::Checksum);
        }
        self.file.sync_data().map_err(UploadError::Io)?;
        std::fs::rename(&self.temp, dest).map_err(UploadError::Io)?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for Upload {
    fn drop(&mut self) {
        if !self.committed {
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

    #[test]
    fn sha256_hex_parsing() {
        let h = hex(&sha(b"x"));
        assert_eq!(parse_sha256(&h), Some(sha(b"x")));
        assert_eq!(parse_sha256(&h.to_uppercase()), None);
        assert_eq!(parse_sha256(&h[1..]), None);
        assert_eq!(parse_sha256(&format!("{}g", &h[1..])), None);
    }
}
