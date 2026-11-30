# Contract: CLI additions

## `divider list <host>`

Adds a `STATUS` column after `STATE`: `<state>[:<kind>]` plus ` (inferred)` for `source: screen`,
and the agent name in an `AGENT` column (`-` when unknown). Status words use the Pryzmat bands
(working blue, blocked amber, done green, error red; idle and unknown plain), plain when not a
terminal or `NO_COLOR`.

## `divider status <host> [session] [--follow] [--json]`

- No session: one line per session (id, name, status, agent, turn, message).
- With session: the summary and every record (`status.get`).
- `--follow`: subscribes; prints the snapshot, then one line per change until interrupted or the
  connection closes for good.
- Output is JSON (one object per line for `--follow`) when stdout is not a terminal or with
  `--json`; human-readable otherwise.
- Exit 1 with the error on failure (unknown session: `no session "x"`).

## `divider new <host> --no-hooks …`

Starts the session with Claude Code hook injection disabled (`session.create` `hooks: false`).

## `divider attach`

Marks its attachment focused (`session.focus`), so `done` becomes seen while attached.

## `divider hook claude` (hidden, host side)

See claude-hooks.md.
