# Contract: Claude Code session-only hooks

## Files written by the daemon (per instance, at start; never in owner files)

| Path | Content |
|---|---|
| `~/.divider/run/<instance>/agent-bin/claude` | POSIX sh wrapper, mode 0755 |
| `~/.divider/run/<instance>/claude-settings.json` | `{"hooks": …}` only, mode 0600 |

Settings (`<bin>` = absolute path of the running `divider` binary, shell-quoted):

| Event | Matcher | Reported |
|---|---|---|
| `UserPromptSubmit` | — | working |
| `PostToolUse` | — (all tools) | working |
| `PreToolUse` | `AskUserQuestion` | blocked / question |
| `PermissionRequest` | — | blocked / permission, "Permission to use <tool>" |
| `Notification` | — | `permission_prompt` → blocked / permission; `elicitation_dialog` → blocked / question; others ignored |
| `Stop` | — | done |
| `SessionEnd` | — | clear |

Each hook: `{"type": "command", "command": "<bin> hook claude", "timeout": 5}`, synchronous so
events arrive in order. The command prints nothing and always exits 0 (it never makes a permission
decision; other hooks of the owner run unchanged — Claude Code merges `--settings` hooks with the
owner's).

## How Claude Code gets them (hooks enabled)

1. Session program `…/claude ARGS` (basename `claude`, with a `/`): run as
   `…/claude --settings <file> ARGS`.
2. Session program `claude ARGS` or `claude` typed in a shell: `PATH=<agent-bin>:$PATH` resolves the
   wrapper.
3. bash (any `PATH` order): `BASH_FUNC_claude%%=() { '<wrapper>' "$@"; }` makes `claude` a function
   that calls the wrapper.

Wrapper: finds the real `claude` on `PATH` without its own directory (exit 127 with
`claude: command not found` if none); if stdin and stdout are terminals, `DIVIDER_SESSION` is set
and `<bin>` is executable → `exec real --settings <file> "$@"`; else `exec real "$@"` (a missing
`<bin>` also logs one line to the daemon log).

Limits: zsh/fish startup files that put another `claude` before the wrapper bypass it (7501 status
still works). A user `--settings` on the command line takes precedence over ours.

## Disabling

- Global: `$XDG_CONFIG_HOME/divider/settings.toml` (default `~/.config/divider/settings.toml`):
  `[status]` `claude_hooks = false`. Read at each session start.
- Per session: `session.create` `hooks: false` (`divider new --no-hooks`).

Disabled: none of 1–3; the program runs with exactly the given command line.

## `divider hook claude` (hidden command, host side)

Input: Claude Code hook JSON on stdin (≤ 1 MiB; `hook_event_name`, `tool_name`,
`notification_type`, `message`). Environment: `DIVIDER_SESSION`, `DIVIDER_SOCKET`. Connects to the
socket, `hello`, `status.report {session, state, kind?, message?, agent: "claude"}`, exits 0.
Unmapped events: nothing sent. Missing environment or unreachable daemon: one line appended to
`~/.divider/log/daemon-<instance>.log`, exit 0.
