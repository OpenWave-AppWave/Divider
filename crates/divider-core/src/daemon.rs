//! Starting the daemon: detach from the SSH session, take the per-instance
//! lock, bind the socket, serve.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use crate::log;
use crate::paths::Paths;
use crate::server::Daemon;

/// `divider daemon`: detaches (unless `foreground`) and serves until killed.
/// Returns at once in the launching process.
pub fn run(foreground: bool) -> io::Result<()> {
    let paths = Paths::from_env()?;
    paths.check_socket_len()?;
    paths.create()?;
    if !foreground && !detach(&paths)? {
        return Ok(());
    }
    let Some(_lock) = try_lock(&paths.lock)? else {
        log!("another daemon holds {}; exiting", paths.lock.display());
        return Ok(());
    };
    let lost = std::fs::read_to_string(&paths.live)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    std::fs::write(&paths.live, "0")?;
    std::fs::write(&paths.pid, std::process::id().to_string())?;
    match std::fs::remove_file(&paths.socket) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    log!(
        "daemon {} starting, pid {}, {lost} sessions lost since the last run",
        paths.instance,
        std::process::id()
    );
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let listener = tokio::net::UnixListener::bind(&paths.socket)?;
        std::fs::set_permissions(&paths.socket, std::fs::Permissions::from_mode(0o600))?;
        log!("listening on {}", paths.socket.display());
        Daemon::new(paths, lost).serve(listener).await
    })
}

/// Double fork + `setsid`: the daemon leaves the SSH session's process group
/// and terminal, ignores SIGHUP, and logs to its file. Returns `true` in the
/// daemon, `false` in the launching process (after the first child exited).
fn detach(paths: &Paths) -> io::Result<bool> {
    // Must run before any thread exists (no runtime yet).
    unsafe {
        match libc::fork() {
            -1 => return Err(io::Error::last_os_error()),
            0 => {}
            child => {
                let mut status = 0;
                libc::waitpid(child, &mut status, 0);
                return Ok(false);
            }
        }
        libc::setsid();
        match libc::fork() {
            -1 => libc::_exit(1),
            0 => {}
            _ => libc::_exit(0),
        }
        let login_umask = libc::umask(0o077);
        let _ = crate::session::SESSION_UMASK.set(login_umask);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }
    if let Some(home) = std::env::var_os("HOME") {
        std::env::set_current_dir(home)?;
    }
    let null = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/null")?;
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&paths.log)?;
    unsafe {
        libc::dup2(null.as_raw_fd(), 0);
        libc::dup2(null.as_raw_fd(), 1);
        libc::dup2(log.as_raw_fd(), 2);
    }
    Ok(true)
}

/// An exclusive `flock` held for the process lifetime, or `None` if
/// another process holds it.
pub fn try_lock(path: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(path)?;
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(Some(file));
    }
    let err = io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
        Ok(None)
    } else {
        Err(err)
    }
}

/// Instances of other versions whose daemon is running. Probed through the
/// pid file, never the lock: taking another instance's lock, even briefly,
/// could make that instance's starting daemon lose it and exit.
/// shortcut: a stale pid file whose pid was reused reads as running; the
/// report is informational only.
pub fn other_daemons(paths: &Paths) -> Vec<String> {
    let Ok(dirs) = std::fs::read_dir(paths.root.join("run")) else {
        return Vec::new();
    };
    let mut found: Vec<String> = dirs
        .flatten()
        .filter_map(|d| d.file_name().into_string().ok())
        .filter(|name| *name != paths.instance)
        .filter(|name| {
            let pid = std::fs::read_to_string(paths.root.join("run").join(name).join("daemon.pid"));
            pid.ok()
                .and_then(|p| p.trim().parse::<libc::pid_t>().ok())
                .is_some_and(alive)
        })
        .collect();
    found.sort();
    found
}

fn alive(pid: libc::pid_t) -> bool {
    pid > 0
        && (unsafe { libc::kill(pid, 0) } == 0
            || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_is_exclusive_and_released_on_drop() {
        let dir = test_dir("lock");
        let path = dir.join("daemon.lock");
        let first = try_lock(&path).unwrap().expect("first takes it");
        // flock is per open file description, so a second open conflicts.
        assert!(try_lock(&path).unwrap().is_none());
        drop(first);
        assert!(try_lock(&path).unwrap().is_some());
    }

    #[test]
    fn reports_other_running_instances() {
        let dir = test_dir("others");
        let me = Paths::new(&dir, "0.0.2-bbbb");
        let old = Paths::new(&dir, "0.0.1-aaaa");
        let stale = Paths::new(&dir, "0.0.0-cccc");
        for p in [&me, &old, &stale] {
            p.create().unwrap();
        }
        std::fs::write(&old.pid, std::process::id().to_string()).unwrap();
        let mut gone = std::process::Command::new("true").spawn().unwrap();
        let gone_pid = gone.id();
        gone.wait().unwrap();
        std::fs::write(&stale.pid, gone_pid.to_string()).unwrap();
        // The probe must not take (or block on) the instances' locks.
        let held = try_lock(&old.lock).unwrap().unwrap();
        assert_eq!(other_daemons(&me), vec!["0.0.1-aaaa".to_string()]);
        let free = try_lock(&stale.lock)
            .unwrap()
            .expect("probe left the lock free");
        drop((held, free));
    }

    pub(crate) fn test_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("divider-core-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
