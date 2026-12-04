//! The host's vault audit log (spec 010 research R14): JSONL, one line per
//! write with `O_APPEND`, mode 0600, rotated at 10 MB to `.1`. Entries are
//! `AuditEntry`s, which have no field able to hold a value.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use divider_proto::rpc::AuditEntry;

/// Size at which the log moves to `.1`.
pub const ROTATE_BYTES: u64 = 10 * 1024 * 1024;
/// Most entries `vault.audit` returns.
pub const MAX_LIMIT: u32 = 2000;
pub const DEFAULT_LIMIT: u32 = 200;

pub struct Log {
    path: PathBuf,
    rotate_at: u64,
    /// Serialises this process's rotations.
    lock: Mutex<()>,
}

impl Log {
    pub fn new(path: PathBuf) -> Log {
        Log::with_rotation(path, ROTATE_BYTES)
    }

    pub fn with_rotation(path: PathBuf, rotate_at: u64) -> Log {
        Log {
            path,
            rotate_at,
            lock: Mutex::new(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends `entry`; failures are logged once per call without data.
    pub fn append(&self, entry: &AuditEntry) {
        if let Err(e) = self.try_append(entry) {
            crate::log!("vault audit log {}: {e}", self.path.display());
        }
    }

    fn try_append(&self, entry: &AuditEntry) -> io::Result<()> {
        let mut line = serde_json::to_vec(entry).map_err(io::Error::other)?;
        line.push(b'\n');
        let _guard = self.lock.lock().expect("audit lock");
        if let Some(dir) = self.path.parent() {
            let mut b = std::fs::DirBuilder::new();
            b.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
            b.create(dir)?;
        }
        if std::fs::metadata(&self.path).is_ok_and(|m| m.len() >= self.rotate_at) {
            std::fs::rename(&self.path, rotated(&self.path))?;
        }
        let mut opts = OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        // One write of the whole line: appends from several daemons stay
        // line-atomic.
        opts.open(&self.path)?.write_all(&line)
    }

    /// Newest first across the log and its `.1`, older than `before` when
    /// given; `limit` clamped to 1–2000 (default 200).
    pub fn read(&self, limit: Option<u32>, before: Option<u64>) -> Vec<AuditEntry> {
        read_entries(&self.path, limit, before)
    }
}

fn rotated(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".1");
    PathBuf::from(s)
}

/// Reads a JSONL audit log (host or client) newest first.
pub fn read_entries(path: &Path, limit: Option<u32>, before: Option<u64>) -> Vec<AuditEntry> {
    let limit = limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT) as usize;
    let mut out = Vec::new();
    for file in [path.to_path_buf(), rotated(path)] {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        for line in text.lines().rev() {
            let Ok(e) = serde_json::from_str::<AuditEntry>(line) else {
                continue;
            };
            if before.is_some_and(|b| e.t >= b) {
                continue;
            }
            out.push(e);
            if out.len() == limit {
                return out;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use divider_proto::rpc::AuditEvent;

    use super::*;

    fn dir(name: &str) -> PathBuf {
        crate::daemon::tests::test_dir(&format!("audit-{name}"))
    }

    fn entry(t: u64, key: &str) -> AuditEntry {
        let mut e = AuditEntry::new(AuditEvent::Use, "h");
        e.t = t;
        e.key = Some(key.into());
        e
    }

    #[test]
    fn rotation_and_newest_first_with_limits() {
        let d = dir("rot");
        let log = Log::with_rotation(d.join("a.jsonl"), 400);
        for t in 1..=20 {
            log.append(&entry(t, &format!("k{t}")));
        }
        assert!(d.join("a.jsonl.1").exists(), "rotated");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(d.join("a.jsonl"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let all = log.read(Some(2000), None);
        let ts: Vec<u64> = all.iter().map(|e| e.t).collect();
        assert!(ts.windows(2).all(|w| w[0] > w[1]), "{ts:?}");
        assert_eq!(ts[0], 20);
        assert_eq!(log.read(Some(3), None).len(), 3);
        assert_eq!(log.read(Some(0), None).len(), 1, "limit clamped to 1");
        let older = log.read(Some(5), Some(18));
        assert_eq!(older[0].t, 17);
        assert!(older.iter().all(|e| e.t < 18));
    }

    #[test]
    fn concurrent_appends_stay_line_atomic() {
        let d = dir("conc");
        let log = std::sync::Arc::new(Log::new(d.join("a.jsonl")));
        let threads: Vec<_> = (0..2)
            .map(|n| {
                let log = log.clone();
                std::thread::spawn(move || {
                    for i in 0..500 {
                        log.append(&entry(i, &format!("thread{n}-{}", "x".repeat(200))));
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let text = std::fs::read_to_string(d.join("a.jsonl")).unwrap();
        assert_eq!(text.lines().count(), 1000);
        assert!(
            text.lines()
                .all(|l| serde_json::from_str::<AuditEntry>(l).is_ok())
        );
    }
}
