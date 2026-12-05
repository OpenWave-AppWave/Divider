# Data Model: Protocol v2 and Session Handover

Wire types: `crates/divider-proto` (`frame.rs`, `rpc.rs`, `stream.rs`). Daemon types:
`crates/divider-core` (`handover.rs`, `relay.rs`, `streams.rs`, `session.rs`).

## Wire

### Frame (added variants)

| Variant | Fields | Rules |
|---|---|---|
| `StreamOpen` | `stream: u32, window: u32, header: Vec<u8>` (JSON `{kind, params}`) | window 256 KiB–1 MiB (checked by the acceptor) |
| `StreamData` | `stream: u32, data: Vec<u8>` | 1–65,536 bytes |
| `StreamCredit` | `stream: u32, grant: u32` | > 0 |
| `StreamClose` | `stream: u32, code: u8, message: Vec<u8>` | code 0–3, message ≤ 4 KiB UTF-8 |

### Priority

`Control = 0, Input = 1, Visible = 2, Background = 3, Bulk = 4`.

### HelloParams / HelloResult (added fields)

| Type | Field | Type | Default when absent |
|---|---|---|---|
| HelloParams | `capabilities` | `Vec<String>` | empty |
| HelloResult | `capabilities` | `Vec<String>` | empty |
| HelloResult | `lineage` | `String` | empty (v1 daemon) |

`PROTOCOL_VERSION = 2`, `MIN_PROTOCOL = 1`. Constants `capability::{STREAMS, HANDOVER, INSTANCES}`.

### SessionInfo (added field)

| Field | Type | Rule |
|---|---|---|
| `instance` | `Option<String>` | Absent for own sessions; other daemon's instance for relayed ones. |

### HandoverParams

| Field | Type | Rule |
|---|---|---|
| `exe` | string | Absolute path of the target build's binary. |
| `instance` | string | `<version>-<hex16>`; the binary's install directory name. |

### Stream constants (`divider_proto::stream`)

`MIN_WINDOW = 256 KiB`, `MAX_WINDOW = 1 MiB`, `DEFAULT_WINDOW = 1 MiB` (256 KiB until spec 015
T044), `MAX_DATA = 64 KiB`,
`MAX_CLOSE_MESSAGE = 4 KiB`, `DAEMON_IDS = 2^31`, close codes `END, CANCEL, ERROR, REFUSED`.
`SendCredit` (available bytes, `take(n)`, `grant(n)`), `RecvWindow` (window, unconsumed,
outstanding; `received(n) -> Result`, `consumed(n) -> Option<grant>`).

## Daemon

### Daemon (added state)

| Field | Type | Rule |
|---|---|---|
| `lineage` | String | New (16 hex) on a fresh start; from the handover state otherwise. |
| `inherited` | [(instance, listener fd, lock fd)] | Endpoints and locks of handed-over builds; served and held. |
| `stream_kinds` | map kind → opener | Empty in production (spec 009). |
| `relays` | map instance → Relay | Other daemons shown through this one. |
| `dying` | [Session] | Sessions being ended (killed at a handover). |
| `handing_over` | bool | One handover at a time; refuses a second. |

### Connection (added state)

| Field | Type | Rule |
|---|---|---|
| `protocol` | u32 | Negotiated version. |
| `caps` | set | Negotiated capabilities. |
| `channels` | channel → `Local(session, sub)` \| `Relayed(relay, relay channel)` | |
| `streams` | id → stream entry | Cancelled when the connection ends. |

### Stream entry

| Field | Type | Rule |
|---|---|---|
| `to_handler` | channel of `Data(bytes)`, `End`, `Abort(code, msg)` | |
| `credit` | `SendCredit` shared with the handler | Raised by the peer's StreamCredit. |
| `recv` | `RecvWindow` | Checks peer data against granted credit. |
| `ended_in`, `ended_out` | bool | Forgotten when both, or on abort. |

### Relay

| Field | Type | Rule |
|---|---|---|
| `instance` | string | The other daemon's instance. |
| `protocol`, `caps` | | Negotiated on the relay connection. |
| `ids` | foreign id ↔ local id | Local ids from the daemon's counter. |
| `sessions` | local id → SessionInfo (mapped) | Own sessions of the other daemon. |
| `routes` | relay channel → (local outbox, local channel, priority) | Attachments through the relay. |
| `pending` | request id → (local outbox, local request id) \| internal | Responses mapped back. |

## Handover state

An anonymous memory file:

```
"DIVIDER-HANDOVER\n" | u32 format (=1) | u32 header_len | header JSON
                     | per session, in header order: u64 ring_len | ring | u64 snap_len | snapshot
```

Header:

| Field | Type | Rule |
|---|---|---|
| `from` | string | A's instance. |
| `lineage` | string | |
| `next_session` | u64 | Next id to allocate. |
| `lost_sessions` | u32 | Reported by `hello` as before. |
| `umask` | u32? | The login umask given to programs. |
| `endpoints` | [{instance, listener_fd, lock_fd}] | A's own and every inherited one. |
| `sessions` | [SessionState] | |

SessionState:

| Field | Type | Rule |
|---|---|---|
| `info` | SessionInfo | `attached` reset to 0 on restore. |
| `ring_start` | u64 | Position of the first ring byte (ring end = `info.seq`). |
| `resized_at` | u64 | |
| `master_fd` | i32? | Absent once the session finished (exited and drained). |
| `pid` | u32? | Program pid (B's child). |
| `exit` | `Option<Option<u32>>` | Exit seen (and its code); `None` = still running. |
| `eof`, `finalized` | bool | |
| `scanner` | Scanner | Probe scanner state incl. held-back bytes. |
| `tracker` | Tracker | Status records, hook/screen states, tick, turn, seen, agents. |
| `agent` | {typed, in_paste, last_output_age_ms, awaiting_turn: (turn, age_ms)?, last_turn, reported, reports: [(from, text)]} | Queued sends/waits are not moved (answered `HANDOVER`). |
| `helper` | {parent, outlive, reports: bool}? | Report channel rebuilt from the parent's restored owner. |

Limits: the file holds what memory holds today (≤ 4 MiB ring + snapshot per session); nothing is
written to disk on Linux.

## State transitions (session owner)

`running` —Freeze→ `frozen` —Thaw→ `running`; `frozen` —Release→ `released` (parked until the
exec). Freeze completes only after the reader stopped and every chunk it read was processed.
