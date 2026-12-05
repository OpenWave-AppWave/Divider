//! Free space of the history folder's filesystem (cached 5 s, injectable for
//! tests) and the indexer thread's low priority (research R7, R13).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Below this, history pauses; at or above [`RESUME_BYTES`] it resumes.
pub const PAUSE_BYTES: u64 = 1 << 30;
pub const RESUME_BYTES: u64 = 3 << 29;
const CACHE: Duration = Duration::from_secs(5);

/// Free space with the guard's hysteresis.
pub struct Guard {
    dir: PathBuf,
    /// Tests: the free space every check sees.
    fixed: Mutex<Option<u64>>,
    cached: Mutex<Option<(Instant, u64)>>,
    paused: Mutex<bool>,
}

impl Guard {
    pub fn new(dir: PathBuf) -> Guard {
        Guard {
            dir,
            // Tests of dependent crates run real daemons (spec 015 rule).
            #[cfg(feature = "testkit")]
            fixed: Mutex::new(
                std::env::var("DIVIDER_TEST_FREE_SPACE")
                    .ok()
                    .and_then(|v| v.parse().ok()),
            ),
            #[cfg(not(feature = "testkit"))]
            fixed: Mutex::new(None),
            cached: Mutex::new(None),
            paused: Mutex::new(false),
        }
    }

    /// Tests: replaces the probe (`None` = the real filesystem).
    pub fn set_free(&self, bytes: Option<u64>) {
        *self.fixed.lock().expect("free") = bytes;
        *self.cached.lock().expect("cached") = None;
    }

    pub fn free_bytes(&self) -> u64 {
        if let Some(b) = *self.fixed.lock().expect("free") {
            return b;
        }
        let mut cached = self.cached.lock().expect("cached");
        if let Some((at, b)) = *cached
            && at.elapsed() < CACHE
        {
            return b;
        }
        let b = free_bytes(&self.dir).unwrap_or(u64::MAX);
        *cached = Some((Instant::now(), b));
        b
    }

    /// Whether history is paused now (updates the hysteresis state).
    pub fn paused(&self) -> bool {
        let free = self.free_bytes();
        let mut p = self.paused.lock().expect("paused");
        if *p && free >= RESUME_BYTES {
            *p = false;
        } else if !*p && free < PAUSE_BYTES {
            *p = true;
        }
        *p
    }
}

/// Free bytes of the filesystem holding `path` (`statvfs` /
/// `GetDiskFreeSpaceExW`).
pub fn free_bytes(path: &Path) -> std::io::Result<u64> {
    crate::fs::platform::free_space(path)
}

/// Lowers the calling thread's priority (Linux: nice 10 for this thread;
/// macOS: utility QoS; Windows: below normal).
pub fn lower_thread_priority() {
    #[cfg(target_os = "linux")]
    // SAFETY: plain syscalls on the calling thread.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 10);
    }
    #[cfg(target_os = "macos")]
    // SAFETY: sets the calling thread's QoS class.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
    #[cfg(windows)]
    // SAFETY: the pseudo handle of the calling thread.
    unsafe {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guard_pauses_below_1_gib_and_resumes_at_1_5() {
        let g = Guard::new(PathBuf::from("."));
        g.set_free(Some(2 << 30));
        assert!(!g.paused());
        g.set_free(Some(PAUSE_BYTES - 1));
        assert!(g.paused());
        g.set_free(Some(PAUSE_BYTES + 10));
        assert!(g.paused(), "hysteresis");
        g.set_free(Some(RESUME_BYTES));
        assert!(!g.paused());
    }
}
