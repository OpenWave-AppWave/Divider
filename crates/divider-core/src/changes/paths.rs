//! Working-tree roots and paths (spec 017 contracts/protocol.md "Roots and
//! paths", research R13): `rev-parse` resolution cached 10 s, repo-relative
//! path checks, host-native `abs` paths and git's C-quoting for headers.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use divider_proto::rpc::{RpcError, code};

use super::git::{Git, GitError, Kind};
use crate::fs::path::Platform;

/// Resolutions are reused this long.
const CACHE_FOR: Duration = Duration::from_secs(10);

/// One working tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Root {
    /// Canonical working-tree root (host-native).
    pub root: PathBuf,
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
}

impl Root {
    /// The root as results show it.
    pub fn shown(&self) -> String {
        crate::fs::path::display(&self.root)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    NotARepository(PathBuf),
    Git(GitError),
}

impl ResolveError {
    pub fn rpc(&self) -> RpcError {
        match self {
            ResolveError::NotARepository(p) => RpcError::new(
                code::CHANGES_NOT_A_REPOSITORY,
                format!("{} is not in a git repository", p.display()),
            ),
            ResolveError::Git(e) => e.rpc(),
        }
    }
}

/// A resolution and when it was made.
type Cached = (Instant, Result<Root, ResolveError>);

/// The 10 s resolution cache.
#[derive(Default)]
pub struct Roots {
    cache: Mutex<HashMap<PathBuf, Cached>>,
}

impl Roots {
    pub fn resolve(&self, git: &Git, dir: &Path) -> Result<Root, ResolveError> {
        let now = Instant::now();
        if let Some((at, r)) = self.cache.lock().expect("roots").get(dir)
            && now.duration_since(*at) < CACHE_FOR
        {
            return r.clone();
        }
        let r = resolve(git, dir);
        if !matches!(r, Err(ResolveError::Git(GitError::Timeout { .. }))) {
            let mut cache = self.cache.lock().expect("roots");
            cache.retain(|_, (at, _)| now.duration_since(*at) < CACHE_FOR);
            cache.insert(dir.to_path_buf(), (now, r.clone()));
        }
        r
    }
}

/// `git rev-parse --show-toplevel --absolute-git-dir --git-common-dir` in
/// `dir` (a file's folder when `dir` is a file).
pub fn resolve(git: &Git, dir: &Path) -> Result<Root, ResolveError> {
    git.check().map_err(ResolveError::Git)?;
    let run_in = match std::fs::metadata(dir) {
        Ok(m) if m.is_dir() => dir.to_path_buf(),
        Ok(_) => dir.parent().unwrap_or(dir).to_path_buf(),
        Err(_) => return Err(ResolveError::NotARepository(dir.to_path_buf())),
    };
    let out = git
        .cmd(&run_in)
        .args([
            "rev-parse",
            "--show-toplevel",
            "--absolute-git-dir",
            "--git-common-dir",
        ])
        .run(Kind::List)
        .map_err(ResolveError::Git)?;
    if !out.ok() {
        if out.stderr.contains("not a git repository")
            || out.stderr.contains("must be run in a work tree")
            || out.stderr.contains("this operation must be run")
        {
            return Err(ResolveError::NotARepository(dir.to_path_buf()));
        }
        return Err(ResolveError::Git(GitError::Failed {
            code: out.code,
            stderr: out.stderr,
        }));
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut lines = text.lines();
    let (Some(top), Some(gd), Some(cd)) = (lines.next(), lines.next(), lines.next()) else {
        // A bare repository or the inside of a git dir: no working tree.
        return Err(ResolveError::NotARepository(dir.to_path_buf()));
    };
    let native = |s: &str| PathBuf::from(native_path(s, Platform::HOST));
    let root = native(top);
    let root = std::fs::canonicalize(&root).unwrap_or(root);
    let common = native(cd);
    let common = if common.is_absolute() {
        common
    } else {
        run_in.join(common)
    };
    Ok(Root {
        root: strip_verbatim(root),
        git_dir: native(gd),
        common_dir: strip_verbatim(std::fs::canonicalize(&common).unwrap_or(common)),
    })
}

/// git prints `/` on Windows too.
pub fn native_path(s: &str, platform: Platform) -> String {
    match platform {
        Platform::Unix => s.to_owned(),
        Platform::Windows => s.replace('/', "\\"),
    }
}

/// `\\?\C:\x` (from `canonicalize` on Windows) → `C:\x`.
fn strip_verbatim(p: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        let s = p.to_string_lossy();
        if let Some(rest) = s.strip_prefix(r"\\?\")
            && !rest.starts_with("UNC\\")
        {
            return PathBuf::from(rest);
        }
    }
    p
}

/// The host-native absolute path of repo-relative `rel` under `root`.
pub fn abs(root: &str, rel: &str, platform: Platform) -> String {
    let sep = match platform {
        Platform::Unix => '/',
        Platform::Windows => '\\',
    };
    let rel = native_path(rel, platform);
    if root.ends_with(sep) {
        format!("{root}{rel}")
    } else {
        format!("{root}{sep}{rel}")
    }
}

/// The working file of repo-relative `rel` (checked with
/// `divider_proto::changes::check_path`).
pub fn file(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for c in rel.split('/') {
        p.push(c);
    }
    p
}

/// A path from git's output (bytes) as UTF-8 and whether it was lossy.
pub fn name(bytes: &[u8]) -> (String, bool) {
    match std::str::from_utf8(bytes) {
        Ok(s) => (s.to_owned(), false),
        Err(_) => (String::from_utf8_lossy(bytes).into_owned(), true),
    }
}

/// `a/<path>` as git writes it in headers: C-quoted when it holds `"`,
/// `\`, control characters or non-UTF-8 bytes.
pub fn quoted(prefix: &str, path: &[u8]) -> String {
    let needs = path
        .iter()
        .any(|&b| b == b'"' || b == b'\\' || b < 0x20 || b == 0x7f)
        || std::str::from_utf8(path).is_err();
    if !needs {
        return format!("{prefix}{}", String::from_utf8_lossy(path));
    }
    let mut s = String::from("\"");
    s.push_str(prefix);
    let mut i = 0;
    while i < path.len() {
        let b = path[i];
        match b {
            b'"' => s.push_str("\\\""),
            b'\\' => s.push_str("\\\\"),
            b'\t' => s.push_str("\\t"),
            b'\n' => s.push_str("\\n"),
            b'\r' => s.push_str("\\r"),
            0x07 => s.push_str("\\a"),
            0x08 => s.push_str("\\b"),
            0x0b => s.push_str("\\v"),
            0x0c => s.push_str("\\f"),
            b if b < 0x20 || b == 0x7f => s.push_str(&format!("\\{b:03o}")),
            b if b < 0x80 => s.push(b as char),
            _ => {
                // Valid UTF-8 sequences stay (core.quotePath=false); invalid
                // bytes are octal-escaped.
                let len = utf8_len(b);
                match path
                    .get(i..i + len)
                    .and_then(|c| std::str::from_utf8(c).ok())
                {
                    Some(c) => {
                        s.push_str(c);
                        i += len;
                        continue;
                    }
                    None => s.push_str(&format!("\\{b:03o}")),
                }
            }
        }
        i += 1;
    }
    s.push('"');
    s
}

fn utf8_len(first: u8) -> usize {
    match first {
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::super::testkit::{self, Repo};
    use super::*;

    #[test]
    fn a_subfolder_resolves_to_its_working_tree() {
        let repo = Repo::new("paths-sub");
        repo.write("src/deep/x.rs", "x");
        let git = testkit::git("paths-sub");
        let r = resolve(&git, &repo.root.join("src/deep")).unwrap();
        assert_eq!(r.root, repo.root);
        assert_eq!(r.common_dir, repo.root.join(".git"));
        let f = resolve(&git, &repo.root.join("src/deep/x.rs")).unwrap();
        assert_eq!(f.root, repo.root);
    }

    #[test]
    fn a_linked_worktree_has_its_own_root_and_the_shared_common_dir() {
        let repo = Repo::new("paths-wt");
        let other = repo.root.parent().unwrap().join("other");
        repo.git(&["worktree", "add", "-q", other.to_str().unwrap()]);
        let git = testkit::git("paths-wt");
        let r = resolve(&git, &other).unwrap();
        assert_eq!(r.root, std::fs::canonicalize(&other).unwrap());
        assert_eq!(r.common_dir, repo.root.join(".git"));
        assert_ne!(r.git_dir, r.common_dir);
    }

    #[test]
    fn outside_a_repository_is_111() {
        // The temp dir sits inside this checkout; `/` is in no repository.
        let d = Path::new("/");
        let git = testkit::git("paths-none");
        let e = resolve(&git, d).unwrap_err();
        assert_eq!(e.rpc().code, code::CHANGES_NOT_A_REPOSITORY);
        let missing = resolve(&git, &d.join("gone")).unwrap_err();
        assert_eq!(missing.rpc().code, code::CHANGES_NOT_A_REPOSITORY);
    }

    #[test]
    fn abs_paths_use_the_host_form() {
        assert_eq!(abs("/r", "src/a.rs", Platform::Unix), "/r/src/a.rs");
        assert_eq!(abs("/", "a", Platform::Unix), "/a");
        assert_eq!(
            abs(r"C:\work\api", "src/a.rs", Platform::Windows),
            r"C:\work\api\src\a.rs"
        );
        assert_eq!(abs(r"D:\", "a/b", Platform::Windows), r"D:\a\b");
        assert_eq!(native_path("C:/x/y", Platform::Windows), r"C:\x\y");
    }

    #[test]
    fn header_paths_are_c_quoted_like_git() {
        assert_eq!(quoted("a/", b"src/main.rs"), "a/src/main.rs");
        assert_eq!(quoted("a/", "zażółć.txt".as_bytes()), "a/zażółć.txt");
        assert_eq!(quoted("b/", b"say \"hi\""), "\"b/say \\\"hi\\\"\"");
        assert_eq!(quoted("a/", b"tab\there"), "\"a/tab\\there\"");
        assert_eq!(quoted("a/", b"bad\xff"), "\"a/bad\\377\"");
        assert_eq!(name(b"bad\xff"), ("bad\u{fffd}".to_owned(), true));
    }
}
