//! File lists (spec 017 research R3, R8): the working tree against HEAD
//! plus untracked files, and the files of a turn between two trees. Parsers
//! of `diff --raw --numstat -z` and `status --porcelain=v2 -z`.

use std::collections::{BTreeSet, HashMap};

use divider_proto::changes::{ChangeEntry, ChangeKind, Group, HeadInfo, MAX_ENTRIES};
use sha2::{Digest, Sha256};

use super::git::{Git, GitError, Kind};
use super::paths::{self, Root};
use crate::fs::path::Platform;

/// One record of `diff --raw --numstat -z`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawEntry {
    pub status: u8,
    pub old_mode: String,
    pub new_mode: String,
    pub path: Vec<u8>,
    pub old_path: Option<Vec<u8>>,
    /// `None` for binary files.
    pub counts: Option<(u32, u32)>,
}

impl RawEntry {
    pub fn kind(&self) -> ChangeKind {
        if self.old_mode == "160000" || self.new_mode == "160000" {
            return ChangeKind::Submodule;
        }
        match self.status {
            b'A' => ChangeKind::Added,
            b'D' => ChangeKind::Deleted,
            b'R' => ChangeKind::Renamed,
            b'C' => ChangeKind::Copied,
            b'T' => ChangeKind::Typechange,
            b'U' => ChangeKind::Conflicted,
            _ => ChangeKind::Modified,
        }
    }
}

/// Parses `git diff[-tree] --raw --numstat -z [-M]` output.
pub fn parse_raw_numstat(out: &[u8]) -> Vec<RawEntry> {
    let mut tokens = out.split(|&b| b == 0).peekable();
    let mut entries: Vec<RawEntry> = Vec::new();
    let mut counts: HashMap<Vec<u8>, Option<(u32, u32)>> = HashMap::new();
    while let Some(t) = tokens.next() {
        if t.is_empty() {
            continue;
        }
        if t[0] == b':' {
            // :<old mode> <new mode> <old oid> <new oid> <status>[score]
            let head = String::from_utf8_lossy(&t[1..]).into_owned();
            let f: Vec<&str> = head.split(' ').collect();
            if f.len() < 5 {
                continue;
            }
            let status = f[4].bytes().next().unwrap_or(b'M');
            let first = tokens.next().unwrap_or_default().to_vec();
            let (path, old_path) = if status == b'R' || status == b'C' {
                let second = tokens.next().unwrap_or_default().to_vec();
                (second, Some(first))
            } else {
                (first, None)
            };
            if let Some(e) = entries.iter_mut().find(|e| e.path == path) {
                // Unmerged paths can come twice; the conflict wins.
                if status == b'U' {
                    e.status = b'U';
                }
                continue;
            }
            entries.push(RawEntry {
                status,
                old_mode: f[0].to_owned(),
                new_mode: f[1].to_owned(),
                path,
                old_path,
                counts: None,
            });
        } else {
            // <adds>\t<dels>\t<path>  or  <adds>\t<dels>\t + <old> + <new>
            let mut parts = t.splitn(3, |&b| b == b'\t');
            let (Some(a), Some(d), Some(p)) = (parts.next(), parts.next(), parts.next()) else {
                continue;
            };
            let path = if p.is_empty() {
                let _old = tokens.next();
                tokens.next().unwrap_or_default().to_vec()
            } else {
                p.to_vec()
            };
            let num = |b: &[u8]| std::str::from_utf8(b).ok().and_then(|s| s.parse().ok());
            counts.insert(path, num(a).zip(num(d)));
        }
    }
    for e in &mut entries {
        e.counts = counts.get(&e.path).copied().flatten();
    }
    entries
}

/// From `status --porcelain=v2 -z --no-renames`: untracked and conflicted
/// paths.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StatusParts {
    pub untracked: Vec<Vec<u8>>,
    pub conflicted: BTreeSet<Vec<u8>>,
}

pub fn parse_status(out: &[u8]) -> StatusParts {
    let mut parts = StatusParts::default();
    for t in out.split(|&b| b == 0) {
        match t.first() {
            Some(b'?') if t.len() > 2 => parts.untracked.push(t[2..].to_vec()),
            Some(b'u') => {
                // u XY sub m1 m2 m3 mW h1 h2 h3 <path>
                if let Some(p) = nth_field_rest(t, 10) {
                    parts.conflicted.insert(p.to_vec());
                }
            }
            _ => {}
        }
    }
    parts
}

/// The bytes after the `n`-th space.
fn nth_field_rest(t: &[u8], n: usize) -> Option<&[u8]> {
    let mut seen = 0;
    for (i, &b) in t.iter().enumerate() {
        if b == b' ' {
            seen += 1;
            if seen == n {
                return Some(&t[i + 1..]);
            }
        }
    }
    None
}

/// The changes since HEAD.
#[derive(Debug, Clone)]
pub struct HeadList {
    pub head: HeadInfo,
    pub entries: Vec<ChangeEntry>,
    pub total: u32,
    pub capped: bool,
    pub fingerprint: [u8; 32],
}

/// HEAD's commit and branch.
pub fn head_info(git: &Git, root: &Root) -> Result<HeadInfo, GitError> {
    let commit = git
        .cmd(&root.root)
        .args(["rev-parse", "--verify", "-q", "HEAD"])
        .run(Kind::List)?;
    let branch = git
        .cmd(&root.root)
        .args(["symbolic-ref", "-q", "--short", "HEAD"])
        .run(Kind::List)?;
    Ok(HeadInfo {
        commit: commit.ok().then(|| commit.line()),
        branch: branch.ok().then(|| branch.line()).filter(|b| !b.is_empty()),
        unborn: !commit.ok(),
    })
}

/// The empty tree's id in this repository's object format.
pub fn empty_tree(git: &Git, root: &Root) -> Result<String, GitError> {
    Ok(git
        .cmd(&root.root)
        .args(["hash-object", "-t", "tree", "--stdin"])
        .stdin(Vec::new())
        .ok(Kind::List)?
        .line())
}

/// Working tree vs HEAD (index ignored) + untracked files.
pub fn head(git: &Git, root: &Root) -> Result<HeadList, GitError> {
    let _slot = git.slots.take();
    let head = head_info(git, root)?;
    let base = match &head.commit {
        Some(c) => c.clone(),
        None => empty_tree(git, root)?,
    };
    let diff = git
        .cmd(&root.root)
        .args([
            "diff",
            base.as_str(),
            "--raw",
            "--numstat",
            "-z",
            "-M",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            "--",
        ])
        .ok(Kind::List)?;
    let status = git
        .cmd(&root.root)
        .args([
            "status",
            "--porcelain=v2",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
            "--no-renames",
        ])
        .ok(Kind::List)?;
    let mut h = Sha256::new();
    h.update(base.as_bytes());
    h.update([0]);
    h.update(&diff.stdout);
    h.update([0]);
    h.update(&status.stdout);

    let shown = root.shown();
    let raw = parse_raw_numstat(&diff.stdout);
    let st = parse_status(&status.stdout);
    // A rewrite with the same line counts prints the same lines: the
    // changed files' sizes and times go into the fingerprint too.
    for p in raw.iter().map(|r| &r.path).chain(st.untracked.iter()) {
        if let Ok(m) = std::fs::symlink_metadata(raw_path(&root.root, p)) {
            h.update(m.len().to_le_bytes());
            if let Ok(t) = m.modified()
                && let Ok(d) = t.duration_since(std::time::UNIX_EPOCH)
            {
                h.update(d.as_nanos().to_le_bytes());
            }
        }
    }
    let fingerprint: [u8; 32] = h.finalize().into();
    let mut changed: Vec<ChangeEntry> = raw
        .iter()
        .map(|r| {
            let mut e = entry(&shown, r, Group::Changed);
            if st.conflicted.contains(&r.path) {
                e.kind = ChangeKind::Conflicted;
            }
            e
        })
        .collect();
    for c in &st.conflicted {
        if !raw.iter().any(|r| &r.path == c) {
            let (path, lossy) = paths::name(c);
            changed.push(ChangeEntry {
                abs: paths::abs(&shown, &path, Platform::HOST),
                path,
                old_path: None,
                group: Group::Changed,
                kind: ChangeKind::Conflicted,
                adds: None,
                dels: None,
                binary: false,
                size: None,
                skipped: false,
                lossy,
            });
        }
    }
    changed.sort_by(|a, b| a.path.cmp(&b.path));
    let mut untracked: Vec<ChangeEntry> = st
        .untracked
        .iter()
        .map(|p| {
            let (path, lossy) = paths::name(p);
            let size = std::fs::symlink_metadata(raw_path(&root.root, p))
                .ok()
                .map(|m| m.len());
            ChangeEntry {
                abs: paths::abs(&shown, &path, Platform::HOST),
                path,
                old_path: None,
                group: Group::Untracked,
                kind: ChangeKind::Added,
                adds: None,
                dels: None,
                binary: false,
                size,
                skipped: false,
                lossy,
            }
        })
        .collect();
    untracked.sort_by(|a, b| a.path.cmp(&b.path));
    let total = changed.len() + untracked.len();
    let mut entries = changed;
    entries.append(&mut untracked);
    let capped = entries.len() > MAX_ENTRIES;
    entries.truncate(MAX_ENTRIES);
    Ok(HeadList {
        head,
        entries,
        total: total as u32,
        capped,
        fingerprint,
    })
}

/// A path from git's output as an OS path under `root` (non-UTF-8 bytes
/// kept on Unix).
pub fn raw_path(root: &std::path::Path, rel: &[u8]) -> std::path::PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        root.join(std::ffi::OsStr::from_bytes(rel))
    }
    #[cfg(not(unix))]
    {
        paths::file(root, &String::from_utf8_lossy(rel))
    }
}

pub fn entry(shown_root: &str, r: &RawEntry, group: Group) -> ChangeEntry {
    let (path, lossy) = paths::name(&r.path);
    let old_path = r.old_path.as_deref().map(|p| paths::name(p).0);
    ChangeEntry {
        abs: paths::abs(shown_root, &path, Platform::HOST),
        path,
        old_path,
        group,
        kind: r.kind(),
        adds: r.counts.map(|c| c.0),
        dels: r.counts.map(|c| c.1),
        binary: r.counts.is_none() && r.kind() != ChangeKind::Submodule,
        size: None,
        skipped: false,
        lossy,
    }
}

/// Files changed between two trees (`diff-tree -r -M`), with `skipped`
/// paths of either checkpoint marked as not captured.
pub fn between(
    git: &Git,
    root: &Root,
    from: &str,
    to: &str,
    skipped: &BTreeSet<String>,
) -> Result<(Vec<ChangeEntry>, u32, bool), GitError> {
    let _slot = git.slots.take();
    let out = git
        .cmd(&root.root)
        .args([
            "diff-tree",
            "-r",
            "-M",
            "--raw",
            "--numstat",
            "-z",
            "--no-ext-diff",
            from,
            to,
            "--",
        ])
        .ok(Kind::List)?;
    let shown = root.shown();
    let mut entries: Vec<ChangeEntry> = parse_raw_numstat(&out.stdout)
        .iter()
        .map(|r| {
            let mut e = entry(&shown, r, Group::Changed);
            if skipped.contains(&e.path) {
                mark_skipped(&mut e);
            }
            e
        })
        .collect();
    for s in skipped {
        if !entries.iter().any(|e| &e.path == s) {
            let mut e = ChangeEntry {
                abs: paths::abs(&shown, s, Platform::HOST),
                path: s.clone(),
                old_path: None,
                group: Group::Changed,
                kind: ChangeKind::Modified,
                adds: None,
                dels: None,
                binary: false,
                size: None,
                skipped: true,
                lossy: false,
            };
            mark_skipped(&mut e);
            entries.push(e);
        }
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    let total = entries.len() as u32;
    let capped = entries.len() > MAX_ENTRIES;
    entries.truncate(MAX_ENTRIES);
    Ok((entries, total, capped))
}

/// Not captured: never shown as added or deleted, no counts.
fn mark_skipped(e: &mut ChangeEntry) {
    e.skipped = true;
    e.adds = None;
    e.dels = None;
    e.binary = false;
    if matches!(e.kind, ChangeKind::Added | ChangeKind::Deleted) {
        e.kind = ChangeKind::Modified;
    }
}

#[cfg(test)]
mod tests {
    use super::super::paths::resolve;
    use super::super::testkit::{self, Repo};
    use super::*;

    fn list(repo: &Repo) -> HeadList {
        let git = testkit::git("list");
        let root = resolve(&git, &repo.root).unwrap();
        head(&git, &root).unwrap()
    }

    fn find<'a>(l: &'a HeadList, p: &str) -> &'a ChangeEntry {
        l.entries
            .iter()
            .find(|e| e.path == p)
            .unwrap_or_else(|| panic!("{p} not in {:?}", l.entries))
    }

    #[test]
    fn raw_and_numstat_records_combine() {
        let out = b":100644 100644 aaa bbb M\0src/a.rs\0:100644 100644 ccc ddd R086\0old.rs\0new.rs\0:000000 160000 000 eee A\0sub\0:100644 100644 f g M\0logo.png\x003\t1\tsrc/a.rs\x001\t0\t\0old.rs\0new.rs\0-\t-\tlogo.png\0";
        let r = parse_raw_numstat(out);
        assert_eq!(r.len(), 4);
        assert_eq!(r[0].counts, Some((3, 1)));
        assert_eq!(r[1].kind(), ChangeKind::Renamed);
        assert_eq!(r[1].path, b"new.rs");
        assert_eq!(r[1].old_path.as_deref(), Some(&b"old.rs"[..]));
        assert_eq!(r[1].counts, Some((1, 0)));
        assert_eq!(r[2].kind(), ChangeKind::Submodule);
        assert_eq!(r[3].counts, None);
    }

    #[test]
    fn status_gives_untracked_and_conflicted_paths() {
        let out = b"1 .M N... 100644 100644 100644 a b x.rs\0? new file.txt\0u UU N... 100644 100644 100644 100644 h1 h2 h3 both.rs\0! ignored\0";
        let s = parse_status(out);
        assert_eq!(s.untracked, vec![b"new file.txt".to_vec()]);
        assert!(s.conflicted.contains(&b"both.rs"[..]));
    }

    #[test]
    fn every_kind_is_listed_and_the_owner_state_is_unchanged() {
        let repo = Repo::new("list-kinds");
        repo.write("del.txt", "bye\n");
        repo.write(
            "old.txt",
            "a long enough line to detect a rename\nline 2\nline 3\n",
        );
        repo.write("logo.bin", [0u8, 1, 2, 3]);
        repo.write("mode.sh", "echo\n");
        repo.commit("more");
        repo.git(&["add", "-A"]); // the owner's index has something staged
        let before = repo.snapshot();
        repo.write("a.txt", "one\nTWO\nthree\nfour\n");
        repo.remove("del.txt");
        std::fs::rename(repo.root.join("old.txt"), repo.root.join("new.txt")).unwrap();
        repo.write("logo.bin", [0u8, 9, 9]);
        repo.write("fresh/untracked.md", "hello");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                repo.root.join("mode.sh"),
                std::fs::Permissions::from_mode(0o755),
            )
            .unwrap();
        }
        let l = list(&repo);
        assert_eq!(repo.snapshot(), before);
        let a = find(&l, "a.txt");
        assert_eq!(
            (a.kind, a.adds, a.dels),
            (ChangeKind::Modified, Some(2), Some(1))
        );
        assert_eq!(find(&l, "del.txt").kind, ChangeKind::Deleted);
        let d = find(&l, "logo.bin");
        assert!(d.binary && d.adds.is_none());
        // Renames need the new file in git's view: untracked new.txt shows
        // as untracked + deleted old.txt (index ignored, as `git diff HEAD`).
        assert_eq!(find(&l, "old.txt").kind, ChangeKind::Deleted);
        let u = find(&l, "fresh/untracked.md");
        assert_eq!((u.group, u.size), (Group::Untracked, Some(5)));
        assert_eq!(u.abs, format!("{}/fresh/untracked.md", repo.root.display()));
        #[cfg(unix)]
        assert_eq!(find(&l, "mode.sh").kind, ChangeKind::Modified);
        // Changed before untracked, each by path.
        let groups: Vec<Group> = l.entries.iter().map(|e| e.group).collect();
        assert!(
            groups
                .windows(2)
                .all(|w| w[0] == w[1] || w[1] == Group::Untracked)
        );
        assert_eq!(l.head.branch.as_deref(), Some("main"));
        assert!(!l.head.unborn);
        // A staged rename is seen as a rename against HEAD.
        repo.git(&["add", "-A"]);
        let l = list(&repo);
        let r = find(&l, "new.txt");
        assert_eq!(r.kind, ChangeKind::Renamed);
        assert_eq!(r.old_path.as_deref(), Some("old.txt"));
    }

    #[test]
    fn an_unborn_repository_compares_with_the_empty_tree() {
        let repo = Repo::unborn("list-unborn");
        repo.write("x.txt", "x\n");
        repo.git(&["add", "x.txt"]);
        repo.write("y.txt", "y\n");
        let l = list(&repo);
        assert!(l.head.unborn);
        assert_eq!(l.head.branch.as_deref(), Some("main"));
        assert_eq!(find(&l, "x.txt").kind, ChangeKind::Added);
        assert_eq!(find(&l, "y.txt").group, Group::Untracked);
    }

    #[test]
    fn a_merge_conflict_is_conflicted() {
        let repo = Repo::new("list-conflict");
        repo.git(&["checkout", "-q", "-b", "side"]);
        repo.write("a.txt", "side\n");
        repo.commit("side");
        repo.git(&["checkout", "-q", "main"]);
        repo.write("a.txt", "main\n");
        repo.commit("main");
        let out = testkit::owner_cmd(&repo.root, &["merge", "-q", "side"])
            .output()
            .unwrap();
        assert!(!out.status.success());
        let l = list(&repo);
        assert_eq!(find(&l, "a.txt").kind, ChangeKind::Conflicted);
    }

    #[test]
    fn a_submodule_change_is_a_submodule() {
        let sub = Repo::new("list-sub-inner");
        let repo = Repo::new("list-sub");
        testkit::owner_cmd(
            &repo.root,
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                sub.root.to_str().unwrap(),
                "vendor",
            ],
        )
        .status()
        .unwrap();
        repo.commit("sub");
        let inner = repo.root.join("vendor");
        std::fs::write(inner.join("a.txt"), "changed\n").unwrap();
        testkit::run(&inner, &["commit", "-q", "-am", "inner"]);
        let l = list(&repo);
        assert_eq!(find(&l, "vendor").kind, ChangeKind::Submodule);
    }

    #[cfg(unix)]
    #[test]
    fn a_non_utf8_name_is_lossy() {
        use std::os::unix::ffi::OsStrExt;
        let repo = Repo::new("list-lossy");
        let name = std::ffi::OsStr::from_bytes(b"bad\xff.txt");
        std::fs::write(repo.root.join(name), "x").unwrap();
        let l = list(&repo);
        let e = l.entries.iter().find(|e| e.lossy).expect("lossy entry");
        assert_eq!(e.path, "bad\u{fffd}.txt");
        assert_eq!(e.size, Some(1));
    }

    #[test]
    fn more_than_5000_entries_are_capped_with_the_total() {
        let repo = Repo::new("list-cap");
        for i in 0..6000 {
            std::fs::write(repo.root.join(format!("f{i:05}")), "").unwrap();
        }
        let before = repo.snapshot();
        let l = list(&repo);
        assert_eq!(l.entries.len(), MAX_ENTRIES);
        assert_eq!(l.total, 6000);
        assert!(l.capped);
        assert_eq!(repo.snapshot(), before);
    }

    #[test]
    fn the_fingerprint_follows_the_content() {
        let repo = Repo::new("list-fp");
        let a = list(&repo).fingerprint;
        assert_eq!(list(&repo).fingerprint, a);
        repo.write("a.txt", "changed\n");
        let b = list(&repo).fingerprint;
        assert_ne!(a, b);
        repo.write("n.txt", "new\n");
        assert_ne!(list(&repo).fingerprint, b);
    }
}
