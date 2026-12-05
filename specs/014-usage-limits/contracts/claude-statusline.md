# Contract: Claude Code status line chain and usage reports from hooks

Extends spec 003 `contracts/claude-hooks.md` and spec 007 `contracts/sessions.md`. Research R2–R4.

## Files written by the daemon (per instance, at start)

| Path | Content |
|---|---|
| `~/.divider/run/<instance>/claude-settings.json` | spec 003 `hooks` **plus** `"statusLine": {"type": "command", "command": "<statusline command>"}`, mode 0600 |
| `~/.divider/run/<instance>/claude-settings-hooks.json` | spec 003 `hooks` only (the file spec 003 wrote), mode 0600 |

`<statusline command>`: Unix `'<bin>' hook claude-statusline` (`<bin>` = absolute path of the
running `divider`, shell-quoted, as the hook command); Windows `divider hook claude-statusline`
(bare name, spec 007 rule). No `padding`, no `refreshInterval`.

## Which file a session gets

At spawn, when Claude hooks are on for the session (spec 003: global `[status] claude_hooks` and
`session.create hooks`):

| `[usage] claude_statusline` | Settings file |
|---|---|
| `true` (default) | `claude-settings.json` |
| `false` | `claude-settings-hooks.json` |

The chosen path is used by the argv injection, `BASH_FUNC_claude%%` and the PowerShell function
(spec 003/007, unchanged otherwise), and exported as `DIVIDER_CLAUDE_SETTINGS`. The Unix wrapper
uses `${DIVIDER_CLAUDE_SETTINGS:-<built-in claude-settings.json>}` in place of its fixed path.
Hooks off → no `--settings` at all (unchanged), so no status line.

`settings.toml`:

```toml
[usage]
claude_statusline = false   # Divider stops adding its status line to new Claude Code sessions
```

## `divider hook claude-statusline` (hidden command, host side)

Input: Claude Code's status line JSON on stdin (≤ 1 MiB; larger → treated as unparseable).
Environment: `DIVIDER_SESSION`, `DIVIDER_SOCKET` (inherited from the session through Claude Code).

1. Read stdin fully. Parse as JSON (failure → skip step 3, still run step 2 with the raw bytes).
2. **Owner's command.** Find it (first match wins; files missing, unreadable or invalid JSON are
   skipped; only the `statusLine` member is used):
   1. `<project>/.claude/settings.local.json`
   2. `<project>/.claude/settings.json`
   3. `<config>/settings.json`

   `<project>` = input `workspace.project_dir`, else `cwd`, else the process cwd; `<config>` =
   `$CLAUDE_CONFIG_DIR`, else `~/.claude` (`%USERPROFILE%\.claude`). A match needs
   `statusLine.type == "command"` and a non-empty `statusLine.command` that does not contain
   `hook claude-statusline` (loop guard; such an entry is skipped and the search continues).

   Run it: Unix `/bin/sh -c <command>`; Windows `<bash> -c <command>` with `<bash>` =
   `$CLAUDE_CODE_GIT_BASH_PATH`, else `bin\bash.exe` two levels above the first `git.exe` on
   `PATH`, else `cmd.exe /d /s /c <command>`. Working directory: input `cwd` (if it exists), else
   the process cwd. Environment: inherited. stdin: the exact bytes read in step 1. stdout: copied
   to our stdout as it arrives (bytes unchanged). stderr: inherited.
3. **Report** (concurrently with step 2, on its own thread): if `DIVIDER_SESSION` and
   `DIVIDER_SOCKET` are set, connect (`ipc::connect_blocking`), `hello {protocol: 2,
   capabilities: ["usage"]}`, and when `usage` is negotiated send
   `usage.report {session: $DIVIDER_SESSION, claude: {session_id, transcript_path, model:
   model.id, cost_usd: cost.total_cost_usd, rate_limits: {five_hour, seven_day}}}` — only the
   fields present in the input, each trimmed to the data-model limits. The whole step is abandoned
   after 500 ms. Any failure: one line appended to `~/.divider/log/daemon-<instance>.log` at most
   once per process; nothing on stdout or stderr.
4. Wait for the owner's command up to 5 s from its start; past that, kill it (process group on
   Unix, job object on Windows) and exit 0. Otherwise exit with its exit code. No owner command:
   print nothing, exit 0 once step 3 is done or abandoned.

Latency bound: step 3 never delays step 2's output; our stdout is closed as soon as the owner's
command closes its stdout; the process exits at most 500 ms after the owner's command ends (only
when the daemon is slow; normally the report is answered within milliseconds, SC-003).

## `divider hook claude` (spec 003 command, extended)

For `UserPromptSubmit` and `Stop` events whose input has `session_id` and `transcript_path`, the
command also sends `usage.report {session, claude: {session_id, transcript_path}}` on the same
connection, after `status.report`, when `usage` is negotiated. Nothing else changes (still prints
nothing, exits 0, 5 s hook timeout).

## Guarantees

| Item | Rule |
|---|---|
| Owner's output | byte-identical to running their command with the same stdin (SC-003) |
| Owner's files | never written; only read as above |
| Secrets | none read or sent; the report carries only the listed fields |
| Daemon down / older | owner's line shown as usual; no report |
| Switch off | new sessions get no status line from Divider; running sessions keep what they started with |

## Limits (documented)

- Managed settings with a `statusLine`, or `disableAllHooks`, override or remove ours: no Claude
  limit figures for those sessions.
- The owner's `padding` and `refreshInterval` are not applied.
- With no owner status line, Claude Code shows an empty status line row.
