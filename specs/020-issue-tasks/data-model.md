# Data Model: Task from Issue, Worktree per Task

Wire types live in `divider-proto::task` (serde, snake_case field names like the rest of the
protocol); provider-internal types in `divider-tracker`; daemon state in `divider-core::task`.
`Secret` is spec 010's type (zeroize, `***` in `Debug`, plain JSON string on the wire).

## Protocol types (`divider-proto::task`)

### `Tracker`
`"jira" | "github"` (enum, lowercase).

### `TrackerAuth`
Tagged by `source`.

| Variant | Fields | Rules |
|---|---|---|
| `vault` | `tracker`, `account: String`, `site?: String` (Jira), `email?: String` (Jira), `api?: "site"\|"gateway"` (Jira), `cloud_id?: String` (gateway), `token: Secret`, `hosts: [String]` (the vault item's allowed domains), `key: {item: String, name: String}` | Jira requires `site` matching `^[a-z0-9-]+\.atlassian\.net$`, `email`, `api`; `gateway` requires `cloud_id`; every request host ∈ `hosts` else `TRACKER_DOMAIN` |
| `gh` | `account: String` | GitHub only; the daemon runs `gh auth token` per use |

`account` is the account's stable id from `trackers.toml` (`jira:<site>` or `github.com`), used to
match held tokens and `task.arm`.

### `IssueRef`

| Field | Type | Rule |
|---|---|---|
| `tracker` | Tracker | |
| `account` | String | as in `TrackerAuth` |
| `key` | String | Jira `PROJ-123` (`^[A-Z][A-Z0-9_]+-[1-9][0-9]*$`); GitHub `owner/repo#N` |
| `url` | String | browser URL (filled by the daemon) |

### `IssueSummary` (search rows)
`{ref: IssueRef, title, status, kind?: String (issue type / "pull request"), priority?: String,
updated: String (ISO from the tracker), project?: String}`.

### `IssueContext`

| Field | Type | Rule |
|---|---|---|
| `ref` | IssueRef | |
| `title`, `status` | String | |
| `kind`, `priority`, `assignee`, `reporter` | String? | display names |
| `labels` | [String] | |
| `description` | String | markdown (ADF converted for Jira) |
| `comments` | [{author, created, body}] | newest 20, oldest first; `body` markdown |
| `comments_total` | u32 | |
| `attachments` | [{name, url}] | |
| `transitions` | [String] | Jira transition names available now (for the dialog's status pickers); empty for GitHub |

### `PromptNotes`
`{removed_invisible: u32, html_comments: u32, dropped_comments: u32, description_cut: bool}`.

### `RepoInfo` (`task.repo` result)
`{root, main, head_branch?: String (null when detached), head_sha, github?: String ("owner/repo"
from origin), branch_exists?: bool, branch_worktree?: String (path where the asked branch is checked
out), worktree_path?: String (where a new worktree for the asked branch would go)}`.

### `WriteBackSettings`

| Field | Type | Default | Rule |
|---|---|---|---|
| `enabled` | bool | true | false → nothing is ever posted |
| `comment` | bool | true | |
| `start_status` | String? | null | Jira only; transition name, case-insensitive match on transition `name` or `to.name` |
| `finish_status` | String? | null | Jira only |
| `settle_secs` | u32 | 300 | 0–86,400 |

### `TaskCreate` (params of `task.create`)

| Field | Type | Rule |
|---|---|---|
| `issue` | IssueRef | |
| `title` | String | ≤ 512 bytes |
| `repo` | String | folder on the host (`~` expanded) |
| `base` | String? | ref; default `HEAD` of `repo` |
| `worktree` | bool | default true |
| `branch` | String? | required when `worktree`; validated with `git check-ref-format --branch` |
| `agent` | [String] | argv, non-empty, ≤ 64 entries |
| `prompt` | String | 1 byte – 64 KiB |
| `grants` | [Grant] | spec 010 `CreateOptions.grants` (requires capability `vault` when non-empty) |
| `write_back` | WriteBackSettings | |
| `auth` | TrackerAuth? | required when `write_back.enabled` and the account is not `gh` (else the task starts in `needs_credential`) |
| `cols`, `rows` | u16 | initial terminal size, as `session.create` |

### `TaskInfo`

| Field | Type | Rule |
|---|---|---|
| `id` | String | 8 hex |
| `issue` | IssueRef | |
| `title` | String | |
| `repo` | String | main worktree root |
| `base` | String? | branch name of the base when it was a branch |
| `base_sha` | String | |
| `branch` | String? | null without worktree and with a detached `HEAD` |
| `worktree` | String? | null without worktree |
| `agent` | [String] | |
| `session` | u64? | null once removed from the daemon |
| `session_state` | `"running" \| "exited" \| "lost"` | `lost` = daemon that ran it is gone |
| `exit_code` | u32? | |
| `prompt_state` | `"waiting" \| "delivered" \| "failed"` | |
| `prompt_error` | String? | |
| `write_back` | WriteBackInfo | |
| `created_ms` | u64 | |
| `instance` | String? | set when the owning daemon is another running instance (009) |
| `git` | GitState? | only when `task.list {git: true}` |

### `WriteBackInfo`
`{settings: WriteBackSettings, state: "idle" | "settling" | "pending" | "posted" |
"needs_credential" | "failed" | "off", credential: "held" | "gh" | "none", settle_at_ms?: u64,
next_attempt_ms?: u64, last_error?: String, last_posted_ms?: u64, last_link?: String,
transitions_available?: [String] (after a missing-transition failure), pending: u32}`.

`state` precedence: `off` (disabled) > `failed` (any failed entry not superseded) >
`needs_credential` > `pending` > `settling` > `posted` (≥ 1 posted, nothing pending) > `idle`.

### `GitState`
`{dirty: bool, unpushed: u32, merged: bool, missing: bool, head: String}`.

### `SessionInfo.task` (spec 002 type, new optional field)
`{id: String, key: String, title: String, url: String}`; `#[serde(default,
skip_serializing_if = "Option::is_none")]`; absent from older daemons.

## Tracker-internal types (`divider-tracker`)

- `HttpRequest {method, host, path_and_query, headers: Vec<(name, value)>, body: Option<Vec<u8>>}`
  and `HttpResponse {status, headers, body}` — the only I/O boundary.
- `Provider` = `Jira {site, email, api, cloud_id}` | `GitHub`; methods build requests and parse
  responses: `check`, `search`, `issue`, `comments`, `transitions`, `apply_transition`,
  `post_comment`, `find_marker`.
- `TrackerError` = `Auth` | `NotFound` | `Domain {host}` | `Temporary {retry_after_secs?}` |
  `Rejected {status, message}` | `Malformed {what}` → mapped to codes 121–125.
- `RefInput` parse result: `Jira {account?, key}` | `GitHub {repo?: "o/r", number}` | `Url(…)`.
- `CommentFacts {outcome, branch?, host, base, commits: u32, subjects: [String] (≤ 20),
  files: u32, insertions: u32, deletions: u32, marker}` → `jira_adf()` / `github_markdown()`.

## Daemon state (`divider-core::task`)

### Task record (`~/.divider/state/tasks/<id>.json`, format 1)

| Field | Type | Notes |
|---|---|---|
| `format` | u32 | 1 |
| `id`, `issue`, `title`, `repo`, `base`, `base_sha`, `branch`, `worktree`, `agent` | as `TaskInfo` | |
| `created_branch`, `created_worktree` | bool | what `task.create` made (rollback, removal report) |
| `instance` | String | owning daemon instance |
| `session` | u64? | |
| `session_state`, `exit_code` | | written on exit / adoption |
| `prompt` | String | final prompt (≤ 64 KiB); kept for "show what was sent" |
| `prompt_state`, `prompt_error`, `delivered_turn` | | |
| `write_back` | WriteBackSettings | |
| `last_written_head` | String? | |
| `finish_transition_done` | bool | |
| `entries` | [WriteBackEntry] | queue and history (posted entries kept: ≤ 50, oldest posted dropped) |
| `credential` | `"none" \| "gh" \| "held" \| "needs"` | never the token |
| `created_ms`, `updated_ms` | u64 | |

Unknown fields are kept on rewrite (`#[serde(flatten)] extra`), so a newer build's records survive
an older owner (009 relay case).

### `WriteBackEntry`

| Field | Type | Notes |
|---|---|---|
| `seq` | u32 | per task, from 1 |
| `kind` | `"comment" \| "start_transition" \| "finish_transition"` | |
| `marker` | String | `divider-task <id>#<seq>` |
| `facts` | CommentFacts? | frozen when enqueued (comment) |
| `target` | String? | transition name |
| `state` | `"pending" \| "posted" \| "failed" \| "needs_credential"` | |
| `attempts` | u32 | |
| `first_ms`, `next_ms` | u64 | 72 h limit counts from `first_ms` |
| `in_flight` | bool | true while a request may have been sent (R10 idempotency) |
| `last_error` | String? | |
| `link` | String? | comment URL |

State transitions: `pending → posted` (2xx or marker found) · `pending → pending` (temporary,
`next_ms` advanced) · `pending → needs_credential` (no token / 401/403) · `needs_credential →
pending` (`task.arm`) · `pending → failed` (permanent, or 72 h passed) · `failed → pending`
(`task.retry`).

### `TaskCredential` (memory only)
`{task: String, auth: TrackerAuth}` in a `HashMap<task id, TrackerAuth>`; dropped per R10; carried
across handover in header field `tasks`; never serialised anywhere else.

### `Settle` (memory only)
Per running task: `{candidate_since_ms?: u64}` rebuilt from `SessionStatus` after restore.

### `Delivery` (memory only)
Per task in `waiting`: the internal send waiter; rebuilt from records after handover/start.

### Handover header field `tasks` (format 1)

```json
{ "format": 1,
  "credentials": [
    { "task": "7f3a9c21",
      "auth": { "source": "vault", "tracker": "jira", "account": "jira:acme.atlassian.net",
                "site": "acme.atlassian.net", "email": "kc@example.com", "api": "site",
                "token": "ATATT3x…", "hosts": ["acme.atlassian.net"],
                "key": { "item": "b2a0…", "name": "Jira" } } } ] }
```

Absent when no token is held. The buffer is zeroized after writing (A) and parsing (B), as 010
does for `vault`.

## Client-side configuration (`trackers.toml`)

See contracts/config.md. Parsed by `divider-client::trackers` (shared by desktop, TUI, CLI).

## Audit events (spec 010 logs, new values of `event`)

| Log | Event | Extra fields |
|---|---|---|
| host | `tracker_use` | `account`, `key` (name or `gh`), `domain`, `method`, `status` |
| host | `task_hold` / `task_drop` | `task`, `account`, `key` |
| client | `tracker_sent` | `host`, `key`, `purpose` (`read` \| `write_back` \| `arm`) |
