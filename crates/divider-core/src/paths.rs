//! Where the daemon keeps its files: `~/.divider/{bin,run,log}`.
//!
//! The socket lives under the home directory, not `$XDG_RUNTIME_DIR` (logind
//! removes that at logout without linger) and not `/tmp` (tmpfiles cleanup).

use std::io;
use std::path::{Path, PathBuf};

/// `sun_path` holds 108 bytes on Linux (104 on macOS) including the NUL.
#[cfg(target_os = "macos")]
const SUN_PATH_MAX: usize = 103;
#[cfg(not(target_os = "macos"))]
const SUN_PATH_MAX: usize = 107;

#[derive(Debug, Clone)]
pub struct Paths {
    /// `<version>-<sha16>` of this binary; one daemon per user per instance.
    pub instance: String,
    pub root: PathBuf,
    pub run: PathBuf,
    pub lock: PathBuf,
    pub socket: PathBuf,
    pub pid: PathBuf,
    /// Count of running sessions, so the next daemon can report lost ones.
    pub live: PathBuf,
    pub log: PathBuf,
    /// Client state shared by every instance (spec 005 layouts).
    pub state: PathBuf,
}

impl Paths {
    pub fn from_env() -> io::Result<Paths> {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .ok_or_else(|| io::Error::other("HOME is not set"))?;
        Ok(Self::new(
            &PathBuf::from(home).join(".divider"),
            &instance_id(),
        ))
    }

    pub fn new(root: &Path, instance: &str) -> Paths {
        let run = root.join("run").join(instance);
        Paths {
            instance: instance.to_owned(),
            root: root.to_owned(),
            lock: run.join("daemon.lock"),
            socket: run.join("d.sock"),
            pid: run.join("daemon.pid"),
            live: run.join("sessions"),
            log: root.join("log").join(format!("daemon-{instance}.log")),
            state: root.join("state"),
            run,
        }
    }

    /// Creates the private directories (mode 0700).
    pub fn create(&self) -> io::Result<()> {
        use std::os::unix::fs::DirBuilderExt;
        for dir in [&self.run, self.log.parent().expect("log dir")] {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        Ok(())
    }

    /// Fails with the fix when the socket path does not fit `sun_path`.
    pub fn check_socket_len(&self) -> io::Result<()> {
        let len = self.socket.as_os_str().len();
        if len > SUN_PATH_MAX {
            return Err(io::Error::other(format!(
                "socket path {} is {len} bytes, the limit is {SUN_PATH_MAX}; \
                 use an account with a shorter home directory path",
                self.socket.display()
            )));
        }
        Ok(())
    }
}

/// The install directory name (`~/.divider/bin/<version>-<sha16>/divider`)
/// when run from an install, else `<version>-dev`.
pub fn instance_id() -> String {
    let version = env!("CARGO_PKG_VERSION");
    std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.file_name()?.to_str()?.to_owned()))
        .filter(|dir| dir.starts_with(&format!("{version}-")))
        .unwrap_or_else(|| format!("{version}-dev"))
}

/// An executable `name` in a directory of `path` (a `$PATH` value) other
/// than those in `skip`.
pub fn on_path(path: &std::ffi::OsStr, name: &str, skip: &[&Path]) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(path)
        .filter(|dir| !dir.as_os_str().is_empty() && !skip.iter().any(|s| s == dir))
        .any(|dir| {
            std::fs::metadata(dir.join(name))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_and_socket_limit() {
        let p = Paths::new(Path::new("/home/u/.divider"), "0.0.1-0123456789abcdef");
        assert_eq!(
            p.socket,
            Path::new("/home/u/.divider/run/0.0.1-0123456789abcdef/d.sock")
        );
        assert_eq!(
            p.log,
            Path::new("/home/u/.divider/log/daemon-0.0.1-0123456789abcdef.log")
        );
        p.check_socket_len().unwrap();
        let long = Paths::new(
            &Path::new("/").join("x".repeat(90)),
            "0.0.1-0123456789abcdef",
        );
        let err = long.check_socket_len().unwrap_err().to_string();
        assert!(err.contains("limit"), "{err}");
    }

    #[test]
    fn dev_build_instance() {
        assert_eq!(instance_id(), format!("{}-dev", env!("CARGO_PKG_VERSION")));
    }
}
