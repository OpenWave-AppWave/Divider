# Contract: Tracker accounts (`trackers.toml`)

One file per machine, next to `tui.toml`: `~/.config/divider/trackers.toml` (Linux/macOS, honours
`XDG_CONFIG_HOME`), `%APPDATA%\divider\trackers.toml` (Windows). Shared by the desktop, the TUI
and the CLI on that machine. **Holds no secret values.** Owner: `divider-client::trackers`
(parse, validate, save; the desktop rewrites the whole file, so comments are not preserved; the
CLI and TUI only read it).

```toml
[task]
agent = "claude"          # default agent command (spec 004 command rules)
worktree = true           # default for new tasks
settle_minutes = 5        # write-back settle time default (0–1440)

[[jira]]
name = "acme"                         # used in `jira@acme:KEY`; first entry is the default
site = "acme.atlassian.net"
email = "kc@example.com"
vault_item = "b2a0c1…"               # spec 010 item id holding the API token
api = "site"                          # "site" (classic token) or "gateway" (scoped); set by Test
cloud_id = "…"                        # gateway only; set by Test
start_status = "In Progress"          # optional
finish_status = "In Review"           # optional
write_back = true                     # default for tasks of this account

[[github]]
name = "github"
token = "gh"                          # "gh" = GitHub CLI on the task's host
# vault_item = "c9d1…"                # alternative: token from the vault
write_back = true
```

Validation (load fails with line and reason; the desktop shows it in Settings → Trackers):
`name` unique, `^[a-z0-9_-]{1,32}$`; Jira `site` as data-model; exactly one of `token = "gh"` /
`vault_item` for GitHub; `vault_item` required for Jira; `settle_minutes` range.

Account id sent on the wire: `jira:<site>` / `github.com`.

Building `TrackerAuth` (`trackers::auth_for`):
- `token = "gh"` → `{source: "gh", account}` (no vault needed).
- `vault_item` → the vault of this machine must be unlocked (desktop: unlock dialog; CLI/TUI:
  password on the terminal, spec 010); item missing → error "the vault has no item <id> (Settings →
  Trackers)"; item `hosts` copied into `TrackerAuth.hosts`; audit `tracker_sent`.
