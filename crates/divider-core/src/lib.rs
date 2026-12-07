//! `dividerd`: the per-user daemon that owns terminal sessions on a host,
//! and the `proxy` that bridges an SSH session's stdio to it. Unix and
//! Windows (spec 007); each platform difference lives in one module:
//! `ipc` (endpoint), `daemon` (lock, detach), `session::terminator`
//! (process tree), `status::fg` (process table), `conpty` (Windows PTY),
//! `session::pty` and `handover` (moving sessions to a new build, Unix);
//! `relay` shows other running daemons' sessions (spec 009).

pub mod changes;
pub mod conpty;
pub mod daemon;
pub mod fs;
#[cfg(unix)]
pub mod handover;
pub mod history;
pub mod hostlink;
pub mod ipc;
pub mod layout;
pub mod lsp;
pub mod media;
pub mod paste;
pub mod paths;
pub mod ports;
pub mod proxy;
pub mod prune;
pub mod relay;
pub mod ring;
pub mod serve;
pub mod server;
pub mod session;
pub mod settings;
pub mod status;
pub mod streams;
pub mod task;
pub mod upload;
pub mod usage;
pub mod vault;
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

/// The owner's Divider config directory: `$XDG_CONFIG_HOME/divider`, else
/// `~/.config/divider` (ADR-007). Read only, never written.
pub fn config_dir() -> Option<std::path::PathBuf> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute());
    let base = xdg.or_else(|| paths::home_dir().map(|h| h.join(".config")))?;
    Some(base.join("divider"))
}

/// A timestamped line on stderr, which the detached daemon points at its
/// log file (`~/.divider/log/daemon-<instance>.log`).
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        eprintln!("{} [{}] {}", $crate::now_ms(), std::process::id(), format_args!($($arg)*))
    };
}
