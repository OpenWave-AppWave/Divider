# Data Model: Port Forwarding

Wire types: `crates/divider-proto/src/ports.rs` (capability, method names and codes in `rpc.rs`). Daemon types:
`crates/divider-core/src/ports/` (`mod.rs`, `scan/{linux,macos,windows}.rs`, `attribution.rs`,
`url.rs`, `connect.rs`). Client types: `crates/divider-client/src/ports/` (`mod.rs`,
`forward.rs`, `local.rs`).

## Protocol

### Constants

| Name | Value |
|---|---|
| `capability::PORTS` | `"ports"` (requires `streams`) |
| methods | `ports.list`, `ports.subscribe`, `ports.unsubscribe` |
| notifications | `ports.snapshot`, `ports.changed`, `ports.removed` |
| stream kind | `port.connect` |
| `PORT_WINDOW` | 1,048,576 (= 009 `stream::DEFAULT_WINDOW`, raised to 1 MiB by the 015 transfer work) |
| `MAX_PORT_STREAMS` | 256 per connection |
| error codes | `PORTS_UNSUPPORTED = 80` (client-side), `LOCAL_PORT_UNAVAILABLE = 81` (client-side), `PORT_SCAN_FAILED = 82`; 83–89 reserved |

### PortInfo

| Field | Type | Rule |
|---|---|---|
| `port` | u16 | 1–65535; the entry's key on a host. |
| `addresses` | [string] | Bound addresses, sorted, de-duplicated (`127.0.0.1`, `::1`, `0.0.0.0`, `::`, `172.17.0.1`…); empty while `announced`. |
| `state` | `"listening"` \| `"announced"` | `announced`: a URL hint without a listener (≤ 60 s). |
| `session` | u64? | Local session id (own, or a relayed session's local id). |
| `attribution` | `"process"` \| `"url"` \| `"none"` | How `session` was found; `none` ⇔ no session. |
| `pid` | u32? | Owning process when known. |
| `process` | string? | Short process name (`comm`, image stem; ≤ 64 bytes). |
| `url` | string? | Normalised printed URL (`http://localhost:5173/app/`), newest hint of `session` for this port, else newest of any session. |
| `auto` | bool | Eligible for automatic forwarding (detection.md). |
| `reason` | string? | When `!auto`: `foreign` \| `outside` \| `ephemeral` \| `new`. |
| `since_ms` | u64 | Unix ms: first seen listening, or the hint time while announced. |

All optional fields use `skip_serializing_if = "Option::is_none"`; decoders default unknown
additions (009 rule).

### Params and results

| Type | Fields |
|---|---|
| `PortsListParams` | `all: bool` (serde default false) |
| `PortsListResult` | `ports: [PortInfo]` (sorted by port) |
| `PortsSnapshot` | `ports: [PortInfo]` (every port, sorted), `error: string?` (scan failing; table may be empty) |
| `PortsChanged` | `port: PortInfo` |
| `PortsRemoved` | `port: u16` |
| `PortConnectParams` | `port: u16`, `address: string?` (IP literal) |

## Daemon

### Ports (one per daemon, `ports::Ports`)

| Field | Type | Rule |
|---|---|---|
| `table` | map port → `Entry` | Current entries. |
| `inodes` | map (inode) → port | Linux/macOS identity of known sockets (Windows: (pid, address, port)). |
| `hints` | map session → [UrlHint] (≤ 16) | Dropped with the session. |
| `subscribers` | [Outbox] | Connections that called `ports.subscribe`. |
| `poller` | task handle? | Running iff `subscribers` is non-empty. |
| `interval` | Duration | 1 s (2 s macOS), doubled up to 5 s after a scan > 50 ms. |
| `ephemeral` | (u16, u16) | Read once at start (research R6). |
| `last_error` | string? | Last scan failure (reported in snapshots). |

Changes are published under the same lock that builds snapshots (status-rpc rule of spec 003):
a subscriber sees its snapshot, then exactly the later changes.

### Entry

| Field | Type | Rule |
|---|---|---|
| `listeners` | [Listener] | Sockets on this port (any address). |
| `announced_at` | u64? | Set while only a hint exists; removed 60 s after. |
| derived | `PortInfo` | Recomputed on change; `changed` sent only when it differs. |

### Listener

| Field | Type | Rule |
|---|---|---|
| `address` | IpAddr | Bound address. |
| `uid` | u32? | Socket owner (Linux/macOS). |
| `inode` | u64? | Linux socket inode / macOS fd identity. |
| `pid` | u32? | From attribution; `None` = not found or not permitted. |
| `process` | string? | |
| `owner` | `Session(u64)` \| `Outside` \| `Foreign` | Attribution result, computed once per new socket. |
| `first_seen_ms` | u64 | |

Session preference when several listeners share a port: the first listener with
`Session(_)`, by `first_seen_ms`; else a URL hint's session (`attribution: url`).

### UrlHint

| Field | Type | Rule |
|---|---|---|
| `port` | u16 | |
| `url` | string | Normalised, ≤ 512 bytes. |
| `at_ms` | u64 | |

### UrlScanner (per session, beside `status::Scanner`)

| Field | Type | Rule |
|---|---|---|
| `state` | Ground \| Esc \| Csi \| Osc \| OscEsc \| Str | Escape-sequence skipper (OSC/DCS/APC/PM strings end at BEL or ST). |
| `line` | Vec<u8> (≤ 2,048) | Printable bytes of the current line. |

Not handed over (research R9).

### Handover state (extends 009 data-model "Handover state")

`Header` gains `ports: Option<PortsHandover>` (`#[serde(default)]`; format stays 1):

| Field | Type | Rule |
|---|---|---|
| `listeners` | [{port, listener: Listener}] | `owner` session ids are the same (ids survive handover). |
| `hints` | [{session, hint: UrlHint}] | |
| `announced` | [{port, announced_at}] | |

`daemon --check-handover` decodes it. B starts no poller until a subscriber arrives; its first
scan treats sockets present in `listeners` (same inode/identity) as known.

## Client

### Forwarder (`divider-client::ports::Forwarder`, one per host)

| Field | Type | Rule |
|---|---|---|
| `client` | Client | The host's long-lived client (reconnects inside). |
| `host_kind` | `Remote` \| `Local` \| `Wsl` | From the host address (spec 006). |
| `auto_on` | bool | Desktop setting / CLI `--auto`. |
| `forwards` | map host port → Forward | |
| `stopped` | set (port, pid?, session?) | Owner's stops; cleared when the key's listener disappears. |
| `known` | map port → PortInfo | Last reconciled list. |
| `first_snapshot` | bool | True until the first snapshot was reconciled (silent). |
| `paused` | bool | Cap reached (≥ 20 automatic forwards); one notification per transition. |
| `events` | broadcast sender of `ForwardEvent` | |

### Forward

| Field | Type | Rule |
|---|---|---|
| `remote` | u16 | Host port. |
| `local` | u16? | Local port; `None` for `Local`/`direct` (opened at `remote`). |
| `origin` | `Auto` \| `Manual` | |
| `direct` | bool | WSL port already reachable locally (research R13). |
| `listeners` | (tokio TcpListener v4, Option v6) | Loopback only. |
| `connections` | u32 | Open TCP connections (shown in tooltips/tests). |
| `waiting` | u32 | Accepted while disconnected (≤ 64). |
| `notified` | bool | A notification was emitted (or deliberately skipped) for this forward; set at most once. |

`Forward::url(&PortInfo) -> String`: `http(s)://localhost:<local or remote><path from url>`.

### ForwardEvent

`Started {forward, port: PortInfo, notify: bool}` · `Stopped {remote, why: Gone | Owner |
Error(String)}` · `Paused {count}` · `Resumed` · `Unsupported` · `ScanError(String)` ·
`ListChanged` (the UI re-reads `known`).

### State transitions (one port on one client)

`absent` —eligible & auto_on & !stopped & !paused→ `forwarded(Auto)` —removed→ `absent`;
`forwarded(Auto)` —owner Stop→ `stopped` (listed) —listener gone→ `absent`;
`listed` —owner Forward→ `forwarded(Manual)` —owner Stop→ `listed`/`absent`;
`forwarded(*)` —connection lost→ `forwarded(*)` (waiting) —reconnected→ `forwarded(*)`.

## Desktop

| Item | Where | Rule |
|---|---|---|
| `ports_auto_forward` | `desktop.json` (`Settings`) | bool, serde default true. |
| Manual forwards | host layout store, key `desktop-ports` | `{"forwards": [{"port": 3000, "local": 9000?}]}`; written on every manual change; read when the host connects. |
| Ports view state | `ui/ports_view.rs` | filter text, "Other listeners" expanded per host (not persisted). |
