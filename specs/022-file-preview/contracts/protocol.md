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
