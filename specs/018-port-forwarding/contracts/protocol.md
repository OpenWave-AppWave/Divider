# Contract: Protocol additions (capability `ports`)

Extends spec 009 `contracts/protocol-v2.md`, `streams.md`, `handover.md`, `instances.md` and spec
003 `contracts/status-rpc.md` (subscription pattern). Types: data-model.md "Protocol".

## Capability

`ports` — methods `ports.list`, `ports.subscribe`, `ports.unsubscribe`, notifications
`ports.snapshot`, `ports.changed`, `ports.removed`, stream kind `port.connect`. Announced by every
018 daemon on Linux, macOS and Windows together with `streams`. A client uses any of it only when
both `ports` and `streams` were negotiated; otherwise `divider-client` fails with
`PORTS_UNSUPPORTED` (80, client-side) without sending. `PROTOCOL_VERSION` is not bumped (009
versioning rule).

## Methods

| Method | Params | Result |
|---|---|---|
| `ports.list` | `{all?: bool}` | `{ports: [PortInfo]}` — sorted by port; without `all`, only ports with a `session`. Runs a scan now when no poller runs. Scan failure with an empty table → error `PORT_SCAN_FAILED` (82, message = reason); hints still produce `announced` entries otherwise. |
| `ports.subscribe` | `{}` | `{}` — before the response the daemon queues `ports.snapshot` (every port); afterwards the connection receives changes. Starts the poller if it is the first subscriber. Calling it again re-sends a snapshot. |
| `ports.unsubscribe` | `{}` | `{}` — the poller stops with the last subscriber (a connection ending unsubscribes). |

## Notifications (daemon → subscribed connection)

| Notification | Params | When |
|---|---|---|
| `ports.snapshot` | `{ports: [PortInfo], error?: string}` | Answer to `ports.subscribe`, queued before its response. `error` while scans fail. |
| `ports.changed` | `{port: PortInfo}` | A port appeared or any field of its `PortInfo` changed (including `auto` turning true after 2 s). At most one per port per 250 ms; the latest is always delivered. |
| `ports.removed` | `{port: u16}` | No listener and no live announcement remain. |

Ordering: snapshot and changes are published under one lock (003 rule): a subscriber sees the
snapshot, then exactly the later changes. A reconnecting client subscribes again.

## Stream kind `port.connect` (client opens)

`StreamOpen { window: 1 MiB, kind: "port.connect", params: {port, address?} }`.

### Refusals (`StreamClose REFUSED`, before any credit)

| Condition | Message |
|---|---|
| params do not parse, `port` 0, `address` not an IP literal | `bad port request: <detail>` |
| `address` given, not loopback and not a bound address of a current listener of `port` | `address <a> is not a loopback address or a listener of port <p>` |
| 256 port streams already open on this connection | `too many forwarded connections` |
| `port`'s only listeners belong to the daemon itself (spec 010 key proxies) | `port <p> belongs to Divider itself` |
| every target failed within 3 s | `nothing accepts connections on port <p> (tried <a1>, <a2>…)` |

Targets (in order, de-duplicated): `address` if given; else each bound address of the port's
listeners (a wildcard `0.0.0.0`/`::` maps to `127.0.0.1`/`::1`), then `127.0.0.1`, then `::1`.

### Transfer

1. Connected → `StreamCredit { grant: 1 MiB }` (acceptance). The client sends nothing before it.
2. Each side copies socket bytes into StreamData (≤ 64 KiB, within credit) and StreamData into
   its socket, granting credit back as written (009 rules).
3. Socket read EOF → `StreamClose END`; peer END → `shutdown(Write)` on the socket. The stream is
   done when both directions ended; the socket is then closed.
4. Socket error or reset → `StreamClose ERROR "<io error>"`; peer CANCEL/ERROR → close the socket
   (reset).
5. The connection ending cancels every stream (009); sockets are closed.

## Relay and host links

- `ports.*` describe the daemon's own host. They are never forwarded to a relayed daemon (009
  instances) or across a host link (011): relayed sessions appear through attribution
  (detection.md), other hosts are reached by connecting to them.
- `port.connect` is always served locally (the listener is on this host).

## Handover (extends 009 handover.md "Guarantees")

| Item | Rule |
|---|---|
| Listener table, URL hints, announcements | In `Header.ports` (data-model); B's first snapshot equals A's last (same `auto`, `since_ms`, attribution). A B of an equal version without this feature (009 allows equal versions) ignores the unknown field and announces no `ports`; clients keep their forwards and report the host as unsupported. |
| Subscriptions | End with A's connections; clients re-subscribe on reconnect. |
| Poller | Ends with A; B starts it for its first subscriber. |
| `port.connect` streams and their target sockets | Cancelled at step 7.2; target sockets are close-on-exec and close at the exec. |
| URL scanner line buffers | Not moved. |
| `ports.list` in progress | Answered before the freeze, or `HANDOVER` (10) like other pending requests (client retries once). |

## Compatibility

- Protocol-1 connections and v2 connections without `ports`: nothing sent, no change.
- A 018 client against a daemon without `ports` (an older build on that host): Ports view
  "<host> runs an older Divider that cannot list or forward ports"; CLI exit 1 with the same text.
  Ports are host-wide, so an older instance shown through the relay changes nothing: the
  connected daemon detects its sessions' ports (detection.md).

## Error codes (added)

| Code | Name | Side | Meaning |
|---|---|---|---|
| 80 | `PORTS_UNSUPPORTED` | client | The daemon did not negotiate `ports` (or `streams`). |
| 81 | `LOCAL_PORT_UNAVAILABLE` | client | An explicitly requested local port cannot be bound (message: port and OS reason). |
| 82 | `PORT_SCAN_FAILED` | daemon | The host's listener table cannot be read (message: reason). |
| 83–89 | reserved | | |
