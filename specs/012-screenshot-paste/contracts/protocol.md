# Contract: Protocol additions (capability `paste`)

Extends spec 009 `contracts/protocol-v2.md`, `streams.md`, `instances.md`, `handover.md`, spec 004
`contracts/rpc.md` and spec 011 `contracts/rpc.md`. Types: `crates/divider-proto/src/rpc.rs`
(data-model.md "Protocol").

## Capability

`paste` — stream kind `paste.put`, method `session.paste`, field `SessionInfo.last_input_ms`.
Announced by every 012 daemon (all platforms) together with `streams`. A client uses the kind and
method only when both `paste` and `streams` are in the negotiated set; otherwise
`divider-client` fails with `PASTE_UNSUPPORTED` (40, client-side) without sending anything.
`PROTOCOL_VERSION` is not bumped (009 versioning rule).

## Stream kind `paste.put` (client opens)

`StreamOpen { window, kind: "paste.put", params: PasteParams }`.

### Refusals (`StreamClose REFUSED`, before any credit)

Checked in this order; the message is shown to the owner as is.

| Condition | Message |
|---|---|
| params do not parse, `sha256` not 64 lowercase hex, `name` > 255 bytes, unknown `mime` | `bad paste request: <detail>` |
| `size` 0 or over the limit (20 MiB images, 100 MiB files) | `image is <n> MB; the limit is 20 MB` / `file is <n> MB; the limit is 100 MB` |
| session unknown | `no such session: <session>` |
| session's program exited | `<name> has ended` |
| relayed session whose daemon lacks `paste` | `<name> belongs to an older Divider (<instance or host>) that cannot receive pastes` |
| paste folder unsafe (symlink, not a directory, other owner) | `paste folder is not safe: <path>: <why>` |
| cap cannot be met after eviction | `paste folder is full (512 MB)` |
| temp file cannot be created | `cannot store the paste on <host>: <io error>` |

### Transfer

1. Accept: `StreamCredit { grant = DEFAULT_WINDOW }` (009's default receive window, 256 KiB).
2. Client sends exactly `size` bytes (chunks ≤ 64 KiB, within credit), then `END`.
3. Daemon, while receiving: on the first ≥ 12 bytes (or all bytes when shorter) of an image kind,
   checks the magic (PNG `89 50 4E 47 0D 0A 1A 0A`; JPEG `FF D8 FF`; GIF `GIF87a`/`GIF89a`; WebP
   `RIFF????WEBP`) → else `ERROR "not a <kind> image"`. Bytes beyond `size` → `ERROR "more data
   than declared"`.
4. On the client's END: received ≠ size → `ERROR "size mismatch (<got> of <size> bytes)"`;
   SHA-256 ≠ `sha256` → `ERROR "checksum mismatch"`; then rename into the session folder
   (contracts/storage.md); rename failure → `ERROR "cannot store the paste on <host>: …"`.
5. Success: one `StreamData` with JSON `PasteResult {path, text}` (≤ 4 KiB), then `END`.
6. Client CANCEL at any point, or the connection ending: the temp file is removed; no reply.

The daemon never sends data before the client's END except an abort.

### Session ended during the transfer

The file is still committed and answered (its folder gets the end marker and goes an hour later);
the client's following `session.paste` fails with `EXITED`.

## Method `session.paste`

| Method | Params | Result |
|---|---|---|
| `session.paste` | `{session, text: string (1–65,536 bytes)}` | `{session: u64, bracketed: bool}` once written |

- Encoded with `ghostty_vt::paste::encode` (unsafe control bytes become spaces; bracketed when the
  program enabled mode 2004, otherwise newlines become CR) — spec 004 R2's encoding without Enter.
- Written in arrival order through the session owner's input queue: never between a queued
  `session.send`'s paste and its Enter; not delayed by readiness, the owner's draft or `blocked`.
- Sets `last_input_ms`.
- Errors: `NO_SUCH_SESSION` (2), `EXITED` (7), `INVALID_PARAMS` (-32602: empty or oversized text),
  `HANDOVER` (10) under 009's rule.

## `SessionInfo.last_input_ms`

u64 Unix milliseconds; set by Input frames of an attached client that are not made only of
terminal replies (spec 002 rule) and by `session.paste`; not by `session.send` or
`session.keys`. 0 when never. Present in every `SessionInfo` from 012 daemons (older decoders
ignore it; absent → 0).

## Relay forwarding (extends 009 instances.md "Forwarding" and 011 rpc.md "Requests on a mapped id")

| Request | Forwarded as |
|---|---|
| `session.paste` on a relayed or cross-host session | Same method, `session` = far id; result's `session` mapped back. Link down (011): `HOST_UNREACHABLE` (30) after 10 s. |
| `paste.put` stream on a relayed or cross-host session | The relay opens `paste.put` on the far connection with the same params and `session` = far id. Far REFUSED → near REFUSED with the far message. Accepted → near acceptance with the far grant; near data is sent on as far credit allows, and near credit is granted back as data leaves for the far side (outstanding near credit ≤ the near window); near END/CANCEL → far END/CANCEL; far data, END and ERROR → near unchanged; the far connection ending → near `ERROR "<host or instance> disconnected"`. |

The far connection must have negotiated `paste` and `streams`; otherwise the near stream is refused
(table above). Mapped `SessionInfo` carries the far `last_input_ms` unchanged.

## Handover (extends 009 handover.md "Guarantees")

| Item | Rule |
|---|---|
| Paste files, folders, `.ended` markers | On disk, keyed by lineage and session id; unchanged. |
| `last_input_ms` | Inside `SessionState.info`; unchanged. |
| `paste.put` in progress | Cancelled with A's connections; B removes `paste/.tmp/<lineage>-*.part` at resume; the client restarts the upload once (client-api.md). |
| `session.paste` | Written before the freeze and answered, or not read (009 step 6.1) and retried once by the client after reconnect with the same lineage. |

## Compatibility

- Protocol-1 connections and v2 connections without `paste`: nothing changes; no field or kind is
  sent that they did not negotiate (009 rule), except `SessionInfo.last_input_ms` inside result
  objects, which decoders ignore.
- A 012 client against an older daemon: no upload starts; the owner sees "<host> runs an older
  Divider that cannot receive pastes". (A client normally brings its own daemon build, so this
  appears for relayed sessions of older builds.)
