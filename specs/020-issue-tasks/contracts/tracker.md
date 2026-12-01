# Contract: Tracker providers and write-back bodies (`divider-tracker`)

Sans-I/O: every function returns an `HttpRequest` or parses an `HttpResponse`
(data-model.md). `divider-core::task::http` executes requests (spec 010's hyper http1 client,
`tokio-rustls` with the host's native roots, 15 s, ≤ 4 MiB body, ≤ 2 redirects to allowed hosts).
Research R3–R5 carry the reasoning.

## References (`refs::parse`)

| Input | Result |
|---|---|
| `jira:PROJ-123` | Jira, default account (first `[[jira]]`) |
| `jira@<name>:PROJ-123` | Jira, account named `<name>` |
| `https://<site>.atlassian.net/browse/PROJ-123` (query/fragment ignored) | Jira, account with that site |
| `gh:owner/repo#12`, `github:owner/repo#12` | GitHub |
| `gh:#12`, `gh:12` | GitHub, repo from `origin` of the task's repository (daemon side) |
| `https://github.com/owner/repo/issues/12` or `/pull/12` | GitHub |
| bare `PROJ-123` (CLI only) | Jira, default account |
| anything else | `TRACKER_ISSUE_NOT_FOUND` "not an issue reference: …" |

Owner/repo: `^[A-Za-z0-9-]{1,39}/[A-Za-z0-9._-]{1,100}$`; numbers `1..=2^31`.

## Jira (`Provider::Jira {site, email, api, cloud_id}`)

Base: `api = site` → host `<site>`; `api = gateway` → host `api.atlassian.com`, path prefix
`/ex/jira/<cloud_id>`. Headers: `Authorization: Basic base64(email ":" token)`, `Accept:
application/json`, `Content-Type: application/json` on bodies, `User-Agent: divider/<version>`.
`tenant_info` (`GET https://<site>/_edge/tenant_info`) carries no `Authorization`.

| Function | Request | Parse |
|---|---|---|
| `check` | `GET /rest/api/3/myself` | `displayName` |
| `search(mine, query, limit)` | `POST /rest/api/3/search/jql` `{jql, fields: ["summary","status","issuetype","priority","updated","project"], maxResults}` | `issues[].{key, fields.summary, fields.status.name, fields.issuetype.name, fields.priority.name, fields.updated, fields.project.key}` |
| `issue(key)` | `GET /rest/api/3/issue/<key>?fields=summary,description,status,issuetype,priority,assignee,reporter,labels,project,attachment,updated` | description ADF → markdown; attachments `[{filename, content}]` |
| `comments(key)` | `GET /rest/api/3/issue/<key>/comment?orderBy=-created&maxResults=20` | `comments[].{author.displayName, created, body (ADF)}`, `total`; reversed to oldest first |
| `transitions(key)` | `GET /rest/api/3/issue/<key>/transitions` | `[{id, name, to.name}]` |
| `apply_transition(key, id)` | `POST /rest/api/3/issue/<key>/transitions` `{"transition": {"id": "<id>"}}` | 204 |
| `post_comment(key, adf)` | `POST /rest/api/3/issue/<key>/comment` `{"body": <adf>}` | `id` → link `https://<site>/browse/<key>?focusedCommentId=<id>` |
| `find_marker(key, marker)` | as `comments` | true if any comment's plain text contains `marker` |
| `status(key)` | `GET /rest/api/3/issue/<key>?fields=status` | `fields.status.name` |

JQL: mine → `assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC`; query that
is an issue key → `key = "<KEY>"`; other query → `text ~ "<q>" AND statusCategory != Done ORDER BY
updated DESC` with `\` → `\\`, `"` → `\"`; `mine` + query → both conditions.

Transition matching: case-insensitive equality with the transition `name`, else with `to.name`;
none → entry failed with `last_error` "no transition to '<target>'", `transitions_available` set,
comment unaffected.

## GitHub (`Provider::GitHub`)

Host `api.github.com`. Headers: `Authorization: Bearer <token>`, `Accept:
application/vnd.github+json`, `X-GitHub-Api-Version: 2022-11-28`, `User-Agent: divider/<version>`.

| Function | Request | Parse |
|---|---|---|
| `check` | `GET /user` | `login` |
| `search(mine, query, repo, limit)` | `GET /search/issues?q=<terms>&sort=updated&order=desc&per_page=<limit>`; terms: `is:issue is:open archived:false` + `assignee:@me` (mine) + `repo:<o/r>` (repo) + query text | `items[].{number, title, state, html_url, updated_at, repository_url}` |
| `issue(o/r, n)` | `GET /repos/<o>/<r>/issues/<n>` | `title, state, body, labels[].name, assignee.login, user.login, comments, html_url, pull_request?` |
| `comments(o/r, n, total)` | `GET /repos/<o>/<r>/issues/<n>/comments?per_page=100&page=<ceil(total/100)>` (and the page before when the last holds < 20) | `[{user.login, created_at, body}]`, newest 20 |
| `post_comment(o/r, n, md)` | `POST /repos/<o>/<r>/issues/<n>/comments` `{"body": md}` | `html_url` |
| `find_marker` | newest page as `comments` | body contains `<!-- <marker> -->` |

A query of the form `#N` / `N` with `repo` set → `issue` instead of search. Query terms are
percent-encoded (`percent-encoding`, query set), spaces as `+`.

## Response classification (both)

| Response | `TrackerError` | Code |
|---|---|---|
| 2xx with the expected shape | — | — |
| 2xx, wrong shape | `Malformed` | 122, not retryable |
| 401; 403 without rate-limit signs | `Auth` | 121 |
| 404 (and GitHub 410) | `NotFound` | 123 |
| 429; 403 with `x-ratelimit-remaining: 0` or `retry-after` | `Temporary {retry_after}` from `retry-after` (seconds) or `x-ratelimit-reset` (epoch) | 122, retryable |
| 5xx, connect/TLS/timeout errors | `Temporary` | 122, retryable |
| other 4xx | `Rejected {status, message}` (Jira `errorMessages`/`errors`, GitHub `message`) | 122, not retryable |

## Write-back bodies (`writeback::*`)

Facts (data-model `CommentFacts`) are computed by the daemon from git and session state when the
entry is enqueued.

Outcome text: `done` → "finished its turn"; `error` → "reported an error"; `exited(n)` → "exited
with code n"; `killed` → "was stopped"; `lost` → "ended when Divider on the host restarted";
`finish_now` → "was marked finished by the owner".

**GitHub markdown**:

```markdown
**Divider** · the agent <outcome> on branch `PROJ-12-fix-login` (host `vps-1`).

- 3 commits since `main`, 5 files changed, +120 −14
- Fix redirect after login
- Add regression test
- Update changelog

<!-- divider-task 7f3a9c21#2 -->
```

No worktree: "in `<folder name>`" replaces "on branch …". No commits: "No commits since `<base>`."
More than 20 commits: the newest 20 subjects, then "… and n more". Subjects are single-line, ≤ 200
characters each, with backticks and `<` escaped.

**Jira ADF**: same content — paragraph 1 (text with `strong` "Divider", `code` branch), a
`bulletList` (one item per line above), and a final paragraph with the marker text
`divider-task 7f3a9c21#2` (ADF has no hidden comments; it is short and searchable).

The host name is the daemon's system hostname (the client's alias for the host is unknown to the
daemon).
