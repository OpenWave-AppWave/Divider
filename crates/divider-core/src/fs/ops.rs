//! File management (spec 015 contracts/protocol.md): create, rename within
//! a folder, move into another folder, recursive permanent delete. Each
//! refuses existing destinations (by file identity, so a case-only rename
//! on a case-insensitive filesystem is allowed), invalid names, a folder
//! moved into itself, moves across filesystems and the home/root guard.

use std::io;
use std::path::{Path, PathBuf};

use divider_proto::fs::{CreateKind, Entry};
use divider_proto::rpc::{RpcError, code};
use serde_json::json;

use super::list::entry;
use super::path::{Platform, check_name, protected};
use super::platform::{identity, io_error, rename_noreplace};

fn invalid_path(message: impl Into<String>) -> RpcError {
    RpcError::new(code::FS_INVALID_PATH, message)
}

fn exists(path: &Path) -> RpcError {
    RpcError::new(
        code::FS_EXISTS,
        format!(
            "{} already exists in {}",
            path.file_name().unwrap_or_default().to_string_lossy(),
            path.parent().unwrap_or(path).display()
        ),
    )
    .with_data(json!({"path": path.to_string_lossy()}))
}

fn folder(dir: &Path) -> Result<(), RpcError> {
    match std::fs::metadata(dir) {
        Ok(m) if m.is_dir() => Ok(()),
        Ok(_) => Err(RpcError::new(
            code::FS_WRONG_KIND,
            format!("{} is not a folder", dir.display()),
        )),
        Err(e) => Err(io_error(&e, dir)),
    }
}

fn entry_of(path: &Path) -> Result<Entry, RpcError> {
    entry(path).map_err(|e| io_error(&e, path))
}

/// `fs.create`: an empty file (default mode) or a folder, never replacing.
pub fn create(dir: &Path, name: &str, kind: CreateKind) -> Result<Entry, RpcError> {
    check_name(name, Platform::HOST).map_err(invalid_path)?;
    folder(dir)?;
    let target = dir.join(name);
    let made = match kind {
        CreateKind::File => {
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                o.mode(0o666);
            }
            o.open(&target).map(drop)
        }
        CreateKind::Dir => std::fs::create_dir(&target),
    };
    match made {
        Ok(()) => entry_of(&target),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(exists(&target)),
        Err(e) => Err(io_error(&e, &target)),
    }
}

/// Moves `from` to `to` unless `to` exists as another file.
fn move_to(from: &Path, to: &Path) -> Result<Entry, RpcError> {
    if std::fs::symlink_metadata(to).is_ok() {
        let same = matches!(
            (identity(from, false), identity(to, false)),
            (Ok((a, _)), Ok((b, _))) if a == b
        );
        if !same {
            return Err(exists(to));
        }
        if from.file_name() == to.file_name() && from.parent() == to.parent() {
            return entry_of(to);
        }
        // The same file under another spelling (case-only rename).
        std::fs::rename(from, to).map_err(|e| io_error(&e, from))?;
        return entry_of(to);
    }
    match rename_noreplace(from, to) {
        Ok(()) => entry_of(to),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(exists(to)),
        Err(e) => Err(io_error(&e, from)),
    }
}

/// `fs.rename`: a new name in the same folder.
pub fn rename(path: &Path, name: &str) -> Result<Entry, RpcError> {
    check_name(name, Platform::HOST).map_err(invalid_path)?;
    std::fs::symlink_metadata(path).map_err(|e| io_error(&e, path))?;
    let parent = path
        .parent()
        .ok_or_else(|| invalid_path("cannot rename a root"))?;
    move_to(path, &parent.join(name))
}

/// `fs.move`: into folder `dir`, keeping the name.
pub fn move_into(path: &Path, dir: &Path) -> Result<Entry, RpcError> {
    let m = std::fs::symlink_metadata(path).map_err(|e| io_error(&e, path))?;
    folder(dir)?;
    let name = path
        .file_name()
        .ok_or_else(|| invalid_path("cannot move a root"))?;
    if m.is_dir() {
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if canon(dir).starts_with(canon(path)) {
            return Err(invalid_path(format!(
                "cannot move {} into itself",
                path.display()
            )));
        }
    }
    move_to(path, &dir.join(name))
}

/// Removes `p` (folders recursively, links never followed), counting
/// removed entries; the failing path on error.
fn remove(p: &Path, deleted: &mut u64) -> Result<(), (io::Error, PathBuf)> {
    let m = std::fs::symlink_metadata(p).map_err(|e| (e, p.to_path_buf()))?;
    let r = if m.is_dir() {
        for child in std::fs::read_dir(p).map_err(|e| (e, p.to_path_buf()))? {
            let child = child.map_err(|e| (e, p.to_path_buf()))?;
            remove(&child.path(), deleted)?;
        }
        std::fs::remove_dir(p)
    } else {
        #[cfg(windows)]
        {
            use std::os::windows::fs::FileTypeExt;
            if m.file_type().is_symlink_dir() {
                std::fs::remove_dir(p)
            } else {
                std::fs::remove_file(p)
            }
        }
        #[cfg(unix)]
        std::fs::remove_file(p)
    };
    r.map_err(|e| (e, p.to_path_buf()))?;
    *deleted += 1;
    Ok(())
}

/// `fs.delete`: permanent; refuses the home, its ancestors and roots.
pub fn delete(path: &Path, home: &Path) -> Result<u64, RpcError> {
    std::fs::symlink_metadata(path).map_err(|e| io_error(&e, path))?;
    if protected(path, home) {
        return Err(invalid_path(format!(
            "{} is the home folder, one of its parents or a filesystem root; it cannot be deleted",
            path.display()
        )));
    }
    let mut deleted = 0;
    remove(path, &mut deleted).map_err(|(e, failed)| {
        io_error(&e, &failed).with_data(json!({
            "deleted": deleted,
            "failed": failed.to_string_lossy(),
        }))
    })?;
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(name: &str) -> PathBuf {
        let d = crate::fs::test_dir(name);
        std::fs::create_dir_all(d.join("a/b")).unwrap();
        std::fs::write(d.join("a/f.txt"), "x").unwrap();
        std::fs::write(d.join("a/b/g.txt"), "y").unwrap();
        d
    }

    #[test]
    fn create_refusals() {
        let r = d("ops-create");
        let e = create(&r, "new.txt", CreateKind::File).unwrap();
        assert_eq!(e.size, 0);
        #[cfg(unix)]
        assert_eq!(
            e.mode.unwrap() & 0o777,
            0o666 & !super::super::platform::umask()
        );
        create(&r, "dir", CreateKind::Dir).unwrap();
        let x = create(&r, "new.txt", CreateKind::Dir).unwrap_err();
        assert_eq!(x.code, code::FS_EXISTS);
        assert_eq!(
            x.data.unwrap()["path"],
            r.join("new.txt").to_string_lossy().as_ref()
        );
        assert_eq!(
            create(&r, "a/b", CreateKind::File).unwrap_err().code,
            code::FS_INVALID_PATH
        );
        assert_eq!(
            create(&r, "..", CreateKind::File).unwrap_err().code,
            code::FS_INVALID_PATH
        );
        let nf = create(&r.join("missing"), "x", CreateKind::File).unwrap_err();
        assert_eq!(nf.code, code::FS_NOT_FOUND);
        let wk = create(&r.join("new.txt"), "x", CreateKind::File).unwrap_err();
        assert_eq!(wk.code, code::FS_WRONG_KIND);
    }

    #[test]
    fn rename_and_move() {
        let r = d("ops-move");
        let e = rename(&r.join("a/f.txt"), "h.txt").unwrap();
        assert_eq!(e.name, "h.txt");
        std::fs::write(r.join("a/other"), "").unwrap();
        let x = rename(&r.join("a/h.txt"), "other").unwrap_err();
        assert_eq!(x.code, code::FS_EXISTS);
        assert_eq!(
            rename(&r.join("a/nope"), "z").unwrap_err().code,
            code::FS_NOT_FOUND
        );
        // Same name: nothing to do, not "exists".
        rename(&r.join("a/h.txt"), "h.txt").unwrap();
        let m = move_into(&r.join("a/h.txt"), &r.join("a/b")).unwrap();
        assert_eq!(m.path, r.join("a/b/h.txt").to_string_lossy());
        let into = move_into(&r.join("a"), &r.join("a/b")).unwrap_err();
        assert_eq!(into.code, code::FS_INVALID_PATH);
        let itself = move_into(&r.join("a"), &r.join("a")).unwrap_err();
        assert_eq!(itself.code, code::FS_INVALID_PATH);
        std::fs::write(r.join("h.txt"), "").unwrap();
        let ex = move_into(&r.join("h.txt"), &r.join("a/b")).unwrap_err();
        assert_eq!(ex.code, code::FS_EXISTS);
        let wk = move_into(&r.join("h.txt"), &r.join("a/other")).unwrap_err();
        assert_eq!(wk.code, code::FS_WRONG_KIND);
    }

    /// Case-only rename where the filesystem folds case (skipped elsewhere).
    #[test]
    fn case_only_rename_when_case_insensitive() {
        let r = d("ops-case");
        std::fs::write(r.join("Readme"), "x").unwrap();
        if !r.join("README").exists() {
            return; // case-sensitive filesystem
        }
        let e = rename(&r.join("Readme"), "README").unwrap();
        assert_eq!(e.name, "README");
    }

    #[test]
    fn delete_recursive_guarded() {
        let r = d("ops-delete");
        let home = r.join("home");
        std::fs::create_dir_all(home.join("x")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&home, r.join("a/link-to-home")).unwrap();
        // 5 entries: a, a/f.txt, a/b, a/b/g.txt, the link (not followed).
        let n = delete(&r.join("a"), &home).unwrap();
        assert_eq!(n, if cfg!(unix) { 5 } else { 4 });
        assert!(home.join("x").exists(), "link not followed");
        assert_eq!(
            delete(&r.join("a"), &home).unwrap_err().code,
            code::FS_NOT_FOUND
        );
        for p in [home.clone(), r.clone(), PathBuf::from("/")] {
            assert_eq!(
                delete(&p, &home).unwrap_err().code,
                code::FS_INVALID_PATH,
                "{p:?}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn delete_stops_at_a_permission_error() {
        use std::os::unix::fs::PermissionsExt;
        // SAFETY: no inputs.
        if unsafe { libc::geteuid() } == 0 {
            return; // root ignores permissions
        }
        let r = d("ops-delete-perm");
        let locked = r.join("a/b");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
        let e = delete(&r.join("a"), Path::new("/nonexistent-home")).unwrap_err();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(e.code, code::FS_PERMISSION_DENIED);
        let data = e.data.unwrap();
        assert!(data["deleted"].as_u64().unwrap() <= 1, "{data}");
        assert!(data["failed"].as_str().unwrap().ends_with("g.txt"));
    }
}
