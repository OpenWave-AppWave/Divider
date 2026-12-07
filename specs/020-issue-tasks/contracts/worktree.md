# Contract: Git operations and worktree lifecycle (`divider-core::task::git`)

Every command: `git` from the daemon's `PATH` (Windows: `git.exe`), argv only, `-C <dir>`, `--`
before paths, env `GIT_TERMINAL_PROMPT=0`, `LC_ALL=C`, `GIT_OPTIONAL_LOCKS=0` for read-only
commands, 60 s limit (5 s for list checks), stdout/stderr capped at 1 MiB, stderr's last line in
error messages. Never `fetch`, `push`, `pull`, `checkout` in the main folder, `reset`, `clean`.
Research R7, R8, R11.

## `task.repo` / creation checks

| Step | Command | Failure |
|---|---|---|
| repository root | `rev-parse --show-toplevel` | 126 "not a git repository: <path>" |
| main worktree | `rev-parse --path-format=absolute --git-common-dir` → parent of the common dir (bare repositories refused) | 126 |
| HEAD | `rev-parse --verify --quiet HEAD^{commit}`; `symbolic-ref --quiet --short HEAD` | 126 "the repository has no commits" |
| base | `rev-parse --verify --quiet <base>^{commit}` | 126 "base <base> not found" |
| GitHub repo | `remote get-url origin` parsed (R5) | none (field absent) |
| branch name | `check-ref-format --branch <b>` | 126 "invalid branch name" |
| branch exists | `show-ref --verify --quiet refs/heads/<b>` | — |
| checked out | `worktree list --porcelain` (`branch refs/heads/<b>`) | 127 with that worktree's path |
| folder | `<main parent>/<main name>.worktrees/<b>` exists | 127 with the path |

## Creation

- New branch: `worktree add -b <b> -- <path> <base_sha>`.
- Existing branch: `worktree add -- <path> <b>` (base ignored; `base_sha` = merge-base of `<b>`
  and the base, for commit counts).
- No worktree: nothing; `branch` = current branch or null when detached; `base_sha` = `HEAD`.
- Rollback (spawn failed): `worktree remove --force -- <path>` if created, `branch -D -- <b>` if
  created, `worktree prune`.

## Facts for write-back

| Fact | Command |
|---|---|
| head | `rev-parse --verify <b>^{commit}` (no worktree: `HEAD` in the repo) |
| commits, subjects | `rev-list --count <base_sha>..<head>`; `log --format=%s -n 20 <base_sha>..<head>` |
| files, +, − | `diff --shortstat <base_sha> <head>` |

## State checks (`task.list {git: true}`, cached 10 s per task)

| Field | Command / rule |
|---|---|
| `missing` | worktree folder absent (then `dirty` false, other checks on the branch only) |
| `dirty` | `-C <wt> status --porcelain=v1 -uall` non-empty |
| `merged` | `merge-base --is-ancestor <b> <base>`; else, when `refs/remotes/<upstream-of-base>` (from `for-each-ref --format=%(upstream) refs/heads/<base>`) or `refs/remotes/origin/<base>` exists, the same against it. A branch with zero commits since `base_sha` counts as merged only when the session is not running. |
| `unpushed` | `rev-list --count <b> --not --remotes` (0 when merged) |

## Removal (`task.remove`)

1. Session running → refuse (`running`), even with `force`.
2. Without `force`: refuse with every reason that applies — `dirty`, `unpushed` (> 0 and not
   merged), `pending_write_back` (pending/needs_credential entries, unless `drop_pending`).
3. `worktree remove [--force] -- <wt>` (`--force` only with `force`); missing folder → skip.
4. `branch -d -- <b>`; failure → keep, `kept_branch_reason` = git's message; with `force` +
   `delete_branch` → `branch -D`. Branches the task did not create (`created_branch` false) are
   deleted only with `delete_branch`.
5. `worktree prune`; delete the record; drop the held token (audit `task_drop`).

No-worktree tasks: steps 1, 2 (`pending_write_back` only), 5 — folder and branch untouched.

## Clean-up (`task.cleanup`)

Candidates: worktree tasks with `merged` ∧ session not running ∧ (`!dirty` ∨ `missing`) and no
pending write-back. `dry_run: true` → list; `false` → remove each as above without force; one
failure does not stop the others (reported per task).

## Tests (`divider-core/src/task/git/tests.rs`, real `git` in temp dirs)

New branch; existing branch reused; branch checked out elsewhere → 127; folder exists → 127;
repo without commits → 126; task from inside a linked worktree lands next to the main folder;
rollback leaves no branch/worktree; dirty/unpushed/merged matrix incl. merged into `origin/main`
only; missing folder; clean-up selects exactly the merged-clean-ended set; branch names with `/`.
