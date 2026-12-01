//! The local transport. macOS/Linux: `sh -s` on this machine runs the same
//! bootstrap as a server (specs/006-local-host/contracts/transports.md).
//! Windows: the client installs the bundle itself and runs its `divider.exe
//! proxy --stdio` (specs/007-windows-host/contracts/bootstrap-windows.md).
//! Either way the local daemon gets spec 002's exact-version install,
//! instance and locking.

use std::io;
#[cfg(any(windows, test))]
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::{Child, Command};

use crate::Error;
#[cfg(any(windows, test))]
use crate::bootstrap::HostBinary;
use crate::ssh::StderrTail;

/// Tells `divider proxy` that its daemon serves this computer's own clients
/// (it then gets its own systemd scope).
pub(crate) const LOCAL_ENV: &str = "DIVIDER_LOCAL_HOST";

pub(crate) fn spawn() -> Result<(Child, StderrTail), Error> {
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

/// Writes a bundle's files to `<root>/bin/<id>/` unless its binary is
/// already there: through a temporary directory renamed into place, so no
/// one sees a partial install and concurrent installers end with the same
/// files. Returns the binary's path and whether this call installed it.
#[cfg(any(windows, test))]
pub(crate) fn install(root: &Path, bin: &HostBinary) -> io::Result<(PathBuf, bool)> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let first = bin
        .parts
        .first()
        .ok_or_else(|| io::Error::other("not a bundle"))?;
    let bins = root.join("bin");
    let dir = bins.join(&bin.id);
    let exe = dir.join(&first.0);
    if exe.exists() {
        return Ok((exe, false));
    }
    std::fs::create_dir_all(&bins)?;
    let tmp = bins.join(format!(
        ".tmp.{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    // Written from the bytes read for hashing, not copied: a browser's
    // Mark-of-the-Web stream on the downloaded files does not follow.
    let written = std::fs::create_dir(&tmp)
        .and_then(|()| {
            bin.files()
                .try_for_each(|(name, bytes)| std::fs::write(tmp.join(name), bytes))
        })
        .and_then(|()| std::fs::rename(&tmp, &dir));
    match written {
        Ok(()) => Ok((exe, true)),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            // A concurrent installer won the rename.
            if exe.exists() {
                Ok((exe, false))
            } else {
                Err(e)
            }
        }
    }
}

/// `local` on Windows: installs this machine's bundle into
/// `%USERPROFILE%\.divider\bin\<id>\` and runs its proxy, which starts the
/// daemon if needed; ready at `DIVIDER1 PROXY`.
#[cfg(windows)]
pub(crate) async fn dial(host_binaries: Option<&Path>) -> Result<crate::Dialed, Error> {
    use std::time::Duration;
    use tokio::io::BufReader;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const LIMIT: Duration = Duration::from_secs(30);
    let platform = crate::bootstrap::local_platform().ok_or_else(|| {
        Error::Io(io::Error::new(
            io::ErrorKind::Unsupported,
            "local: this Windows architecture has no Divider build",
        ))
    })?;
    let bin = crate::bootstrap::find_host_binary(host_binaries, platform)?;
    let home = std::env::var_os("USERPROFILE")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| Error::Io(io::Error::other("local: USERPROFILE is not set")))?;
    let (exe, transferred) = install(&home.join(".divider"), &bin).map_err(|e| {
        Error::Io(io::Error::new(
            e.kind(),
            format!("local: cannot install {}: {e}", bin.id),
        ))
    })?;
    let mut cmd = Command::new(&exe);
    cmd.args(["proxy", "--stdio"])
        .env(LOCAL_ENV, "1")
        .current_dir(&home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().map_err(|e| {
        Error::Io(io::Error::new(
            e.kind(),
            format!("local: cannot run {}: {e}", exe.display()),
        ))
    })?;
    let stderr = StderrTail::capture(&mut child);
    let wr = child.stdin.take().expect("piped stdin");
    let mut rd = BufReader::new(child.stdout.take().expect("piped stdout"));
    match tokio::time::timeout(LIMIT, crate::bootstrap::expect(&mut rd, &["PROXY"])).await {
        Ok(Ok(_)) => Ok((
            Box::new(rd),
            Box::new(wr),
            Some(child),
            Some(crate::ConnectReport {
                platform: bin.platform.to_owned(),
                install_id: bin.id.clone(),
                transferred,
                kills_at_logout: false,
                linger_enabled: false,
            }),
        )),
        Ok(Err(Error::Disconnected | Error::Io(_))) => {
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            let why = stderr.text();
            Err(Error::Io(io::Error::other(if why.is_empty() {
                format!("local: {} ended during start", exe.display())
            } else {
                format!("local: {why}")
            })))
        }
        Ok(Err(e)) => Err(e),
        Err(_) => {
            let _ = child.start_kill();
            Err(Error::Io(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "local: the daemon did not answer within {} s",
                    LIMIT.as_secs()
                ),
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake Windows bundle in a directory of its own: the two tests run
    /// in parallel, and a shared directory let one delete the other's.
    fn bundle(name: &str) -> HostBinary {
        let dir = std::env::temp_dir().join(format!(
            "divider-local-src-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let hosts = dir.join("divider-hosts").join("windows-x86_64");
        std::fs::create_dir_all(&hosts).unwrap();
        std::fs::write(hosts.join("divider.exe"), b"EXE").unwrap();
        std::fs::write(hosts.join("conpty.dll"), b"DLL").unwrap();
        std::fs::write(hosts.join("OpenConsole.exe"), b"HOST").unwrap();
        crate::bootstrap::find_host_binary(Some(&dir.join("divider-hosts")), "windows-x86_64")
            .unwrap()
    }

    #[test]
    fn installs_the_bundle_once_and_atomically() {
        let root = std::env::temp_dir().join(format!(
            "divider-local-Jan Żółw-{}/.divider",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let bin = bundle("once");
        let (exe, fresh) = install(&root, &bin).unwrap();
        assert!(fresh);
        assert_eq!(exe, root.join("bin").join(&bin.id).join("divider.exe"));
        let dir = exe.parent().unwrap();
        assert_eq!(std::fs::read(dir.join("conpty.dll")).unwrap(), b"DLL");
        assert_eq!(std::fs::read(dir.join("OpenConsole.exe")).unwrap(), b"HOST");
        assert_eq!(std::fs::read(&exe).unwrap(), b"EXE");
        // Present: nothing written again, no temporary directory left.
        let (again, fresh) = install(&root, &bin).unwrap();
        assert!(!fresh && again == exe);
        let names: Vec<_> = std::fs::read_dir(root.join("bin"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, [bin.id.as_str()]);
    }

    #[test]
    fn concurrent_installers_agree() {
        let root = std::env::temp_dir().join(format!("divider-local-race-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let bin = std::sync::Arc::new(bundle("concurrent"));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let (root, bin) = (root.clone(), bin.clone());
                std::thread::spawn(move || install(&root, &bin).unwrap())
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert!(results.iter().all(|(exe, _)| exe == &results[0].0));
        assert!(results.iter().filter(|(_, fresh)| *fresh).count() >= 1);
        assert_eq!(std::fs::read(&results[0].0).unwrap(), b"EXE");
        assert_eq!(std::fs::read_dir(root.join("bin")).unwrap().count(), 1);
    }
}
