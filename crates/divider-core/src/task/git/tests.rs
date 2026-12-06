//! contracts/worktree.md "Tests" with real git in temporary folders.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use super::*;

pub(crate) fn sh(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

pub(crate) fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("taskgit-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// `<root>/shop`: a repository with one commit on `main`.
pub(crate) fn repo(root: &Path) -> PathBuf {
    let r = root.join("shop");
    std::fs::create_dir_all(&r).unwrap();
    sh(&r, &["init", "-q"]);
    std::fs::write(r.join("a.txt"), "a\n").unwrap();
    sh(&r, &["add", "."]);
    sh(&r, &["commit", "-qm", "first"]);
    r
}

pub(crate) fn git() -> Arc<Git> {
    Git::new("git", std::env::temp_dir().join("taskgit-no-hooks"))
}

fn commit(dir: &Path, file: &str, msg: &str) {
    std::fs::write(dir.join(file), msg).unwrap();
    sh(dir, &["add", "."]);
    sh(dir, &["commit", "-qm", msg]);
}

fn input<'a>(r: &'a Path, wt: &'a Path, branch: &'a str, base_sha: &'a str) -> StateInput<'a> {
    StateInput {
        repo: r,
        worktree: Some(wt),
        branch: Some(branch),
        base: Some("main"),
        base_sha,
        running: false,
    }
}

#[test]
fn new_branch_existing_branch_and_refusals() {
    let root = temp("create");
    let r = repo(&root);
    let g = git();
    let info = inspect(&g, &r).unwrap();
    assert_eq!(info.main, r.canonicalize().unwrap());
    assert_eq!(info.head_branch.as_deref(), Some("main"));
    let (base, sha) = resolve_base(&g, &info, None).unwrap();
    assert_eq!(base.as_deref(), Some("main"));
    let c = create(&g, &info, "PROJ-1-fix", &sha).unwrap();
    assert!(c.created_branch);
    assert_eq!(
        c.path,
        root.canonicalize()
            .unwrap()
            .join("shop.worktrees/PROJ-1-fix")
    );
    assert!(c.path.join("a.txt").is_file());
    // Checked out in that worktree now → 127 naming it.
    let e = create(&g, &info, "PROJ-1-fix", &sha).unwrap_err();
    assert_eq!(e.code, code::TASK_BRANCH_IN_USE);
    assert!(
        e.message.contains("shop.worktrees/PROJ-1-fix"),
        "{}",
        e.message
    );
    // An existing branch not checked out anywhere is reused.
    sh(&r, &["branch", "PROJ-2-old"]);
    let c2 = create(&g, &info, "PROJ-2-old", &sha).unwrap();
    assert!(!c2.created_branch);
    // Folder exists → 127.
    std::fs::create_dir_all(worktree_path(&info.main, "PROJ-3")).unwrap();
    assert_eq!(
        create(&g, &info, "PROJ-3", &sha).unwrap_err().code,
        code::TASK_BRANCH_IN_USE
    );
    // Branch names with `/` nest folders; invalid names are 126.
    let c3 = create(&g, &info, "feat/x", &sha).unwrap();
    assert!(c3.path.ends_with("shop.worktrees/feat/x"));
    assert_eq!(
        create(&g, &info, "bad..name", &sha).unwrap_err().code,
        code::TASK_REPO_INVALID
    );
    // A task from inside a linked worktree lands next to the main folder.
    let inner = inspect(&g, &c.path).unwrap();
    assert_eq!(inner.main, info.main);
    assert_eq!(
        worktree_path(&inner.main, "PROJ-9"),
        root.canonicalize().unwrap().join("shop.worktrees/PROJ-9")
    );
    let (exists, at, _) = branch_facts(&g, &info, "PROJ-1-fix");
    assert!(exists && at.is_some());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn repository_refusals() {
    let root = temp("refuse");
    let g = git();
    let empty = root.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    sh(&empty, &["init", "-q"]);
    let e = inspect(&g, &empty).unwrap_err();
    assert_eq!(
        (e.code, e.message.as_str()),
        (code::TASK_REPO_INVALID, "the repository has no commits")
    );
    let plain = root.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    // A folder outside any repository (temp dirs are not inside one).
    if inspect(&g, &plain).is_ok() {
        return; // the temp folder sits inside a repository on this machine
    }
    assert!(
        inspect(&g, &plain)
            .unwrap_err()
            .message
            .starts_with("not a git repository")
    );
    assert!(
        inspect(&g, &root.join("nope"))
            .unwrap_err()
            .message
            .starts_with("not a folder")
    );
    let r = repo(&root);
    let info = inspect(&g, &r).unwrap();
    assert!(
        resolve_base(&g, &info, Some("nope"))
            .unwrap_err()
            .message
            .contains("base nope not found")
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn rollback_leaves_nothing() {
    let root = temp("rollback");
    let r = repo(&root);
    let g = git();
    let info = inspect(&g, &r).unwrap();
    let c = create(&g, &info, "PROJ-1-x", &info.head_sha).unwrap();
    rollback(&g, &info.main, Some(&c.path), Some("PROJ-1-x"));
    assert!(!c.path.exists());
    assert!(!branch_exists(&g, &info.main, "PROJ-1-x"));
    assert!(!sh(&r, &["worktree", "list"]).contains("PROJ-1-x"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn dirty_unpushed_merged_matrix_and_facts() {
    let root = temp("state");
    let r = repo(&root);
    let g = git();
    let info = inspect(&g, &r).unwrap();
    let base = info.head_sha.clone();
    let c = create(&g, &info, "T-1", &base).unwrap();
    // Fresh: merged only once ended.
    let mut s = input(&r, &c.path, "T-1", &base);
    s.running = true;
    assert!(!state(&g, &s).merged);
    s.running = false;
    assert!(state(&g, &s).merged);
    // A commit: not merged, unpushed 1; a change: dirty.
    commit(&c.path, "b.txt", "Add b");
    let st = state(&g, &input(&r, &c.path, "T-1", &base));
    assert_eq!(
        (st.merged, st.unpushed, st.dirty, st.missing),
        (false, 1, false, false)
    );
    std::fs::write(c.path.join("new.txt"), "x").unwrap();
    assert!(state(&g, &input(&r, &c.path, "T-1", &base)).dirty);
    std::fs::remove_file(c.path.join("new.txt")).unwrap();
    let head = head(&g, &r, Some("T-1")).unwrap();
    let f = facts(&g, &r, &base, &head);
    assert_eq!(
        (f.commits, f.subjects.clone(), f.files, f.insertions),
        (1, vec!["Add b".to_owned()], 1, 1)
    );
    // Merged into origin/main only (a fake remote-tracking ref).
    sh(&r, &["update-ref", "refs/remotes/origin/main", &head]);
    let st = state(&g, &input(&r, &c.path, "T-1", &base));
    assert!(st.merged && st.unpushed == 0, "{st:?}");
    sh(&r, &["update-ref", "-d", "refs/remotes/origin/main"]);
    // Merged locally.
    sh(&r, &["merge", "-q", "--ff-only", "T-1"]);
    assert!(state(&g, &input(&r, &c.path, "T-1", &base)).merged);
    // Missing folder.
    std::fs::remove_dir_all(&c.path).unwrap();
    let st = state(&g, &input(&r, &c.path, "T-1", &base));
    assert!(st.missing && !st.dirty && st.merged);
    assert_eq!(remove_worktree(&g, &info.main, &c.path, false), Ok(false));
    prune(&g, &info.main);
    assert_eq!(delete_branch(&g, &info.main, "T-1", false), Ok(()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn removal_refuses_dirty_without_force_and_branch_d_keeps_unmerged() {
    let root = temp("remove");
    let r = repo(&root);
    let g = git();
    let info = inspect(&g, &r).unwrap();
    let c = create(&g, &info, "T-2", &info.head_sha).unwrap();
    commit(&c.path, "c.txt", "Add c");
    std::fs::write(c.path.join("c.txt"), "changed").unwrap();
    assert!(remove_worktree(&g, &info.main, &c.path, false).is_err());
    assert_eq!(remove_worktree(&g, &info.main, &c.path, true), Ok(true));
    let kept = delete_branch(&g, &info.main, "T-2", false).unwrap_err();
    assert!(kept.contains("not fully merged"), "{kept}");
    assert_eq!(delete_branch(&g, &info.main, "T-2", true), Ok(()));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn shortstat_parsing() {
    assert_eq!(
        shortstat(" 5 files changed, 120 insertions(+), 14 deletions(-)"),
        (5, 120, 14)
    );
    assert_eq!(shortstat(" 1 file changed, 1 deletion(-)"), (1, 0, 1));
    assert_eq!(shortstat(""), (0, 0, 0));
}
