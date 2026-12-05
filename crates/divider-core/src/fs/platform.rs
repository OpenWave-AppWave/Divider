//! Platform file operations (spec 015 research R4, R5, R18): file identity,
//! renames that never replace, replacing renames, fsync of folders, free
//! space, and the mapping of OS errors to the `FS_*` codes.

use std::io;
use std::path::Path;

use divider_proto::rpc::{RpcError, code};
use serde_json::json;

/// "Same file": Unix `dev` + `ino`; Windows volume serial + file index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Identity {
    pub dev: u64,
    pub ino: u64,
}

/// The identity of `path` (of the link itself when `follow` is false) and
/// its number of hard links.
#[cfg(unix)]
pub fn identity(path: &Path, follow: bool) -> io::Result<(Identity, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = if follow {
        std::fs::metadata(path)?
    } else {
        std::fs::symlink_metadata(path)?
    };
    Ok((
        Identity {
            dev: m.dev(),
            ino: m.ino(),
        },
        m.nlink(),
    ))
}

#[cfg(windows)]
pub fn identity(path: &Path, follow: bool) -> io::Result<(Identity, u64)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        GetFileInformationByHandle,
    };
    let mut flags = FILE_FLAG_BACKUP_SEMANTICS;
    if !follow {
        flags |= FILE_FLAG_OPEN_REPARSE_POINT;
    }
    // No access rights needed for attributes; share everything.
    let f = std::fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(7)
        .custom_flags(flags)
        .open(path)?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a valid handle and a properly sized out structure.
    if unsafe { GetFileInformationByHandle(f.as_raw_handle() as _, &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        Identity {
            dev: u64::from(info.dwVolumeSerialNumber),
            ino: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        },
        u64::from(info.nNumberOfLinks),
    ))
}

/// Unix permission bits of `m`; `None` on Windows.
pub fn mode_of(m: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(m.permissions().mode() & 0o7777)
    }
    #[cfg(windows)]
    {
        let _ = m;
        None
    }
}

/// The process umask (read without changing it where possible).
#[cfg(unix)]
pub fn umask() -> u32 {
    use std::sync::LazyLock;
    static MASK: LazyLock<u32> = LazyLock::new(|| {
        // Linux reports it without changing it.
        let proc = std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find_map(|l| l.strip_prefix("Umask:"))
                    .and_then(|v| u32::from_str_radix(v.trim(), 8).ok())
            });
        // SAFETY: umask has no memory effects; it is set back at once.
        proc.unwrap_or_else(|| unsafe {
            let old = libc::umask(0o022);
            libc::umask(old);
            old as u32
        })
    });
    *MASK
}

#[cfg(windows)]
pub fn umask() -> u32 {
    0
}

#[cfg(windows)]
fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let s = path.as_os_str().to_string_lossy().replace('/', "\\");
    let long = if s.starts_with("\\\\?\\") {
        s
    } else if let Some(unc) = s.strip_prefix("\\\\") {
        format!("\\\\?\\UNC\\{unc}")
    } else if path.is_absolute() {
        format!("\\\\?\\{s}")
    } else {
        s
    };
    std::ffi::OsStr::new(&long)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Renames `from` to `to`, failing with `AlreadyExists` when `to` exists
/// (files and folders).
pub fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        const RENAME_NOREPLACE: libc::c_uint = 1;
        let a = CString::new(from.as_os_str().as_bytes())?;
        let b = CString::new(to.as_os_str().as_bytes())?;
        // SAFETY: valid NUL-terminated paths; renameat2 has no other inputs.
        let r = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                a.as_ptr(),
                libc::AT_FDCWD,
                b.as_ptr(),
                RENAME_NOREPLACE,
            )
        };
        if r == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EINVAL | libc::ENOSYS | libc::ENOTSUP) => fallback_noreplace(from, to),
            _ => Err(e),
        }
    }
    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        unsafe extern "C" {
            fn renamex_np(from: *const libc::c_char, to: *const libc::c_char, flags: u32) -> i32;
        }
        const RENAME_EXCL: u32 = 0x4;
        let a = CString::new(from.as_os_str().as_bytes())?;
        let b = CString::new(to.as_os_str().as_bytes())?;
        // SAFETY: valid NUL-terminated paths.
        if unsafe { renamex_np(a.as_ptr(), b.as_ptr(), RENAME_EXCL) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        match e.raw_os_error() {
            Some(libc::EINVAL | libc::ENOTSUP) => fallback_noreplace(from, to),
            _ => Err(e),
        }
    }
    #[cfg(all(
        unix,
        not(any(target_os = "linux", target_os = "android", target_os = "macos"))
    ))]
    {
        fallback_noreplace(from, to)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_WRITE_THROUGH, MoveFileExW};
        let (a, b) = (wide(from), wide(to));
        // SAFETY: valid NUL-terminated wide paths. Without
        // MOVEFILE_REPLACE_EXISTING an existing target fails.
        if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Filesystems without an atomic no-replace rename: `link` + `unlink` for
/// files (atomic create), a checked `rename` for folders.
#[cfg(unix)]
fn fallback_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    if std::fs::symlink_metadata(from)?.is_dir() {
        if std::fs::symlink_metadata(to).is_ok() {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        return std::fs::rename(from, to);
    }
    std::fs::hard_link(from, to)?;
    std::fs::remove_file(from)
}

/// Renames `from` over `to` (which may exist). Windows: `ReplaceFileW`
/// keeps the target's attributes, ACL and creation time; a vanished target
/// falls back to a replacing move.
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::rename(from, to)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
        use windows_sys::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
            REPLACEFILE_IGNORE_MERGE_ERRORS, ReplaceFileW,
        };
        let (a, b) = (wide(from), wide(to));
        // SAFETY: valid NUL-terminated wide paths; no backup file.
        let ok = unsafe {
            ReplaceFileW(
                b.as_ptr(),
                a.as_ptr(),
                std::ptr::null(),
                REPLACEFILE_IGNORE_MERGE_ERRORS,
                std::ptr::null(),
                std::ptr::null(),
            )
        };
        if ok != 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(ERROR_FILE_NOT_FOUND as i32) || std::fs::metadata(to).is_ok() {
            return Err(e);
        }
        // SAFETY: as above.
        let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
        if unsafe { MoveFileExW(a.as_ptr(), b.as_ptr(), flags) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

/// Flushes a folder's entries (Unix); Windows needs nothing.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        std::fs::File::open(dir)?.sync_all()
    }
    #[cfg(windows)]
    {
        let _ = dir;
        Ok(())
    }
}

/// Bytes available to this user on the filesystem holding `dir`.
pub fn free_space(dir: &Path) -> io::Result<u64> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = CString::new(dir.as_os_str().as_bytes())?;
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: valid path and out structure.
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            return Err(io::Error::last_os_error());
        }
        #[allow(clippy::useless_conversion)]
        Ok(u64::from(s.f_bavail).saturating_mul(u64::from(s.f_frsize)))
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let w = wide(dir);
        let mut free = 0u64;
        // SAFETY: valid path; the other outputs are optional.
        if unsafe {
            GetDiskFreeSpaceExW(
                w.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(free)
    }
}

/// Marks a local file hidden (Windows); nothing elsewhere.
pub fn set_hidden(path: &Path) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_ATTRIBUTE_HIDDEN, GetFileAttributesW, INVALID_FILE_ATTRIBUTES, SetFileAttributesW,
        };
        let w = wide(path);
        // SAFETY: valid NUL-terminated wide path.
        unsafe {
            let a = GetFileAttributesW(w.as_ptr());
            if a != INVALID_FILE_ATTRIBUTES {
                SetFileAttributesW(w.as_ptr(), a | FILE_ATTRIBUTE_HIDDEN);
            }
        }
    }
    #[cfg(unix)]
    let _ = path;
}

/// What an OS error is, as an `FS_*` code.
fn classify(e: &io::Error) -> i64 {
    #[cfg(unix)]
    match e.raw_os_error() {
        Some(libc::ETXTBSY | libc::EBUSY) => return code::FS_BUSY,
        Some(libc::ENOSPC | libc::EDQUOT) => return code::FS_NO_SPACE,
        Some(libc::EXDEV) => return code::FS_IO_ERROR,
        Some(libc::ENOTDIR | libc::EISDIR) => return code::FS_WRONG_KIND,
        Some(libc::ENAMETOOLONG) => return code::FS_INVALID_PATH,
        _ => {}
    }
    #[cfg(windows)]
    match e.raw_os_error() {
        // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION
        Some(32 | 33) => return code::FS_BUSY,
        // ERROR_HANDLE_DISK_FULL, ERROR_DISK_FULL
        Some(39 | 112) => return code::FS_NO_SPACE,
        // ERROR_NOT_SAME_DEVICE
        Some(17) => return code::FS_IO_ERROR,
        // ERROR_DIRECTORY
        Some(267) => return code::FS_WRONG_KIND,
        // ERROR_FILE_EXISTS, ERROR_ALREADY_EXISTS
        Some(80 | 183) => return code::FS_EXISTS,
        _ => {}
    }
    match e.kind() {
        io::ErrorKind::NotFound => code::FS_NOT_FOUND,
        io::ErrorKind::PermissionDenied => code::FS_PERMISSION_DENIED,
        io::ErrorKind::AlreadyExists => code::FS_EXISTS,
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => code::FS_NO_SPACE,
        io::ErrorKind::NotADirectory | io::ErrorKind::IsADirectory => code::FS_WRONG_KIND,
        io::ErrorKind::ResourceBusy | io::ErrorKind::ExecutableFileBusy => code::FS_BUSY,
        io::ErrorKind::CrossesDevices => code::FS_IO_ERROR,
        _ => code::FS_IO_ERROR,
    }
}

fn crosses_devices(e: &io::Error) -> bool {
    #[cfg(unix)]
    if e.raw_os_error() == Some(libc::EXDEV) {
        return true;
    }
    #[cfg(windows)]
    if e.raw_os_error() == Some(17) {
        return true;
    }
    e.kind() == io::ErrorKind::CrossesDevices
}

/// An OS error about `path` as the error object the client sees.
pub fn io_error(e: &io::Error, path: &Path) -> RpcError {
    let p = path.display();
    let c = classify(e);
    let message = match c {
        code::FS_NOT_FOUND => format!("{p} does not exist"),
        code::FS_PERMISSION_DENIED => format!("permission denied for {p}"),
        code::FS_EXISTS => format!("{p} already exists"),
        code::FS_BUSY => format!("{p} is in use by another program"),
        code::FS_NO_SPACE => format!("not enough free space on the host for {p}"),
        code::FS_WRONG_KIND => format!("{p}: {e}"),
        _ if crosses_devices(e) => format!("{p} is on another file system"),
        _ => format!("{p}: {e}"),
    };
    let err = RpcError::new(c, message);
    if c == code::FS_EXISTS {
        return err.with_data(json!({"path": path.to_string_lossy()}));
    }
    err
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[test]
    fn noreplace_race_has_one_winner() {
        let d = crate::fs::test_dir("noreplace");
        for round in 0..20 {
            let target = d.join(format!("t{round}"));
            let barrier = Arc::new(Barrier::new(2));
            let handles: Vec<_> = (0..2)
                .map(|i| {
                    let src = d.join(format!("s{round}-{i}"));
                    std::fs::write(&src, format!("{i}")).unwrap();
                    let (target, barrier) = (target.clone(), barrier.clone());
                    std::thread::spawn(move || {
                        barrier.wait();
                        rename_noreplace(&src, &target).is_ok()
                    })
                })
                .collect();
            let wins: usize = handles
                .into_iter()
                .map(|h| usize::from(h.join().unwrap()))
                .sum();
            assert_eq!(wins, 1, "round {round}");
        }
        let src = d.join("dir-src");
        std::fs::create_dir(&src).unwrap();
        std::fs::create_dir(d.join("dir-dst")).unwrap();
        let e = rename_noreplace(&src, &d.join("dir-dst")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        rename_noreplace(&src, &d.join("dir-new")).unwrap();
    }

    #[test]
    fn replace_and_identity() {
        let d = crate::fs::test_dir("replace");
        let (a, b, l) = (d.join("a"), d.join("b"), d.join("link"));
        std::fs::write(&a, "new").unwrap();
        std::fs::write(&b, "old").unwrap();
        let (id_a, _) = identity(&a, true).unwrap();
        replace(&a, &b).unwrap();
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "new");
        // The destination is the replacing inode now.
        assert_eq!(identity(&b, true).unwrap().0, id_a);
        std::fs::hard_link(&b, &l).unwrap();
        let (id_b, links) = identity(&b, true).unwrap();
        assert_eq!((identity(&l, true).unwrap().0, links), (id_b, 2));
        // Any value: a full disk reports 0 to non-root users.
        free_space(&d).unwrap();
        sync_dir(&d).unwrap();
    }

    #[test]
    fn error_mapping_table() {
        let p = Path::new("/x/y");
        let table = [
            (io::Error::from(io::ErrorKind::NotFound), code::FS_NOT_FOUND),
            (
                io::Error::from(io::ErrorKind::PermissionDenied),
                code::FS_PERMISSION_DENIED,
            ),
            (io::Error::from_raw_os_error(libc::ETXTBSY), code::FS_BUSY),
            (
                io::Error::from_raw_os_error(libc::ENOSPC),
                code::FS_NO_SPACE,
            ),
            (io::Error::from_raw_os_error(libc::EXDEV), code::FS_IO_ERROR),
            (
                io::Error::from_raw_os_error(libc::ENOTDIR),
                code::FS_WRONG_KIND,
            ),
            (io::Error::from_raw_os_error(libc::EIO), code::FS_IO_ERROR),
        ];
        for (e, want) in table {
            assert_eq!(io_error(&e, p).code, want, "{e}");
        }
        let x = io_error(&io::Error::from_raw_os_error(libc::EXDEV), p);
        assert_eq!(x.message, "/x/y is on another file system");
        let e = io_error(&io::Error::from(io::ErrorKind::AlreadyExists), p);
        assert_eq!(e.data, Some(json!({"path": "/x/y"})));
    }
}
