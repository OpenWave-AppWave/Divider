# Contract: Sessions of other running daemons (capability `instances`)

Covers Windows (no handover) and Unix daemons that cannot hand over (pre-009 builds, a refused
or failed handover, a newer build than the client).

## Discovery

At start and every 5 s the daemon lists other running instances (`other_daemons`) of the same
elevation level (Windows: `-admin` run directories only for an elevated daemon, others only for
a normal one) and, for each not yet connected, connects to its endpoint (Unix socket
`run/<instance>/d.sock`; Windows pipe `\\.\pipe\divider-<SID>-<instance>[-admin]` with the server
identity check of spec 007) and sends `hello {protocol: 2, capabilities: ["instances"]}`
(protocol-1 fallback as in protocol-v2.md). It then calls `status.subscribe` and `session.list`.

## What is shown

The other daemon's **own** sessions only (those without `instance`; sessions it relays itself
are skipped, so chains and mutual relays never duplicate). Each gets a local id from this
daemon's id counter for as long as it exists; `parent` is mapped the same way; `instance` is set
to the other daemon's instance. The list is refreshed on every status event of that daemon
(debounced 100 ms) and every 2 s.

## Forwarding

| Request (session given by local id or name) | Forwarded as |
|---|---|
| `session.rename`, `session.kill`, `status.get`, `status.report`, `session.send`, `session.keys`, `session.read`, `session.wait`, `session.detach {session}` | Same method, `session` = the other daemon's id; the response's session ids are mapped back |
| `session.attach` | Same, with a channel picked on the relay connection; the local channel is routed to it |
| frames `Input`, `Ack`; `session.resize`, `session.focus`, `session.detach {channel}` on a routed channel | Same, on the relay channel |
| Output, Snapshot frames, `session.resized/exited/detached` from the other daemon | Re-channelled to the local attachment, at its priority |
| `status.snapshot/changed/removed` from the other daemon | Published to this daemon's status subscribers with mapped ids |

`session.create` always creates locally. A `parent` naming a relayed session is refused
(`INVALID_PARAMS`): helpers start in their parent's daemon (the CLI inside that session talks to
it directly).

Credit is end to end: acks travel to the other daemon, which keeps its own 512 KiB window per
attachment; the relay keeps no output.

## Ending

When the relay connection ends (the other daemon stopped), every session it showed is removed
(`status.removed`, attachments get `session.detached`), and discovery may reconnect later.
Sessions that end in the other daemon disappear through its `status.removed`.
