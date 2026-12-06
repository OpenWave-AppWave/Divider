//! Per-file diffs (spec 017 research R7, contracts/git.md "Per-file diff"):
//! the older and newer blobs of a scope, git's histogram hunks of the blob
//! pair, and Divider's own header so every scope looks the same and the
//! hunks are exactly the ones a restore recomputes.

use divider_proto::changes::{DiffHeader, Hunk, MAX_PATCH, Restorable, Side, reason};

use super::git::{Git, GitError, Kind};
use super::paths::{self, Root};
use crate::fs::path::Platform;

/// The newer side of a scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Newer {
    /// A checkpoint (end or next).
    Commit(String),
    /// The working file now (scope head, running turn).
    Work,
}

/// One file of one scope.
#[derive(Debug, Clone)]
pub struct Spec<'a> {
    /// The older commit; `None` = the empty tree (unborn HEAD).
    pub older: Option<&'a str>,
    pub newer: Newer,
    pub path: &'a str,
    pub old_path: Option<&'a str>,
    /// Not captured in the scope's checkpoints.
    pub skipped: bool,
}

/// A side in a commit: `ls-tree` mode and object id.
pub fn tree_side(
    git: &Git,
    root: &Root,
    commit: &str,
    path: &str,
) -> Result<Option<Side>, GitError> {
    let out = git
        .cmd(&root.root)
        .args(["ls-tree", "-z", commit, "--", path])
        .ok(Kind::Diff)?;
    for rec in out.stdout.split(|&b| b == 0) {
        // <mode> SP <type> SP <oid> TAB <path>
        let Some(tab) = rec.iter().position(|&b| b == b'\t') else {
            continue;
        };
        if &rec[tab + 1..] != path.as_bytes() {
            continue;
        }
        let head = String::from_utf8_lossy(&rec[..tab]);
        let f: Vec<&str> = head.split(' ').collect();
        if f.len() == 3 && f[1] != "tree" {
            return Ok(Some(Side {
                mode: f[0].to_owned(),
                blob: f[2].to_owned(),
            }));
        }
    }
    Ok(None)
}

/// The working file as a blob (`write`: stored with `hash-object -w`, as
/// `add` would, clean filters applied). Absent → `None`.
pub fn work_side(
    git: &Git,
    root: &Root,
    path: &str,
    write: bool,
    mode_hint: Option<&str>,
) -> Result<Option<Side>, GitError> {
    let file = paths::file(&root.root, path);
    let Ok(m) = std::fs::symlink_metadata(&file) else {
        return Ok(None);
    };
    let w = if write { &["-w"][..] } else { &[][..] };
    if m.file_type().is_symlink() {
        let target = std::fs::read_link(&file).map_err(|e| GitError::Io(e.to_string()))?;
        let blob = git
            .cmd(&root.root)
            .arg("hash-object")
            .args(w)
            .args(["--stdin", "--no-filters"])
            .stdin(target.as_os_str().as_encoded_bytes().to_vec())
            .ok(Kind::Diff)?
            .line();
        return Ok(Some(Side {
            blob,
            mode: "120000".into(),
        }));
    }
    if !m.is_file() {
        return Ok(None);
    }
    let blob = git
        .cmd(&root.root)
        .arg("hash-object")
        .args(w)
        .arg(format!("--path={path}"))
        .arg("--")
        .arg(&file)
        .ok(Kind::Diff)?
        .line();
    Ok(Some(Side {
        blob,
        mode: file_mode(&m, mode_hint),
    }))
}

/// `100755` when any execute bit is set (Unix); Windows keeps the older
/// side's mode (no execute bit there).
fn file_mode(m: &std::fs::Metadata, hint: Option<&str>) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = hint;
        if m.permissions().mode() & 0o111 != 0 {
            "100755".into()
        } else {
            "100644".into()
        }
    }
    #[cfg(not(unix))]
    {
        let _ = m;
        match hint {
            Some("100755") => "100755".into(),
            _ => "100644".into(),
        }
    }
}

/// A submodule's checked-out commit (gitlink of the working tree).
fn work_gitlink(git: &Git, root: &Root, path: &str) -> Option<Side> {
    let dir = paths::file(&root.root, path);
    let out = git
        .cmd(&dir)
        .args(["rev-parse", "--verify", "-q", "HEAD"])
        .run(Kind::Diff)
        .ok()?;
    out.ok().then(|| Side {
        blob: out.line(),
        mode: "160000".into(),
    })
}

/// `git hash-object -t blob --stdin` of nothing, stored.
pub fn empty_blob(git: &Git, root: &Root) -> Result<String, GitError> {
    Ok(git
        .cmd(&root.root)
        .args(["hash-object", "-w", "-t", "blob", "--stdin"])
        .stdin(Vec::new())
        .ok(Kind::Diff)?
        .line())
}

/// The histogram hunks of `old` → `new` (absent sides as the empty blob),
/// without git's header; `Err(TooLarge)` above 4 MiB; `None` for binary.
pub fn blob_hunks(
    git: &Git,
    root: &Root,
    old: Option<&str>,
    new: Option<&str>,
) -> Result<Option<Vec<u8>>, GitError> {
    let empty = if old.is_none() || new.is_none() {
        Some(empty_blob(git, root)?)
    } else {
        None
    };
    let a = old.or(empty.as_deref()).expect("set");
    let b = new.or(empty.as_deref()).expect("set");
    let out = git
        .cmd(&root.root)
        .args([
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--histogram",
            "-U3",
            a,
            b,
        ])
        .limit(MAX_PATCH + 64 * 1024)
        .ok(Kind::Diff)?;
    Ok(strip_git_header(&out.stdout).map(<[u8]>::to_vec))
}

/// The bytes from the first `@@` line on; `None` when git says binary.
pub fn strip_git_header(out: &[u8]) -> Option<&[u8]> {
    let mut at = 0;
    while at < out.len() {
        let line_end = out[at..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(out.len(), |n| at + n + 1);
        let line = &out[at..line_end];
        if line.starts_with(b"@@") {
            return Some(&out[at..]);
        }
        if line.starts_with(b"Binary files ") || line.starts_with(b"GIT binary patch") {
            return None;
        }
        at = line_end;
    }
    Some(&[])
}

/// The `@@ -a,b +c,d @@` lines of a patch body.
pub fn parse_hunks(body: &[u8]) -> Vec<Hunk> {
    let mut hunks = Vec::new();
    for line in body.split(|&b| b == b'\n') {
        if !line.starts_with(b"@@ ") {
            continue;
        }
        let text = String::from_utf8_lossy(line).into_owned();
        let Some(spec) = text.strip_prefix("@@ ").and_then(|s| s.split(" @@").next()) else {
            continue;
        };
        let mut parts = spec.split(' ');
        let (Some(o), Some(n)) = (parts.next(), parts.next()) else {
            continue;
        };
        let range = |s: &str, sign: char| -> Option<(u32, u32)> {
            let s = s.strip_prefix(sign)?;
            match s.split_once(',') {
                Some((a, b)) => Some((a.parse().ok()?, b.parse().ok()?)),
                None => Some((s.parse().ok()?, 1)),
            }
        };
        if let (Some((os, ol)), Some((ns, nl))) = (range(o, '-'), range(n, '+')) {
            hunks.push(Hunk {
                old_start: os,
                old_lines: ol,
                new_start: ns,
                new_lines: nl,
                header: text.trim_end_matches('\r').to_owned(),
            });
        }
    }
    hunks
}

/// Divider's header for a patch (contracts/git.md).
pub fn header_text(
    path: &str,
    old_path: Option<&str>,
    old: Option<&Side>,
    new: Option<&Side>,
) -> String {
    let a = old_path.unwrap_or(path);
    let short = |s: Option<&Side>| match s {
        Some(s) => s.blob.chars().take(7).collect::<String>(),
        None => "0000000".into(),
    };
    let mut h = format!(
        "diff --git {} {}\n",
        paths::quoted("a/", a.as_bytes()),
        paths::quoted("b/", path.as_bytes())
    );
    match (old, new) {
        (None, Some(n)) => h.push_str(&format!("new file mode {}\n", n.mode)),
        (Some(o), None) => h.push_str(&format!("deleted file mode {}\n", o.mode)),
        (Some(o), Some(n)) if o.mode != n.mode => {
            h.push_str(&format!("old mode {}\nnew mode {}\n", o.mode, n.mode));
        }
        _ => {}
    }
    if old.is_some() && new.is_some() && a != path {
        h.push_str(&format!("rename from {a}\nrename to {path}\n"));
    }
    h.push_str(&format!("index {}..{}", short(old), short(new)));
    if let (Some(o), Some(n)) = (old, new)
        && o.mode == n.mode
    {
        h.push_str(&format!(" {}", o.mode));
    }
    h.push('\n');
    h.push_str(&match old {
        Some(_) => format!("--- {}\n", paths::quoted("a/", a.as_bytes())),
        None => "--- /dev/null\n".into(),
    });
    h.push_str(&match new {
        Some(_) => format!("+++ {}\n", paths::quoted("b/", path.as_bytes())),
        None => "+++ /dev/null\n".into(),
    });
    h
}

fn size_of(git: &Git, root: &Root, side: Option<&Side>) -> Option<u64> {
    let s = side?;
    let out = git
        .cmd(&root.root)
        .args(["cat-file", "-s", &s.blob])
        .run(Kind::Diff)
        .ok()?;
    out.line().parse().ok()
}

/// The header and patch bytes of one file in one scope.
pub fn file_diff(git: &Git, root: &Root, spec: &Spec) -> Result<(DiffHeader, Vec<u8>), GitError> {
    let _slot = git.slots.take();
    let old_name = spec.old_path.unwrap_or(spec.path);
    let old = match spec.older {
        Some(c) => tree_side(git, root, c, old_name)?,
        None => None,
    };
    let lossy = spec.path.contains('\u{fffd}');
    let gitlink = old.as_ref().is_some_and(|s| s.mode == "160000");
    let (new, current) = match &spec.newer {
        Newer::Commit(c) => {
            let new = tree_side(git, root, c, spec.path)?;
            let hint = new.as_ref().or(old.as_ref()).map(|s| s.mode.clone());
            let current = if gitlink || new.as_ref().is_some_and(|s| s.mode == "160000") {
                work_gitlink(git, root, spec.path)
            } else {
                work_side(git, root, spec.path, false, hint.as_deref())?
            };
            (new, current)
        }
        Newer::Work => {
            let hint = old.as_ref().map(|s| s.mode.clone());
            let new = if gitlink || is_gitlink_dir(root, spec.path) {
                work_gitlink(git, root, spec.path)
            } else {
                work_side(git, root, spec.path, true, hint.as_deref())?
            };
            (new.clone(), new)
        }
    };
    let submodule = [&old, &new]
        .iter()
        .any(|s| s.as_ref().is_some_and(|s| s.mode == "160000"));
    let mut h = DiffHeader {
        path: spec.path.to_owned(),
        old_path: spec.old_path.map(str::to_owned),
        current: current.clone(),
        skipped: spec.skipped,
        submodule,
        ..DiffHeader::default()
    };
    if old == new && !spec.skipped && spec.old_path.is_none_or(|o| o == spec.path) {
        // Not changed in this scope: "no longer changed".
        h.restore = Restorable {
            file: false,
            hunks: false,
            reason: Some(reason::UNCHANGED.into()),
        };
        return Ok((h, Vec::new()));
    }
    h.old = old.clone();
    h.new = new.clone();
    let mut why: Option<&str> = None;
    if submodule {
        why = Some(reason::SUBMODULE);
    } else if spec.skipped {
        why = Some(reason::NOT_CAPTURED);
    } else if lossy {
        why = Some(reason::LOSSY_NAME);
    } else if cfg!(windows) && old.as_ref().is_some_and(|s| s.mode == "120000") {
        why = Some(reason::SYMLINK);
    }
    if spec.skipped {
        h.restore = Restorable {
            file: false,
            hunks: false,
            reason: why.map(str::to_owned),
        };
        return Ok((h, Vec::new()));
    }
    let mut patch = Vec::new();
    if submodule {
        let line = |s: &Option<Side>| s.as_ref().map(|s| s.blob.clone());
        let (a, b) = (line(&old), line(&new));
        let mut body = String::new();
        match (&a, &b) {
            (Some(a), Some(b)) => {
                body.push_str(&format!(
                    "@@ -1 +1 @@\n-Subproject commit {a}\n+Subproject commit {b}\n"
                ));
            }
            (Some(a), None) => body.push_str(&format!("@@ -1 +0,0 @@\n-Subproject commit {a}\n")),
            (None, Some(b)) => body.push_str(&format!("@@ -0,0 +1 @@\n+Subproject commit {b}\n")),
            (None, None) => {}
        }
        h.hunks = parse_hunks(body.as_bytes());
        patch.extend_from_slice(
            header_text(spec.path, spec.old_path, old.as_ref(), new.as_ref()).as_bytes(),
        );
        patch.extend_from_slice(body.as_bytes());
    } else {
        match blob_hunks(
            git,
            root,
            old.as_ref().map(|s| s.blob.as_str()),
            new.as_ref().map(|s| s.blob.as_str()),
        ) {
            Ok(Some(body)) => {
                h.hunks = parse_hunks(&body);
                patch.extend_from_slice(
                    header_text(spec.path, spec.old_path, old.as_ref(), new.as_ref()).as_bytes(),
                );
                patch.extend_from_slice(&body);
                if patch.len() > MAX_PATCH {
                    h.too_large = true;
                    patch.clear();
                }
            }
            Ok(None) => {
                h.binary = true;
                h.old_size = size_of(git, root, old.as_ref());
                h.new_size = size_of(git, root, new.as_ref());
            }
            Err(GitError::TooLarge) => {
                h.too_large = true;
                h.hunks.clear();
            }
            Err(e) => return Err(e),
        }
    }
    if h.too_large {
        h.hunks.clear();
    }
    let file = why.is_none();
    let mut hunks = file && !h.binary && !h.too_large && !h.hunks.is_empty() && new.is_some();
    if file && hunks && current != new {
        hunks = false;
        why = Some(reason::LATER_CHANGES);
    }
    if file && hunks && converted(git, root, spec.path, current.as_ref())? {
        hunks = false;
        why = Some(reason::CONVERTED);
    }
    if file && h.binary {
        why = Some(reason::BINARY);
    }
    h.restore = Restorable {
        file,
        hunks,
        reason: why.map(str::to_owned),
    };
    h.patch_len = patch.len() as u64;
    Ok((h, patch))
}

fn is_gitlink_dir(root: &Root, path: &str) -> bool {
    let p = paths::file(&root.root, path);
    std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()) && p.join(".git").exists()
}

/// The file's bytes on disk differ from its blob (line endings, filters):
/// hunk restores would not round-trip.
pub fn converted(
    git: &Git,
    root: &Root,
    path: &str,
    current: Option<&Side>,
) -> Result<bool, GitError> {
    let Some(cur) = current else {
        return Ok(false);
    };
    if cur.mode == "120000" {
        return Ok(false);
    }
    let raw = git
        .cmd(&root.root)
        .args(["hash-object", "--no-filters", "--"])
        .arg(paths::file(&root.root, path))
        .ok(Kind::Diff)?
        .line();
    Ok(raw != cur.blob)
}

/// Replaces hunk `h`'s new-side lines of `current` with its old-side
/// lines from `body` (one hunk's lines, `@@` excluded), byte-exact
/// including line endings and "\ No newline at end of file".
pub fn splice(current: &[u8], h: &Hunk, body: &[u8]) -> Option<Vec<u8>> {
    let lines = split_lines(current);
    // Old-side and new-side lines of the hunk, with their endings.
    let mut old_side: Vec<Vec<u8>> = Vec::new();
    let mut new_count = 0usize;
    let mut last_kind = b' ';
    for raw in split_lines(body) {
        let Some(&kind) = raw.first() else { continue };
        let text = &raw[1..];
        match kind {
            b' ' => {
                old_side.push(text.to_vec());
                new_count += 1;
            }
            b'-' => old_side.push(text.to_vec()),
            b'+' => new_count += 1,
            b'\\' => {
                // "\ No newline at end of file": the previous line had none.
                if matches!(last_kind, b' ' | b'-')
                    && let Some(l) = old_side.last_mut()
                {
                    strip_eol(l);
                }
                continue;
            }
            _ => return None,
        }
        last_kind = kind;
    }
    if new_count != h.new_lines as usize {
        return None;
    }
    // New-side range in `current` (1-based; a zero-length range sits after
    // line `new_start`).
    let start = if h.new_lines == 0 {
        h.new_start as usize
    } else {
        (h.new_start as usize).checked_sub(1)?
    };
    let end = start + h.new_lines as usize;
    if end > lines.len() {
        return None;
    }
    let mut out = Vec::with_capacity(current.len());
    for l in &lines[..start] {
        out.extend_from_slice(l);
    }
    // A line that lost its newline because it was last now needs one when
    // something follows it.
    if start > 0 && !ends_with_eol(&out) && (!old_side.is_empty() || end < lines.len()) {
        out.push(b'\n');
    }
    for (i, l) in old_side.iter().enumerate() {
        out.extend_from_slice(l);
        let more = i + 1 < old_side.len() || end < lines.len();
        if more && !ends_with_eol(l) {
            out.push(b'\n');
        }
    }
    for l in &lines[end..] {
        out.extend_from_slice(l);
    }
    Some(out)
}

fn ends_with_eol(b: &[u8]) -> bool {
    b.last() == Some(&b'\n')
}

fn strip_eol(l: &mut Vec<u8>) {
    if l.last() == Some(&b'\n') {
        l.pop();
        if l.last() == Some(&b'\r') {
            l.pop();
        }
    }
}

/// Lines with their endings kept.
fn split_lines(b: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, &c) in b.iter().enumerate() {
        if c == b'\n' {
            out.push(&b[start..=i]);
            start = i + 1;
        }
    }
    if start < b.len() {
        out.push(&b[start..]);
    }
    out
}

/// The body lines of hunk `index` in a patch body (from its `@@` line to
/// the next one).
pub fn hunk_body(body: &[u8], index: usize) -> Option<&[u8]> {
    let mut starts = Vec::new();
    let mut at = 0;
    while at < body.len() {
        if body[at..].starts_with(b"@@") {
            starts.push(at);
        }
        at = body[at..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(body.len(), |n| at + n + 1);
    }
    let s = *starts.get(index)?;
    let line_end = body[s..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(body.len(), |n| s + n + 1);
    let end = starts.get(index + 1).copied().unwrap_or(body.len());
    Some(&body[line_end..end])
}

/// The abs path of `path` under the root, host form.
pub fn abs_of(root: &Root, path: &str) -> String {
    paths::abs(&root.shown(), path, Platform::HOST)
}

/// `Path` of a working file.
pub fn work_path(root: &Root, path: &str) -> std::path::PathBuf {
    paths::file(&root.root, path)
}

/// Used by tests and restore: the full unified patch of two byte strings
/// through git (old → new), body only.
#[cfg(test)]
pub fn body_of(git: &Git, root: &Root, old: &[u8], new: &[u8]) -> Vec<u8> {
    let hash = |b: &[u8]| {
        git.cmd(&root.root)
            .args(["hash-object", "-w", "--stdin"])
            .stdin(b.to_vec())
            .ok(Kind::Diff)
            .unwrap()
            .line()
    };
    let (a, b) = (hash(old), hash(new));
    blob_hunks(git, root, Some(&a), Some(&b)).unwrap().unwrap()
}

#[cfg(test)]
mod tests {
    use super::super::capture::{self, Edge, Meta, Scratch};
    use super::super::paths::resolve;
    use super::super::testkit::{self, Repo};
    use super::*;

    fn ctx(name: &str) -> (Repo, std::sync::Arc<Git>, Root) {
        let repo = Repo::new(name);
        let git = testkit::git(name);
        let root = resolve(&git, &repo.root).unwrap();
        (repo, git, root)
    }

    fn head_spec<'a>(repo_head: &'a str, path: &'a str) -> Spec<'a> {
        Spec {
            older: Some(repo_head),
            newer: Newer::Work,
            path,
            old_path: None,
            skipped: false,
        }
    }

    /// `git apply --check` of `patch` on the older content succeeds and
    /// yields the newer.
    fn applies(repo: &Repo, patch: &[u8], older: Option<&[u8]>, newer: Option<&[u8]>, path: &str) {
        let d = testkit::scratch(&format!("apply-{}", path.replace('/', "_")));
        testkit::run(&d, &["init", "-q"]);
        if let Some(o) = older {
            let p = d.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, o).unwrap();
        }
        std::fs::write(d.join("p.diff"), patch).unwrap();
        testkit::run(&d, &["apply", "p.diff"]);
        match newer {
            Some(n) => assert_eq!(std::fs::read(d.join(path)).unwrap(), n),
            None => assert!(!d.join(path).exists()),
        }
        let _ = repo;
    }

    #[test]
    fn patches_of_every_kind_apply_to_the_older_content() {
        let (repo, git, root) = ctx("diff-kinds");
        repo.write("gone.txt", "bye\n");
        repo.commit("gone");
        let head = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
        repo.write("a.txt", "one\nTWO\nthree\nfour\n");
        repo.write("new/file.txt", "fresh\nfile\n");
        repo.remove("gone.txt");
        for (path, older, newer) in [
            (
                "a.txt",
                Some(&b"one\ntwo\nthree\n"[..]),
                Some(&b"one\nTWO\nthree\nfour\n"[..]),
            ),
            ("new/file.txt", None, Some(&b"fresh\nfile\n"[..])),
            ("gone.txt", Some(&b"bye\n"[..]), None),
        ] {
            let (h, patch) = file_diff(&git, &root, &head_spec(&head, path)).unwrap();
            assert_eq!(h.patch_len as usize, patch.len());
            assert!(h.restore.file, "{path}: {:?}", h.restore);
            applies(&repo, &patch, older, newer, path);
        }
        let (h, _) = file_diff(&git, &root, &head_spec(&head, "a.txt")).unwrap();
        assert_eq!(h.hunks.len(), 1);
        assert!(h.restore.hunks);
        assert_eq!(h.current, h.new);
    }

    #[test]
    fn a_rename_header_names_both_paths() {
        let (repo, git, root) = ctx("diff-rename");
        let head = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
        std::fs::rename(repo.root.join("a.txt"), repo.root.join("b.txt")).unwrap();
        let spec = Spec {
            old_path: Some("a.txt"),
            ..head_spec(&head, "b.txt")
        };
        let (h, patch) = file_diff(&git, &root, &spec).unwrap();
        let text = String::from_utf8(patch).unwrap();
        assert!(
            text.starts_with("diff --git a/a.txt b/b.txt\nrename from a.txt\nrename to b.txt\n"),
            "{text}"
        );
        assert!(h.unchanged() || h.hunks.is_empty());
    }

    #[test]
    fn binary_and_too_large_files_have_no_patch() {
        let (repo, git, root) = ctx("diff-binary");
        let head = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
        repo.write("logo.bin", [0u8, 1, 2, 0, 5]);
        let (h, patch) = file_diff(&git, &root, &head_spec(&head, "logo.bin")).unwrap();
        assert!(h.binary && patch.is_empty() && h.patch_len == 0);
        assert_eq!(h.new_size, Some(5));
        assert_eq!(h.restore.reason.as_deref(), Some(reason::BINARY));
        assert!(h.restore.file && !h.restore.hunks);
        let line = "x".repeat(99) + "\n";
        let big = line.repeat(MAX_PATCH / 100 + 2);
        repo.write("big.txt", &big);
        let (h, patch) = file_diff(&git, &root, &head_spec(&head, "big.txt")).unwrap();
        assert!(h.too_large && patch.is_empty() && h.hunks.is_empty());
    }

    #[test]
    fn an_unchanged_path_says_so() {
        let (repo, git, root) = ctx("diff-same");
        let head = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
        let (h, patch) = file_diff(&git, &root, &head_spec(&head, "a.txt")).unwrap();
        assert!(h.unchanged() && patch.is_empty() && h.old.is_none() && h.new.is_none());
        assert!(h.current.is_some());
    }

    #[test]
    fn turn_scope_diffs_two_checkpoints_and_reports_later_changes() {
        let (repo, git, root) = ctx("diff-turn");
        let scratch = Scratch::open(&testkit::scratch("diff-turn-state"), &root).unwrap();
        let m = |edge| Meta {
            ns: "0123456789abcdef-1".into(),
            name: "x".into(),
            turn: 1,
            edge: Some(edge),
            worktree: root.shown(),
            ..Meta::default()
        };
        let s = capture::checkpoint(&git, &root, &scratch, m(Edge::Start), None).unwrap();
        repo.write("a.txt", "one\ntwo\nthree\nadded\n");
        let e = capture::checkpoint(&git, &root, &scratch, m(Edge::End), Some(&s.commit)).unwrap();
        let spec = Spec {
            older: Some(&s.commit),
            newer: Newer::Commit(e.commit.clone()),
            path: "a.txt",
            old_path: None,
            skipped: false,
        };
        let (h, _) = file_diff(&git, &root, &spec).unwrap();
        assert!(h.restore.hunks && h.current == h.new);
        repo.write("a.txt", "later\n");
        let (h, _) = file_diff(&git, &root, &spec).unwrap();
        assert!(h.restore.file && !h.restore.hunks);
        assert_eq!(h.restore.reason.as_deref(), Some(reason::LATER_CHANGES));
        assert_ne!(h.current, h.new);
    }

    #[test]
    fn histogram_output_is_stable_regardless_of_owner_config() {
        let (repo, git, root) = ctx("diff-histogram");
        let head = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
        repo.write("a.txt", "zero\none\ntwo\nthree\n");
        let (_, a) = file_diff(&git, &root, &head_spec(&head, "a.txt")).unwrap();
        repo.git(&["config", "diff.algorithm", "minimal"]);
        repo.git(&["config", "diff.noprefix", "true"]);
        let (_, b) = file_diff(&git, &root, &head_spec(&head, "a.txt")).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn hunks_parse_with_and_without_counts() {
        let h = parse_hunks(
            b"@@ -1,3 +1,4 @@ fn x\n a\n+b\n@@ -10 +11 @@\n-c\n+d\n@@ -0,0 +1 @@\n+e\n",
        );
        assert_eq!(h.len(), 3);
        assert_eq!(
            (
                h[0].old_start,
                h[0].old_lines,
                h[0].new_start,
                h[0].new_lines
            ),
            (1, 3, 1, 4)
        );
        assert_eq!(h[0].header, "@@ -1,3 +1,4 @@ fn x");
        assert_eq!((h[1].old_lines, h[1].new_lines), (1, 1));
        assert_eq!((h[2].old_start, h[2].old_lines), (0, 0));
    }

    #[test]
    fn splicing_a_hunk_restores_its_old_lines() {
        let (_repo, git, root) = ctx("diff-splice");
        let cases: &[(&[u8], &[u8])] = &[
            (
                b"a\nb\nc\nd\ne\nf\ng\nh\ni\nj\n",
                b"a\nb\nc\nD\ne\nf\ng\nh\ni\nJ\n",
            ),
            (b"a\nb\nc\n", b"A\nb\nc\n"),
            (b"a\nb\nc\n", b"a\nb\nc\nd\n"),
            (b"a\nb\nc", b"a\nb\nC"),
            (b"a\nb\nc\n", b"a\nb\nc"),
            (b"a\nb\nc", b"a\nb\nc\n"),
            (b"one\r\ntwo\r\n", b"one\r\nTWO\r\n"),
            (b"", b"new\n"),
            (b"x\n", b""),
        ];
        for (old, new) in cases {
            let body = body_of(&git, &root, old, new);
            let hunks = parse_hunks(&body);
            // Reverting every hunk, last first, gives the old content back.
            let mut cur = new.to_vec();
            for (i, h) in hunks.iter().enumerate().rev() {
                cur = splice(&cur, h, hunk_body(&body, i).unwrap())
                    .unwrap_or_else(|| panic!("splice {old:?} -> {new:?}"));
            }
            assert_eq!(cur, *old, "{old:?} -> {new:?}");
            // Reverting only the first hunk leaves the second change.
            if hunks.len() == 2 {
                let one = splice(new, &hunks[0], hunk_body(&body, 0).unwrap()).unwrap();
                assert_eq!(one, b"a\nb\nc\nd\ne\nf\ng\nh\ni\nJ\n");
            }
        }
    }
}
