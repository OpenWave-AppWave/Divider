# Contract: Protocol additions (capability `tasks`)

All additions are additive JSON-RPC methods over the spec 002/009 frames. A daemon offers them only
when it lists `tasks` in `HelloResult.capabilities` (spec 009); `divider-client` never sends them
otherwise and reports `TASKS_UNSUPPORTED` (120) locally. Types: data-model.md.

Nothing containing a `Secret` is logged by daemon or client. Requests carrying `auth` are not
recorded anywhere except the audit events of data-model.md.

## Tracker methods (calls run on the host, R1)

| Method | Params | Result |
|---|---|---|
| `tracker.check` | `{auth}` | `{user: String, api?: "site"\|"gateway", cloud_id?: String}` — Jira: tries the configured `api`; with `api` absent tries classic, then gateway (tenant_info); the client saves what worked |
| `tracker.search` | `{auth, query?: String (≤ 256), mine: bool, repo?: String (GitHub "owner/repo" filter), limit?: u32 (1–50, default 50)}` | `{issues: [IssueSummary]}` — `mine` without `query` = assigned to me, not done; `query` searches (key or text) |
| `tracker.issue` | `{auth, ref: String (any accepted reference form) \| IssueRef, repo?: String (folder, to resolve `gh:#N`)}` | `{issue: IssueContext, prompt: String, notes: PromptNotes, branch: String (suggested)}` — prompt per contracts/prompt.md (rendered with the suggested branch and worktree on; clients replace the branch line when the owner changes either) |

Every tracker method: domain check before any request (`TRACKER_DOMAIN`), 15 s per HTTP request,
response body ≤ 4 MiB, at most 2 redirects and only to a host in `auth.hosts` (vault) or
`api.github.com` (gh). Audit `tracker_use` per HTTP request made with a vault token.

## Task methods

| Method | Params | Result |
|---|---|---|
| `task.repo` | `{path: String, branch?: String}` | `RepoInfo` (no side effects) |
| `task.create` | `TaskCreate` | `{task: TaskInfo, session: SessionInfo}` — answered after the session is spawned; delivery continues in the daemon |
| `task.list` | `{git?: bool (default false)}` | `{tasks: [TaskInfo]}` newest first; includes records of other running instances (`instance` set) |
| `task.show` | `{task: String (id, issue key, or branch)}` | `{task: TaskInfo, prompt: String, entries: [WriteBackEntry]}` |
| `task.finish` | `{task}` | `{task: TaskInfo}` — settle now (R9) |
| `task.retry` | `{task}` | `{task: TaskInfo}` — every `failed` or `pending` entry → attempt now |
| `task.arm` | `{auth, task?: String}` | `{armed: [String] (task ids)}` — gives the token to one task or every task of `auth.account` that needs it; entries in `needs_credential` → `pending` now |
| `task.deliver` | `{task}` | `{task: TaskInfo}` — only from `prompt_state: failed` (else `TASK_REFUSED` reason `delivered` / `waiting`) |
| `task.write_back` | `{task, enabled: bool}` | `{task: TaskInfo}` — turning off drops pending entries and the held token |
| `task.remove` | `{task, force?: bool, delete_branch?: bool, drop_pending?: bool}` | `{removed_worktree: bool, deleted_branch: bool, kept_branch_reason?: String}` |
| `task.cleanup` | `{dry_run?: bool (default true)}` | `{candidates: [TaskInfo], removed: [String]}` |

Task addressing (`task` param): exact id; else a unique issue key (`PROJ-123`, `owner/repo#12`);
else a unique branch name; ambiguous → `INVALID_PARAMS` listing the ids.

### `task.create` order (R8)

1. Validate (types, sizes, `auth` domains, `grants` need capability `vault` on this daemon, 010
   validation of grants against the worktree's project).
2. Repository checks → `TASK_REPO_INVALID` (126).
3. Branch/worktree checks → `TASK_BRANCH_IN_USE` (127) with `data: {path}`.
4. `git worktree add` (if `worktree`).
5. Record written (`prompt_state: waiting`).
6. Session spawned (`cwd` = worktree or repo, `command` = `agent`, `grants`, hooks on, task link).
   Failure → rollback of steps 4–5, error `SPAWN_FAILED` (4) with git/spawn message.
7. Held token stored (audit `task_hold`); start transition enqueued if configured.
8. Result; background delivery begins.

Concurrent `task.create` calls run their git phase one at a time per daemon.

### `task.remove` refusals

`TASK_REFUSED` (129) with `data: {reasons: [..]}` from `running`, `dirty`, `unpushed`,
`pending_write_back` (needs `drop_pending`), unless `force` (which covers `dirty`, `unpushed`, not
`running`: the owner ends the session first). Branch deletion: `git branch -d`; with `force` and
`delete_branch`: `-D`.

## `SessionInfo.task`

Optional `{id, key, title, url}` on sessions started by `task.create` (data-model.md). Older
clients ignore it.

## Relay (spec 009 instances)

`task.finish`, `task.retry`, `task.arm`, `task.deliver`, `task.write_back`, `task.remove`,
`task.show` for a record whose `instance` is a relayed daemon that negotiated `tasks` are added to
the relay forwarding table (ids unchanged — task ids are global strings). If the owner is not
running, the receiving daemon adopts the record first (R12). `task.list` is answered from the
files; `task.create` and `tracker.*` are always local.

## Error codes (120–129)

| Code | Rust name (`rpc::code`) | When |
|---|---|---|
| 120 | `TASKS_UNSUPPORTED` | client-side: daemon did not negotiate `tasks` ("Divider on <host> is too old for tasks; reconnect to update it") |
| 121 | `TRACKER_AUTH` | tracker answered 401/403 (not a rate limit); `gh` missing or signed out (message names the fix on that host); no held token |
| 122 | `TRACKER_FAILED` | network error, timeout, 5xx, 429/rate limit, unexpected response; `data: {retryable: bool, status?: u16}` |
| 123 | `TRACKER_ISSUE_NOT_FOUND` | 404, or a reference that does not parse / resolve (`gh:#N` outside a GitHub repository) |
| 124 | — | unused (CLI exit 124 means timeout, spec 004) |
| 125 | `TRACKER_DOMAIN` | the request's host is not in the vault key's allowed domains; `data: {host, key}` |
| 126 | `TASK_REPO_INVALID` | not a folder, not a git repository, no commits, base not found, invalid branch name; `data: {reason}` |
| 127 | `TASK_BRANCH_IN_USE` | branch checked out in another worktree, or the worktree folder exists; `data: {path}` |
| 128 | `TASK_NOT_FOUND` | no task matches |
| 129 | `TASK_REFUSED` | `task.remove`/`task.deliver` refused; `data: {reasons: [String]}` |

`data` uses `RpcError.data` (added by spec 015; if not merged yet, this feature adds the same
optional field with the same serde rules). `METHOD_NOT_FOUND` from a daemon without `tasks` is
mapped by the client to code 120's message.

## Client API (`divider-client`)

- `Client::capabilities()` (009/011) gates every call on `tasks`.
- `tracker_check(auth)`, `tracker_search(auth, SearchParams)`, `tracker_issue(auth, IssueParams)`.
- `task_repo(path, branch)`, `task_create(TaskCreate)`, `task_list(git)`, `task_show(task)`,
  `task_finish`, `task_retry`, `task_arm(auth, task)`, `task_deliver`, `task_write_back(task, on)`,
  `task_remove(task, RemoveOptions)`, `task_cleanup(dry_run)`.
- `trackers::load() -> Trackers` (contracts/config.md) and
  `trackers::auth_for(account, &Vault | None) -> Result<TrackerAuth>`: builds `TrackerAuth` from the
  account and, for vault accounts, the unlocked vault of this machine (spec 010 client API), writing
  the client audit event `tracker_sent`.
- `trackers::arm_pending(client, &Trackers, &Vault)`: `task.list`, then `task.arm` once per account
  that has tasks in `needs_credential` and a token here; called by the desktop after connecting and
  after every unlock, and by `divider task retry`.
