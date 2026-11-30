//! FR-012 (research R11): inside a Divider session, where `$PATH` is the
//! user's interactive one, keep `~/.local/bin/divider` and `dv` pointing at
//! the daemon's binary when that directory is on `PATH`; otherwise say once
//! how to get `divider` outside sessions. Shell startup files are never
//! edited; files that are not Divider's links are never touched.

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Called on every CLI start; does nothing outside sessions.
pub fn ensure() {
    let (Some(home), Some(socket)) = (std::env::var_os("HOME"), std::env::var_os("DIVIDER_SOCKET"))
    else {
        return;
    };
    if std::env::var_os("DIVIDER_SESSION").is_none() || home.is_empty() {
        return;
    }
    let home = PathBuf::from(home);
    // The daemon links its own binary as `run/<instance>/bin/divider`.
    let Some(target) = Path::new(&socket)
        .parent()
        .and_then(|run| std::fs::read_link(run.join("bin/divider")).ok())
        .or_else(|| std::env::current_exe().ok())
    else {
        return;
    };
    let path = std::env::var_os("PATH").unwrap_or_default();
    match link(&home, &target, &path) {
        Ok(true) => {}
        Ok(false) => {
            let marker = home.join(".divider/path-hint");
            if !marker.exists() && std::fs::write(&marker, "").is_ok() {
                crate::term::note(&format!(
                    "divider: ~/.local/bin is not on your PATH, so `divider` and `dv` work only inside \
                     Divider sessions; add ~/.local/bin to PATH, or run {}",
                    target.display()
                ));
            }
        }
        Err(e) => crate::term::note(&format!("divider: cannot link into ~/.local/bin: {e}")),
    }
}

/// Links `divider` and `dv` in `~/.local/bin` to `target`; `false` when that
/// directory is not on `path`.
fn link(home: &Path, target: &Path, path: &OsStr) -> std::io::Result<bool> {
    let local = home.join(".local/bin");
    if !std::env::split_paths(path).any(|d| d == local) {
        return Ok(false);
    }
    let ours = home.join(".divider");
    // Our own `bin` directories and `~/.local/bin` do not count as another `dv`.
    let mine: Vec<PathBuf> = std::env::split_paths(path)
        .filter(|d| d.starts_with(&ours))
        .chain([local.clone()])
        .collect();
    let skip: Vec<&Path> = mine.iter().map(PathBuf::as_path).collect();
    for name in ["divider", "dv"] {
        let at = local.join(name);
        match std::fs::symlink_metadata(&at) {
            Err(e) if e.kind() == ErrorKind::NotFound => {
                // Another program's `dv` (darrenburns/dv) keeps its name.
                if name == "dv" && divider_core::paths::on_path(path, "dv", &skip) {
                    continue;
                }
                std::fs::create_dir_all(&local)?;
                std::os::unix::fs::symlink(target, &at)?;
            }
            Err(e) => return Err(e),
            Ok(m) if m.file_type().is_symlink() => {
                let current = std::fs::read_link(&at)?;
                if current != target && current.starts_with(&ours) {
                    std::fs::remove_file(&at)?;
                    std::os::unix::fs::symlink(target, &at)?;
                }
            }
            Ok(_) => {}
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exe(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn links_only_when_on_path_and_never_over_foreign_files() {
        let home = std::env::temp_dir().join(format!("divider-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let local = home.join(".local/bin");
        let target = home.join(".divider/bin/v2/divider");
        exe(&target);
        let path_with = std::env::join_paths([local.clone(), PathBuf::from("/usr/bin")]).unwrap();
        // Not on PATH: nothing written.
        assert!(!link(&home, &target, OsStr::new("/usr/bin")).unwrap());
        assert!(!local.exists());
        // On PATH: both links.
        assert!(link(&home, &target, &path_with).unwrap());
        assert_eq!(std::fs::read_link(local.join("divider")).unwrap(), target);
        assert_eq!(std::fs::read_link(local.join("dv")).unwrap(), target);
        // A stale link of ours is refreshed; a foreign file is kept.
        let newer = home.join(".divider/bin/v3/divider");
        exe(&newer);
        std::fs::remove_file(local.join("dv")).unwrap();
        std::fs::write(local.join("dv"), "someone else's").unwrap();
        assert!(link(&home, &newer, &path_with).unwrap());
        assert_eq!(std::fs::read_link(local.join("divider")).unwrap(), newer);
        assert_eq!(
            std::fs::read_to_string(local.join("dv")).unwrap(),
            "someone else's"
        );
        // Another `dv` elsewhere on PATH: ours is not created.
        std::fs::remove_file(local.join("dv")).unwrap();
        let other = home.join("other");
        exe(&other.join("dv"));
        let path_other = std::env::join_paths([local.clone(), other]).unwrap();
        assert!(link(&home, &newer, &path_other).unwrap());
        assert!(std::fs::symlink_metadata(local.join("dv")).is_err());
        std::fs::remove_dir_all(&home).unwrap();
    }
}
