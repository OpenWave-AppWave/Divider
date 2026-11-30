# Contract: JSON-RPC methods (protocol v1)

JSON-RPC 2.0 over `Control` frames. Requests carry a numeric `id`. Results are JSON objects or
arrays (never `null`). Types: `crates/divider-proto/src/rpc.rs`.

## Errors

| code | meaning |
|---|---|
| -32700 / -32600 / -32601 / -32602 / -32603 | parse error / invalid request / unknown method / invalid params / internal |
| 1 | `PROTOCOL_MISMATCH` |
| 2 | `NO_SUCH_SESSION` |
| 3 | `NAME_TAKEN` |
| 4 | `SPAWN_FAILED` |
| 5 | `CHANNEL_IN_USE` |

Any method before a successful `hello` fails with -32600.

## Methods (client → daemon)

| method | params | result |
|---|---|---|
| `hello` | `{protocol: u32, client_version: string}` | `{protocol, daemon_version, instance, pid, lost_sessions, other_daemons: [string]}` |
| `session.list` | `{}` | `[SessionInfo]` ordered by id |
| `session.create` | `{name?: string, command?: [string], cwd?: string, cols: u16, rows: u16}` | `SessionInfo` |
| `session.rename` | `{session: string, name: string}` | `SessionInfo` |
| `session.kill` | `{session: string}` | `{}` — terminates (SIGHUP, SIGKILL after 2 s) and removes; every attachment gets `session.exited` (if it was running) then `session.detached` |
| `session.attach` | `{session, channel: u32, cols, rows, last_seq?: u64, visible?: bool = true}` | `{session: SessionInfo, resume: "replay" \| "snapshot"}` |
| `session.detach` | `{channel: u32}` (this attachment) or `{session: string}` (every client) | `{}` |
| `session.resize` | `{channel: u32, cols: u16, rows: u16}` | `{}` |

`session` is an id (decimal string) or a name. `SessionInfo` =
`{id, name, command, cwd, cols, rows, state: "running"|"exited", exit_code?, created_ms,
last_activity_ms, attached, seq, status}` — `status` and the status methods are added by spec 003
(`specs/003-agent-status/contracts/status-rpc.md`); since spec 003, `seq` counts the session's
output stream with OSC 7501 probes removed (`specs/003-agent-status/contracts/pty-stream.md`).

Attach makes the caller the most recently active client: the session takes its size. Typing
(`Input` frames) or `session.resize` does the same. Sizes are 1–1000. Input made only of terminal
replies (cursor position, device attributes, colour reports, …) is not activity; with several
clients attached, only the most recently active client's replies reach the program.
`session.create` limits: command ≤ 16 KiB in total, cwd ≤ 4 KiB, name ≤ 64 bytes (`-32602`
otherwise). A response that does not fit one frame becomes a `-32603` error.
Session ids restart at 1 with each daemon: a client that reconnects to a different daemon
(`hello.pid`/`instance` changed) must not re-attach by id.

## Notifications (daemon → client)

| method | params | when |
|---|---|---|
| `session.resized` | `{channel, cols, rows}` | Another client made the session take its size. |
| `session.exited` | `{channel, exit_code?}` | The program exited (also sent on attach to an exited session). The attachment stays open; the final screen remains attachable. |
| `session.detached` | `{channel}` | Someone ran `session.detach {session}`; the channel is closed. |
