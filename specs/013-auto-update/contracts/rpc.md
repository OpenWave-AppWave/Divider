# Contract: capability `retire` (older daemons stop when empty)

Implements FR-029. Extends spec 009 `contracts/protocol-v2.md` (capability rule) and
`contracts/instances.md` (relay). The only protocol change in spec 013.

## Wire

| Item | Value |
|---|---|
| Capability | `retire` — in the daemon's `hello` result; in `hello` params only of relay connections (daemon → daemon). Clients (desktop, TUI, CLI, proxies) never announce it. |
| Method | `daemon.retire`, params `{}` |
| Result | `{"retired": true}` or `{"retired": false, "reason": "<text>"}` |
| Errors | none added; `-32601` from a daemon without the capability is never seen (callers check the negotiated capability first) |

Protocol-1 connections and connections without the negotiated capability never see the method.
`PROTOCOL_VERSION` stays 2.

## Caller (relaying daemon, `relay.rs`)

The relay of spec 009 instances.md sends `hello {protocol: 2, capabilities: ["instances",
"retire"]}`. For each relayed instance with `retire` negotiated **and** whose version is strictly
older than this daemon's `VERSION` (data-model.md "Version"; instance version = part before the last
`-`):

1. Track `empty_since`: set when the relayed daemon's own session list becomes empty (the relay's
   2 s refresh / status events), cleared when it becomes non-empty.
2. When `now − empty_since ≥ 60 s`: call `daemon.retire`. On `retired: false` or an error, retry
   every 60 s while still empty. On `retired: true`, the relay connection ends shortly after (spec
   009 "Ending": sessions it showed — none — are removed; discovery stops finding it because its
   `daemon.pid` is gone).

A daemon never calls `daemon.retire` on an instance of an equal or newer version.

## Callee (relayed daemon, `server.rs`)

Under the daemon state lock:

| Check | Refusal reason |
|---|---|
| The calling connection negotiated `retire` | (method rejected `-32601` as unknown otherwise) |
| The caller's `hello.client_version` is strictly newer than own `VERSION` | `caller is not newer` |
| Zero sessions (running, exited or being ended) | `N sessions` |
| Every open connection negotiated `retire` | `a client is connected` |
| No handover in progress | `handover in progress` |

All pass → set `retiring` (the accept loop closes new connections immediately), answer
`{"retired": true}`, flush outgoing frames (1 s limit), remove `run/<instance>/daemon.pid`, stop
serving every endpoint (own and inherited, spec 009), release locks, log
`retired: asked by <caller version>`, exit 0.

## Races

- A client connecting during the exit window sees its connection closed; its proxy (spec 002/009)
  starts that build's daemon again. Harmless; rare.
- Two relaying daemons (normal and elevated never relay each other, spec 009) — two newer normal
  daemons may both call; the first succeeds, the second's connection ends.
- A session created on the old daemon after the caller's last list: the callee's own check under
  the lock refuses.

## Compatibility

| Peer | Behaviour |
|---|---|
| Pre-013 daemon relayed by a 013 daemon | `retire` not negotiated → never called; it keeps running (spec 009 behaviour) |
| 013 daemon relayed by a pre-013 daemon | the relay does not announce `retire` → nothing happens |
| Protocol-1 daemons | no capabilities → nothing happens |

## Tests

Two in-process daemons (009 test harness): old instance `0.1.0-…`, new `0.2.0-…` relaying it.
Old has one session → no call; the session ends → after 60 s (test clock: configurable delay,
1 s in tests) `daemon.retire` → old exits, pid file gone, new no longer lists it. Refusals: a plain
client connected to old; old with an exited session; caller of the same version (`0.1.0` relaying
`0.1.0-…` other sha) never calls; a direct `daemon.retire` from a connection without the capability
→ `-32601`.
