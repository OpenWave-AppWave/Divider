# Contract: CLI (`divider task`)

Owner: `divider-cli::task`. Conventions of spec 004: `--host HOST` (`local`, `wsl:<distro>`, SSH
host; default inside a Divider session: its own host; outside one: `local`), readable table on a
terminal, JSON when stdout is not a terminal, errors as `divider: <message>` on stderr plus
`{"error": {code, message}}` on stdout when piped. Tokens come from this machine's vault (password
on the terminal, spec 010) or `gh` on the host (contracts/config.md). The host must offer `tasks`
(else exit 1 with code 120's message).

## Commands

| Command | Effect |
|---|---|
| `task new REF [options]` | start a task (below) |
| `task issues [--account A] [--host H] [--repo DIR] [--all-repos] [QUERY]` | without `QUERY`: issues assigned to me, not done; with: search. Columns: key, title, status, updated. `--repo` (default: current repository when the CLI runs on the host) filters GitHub issues |
| `task list [--host H] [--git]` | tasks: id, key, title, branch, session state, prompt state, write-back state; `--git` adds dirty / unpushed / merged / missing |
| `task show [--host H] [--prompt] TASK` | details, write-back entries with links and errors; `--prompt` prints the prompt that was sent |
| `task finish [--host H] TASK` | write back now |
| `task retry [--host H] TASK` | retry failed/pending write-backs now; re-arms tasks waiting for sign-in from this machine's accounts first |
| `task deliver [--host H] TASK` | send an undelivered prompt (once) |
| `task write-back [--host H] TASK on\|off` | turn write-back on or off |
| `task remove [--host H] [--force] [--delete-branch] [--yes] TASK` | remove (contracts/worktree.md); asks `y/N` on a terminal when pending write-backs would be dropped (`--yes` accepts) |
| `task cleanup [--host H] [--yes]` | list merged, clean, ended tasks; remove after `y/N` (`--yes` skips; without a terminal and without `--yes` it only lists) |
| `task accounts [--check] [--host H]` | list accounts from `trackers.toml`; `--check` runs `tracker.check` for each on `H` and prints the user or the error |

`TASK` = id, issue key or branch (contracts/rpc.md).

## `task new`

```
divider task new REF [--host H] [--repo DIR] [--base REF] [--branch NAME]
                     [--worktree | --no-worktree] [--agent CMD] [--key NAME]...
                     [--no-write-back] [--start-status NAME] [--finish-status NAME]
                     [--settle MINUTES] [--account NAME] [--yes]
```

1. Parse `REF` (contracts/tracker.md "References"); pick the account (`--account` overrides).
2. Repository: `--repo`, else the current directory's repository when the CLI runs on `H`, else the
   repository of the most recent task on `H` for the same Jira project key / GitHub repo (from
   `task.list`); none → exit 2 "give --repo". `task.repo` validates it (exit 1 on 126).
3. `tracker.issue` → prompt, notes, suggested branch (`--branch` overrides; the prompt's branch
   line follows it).
4. Print: issue line, repository, branch (with "exists — the task continues on it" or the 127
   error), worktree path, agent, keys, write-back settings, T-EXTERNAL (+ T-INVISIBLE, T-HTML,
   T-CUT), then the prompt.
5. Confirm on the terminal: `Start this task? [y]es / [e]dit / [N]o`. `e` opens `$VISUAL`, else
   `$EDITOR`, else `vi` (Windows: `notepad`) on a temporary file in Divider's temp folder (0600,
   deleted afterwards), then shows the edited prompt and asks again. No terminal → requires `--yes`
   (else exit 2 "confirm with --yes; the prompt comes from <tracker> and the agent will act on
   it").
6. `--key` → spec 010 `--key` rules (project of the worktree = the repository's project).
7. `task.create`; print `task <id> · <branch> · <worktree> · session <name> (id <n>)`, then wait
   up to 3 minutes for the prompt state to leave `waiting` (polling `task.show` every second) and
   print `prompt delivered`, `prompt not delivered: <reason> (divider task deliver <id>)`, or
   `prompt waiting (the agent needs you: divider attach <name>)` when the session is blocked.

Defaults from `trackers.toml [task]`: agent (`claude` if unset), worktree (true), settle (5).
`--worktree` is accepted and is the default.

JSON (piped): `{"task": TaskInfo, "session": SessionInfo, "prompt": "delivered"|"failed"|"waiting"}`.

## Exit codes

Existing codes only (spec 004/010): 0 success; 1 error (host refused: 120–129 other than below,
connection, I/O); 2 usage, no terminal for a needed confirmation or password, unknown account;
3 not found (`TRACKER_ISSUE_NOT_FOUND`, `TASK_NOT_FOUND`).

## Help text

`divider task new --help` ends with: "The prompt comes from the issue tracker and was written by
other people; the agent will act on it with full permissions. Read it before you confirm."
