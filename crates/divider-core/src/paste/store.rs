//! The paste folder on this host (spec 012 contracts/storage.md):
//! `~/.divider/paste/<lineage>-<session>/<UTC time>-<sha8>[-<name>]`,
//! owner-only, never inside a project; retention by age (24 h), session end
//! (1 h, own lineage only) and a 512 MiB cap shared by every daemon.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::AtomicU64;
use std::time::{Duration, SystemTime};

use crate::upload::ImageKind;

/// Retention (round 11 #2).
pub const MAX_AGE: Duration = Duration::from_secs(24 * 3600);
pub const AFTER_END: Duration = Duration::from_secs(3600);
pub const PART_AGE: Duration = Duration::from_secs(3600);
pub const CAP: u64 = 512 * 1024 * 1024;
/// A session folder's end marker (empty; mtime = the session's end).
pub const ENDED: &str = ".ended";
const TMP: &str = ".tmp";
/// Longest sanitised original name, in bytes.
const MAX_NAME: usize = 80;

/// Why a paste cannot be stored; `Display` is the message the owner sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    Unsafe(String),
    Full,
    Io(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::Unsafe(why) => write!(f, "paste folder is not safe: {why}"),
            StoreError::Full => write!(f, "paste folder is full ({} MB)", CAP >> 20),
            StoreError::Io(e) => f.write_str(e),
        }
    }
}

/// One daemon's view of the host's paste folder.
pub struct Store {
    root: PathBuf,
    lineage: String,
    /// Bytes of uploads in progress, counted against the cap.
    reserved: Mutex<u64>,
    /// Temporary file numbers.
    pub(crate) temps: AtomicU64,
}

/// Bytes reserved for one upload; released when dropped.
pub struct Reservation<'a> {
    store: &'a Store,
    size: u64,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        let mut r = self.store.reserved.lock().expect("reserved");
        *r = r.saturating_sub(self.size);
    }
}

impl Store {
    pub fn new(root: PathBuf, lineage: &str) -> Store {
        Store {
            root,
            lineage: lineage.to_owned(),
            reserved: Mutex::new(0),
            temps: AtomicU64::new(1),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn lineage(&self) -> &str {
        &self.lineage
    }

    pub fn tmp_dir(&self) -> PathBuf {
        self.root.join(TMP)
    }

    pub fn session_dir(&self, id: u64) -> PathBuf {
        self.root.join(format!("{}-{id}", self.lineage))
    }

    /// Creates (0700) and checks the root, `.tmp` and session `id`'s folder.
    pub fn prepare(&self, id: u64) -> Result<PathBuf, StoreError> {
        let dir = self.session_dir(id);
        for d in [self.root.clone(), self.tmp_dir(), dir.clone()] {
            ensure_dir(&d)?;
        }
        Ok(dir)
    }

    /// Makes room for `size` bytes: deletes the oldest finished files of
    /// every lineage until finished files, uploads in progress and `size`
    /// fit the cap; refuses when they cannot.
    pub fn reserve(&self, size: u64) -> Result<Reservation<'_>, StoreError> {
        let mut reserved = self.reserved.lock().expect("reserved");
        let mut files = self.finished_files();
        let mut total: u64 = files.iter().map(|f| f.size).sum();
        if total + *reserved + size > CAP {
            files.sort_by_key(|f| f.mtime);
            for f in &files {
                if total + *reserved + size <= CAP {
                    break;
                }
                if remove_file(&f.path) {
                    total = total.saturating_sub(f.size);
                }
            }
        }
        if total + *reserved + size > CAP {
            return Err(StoreError::Full);
        }
        *reserved += size;
        Ok(Reservation { store: self, size })
    }

    /// Applies the retention rules at `now`; `live` are this daemon's
    /// sessions. Missing files are ignored (other daemons sweep too).
    pub fn sweep(&self, now: SystemTime, live: &HashSet<u64>) {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return;
        };
        let age = |m: &std::fs::Metadata| {
            m.modified()
                .ok()
                .and_then(|t| now.duration_since(t).ok())
                .unwrap_or_default()
        };
        for e in entries.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            let path = e.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_dir() {
                continue;
            }
            if name == TMP {
                for p in read_dir_paths(&path) {
                    if p.extension().is_some_and(|x| x == "part")
                        && std::fs::symlink_metadata(&p).is_ok_and(|m| age(&m) >= PART_AGE)
                    {
                        remove_file(&p);
                    }
                }
                continue;
            }
            let Some((lineage, id)) = parse_folder(&name) else {
                continue;
            };
            let mut ended = None;
            let mut left = 0;
            for p in read_dir_paths(&path) {
                let Ok(m) = std::fs::symlink_metadata(&p) else {
                    continue;
                };
                if p.file_name().is_some_and(|n| n == ENDED) {
                    ended = Some(age(&m));
                } else if m.is_file() && age(&m) >= MAX_AGE {
                    remove_file(&p);
                } else {
                    left += 1;
                }
            }
            if lineage == self.lineage {
                match ended {
                    Some(a) if a >= AFTER_END => {
                        let _ = std::fs::remove_dir_all(&path);
                    }
                    None if !live.contains(&id) => touch(&path.join(ENDED)),
                    _ => {}
                }
            } else if left == 0
                && std::fs::symlink_metadata(&path).is_ok_and(|m| age(&m) >= MAX_AGE)
            {
                let _ = std::fs::remove_dir_all(&path);
            }
        }
    }

    /// Session `id` ended: its folder (if any) goes an hour from now. A
    /// marker already there keeps the first end time.
    pub fn mark_ended(&self, id: u64) {
        let dir = self.session_dir(id);
        let marker = dir.join(ENDED);
        if dir.is_dir() && !marker.exists() {
            touch(&marker);
        }
    }

    /// At start and resume: no stream of this lineage survives, so every
    /// temporary file of it is removed.
    pub fn purge_own_temps(&self) {
        let prefix = format!("{}-", self.lineage);
        for p in read_dir_paths(&self.tmp_dir()) {
            if p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".part"))
            {
                remove_file(&p);
            }
        }
    }

    /// Finished paste files of every lineage (not markers or temps).
    fn finished_files(&self) -> Vec<Finished> {
        let mut out = Vec::new();
        for dir in read_dir_paths(&self.root) {
            if dir.file_name().is_some_and(|n| n == TMP)
                || !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir())
            {
                continue;
            }
            for path in read_dir_paths(&dir) {
                if path.file_name().is_some_and(|n| n == ENDED) {
                    continue;
                }
                if let Ok(m) = std::fs::symlink_metadata(&path)
                    && m.is_file()
                {
                    out.push(Finished {
                        size: m.len(),
                        mtime: m.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                        path,
                    });
                }
            }
        }
        out
    }
}

struct Finished {
    path: PathBuf,
    size: u64,
    mtime: SystemTime,
}

fn read_dir_paths(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|r| r.flatten().map(|e| e.path()).collect())
        .unwrap_or_default()
}

/// Removes a file; `true` if it was there.
fn remove_file(p: &Path) -> bool {
    std::fs::remove_file(p).is_ok()
}

fn touch(p: &Path) {
    let _ = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(p);
}

/// `<16 hex lineage>-<id>`.
fn parse_folder(name: &str) -> Option<(&str, u64)> {
    let (lineage, id) = name.rsplit_once('-')?;
    (!lineage.is_empty()).then_some(())?;
    Some((lineage, id.parse().ok()?))
}

/// Creates `dir` (0700) if missing, then requires a real directory owned
/// by this user, narrowing wider modes to 0700.
pub fn ensure_dir(dir: &Path) -> Result<(), StoreError> {
    let unsafe_dir = |why: &str| StoreError::Unsafe(format!("{}: {why}", dir.display()));
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    match b.create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => {
            return Err(StoreError::Io(format!(
                "cannot create {}: {e}",
                dir.display()
            )));
        }
    }
    let m = std::fs::symlink_metadata(dir).map_err(|e| unsafe_dir(&e.to_string()))?;
    if m.file_type().is_symlink() {
        return Err(unsafe_dir("a symbolic link"));
    }
    if !m.is_dir() {
        return Err(unsafe_dir("not a directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        // SAFETY: geteuid has no preconditions.
        if m.uid() != unsafe { libc::geteuid() } {
            return Err(unsafe_dir("owned by another user"));
        }
        if m.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| unsafe_dir(&format!("cannot make it private: {e}")))?;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(unsafe_dir("a reparse point"));
        }
    }
    Ok(())
}

/// The original name made safe: basename, `[A-Za-z0-9._-]` only (others
/// become `_`, runs collapsed), no leading dots, at most 80 bytes keeping
/// the extension; `None` when nothing is left.
pub fn sanitize(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let mut s = String::with_capacity(base.len());
    for b in base.bytes() {
        let c = if b.is_ascii_alphanumeric() || b"._-".contains(&b) {
            b as char
        } else {
            '_'
        };
        if !(c == '_' && s.ends_with('_')) {
            s.push(c);
        }
    }
    let s = s.trim_start_matches('.');
    if s.is_empty() {
        return None;
    }
    if s.len() <= MAX_NAME {
        return Some(s.to_owned());
    }
    let ext = s
        .rfind('.')
        .map(|i| &s[i..])
        .filter(|e| e.len() <= MAX_NAME / 2)
        .unwrap_or("");
    Some(format!("{}{ext}", &s[..MAX_NAME - ext.len()]))
}

/// `<YYYYMMDDTHHMMSSZ>-<sha8>[-<name>]`, images ending in their kind's
/// extension.
pub fn file_name(
    now: SystemTime,
    sha_hex: &str,
    name: Option<&str>,
    kind: Option<ImageKind>,
) -> String {
    let mut out = format!("{}-{}", timestamp(now), &sha_hex[..8]);
    let name = name.and_then(sanitize);
    if let Some(n) = &name {
        out.push('-');
        out.push_str(n);
    }
    if let Some(k) = kind {
        let lower = name.as_deref().unwrap_or("").to_ascii_lowercase();
        let has = lower.ends_with(k.ext()) || (k == ImageKind::Jpeg && lower.ends_with(".jpeg"));
        if !has {
            out.push_str(k.ext());
        }
    }
    out
}

/// UTC `YYYYMMDDTHHMMSSZ`.
pub fn timestamp(t: SystemTime) -> String {
    let secs = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (days, rem) = (secs / 86_400, secs % 86_400);
    let (y, m, d) = civil(days as i64);
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        rem / 60 % 60,
        rem % 60
    )
}

/// Days since 1970-01-01 → (year, month, day) (H. Hinnant's algorithm).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIN: &str = "0f3a9c21d4e5b6a7";
    const H: u64 = 3600;

    fn root(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("divider-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("paste")
    }

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    /// A file of `size` bytes written `age` seconds before `now`.
    fn put(path: &Path, size: usize, now: SystemTime, age: u64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![0u8; size]).unwrap();
        set_age(path, now, age);
    }

    fn set_age(path: &Path, now: SystemTime, age: u64) {
        let f = std::fs::File::options().write(true).open(path).unwrap();
        f.set_modified(now - Duration::from_secs(age)).unwrap();
    }

    #[test]
    fn sanitiser_table() {
        let long = format!("{}.pdf", "a".repeat(300));
        let cases: &[(&str, Option<&str>)] = &[
            ("report.pdf", Some("report.pdf")),
            ("C:\\Users\\kc\\a b.png", Some("a_b.png")),
            ("/etc/../passwd", Some("passwd")),
            ("..", None),
            ("", None),
            ("...hidden", Some("hidden")),
            ("zdjęcie ćma.jpg", Some("zdj_cie_ma.jpg")),
            ("a$$$b", Some("a_b")),
            ("dir/", None),
        ];
        for (input, want) in cases {
            assert_eq!(sanitize(input).as_deref(), *want, "{input:?}");
        }
        let s = sanitize(&long).unwrap();
        assert_eq!(s.len(), 80);
        assert!(s.ends_with(".pdf"));
        let s = sanitize(&"b".repeat(300)).unwrap();
        assert_eq!(s, "b".repeat(80));
    }

    #[test]
    fn timestamps_and_file_names() {
        assert_eq!(timestamp(at(0)), "19700101T000000Z");
        // 2026-12-01 10:15:02 UTC.
        assert_eq!(timestamp(at(1_796_120_102)), "20261201T101502Z");
        // A leap day.
        assert_eq!(timestamp(at(1_709_208_000)), "20240229T120000Z");
        let sha = "ab12cd34ef";
        let t = at(1_796_120_102);
        assert_eq!(
            file_name(t, sha, None, Some(ImageKind::Png)),
            "20261201T101502Z-ab12cd34.png"
        );
        assert_eq!(
            file_name(t, sha, Some("notes.txt"), None),
            "20261201T101502Z-ab12cd34-notes.txt"
        );
        assert_eq!(
            file_name(t, sha, Some("Shot.PNG"), Some(ImageKind::Png)),
            "20261201T101502Z-ab12cd34-Shot.PNG"
        );
        assert_eq!(
            file_name(t, sha, Some("cat.jpeg"), Some(ImageKind::Jpeg)),
            "20261201T101502Z-ab12cd34-cat.jpeg"
        );
        assert_eq!(
            file_name(t, sha, Some("photo"), Some(ImageKind::Webp)),
            "20261201T101502Z-ab12cd34-photo.webp"
        );
        assert_eq!(
            file_name(t, sha, Some(".."), None),
            "20261201T101502Z-ab12cd34"
        );
    }

    #[cfg(unix)]
    #[test]
    fn folders_are_private_and_unsafe_ones_refused() {
        use std::os::unix::fs::PermissionsExt;
        let r = root("modes");
        let s = Store::new(r.clone(), LIN);
        let dir = s.prepare(7).unwrap();
        for d in [&r, &s.tmp_dir(), &dir] {
            let mode = std::fs::metadata(d).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700, "{}", d.display());
        }
        // A wider mode is narrowed.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        s.prepare(7).unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        // A symlinked root is refused, nothing is written through it.
        let r2 = root("link");
        let target = r2.parent().unwrap().join("elsewhere");
        std::fs::create_dir_all(&target).unwrap();
        std::os::unix::fs::symlink(&target, &r2).unwrap();
        let e = Store::new(r2.clone(), LIN).prepare(1).unwrap_err();
        assert!(
            e.to_string().starts_with("paste folder is not safe: ")
                && e.to_string().ends_with("a symbolic link"),
            "{e}"
        );
        assert_eq!(std::fs::read_dir(&target).unwrap().count(), 0);
        // A file where the folder should be.
        let r3 = root("file");
        std::fs::create_dir_all(r3.parent().unwrap()).unwrap();
        std::fs::write(&r3, b"x").unwrap();
        let e = Store::new(r3, LIN).prepare(1).unwrap_err();
        assert!(e.to_string().ends_with("not a directory"), "{e}");
    }

    #[test]
    fn age_rule_deletes_files_after_24_hours() {
        let r = root("age");
        let s = Store::new(r.clone(), LIN);
        let now = at(100 * 24 * H);
        let dir = s.session_dir(1);
        put(&dir.join("old"), 1, now, 24 * H);
        put(&dir.join("young"), 1, now, 24 * H - 600);
        s.sweep(now, &HashSet::from([1]));
        assert!(!dir.join("old").exists());
        assert!(dir.join("young").exists());
        // Ten minutes later (the next sweep) the other one is due too.
        s.sweep(now + Duration::from_secs(600), &HashSet::from([1]));
        assert!(!dir.join("young").exists());
        assert!(dir.exists(), "a live session keeps its folder");
    }

    #[test]
    fn end_rule_marks_and_deletes_own_folders_only() {
        let r = root("end");
        let s = Store::new(r.clone(), LIN);
        let now = at(100 * 24 * H);
        // Session 1 ended (marker), session 2 unknown to this daemon,
        // session 3 live, another lineage's ended folder.
        put(&s.session_dir(1).join("a"), 1, now, 10);
        put(&s.session_dir(2).join("b"), 1, now, 10);
        put(&s.session_dir(3).join("c"), 1, now, 10);
        let other = r.join("ffffffffffffffff-1");
        put(&other.join("d"), 1, now, 10);
        put(&other.join(ENDED), 0, now, 2 * H);
        s.mark_ended(1);
        set_age(&s.session_dir(1).join(ENDED), now, H - 1);
        s.sweep(now, &HashSet::from([3]));
        assert!(s.session_dir(1).exists(), "59:59 after the end");
        assert!(s.session_dir(2).join(ENDED).exists(), "unknown → marked");
        assert!(!s.session_dir(3).join(ENDED).exists());
        assert!(
            other.join("d").exists(),
            "another lineage's end rule is theirs"
        );
        s.sweep(now + Duration::from_secs(1), &HashSet::from([3]));
        assert!(!s.session_dir(1).exists());
        // A second end (removal after exit) keeps the first end time.
        put(&s.session_dir(4).join("e"), 1, now, 10);
        s.mark_ended(4);
        set_age(&s.session_dir(4).join(ENDED), now, 30 * 60);
        s.mark_ended(4);
        let m = std::fs::metadata(s.session_dir(4).join(ENDED)).unwrap();
        assert_eq!(m.modified().unwrap(), now - Duration::from_secs(30 * 60));
        // A session that never pasted has no folder to mark.
        s.mark_ended(9);
        assert!(!s.session_dir(9).exists());
    }

    #[test]
    fn other_lineage_empty_folders_and_old_temps_go() {
        let r = root("other");
        let s = Store::new(r.clone(), LIN);
        let now = at(100 * 24 * H);
        let other = r.join("ffffffffffffffff-2");
        put(&other.join("old"), 1, now, 25 * H);
        s.sweep(now, &HashSet::new());
        // Emptied now: the folder's own age counts from this deletion.
        assert!(other.exists() && !other.join("old").exists());
        let f = std::fs::File::open(&other).unwrap();
        f.set_modified(now - Duration::from_secs(24 * H)).unwrap();
        drop(f);
        s.sweep(now, &HashSet::new());
        assert!(!other.exists());
        // Temps: older than an hour go; at start every own temp goes.
        put(&s.tmp_dir().join("ffffffffffffffff-1.part"), 1, now, H);
        put(&s.tmp_dir().join("ffffffffffffffff-2.part"), 1, now, H - 1);
        put(&s.tmp_dir().join(format!("{LIN}-3.part")), 1, now, 1);
        s.sweep(now, &HashSet::new());
        assert!(!s.tmp_dir().join("ffffffffffffffff-1.part").exists());
        assert!(s.tmp_dir().join("ffffffffffffffff-2.part").exists());
        s.purge_own_temps();
        assert!(!s.tmp_dir().join(format!("{LIN}-3.part")).exists());
        assert!(s.tmp_dir().join("ffffffffffffffff-2.part").exists());
    }

    #[test]
    fn cap_evicts_oldest_first_and_refuses_what_cannot_fit() {
        let r = root("cap");
        let s = Store::new(r.clone(), LIN);
        let now = SystemTime::now();
        let mib = 1024 * 1024;
        // 5 × 100 MiB, sparse; ages 5..1 hours; plus another lineage's.
        for i in 0..5u64 {
            let p = s.session_dir(1).join(format!("f{i}"));
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            let f = std::fs::File::create(&p).unwrap();
            f.set_len(100 * mib).unwrap();
            f.set_modified(now - Duration::from_secs((5 - i) * H))
                .unwrap();
        }
        let o = r.join("ffffffffffffffff-1").join("g");
        std::fs::create_dir_all(o.parent().unwrap()).unwrap();
        let f = std::fs::File::create(&o).unwrap();
        f.set_len(10 * mib).unwrap();
        f.set_modified(now - Duration::from_secs(6 * H)).unwrap();
        drop(f);
        // 510 MiB stored; 30 more: the oldest (other lineage's g, then f0) go.
        let a = s.reserve(30 * mib).unwrap();
        assert!(!o.exists() && !s.session_dir(1).join("f0").exists());
        assert!(s.session_dir(1).join("f1").exists());
        // In-progress bytes count: 400 + 30 reserved; 100 more evicts f1.
        let b = s.reserve(100 * mib).unwrap();
        assert!(!s.session_dir(1).join("f1").exists());
        let total = |s: &Store| s.finished_files().iter().map(|f| f.size).sum::<u64>();
        assert!(total(&s) + 130 * mib <= CAP);
        drop((a, b));
        // More than the cap can never fit.
        assert_eq!(s.reserve(CAP + 1).err(), Some(StoreError::Full));
        assert_eq!(
            StoreError::Full.to_string(),
            "paste folder is full (512 MB)"
        );
    }

    #[test]
    fn concurrent_sweeps_of_one_root_are_safe() {
        let r = root("race");
        let now = at(100 * 24 * H);
        let a = Store::new(r.clone(), LIN);
        let b = Store::new(r.clone(), "1111111111111111");
        for i in 0..200 {
            put(&a.session_dir(i % 7).join(format!("x{i}")), 1, now, 25 * H);
            put(&b.session_dir(i % 5).join(format!("y{i}")), 1, now, 25 * H);
        }
        std::thread::scope(|sc| {
            sc.spawn(|| a.sweep(now, &HashSet::new()));
            sc.spawn(|| b.sweep(now, &HashSet::new()));
            sc.spawn(|| a.sweep(now, &HashSet::new()));
        });
        assert!(a.finished_files().is_empty());
    }
}
