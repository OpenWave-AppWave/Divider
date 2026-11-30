# Contract: JSON-RPC additions (protocol v1, additive)

Extends `specs/002-daemon-ssh-reattach/contracts/rpc-methods.md` and
`specs/003-agent-status/contracts/status-rpc.md`. Types: `crates/divider-proto/src/rpc.rs`.
Protocol version stays 1 (research R13). `session` is an id or a name; unknown → error 2.

## `session.create` options (same params object)

| param | type | default | meaning |
|---|---|---|---|
| `parent` | u64 | none | Record the new session as a helper of this session (must exist, else `-32602`). |
| `outlive` | bool | false | The helper survives its parent's end. |
| `report` | bool | true | Report state changes into the parent (also off when `[helpers] reports = false`). |

`SessionInfo` gains `parent?: u64` and `outlive?: bool` (omitted when unset/false; absent from an
older daemon).

## Methods (client → daemon), answered by the session's owner

| method | params | result |
|---|---|---|
| `session.send` | `{session, text: string (≤ 64 KiB), force?: bool, timeout_ms?: u64 (default 60000, ≤ 600000)}` | `{session: u64, delivered: true, bracketed: bool}` once paste and Enter are written; errors below. |
| `session.keys` | `{session, keys: [string] (1–64)}` | `{session: u64, keys: [string]}` once written; unknown key name → `-32602` naming it. `"interrupt"` = Esc for an identified agent, Ctrl+C otherwise. |
| `session.read` | `{session, lines?: u32 (≤ 20000)}` | `{session: u64, name, text, lines: u32, incomplete: bool}` |
| `session.wait` | `{session, until?: "stop"\|"exit"\|"output" (default "stop"), output?: string (1–1024 bytes, required for "output"), timeout_ms?: u64 (default 180000, 1–86400000)}` | `{session: u64, name, reason: "done"\|"idle"\|"output"\|"blocked"\|"error"\|"exited"\|"timeout", state, turn: u64, message?, exit_code?: u32}` |

Semantics: research R2 (send), R4 (keys), R5 (wait), R6 (read). A session killed while a request
is pending answers sends with `EXITED` and waits with `reason: "exited"` (`exit_code` is what the
signal left, often absent or 1).

## Error codes (added to `code`)

| code | name | meaning |
|---|---|---|
| 6 | `BLOCKED` | `session.send` without `force` while the target is blocked (message names the kind). |
| 7 | `EXITED` | `session.send`/`session.keys` to a session whose program has exited. |
| 8 | `NOT_READY` | the program did not become ready for input within `timeout_ms`. |
| 9 | `DRAFT_PENDING` | the owner's unsent draft did not clear within `timeout_ms`. |

## Compatibility

New methods on an older daemon → `-32601 METHOD_NOT_FOUND`; the CLI then says the host's daemon is
older than the client. Older clients ignore the new `SessionInfo` fields.
