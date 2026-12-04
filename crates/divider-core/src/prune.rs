//! Host cleanup of old builds (spec 013 contracts/host-cleanup.md): keep
//! builds in use and the two newest, remove the rest of `~/.divider/bin/`.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::log;
use crate::paths::{Paths, valid_instance};

/// A build touched this recently may be between a client's "PRESENT" and
/// its proxy's start.
const FRESH: Duration = Duration::from_secs(10 * 60);
/// Builds kept besides those in use.
const NEWEST: usize = 2;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PruneReport {
    pub kept: Vec<String>,
    pub removed: Vec<String>,
    pub bytes_freed: u64,
    pub failed: Vec<(String, String)>,
}

/// Removes builds that are not in use and not among the two newest. `own`
/// (the caller's instance) is always kept. Skips (an empty report) when
/// another cleanup holds the lock.
pub fn prune(paths: &Paths, own: &str) -> io::Result<PruneReport> {
    let bin = paths.root.join("bin");
    let mut report = PruneReport::default();
    if !bin.is_dir() {
        return Ok(report);
    }
    let Some(_lock) = crate::daemon::try_lock(&bin.join(".prune.lock"))? else {
        return Ok(report);
    };
    let mut builds: Vec<(String, SystemTime)> = Vec::new();
    for entry in std::fs::read_dir(&bin)?.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with(".trash-") {
            let _ = remove_tree(&entry.path());
            continue;
        }
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if is_dir && valid_instance(&name) {
            let mtime = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            builds.push((name, mtime));
        }
    }
    // Newest first: version precedence, then modification time.
    builds.sort_by(|(a, ta), (b, tb)| {
        let (va, vb) = (
            divider_proto::version::of_instance(a),
            divider_proto::version::of_instance(b),
        );
        divider_proto::version::cmp(vb, va)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(tb.cmp(ta))
    });
    let now = SystemTime::now();
    let keep: Vec<bool> = builds
        .iter()
        .enumerate()
        .map(|(i, (id, mtime))| {
            i < NEWEST
                || id == own
                || now.duration_since(*mtime).is_ok_and(|age| age < FRESH)
                || in_use(paths, id)
        })
        .collect();
    let newest_kept = builds
        .iter()
        .zip(&keep)
        .find(|(_, k)| **k)
        .map(|((id, _), _)| id.clone());
    for ((id, _), keep) in builds.iter().zip(&keep) {
        if *keep {
            report.kept.push(id.clone());
            continue;
        }
        let dir = bin.join(id);
        #[cfg(unix)]
        if let (Some(home), Some(newest)) = (paths.root.parent(), &newest_kept) {
            relink(home, &dir, &bin.join(newest).join("divider"));
        }
        #[cfg(not(unix))]
        let _ = &newest_kept;
        let trash = bin.join(format!(".trash-{id}-{}", std::process::id()));
        if let Err(e) = std::fs::rename(&dir, &trash) {
            log!("prune: could not remove {id}: {e}");
            report.failed.push((id.clone(), e.to_string()));
            continue;
        }
        let freed = remove_tree(&trash);
        report.bytes_freed += freed;
        for run in [id.clone(), format!("{id}-admin")] {
            let _ = std::fs::remove_dir_all(paths.root.join("run").join(&run));
            let _ = std::fs::remove_file(paths.root.join("log").join(format!("daemon-{run}.log")));
        }
        log!("prune: removed {id} ({freed} bytes)");
        report.removed.push(id.clone());
    }
    Ok(report)
}

/// A daemon runs (live pid file) or the endpoint answers (a handed-over
/// build whose endpoint the new daemon serves).
fn in_use(paths: &Paths, id: &str) -> bool {
    let run = paths.root.join("run");
    let pid_alive = |name: &str| {
        std::fs::read_to_string(run.join(name).join("daemon.pid"))
            .ok()
            .and_then(|p| p.trim().parse::<u32>().ok())
            .is_some_and(crate::daemon::alive)
    };
    pid_alive(id) || pid_alive(&format!("{id}-admin")) || endpoint_answers(paths, id)
}

#[cfg(unix)]
fn endpoint_answers(paths: &Paths, id: &str) -> bool {
    // A Unix socket connect succeeds or fails at once; no hello is sent.
    std::os::unix::net::UnixStream::connect(paths.endpoint_of(id)).is_ok()
}

#[cfg(windows)]
fn endpoint_answers(paths: &Paths, id: &str) -> bool {
    pipe_names(paths, id).iter().any(|p| pipe_exists(p))
}

/// The pipes of build `id`: normal and elevated.
#[cfg(windows)]
fn pipe_names(paths: &Paths, id: &str) -> [PathBuf; 2] {
    [
        paths.endpoint_of(id),
        paths.endpoint_of(&format!("{id}-admin")),
    ]
}

/// The pipe exists: `WaitNamedPipeW` returns, or times out because every
/// instance is busy.
#[cfg(windows)]
fn pipe_exists(name: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::{ERROR_SEM_TIMEOUT, GetLastError};
    use windows_sys::Win32::System::Pipes::WaitNamedPipeW;
    let wide: Vec<u16> = name.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: `wide` is NUL-terminated and outlives the call.
    unsafe { WaitNamedPipeW(wide.as_ptr(), 1) != 0 || GetLastError() == ERROR_SEM_TIMEOUT }
}

/// Points `~/.local/bin/{divider,dv}` symlinks that resolve into `dir` at
/// `target` (temp link + rename); anything else is left alone.
#[cfg(unix)]
fn relink(home: &Path, dir: &Path, target: &Path) {
    let Ok(dir) = dir.canonicalize() else {
        return;
    };
    let local = home.join(".local/bin");
    for name in ["divider", "dv"] {
        let at = local.join(name);
        let is_link = std::fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink());
        if !is_link || !at.canonicalize().is_ok_and(|t| t.starts_with(&dir)) {
            continue;
        }
        let tmp = local.join(format!(".divider.tmp.{}", std::process::id()));
        let _ = std::fs::remove_file(&tmp);
        let done =
            std::os::unix::fs::symlink(target, &tmp).and_then(|()| std::fs::rename(&tmp, &at));
        if let Err(e) = done {
            let _ = std::fs::remove_file(&tmp);
            log!("prune: could not repoint {}: {e}", at.display());
        }
    }
}

/// Deletes `path` recursively (best effort); returns the bytes of the files
/// deleted. Symlinks are removed, never followed.
fn remove_tree(path: &Path) -> u64 {
    let mut freed = 0;
    let mut dirs: Vec<PathBuf> = vec![path.to_path_buf()];
    let mut order = Vec::new();
    while let Some(dir) = dirs.pop() {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for e in entries.flatten() {
                let p = e.path();
                match e.file_type() {
                    Ok(t) if t.is_dir() => dirs.push(p),
                    _ => {
                        let len = std::fs::symlink_metadata(&p).map_or(0, |m| m.len());
                        if std::fs::remove_file(&p).is_ok() {
                            freed += len;
                        }
                    }
                }
            }
        }
        order.push(dir);
    }
    for dir in order.iter().rev() {
        let _ = std::fs::remove_dir(dir);
    }
    freed
}

/// Runs [`prune`] for `own` after `first`, then every `every`, on its own
/// thread (never delays serving), logging each report.
pub fn schedule(paths: Paths, first: Duration, every: Duration) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        std::thread::sleep(first);
        loop {
            let own = paths.instance.clone();
            match prune(&paths, &own) {
                Ok(r) if !r.removed.is_empty() || !r.failed.is_empty() => log!(
                    "prune: kept {}, removed {} ({} bytes), {} failed",
                    r.kept.len(),
                    r.removed.len(),
                    r.bytes_freed,
                    r.failed.len()
                ),
                Ok(_) => {}
                Err(e) => log!("prune: {e}"),
            }
            std::thread::sleep(every);
        }
    })
}
