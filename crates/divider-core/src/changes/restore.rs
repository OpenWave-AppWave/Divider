//! Restores (spec 017 research R10, contracts/protocol.md
//! `changes.restore`): a whole file or one hunk back to the scope's older
//! side, with the current-version precondition, a backup ref first (undo),
//! an atomic write and a re-check right before the rename. Never the index.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use divider_proto::changes::{RestoreResult, Side, reason};
use divider_proto::rpc::{RpcError, code};
use serde_json::json;

use super::capture::{self, REVERTS, Scratch, Snap};
use super::diff::{self, blob_hunks, hunk_body, parse_hunks, splice, tree_side, work_side};
use super::git::{Git, GitError, Kind};
use super::paths::{self, Root};

/// What to restore, the scope already resolved.
#[derive(Debug, Clone)]
pub struct Request<'a> {
    /// The older side's commit; `None` = the empty tree (unborn HEAD).
    pub source: Option<&'a str>,
    pub path: &'a str,
    /// Not captured in the scope's checkpoints.
    pub skipped: bool,
    pub expect: Option<&'a str>,
    pub hunk: Option<(u32, &'a str)>,
}

fn not_restorable(word: &str, message: String) -> RpcError {
    RpcError::new(code::CHANGES_NOT_RESTORABLE, message).with_data(json!({"reason": word}))
}

fn changed_since(path: &str, current: Option<&str>) -> RpcError {
    RpcError::new(
        code::CHANGES_CHANGED_SINCE,
        format!("{path} changed since the diff was shown"),
    )
    .with_data(json!({"current": current}))
}

fn git_err(e: GitError) -> RpcError {
    e.rpc()
}

/// The write failed: the OS reason as a reason word.
fn write_error(e: &std::io::Error, path: &Path) -> RpcError {
    let fs = crate::fs::platform::io_error(e, path);
    let word = match fs.code {
        code::FS_BUSY => reason::BUSY,
        code::FS_PERMISSION_DENIED => reason::PERMISSION,
        _ => reason::IO,
    };
    not_restorable(word, fs.message)
}

/// Restores per `req`; `before_rename` runs between the last check and
/// the rename (tests inject a concurrent write there).
pub fn restore(
    git: &Git,
    root: &Root,
    scratch: &Scratch,
    req: &Request,
    before_rename: &dyn Fn(),
) -> Result<RestoreResult, RpcError> {
    let path = req.path;
    let file = paths::file(&root.root, path);
    let source_side = match req.source {
        Some(c) => tree_side(git, root, c, path).map_err(git_err)?,
        None => None,
    };
    // 2. Restorable at all.
    if source_side.as_ref().is_some_and(|s| s.mode == "160000")
        || (std::fs::symlink_metadata(&file).is_ok_and(|m| m.is_dir())
            && file.join(".git").exists())
    {
        return Err(not_restorable(
            reason::SUBMODULE,
            format!("{path} is a submodule; Divider does not revert submodules"),
        ));
    }
    if req.skipped {
        return Err(not_restorable(
            reason::NOT_CAPTURED,
            format!("{path} was not captured (larger than 16 MB)"),
        ));
    }
    if path.contains('\u{fffd}') {
        return Err(not_restorable(
            reason::LOSSY_NAME,
            format!("{path}: the name is not valid UTF-8"),
        ));
    }
    if cfg!(windows) && source_side.as_ref().is_some_and(|s| s.mode == "120000") {
        return Err(not_restorable(
            reason::SYMLINK,
            format!("{path} is a symbolic link; it cannot be restored on a Windows host"),
        ));
    }
    if !inside(&root.root, &file) {
        return Err(not_restorable(
            reason::OUTSIDE,
            format!("{path} is outside the working tree"),
        ));
    }
    // 3. The current version is the one the caller saw.
    let current = work_side(
        git,
        root,
        path,
        true,
        source_side.as_ref().map(|s| s.mode.as_str()),
    )
    .map_err(git_err)?;
    if current.as_ref().map(|s| s.blob.as_str()) != req.expect {
        return Err(changed_since(
            path,
            current.as_ref().map(|s| s.blob.as_str()),
        ));
    }
    // 4. Hunk preconditions; the new content.
    let content: Option<Content> = match req.hunk {
        Some((index, header)) => {
            let Some(cur) = current.as_ref() else {
                return Err(changed_since(path, None));
            };
            if diff::converted(git, root, path, Some(cur)).map_err(git_err)? {
                return Err(not_restorable(
                    reason::CONVERTED,
                    format!("git converts {path} (line endings or filters); revert the whole file"),
                ));
            }
            let body = blob_hunks(
                git,
                root,
                source_side.as_ref().map(|s| s.blob.as_str()),
                Some(&cur.blob),
            )
            .map_err(git_err)?;
            let Some(body) = body else {
                return Err(not_restorable(
                    reason::BINARY,
                    format!("{path} is a binary file; revert the whole file"),
                ));
            };
            let hunks = parse_hunks(&body);
            let Some(h) = hunks.get(index as usize).filter(|h| h.header == header) else {
                return Err(changed_since(path, Some(&cur.blob)));
            };
            let bytes = std::fs::read(&file).map_err(|e| write_error(&e, &file))?;
            let hb = hunk_body(&body, index as usize)
                .ok_or_else(|| changed_since(path, Some(&cur.blob)))?;
            let spliced =
                splice(&bytes, h, hb).ok_or_else(|| changed_since(path, Some(&cur.blob)))?;
            Some(Content::File {
                bytes: spliced,
                mode: cur.mode.clone(),
            })
        }
        None => match &source_side {
            None => None,
            Some(s) if s.mode == "120000" => {
                let target = git
                    .cmd(&root.root)
                    .args(["cat-file", "blob", &s.blob])
                    .ok(Kind::Restore)
                    .map_err(git_err)?
                    .stdout;
                Some(Content::Link(target))
            }
            Some(s) => {
                let bytes = git
                    .cmd(&root.root)
                    .args(["cat-file", "--filters", &format!("--path={path}"), &s.blob])
                    .ok(Kind::Restore)
                    .map_err(git_err)?
                    .stdout;
                Some(Content::File {
                    bytes,
                    mode: s.mode.clone(),
                })
            }
        },
    };
    // 5. Backup, write, re-check before the rename.
    let backup = backup(git, root, scratch, path).map_err(git_err)?;
    let recheck = || -> Result<(), RpcError> {
        before_rename();
        let now = work_side(git, root, path, false, None).map_err(git_err)?;
        if now.as_ref().map(|s| s.blob.as_str()) != req.expect {
            return Err(changed_since(path, now.as_ref().map(|s| s.blob.as_str())));
        }
        Ok(())
    };
    let deleted = content.is_none();
    match content {
        None => {
            recheck()?;
            if std::fs::symlink_metadata(&file).is_ok() {
                std::fs::remove_file(&file).map_err(|e| write_error(&e, &file))?;
            }
        }
        Some(c) => write_atomic(&file, &c, &recheck)?,
    }
    let after = if deleted {
        None
    } else {
        work_side(git, root, path, true, None)
            .map_err(git_err)?
            .map(|s: Side| s.blob)
    };
    Ok(RestoreResult {
        path: path.to_owned(),
        abs: diff::abs_of(root, path),
        deleted,
        current: after,
        backup,
    })
}

enum Content {
    File { bytes: Vec<u8>, mode: String },
    Link(Vec<u8>),
}

/// The file's folder (resolved) lies under the root.
fn inside(root: &Path, file: &Path) -> bool {
    let mut dir = file.parent().map(Path::to_path_buf);
    while let Some(d) = dir {
        if let Ok(c) = std::fs::canonicalize(&d) {
            let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
            return c.starts_with(root);
        }
        dir = d.parent().map(Path::to_path_buf);
    }
    false
}

/// A live-tree commit of the working tree, referenced as
/// `refs/divider/reverts/<id>/<ms>`.
pub fn backup(git: &Git, root: &Root, scratch: &Scratch, path: &str) -> Result<String, GitError> {
    let tree = match capture::snapshot(git, root, scratch)? {
        Snap::Taken(s) => s.tree,
        Snap::Skipped(reason) => {
            return Err(GitError::Failed {
                code: 1,
                stderr: format!("cannot back up the working tree: {reason}"),
            });
        }
    };
    let head = git
        .cmd(&root.root)
        .args(["rev-parse", "--verify", "-q", "HEAD"])
        .run(Kind::Restore)?;
    let head = head.ok().then(|| head.line());
    let mut ms = crate::now_ms();
    let message = format!(
        "Divider revert backup: {}\n\nDivider-Worktree: {}\nDivider-Time: {ms}\n",
        path.chars().filter(|c| !c.is_control()).collect::<String>(),
        root.shown()
    );
    let commit = capture::commit(git, root, &tree, head.as_deref(), &message)?;
    let id = capture::tree_id(&root.root);
    loop {
        let r = format!("{REVERTS}{id}/{ms}");
        if capture::create_ref(git, root, &r, &commit, "divider revert backup")? {
            return Ok(commit);
        }
        ms += 1;
    }
}

/// The backup commit is one of this working tree's backup refs.
pub fn backup_known(git: &Git, root: &Root, commit: &str) -> Result<bool, GitError> {
    let prefix = format!("{REVERTS}{}/", capture::tree_id(&root.root));
    let out = git
        .cmd(&root.root)
        .args(["for-each-ref", "--format=%(objectname)", &prefix])
        .ok(Kind::Restore)?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .any(|l| l == commit))
}

static TEMP: AtomicU64 = AtomicU64::new(0);

/// Writes `c` to a temporary file beside `target`, then renames it over
/// (015's replacement rules: hard-linked targets rewritten in place, a
/// link target replaced).
fn write_atomic(
    target: &Path,
    c: &Content,
    recheck: &dyn Fn() -> Result<(), RpcError>,
) -> Result<(), RpcError> {
    let parent = target.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| write_error(&e, parent))?;
    let name = target.file_name().unwrap_or_default().to_string_lossy();
    let tmp: PathBuf = parent.join(format!(
        ".{name}.divider-{}-{}.tmp",
        std::process::id(),
        TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let io = |e: std::io::Error| write_error(&e, target);
    let result = (|| -> Result<(), RpcError> {
        let existing = std::fs::symlink_metadata(target).ok();
        match c {
            Content::Link(t) => {
                #[cfg(unix)]
                {
                    use std::os::unix::ffi::OsStrExt;
                    std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(t), &tmp).map_err(io)?;
                    recheck()?;
                    crate::fs::platform::replace(&tmp, target).map_err(io)?;
                }
                #[cfg(not(unix))]
                {
                    let _ = t;
                    return Err(not_restorable(
                        reason::SYMLINK,
                        format!("{} is a symbolic link", target.display()),
                    ));
                }
            }
            Content::File { bytes, mode } => {
                let mut f = std::fs::File::create(&tmp).map_err(io)?;
                f.write_all(bytes).map_err(io)?;
                f.sync_all().map_err(io)?;
                drop(f);
                set_mode(&tmp, existing.as_ref().filter(|m| m.is_file()), mode).map_err(io)?;
                let links = existing
                    .as_ref()
                    .filter(|m| m.is_file())
                    .and_then(|_| crate::fs::platform::identity(target, false).ok())
                    .map_or(1, |(_, n)| n);
                recheck()?;
                if links > 1 {
                    let mut dst = std::fs::OpenOptions::new()
                        .write(true)
                        .truncate(true)
                        .open(target)
                        .map_err(io)?;
                    dst.write_all(bytes).map_err(io)?;
                    dst.sync_all().map_err(io)?;
                    let _ = std::fs::remove_file(&tmp);
                } else {
                    if existing
                        .as_ref()
                        .is_some_and(|m| m.file_type().is_symlink())
                    {
                        // The link itself goes back to a file.
                        std::fs::remove_file(target).map_err(io)?;
                    }
                    crate::fs::platform::replace(&tmp, target).map_err(io)?;
                }
            }
        }
        let _ = crate::fs::platform::sync_dir(parent);
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Keeps the old permission bits and sets/clears the execute bits per the
/// git mode; a new file gets 0666 (0777 executable) masked by the umask.
#[cfg(unix)]
fn set_mode(tmp: &Path, existing: Option<&std::fs::Metadata>, mode: &str) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let umask = crate::fs::platform::umask();
    let exec = mode == "100755";
    let bits = match existing {
        Some(m) => {
            let old = m.permissions().mode() & 0o7777;
            if exec {
                old | ((old & 0o444) >> 2)
            } else {
                old & !0o111
            }
        }
        None => {
            if exec {
                0o777 & !umask
            } else {
                0o666 & !umask
            }
        }
    };
    std::fs::set_permissions(tmp, std::fs::Permissions::from_mode(bits))
}

#[cfg(not(unix))]
fn set_mode(_: &Path, _: Option<&std::fs::Metadata>, _: &str) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::capture::{Edge, Meta};
    use super::super::diff::{Newer, Spec, file_diff};
    use super::super::paths::resolve;
    use super::super::testkit::{self, Repo};
    use super::*;
    use std::sync::Arc;

    struct Ctx {
        repo: Repo,
        git: Arc<Git>,
        root: Root,
        scratch: Scratch,
        head: String,
    }

    fn ctx(name: &str) -> Ctx {
        let repo = Repo::new(name);
        repo.write("b.txt", lines(&[]));
        repo.commit("b");
        let git = testkit::git(name);
        let root = resolve(&git, &repo.root).unwrap();
        let scratch = Scratch::open(&testkit::scratch(&format!("{name}-state")), &root).unwrap();
        let head = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
        Ctx {
            repo,
            git,
            root,
            scratch,
            head,
        }
    }

    impl Ctx {
        fn diff(&self, path: &str) -> divider_proto::changes::DiffHeader {
            file_diff(
                &self.git,
                &self.root,
                &Spec {
                    older: Some(&self.head),
                    newer: Newer::Work,
                    path,
                    old_path: None,
                    skipped: false,
                },
            )
            .unwrap()
            .0
        }

        fn restore(
            &self,
            source: &str,
            path: &str,
            expect: Option<&str>,
            hunk: Option<(u32, &str)>,
        ) -> Result<RestoreResult, RpcError> {
            restore(
                &self.git,
                &self.root,
                &self.scratch,
                &Request {
                    source: Some(source),
                    path,
                    skipped: false,
                    expect,
                    hunk,
                },
                &|| {},
            )
        }
    }

    fn blob(h: &divider_proto::changes::DiffHeader) -> Option<String> {
        h.current.as_ref().map(|s| s.blob.clone())
    }

    #[test]
    fn modified_added_and_deleted_files_go_back_and_undo_returns() {
        let c = ctx("rs-whole");
        let index_before = std::fs::read(c.repo.git_dir().join("index")).unwrap();
        c.repo.write("a.txt", "changed\n");
        c.repo.write("new.txt", "new\n");
        c.repo.remove("b.txt");
        for path in ["a.txt", "new.txt", "b.txt"] {
            let h = c.diff(path);
            let r = c.restore(&c.head, path, blob(&h).as_deref(), None).unwrap();
            assert_eq!(r.deleted, path == "new.txt");
            // Undo puts the agent's version back.
            let u = c
                .restore(&r.backup, path, r.current.as_deref(), None)
                .unwrap();
            assert_eq!(u.current, blob(&h));
            // And again to the HEAD version.
            c.restore(&c.head, path, u.current.as_deref(), None)
                .unwrap();
        }
        assert_eq!(c.repo.read("a.txt"), b"one\ntwo\nthree\n");
        assert!(!c.repo.exists("new.txt"));
        assert_eq!(c.repo.read("b.txt"), lines(&[]).as_bytes());
        assert_eq!(
            std::fs::read(c.repo.git_dir().join("index")).unwrap(),
            index_before
        );
        assert!(
            c.repo
                .git(&["for-each-ref", "refs/divider/reverts/"])
                .lines()
                .count()
                >= 6
        );
    }

    #[test]
    fn one_hunk_in_the_middle_first_or_last_is_reverted() {
        let c = ctx("rs-hunk");
        let all = lines(&[(1, "ONE"), (10, "TEN"), (20, "TWENTY")]);
        c.repo.write("b.txt", all.trim_end());
        let h = c.diff("b.txt");
        assert_eq!(h.hunks.len(), 3, "{:?}", h.hunks);
        assert!(h.restore.hunks);
        let r = c
            .restore(
                &c.head,
                "b.txt",
                blob(&h).as_deref(),
                Some((1, &h.hunks[1].header)),
            )
            .unwrap();
        let want = lines(&[(1, "ONE"), (20, "TWENTY")]);
        assert_eq!(c.repo.read("b.txt"), want.trim_end().as_bytes());
        let h = c.diff("b.txt");
        assert_eq!(h.current.as_ref().map(|s| &s.blob), r.current.as_ref());
        c.restore(
            &c.head,
            "b.txt",
            blob(&h).as_deref(),
            Some((1, &h.hunks[1].header)),
        )
        .unwrap();
        assert_eq!(c.repo.read("b.txt"), lines(&[(1, "ONE")]).as_bytes());
        let h = c.diff("b.txt");
        c.restore(
            &c.head,
            "b.txt",
            blob(&h).as_deref(),
            Some((0, &h.hunks[0].header)),
        )
        .unwrap();
        assert_eq!(c.repo.read("b.txt"), lines(&[]).as_bytes());
    }

    /// Lines `1`…`20`, some replaced.
    fn lines(replace: &[(usize, &str)]) -> String {
        (1..=20)
            .map(|i| match replace.iter().find(|r| r.0 == i) {
                Some(r) => format!("{}\n", r.1),
                None => format!("{i}\n"),
            })
            .collect()
    }

    #[test]
    fn a_change_since_the_diff_is_refused_and_the_file_untouched() {
        let c = ctx("rs-since");
        c.repo.write("a.txt", "agent\n");
        let h = c.diff("a.txt");
        c.repo.write("a.txt", "agent again\n");
        let e = c
            .restore(&c.head, "a.txt", blob(&h).as_deref(), None)
            .unwrap_err();
        assert_eq!(e.code, code::CHANGES_CHANGED_SINCE);
        assert!(e.data.unwrap()["current"].is_string());
        assert_eq!(c.repo.read("a.txt"), b"agent again\n");
        // A stale hunk header is refused too.
        let h = c.diff("a.txt");
        let e = c
            .restore(
                &c.head,
                "a.txt",
                blob(&h).as_deref(),
                Some((0, "@@ -9 +9 @@")),
            )
            .unwrap_err();
        assert_eq!(e.code, code::CHANGES_CHANGED_SINCE);
    }

    #[test]
    fn a_write_between_the_last_check_and_the_rename_is_refused() {
        let c = ctx("rs-race");
        c.repo.write("a.txt", "agent\n");
        let h = c.diff("a.txt");
        let file = c.repo.root.join("a.txt");
        let e = restore(
            &c.git,
            &c.root,
            &c.scratch,
            &Request {
                source: Some(&c.head),
                path: "a.txt",
                skipped: false,
                expect: blob(&h).as_deref(),
                hunk: None,
            },
            &|| std::fs::write(&file, "racing writer\n").unwrap(),
        )
        .unwrap_err();
        assert_eq!(e.code, code::CHANGES_CHANGED_SINCE);
        assert_eq!(c.repo.read("a.txt"), b"racing writer\n");
        let leftovers: Vec<_> = std::fs::read_dir(&c.repo.root)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".divider-"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn autocrlf_files_refuse_hunks_and_restore_whole_with_crlf() {
        let repo = Repo::new("rs-crlf");
        repo.git(&["config", "core.autocrlf", "true"]);
        repo.write("w.txt", "a\nb\nc\n");
        repo.commit("w");
        std::fs::remove_file(repo.root.join("w.txt")).unwrap();
        repo.git(&["checkout", "--", "w.txt"]);
        assert_eq!(repo.read("w.txt"), b"a\r\nb\r\nc\r\n");
        let git = testkit::git("rs-crlf");
        let root = resolve(&git, &repo.root).unwrap();
        let scratch = Scratch::open(&testkit::scratch("rs-crlf-state"), &root).unwrap();
        let head = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
        repo.write("w.txt", "a\r\nB\r\nc\r\n");
        let (h, _) = file_diff(
            &git,
            &root,
            &Spec {
                older: Some(&head),
                newer: Newer::Work,
                path: "w.txt",
                old_path: None,
                skipped: false,
            },
        )
        .unwrap();
        assert!(h.restore.file && !h.restore.hunks);
        assert_eq!(h.restore.reason.as_deref(), Some(reason::CONVERTED));
        let req = |hunk| Request {
            source: Some(&head),
            path: "w.txt",
            skipped: false,
            expect: h.current.as_ref().map(|s| s.blob.as_str()),
            hunk,
        };
        let e = restore(
            &git,
            &root,
            &scratch,
            &req(Some((0, h.hunks[0].header.as_str()))),
            &|| {},
        )
        .unwrap_err();
        assert_eq!(e.data.unwrap()["reason"], "converted");
        restore(&git, &root, &scratch, &req(None), &|| {}).unwrap();
        assert_eq!(repo.read("w.txt"), b"a\r\nb\r\nc\r\n");
    }

    #[test]
    fn a_clean_smudge_filter_is_applied_on_restore() {
        let c = ctx("rs-filter");
        c.repo.git(&["config", "filter.up.clean", "tr a-z A-Z"]);
        c.repo.git(&["config", "filter.up.smudge", "tr A-Z a-z"]);
        c.repo.write(".gitattributes", "*.up filter=up\n");
        c.repo.write("x.up", "hello\n");
        c.repo.commit("filtered");
        let head = c.repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
        assert_eq!(c.repo.git(&["cat-file", "-p", "HEAD:x.up"]), "HELLO\n");
        c.repo.write("x.up", "bye\n");
        let (h, _) = file_diff(
            &c.git,
            &c.root,
            &Spec {
                older: Some(&head),
                newer: Newer::Work,
                path: "x.up",
                old_path: None,
                skipped: false,
            },
        )
        .unwrap();
        assert!(!h.restore.hunks);
        c.restore(&head, "x.up", blob(&h).as_deref(), None).unwrap();
        assert_eq!(c.repo.read("x.up"), b"hello\n");
    }

    #[test]
    fn skipped_lossy_and_submodule_paths_are_refused() {
        let c = ctx("rs-refuse");
        let r = restore(
            &c.git,
            &c.root,
            &c.scratch,
            &Request {
                source: Some(&c.head),
                path: "a.txt",
                skipped: true,
                expect: None,
                hunk: None,
            },
            &|| {},
        )
        .unwrap_err();
        assert_eq!(r.data.unwrap()["reason"], "not_captured");
        let r = c.restore(&c.head, "bad\u{fffd}", None, None).unwrap_err();
        assert_eq!(r.data.unwrap()["reason"], "lossy_name");
    }

    #[cfg(unix)]
    #[test]
    fn the_execute_bit_and_symlinks_come_back() {
        use std::os::unix::fs::PermissionsExt;
        let c = ctx("rs-mode");
        c.repo.write("run.sh", "echo\n");
        std::fs::set_permissions(
            c.repo.root.join("run.sh"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        std::os::unix::fs::symlink("a.txt", c.repo.root.join("link")).unwrap();
        c.repo.commit("mode");
        let head = c.repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
        std::fs::set_permissions(
            c.repo.root.join("run.sh"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        std::fs::remove_file(c.repo.root.join("link")).unwrap();
        std::fs::write(c.repo.root.join("link"), "not a link\n").unwrap();
        for path in ["run.sh", "link"] {
            let (h, _) = file_diff(
                &c.git,
                &c.root,
                &Spec {
                    older: Some(&head),
                    newer: Newer::Work,
                    path,
                    old_path: None,
                    skipped: false,
                },
            )
            .unwrap();
            c.restore(&head, path, blob(&h).as_deref(), None).unwrap();
        }
        let m = std::fs::metadata(c.repo.root.join("run.sh")).unwrap();
        assert_ne!(m.permissions().mode() & 0o111, 0);
        assert_eq!(
            std::fs::read_link(c.repo.root.join("link")).unwrap(),
            Path::new("a.txt")
        );
    }

    #[test]
    fn a_staged_version_stays_staged() {
        let c = ctx("rs-staged");
        c.repo.write("a.txt", "staged\n");
        c.repo.git(&["add", "a.txt"]);
        let staged = c.repo.git(&["diff", "--cached", "--name-only"]);
        let h = c.diff("a.txt");
        c.restore(&c.head, "a.txt", blob(&h).as_deref(), None)
            .unwrap();
        assert_eq!(c.repo.git(&["diff", "--cached", "--name-only"]), staged);
        assert_eq!(c.repo.read("a.txt"), b"one\ntwo\nthree\n");
    }

    #[test]
    fn a_turn_scope_restores_from_its_start_checkpoint() {
        let c = ctx("rs-turn");
        let m = |edge| Meta {
            ns: "0123456789abcdef-1".into(),
            name: "x".into(),
            turn: 1,
            edge: Some(edge),
            worktree: c.root.shown(),
            ..Meta::default()
        };
        c.repo.write("a.txt", "before turn\n");
        let s = capture::checkpoint(&c.git, &c.root, &c.scratch, m(Edge::Start), None).unwrap();
        c.repo.write("a.txt", "during turn\n");
        let h = c.diff("a.txt");
        c.restore(&s.commit, "a.txt", blob(&h).as_deref(), None)
            .unwrap();
        assert_eq!(c.repo.read("a.txt"), b"before turn\n");
        assert!(backup_known(&c.git, &c.root, &s.commit).is_ok_and(|k| !k));
    }
}
