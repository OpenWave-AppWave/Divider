//! `dividerd`: the per-user daemon that owns terminal sessions on a host,
//! and the `proxy` that bridges an SSH session's stdio to it.
#![cfg(unix)]

pub mod daemon;
pub mod paths;
pub mod proxy;
pub mod ring;
pub mod server;
pub mod session;
pub mod vt;

#[cfg(any(test, feature = "testkit"))]
pub mod testkit;

/// Where sessions send encoded frames for one client connection.
pub type Outbox = tokio::sync::mpsc::UnboundedSender<(divider_proto::Priority, Vec<u8>)>;

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// A timestamped line on stderr, which the detached daemon points at its
/// log file (`~/.divider/log/daemon-<instance>.log`).
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        eprintln!("{} [{}] {}", $crate::now_ms(), std::process::id(), format_args!($($arg)*))
    };
}
