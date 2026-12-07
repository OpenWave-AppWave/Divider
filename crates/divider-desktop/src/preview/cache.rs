//! The preview cache on the PC (spec 022 research R10, FR-029): local
//! copies of host files for Play, "Open with system app" and the fallback
//! "Open in browser", in `%TEMP%\Divider\open\<16 hex>\<safe name>`, keyed by
//! host, path, size and modification time, marked as downloaded from the
//! internet on Windows, swept to 2 GiB (least recently used first) and
//! 7 days.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use divider_client::{Client, Conflict, Entry, Error, local_name_for};
use sha2::{Digest, Sha256};

use super::openable_externally;

/// Play and "Open with system app" copy at most this much.
pub const OPEN_MAX: u64 = 4 * 1024 * 1024 * 1024;
/// The cache keeps at most this much after a sweep (plus kept entries).
pub const CACHE_MAX: u64 = 2 * 1024 * 1024 * 1024;
/// Entries older than this are removed.
pub const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);

pub fn root() -> PathBuf {
    std::env::temp_dir().join("Divider").join("open")
}

/// 16 hex digits of SHA-256(host \0 path \0 size \0 mtime_ms).
pub fn key(host: &str, path: &str, size: u64, mtime_ms: u64) -> String {
    let mut h = Sha256::new();
    h.update(host.as_bytes());
    h.update([0]);
    h.update(path.as_bytes());
    h.update([0]);
    h.update(size.to_string().as_bytes());
    h.update([0]);
    h.update(mtime_ms.to_string().as_bytes());
    h.finalize()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The copy's local name: safe on this PC, extension kept.
pub fn safe_name(name: &str, windows: bool) -> String {
    local_name_for(name, windows).0
}

pub fn entry_path(root: &Path, key: &str, name: &str, windows: bool) -> PathBuf {
    root.join(key).join(safe_name(name, windows))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheEntry {
    pub dir: PathBuf,
    pub size: u64,
    pub used: SystemTime,
}

/// What a sweep removes: entries older than `max_age`, then the least
/// recently used until the rest fits `max_bytes`; `keep` never.
pub fn plan_sweep(
    entries: &[CacheEntry],
    now: SystemTime,
    max_bytes: u64,
    max_age: Duration,
    keep: &[PathBuf],
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut live: Vec<&CacheEntry> = Vec::new();
    for e in entries {
        if keep.contains(&e.dir) {
            continue;
        }
        let age = now.duration_since(e.used).unwrap_or_default();
        if age > max_age {
            out.push(e.dir.clone());
        } else {
            live.push(e);
        }
    }
    let kept: u64 = entries
        .iter()
        .filter(|e| keep.contains(&e.dir))
        .map(|e| e.size)
        .sum();
    let mut total: u64 = kept + live.iter().map(|e| e.size).sum::<u64>();
    live.sort_by_key(|e| e.used);
    for e in live {
        if total <= max_bytes {
            break;
        }
        total -= e.size;
        out.push(e.dir.clone());
    }
    out
}

fn dir_size(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|r| {
            r.flatten()
                .filter_map(|e| e.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}

/// The cache's entries (folders), with their size and last use.
pub fn scan(root: &Path) -> Vec<CacheEntry> {
    let Ok(rd) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    rd.flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| {
            let dir = e.path();
            let used = e
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            CacheEntry {
                size: dir_size(&dir),
                dir,
                used,
            }
        })
        .collect()
}

/// Sweeps `root` now; the bytes freed.
pub fn sweep_now(root: &Path, keep: &[PathBuf]) -> u64 {
    let entries = scan(root);
    let plan = plan_sweep(&entries, SystemTime::now(), CACHE_MAX, MAX_AGE, keep);
    let mut freed = 0;
    for dir in plan {
        let size = entries.iter().find(|e| e.dir == dir).map_or(0, |e| e.size);
        if std::fs::remove_dir_all(&dir).is_ok() {
            freed += size;
        }
    }
    freed
}

/// Marks a downloaded copy as coming from the internet (Windows: the
/// `Zone.Identifier` stream with ZoneId=3, which SmartScreen and Office's
/// protected view honour); nothing elsewhere.
pub fn mark_downloaded(path: &Path) -> io::Result<()> {
    if cfg!(windows) {
        let mut ads = path.as_os_str().to_owned();
        ads.push(":Zone.Identifier");
        std::fs::write(ads, "[ZoneTransfer]\r\nZoneId=3\r\n")
    } else {
        let _ = path;
        Ok(())
    }
}

/// Marks an entry as used now.
fn touch(dir: &Path) {
    let _ = std::fs::File::open(dir).and_then(|f| f.set_modified(SystemTime::now()));
}

#[derive(Debug)]
pub enum CacheError {
    /// Not a previewable type: never opened with the PC's handler.
    NotAllowed,
    TooLarge(u64),
    Download(Error),
    Io(io::Error),
}

impl std::fmt::Display for CacheError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CacheError::NotAllowed => write!(f, "this type of file is not opened on your PC"),
            CacheError::TooLarge(n) => write!(
                f,
                "{} is more than the 4 GB that can be copied to open it",
                crate::files::human_size(*n)
            ),
            CacheError::Download(e) => write!(f, "{e}"),
            CacheError::Io(e) => write!(f, "the preview cache cannot be written: {e}"),
        }
    }
}

/// Where the bytes come from (the host's client; a fake in tests).
pub trait Source: Sync {
    fn stat(&self, path: &str) -> impl Future<Output = Result<Option<Entry>, Error>> + Send;
    /// Downloads `entry` into `dir/name` (resumable, replacing).
    fn download(
        &self,
        entry: &Entry,
        dir: &Path,
        name: &str,
        progress: &mut (dyn FnMut(u64, u64) + Send),
    ) -> impl Future<Output = Result<(), Error>> + Send;
}

impl Source for Client {
    async fn stat(&self, path: &str) -> Result<Option<Entry>, Error> {
        Ok(self.fs_stat(&[path.to_owned()]).await?.pop().flatten())
    }

    async fn download(
        &self,
        entry: &Entry,
        dir: &Path,
        name: &str,
        progress: &mut (dyn FnMut(u64, u64) + Send),
    ) -> Result<(), Error> {
        let total = entry.size;
        self.download_to(entry, dir, name, Conflict::Replace, Vec::new(), |p| {
            progress(p.done, p.total.unwrap_or(total))
        })
        .await
        .map(|_| ())
    }
}

/// Removes an entry folder unless the copy completed (cancel, failure).
struct Partial {
    dir: PathBuf,
    done: bool,
}

impl Drop for Partial {
    fn drop(&mut self) {
        if !self.done {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

fn not_found(path: &str) -> CacheError {
    CacheError::Download(Error::Rpc(divider_client::RpcError::new(
        divider_client::code::FS_NOT_FOUND,
        format!("{path} does not exist"),
    )))
}

/// A local copy of the current version of `(host, path)`: a cache hit is
/// touched and returned at once; a miss downloads, re-keys a file that
/// changed meanwhile, marks the copy and sweeps (never the new entry).
/// Dropping the future removes a partial copy.
pub async fn ensure_local(
    src: &impl Source,
    root: &Path,
    host: &str,
    path: &str,
    mut progress: impl FnMut(u64, u64) + Send,
) -> Result<PathBuf, CacheError> {
    let name = crate::files::explorer::name_of(path).to_owned();
    if !openable_externally(&name) {
        return Err(CacheError::NotAllowed);
    }
    let entry = src
        .stat(path)
        .await
        .map_err(CacheError::Download)?
        .ok_or_else(|| not_found(path))?;
    if entry.size > OPEN_MAX {
        return Err(CacheError::TooLarge(entry.size));
    }
    let windows = cfg!(windows);
    let local_name = safe_name(&name, windows);
    let dir = root.join(key(host, path, entry.size, entry.mtime_ms));
    let file = dir.join(&local_name);
    if std::fs::metadata(&file).is_ok_and(|m| m.len() == entry.size) {
        touch(&dir);
        return Ok(file);
    }
    std::fs::create_dir_all(&dir).map_err(CacheError::Io)?;
    let mut partial = Partial {
        dir: dir.clone(),
        done: false,
    };
    src.download(&entry, &dir, &local_name, &mut progress)
        .await
        .map_err(CacheError::Download)?;
    let mut dir = dir;
    let mut file = file;
    // Changed while downloading: the copy is the new version.
    if let Ok(Some(now)) = src.stat(path).await
        && (now.size, now.mtime_ms) != (entry.size, entry.mtime_ms)
    {
        let moved = root.join(key(host, path, now.size, now.mtime_ms));
        let _ = std::fs::remove_dir_all(&moved);
        if std::fs::rename(&dir, &moved).is_ok() {
            partial.dir = moved.clone();
            file = moved.join(&local_name);
            dir = moved;
        }
    }
    partial.done = true;
    mark_downloaded(&file).map_err(CacheError::Io)?;
    sweep_now(root, std::slice::from_ref(&dir));
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const GIB: u64 = 1024 * 1024 * 1024;

    fn e(name: &str, size: u64, days_ago: u64) -> CacheEntry {
        CacheEntry {
            dir: PathBuf::from(name),
            size,
            used: SystemTime::UNIX_EPOCH + Duration::from_secs(100 * 86_400 - days_ago * 86_400),
        }
    }

    fn now() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(100 * 86_400)
    }

    #[test]
    fn keys_are_stable_and_distinct() {
        let k = key("vps", "/a/b.mp4", 10, 20);
        assert_eq!(k.len(), 16);
        assert_eq!(k, key("vps", "/a/b.mp4", 10, 20));
        assert_ne!(k, key("vps", "/a/b.mp4", 11, 20));
        assert_ne!(k, key("vps", "/a/b.mp4", 10, 21));
        assert_ne!(k, key("other", "/a/b.mp4", 10, 20));
    }

    #[test]
    fn names_are_safe_with_the_extension_kept() {
        assert_eq!(safe_name("con.mp4", true), "_con.mp4");
        assert_eq!(safe_name("a:b?.png", true), "a_b_.png");
        assert_eq!(safe_name("a:b?.png", false), "a:b?.png");
        assert_eq!(
            entry_path(Path::new("/r"), "k", "x.pdf", false),
            PathBuf::from("/r/k/x.pdf")
        );
    }

    #[test]
    fn sweep_removes_old_then_least_recently_used() {
        let entries = [
            e("old", 10, 8),
            e("a", GIB, 3),
            e("b", GIB, 1),
            e("c", GIB / 2, 2),
        ];
        let plan = plan_sweep(&entries, now(), 2 * GIB, MAX_AGE, &[]);
        assert_eq!(plan, vec![PathBuf::from("old"), PathBuf::from("a")]);
        let kept = plan_sweep(&entries, now(), 2 * GIB, MAX_AGE, &[PathBuf::from("a")]);
        assert_eq!(kept, vec![PathBuf::from("old"), PathBuf::from("c")]);
        let big = [e("huge", 3 * GIB, 0), e("x", 1, 1)];
        let plan = plan_sweep(&big, now(), 2 * GIB, MAX_AGE, &[PathBuf::from("huge")]);
        assert_eq!(plan, vec![PathBuf::from("x")]);
        assert!(
            plan_sweep(
                &[e("huge", 3 * GIB, 0)],
                now(),
                2 * GIB,
                MAX_AGE,
                &[PathBuf::from("huge")]
            )
            .is_empty()
        );
    }

    #[test]
    fn marking_is_a_no_op_off_windows() {
        let p = std::env::temp_dir().join(format!("mark-{}", std::process::id()));
        std::fs::write(&p, b"x").unwrap();
        mark_downloaded(&p).unwrap();
        #[cfg(not(windows))]
        assert_eq!(
            std::fs::read_dir(p.parent().unwrap())
                .unwrap()
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().contains("Zone.Identifier"))
                .count(),
            0
        );
        let _ = std::fs::remove_file(p);
    }

    /// A host file whose version can change during a download.
    struct Fake {
        entry: Mutex<Entry>,
        downloads: Mutex<u32>,
        change_during: bool,
        fail: bool,
    }

    impl Fake {
        fn new(size: u64) -> Fake {
            Fake {
                entry: Mutex::new(Entry {
                    name: "demo.mp4".into(),
                    path: "/h/demo.mp4".into(),
                    kind: divider_client::EntryKind::File,
                    target: None,
                    size,
                    mtime_ms: 1,
                    ignored: false,
                    lossy: false,
                    mode: None,
                }),
                downloads: Mutex::new(0),
                change_during: false,
                fail: false,
            }
        }
    }

    impl Source for Fake {
        async fn stat(&self, _: &str) -> Result<Option<Entry>, Error> {
            Ok(Some(self.entry.lock().unwrap().clone()))
        }

        async fn download(
            &self,
            entry: &Entry,
            dir: &Path,
            name: &str,
            progress: &mut (dyn FnMut(u64, u64) + Send),
        ) -> Result<(), Error> {
            *self.downloads.lock().unwrap() += 1;
            std::fs::write(dir.join(name), vec![7u8; entry.size as usize]).unwrap();
            progress(entry.size, entry.size);
            if self.change_during {
                self.entry.lock().unwrap().mtime_ms = 2;
            }
            if self.fail {
                return Err(Error::Disconnected);
            }
            Ok(())
        }
    }

    fn root(name: &str) -> PathBuf {
        let r = std::env::temp_dir().join(format!("cache-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&r);
        r
    }

    fn block<T>(f: impl Future<Output = T>) -> T {
        smol::block_on(f)
    }

    #[test]
    fn miss_then_hit() {
        let r = root("hit");
        let f = Fake::new(5);
        let mut seen = Vec::new();
        let p = block(ensure_local(&f, &r, "vps", "/h/demo.mp4", |d, t| {
            seen.push((d, t))
        }))
        .unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), vec![7u8; 5]);
        assert_eq!(seen.last(), Some(&(5, 5)));
        let again = block(ensure_local(&f, &r, "vps", "/h/demo.mp4", |_, _| {})).unwrap();
        assert_eq!(again, p);
        assert_eq!(*f.downloads.lock().unwrap(), 1);
    }

    #[test]
    fn a_change_during_the_download_rekeys_the_copy() {
        let r = root("changed");
        let mut f = Fake::new(3);
        f.change_during = true;
        let p = block(ensure_local(&f, &r, "vps", "/h/demo.mp4", |_, _| {})).unwrap();
        assert_eq!(p.parent().unwrap(), r.join(key("vps", "/h/demo.mp4", 3, 2)));
        assert!(!r.join(key("vps", "/h/demo.mp4", 3, 1)).exists());
    }

    #[test]
    fn failures_leave_nothing_and_refusals_come_first() {
        let r = root("fail");
        let mut f = Fake::new(3);
        f.fail = true;
        assert!(matches!(
            block(ensure_local(&f, &r, "vps", "/h/demo.mp4", |_, _| {})),
            Err(CacheError::Download(_))
        ));
        assert!(scan(&r).is_empty());
        assert!(matches!(
            block(ensure_local(&f, &r, "vps", "/h/run.sh", |_, _| {})),
            Err(CacheError::NotAllowed)
        ));
        let big = Fake::new(OPEN_MAX + 1);
        assert!(matches!(
            block(ensure_local(&big, &r, "vps", "/h/demo.mp4", |_, _| {})),
            Err(CacheError::TooLarge(_))
        ));
        assert_eq!(*big.downloads.lock().unwrap(), 0);
    }

    /// A download that writes part of the file and never finishes.
    struct Stuck(Fake);

    impl Source for Stuck {
        async fn stat(&self, p: &str) -> Result<Option<Entry>, Error> {
            self.0.stat(p).await
        }

        async fn download(
            &self,
            _: &Entry,
            dir: &Path,
            name: &str,
            _: &mut (dyn FnMut(u64, u64) + Send),
        ) -> Result<(), Error> {
            std::fs::write(dir.join(name), b"pa").unwrap();
            std::future::pending().await
        }
    }

    #[test]
    fn cancelling_the_copy_removes_the_partial_entry() {
        let r = root("drop");
        let f = Stuck(Fake::new(3));
        let dir = r.join(key("vps", "/h/demo.mp4", 3, 1));
        {
            let mut fut = std::pin::pin!(ensure_local(&f, &r, "vps", "/h/demo.mp4", |_, _| {}));
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            assert!(fut.as_mut().poll(&mut cx).is_pending());
            assert!(dir.join("demo.mp4").exists());
        }
        assert!(!dir.exists());
    }
}
