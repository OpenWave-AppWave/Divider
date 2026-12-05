//! Host memory hygiene for key values (spec 010 research R9): no core dumps
//! and no same-user ptrace on Linux, no core dumps on macOS, best-effort
//! `mlock` of secret buffers. Raises the bar; same-user attackers stay out of
//! scope (FR-021).

#[cfg(unix)]
use std::sync::atomic::{AtomicBool, Ordering};

/// Called at daemon start and again after a handover exec (`execve` resets
/// the dumpable flag).
pub fn harden() {
    #[cfg(target_os = "linux")]
    {
        // SAFETY: plain prctl call without pointers.
        if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
            crate::log!(
                "cannot make the daemon non-dumpable: {}",
                std::io::Error::last_os_error()
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        let none = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: `none` is a valid rlimit.
        if unsafe { libc::setrlimit(libc::RLIMIT_CORE, &none) } != 0 {
            crate::log!(
                "cannot disable core dumps: {}",
                std::io::Error::last_os_error()
            );
        }
    }
}

#[cfg(unix)]
static MLOCK_FAILED: AtomicBool = AtomicBool::new(false);

/// Keeps `bytes` out of swap where the platform allows; a failure is logged
/// once, without data.
pub fn lock(bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    #[cfg(unix)]
    {
        // SAFETY: the range is a live allocation of `bytes.len()` bytes.
        let r = unsafe { libc::mlock(bytes.as_ptr().cast(), bytes.len()) };
        if r != 0 && !MLOCK_FAILED.swap(true, Ordering::Relaxed) {
            crate::log!(
                "cannot lock key memory (it may reach swap): {}",
                std::io::Error::last_os_error()
            );
        }
    }
    #[cfg(not(unix))]
    let _ = bytes;
}

/// Undoes [`lock`] before the buffer is freed.
pub fn unlock(bytes: &[u8]) {
    #[cfg(unix)]
    if !bytes.is_empty() {
        // SAFETY: as in `lock`.
        unsafe { libc::munlock(bytes.as_ptr().cast(), bytes.len()) };
    }
    #[cfg(not(unix))]
    let _ = bytes;
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    #[test]
    fn harden_makes_the_process_non_dumpable() {
        // In a forked child, so the test process stays debuggable.
        // SAFETY: the child only calls async-signal-safe-enough code and exits.
        let pid = unsafe { libc::fork() };
        if pid == 0 {
            super::harden();
            let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
            let dumpable = unsafe { libc::prctl(libc::PR_GET_DUMPABLE, 0, 0, 0, 0) };
            let ok = dumpable == 0 && !status.is_empty();
            unsafe { libc::_exit(if ok { 0 } else { 1 }) };
        }
        let mut status = 0;
        // SAFETY: waiting for our own child.
        unsafe { libc::waitpid(pid, &mut status, 0) };
        assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0);
    }
}
