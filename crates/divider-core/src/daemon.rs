//! Starting the daemon: detach from the starting client, take the
//! per-instance lock, bind the endpoint, serve. One detach per OS: double
//! fork on Unix, a re-spawn with breakaway flags on Windows (specs/007
//! contracts/endpoint.md).

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

use crate::log;
use crate::paths::Paths;
use crate::server::Daemon;

/// Old builds are cleaned up this long after a start or resume, then daily
/// (spec 013 contracts/host-cleanup.md).
const PRUNE_FIRST: std::time::Duration = std::time::Duration::from_secs(60);
const PRUNE_EVERY: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// `divider daemon`: detaches (unless `foreground`) and serves until killed.
/// Returns at once in the launching process. `hosts`: how to reach other
/// hosts (spec 011; the `divider` binary's SSH/WSL dialer).
pub fn run(foreground: bool, hosts: Option<crate::hostlink::HostAccess>) -> io::Result<()> {
    let paths = Paths::from_env()?;
    paths.check_socket_len()?;
    paths.create()?;
    if !foreground && !detach(&paths)? {
        return Ok(());
    }
    // Sessions must not hold the log (or a starter's pipes) open.
    #[cfg(windows)]
    crate::ipc::no_inherit_std_handles();
    let Some(lock) = try_lock(&paths.lock)? else {
        log!("another daemon holds {}; exiting", paths.lock.display());
        return Ok(());
    };
    crate::vault::harden::harden();
    let lost = std::fs::read_to_string(&paths.live)
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    std::fs::write(&paths.live, "0")?;
    std::fs::write(&paths.pid, std::process::id().to_string())?;
    log!(
        "daemon {} starting{}, pid {}, {lost} sessions lost since the last run",
        paths.instance,
        if paths.elevated { " (elevated)" } else { "" },
        std::process::id()
    );
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    crate::prune::schedule(paths.clone(), PRUNE_FIRST, PRUNE_EVERY);
    runtime.block_on(async {
        let listener = crate::ipc::Listener::bind(&paths)?;
        log!("listening on {}", paths.socket.display());
        let instance = paths.instance.clone();
        let daemon = Daemon::new(paths, lost);
        if let Some(h) = hosts {
            daemon.set_hosts(h);
        }
        daemon.hold_lock(&instance, lock);
        let served = daemon.clone().serve(vec![(instance, listener)]).await;
        daemon.vault.remove_files();
        served
    })?;
    // Only a retirement ends serving without an error (spec 013).
    std::process::exit(0)
}

/// `divider daemon --check-handover <fd>` (spec 009): run by the old
/// daemon before it executes this build.
#[cfg(unix)]
pub fn check_handover(fd: i32) -> io::Result<()> {
    crate::handover::check(fd)
}

/// `divider daemon --resume <fd>` (spec 009): this process was the
/// previous build's daemon; continue its sessions.
#[cfg(unix)]
pub fn resume(fd: i32, hosts: Option<crate::hostlink::HostAccess>) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let started = std::time::Instant::now();
    crate::vault::harden::harden();
    let mut bytes = crate::handover::read_memory(fd);
    drop(crate::handover::inherited(fd));
    let decoded = bytes
        .as_ref()
        .map_err(|e| io::Error::new(e.kind(), e.to_string()))
        .and_then(|b| crate::handover::decode(b));
    if let Ok(b) = &mut bytes {
        zeroize::Zeroize::zeroize(b);
    }
    let (mut header, saved) = decoded?;
    for fd in header.fds() {
        crate::session::pty::set_cloexec(fd, true)?;
    }
    let vault = header.vault.take();
    let paths = Paths::from_env()?;
    paths.create()?;
    // Log to this build's file from now on.
    if let Ok(log) = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(&paths.log)
    {
        // SAFETY: replaces stderr with the log file.
        unsafe { libc::dup2(log.as_raw_fd(), 2) };
    }
    if let Some(mask) = header.umask {
        let _ = crate::session::SESSION_UMASK.set(mask as libc::mode_t);
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let lock = loop {
        match try_lock(&paths.lock)? {
            Some(l) => break Some(l),
            None if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            None => {
                log!(
                    "another daemon holds {}; serving the handed-over endpoints only",
                    paths.lock.display()
                );
                break None;
            }
        }
    };
    std::fs::write(&paths.pid, std::process::id().to_string())?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    crate::prune::schedule(paths.clone(), PRUNE_FIRST, PRUNE_EVERY);
    runtime.block_on(async {
        let instance = paths.instance.clone();
        let mut listeners = Vec::new();
        for e in &header.endpoints {
            if let Some(fd) = e.listener {
                listeners.push((e.instance.clone(), crate::ipc::Listener::inherited(fd)?));
            }
        }
        if lock.is_some() {
            listeners.push((instance.clone(), crate::ipc::Listener::bind(&paths)?));
        }
        let daemon = Daemon::build(
            paths,
            header.lost_sessions,
            header.lineage.clone(),
            header.next_session,
        );
        if let Some(h) = hosts {
            daemon.set_hosts(h);
        }
        for e in &header.endpoints {
            if let Some(fd) = e.lock {
                daemon.hold_lock(&e.instance, crate::handover::inherited(fd));
            }
        }
        if let Some(lock) = lock {
            daemon.hold_lock(&instance, lock);
        }
        let from = header.from.clone();
        let pairs: Vec<_> = header.sessions.into_iter().zip(saved).collect();
        let finished: Vec<u64> = pairs
            .iter()
            .filter(|(s, _)| s.finalized)
            .map(|(s, _)| s.info.id)
            .collect();
        let count = pairs.len();
        let restored = crate::session::Session::restore_all(pairs, &daemon.status, &daemon.ended)?;
        daemon.adopt(restored);
        if let Some(v) = vault {
            daemon.vault.restore(v)?;
        }
        if let Some(h) = header.hosts.take() {
            daemon.links.restore(h);
        }
        // Helpers of a program that ended during the handover end too.
        for id in finished {
            let _ = daemon.ended.send(id);
        }
        log!(
            "daemon {instance} resumed {count} sessions from {from} in {} ms (serving {})",
            started.elapsed().as_millis(),
            crate::now_ms()
        );
        let served = daemon.clone().serve(listeners).await;
        daemon.vault.remove_files();
        served
    })?;
    std::process::exit(0)
}

/// Double fork + `setsid`: the daemon leaves the SSH session's process group
/// and terminal, ignores SIGHUP, and logs to its file. Returns `true` in the
/// daemon, `false` in the launching process (after the first child exited).
#[cfg(unix)]
fn detach(paths: &Paths) -> io::Result<bool> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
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
    if let Some(home) = crate::paths::home_dir() {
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

/// Windows has no fork: start `divider daemon --foreground` without a
/// window, in its own process group, out of the starter's job (sshd and
/// terminals kill their job's processes when they close), without any of
/// the starter's handles, logging to its file. Always `false`: the caller
/// is the launcher.
#[cfg(windows)]
fn detach(paths: &Paths) -> io::Result<bool> {
    use std::io::Write;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
    use windows_sys::Win32::System::Threading::{
        CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW,
    };
    crate::ipc::no_inherit_std_handles();
    let log = || {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&paths.log)
    };
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.args(["daemon", "--foreground"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log()?);
    if let Some(home) = crate::paths::home_dir() {
        cmd.current_dir(home);
    }
    let flags = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
    match cmd
        .creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
    {
        Ok(_) => {}
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {
            let _ = writeln!(
                log()?,
                "{} [{}] the starting job does not allow breakaway; the daemon ends with it",
                crate::now_ms(),
                std::process::id()
            );
            cmd.creation_flags(flags).stderr(log()?).spawn()?;
        }
        Err(e) => return Err(e),
    }
    Ok(false)
}

/// An exclusive lock held for the process lifetime (`flock` on Unix,
/// `LockFileEx` on Windows), or `None` if another process holds it.
pub fn try_lock(path: &Path) -> io::Result<Option<File>> {
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options.open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// Instances of other versions whose daemon is running. Probed through the
/// pid file, never the lock: taking another instance's lock, even briefly,
/// could make that instance's starting daemon lose it and exit. An
/// unelevated daemon does not see elevated ones (FR-008).
/// shortcut: a stale pid file whose pid was reused reads as running; the
/// report is informational only.
pub fn other_daemons(paths: &Paths) -> Vec<String> {
    let Ok(dirs) = std::fs::read_dir(paths.root.join("run")) else {
        return Vec::new();
    };
    let own = paths.run.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let mut found: Vec<String> = dirs
        .flatten()
        .filter_map(|d| d.file_name().into_string().ok())
        .filter(|name| name != own && (paths.elevated || !name.ends_with("-admin")))
        .filter(|name| {
            let pid = std::fs::read_to_string(paths.root.join("run").join(name).join("daemon.pid"));
            pid.ok()
                .and_then(|p| p.trim().parse::<u32>().ok())
                .is_some_and(alive)
        })
        .collect();
    found.sort();
    found
}

#[cfg(unix)]
pub(crate) fn alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    pid > 0
        && (unsafe { libc::kill(pid, 0) } == 0
            || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

#[cfg(windows)]
pub(crate) fn alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: OpenProcess returns a new handle or null; closed below.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(process, &raw mut code) != 0;
        CloseHandle(process);
        ok && code == STILL_ACTIVE as u32
    }
}

#[cfg(test)]
pub(crate) mod tests {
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

    #[cfg(unix)]
    #[test]
    fn reports_other_running_instances() {
        let dir = test_dir("others");
        let me = Paths::new(&dir, "0.0.2-bbbb");
        let old = Paths::new(&dir, "0.0.1-aaaa");
        let stale = Paths::new(&dir, "0.0.0-cccc");
        // An elevated daemon (Windows layout) is invisible to normal ones.
        let admin = Paths::new(&dir, "0.0.1-dddd").windows("S-1-5-21-1", true);
        for p in [&me, &old, &stale, &admin] {
            p.create().unwrap();
        }
        std::fs::write(&old.pid, std::process::id().to_string()).unwrap();
        std::fs::write(&admin.pid, std::process::id().to_string()).unwrap();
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
        // An elevated daemon sees the others (those running), never itself.
        assert_eq!(other_daemons(&admin), vec!["0.0.1-aaaa".to_string()]);
    }

    pub(crate) fn test_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("divider-core-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}
