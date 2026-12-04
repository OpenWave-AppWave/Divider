# Contract: Divider wire protocol v2

Extends `specs/002-daemon-ssh-reattach/contracts/protocol.md` (v1). Source of truth:
`crates/divider-proto`. Everything v1 defines is unchanged unless stated here.

## Frame kinds

`u32 len | u8 kind | u32 channel | payload` as in v1, `len ≤ 1,048,576`.

| kind | name | channel | payload | direction | since |
|---|---|---|---|---|---|
| 1–7 | (v1 kinds) | | | | 1 |
| 8 | StreamOpen | stream id | `u32 window` + JSON `{"kind": string, "params": any}` | both | 2 |
| 9 | StreamData | stream id | 1–65,536 bytes | both | 2 |
| 10 | StreamCredit | stream id | `u32 grant` (> 0) | both | 2 |
| 11 | StreamClose | stream id | `u8 code` + UTF-8 message (≤ 4,096 bytes) | both | 2 |

Decoding: a payload too short for its kind, or an unknown kind, is a protocol error that closes
the connection (v1 rule). Stream-level violations close only the stream (streams.md).

## Send priorities

Each side drains its queue by priority, FIFO within one:

`Control` (requests, responses, ping/pong, StreamOpen, StreamCredit, StreamClose with CANCEL/
ERROR/REFUSED) > `Input` > `Visible` output > `Background` output > `Bulk` (StreamData,
StreamClose END).

## Version and capability negotiation

`PROTOCOL_VERSION = 2`, `MIN_PROTOCOL = 1`.

`hello` params:

| Field | Type | Rule |
|---|---|---|
| `protocol` | u32 | The highest version the client speaks. |
| `client_version` | string | As v1. |
| `capabilities` | [string] | Optional (absent = none). Capabilities the client understands. |

Daemon: `protocol < MIN_PROTOCOL` → error `PROTOCOL_MISMATCH` (1). Otherwise the connection uses
`min(protocol, PROTOCOL_VERSION)`.

`hello` result adds (absent from v1 daemons; decoders default them):

| Field | Type | Rule |
|---|---|---|
| `protocol` | u32 | The negotiated version. |
| `capabilities` | [string] | Everything this daemon supports (empty on a protocol-1 connection). |
| `lineage` | string | 16 hex digits; equal across handovers of one session set, new on a fresh daemon. |

Both sides use only `client.capabilities ∩ daemon.capabilities`. Unknown names are ignored.

Capabilities defined by spec 009:

| Name | Means |
|---|---|
| `streams` | Frame kinds 8–11 (streams.md). |
| `handover` | `daemon.handover` (handover.md) and `lineage`. |
| `instances` | `SessionInfo.instance` may be set: sessions of another running daemon shown through this one (instances.md). |

A client meeting `PROTOCOL_MISMATCH` from a protocol-1 daemon repeats `hello` with
`protocol: 1` and no capabilities on the same connection (a v1 daemon keeps the connection open
after a failed hello).

## Protocol-1 connections on a v2 daemon (compatibility rule)

A daemon serving a connection that negotiated protocol 1 never sends it frame kinds ≥ 8 and no
notification or error code protocol 1 does not define, except the error code `HANDOVER` (10) as
the answer to a pending `session.send`/`session.wait` (a v1 client reports it as an error).
Result objects may carry additional fields (`SessionInfo.instance`, `HelloResult.capabilities`,
`lineage`); protocol-1 decoders ignore unknown fields. Every v1 method keeps its semantics.

A v2 client never sends kinds ≥ 8 to a connection that negotiated protocol 1.

## New methods and fields

| Method | Capability | Params → Result |
|---|---|---|
| `daemon.handover` | `handover` | `{exe: string, instance: string}` → `{}` (handover.md) |

| Type | Field | Rule |
|---|---|---|
| `SessionInfo` | `instance` | string, absent for the daemon's own sessions; the other build's instance for a relayed one. |

## Error codes (added)

| Code | Name | Meaning |
|---|---|---|
| 10 | `HANDOVER` | The daemon is handing over to a new build; retry after reconnecting. |
| 11 | `HANDOVER_REFUSED` | `daemon.handover` refused (message says why). |
| 12 | `STREAMS_UNSUPPORTED` | (client-side error) the daemon did not negotiate `streams`. |

## Versioning rule (constitution II)

Adding a frame kind, method or notification requires a capability name; a client never uses it
unless negotiated. A change that cannot be expressed as a capability bumps `PROTOCOL_VERSION`;
the daemon keeps serving `MIN_PROTOCOL..=PROTOCOL_VERSION`.
