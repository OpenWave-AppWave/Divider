# Contract: status JSON-RPC additions (protocol v1, additive)

Extends `specs/002-daemon-ssh-reattach/contracts/rpc-methods.md`. Types:
`crates/divider-proto/src/rpc.rs`. Protocol version stays 1 (research R10).

## Types

`SessionStatus` =
`{state: "unknown"|"idle"|"working"|"blocked"|"done"|"error", kind?: "permission"|"question"|"auth",
message?: string, progress?: 0-100, source?: "program"|"hook"|"screen", agent?: string, turn: u64,
seen: bool, changed_ms: u64}` — semantics in data-model.md. `source: "screen"` means inferred.

`StatusRecord` = `{id: string, state, kind?, message?, progress?, app?, title?, source, updated_ms}`
(`app` already inherited from ancestors).

`SessionInfo` (spec 002) gains `status: SessionStatus` (absent from an older daemon → default
`{state: "unknown", turn: 0, seen: false, changed_ms: 0}`).

## Methods (client → daemon)

| method | params | result |
|---|---|---|
| `status.subscribe` | `{}` | `{}` — before the response the daemon queues `status.snapshot`; afterwards the connection receives every change. Calling it again re-sends a snapshot. |
| `status.unsubscribe` | `{}` | `{}` |
| `status.get` | `{session}` | `{session: u64, status: SessionStatus, records: [StatusRecord]}` — records: the program records (id order), then the hook state and the inferred state as records with `id: ""` and their source. |
| `status.report` | `{session, state: "idle"\|"working"\|"blocked"\|"done"\|"error"\|"clear", kind?, message?, agent?}` | `{}` — a hook event (source `hook`). `message` ≤ 2048 bytes, control characters removed; `agent` `[A-Za-z0-9_.+-]{1,32}`; else `-32602`. |
| `session.focus` | `{channel: u32, focused: bool}` | `{}` — this attachment is (not) what the owner is looking at (focused pane of a visible window, or a CLI attach). Unknown channel: ignored. |

`session.create` accepts one more optional param: `hooks: bool` (default `true`; `false` disables
Claude Code hook injection for this session, contracts/claude-hooks.md).

`session` is an id (decimal string) or a name, as in spec 002; unknown → error 2 `NO_SUCH_SESSION`.

## Notifications (daemon → client)

| method | params | when |
|---|---|---|
| `status.snapshot` | `{sessions: [{session: u64, status: SessionStatus}]}` | Answer to `status.subscribe`, ordered by id, queued before its response. |
| `status.changed` | `{session: u64, status: SessionStatus}` | A subscribed connection, whenever a session's status changes (also once for a new session). At most one per session per 50 ms; the latest status is always delivered. |
| `status.removed` | `{session: u64}` | The session was removed (`session.kill`). |

All three are sent at `Control` priority, so they stay in order with each other and with the
`status.subscribe` response.

## Ordering guarantee

The daemon holds one lock while it builds the snapshot and registers the subscriber, and every
session publishes under the same lock, so a subscriber sees the snapshot, then exactly the changes
after it, in publication order. A reconnecting client subscribes again and starts from a new
snapshot (`divider-client` does this automatically).
