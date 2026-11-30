# Data Model: Agent-Native CLI (spec 004)

All state lives in the daemon (`divider-core`), per session, in the session's owner thread unless
noted. Nothing is persisted: helpers, pending sends, waits and reports end with the daemon, like the
sessions themselves (spec 002).

## Address

A session id (decimal) or its unique name, as in spec 002 (`session` param). Names are unique per
daemon and never numeric, so an address is never ambiguous. Inside a session, `DIVIDER_SESSION` is
the session's own id (FR-009).

## Helper relation (`SessionInfo`, daemon-wide)

| Field | Type | Rule |
|---|---|---|
| `parent` | `Option<u64>` | Set at creation from `session.create {parent}`; the parent must exist then. Never changes. |
| `outlive` | `bool` | Helper survives its parent's end (`--outlive-parent`). |

Ending: when a session's program exits or the session is killed, every session reachable through
`parent` links is killed and removed, except an `outlive` helper and everything below it.

## Draft (per session)

`typed: usize` — characters the owner typed since the last submit (R3). `> 0` = a draft exists.
Transitions: printable input `+1` per character; Backspace `-1` (saturating); Enter, Ctrl+C,
Ctrl+U, Esc, or the tracker's turn increasing → `0`. Only input from attached clients counts;
daemon-written input (sends, reports, keys, query answers) does not.

## Pending send (per session, FIFO)

| Field | Meaning |
|---|---|
| `request_id`, `out` | Where the answer goes (the requesting connection). |
| `bytes` | Encoded paste (decided when written, from the modes at that moment). |
| `text` | The text as given (≤ 64 KiB). |
| `force` | Write even while blocked. |
| `deadline` | Arrival + limit (default 60 s, ≤ 600 s). |
| `origin` | `Request` (a `session.send`) or `Report { from }` (no answer, no deadline). |

States: `queued` → (`writing`: paste written, Enter due in 100 ms) → `done` (answered
`{delivered: true}`); or `queued` → `failed` (`BLOCKED`, `EXITED`, `NOT_READY`, `DRAFT_PENDING`).
At most one send is `writing`. Ready to write = not exited, not blocked (unless `force`), no
draft, no output for 300 ms, and for an identified agent: bracketed paste on or state `idle`/`done`.

`awaiting_turn: Option<(turn, Instant)>` — set when a send to an identified agent is written;
cleared when the status `turn` exceeds `turn` or after 15 s.

## Pending wait (per session)

| Field | Meaning |
|---|---|
| `request_id`, `out` | Requesting connection. |
| `until` | `stop` \| `exit` \| `output`. |
| `pattern`, `plain` | For `output`: the text (1–1024 bytes) and a streaming plain-text window (escape sequences dropped, last `len - 1` bytes kept across chunks). |
| `deadline` | Arrival + `timeout_ms` (default 180 s, ≤ 24 h). |

Resolution order on every status change, output chunk, exit and tick: exit → `exited`;
`until: output` match → `output`; `until: stop` (blocked → `blocked`, error → `error`, has status
and not working and no `awaiting_turn` → `done`/`idle`); deadline → `timeout`. A killed session
answers its pending waits with `exited` (exit code as the signal left it) and its pending sends
with `EXITED`.

`WaitResult = {session, name, reason, state, turn, message?, exit_code?}`.

## Report

| Field | Meaning |
|---|---|
| `from` | Helper id; one pending report per helper at the parent (newer replaces older). |
| `text` | Framed text (contracts/report.md), built by the helper at the moment of the change. |

Helper side: `last_reported: AgentState` (effective state, `done` when seen); a report is built when
the effective state changes to `done`, `blocked` or `error`, and once when the program exits.
Parent side: delivered through the send queue when the parent runs an identified agent that is not
`working`/`blocked`, ready and without draft; dropped when the parent has no identified agent.

## Read snapshot

`ReadResult = {session, name, text, lines, incomplete}` — `text` is plain, `lines` the number of
lines in it, `incomplete` per research R6.

## Settings (`$XDG_CONFIG_HOME/divider/settings.toml`, owner-written, optional)

```toml
[status]
claude_hooks = true   # spec 003
[helpers]
reports = true        # spec 004: type helper reports into the parent agent
```

## Files written by the daemon (per instance, `~/.divider/run/<instance>/`)

`bin/divider`, `bin/dv` (symlinks, first on sessions' `PATH`), `claude-plugin/.claude-plugin/plugin.json`,
`claude-plugin/skills/divider/SKILL.md` (session-only Claude Code skill). By the CLI, only on
request or when `~/.local/bin` is on `PATH`: `~/.local/bin/{divider,dv}`,
`~/.divider/path-hint`, and with `divider skill install`: `~/.claude/skills/divider/SKILL.md`,
`~/.agents/skills/divider/SKILL.md`, or a section in `AGENTS.md`.
