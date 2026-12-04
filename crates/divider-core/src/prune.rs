//! Host cleanup of old builds (spec 013 contracts/host-cleanup.md): keep
//! builds in use and the two newest, remove the rest of `~/.divider/bin/`.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::handover::valid_instance;
use crate::log;
use crate::paths::Paths;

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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const IDS: [&str; 5] = [
        "0.1.0-1111111111111111",
        "0.2.0-2222222222222222",
        "0.3.0-3333333333333333",
        "0.4.0-4444444444444444",
        "0.5.0-5555555555555555",
    ];

    /// A short home: the Unix socket path must fit `sun_path`.
    fn home(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("{name}{}", std::process::id() % 100_000));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn age(path: &Path, secs: u64) {
        let f = std::fs::File::open(path).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(secs))
            .unwrap();
    }

    #[test]
    fn keeps_builds_in_use_and_the_two_newest() {
        let home = home("pr");
        let root = home.join(".divider");
        let bin = root.join("bin");
        for id in IDS {
            std::fs::create_dir_all(bin.join(id)).unwrap();
            std::fs::write(bin.join(id).join("divider"), vec![b'x'; 1000]).unwrap();
            age(&bin.join(id), 3600);
        }
        std::fs::create_dir_all(bin.join("not-a-build")).unwrap();
        std::fs::create_dir_all(bin.join(".tmp.42")).unwrap();
        std::fs::create_dir_all(bin.join(".trash-old-1/x")).unwrap();
        let me = Paths::new(&root, IDS[4]);
        // 0.2.0 was handed over: no pid file, its endpoint still answers.
        let handed = Paths::new(&root, IDS[1]);
        handed.create().unwrap();
        let listener = std::os::unix::net::UnixListener::bind(&handed.socket).unwrap();
        std::fs::write(root.join("log").join(format!("daemon-{}.log", IDS[1])), "x").unwrap();
        // 0.3.0's daemon runs (this process).
        let running = Paths::new(&root, IDS[2]);
        running.create().unwrap();
        std::fs::write(&running.pid, std::process::id().to_string()).unwrap();
        // 0.1.0 was installed just now.
        age(&bin.join(IDS[0]), 0);
        let local = home.join(".local/bin");
        std::fs::create_dir_all(&local).unwrap();
        std::os::unix::fs::symlink(bin.join(IDS[1]).join("divider"), local.join("divider"))
            .unwrap();
        std::fs::write(local.join("dv"), "a user's file").unwrap();

        let r = prune(&me, IDS[4]).unwrap();
        assert!(r.removed.is_empty(), "{r:?}");
        assert_eq!(r.kept.len(), 5);
        assert!(
            !bin.join(".trash-old-1").exists(),
            "leftover trash is retried"
        );

        age(&bin.join(IDS[0]), 11 * 60);
        drop(listener);
        let r = prune(&me, IDS[4]).unwrap();
        let mut removed = r.removed.clone();
        removed.sort();
        assert_eq!(removed, vec![IDS[0].to_string(), IDS[1].to_string()]);
        assert_eq!(r.bytes_freed, 2000);
        for id in &IDS[2..] {
            assert!(bin.join(id).is_dir(), "{id} kept");
        }
        assert!(!bin.join(IDS[1]).exists() && !bin.join(IDS[0]).exists());
        assert!(!root.join("run").join(IDS[1]).exists());
        assert!(
            !root
                .join("log")
                .join(format!("daemon-{}.log", IDS[1]))
                .exists()
        );
        assert!(
            root.join("run").join(IDS[2]).exists(),
            "a running daemon's run dir stays"
        );
        assert_eq!(
            std::fs::read_link(local.join("divider")).unwrap(),
            bin.join(IDS[4]).join("divider")
        );
        assert_eq!(
            std::fs::read_to_string(local.join("dv")).unwrap(),
            "a user's file"
        );
        assert!(bin.join("not-a-build").is_dir() && bin.join(".tmp.42").is_dir());

        // Another cleanup holds the lock: nothing happens.
        let held = crate::daemon::try_lock(&bin.join(".prune.lock"))
            .unwrap()
            .unwrap();
        std::fs::create_dir_all(bin.join("0.0.1-0000000000000000")).unwrap();
        age(&bin.join("0.0.1-0000000000000000"), 3600);
        assert_eq!(prune(&me, IDS[4]).unwrap(), PruneReport::default());
        drop(held);
        assert_eq!(
            prune(&me, IDS[4]).unwrap().removed,
            vec!["0.0.1-0000000000000000".to_string()]
        );
    }

    #[test]
    fn own_build_is_kept_even_when_old() {
        let home = home("po");
        let root = home.join(".divider");
        for id in IDS {
            std::fs::create_dir_all(root.join("bin").join(id)).unwrap();
            age(&root.join("bin").join(id), 3600);
        }
        let me = Paths::new(&root, IDS[0]);
        let r = prune(&me, IDS[0]).unwrap();
        let mut removed = r.removed;
        removed.sort();
        assert_eq!(removed, vec![IDS[1].to_string(), IDS[2].to_string()]);
    }

    #[test]
    fn schedule_runs_after_the_first_delay() {
        let home = home("ps");
        let root = home.join(".divider");
        for id in IDS {
            std::fs::create_dir_all(root.join("bin").join(id)).unwrap();
            age(&root.join("bin").join(id), 3600);
        }
        let me = Paths::new(&root, IDS[4]);
        let _t = schedule(me, Duration::from_millis(50), Duration::from_secs(3600));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while root.join("bin").join(IDS[0]).exists() {
            assert!(std::time::Instant::now() < deadline, "prune never ran");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
