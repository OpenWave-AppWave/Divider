# Contract: Stream kind `media.probe`

Extends spec 009 `contracts/streams.md` and follows spec 015 `contracts/streams.md` "Common rules"
(JSON lines, error objects in REFUSED/ERROR messages, client sends END right after the first credit,
CANCEL semantics). Data at `Bulk` priority (009 default). Capability and codes: contracts/protocol.md.

## Open

Client → daemon StreamOpen kind `media.probe`, params `MediaParams {path, poster = true}`.

### Refusals (in order, before credit)

| Condition | Code |
|---|---|
| `media` not negotiated on this connection | `MEDIA_UNSUPPORTED` |
| params invalid / path rules | `INVALID_PARAMS` / `INVALID_PATH` |
| path missing | `NOT_FOUND` |
| not a regular file | `WRONG_KIND` |
| cannot open for reading | `PERMISSION_DENIED` / `IO_ERROR` |
| ffprobe not found | `MEDIA_NO_TOOL` |
| 2 running and 8 waiting on this daemon | `MEDIA_BUSY` |

Waiting for a slot happens after acceptance is decided but before the accept (credit) is sent; a
CANCEL while waiting removes the request from the queue.

## Data (daemon → client)

1. Line 1 — the header: `MediaInfo` JSON (data-model.md) with `poster` = `"follows"` when a poster
   will be sent, `"no_tool"` when a video stream or cover exists but ffmpeg is missing, `"none"`
   otherwise (no video/cover, or `poster: false` requested).
2. When `"follows"`: either a line `{"format":"png","size":N,"width":W,"height":H}` followed by exactly
   `N` bytes of PNG (N ≤ 2 MiB, W ≤ 640), or a line `{"poster_error":"timeout"|"failed: <reason>"}`.
3. END.

Failures after acceptance: ffprobe non-zero or unparseable → ERROR `MEDIA_PROBE_FAILED`; ffprobe over
10 s → ERROR `MEDIA_TIMEOUT` (child killed). Poster problems never fail the stream (step 2).

## Host behaviour

- **Tools**: `ffprobe`/`ffmpeg` (`.exe` on Windows) resolved with spec 016's login environment
  (`lsp::env::LoginEnv::path()`, `lsp::discover::which_in`); cached; a missing tool is looked up again
  after 60 s.
- **ffprobe**: `ffprobe -v error -hide_banner -protocol_whitelist file -print_format json
  -show_format -show_streams -i file:<path>`.
- **ffmpeg** (poster): `ffmpeg -v error -nostdin -protocol_whitelist file -ss <t> -i file:<path>
  -map 0:v:0 -frames:v 1 -vf scale='min(640,iw)':-2 -f image2pipe -c:v png -`; `t` = 0 for a cover
  only, else min(10 % of duration, 10 s), 0 when the duration is unknown. When the video stream is the
  attached picture only, `-map 0:v:0` selects it (cover art).
- **Child processes**: environment cleared except `PATH` (login PATH), `HOME`/`USERPROFILE`,
  `SystemRoot`, `TEMP`/`TMP`, plus `LC_ALL=C`; stdin null; working folder = the file's folder;
  stdout read up to 1 MiB (probe) / 2 MiB (poster) — more → kill, treated as failure; stderr first
  4 KiB kept; limits 10 s / 15 s from spawn; Unix: own process group, `killpg(SIGKILL)` on limit,
  cancel or connection end; Windows: job object with kill-on-close (007 helper).
- **Parsing** (`parse_ffprobe`): `format.format_name` first comma-separated item → `container`;
  `format.duration` (seconds, decimal string) → `duration_ms`; `format.bit_rate` → `bit_rate`;
  streams in order: first `codec_type == "video"` with `disposition.attached_pic != 1` → `video`
  (`avg_frame_rate` "n/d" → `fps_milli`, `side_data_list[].rotation` or `tags.rotate` → `rotation`);
  `attached_pic == 1` → `cover = true`; first `audio` → `audio`; remaining counted; `format.tags`
  keys case-insensitively `title`/`artist`/`album`, each ≤ 200 chars; numbers that do not parse are
  omitted, never errors.
- **Concurrency**: 2 slots per daemon, 8 waiting; FIFO.
- **Logs**: path hash, duration, outcome; never tags or stderr content beyond the error object.

## Client

`divider-client` reads line 1, then the optional poster line and bytes, then END; a cut connection
during the stream retries once on the next link (009 reconnect ≤ 30 s), else returns the error.
