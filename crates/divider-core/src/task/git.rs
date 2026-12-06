//! Git operations of tasks (spec 020 contracts/worktree.md) on spec 017's
//! runner (`changes::git`): argv only, `--` before paths, no network, no
//! repository hooks. Synchronous: callers use blocking threads.

use std::path::{Path, PathBuf};
use std::time::Duration;

use divider_proto::rpc::{RpcError, code};
use divider_proto::task::GitState;
use serde_json::json;

use crate::changes::git::{Git, GitError, Out, first_lines};

/// Writes and creation.
const LONG: Duration = Duration::from_secs(60);
/// Checks (`task.list {git: true}`).
const SHORT: Duration = Duration::from_secs(5);
/// stdout read per command.
const LIMIT: usize = 1 << 20;

fn invalid(reason: impl Into<String>) -> RpcError {
    let reason = reason.into();
    RpcError::new(code::TASK_REPO_INVALID, reason.clone()).with_data(json!({ "reason": reason }))
}

fn in_use(path: &Path, what: &str) -> RpcError {
    let p = path.to_string_lossy().into_owned();
    RpcError::new(code::TASK_BRANCH_IN_USE, format!("{what}: {p}")).with_data(json!({ "path": p }))
}

fn git_failed(e: &GitError) -> RpcError {
    match e {
        GitError::Failed { stderr, .. } => RpcError::new(
            code::SPAWN_FAILED,
            format!("git failed: {}", last_line(stderr)),
        ),
        other => other.rpc(),
    }
}

/// git's `error:`/`fatal:` line, else the last non-empty line of stderr.
pub fn last_line(stderr: &str) -> String {
    let lines = || stderr.lines().map(str::trim).filter(|l| !l.is_empty());
    lines()
        .find(|l| l.starts_with("error:") || l.starts_with("fatal:"))
        .or_else(|| lines().next_back())
        .map(first_lines)
        .unwrap_or_else(|| "no message".into())
}

fn run(git: &Git, dir: &Path, args: &[&str], t: Duration) -> Result<Out, GitError> {
    git.cmd(dir).args(args).limit(LIMIT).run_for(t)
}

fn ok_line(git: &Git, dir: &Path, args: &[&str], t: Duration) -> Option<String> {
    run(git, dir, args, t)
        .ok()
        .filter(Out::ok)
        .map(|o| o.line())
        .filter(|l| !l.is_empty())
}

/// A repository as `task.repo` sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo {
    /// The asked folder's top level (a linked worktree's own root).
    pub root: PathBuf,
    /// The main worktree.
    pub main: PathBuf,
    pub head_sha: String,
    pub head_branch: Option<String>,
    /// `owner/repo` of a GitHub `origin`.
    pub github: Option<String>,
}

/// Repository checks (contracts/worktree.md "task.repo / creation checks").
pub fn inspect(git: &Git, path: &Path) -> Result<Repo, RpcError> {
    if !path.is_dir() {
        return Err(invalid(format!("not a folder: {}", path.display())));
    }
    git.check().map_err(|e| e.rpc())?;
    let not_repo = || invalid(format!("not a git repository: {}", path.display()));
    let root = ok_line(git, path, &["rev-parse", "--show-toplevel"], LONG).ok_or_else(not_repo)?;
    let common = ok_line(
        git,
        path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        LONG,
    )
    .ok_or_else(not_repo)?;
    let common = PathBuf::from(common);
    if common.file_name().is_none_or(|n| n != ".git") {
        return Err(invalid(format!(
            "bare or unusual repositories are not supported: {}",
            common.display()
        )));
    }
    let main = common.parent().ok_or_else(not_repo)?.to_path_buf();
    let head_sha = ok_line(
        git,
        path,
        &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
        LONG,
    )
    .ok_or_else(|| invalid("the repository has no commits"))?;
    let head_branch = ok_line(
        git,
        path,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        LONG,
    );
    let github = ok_line(git, path, &["remote", "get-url", "origin"], LONG)
        .and_then(|u| divider_tracker::refs::github_remote(&u));
    Ok(Repo {
        root: PathBuf::from(root),
        main,
        head_sha,
        head_branch,
        github,
    })
}

/// `base` (default `HEAD`) as (branch name when it is one, commit).
pub fn resolve_base(
    git: &Git,
    repo: &Repo,
    base: Option<&str>,
) -> Result<(Option<String>, String), RpcError> {
    let Some(b) = base
        .map(str::trim)
        .filter(|b| !b.is_empty() && *b != "HEAD")
    else {
        return Ok((repo.head_branch.clone(), repo.head_sha.clone()));
    };
    if b.starts_with('-') {
        return Err(invalid(format!("base {b} not found")));
    }
    let sha = ok_line(
        git,
        &repo.root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{b}^{{commit}}"),
        ],
        LONG,
    )
    .ok_or_else(|| invalid(format!("base {b} not found")))?;
    let is_branch = run(
        git,
        &repo.root,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{b}"),
        ],
        LONG,
    )
    .is_ok_and(|o| o.ok());
    Ok((is_branch.then(|| b.to_owned()), sha))
}

/// `check-ref-format --branch`.
pub fn check_branch_name(git: &Git, dir: &Path, branch: &str) -> Result<(), RpcError> {
    let bad = || invalid(format!("invalid branch name: {branch}"));
    if branch.is_empty() || branch.starts_with('-') || branch.len() > 200 {
        return Err(bad());
    }
    match run(git, dir, &["check-ref-format", "--branch", branch], LONG) {
        Ok(o) if o.ok() => Ok(()),
        _ => Err(bad()),
    }
}

pub fn branch_exists(git: &Git, main: &Path, branch: &str) -> bool {
    run(
        git,
        main,
        &[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
        LONG,
    )
    .is_ok_and(|o| o.ok())
}

/// The worktree that has `branch` checked out.
pub fn checked_out(git: &Git, main: &Path, branch: &str) -> Option<PathBuf> {
    let out = run(git, main, &["worktree", "list", "--porcelain"], LONG).ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let want = format!("branch refs/heads/{branch}");
    let mut current: Option<&str> = None;
    for line in text.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            current = Some(p);
        } else if line == want {
            return current.map(PathBuf::from);
        }
    }
    None
}

/// `<parent of main>/<main name>.worktrees/<branch>`.
pub fn worktree_path(main: &Path, branch: &str) -> PathBuf {
    let name = main
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repo".into());
    let mut p = main
        .parent()
        .unwrap_or(main)
        .join(format!("{name}.worktrees"));
    for part in branch.split('/') {
        p.push(part);
    }
    p
}

/// Branch facts for `task.repo {branch}`: exists, checked out where, the
/// worktree path.
pub fn branch_facts(git: &Git, repo: &Repo, branch: &str) -> (bool, Option<PathBuf>, PathBuf) {
    (
        branch_exists(git, &repo.main, branch),
        checked_out(git, &repo.main, branch),
        worktree_path(&repo.main, branch),
    )
}

/// What creation made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Created {
    pub path: PathBuf,
    pub created_branch: bool,
    /// The commit counts start here (the merge base for a reused branch).
    pub base_sha: String,
}

/// Branch and folder checks, then `git worktree add`.
pub fn create(git: &Git, repo: &Repo, branch: &str, base_sha: &str) -> Result<Created, RpcError> {
    check_branch_name(git, &repo.main, branch)?;
    let exists = branch_exists(git, &repo.main, branch);
    if exists && let Some(at) = checked_out(git, &repo.main, branch) {
        return Err(in_use(&at, &format!("branch {branch} is checked out in")));
    }
    let path = worktree_path(&repo.main, branch);
    if path.exists() {
        return Err(in_use(&path, "the worktree folder exists"));
    }
    let p = path.to_string_lossy().into_owned();
    let out = if exists {
        run(
            git,
            &repo.main,
            &["worktree", "add", "--", &p, branch],
            LONG,
        )
    } else {
        run(
            git,
            &repo.main,
            &["worktree", "add", "-b", branch, "--", &p, base_sha],
            LONG,
        )
    };
    match out {
        Ok(o) if o.ok() => {}
        Ok(o) => {
            rollback(
                git,
                &repo.main,
                path.exists().then_some(path.as_path()),
                None,
            );
            return Err(RpcError::new(
                code::SPAWN_FAILED,
                format!("git worktree add failed: {}", last_line(&o.stderr)),
            ));
        }
        Err(e) => return Err(git_failed(&e)),
    }
    let base_sha = if exists {
        ok_line(git, &repo.main, &["merge-base", branch, base_sha], LONG)
            .unwrap_or_else(|| base_sha.to_owned())
    } else {
        base_sha.to_owned()
    };
    Ok(Created {
        path,
        created_branch: !exists,
        base_sha,
    })
}

/// Removes what creation made (spawn failed).
pub fn rollback(git: &Git, main: &Path, path: Option<&Path>, branch: Option<&str>) {
    if let Some(p) = path {
        let p = p.to_string_lossy().into_owned();
        let _ = run(
            git,
            main,
            &["worktree", "remove", "--force", "--", &p],
            LONG,
        );
    }
    if let Some(b) = branch {
        let _ = run(git, main, &["branch", "-D", "--", b], LONG);
    }
    let _ = run(git, main, &["worktree", "prune"], LONG);
}

/// The commit at the task's branch (no branch: `HEAD` of `dir`).
pub fn head(git: &Git, dir: &Path, branch: Option<&str>) -> Option<String> {
    let rev = match branch {
        Some(b) => format!("refs/heads/{b}^{{commit}}"),
        None => "HEAD^{commit}".into(),
    };
    ok_line(git, dir, &["rev-parse", "--verify", "--quiet", &rev], LONG)
}

/// Commit and change counts of `base..head`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    pub commits: u32,
    /// Newest first, ≤ 20.
    pub subjects: Vec<String>,
    pub files: u32,
    pub insertions: u32,
    pub deletions: u32,
}

pub fn facts(git: &Git, dir: &Path, base: &str, head: &str) -> Facts {
    let range = format!("{base}..{head}");
    let commits = ok_line(git, dir, &["rev-list", "--count", &range], LONG)
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let subjects = run(git, dir, &["log", "--format=%s", "-n", "20", &range], LONG)
        .ok()
        .filter(Out::ok)
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let (files, insertions, deletions) =
        ok_line(git, dir, &["diff", "--shortstat", base, head], LONG)
            .map(|l| shortstat(&l))
            .unwrap_or_default();
    Facts {
        commits,
        subjects,
        files,
        insertions,
        deletions,
    }
}

/// ` 5 files changed, 120 insertions(+), 14 deletions(-)`.
pub fn shortstat(line: &str) -> (u32, u32, u32) {
    let mut out = (0, 0, 0);
    for part in line.split(',') {
        let mut words = part.split_whitespace();
        let n: u32 = words.next().and_then(|w| w.parse().ok()).unwrap_or(0);
        match words.next() {
            Some(w) if w.starts_with("file") => out.0 = n,
            Some(w) if w.starts_with("insertion") => out.1 = n,
            Some(w) if w.starts_with("deletion") => out.2 = n,
            _ => {}
        }
    }
    out
}

/// What a task's git state is computed from.
pub struct StateInput<'a> {
    pub repo: &'a Path,
    pub worktree: Option<&'a Path>,
    pub branch: Option<&'a str>,
    pub base: Option<&'a str>,
    pub base_sha: &'a str,
    pub running: bool,
}

/// contracts/worktree.md "State checks".
pub fn state(git: &Git, s: &StateInput) -> GitState {
    let mut st = GitState::default();
    let missing = s.worktree.is_some_and(|w| !w.is_dir());
    st.missing = missing;
    let dir = match s.worktree {
        Some(w) if !missing => w,
        _ => s.repo,
    };
    if s.worktree.is_some() && !missing {
        st.dirty = run(git, dir, &["status", "--porcelain=v1", "-uall"], SHORT)
            .is_ok_and(|o| !o.ok() || !o.stdout.is_empty());
    }
    let Some(branch) = s.branch else {
        st.head = ok_line(git, dir, &["rev-parse", "HEAD"], SHORT).unwrap_or_default();
        return st;
    };
    let rev = format!("refs/heads/{branch}");
    st.head = ok_line(
        git,
        s.repo,
        &["rev-parse", "--verify", "--quiet", &rev],
        SHORT,
    )
    .unwrap_or_default();
    if st.head.is_empty() {
        return st;
    }
    let ancestor_of = |target: &str| {
        run(
            git,
            s.repo,
            &["merge-base", "--is-ancestor", &rev, target],
            SHORT,
        )
        .is_ok_and(|o| o.ok())
    };
    let no_commits = st.head == s.base_sha;
    let mut merged;
    if let Some(base) = s.base {
        let base_ref = format!("refs/heads/{base}");
        merged = ancestor_of(&base_ref);
        if !merged {
            let upstream = ok_line(
                git,
                s.repo,
                &["for-each-ref", "--format=%(upstream)", &base_ref],
                SHORT,
            );
            let origin = format!("refs/remotes/origin/{base}");
            for r in upstream.into_iter().chain([origin]) {
                if r.starts_with("refs/remotes/")
                    && run(git, s.repo, &["show-ref", "--verify", "--quiet", &r], SHORT)
                        .is_ok_and(|o| o.ok())
                    && ancestor_of(&r)
                {
                    merged = true;
                    break;
                }
            }
        }
    } else {
        merged = ancestor_of(s.base_sha);
    }
    // A fresh task's branch equals its base: merged only once it ended.
    if no_commits && s.running {
        merged = false;
    }
    st.merged = merged;
    // Commits on neither the base nor any remote branch.
    let base_rev = s
        .base
        .map_or_else(|| s.base_sha.to_owned(), |b| format!("refs/heads/{b}"));
    st.unpushed = if merged {
        0
    } else {
        ok_line(
            git,
            s.repo,
            &["rev-list", "--count", &rev, "--not", "--remotes", &base_rev],
            SHORT,
        )
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
    };
    st
}

/// `worktree remove [--force]`; a missing folder is skipped (`Ok(false)`).
pub fn remove_worktree(git: &Git, main: &Path, path: &Path, force: bool) -> Result<bool, String> {
    if !path.exists() {
        return Ok(false);
    }
    let p = path.to_string_lossy().into_owned();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.extend(["--", &p]);
    match run(git, main, &args, LONG) {
        Ok(o) if o.ok() => Ok(true),
        Ok(o) => Err(last_line(&o.stderr)),
        Err(e) => Err(e.rpc().message),
    }
}

/// `branch -d` (`-D` with `force`): git's message when it refuses.
pub fn delete_branch(git: &Git, main: &Path, branch: &str, force: bool) -> Result<(), String> {
    let flag = if force { "-D" } else { "-d" };
    match run(git, main, &["branch", flag, "--", branch], LONG) {
        Ok(o) if o.ok() => Ok(()),
        Ok(o) => Err(last_line(&o.stderr)),
        Err(e) => Err(e.rpc().message),
    }
}

pub fn prune(git: &Git, main: &Path) {
    let _ = run(git, main, &["worktree", "prune"], LONG);
}

#[cfg(test)]
pub(crate) mod tests;
