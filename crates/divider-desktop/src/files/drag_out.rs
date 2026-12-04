//! Drag-out to the OS (spec 015 contracts/drag-out-windows.md, desktop part): the 256 MiB
//! limit, the temporary folder `%TEMP%\Divider\drag\<16 hex>\` with its `.pending` /
//! `.failed` markers (written here) and `.late` (written by the vendored drag source when it
//! refused a drop because the copy was still arriving) — the only coupling with the patch —,
//! the 24 h sweep, and the rule that drops of our own temporary copies are ignored.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const LIMIT: u64 = 256 * 1024 * 1024;
pub const PENDING: &str = ".pending";
pub const FAILED: &str = ".failed";
pub const LATE: &str = ".late";
pub const MAX_AGE: Duration = Duration::from_secs(24 * 3600);

/// `<temp>/Divider/drag`.
pub fn base() -> PathBuf {
    std::env::temp_dir().join("Divider").join("drag")
}

/// Whether a dropped path is one of our drag-out copies (ignored by drop handlers).
pub fn is_own(path: &Path, base: &Path) -> bool {
    path.starts_with(base)
}

/// The refusal for an item over the limit.
pub fn over_limit(name: &str, size: u64) -> Option<String> {
    (size > LIMIT).then(|| {
        format!(
            "{name} is {}; drag-out is limited to 256 MB. Use Download to…",
            crate::files::human_size(size)
        )
    })
}

/// The notification after a drop was refused because the copy was still arriving.
pub fn late(name: &str) -> String {
    format!(
        "The download of {name} was still running when it was dropped; use Download to… for large files"
    )
}

/// Creates a fresh drag folder under `base` with its `.pending` marker.
pub fn prepare(base: &Path) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(base)?;
    loop {
        let mut b = [0u8; 8];
        for (i, x) in b.iter_mut().enumerate() {
            *x = (SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos())
                .rotate_left(i as u32 * 7)
                ^ std::process::id().rotate_left(i as u32)) as u8;
        }
        let name: String = b.iter().map(|x| format!("{x:02x}")).collect();
        let dir = base.join(name);
        match std::fs::create_dir(&dir) {
            Ok(()) => {
                std::fs::write(dir.join(PENDING), b"")?;
                return Ok(dir);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
}

/// The download finished: `.pending` goes (or becomes `.failed` with the reason).
pub fn finish(dir: &Path, result: Result<(), &str>) {
    if let Err(reason) = result {
        let _ = std::fs::write(dir.join(FAILED), reason.as_bytes());
    }
    let _ = std::fs::remove_file(dir.join(PENDING));
}

/// Whether the copy in `dir` is complete (no marker), still arriving, or failed.
#[derive(Debug, PartialEq, Eq)]
pub enum Ready {
    Complete,
    Pending,
    Failed(String),
}

pub fn ready(dir: &Path) -> Ready {
    if let Ok(reason) = std::fs::read_to_string(dir.join(FAILED)) {
        return Ready::Failed(reason);
    }
    if dir.join(PENDING).exists() {
        return Ready::Pending;
    }
    Ready::Complete
}

/// Removes drag folders older than 24 h (a young `.pending` keeps one); how many.
pub fn sweep(base: &Path, now: SystemTime) -> usize {
    let Ok(rd) = std::fs::read_dir(base) else {
        return 0;
    };
    let old = |p: &Path| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > MAX_AGE)
    };
    let mut removed = 0;
    for e in rd.flatten() {
        let dir = e.path();
        if !dir.is_dir() || !old(&dir) {
            continue;
        }
        let pending = dir.join(PENDING);
        if pending.exists() && !old(&pending) {
            continue;
        }
        removed += usize::from(std::fs::remove_dir_all(&dir).is_ok());
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_for(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("divider-drag-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn markers_and_limit() {
        let b = base_for("markers");
        let d = prepare(&b).unwrap();
        assert_eq!(d.file_name().unwrap().len(), 16);
        assert_eq!(ready(&d), Ready::Pending);
        finish(&d, Ok(()));
        assert_eq!(ready(&d), Ready::Complete);
        let f = prepare(&b).unwrap();
        finish(&f, Err("the host disconnected"));
        assert_eq!(ready(&f), Ready::Failed("the host disconnected".into()));
        assert!(over_limit("x", LIMIT).is_none());
        assert_eq!(
            over_limit("big.iso", 1_288_490_189).unwrap(),
            "big.iso is 1.2 GB; drag-out is limited to 256 MB. Use Download to…"
        );
        assert!(is_own(&d.join("a.txt"), &b) && !is_own(Path::new("/home/x"), &b));
        std::fs::remove_dir_all(&b).unwrap();
    }

    #[test]
    fn sweep_keeps_young_and_pending() {
        let b = base_for("sweep");
        let done = prepare(&b).unwrap();
        finish(&done, Ok(()));
        let pending = prepare(&b).unwrap();
        let now = SystemTime::now();
        assert_eq!(sweep(&b, now), 0, "young folders stay");
        let later = now + MAX_AGE + Duration::from_secs(60);
        assert_eq!(sweep(&b, later), 2, "old ones go, an old .pending too");
        assert!(!done.exists() && !pending.exists());
        std::fs::remove_dir_all(&b).unwrap();
    }
}
