# Contract: Byte streams (capability `streams`)

A stream is a bidirectional, flow-controlled byte channel between a client and the daemon,
identified by the `channel` field of frame kinds 8–11 (protocol-v2.md). Stream ids are separate
from attachment channels.

## Ids

The opener picks a new id: clients use `1 ..= 2^31 − 1`, the daemon `2^31 ..= 2^32 − 1`. An id is
never reused on a connection. StreamOpen for an id in use is a stream error (the existing stream
is aborted with ERROR).

## Opening

`StreamOpen { window, kind, params }`:
- `window` is the opener's receive window, 262,144 ≤ window ≤ 1,048,576 bytes (otherwise the
  acceptor refuses).
- `kind` names a stream kind the acceptor offers; `params` are kind-specific JSON.

The acceptor either refuses with `StreamClose { REFUSED, reason }` (unknown kind, bad params,
not allowed), or accepts by sending `StreamCredit { grant = its receive window }` (same bounds).
Until that first credit the opener sends no data; the acceptor may send data at once (up to the
opener's window).

## Data and credit

- `StreamData` carries 1–65,536 bytes.
- Each side tracks `credit` = bytes the peer granted minus bytes sent. A sender never sends more
  than `credit`. Data beyond the granted credit is a stream error (ERROR, "credit exceeded").
- The receiver grants credit back as its consumer takes data, in grants of at least 64 KiB or
  when its unconsumed bytes drop to zero; outstanding credit (granted, not yet received) never
  exceeds the window it announced.
- Data for a direction that already ended (after END), or larger than 65,536 bytes, is a stream
  error.

## Closing and cancellation

`StreamClose { code, message }`:

| Code | Name | Effect |
|---|---|---|
| 0 | END | The sender will send no more data. The stream ends when both directions sent END. |
| 1 | CANCEL | The sender aborts the whole stream; the receiver stops sending and discards. |
| 2 | ERROR | The sender aborts the whole stream because of an error (`message`). |
| 3 | REFUSED | The acceptor refused the open (`message`). |

After CANCEL, ERROR or REFUSED, no reply is sent; both sides forget the id once they sent or
received one. Frames for unknown or forgotten ids are ignored (an abort sent at Control priority
may overtake data queued at Bulk).

A connection that ends cancels all its streams on both sides.

## Priorities

StreamData and END: `Bulk` (below background terminal output). StreamOpen, StreamCredit, CANCEL,
ERROR, REFUSED: `Control`.

## Kinds

Spec 009 offers no stream kind in production. Kinds are registered per daemon; tests register
`test.echo` (returns what it receives, then END after the opener's END), `test.source`
(`params.bytes`: sends that many bytes then END) and `test.sink` (consumes everything; after the
opener's END replies END). Spec 012 (screenshot paste) adds the first production kind,
`paste.put`, a subset of spec 015's upload; 015 (files, transfers) and 018 (ports) add the rest,
each with its capability name.

## Client API (divider-client)

```rust
impl Client {
    /// Fails with `Error::Rpc(STREAMS_UNSUPPORTED)` when not negotiated.
    pub async fn open_stream(&self, kind: &str, params: serde_json::Value) -> Result<Stream, Error>;
}
impl Stream {
    pub async fn send(&mut self, data: &[u8]) -> Result<(), Error>;   // waits for credit
    pub async fn recv(&mut self) -> Option<Result<Vec<u8>, Error>>;   // None after the peer's END
    pub fn finish(&mut self);                                         // END for our direction
    pub fn cancel(self);                                              // CANCEL
}
```

A stream fails with `Error::Disconnected` when the connection drops; streams are not resumed
across reconnects.
