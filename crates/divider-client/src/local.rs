//! The local transport (specs/006-local-host/contracts/transports.md):
//! `sh -s` on this machine runs the same bootstrap as a server, so the local
//! daemon gets spec 002's exact-version install, instance and locking.

use std::io;
use std::process::Stdio;

use tokio::process::{Child, Command};

use crate::Error;
use crate::ssh::StderrTail;

/// Tells `divider proxy` that its daemon serves this computer's own clients
/// (it then gets its own systemd scope).
pub(crate) const LOCAL_ENV: &str = "DIVIDER_LOCAL_HOST";

pub(crate) fn spawn() -> Result<(Child, StderrTail), Error> {
    if cfg!(windows) {
        return Err(windows_unsupported());
    }
    let mut cmd = Command::new("sh");
    cmd.arg("-s")
        .env(LOCAL_ENV, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) {
        cmd.current_dir(home);
    }
    let mut child = cmd.spawn().map_err(|e| {
        Error::Io(io::Error::new(
            e.kind(),
            format!("local: cannot run sh: {e}"),
        ))
    })?;
    let tail = StderrTail::capture(&mut child);
    Ok((child, tail))
}

/// Native Windows sessions are spec 007; until then point at WSL.
fn windows_unsupported() -> Error {
    let distros = crate::wsl::wsl_distros().unwrap_or_default();
    let hint = if distros.is_empty() {
        "install a WSL distro and use wsl:<name>".to_owned()
    } else {
        let names: Vec<String> = distros.iter().map(|d| format!("wsl:{d}")).collect();
        format!("use a WSL distro: {}", names.join(", "))
    };
    Error::Io(io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "this computer has no Divider daemon on Windows yet (native Windows sessions come later); {hint}"
        ),
    ))
}
