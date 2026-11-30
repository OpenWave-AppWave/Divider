# Contract: `divider` CLI verbs (spec 004)

`divider` and `dv` are the same binary (R11). Spec 002/003/006 commands (`hosts`, `connect`,
`list`/`ls`, `new`, `attach`, `detach`, `rename`, `kill`, `status`) are unchanged except where noted:
`list` (below) and `new`, which inside a session without a host records the new session as a
helper like `run` and accepts `--outlive-parent`.

## Target host

New verbs take `--host HOST` (`local`, `wsl:<distro>`, an SSH host; spec 006). Without it, inside
a Divider session they talk to that session's daemon (`DIVIDER_SOCKET`); outside one they fail with
exit 1 `no host given (and not inside a Divider session)`.

## Verbs

```text
divider run [--bg] [--name NAME] [--cwd DIR] [--timeout SECS] [--task TEXT]
            [--outlive-parent] [--no-report] [--no-hooks] [--host HOST] [--] [COMMAND]...
divider send [--force] [--wait SECS] [--host HOST] SESSION TEXT
divider keys [--host HOST] SESSION KEY...
divider interrupt [--host HOST] SESSION
divider wait [--timeout SECS] [--exit | --output TEXT] [--host HOST] SESSION
divider wait --children all|any [--timeout SECS]
divider read [--lines N] [--json] [--host HOST] SESSION
divider list [HOST]                     # alias ls; JSON when piped; helpers indented under parents
divider --skill                         # print the agent manual
divider skill install [--claude] [--codex] [--omp] [--agents-md [FILE]]
```

### `run`

- COMMAND: none → the login shell; one argument with whitespace or any of `|&;<>()$\`"'*?[]#~=%`
  → `sh -c <argument>`; otherwise the arguments are the argv. Options go before COMMAND.
- Inside a session without `--host`: the new session is a helper of `$DIVIDER_SESSION`
  (`--outlive-parent`: it survives the parent; `--no-report`: no reports into the parent).
- Foreground (default): on a terminal, output is copied live (no input is forwarded; Ctrl+C ends
  only the CLI); otherwise the rendered text (up to 10,000 lines) is printed when the program ends.
  Exit code: the program's (1 when it has none). After `--timeout` (default 180; 0 = no limit):
  stderr `[divider] still running as NAME (id ID)`, exit 124.
- `--bg`: prints the address and exits 0.
- `--task TEXT`: delivered once the program is ready for input (as `send`, limit 60 s). Exit 5
  with `task.delivered: false` when it could not be delivered (the session keeps running).
- Human output (`--bg`): `NAME (id ID)` and, with a task, `task delivered` / `task not delivered: …`.
- JSON (`--bg`, piped): `{"session": 7, "name": "reviewer", "parent": 3, "task": {"delivered": true}}`
  (`parent` and `task` omitted when absent; a failed task adds `"error": "<code name>"`).

### `send`

Types TEXT as one submitted message (paste + Enter, research R2). `--force` sends even while the
target is blocked. `--wait SECS` (default 60, at most 600) limits waiting for readiness and the
owner's draft. JSON: `{"session": 7, "delivered": true, "bracketed": true}`. Human: `sent to NAME (id ID)`.

### `keys`, `interrupt`

KEY: `enter`, `esc`, `tab`, `backspace`, `space`, `up`, `down`, `left`, `right`, `home`, `end`,
`pageup`, `pagedown`, `delete`, `insert`, or one character; optional `ctrl+`, `alt+`, `shift+`
prefixes (`ctrl+c`, `shift+tab`). `interrupt` presses the program's stop key (Esc for an agent,
Ctrl+C otherwise). JSON: `{"session": 7, "keys": ["esc"]}`.

### `wait`

Returns when the target stops working (default), exits (`--exit`), or prints TEXT after the wait
started (`--output TEXT`), or after `--timeout` (default 180, 1–86400). `--children all|any` waits
on the caller's helpers (only inside a session). JSON: `WaitResult`
`{"session": 7, "name": "reviewer", "reason": "done", "state": "done", "turn": 2, "message": "…", "exit_code": null}`;
`--children all`: `{"results": [WaitResult, …]}`. Human: `NAME (id ID): done (turn 2): message`,
`NAME (id ID): exited with code 0`, `NAME (id ID): still working after 180 s (timeout)`.

| reason | meaning | exit |
|---|---|---|
| `done` / `idle` | the agent finished its turn / is not working | 0 |
| `output` | TEXT appeared | 0 |
| `blocked` | the agent needs a decision | 9 |
| `error` | the agent reported an error | 10 |
| `exited` | the program ended (`exit_code`) | 11 |
| `timeout` | still running; check in again | 124 |

`--children any`: the first result and its code. `--children all`: 0 when every helper is
done/idle/exited, otherwise the code of the first helper (by id) that is not. No helpers: exit 3.

### `read`

Prints the visible screen, or with `--lines N` the last N lines of history and screen, as plain
text (no escape codes) — text even when piped, because the text is the result. When history was
asked for but could not be included, stderr gets `[divider] history incomplete: …`.
`--json`: `{"session": 7, "name": "tests", "text": "…", "lines": 40, "incomplete": false}`.

### `list`

Unchanged columns; a helper's NAME is prefixed by `└ ` per level under its parent (parents first,
by id). Piped: a JSON array of `SessionInfo` (with `parent`/`outlive` when set).

## Errors and exit codes

Errors print `divider: MESSAGE` to stderr; when stdout is not a terminal, also
`{"error": {"code": "<name>", "message": "MESSAGE"}}` on stdout.

| exit | name | when |
|---|---|---|
| 0 | | success |
| 1 | `error` | connection, daemon, I/O, spawn failure, unexpected protocol errors |
| 2 | `usage` | bad arguments (clap) |
| 3 | `not_found` | no such session; `wait --children` with no helpers |
| 4 | `name_taken` | `run --name` with a name in use |
| 5 | `not_ready` | the program did not become ready for input within the limit |
| 6 | `draft` | the owner's unsent draft did not clear within the limit |
| 7 | `needs_target` | no SESSION given and none implied (`wait` without it, `--children` outside a session) |
| 9 | `blocked` | send refused (target blocked, no `--force`); wait ended on blocked |
| 10 | `agent_error` | wait ended on the agent's error state |
| 11 | `exited` | wait ended on exit; send/keys to a program that exited |
| 124 | `timeout` | `run` past `--timeout`; `wait` timeout |

`run` in the foreground otherwise exits with the program's own code.

## Environment inside sessions

`DIVIDER_SESSION` (the session's id: its address and the "runs under Divider" marker),
`DIVIDER_SOCKET` (daemon socket), `PATH` starting with the daemon's `bin` directory (`divider`,
`dv` when free). On first use inside a session with `~/.local/bin` on `PATH`, the CLI links
`~/.local/bin/divider` and `dv` to the daemon's binary (research R11); otherwise it prints once:
`divider: add ~/.local/bin to PATH to use divider outside sessions (or run ~/.divider/bin/…/divider)`.
