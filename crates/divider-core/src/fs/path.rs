//! Host path and name rules (spec 015 contracts/protocol.md "Paths",
//! research R2): `~` expansion, absolute paths only, no `.`/`..`
//! components, per-platform name rules, lossy names, and the guard that
//! keeps the home folder and filesystem roots from being deleted. Windows
//! rules are a `Platform` value so every OS tests them.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Unix,
    Windows,
}

impl Platform {
    /// The platform this daemon runs on.
    pub const HOST: Platform = if cfg!(windows) {
        Platform::Windows
    } else {
        Platform::Unix
    };

    fn is_sep(self, c: char) -> bool {
        c == '/' || (self == Platform::Windows && c == '\\')
    }
}

/// Longest name, in bytes.
pub const NAME_MAX: usize = 255;

const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Whether `raw` is absolute on `platform` (Unix `/…`; Windows `C:\…`,
/// `C:/…`, `\\server\share\…`).
fn is_absolute(raw: &str, platform: Platform) -> bool {
    match platform {
        Platform::Unix => raw.starts_with('/'),
        Platform::Windows => {
            let b = raw.as_bytes();
            let drive = b.len() >= 3
                && b[0].is_ascii_alphabetic()
                && b[1] == b':'
                && (b[2] == b'\\' || b[2] == b'/');
            let unc = (raw.starts_with("\\\\") || raw.starts_with("//"))
                && raw[2..]
                    .split(['\\', '/'])
                    .filter(|s| !s.is_empty())
                    .count()
                    >= 2;
            drive || unc
        }
    }
}

/// Checks a request path; the reason when it breaks a rule.
pub fn check_path(raw: &str, platform: Platform) -> Result<(), String> {
    if raw.is_empty() {
        return Err("the path is empty".into());
    }
    if raw.contains('\0') {
        return Err("the path contains a NUL character".into());
    }
    let rest = if raw == "~" {
        ""
    } else if let Some(rest) = raw.strip_prefix('~')
        && rest.starts_with(|c| platform.is_sep(c))
    {
        rest
    } else if is_absolute(raw, platform) {
        raw
    } else {
        return Err(format!("{raw} is not an absolute path or ~"));
    };
    if rest
        .split(|c| platform.is_sep(c))
        .any(|c| c == "." || c == "..")
    {
        return Err(format!("{raw} contains a . or .. component"));
    }
    Ok(())
}

/// A request path as a host path: rules checked, `~` expanded.
pub fn resolve(raw: &str, home: &Path, platform: Platform) -> Result<PathBuf, String> {
    check_path(raw, platform)?;
    if raw == "~" {
        return Ok(home.to_path_buf());
    }
    if let Some(rest) = raw.strip_prefix('~') {
        let rest = rest.trim_start_matches(|c| platform.is_sep(c));
        return Ok(if rest.is_empty() {
            home.to_path_buf()
        } else {
            home.join(rest)
        });
    }
    Ok(PathBuf::from(raw))
}

/// Checks a file name for `platform`; the rule broken.
pub fn check_name(name: &str, platform: Platform) -> Result<(), String> {
    if name.is_empty() {
        return Err("the name is empty".into());
    }
    if name.len() > NAME_MAX {
        return Err(format!("the name is longer than {NAME_MAX} bytes"));
    }
    if name == "." || name == ".." {
        return Err(format!("{name} is not a valid name"));
    }
    if name.contains('\0') {
        return Err("the name contains a NUL character".into());
    }
    if name.contains('/') {
        return Err("the name contains /".into());
    }
    if platform == Platform::Windows {
        if let Some(c) = name.chars().find(|c| "\\<>:\"|?*".contains(*c)) {
            return Err(format!(
                "the name contains {c}, which Windows does not allow"
            ));
        }
        if name.chars().any(|c| ('\u{1}'..='\u{1f}').contains(&c)) {
            return Err("the name contains a control character".into());
        }
        if name.ends_with('.') || name.ends_with(' ') {
            return Err("Windows names cannot end with a dot or a space".into());
        }
        let stem = name.split('.').next().unwrap_or(name).trim_end();
        if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem)) {
            return Err(format!("{stem} is a reserved name on Windows"));
        }
    }
    Ok(())
}

/// A name as UTF-8, and whether it had to be changed (`lossy`).
pub fn name_of(name: &OsStr) -> (String, bool) {
    match name.to_str() {
        Some(s) => (s.to_owned(), false),
        None => (name.to_string_lossy().into_owned(), true),
    }
}

/// A path as UTF-8 (lossy names get U+FFFD).
pub fn display(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Deleting `path` is refused: a filesystem root (`/`, `C:\`, a UNC share
/// root), the home folder or one of its ancestors. Compares canonical
/// paths (the folder resolved, the last component kept: deleting a link
/// removes only the link), so spellings do not get around it.
pub fn protected(path: &Path, home: &Path) -> bool {
    let canon = match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => std::fs::canonicalize(parent)
            .unwrap_or_else(|_| parent.to_path_buf())
            .join(name),
        _ => std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()),
    };
    let canon_home = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    canon.parent().is_none() || canon_home.starts_with(&canon) || home.starts_with(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Platform::{Unix, Windows};

    #[test]
    fn path_rules_per_platform() {
        let ok = [
            ("/", Unix),
            ("/home/kc/x", Unix),
            ("~", Unix),
            ("~/a/b", Unix),
            ("//double//slash", Unix),
            ("C:\\Users\\kc", Windows),
            ("c:/Users/kc", Windows),
            ("\\\\server\\share\\x", Windows),
            ("\\\\server\\share", Windows),
            ("~\\x", Windows),
            ("~/x", Windows),
            ("/a/.hidden/..x", Unix),
        ];
        for (p, pl) in ok {
            assert_eq!(check_path(p, pl), Ok(()), "{p} on {pl:?}");
        }
        let bad = [
            ("", Unix),
            ("relative", Unix),
            ("./x", Unix),
            ("/a/../b", Unix),
            ("/a/./b", Unix),
            ("/a/..", Unix),
            ("~x", Unix),
            ("~\\x", Unix),
            ("a\0b", Unix),
            ("C:\\a\\..\\b", Windows),
            ("C:relative", Windows),
            ("\\\\server", Windows),
            ("/unix/on/windows", Windows),
            ("C:\\x", Unix),
        ];
        for (p, pl) in bad {
            assert!(check_path(p, pl).is_err(), "{p:?} on {pl:?}");
        }
    }

    #[test]
    fn home_expansion() {
        let home = Path::new("/home/kc");
        assert_eq!(resolve("~", home, Unix).unwrap(), home);
        assert_eq!(resolve("~/", home, Unix).unwrap(), home);
        assert_eq!(resolve("~/a/b", home, Unix).unwrap(), home.join("a/b"));
        assert_eq!(resolve("/etc", home, Unix).unwrap(), Path::new("/etc"));
        assert!(resolve("x", home, Unix).is_err());
    }

    #[test]
    fn name_rules_per_platform() {
        let long = "x".repeat(256);
        let max = "y".repeat(255);
        for n in ["a.txt", ".env", "x y", "CONFIG", "COM10", "con.txt", &max] {
            assert_eq!(check_name(n, Unix), Ok(()), "{n}");
        }
        for n in ["", ".", "..", "a/b", "a\0b", &long] {
            assert!(check_name(n, Unix).is_err(), "{n:?}");
        }
        for n in ["a.txt", "CONFIG", "COM10", "a b", "é"] {
            assert_eq!(check_name(n, Windows), Ok(()), "{n}");
        }
        for n in [
            "con",
            "CON",
            "Con.txt",
            "nul.tar.gz",
            "LPT9",
            "com1.x",
            "aux ",
            "a.",
            "a ",
            "a\\b",
            "a<b",
            "a>b",
            "a:b",
            "a\"b",
            "a|b",
            "a?b",
            "a*b",
            "a\u{1}b",
            "a/b",
        ] {
            assert!(check_name(n, Windows).is_err(), "{n:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn lossy_names() {
        use std::os::unix::ffi::OsStrExt;
        assert_eq!(name_of(OsStr::new("a")), ("a".into(), false));
        let (s, lossy) = name_of(OsStr::from_bytes(b"a\xffb"));
        assert!(lossy && s == "a\u{fffd}b");
    }

    #[test]
    fn delete_guard() {
        let base = crate::fs::test_dir("guard");
        let home = base.join("home");
        std::fs::create_dir_all(home.join("proj")).unwrap();
        assert!(protected(Path::new("/"), &home));
        assert!(protected(&home, &home));
        assert!(protected(&base, &home));
        assert!(!protected(&home.join("proj"), &home));
        #[cfg(unix)]
        {
            // A link to the home is only a link; a path through one is not.
            std::os::unix::fs::symlink(&home, base.join("link")).unwrap();
            assert!(!protected(&base.join("link"), &home));
            std::os::unix::fs::symlink(&base, base.join("up")).unwrap();
            assert!(protected(&base.join("up").join("home"), &home));
        }
    }
}
