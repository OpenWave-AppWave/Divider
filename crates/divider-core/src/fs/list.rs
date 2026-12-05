//! One-folder listings and stat (spec 015 research R3): entries with their
//! metadata and the `ignored` flag (all entries minus those git's filters
//! keep at depth 1; `.git` always ignored; dotfiles are not "ignored"),
//! sorted folders first, paged.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use divider_proto::fs::{Entry, EntryKind, LIST_PAGE_MAX, LinkTarget, ListResult};
use divider_proto::rpc::{RpcError, code};

use super::etag::mtime_ns;
use super::path::{display, name_of};
use super::platform::{self, mode_of};

/// The entry for `path`, from `symlink_metadata` (and the link's target).
pub fn entry(path: &Path) -> std::io::Result<Entry> {
    let m = std::fs::symlink_metadata(path)?;
    let (name, lossy) = path
        .file_name()
        .map(name_of)
        .unwrap_or_else(|| (display(path), false));
    let ft = m.file_type();
    let (kind, target, size) = if ft.is_symlink() {
        let (target, size) = match std::fs::metadata(path) {
            Ok(t) if t.is_dir() => (LinkTarget::Dir, 0),
            Ok(t) if t.is_file() => (LinkTarget::File, t.len()),
            Ok(_) => (LinkTarget::Other, 0),
            Err(_) => (LinkTarget::Missing, 0),
        };
        (EntryKind::Symlink, Some(target), size)
    } else if ft.is_dir() {
        (EntryKind::Dir, None, 0)
    } else if ft.is_file() {
        (EntryKind::File, None, m.len())
    } else {
        (EntryKind::Other, None, 0)
    };
    Ok(Entry {
        name,
        path: display(path),
        kind,
        target,
        size,
        mtime_ms: (mtime_ns(&m) / 1_000_000) as u64,
        ignored: false,
        lossy,
        mode: mode_of(&m),
    })
}

/// Folders (and links to folders) first, then by case-insensitive name,
/// then exact name.
pub fn sort(entries: &mut [Entry]) {
    entries.sort_by_cached_key(|e| (!e.is_dir(), e.name.to_lowercase(), e.name.clone()));
}

/// Answers "is this path ignored?" for paths in a few folders, reading each
/// folder's git-filtered names once.
#[derive(Default)]
pub struct Ignorer {
    /// Names git's filters keep in a folder (pass B of research R3).
    kept: HashMap<PathBuf, HashSet<OsString>>,
    ignored: HashMap<PathBuf, bool>,
}

fn is_git(name: &std::ffi::OsStr) -> bool {
    name == ".git"
}

impl Ignorer {
    /// Names in `dir` that the standard git filters keep (hidden files
    /// kept; `.gitignore` of every level up to the repository root,
    /// `.git/info/exclude`, the global excludes file, `.ignore`).
    pub fn kept(&mut self, dir: &Path) -> &HashSet<OsString> {
        self.kept.entry(dir.to_path_buf()).or_insert_with(|| {
            ignore::WalkBuilder::new(dir)
                .max_depth(Some(1))
                .hidden(false)
                .follow_links(false)
                .build()
                .flatten()
                .filter(|e| e.depth() == 1)
                .map(|e| e.file_name().to_os_string())
                .collect()
        })
    }

    /// Whether `path` (which exists) is ignored: `.git` or inside it,
    /// filtered out of its folder, or inside an ignored folder. A
    /// repository root is never ignored: an enclosing repository's rules
    /// stop at a nested one (as in git).
    pub fn ignored(&mut self, path: &Path) -> bool {
        if path.components().any(|c| is_git(c.as_os_str())) {
            return true;
        }
        if path.join(".git").exists() {
            return false;
        }
        if let Some(&v) = self.ignored.get(path) {
            return v;
        }
        let v = match (path.parent(), path.file_name()) {
            (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
                let name = name.to_os_string();
                !self.kept(parent).contains(&name) || self.ignored(parent)
            }
            _ => false,
        };
        self.ignored.insert(path.to_path_buf(), v);
        v
    }
}

fn invalid(message: impl Into<String>) -> RpcError {
    RpcError::new(code::INVALID_PARAMS, message)
}

/// `fs.list` of folder `dir`.
pub fn list(dir: &Path, offset: u32, limit: u32) -> Result<ListResult, RpcError> {
    if !(1..=LIST_PAGE_MAX).contains(&limit) {
        return Err(invalid(format!("limit is 1-{LIST_PAGE_MAX}")));
    }
    let m = std::fs::metadata(dir).map_err(|e| platform::io_error(&e, dir))?;
    if !m.is_dir() {
        return Err(RpcError::new(
            code::FS_WRONG_KIND,
            format!("{} is not a folder", dir.display()),
        ));
    }
    let mut ignorer = Ignorer::default();
    let all_ignored = ignorer.ignored(dir);
    let mut entries = Vec::new();
    for e in std::fs::read_dir(dir).map_err(|e| platform::io_error(&e, dir))? {
        let Ok(e) = e else { continue };
        let Ok(mut entry) = entry(&e.path()) else {
            continue; // removed meanwhile
        };
        let name = e.file_name();
        entry.ignored = all_ignored || is_git(&name) || !ignorer.kept(dir).contains(&name);
        entries.push(entry);
    }
    sort(&mut entries);
    let total = entries.len() as u32;
    let page = entries
        .into_iter()
        .skip(offset as usize)
        .take(limit as usize)
        .collect();
    Ok(ListResult {
        path: display(dir),
        entries: page,
        total,
        ignored: all_ignored,
    })
}

/// `fs.stat` of `paths`; `None` for paths that do not exist.
pub fn stat(paths: &[PathBuf]) -> Vec<Option<Entry>> {
    let mut ignorer = Ignorer::default();
    paths
        .iter()
        .map(|p| {
            entry(p).ok().map(|mut e| {
                e.ignored = ignorer.ignored(p);
                e
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(p: &Path, s: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    fn ignored_names(dir: &Path) -> Vec<String> {
        let r = list(dir, 0, LIST_PAGE_MAX).unwrap();
        r.entries
            .into_iter()
            .filter(|e| e.ignored)
            .map(|e| e.name)
            .collect()
    }

    /// A repository: nested `.gitignore` with a negation, `.ignore`,
    /// `.git/info/exclude`, dotfiles.
    fn repo(name: &str) -> PathBuf {
        let r = crate::fs::test_dir(name).join("repo");
        std::fs::create_dir_all(r.join(".git/info")).unwrap();
        w(&r.join(".git/HEAD"), "ref: refs/heads/main\n");
        w(&r.join(".git/info/exclude"), "secret.txt\n");
        w(&r.join(".gitignore"), "*.log\n!keep.log\ntarget/\n");
        w(&r.join("a.log"), "");
        w(&r.join("keep.log"), "");
        w(&r.join("secret.txt"), "");
        w(&r.join(".env"), "");
        w(&r.join("src/main.rs"), "");
        w(&r.join("src/.gitignore"), "gen.rs\n");
        w(&r.join("src/gen.rs"), "");
        w(&r.join("target/debug/x"), "");
        w(&r.join(".ignore"), "notes/\n");
        w(&r.join("notes/n.md"), "");
        r
    }

    #[test]
    fn ignored_flags_in_a_repository() {
        let r = repo("list-repo");
        let mut got = ignored_names(&r);
        got.sort();
        assert_eq!(got, [".git", "a.log", "notes", "secret.txt", "target"]);
        assert_eq!(ignored_names(&r.join("src")), ["gen.rs"]);
        // Children of an ignored folder are ignored too.
        let t = list(&r.join("target"), 0, 10).unwrap();
        assert!(t.ignored && t.entries.iter().all(|e| e.ignored));
        let g = list(&r.join(".git"), 0, 10).unwrap();
        assert!(g.ignored);
        // stat agrees.
        let s = stat(&[
            r.join("src/gen.rs"),
            r.join("src/main.rs"),
            r.join("target/debug/x"),
            r.join("missing"),
        ]);
        let f: Vec<_> = s.iter().map(|e| e.as_ref().map(|e| e.ignored)).collect();
        assert_eq!(f, [Some(true), Some(false), Some(true), None]);
    }

    #[test]
    fn outside_a_repository_nothing_is_ignored() {
        let d = crate::fs::test_dir("list-norepo");
        // Only meaningful where the test folder is outside every repository.
        if d.ancestors().any(|a| a.join(".git").exists()) {
            return;
        }
        w(&d.join(".gitignore"), "*.log\n");
        w(&d.join("a.log"), "");
        assert!(ignored_names(&d).is_empty());
    }

    #[test]
    fn sorting_paging_links_and_lossy_names() {
        let d = crate::fs::test_dir("list-page");
        for i in 0..12_000 {
            w(&d.join(format!("f{i:05}")), "");
        }
        std::fs::create_dir(d.join("Zdir")).unwrap();
        std::fs::create_dir(d.join("adir")).unwrap();
        let p1 = list(&d, 0, 5000).unwrap();
        let p2 = list(&d, 5000, 5000).unwrap();
        let p3 = list(&d, 10000, 5000).unwrap();
        assert_eq!((p1.total, p3.entries.len()), (12_002, 2002));
        assert_eq!(
            [
                p1.entries[0].name.as_str(),
                &p1.entries[1].name,
                &p1.entries[2].name
            ],
            ["adir", "Zdir", "f00000"]
        );
        assert_eq!(p2.entries[0].name, "f04998");
        assert!(list(&d, 0, 0).is_err() && list(&d, 0, 5001).is_err());
        let e = list(&d.join("f00001"), 0, 1).unwrap_err();
        assert_eq!(e.code, code::FS_WRONG_KIND);
        let e = list(&d.join("nope"), 0, 1).unwrap_err();
        assert_eq!(e.code, code::FS_NOT_FOUND);
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let l = crate::fs::test_dir("list-links");
            std::fs::create_dir(l.join("real")).unwrap();
            w(&l.join("real/inside"), "abc");
            std::os::unix::fs::symlink(l.join("real"), l.join("to-dir")).unwrap();
            std::os::unix::fs::symlink(l.join("real/inside"), l.join("to-file")).unwrap();
            std::os::unix::fs::symlink(l.join("gone"), l.join("broken")).unwrap();
            w(&l.join(std::ffi::OsStr::from_bytes(b"bad\xff")), "");
            let r = list(&l, 0, 100).unwrap();
            let by = |n: &str| r.entries.iter().find(|e| e.name == n).unwrap().clone();
            assert_eq!(r.entries[0].name, "real"); // folders, then links to folders
            assert_eq!(r.entries[1].name, "to-dir");
            assert_eq!(by("to-dir").target, Some(LinkTarget::Dir));
            assert_eq!(
                (by("to-file").target, by("to-file").size),
                (Some(LinkTarget::File), 3)
            );
            assert_eq!(by("broken").target, Some(LinkTarget::Missing));
            assert!(by("bad\u{fffd}").lossy);
            // A link to a folder lists the target's entries under the link.
            let inner = list(&l.join("to-dir"), 0, 10).unwrap();
            assert_eq!(inner.entries[0].path, display(&l.join("to-dir/inside")));
        }
    }

    /// The global excludes file comes from `core.excludesFile` in `$HOME`;
    /// `HOME` is process-wide, so this runs in a child test process.
    #[test]
    fn global_excludes_file() {
        if let Some(r) = std::env::var_os("DIVIDER_TEST_GLOBAL_REPO") {
            let r = PathBuf::from(r);
            assert_eq!(ignored_names(&r), [".git", "global.tmp"]);
            return;
        }
        let base = crate::fs::test_dir("list-global");
        let home = base.join("home");
        w(&home.join(".gitconfig"), "[core]\n\texcludesFile = ~/.gx\n");
        w(&home.join(".gx"), "*.tmp\n");
        let r = base.join("repo");
        std::fs::create_dir_all(r.join(".git")).unwrap();
        w(&r.join("global.tmp"), "");
        w(&r.join("kept.rs"), "");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fs::list::tests::global_excludes_file"])
            .env("HOME", &home)
            .env_remove("XDG_CONFIG_HOME")
            .env("DIVIDER_TEST_GLOBAL_REPO", &r)
            .output()
            .unwrap();
        assert!(
            out.status.success() && String::from_utf8_lossy(&out.stdout).contains("1 passed"),
            "{}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
}
