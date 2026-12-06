//! Listening TCP sockets of the host, one module per platform (spec 018
//! contracts/detection.md "Scan"); `attribution` maps new ones to sessions.

use std::io;
use std::net::IpAddr;
use std::time::Duration;

use super::Listener;
use super::attribution::Ctx;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg_attr(not(windows), allow(dead_code))]
pub mod windows;

/// One listening socket as a scan sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Socket {
    pub address: IpAddr,
    pub port: u16,
    /// Socket owner (Linux).
    pub uid: Option<u32>,
    /// Identity across scans: the Linux inode, else a hash of (pid,
    /// address, port).
    pub id: u64,
    /// Owning process when the platform reports it (macOS, Windows).
    pub pid: Option<u32>,
    pub process: Option<String>,
}

/// Where sockets come from (a platform, or a fixture in tests).
pub trait Source: Send {
    /// Polling interval while watched.
    fn interval(&self) -> Duration;
    /// The system's ephemeral port range.
    fn ephemeral(&self) -> (u16, u16);
    fn scan(&mut self) -> io::Result<Vec<Socket>>;
    /// Owners (and pids, names) of sockets not seen before.
    fn attribute(&mut self, new: &mut [Listener], ctx: &Ctx);
}

/// Identity of a socket on platforms without inodes.
pub fn identity(pid: u32, address: IpAddr, port: u16) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (pid, address, port).hash(&mut h);
    h.finish()
}

/// This platform's source.
pub fn platform() -> Box<dyn Source> {
    #[cfg(target_os = "linux")]
    return Box::new(linux::Linux::detect());
    #[cfg(target_os = "macos")]
    return Box::new(macos::Mac::detect());
    #[cfg(windows)]
    return Box::new(windows::Win);
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    return Box::new(Unsupported);
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
struct Unsupported;

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
impl Source for Unsupported {
    fn interval(&self) -> Duration {
        Duration::from_secs(2)
    }
    fn ephemeral(&self) -> (u16, u16) {
        (49152, 65535)
    }
    fn scan(&mut self) -> io::Result<Vec<Socket>> {
        Err(io::Error::other(
            "listing ports is not supported on this system",
        ))
    }
    fn attribute(&mut self, new: &mut [Listener], _: &Ctx) {
        for l in new {
            l.owner = super::Owner::Foreign;
        }
    }
}

/// A fixture's sockets, changeable by the test while the table runs.
#[cfg(any(test, feature = "testkit"))]
pub type FixtureSockets = std::sync::Arc<std::sync::Mutex<io::Result<Vec<(Socket, super::Owner)>>>>;

/// Fixed sockets with fixed owners (tests).
#[cfg(any(test, feature = "testkit"))]
pub struct Fixture {
    pub sockets: FixtureSockets,
    pub delay: Duration,
    pub scans: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[cfg(any(test, feature = "testkit"))]
impl Source for Fixture {
    fn interval(&self) -> Duration {
        Duration::from_millis(100)
    }
    fn ephemeral(&self) -> (u16, u16) {
        (32768, 60999)
    }
    fn scan(&mut self) -> io::Result<Vec<Socket>> {
        self.scans
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        std::thread::sleep(self.delay);
        match &*self.sockets.lock().unwrap() {
            Ok(v) => Ok(v.iter().map(|(s, _)| s.clone()).collect()),
            Err(e) => Err(io::Error::new(e.kind(), e.to_string())),
        }
    }
    fn attribute(&mut self, new: &mut [Listener], _: &Ctx) {
        let all = self.sockets.lock().unwrap();
        for l in new {
            if let Ok(v) = &*all
                && let Some((s, o)) = v.iter().find(|(s, _)| s.id == l.id)
            {
                l.owner = *o;
                l.pid = s.pid;
                l.process = s.process.clone();
            }
        }
    }
}
