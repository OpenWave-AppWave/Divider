//! Download and verify a package into a staging folder (feed.md "Fetch and
//! download"), and install a host package beside the others (cli.md step 4).

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::feed::{self, Location};
use super::fetch::{self, Fetched};
use super::{Release, UntrustedReason, UpdateError, join_path};

const PROGRESS_EVERY: Duration = Duration::from_millis(250);

/// Downloads every file of `release.package` into `staging` (resumable),
/// verifying each; `progress(done, total)` at most every 250 ms and once at
/// the end. Writes `staging/.complete` last.
pub fn download(
    release: &Release,
    staging: &Path,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), UpdateError> {
    let total = release.package.size();
    let needs_mb = total.div_ceil(1024 * 1024);
    let io_err = |e: io::Error| io_error(e, needs_mb);
    std::fs::create_dir_all(staging).map_err(io_err)?;
    let mut done = 0u64;
    let mut last = Instant::now();
    let mut fetched: HashMap<&str, PathBuf> = HashMap::new();
    for f in &release.package.files {
        let dest = join_path(staging, &f.path);
        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir).map_err(io_err)?;
        }
        if complete(&dest, f.size, &f.sha256) {
            done += f.size;
            fetched.insert(&f.url, dest);
            continue;
        }
        if let Some(src) = fetched.get(f.url.as_str()) {
            std::fs::copy(src, &dest).map_err(io_err)?;
            if !complete(&dest, f.size, &f.sha256) {
                let _ = std::fs::remove_file(&dest);
                return Err(UpdateError::Untrusted(UntrustedReason::Checksum {
                    path: f.path.clone(),
                }));
            }
            done += f.size;
            continue;
        }
        let from = feed::resolve(&release.base, &f.url).map_err(UpdateError::Untrusted)?;
        let part = part_of(&dest);
        if matches!(from, Location::Path(_)) {
            let _ = std::fs::remove_file(&part);
        }
        let before = done;
        let mut report = |n: u64| {
            if last.elapsed() >= PROGRESS_EVERY {
                last = Instant::now();
                progress((before + n).min(total), total);
            }
        };
        let outcome =
            fetch::file(&from, &part, f.size, release.https_only, &mut report).map_err(io_err)?;
        match outcome {
            Fetched::Done(sha) if sha == f.sha256 => {
                std::fs::rename(&part, &dest).map_err(io_err)?;
            }
            Fetched::Done(_) => {
                let _ = std::fs::remove_file(&part);
                return Err(UpdateError::Untrusted(UntrustedReason::Checksum {
                    path: f.path.clone(),
                }));
            }
            Fetched::TooLarge => {
                let _ = std::fs::remove_file(&part);
                return Err(UpdateError::Untrusted(UntrustedReason::Size {
                    path: f.path.clone(),
                }));
            }
            Fetched::Short(m) => {
                if matches!(from, Location::Path(_)) {
                    let _ = std::fs::remove_file(&part);
                }
                return Err(UpdateError::Unreachable(m));
            }
        }
        done += f.size;
        fetched.insert(&f.url, dest);
    }
    std::fs::write(staging.join(".complete"), b"").map_err(io_err)?;
    progress(total, total);
    Ok(())
}

fn part_of(dest: &Path) -> PathBuf {
    let mut s = dest.as_os_str().to_owned();
    s.push(".part");
    s.into()
}

/// `path` holds exactly `size` bytes hashing to `sha256`.
fn complete(path: &Path, size: u64, sha256: &str) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == size)
        && fetch::hash_file(path).is_ok_and(|h| h == sha256)
}

/// Disk-full errors carry the space needed; the rest their text.
pub(crate) fn io_error(e: io::Error, needs_mb: u64) -> UpdateError {
    if disk_full(&e) {
        UpdateError::DiskFull { needs_mb }
    } else {
        UpdateError::Io(e.to_string())
    }
}

fn disk_full(e: &io::Error) -> bool {
    if e.kind() == io::ErrorKind::StorageFull {
        return true;
    }
    #[cfg(unix)]
    let codes = [libc_enospc()];
    #[cfg(windows)]
    let codes = [112, 39]; // ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL
    #[cfg(not(any(unix, windows)))]
    let codes: [i32; 0] = [];
    e.raw_os_error().is_some_and(|c| codes.contains(&c))
}

#[cfg(unix)]
const fn libc_enospc() -> i32 {
    28 // ENOSPC on Linux and macOS
}

/// Installs a host package for `divider update`: download and verify into
/// `<root>/bin/.tmp.<pid>-update/`, rename to `<root>/bin/<id>/`; an
/// existing complete folder of that id (or a concurrent installer's) is
/// kept. `root` is the `.divider` folder. Returns the build's folder.
pub fn install_host(release: &Release, root: &Path) -> Result<PathBuf, UpdateError> {
    let bin = root.join("bin");
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = bin.join(format!(".tmp.{}-{n}-update", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let needs_mb = release.package.size().div_ceil(1024 * 1024);
    let io_err = |e: io::Error| io_error(e, needs_mb);
    let result = (|| {
        download(release, &tmp, &mut |_, _| {})?;
        let _ = std::fs::remove_file(tmp.join(".complete"));
        let id = host_id(release, &tmp).map_err(io_err)?;
        let main = feed::exe(&release.package.platform, "divider");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(tmp.join(&main), std::fs::Permissions::from_mode(0o755))
                .map_err(io_err)?;
        }
        let dest = bin.join(&id);
        if dest.join(&main).is_file() {
            let _ = std::fs::remove_dir_all(&tmp);
            return Ok(dest);
        }
        match std::fs::rename(&tmp, &dest) {
            Ok(()) => Ok(dest),
            // Another installer of the same build won.
            Err(_) if dest.join(&main).is_file() => {
                let _ = std::fs::remove_dir_all(&tmp);
                Ok(dest)
            }
            Err(e) => Err(io_err(e)),
        }
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    result
}

/// The bootstrap's install id of the downloaded package in `dir`: the
/// binary's hash, or on Windows the bundle's (spec 007).
fn host_id(release: &Release, dir: &Path) -> io::Result<String> {
    if let Some(id) = &release.id {
        return Ok(id.clone());
    }
    let mut bytes = Vec::new();
    for name in crate::bootstrap::WINDOWS_BUNDLE {
        bytes.extend(std::fs::read(dir.join(name))?);
    }
    use sha2::Digest;
    let sha = fetch::hex(&sha2::Sha256::digest(&bytes));
    Ok(crate::bootstrap::install_id(release.version(), &sha))
}
