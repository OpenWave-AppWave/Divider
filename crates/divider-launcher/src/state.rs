//! The install's one-line state files and the launcher state machine.
//!
//! `<root>` holds `current`, `previous`, `trial` (`app-<id>` plus one
//! `started` line per unconfirmed start), `failed` (≤ 50 folder names) and
//! `app-<id>/` version folders, complete when they hold `.complete`.

use std::cmp::Ordering;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const CURRENT: &str = "current";
pub const PREVIOUS: &str = "previous";
pub const TRIAL: &str = "trial";
pub const FAILED: &str = "failed";
pub const COMPLETE: &str = ".complete";
const MAX_FAILED: usize = 50;
/// Unconfirmed starts after which the record alone means "rolled back".
const MAX_STARTS: usize = 2;

/// The desktop program inside a version folder.
pub const APP_EXE: &str = if cfg!(windows) {
    "divider-desktop.exe"
} else {
    "divider-desktop"
};

/// Writes `content` to `<path>.tmp`, flushes it and renames it over `path`.
pub fn write_atomic(path: &Path, content: &str) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(content.as_bytes())?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)
}

/// The first line of a state file, if it names a version folder.
pub fn read_folder(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let line = text.lines().next()?.trim();
    valid_folder(line).then(|| line.to_owned())
}

/// `app-<version>-<sha16>`, nothing that could leave the root.
pub fn valid_folder(name: &str) -> bool {
    name.starts_with("app-")
        && name.len() <= 128
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        && version_of(name).is_some()
}

/// The version part of `app-<version>-<sha16>`.
pub fn version_of(folder: &str) -> Option<&str> {
    let rest = folder.strip_prefix("app-")?;
    let (version, sha) = rest.rsplit_once('-')?;
    (sha.len() == 16 && sha.bytes().all(|b| b.is_ascii_hexdigit()) && parse(version).is_some())
        .then_some(version)
}

/// What the `trial` file says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trial {
    pub folder: String,
    pub starts: usize,
}

pub fn read_trial(root: &Path) -> Option<Trial> {
    let text = std::fs::read_to_string(root.join(TRIAL)).ok()?;
    let mut lines = text.lines();
    let folder = lines.next()?.trim().to_owned();
    let starts = lines.filter(|l| l.trim() == "started").count();
    Some(Trial { folder, starts })
}

pub fn read_failed(root: &Path) -> Vec<String> {
    std::fs::read_to_string(root.join(FAILED))
        .map(|t| {
            t.lines()
                .map(str::trim)
                .filter(|l| valid_folder(l))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Adds `folder` to `failed` (once; oldest dropped beyond 50).
pub fn add_failed(root: &Path, folder: &str) -> io::Result<()> {
    let mut list = read_failed(root);
    list.retain(|f| f != folder);
    list.push(folder.to_owned());
    let skip = list.len().saturating_sub(MAX_FAILED);
    let mut text = list[skip..].join("\n");
    text.push('\n');
    write_atomic(&root.join(FAILED), &text)
}

pub fn complete(root: &Path, folder: &str) -> bool {
    root.join(folder).join(COMPLETE).is_file()
}

fn remove_trial(root: &Path) -> io::Result<()> {
    match std::fs::remove_file(root.join(TRIAL)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// What to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    pub folder: String,
    /// The version that was rolled back from (`--rolled-back <v>`).
    pub rolled_back: Option<String>,
    /// A first start: wait for the confirmation.
    pub probation: bool,
}

/// Why nothing can start (shown in a message box).
pub fn not_installed(root: &Path) -> String {
    format!(
        "Divider is not installed correctly in {}: no complete version folder. Reinstall from the release zip.",
        root.display()
    )
}

pub const NO_PREVIOUS: &str = "There is no previous version to go back to.";

/// `current`, repaired: a missing or incomplete one is replaced by the
/// complete `app-*` folder with the highest version.
pub fn current(root: &Path) -> Result<String, String> {
    if let Some(c) = read_folder(&root.join(CURRENT))
        && complete(root, &c)
    {
        return Ok(c);
    }
    let best = std::fs::read_dir(root)
        .map_err(|_| not_installed(root))?
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| valid_folder(n) && complete(root, n))
        .max_by(|a, b| cmp_folders(a, b))
        .ok_or_else(|| not_installed(root))?;
    write_atomic(&root.join(CURRENT), &format!("{best}\n")).map_err(|e| e.to_string())?;
    Ok(best)
}

fn cmp_folders(a: &str, b: &str) -> Ordering {
    let va = version_of(a).and_then(parse);
    let vb = version_of(b).and_then(parse);
    va.cmp(&vb).then_with(|| a.cmp(b))
}

/// One launcher start (data-model.md "Launcher states"): repairs and
/// updates the state files and says what to start.
pub fn plan(root: &Path, previous_flag: bool) -> Result<Start, String> {
    let current = current(root)?;
    let io = |e: io::Error| e.to_string();
    if previous_flag {
        let previous = read_folder(&root.join(PREVIOUS))
            .filter(|p| *p != current && complete(root, p))
            .ok_or_else(|| NO_PREVIOUS.to_owned())?;
        add_failed(root, &current).map_err(io)?;
        write_atomic(&root.join(CURRENT), &format!("{previous}\n")).map_err(io)?;
        write_atomic(&root.join(PREVIOUS), &format!("{current}\n")).map_err(io)?;
        remove_trial(root).map_err(io)?;
        return Ok(Start {
            folder: previous,
            rolled_back: None,
            probation: false,
        });
    }
    match read_trial(root) {
        Some(t) if t.folder == current => {
            if t.starts >= MAX_STARTS {
                return roll_back(root);
            }
            let mut text = format!("{current}\n");
            for _ in 0..=t.starts {
                text.push_str("started\n");
            }
            write_atomic(&root.join(TRIAL), &text).map_err(io)?;
            Ok(Start {
                folder: current,
                rolled_back: None,
                probation: true,
            })
        }
        Some(_) => {
            remove_trial(root).map_err(io)?;
            Ok(plain(current))
        }
        None => Ok(plain(current)),
    }
}

fn plain(folder: String) -> Start {
    Start {
        folder,
        rolled_back: None,
        probation: false,
    }
}

/// The version on probation did not confirm: back to `previous` (if any),
/// never offered again.
pub fn roll_back(root: &Path) -> Result<Start, String> {
    let io = |e: io::Error| e.to_string();
    let current = current(root)?;
    let previous = read_folder(&root.join(PREVIOUS)).filter(|p| *p != current && complete(root, p));
    let Some(previous) = previous else {
        remove_trial(root).map_err(io)?;
        return Ok(plain(current));
    };
    add_failed(root, &current).map_err(io)?;
    write_atomic(&root.join(CURRENT), &format!("{previous}\n")).map_err(io)?;
    remove_trial(root).map_err(io)?;
    Ok(Start {
        folder: previous,
        rolled_back: version_of(&current).map(str::to_owned),
        probation: false,
    })
}

/// Whether the app confirmed `folder`: `trial` no longer names it.
pub fn confirmed(root: &Path, folder: &str) -> bool {
    read_trial(root).is_none_or(|t| t.folder != folder)
}

/// A parsed SemVer version, ordered by precedence (build metadata ignored).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<Ident>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Ident {
    Num(u64),
    Alpha(String),
}

pub fn parse(v: &str) -> Option<Version> {
    let v = v.split('+').next()?;
    let (core, pre) = match v.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (v, None),
    };
    let mut nums = core.split('.').map(|p| {
        (!p.is_empty()
            && p.bytes().all(|b| b.is_ascii_digit())
            && (p == "0" || !p.starts_with('0')))
        .then(|| p.parse::<u64>().ok())
        .flatten()
    });
    let core = [nums.next()??, nums.next()??, nums.next()??];
    if nums.next().is_some() {
        return None;
    }
    let pre = match pre {
        None => Vec::new(),
        Some(p) => p
            .split('.')
            .map(|id| {
                if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                    None
                } else if id.bytes().all(|b| b.is_ascii_digit()) {
                    id.parse().ok().map(Ident::Num)
                } else {
                    Some(Ident::Alpha(id.to_owned()))
                }
            })
            .collect::<Option<Vec<_>>>()?,
    };
    Some(Version { core, pre })
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "app-0.1.0-aaaaaaaaaaaaaaaa";
    const B: &str = "app-0.2.0-bbbbbbbbbbbbbbbb";
    const C: &str = "app-0.3.0-preview.2-cccccccccccccccc";

    fn root(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("divider-launcher-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn install(root: &Path, folders: &[&str]) {
        for f in folders {
            std::fs::create_dir_all(root.join(f)).unwrap();
            std::fs::write(root.join(f).join(COMPLETE), "").unwrap();
        }
    }

    fn set(root: &Path, name: &str, text: &str) {
        std::fs::write(root.join(name), text).unwrap();
    }

    fn get(root: &Path, name: &str) -> Option<String> {
        std::fs::read_to_string(root.join(name)).ok()
    }

    #[test]
    fn plain_start_removes_a_stale_trial() {
        let r = root("plain");
        install(&r, &[A, B]);
        set(&r, CURRENT, &format!("{B}\n"));
        assert_eq!(plan(&r, false).unwrap(), plain(B.into()));
        set(&r, TRIAL, &format!("{A}\n"));
        assert_eq!(plan(&r, false).unwrap(), plain(B.into()));
        assert!(get(&r, TRIAL).is_none());
    }

    #[test]
    fn probation_counts_starts_then_rolls_back() {
        let r = root("probation");
        install(&r, &[A, B]);
        set(&r, CURRENT, &format!("{B}\n"));
        set(&r, PREVIOUS, &format!("{A}\n"));
        set(&r, TRIAL, &format!("{B}\n"));
        let s = plan(&r, false).unwrap();
        assert!(s.probation && s.folder == B);
        assert_eq!(read_trial(&r).unwrap().starts, 1);
        // The launcher died while waiting (power loss): one more try.
        assert!(plan(&r, false).unwrap().probation);
        assert_eq!(read_trial(&r).unwrap().starts, 2);
        // Two unconfirmed starts: rolled back from the record alone.
        let s = plan(&r, false).unwrap();
        assert_eq!(
            s,
            Start {
                folder: A.into(),
                rolled_back: Some("0.2.0".into()),
                probation: false
            }
        );
        assert_eq!(get(&r, CURRENT).unwrap(), format!("{A}\n"));
        assert_eq!(read_failed(&r), vec![B.to_string()]);
        assert!(get(&r, TRIAL).is_none());
    }

    #[test]
    fn rollback_without_previous_starts_current_again() {
        let r = root("noprev");
        install(&r, &[B]);
        set(&r, CURRENT, &format!("{B}\n"));
        set(&r, TRIAL, &format!("{B}\nstarted\n"));
        assert_eq!(roll_back(&r).unwrap(), plain(B.into()));
        assert!(get(&r, TRIAL).is_none());
        assert!(read_failed(&r).is_empty());
    }

    #[test]
    fn previous_flag_swaps_and_marks_failed() {
        let r = root("previous");
        install(&r, &[A, B]);
        set(&r, CURRENT, &format!("{B}\n"));
        assert_eq!(plan(&r, true).unwrap_err(), NO_PREVIOUS);
        set(&r, PREVIOUS, &format!("{A}\n"));
        set(&r, TRIAL, &format!("{B}\n"));
        assert_eq!(plan(&r, true).unwrap(), plain(A.into()));
        assert_eq!(get(&r, CURRENT).unwrap(), format!("{A}\n"));
        assert_eq!(get(&r, PREVIOUS).unwrap(), format!("{B}\n"));
        assert_eq!(read_failed(&r), vec![B.to_string()]);
        assert!(get(&r, TRIAL).is_none());
    }

    #[test]
    fn missing_or_incomplete_current_falls_back_to_the_highest_complete() {
        let r = root("fallback");
        assert_eq!(plan(&r, false).unwrap_err(), not_installed(&r));
        install(&r, &[A, B, C]);
        // An incomplete newer folder is never picked.
        std::fs::create_dir_all(r.join("app-9.0.0-dddddddddddddddd")).unwrap();
        std::fs::create_dir_all(r.join("app-junk")).unwrap();
        assert_eq!(plan(&r, false).unwrap().folder, C);
        assert_eq!(get(&r, CURRENT).unwrap(), format!("{C}\n"));
        set(&r, CURRENT, "app-9.0.0-dddddddddddddddd\n");
        assert_eq!(plan(&r, false).unwrap().folder, C);
        set(&r, CURRENT, "../evil\n");
        assert_eq!(plan(&r, false).unwrap().folder, C);
    }

    #[test]
    fn failed_is_capped_and_deduplicated() {
        let r = root("failed");
        for i in 0..60 {
            add_failed(&r, &format!("app-0.0.{i}-aaaaaaaaaaaaaaaa")).unwrap();
        }
        add_failed(&r, "app-0.0.59-aaaaaaaaaaaaaaaa").unwrap();
        let list = read_failed(&r);
        assert_eq!(list.len(), 50);
        assert_eq!(list[0], "app-0.0.10-aaaaaaaaaaaaaaaa");
        assert_eq!(list.last().unwrap(), "app-0.0.59-aaaaaaaaaaaaaaaa");
    }

    #[test]
    fn atomic_writes_leave_no_temp_file() {
        let r = root("atomic");
        write_atomic(&r.join(CURRENT), "app-x\n").unwrap();
        write_atomic(&r.join(CURRENT), &format!("{A}\n")).unwrap();
        assert_eq!(read_folder(&r.join(CURRENT)).as_deref(), Some(A));
        assert!(!r.join("current.tmp").exists());
    }

    #[test]
    fn versions_order_by_precedence() {
        let order = [
            "0.3.0-preview.9",
            "0.3.0-preview.10",
            "0.3.0",
            "0.3.1-preview.1",
            "1.0.0",
        ];
        for w in order.windows(2) {
            assert!(parse(w[0]).unwrap() < parse(w[1]).unwrap(), "{w:?}");
        }
        assert_eq!(parse("1.0.0+x"), parse("1.0.0+y"));
        for bad in ["1.0", "01.0.0", "1.0.0-", "x"] {
            assert!(parse(bad).is_none(), "{bad}");
        }
        assert_eq!(version_of(C), Some("0.3.0-preview.2"));
        assert!(!valid_folder("app-1.0.0-short"));
    }

    #[test]
    fn confirmation_is_trial_gone_or_other() {
        let r = root("confirm");
        assert!(confirmed(&r, B));
        set(&r, TRIAL, &format!("{B}\nstarted\n"));
        assert!(!confirmed(&r, B));
        set(&r, TRIAL, &format!("{A}\n"));
        assert!(confirmed(&r, B));
    }
}
