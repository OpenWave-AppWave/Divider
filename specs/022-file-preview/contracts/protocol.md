# Contract: Protocol additions (capability `media`)

Extends spec 009 `contracts/protocol-v2.md` and `streams.md`, spec 015 `contracts/protocol.md`
(paths, `RpcError.data`, codes 70–79). Types: `crates/divider-proto/src/media.rs` (data-model.md
"Protocol"). Stream kind: contracts/media-stream.md.

## Capability

`media` — stream kind `media.probe` (no RPC methods). Announced by every 022 daemon (Linux, macOS,
Windows) together with `streams` and `files`, whether or not ffprobe/ffmpeg are installed (their
absence is a per-request answer, `MEDIA_NO_TOOL`). A client opens `media.probe` only when `media`,
`files` and `streams` are all negotiated; otherwise `divider-client` fails with `MEDIA_UNSUPPORTED`
(140, client-side) without sending anything. The stream kind is registered daemon-wide (009); a
connection that did not negotiate `media` gets REFUSED `MEDIA_UNSUPPORTED`. `PROTOCOL_VERSION` is not
bumped (009 versioning rule: additive capability).

## Paths

`MediaParams.path` follows 015 "Paths" (absolute host path or `~`; `.`/`..` refused →
`INVALID_PATH`). The target must be a regular file (symlinks followed as `fs.read` does); folders and
other entries → `WRONG_KIND`.

## Codes

| Code | Name | Meaning | `data` |
|---|---|---|---|
| 140 | `MEDIA_UNSUPPORTED` | `media` not negotiated (client-side, or REFUSED by the daemon) | — |
| 141 | `MEDIA_NO_TOOL` | `ffprobe` not found on the login PATH | `{"tool":"ffprobe","tried":["/usr/bin", …]}` (PATH folders, ≤ 32) |
| 142 | `MEDIA_PROBE_FAILED` | ffprobe exited non-zero or printed no usable JSON (not a media file, damaged, unreadable) | `{"stderr": "<first line, ≤ 300 chars>"}` |
| 143 | `MEDIA_TIMEOUT` | ffprobe exceeded 10 s (killed) | `{"seconds":10}` |
| 144 | `MEDIA_BUSY` | 2 probes running and 8 queued on this daemon | — |
| 145–149 | reserved | | |

015 codes keep their meaning in this stream: `INVALID_PARAMS`, `INVALID_PATH`, `NOT_FOUND`,
`WRONG_KIND`, `PERMISSION_DENIED`, `IO_ERROR`. No new CLI exit code (no CLI surface).

## Compatibility

- New desktop ↔ older daemon (no `media`): media cards show type and size with "Details need a newer
  Divider on <host>"; Play works (015 download). Image/PDF/CSV/Markdown/HTML previews use only 015.
- Older desktop ↔ new daemon: nothing changes (the kind is never opened).
- Handover (009): `media.probe` streams end with their connection; nothing in the handover state;
  the desktop retries once after reconnecting.
- Instance relay (009) and host links (011) do not forward `media.probe` (files belong to their host),
  as for `fs.*`.

## Capability `serve` (owner, research R17)

"Open in browser" for HTML: a static server on the host reached through a spec 018 forward.
Announced by every 022 daemon; used only with `streams` and `ports`. Types:
`crates/divider-proto/src/media.rs` (`ServeParams`, `ServeResult`, `ServeStopParams`).

| Method | Params | Result | Errors |
|---|---|---|---|
| `serve.start` | `{path}` (015 path rules; a regular `.html`/`.htm`/`.xhtml` file) | `{id, port, url_path}` — `url_path` = `/<token>/<file name percent-encoded>` | `INVALID_PATH`, `NOT_FOUND`, `WRONG_KIND`, `PERMISSION_DENIED`, `SERVE_LIMIT` (146), `IO_ERROR` |
| `serve.stop` | `{id}` | `{}` (unknown ids too) | — |

Codes: 145 `SERVE_UNSUPPORTED` (client-side, nothing sent), 146 `SERVE_LIMIT` (4 per connection,
16 per daemon); 147–149 reserved. The server binds `127.0.0.1` only, serves the file's folder under
the random token, refuses hidden segments, `..`, symbolic links leaving the folder, folders (no
listing), methods other than GET/HEAD and non-loopback `Host` headers; it stops on `serve.stop`,
after 15 minutes without a request, and when its connection ends. `port.connect` dials a served
port (normally refused as Divider's own) at `127.0.0.1` while the server lives. Not forwarded by
relays or host links (the folder belongs to its host); nothing in the handover state.
