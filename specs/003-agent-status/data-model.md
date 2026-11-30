# Data Model: Agent Status

All status state lives in the daemon's memory and is rebuilt from scratch when the daemon starts
(sessions do not survive a daemon restart, spec 002). Wire types: `crates/divider-proto/src/rpc.rs`;
daemon types: `crates/divider-core/src/status/`.

## Status record (program source)

One per OSC 7501 id, per session.

| Field | Type | Rules |
|---|---|---|
| `id` | string | `""` = root; segments `[A-Za-z0-9_.+-]{1,32}` joined by `/`, ≤ 8 levels, ≤ 128 bytes. Invalid → report ignored. |
| `state` | `idle` \| `working` \| `done` \| `blocked` \| `error` | Required; `clear` is an action, not a state; unknown → report ignored. |
| `kind` | `permission` \| `question` \| `auth`? | Only with `blocked`; unknown → absent. |
| `message` | string? | `msg`: base64 ≤ 2732 encoded / 2048 decoded bytes, UTF-8, no control characters, else report discarded. |
| `title` | string? | base64 ≤ 256 / 192 bytes, same rules. |
| `progress` | 0–100? | Only with `working`/`blocked`; anything else → absent. |
| `app` | string? | `[A-Za-z0-9_.+-]{1,32}`, else absent; missing → inherited from nearest ancestor when read. |
| `updated` | logical tick + epoch ms | For LRU eviction and freshness. |

Store: ≤ 256 records; inserting a new id at the cap evicts the least recently updated record. A
sequence > 4096 bytes (OSC through ST) or any limit violation discards the whole report.

Lifetime events:

| Event | Effect |
|---|---|
| report `state=X` | replace record `id` completely |
| report `state=clear` | remove record `id` and every record under it (`id` absent: all) |
| program exits / OSC 133 `A` / foreground agent process ends | remove `working` and `blocked` records |
| RIS (`ESC c`) | remove all records; forget that the agent reports (re-enables screen inference) |

## Hook state (hook source)

At most one per session: `{state, kind?, message?, agent, updated}` from the last `status.report`.
`clear` removes it. Exit / prompt / agent end drop `working` and `blocked`; RIS removes it.

## Inferred state (screen source)

At most one per session: `{state, kind?, rule agent, updated}` where `updated` changes only when
the inferred state or kind changes. Exists only while the identified agent has a rule set and has
sent no OSC 7501 report since it started.

## Session status (summary; wire `SessionStatus`, part of `SessionInfo.status`)

| Field | Type | Rules |
|---|---|---|
| `state` | `unknown` \| `idle` \| `working` \| `blocked` \| `done` \| `error` | From the freshest source (ties: program > hook > screen). Program roll-up: blocked > error > working > done > idle. `done` shown as `idle` when `seen`. `unknown`: no source has anything. |
| `kind` | `permission` \| `question` \| `auth`? | With `blocked`. |
| `message` | string? | Of the chosen record (most recent among the top state). |
| `progress` | u8? | Of the chosen record. |
| `source` | `program` \| `hook` \| `screen`? | `screen` = inferred. Absent with `unknown`. |
| `agent` | string? | R7: reported `app` > hook agent > known foreground process > known command. |
| `turn` | u64 | +1 each time the underlying state enters `working` from unknown/idle/done/error. Never decreases while the session exists. |
| `seen` | bool | The underlying state is `done` and a focused attachment existed after it was reported. |
| `changed_ms` | u64 | Epoch ms of the last change of any field above except `changed_ms`. |

State transitions of the underlying (unseen) summary follow the sources; `seen` resets to `false`
whenever the underlying state changes.

## Attachment (extends spec 002)

| Field | Type | Rules |
|---|---|---|
| `focused` | bool | Default `false`; `session.focus`. A focused attachment marks a `done` summary seen. The client re-sends it after a reattach. |

## Session spawn options (extends spec 002 `session.create`)

| Field | Type | Rules |
|---|---|---|
| `hooks` | bool | Default `true`; `false` or global `[status] claude_hooks = false` → no wrapper, no bash function, no argv injection. |

Environment of every session: `TERM`, `COLORTERM`, `TERM_PROGRAM`, `TERM_PROGRAM_VERSION`,
`DIVIDER_SESSION`, `DIVIDER_SOCKET`; with hooks also `PATH` (wrapper directory first) and
`BASH_FUNC_claude%%`.

## Screen rule set

| Field | Type | Rules |
|---|---|---|
| `agent` | string | Rule set id; an override file with the same id replaces the shipped one. |
| `processes` | [string] | Foreground/command names that select this rule set (default `[agent]`). |
| `rule[]` | ordered | First match wins; none → `idle`. |
| `rule.state` | `idle` \| `working` \| `blocked` \| `done` \| `error` | |
| `rule.kind` | kind? | With `blocked`. |
| `rule.lines` | u16 | Bottom non-empty screen rows searched; 0 (default) = whole visible screen. |
| `rule.contains` | [string] | All must appear (case-insensitive). |
| `rule.any` | [matcher] | One must match; a matcher has `contains` and `any` itself. |
| `rule.title` | [string] | All must appear in the window title. |

Sources: shipped (`status/rules/*.toml`, compiled in) and the override directory; an invalid
override file is logged and ignored (the shipped set stays).

## Status subscription

Per connection: subscribed or not. Subscribing (again) queues `status.snapshot` with every
session's status, then the connection receives `status.changed` for every published change and
`status.removed` when a session is removed, in order, until `status.unsubscribe` or disconnect.
Publishing is coalesced per session (≥ 50 ms apart; the latest state is always sent).
