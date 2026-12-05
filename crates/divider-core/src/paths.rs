//! Where the daemon keeps its files: `~/.divider/{bin,run,log,state}`
//! (`%USERPROFILE%\.divider` on Windows), and its local endpoint.
//!
//! Unix: the socket lives under the home directory, not `$XDG_RUNTIME_DIR`
//! (logind removes that at logout without linger) and not `/tmp` (tmpfiles
//! cleanup). Windows: the endpoint is a named pipe named after the user's
//! SID, the instance and the elevation level (specs/007
//! contracts/endpoint.md).

use std::io;
use std::path::{Path, PathBuf};

/// `sun_path` holds 108 bytes on Linux (104 on macOS) including the NUL.
#[cfg(target_os = "macos")]
const SUN_PATH_MAX: usize = 103;
#[cfg(all(unix, not(target_os = "macos")))]
const SUN_PATH_MAX: usize = 107;

#[derive(Debug, Clone)]
pub struct Paths {
    /// `<version>-<sha16>` of this binary; one daemon per user per instance
    /// (and per elevation level on Windows).
    pub instance: String,
    /// An elevated (administrator) Windows daemon: its own run directory,
    /// log and pipe. Always `false` on Unix.
    pub elevated: bool,
    pub root: PathBuf,
    pub run: PathBuf,
    pub lock: PathBuf,
    /// The endpoint: the Unix socket, or the named pipe on Windows.
    pub socket: PathBuf,
    pub pid: PathBuf,
    /// Count of running sessions, so the next daemon can report lost ones.
    pub live: PathBuf,
    pub log: PathBuf,
    /// Client state shared by every instance (spec 005 layouts).
    pub state: PathBuf,
}

/// The user's home: `HOME` on Unix, `USERPROFILE` on Windows.
pub fn home_dir() -> Option<PathBuf> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(name)
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

impl Paths {
    pub fn from_env() -> io::Result<Paths> {
        let home = home_dir().ok_or_else(|| {
            io::Error::other(if cfg!(windows) {
                "USERPROFILE is not set"
            } else {
                "HOME is not set"
            })
        })?;
        let paths = Self::new(&home.join(".divider"), &instance_id());
        #[cfg(windows)]
        let paths = paths.windows(&crate::ipc::user_sid()?, crate::ipc::elevated());
        Ok(paths)
    }

    /// The Unix layout of `instance` under `root`.
    pub fn new(root: &Path, instance: &str) -> Paths {
        let run = root.join("run").join(instance);
        Paths {
            instance: instance.to_owned(),
            elevated: false,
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

    /// The session history folder (spec 019): `history`, `history-admin` for
    /// an elevated Windows daemon.
    pub fn history(&self) -> PathBuf {
        self.root.join(if self.elevated {
            "history-admin"
        } else {
            "history"
        })
    }

    /// The Windows layout: the endpoint is the user's named pipe, and an
    /// elevated daemon gets its own run directory, lock, log and pipe, so it
    /// never shares anything with a normal one (FR-008).
    pub fn windows(self, sid: &str, elevated: bool) -> Paths {
        let name = if elevated {
            format!("{}-admin", self.instance)
        } else {
            self.instance.clone()
        };
        let run = self.root.join("run").join(&name);
        Paths {
            elevated,
            lock: run.join("daemon.lock"),
            socket: PathBuf::from(crate::ipc::pipe_name(sid, &name)),
            pid: run.join("daemon.pid"),
            live: run.join("sessions"),
            log: self.root.join("log").join(format!("daemon-{name}.log")),
            run,
            ..self
        }
    }

    /// The endpoint of another instance's daemon of this user, given its
    /// run directory name (spec 009 relays).
    pub fn endpoint_of(&self, run_name: &str) -> PathBuf {
        #[cfg(unix)]
        {
            self.root.join("run").join(run_name).join("d.sock")
        }
        #[cfg(windows)]
        {
            // `\\.\pipe\divider-<SID>-<own run name>` → the other's name.
            let own = self.run.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let pipe = self.socket.to_string_lossy();
            let prefix = pipe.strip_suffix(own).unwrap_or(&pipe);
            PathBuf::from(format!("{prefix}{run_name}"))
        }
    }

    /// Creates the private directories (mode 0700 on Unix; on Windows the
    /// profile's own ACL already admits only the user, SYSTEM and admins).
    pub fn create(&self) -> io::Result<()> {
        for dir in [&self.run, self.log.parent().expect("log dir")] {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
            builder.create(dir)?;
        }
        Ok(())
    }

    /// Fails with the fix when the socket path does not fit `sun_path`
    /// (pipe names have no such limit).
    pub fn check_socket_len(&self) -> io::Result<()> {
        #[cfg(unix)]
        {
            let len = self.socket.as_os_str().len();
            if len > SUN_PATH_MAX {
                return Err(io::Error::other(format!(
                    "socket path {} is {len} bytes, the limit is {SUN_PATH_MAX}; \
                     use an account with a shorter home directory path",
                    self.socket.display()
                )));
            }
        }
        Ok(())
    }
}

/// The install directory name (`~/.divider/bin/<version>-<sha16>/divider`)
/// when run from an install, else `<version>-dev`.
pub fn instance_id() -> String {
    let version = divider_proto::VERSION;
    std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.file_name()?.to_str()?.to_owned()))
        .filter(|dir| dir.starts_with(&format!("{version}-")))
        .unwrap_or_else(|| format!("{version}-dev"))
}

/// Whether `name` is an installed build's instance: `<version>-<16 hex>`.
pub fn valid_instance(name: &str) -> bool {
    let Some((version, sha)) = name.rsplit_once('-') else {
        return false;
    };
    sha.len() == 16 && sha.bytes().all(|b| b.is_ascii_hexdigit()) && version_of(version).is_some()
}

/// `1.2.3` → `[1, 2, 3]`; a pre-release suffix (`-rc1`) is ignored.
pub(crate) fn version_of(v: &str) -> Option<Vec<u64>> {
    let core = v.split('-').next()?;
    core.split('.').map(|p| p.parse().ok()).collect()
}

/// An executable `name` (with its `.exe` on Windows) in a directory of
/// `path` (a `PATH` value) other than those in `skip`.
pub fn on_path(path: &std::ffi::OsStr, name: &str, skip: &[&Path]) -> bool {
    std::env::split_paths(path)
        .filter(|dir| !dir.as_os_str().is_empty() && !skip.iter().any(|s| s == dir))
        .any(|dir| {
            std::fs::metadata(dir.join(name)).is_ok_and(|m| {
                #[cfg(unix)]
                let runnable =
                    std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0;
                #[cfg(not(unix))]
                let runnable = true;
                m.is_file() && runnable
            })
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
        assert!(!p.elevated);
        p.check_socket_len().unwrap();
        let long = Paths::new(
            &Path::new("/").join("x".repeat(90)),
            "0.0.1-0123456789abcdef",
        );
        let err = long.check_socket_len().unwrap_err().to_string();
        assert!(err.contains("limit"), "{err}");
    }

    #[test]
    fn windows_layout_keeps_elevated_daemons_apart() {
        let root = Path::new("/profiles/Jan Żółw/.divider");
        let sid = "S-1-5-21-1004336348-1177238915-682003330-1001";
        let base = Paths::new(root, "0.0.1-0123456789abcdef");
        let normal = base.clone().windows(sid, false);
        let admin = base.windows(sid, true);
        assert_eq!(
            normal.socket,
            Path::new(&format!(r"\\.\pipe\divider-{sid}-0.0.1-0123456789abcdef"))
        );
        assert_eq!(
            admin.socket,
            Path::new(&format!(
                r"\\.\pipe\divider-{sid}-0.0.1-0123456789abcdef-admin"
            ))
        );
        assert_eq!(normal.run, root.join("run/0.0.1-0123456789abcdef"));
        assert_eq!(admin.run, root.join("run/0.0.1-0123456789abcdef-admin"));
        assert_eq!(
            admin.log,
            root.join("log/daemon-0.0.1-0123456789abcdef-admin.log")
        );
        assert!(admin.elevated && !normal.elevated);
        // Same instance (version and binary), nothing else shared but state.
        assert_eq!(normal.instance, admin.instance);
        for (a, b) in [
            (&normal.socket, &admin.socket),
            (&normal.lock, &admin.lock),
            (&normal.pid, &admin.pid),
            (&normal.live, &admin.live),
            (&normal.log, &admin.log),
        ] {
            assert_ne!(a, b);
        }
        assert_eq!(normal.state, admin.state);
    }

    #[test]
    fn dev_build_instance() {
        assert_eq!(instance_id(), format!("{}-dev", divider_proto::VERSION));
    }
}
