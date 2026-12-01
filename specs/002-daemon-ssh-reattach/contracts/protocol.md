# Contract: Divider wire protocol v1

Source of truth: `crates/divider-proto`. One byte stream per connection (ssh stdio ↔ proxy ↔ unix
socket). Before the binary protocol starts, the stream carries the bootstrap conversation
(bootstrap.md); it ends with the line `DIVIDER1 PROXY\n`.

## Frame

```
u32 len (big-endian, payload bytes only) | u8 kind | u32 channel (big-endian) | payload[len]
```

`len ≤ 1,048,576`; a larger length, an unknown kind or a payload too short for its kind is a
protocol error and closes the connection. Output and snapshot data are sent in chunks ≤ 64 KiB.

| kind | name | channel | payload | direction |
|---|---|---|---|---|
| 1 | Control | 0 | JSON-RPC 2.0 message (UTF-8 JSON) | both |
| 2 | Output | attachment | `u64 seq` + bytes (first byte is at position `seq`) | daemon → client |
| 3 | Input | attachment | bytes, delivered to the PTY unchanged | client → daemon |
| 4 | Ack | attachment | `u64 seq`: client consumed output up to `seq` | client → daemon |
| 5 | Ping | 0 | `u64 token` | client → daemon |
| 6 | Pong | 0 | `u64 token` (same as the ping) | daemon → client |
| 7 | Snapshot | attachment | `u64 seq` + `u8 last` + bytes | daemon → client |

Snapshot chunks of one snapshot share `seq`; concatenate until `last = 1`. The bytes are VT
sequences that fully reset the receiving terminal (they start with `ESC c ESC [3J`) and reproduce
screen, history (up to 10,000 lines), cursor, saved cursor, modes, colours, title, the alternate
screen with the primary screen beneath it, and unfinished parser input. Output following the
snapshot starts at `seq`.

## Ordering and priority

Each side drains its send queue by priority, FIFO within a priority:
`Control` (requests, responses, ping/pong) > `Input` (input, resize) > `Visible` output > `Background`
output. Channel-scoped notifications (`session.resized`, `session.exited`, `session.detached`) are
queued at the attachment's output priority so they stay ordered with its output. The
`session.attach` response is always queued before the attachment's first frame.

## Credit

The daemon keeps at most 512 KiB of unacknowledged output in flight per attachment. The client acks
the position it has consumed at least every 64 KiB and after each snapshot. The PTY is never
throttled by clients; an attachment that falls behind the 4 MiB ring receives a snapshot.

## Liveness

The client sends `Ping` every 5 s; a ping without `Pong` within 5 s is a miss; 5 consecutive misses
close the connection. `ssh` runs with `ServerAliveInterval=15`, `ServerAliveCountMax=3`. The proxy
exits on stdin EOF.

## Versioning

`hello.protocol` must equal the daemon's `PROTOCOL_VERSION` (1); otherwise the daemon answers error
code 1 (`PROTOCOL_MISMATCH`). Any change to frame layout, kinds or method semantics bumps the version
(constitution II). The client always brings its exact daemon binary, so a mismatch means a foreign
daemon. Reserved for later milestones: fd handover between daemon versions (ADR-003).

Superseded in part by protocol v2 (spec 009): `specs/009-protocol-v2-handover/contracts/protocol-v2.md`
(negotiation, streams, handover by exec in place instead of fd passing, ADR-020).
