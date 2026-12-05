# Research: Screenshot Paste

Inputs: docs/research-extras.md "Screenshot paste" (prior art, agent behaviour, recommended v1),
docs/decisions.md round 11 #1–2, spec 009 contracts (streams, protocol v2, handover, instances)
and its code in the 009 worktree (`divider-core/src/streams.rs`: `Opener`, `StreamIo`), spec 011
contracts (host links reuse the 009 relay), specs 001–008 contracts, the desktop code
(`terminal/state.rs:577` paste, `terminal/mod.rs` key bindings, `terminal/clipboard.rs` mouse
routes) and GPUI 0.11 (`gpui-fast-0.1.19/src/platform.rs`: `ClipboardEntry`, `ImageFormat`). The
owner is reachable only through the integrator: decisions are taken from round 11 and the
research's recommendations and repeated in "Decisions" at the end.

## R1 — Transport: upload the file, paste its path

**Decision**: the client uploads the bytes to the session's host over one spec 009 byte stream
(kind `paste.put`, Bulk priority) and then pastes the absolute host path into the session.

**Rationale**: no terminal protocol carries a clipboard image across SSH in the owner's
terminals (OSC 52 is text only; OSC 5522 exists only in kitty and libghostty-vt); every agent
reads the clipboard of its own machine; every agent accepts a pasted path to an image on its
machine (Claude Code attaches it as `[Image #N]`, Codex attaches a single pasted path whose
dimensions it can read, omp attaches `@path`). Emdash ships the same approach. A 1 MiB frame
limit (009) rules out a single RPC.

**Alternatives**: clipboard shims (`xclip`/`wl-paste` replacements fetching through a reverse
channel; Xvfb for Codex) — fragile, v2; OSC 5522 through libghostty-vt callbacks — not supported by
Windows Terminal [unverified], v2; chunked RPCs — throwaway once streams exist.

## R2 — Stream kind `paste.put` as a subset of spec 015's upload

**Decision**: params `{session, mime, size, sha256, name?}`. The daemon refuses before data
(REFUSED) on bad params, unknown or exited session, over-limit size, a full paste folder, or a
relayed session whose daemon lacks pastes. It writes to a temporary file (exclusive create, no
follow, mode 0600) in `paste/.tmp/`, checks image magic bytes on the first chunk, rejects data
beyond `size`, and on the client's END checks size and SHA-256, renames into the session folder,
then sends one StreamData holding a JSON `{path, text}` and END. Any failure is a stream ERROR with
a message; the temp file is removed on every exit path. The receive-verify-rename logic is one
module (`divider-core/src/upload.rs`) that spec 015 extends (arbitrary destination, resume from
an offset, directories as tar) rather than duplicating.

**Rationale**: matches research-m2 transfer rules (temp file, sha256, rename) and 009's stream
semantics (acceptor may reply data after the opener's END, like `test.sink`); the result travels
on the same stream, so no second request is needed and a lost connection loses nothing but the
temp file.

**Alternatives**: a separate `paste.commit` RPC after the stream (two messages, a window where the
file exists without an answer); returning only the path and letting clients format it
(duplicates the per-agent table in desktop and CLI).

## R3 — Limits and formats

**Decision**: images (`image/png`, `image/jpeg`, `image/webp`, `image/gif`) ≤ 20 MiB; other files
(`application/octet-stream`) ≤ 100 MiB; size ≥ 1. The desktop converts clipboard BMP (Windows DIB)
and TIFF (macOS) to PNG with the `image` crate the desktop already depends on (features `png`,
`bmp`, `tiff` added); SVG, ICO and PNM clipboard images are refused with a message. No resizing:
Claude Code downsizes over 2000 px itself; Codex and omp send what they get. Dropped files are
uploaded as they are; their kind is sniffed from the first bytes (PNG/JPEG/GIF/WebP → image kind
and limit, anything else → file).

**Rationale**: research question 4 (owner accepted the research's recommendation in spirit; round
11 did not ask for downscaling). GPUI on Windows returns the first image format it finds (PNG,
JFIF, GIF, else CF_DIB as BMP); GPUI's `ImageFormat` also has Svg, Bmp, Tiff, Ico, Pnm.

## R4 — Where files live, and the folder name

**Decision**: root `<home>/.divider/paste/` (`paths::home_dir()`: `HOME` on Unix, `USERPROFILE` on
Windows). Session folder `paste/<lineage>-<session id>/` (lineage = the 16-hex id from spec 009
`hello`). Temp files `paste/.tmp/<lineage>-<n>.part` (`n`: a daemon-wide counter). File name
`<YYYYMMDDTHHMMSSZ>-<sha8>[-<name>]`, image files ending in their kind's extension (appended when
the sanitised name lacks it). Name sanitising: basename after the last `/` or `\`, characters
outside `[A-Za-z0-9._-]` become `_`, runs of `_` collapse, leading dots stripped, at most 80
bytes keeping the extension; empty → no name part. Unix: root, `.tmp` and session folders created
0700, files 0600 (created with the mode, umask can only narrow it); before writing, `lstat` on
the root and session folder must show a directory owned by the daemon's uid, not a symlink (else
REFUSED "paste folder is not safe: …"). Windows: no permission bits (spec 007 R: `%USERPROFILE%`
already grants only the user and SYSTEM).

**Rationale**:
- Outside every repository (round 11 #1), so nothing reaches a commit or spec 017's diffs.
- Not under `run/<instance>/`: a handover retires that directory (research-extras).
- Session ids restart at 1 with every fresh daemon (spec 002) and several daemons of one user can
  run at once (old/new builds on Windows, elevated and normal); `<lineage>-<id>` cannot collide
  and survives handovers (lineage and ids are kept, spec 009).

**Alternatives**: `paste/<session>/` as in the decision text (collides across daemons; refined,
same intent); per-instance folders (orphaned by handover).

## R5 — Retention and the size cap

**Decision**: one sweep per daemon at start (and resume), every 10 minutes, and before each
upload (cap only):
1. Delete files whose modification time is ≥ 24 h old, anywhere under `paste/` (except `.tmp`).
2. Delete `.tmp/*.part` older than 1 h; at start/resume also every `.part` of the daemon's own
   lineage (no stream survives a restart or handover).
3. Own-lineage session folders: when the session ends (program exit seen, or the session removed,
   whichever first) the daemon creates an empty `.ended` marker in the folder if it exists; a
   folder whose marker is ≥ 1 h old is deleted; an own-lineage folder whose session the daemon
   does not know and that has no marker gets one now.
4. Folders of other lineages: removed when empty and ≥ 24 h old (age rule handles their files).
5. Cap: total size of finished files plus the sizes of uploads in progress; before accepting an
   upload of `size`, delete finished files oldest first (across all lineages) until
   `total + size ≤ 512 MiB`; if impossible, REFUSED "paste folder is full (512 MiB)".
Missing files during deletion are ignored (several daemons may sweep at once).

**Rationale**: round 11 #2 fixes 24 h / 1 h / 512 MB; the marker file puts the end time on disk, so
it survives handovers, restarts and crashes without touching 009's handover state; a 10-minute
period keeps every deadline within 10 minutes (SC-004) at the cost of one directory walk.
**Alternatives**: hourly sweep (research; deadlines up to 2 h late); end time in memory (lost on a
crash, needs a handover field).

## R6 — What the agent receives

**Decision**: the daemon that owns the session builds the text from the stored path, the host's
platform and `SessionStatus.agent` (spec 003 R7) when the upload completes:

| Agent | Text |
|---|---|
| `omp` | `@` + quoted path + space |
| anything else (`claude`, `codex`, shells, unknown, none) | quoted path + space |

Quoting: Unix hosts — bare when every byte is in `[A-Za-z0-9_./@%+=:,-]`, else POSIX single quotes
(`'` → `'\''`); Windows hosts — bare when free of space and ``&()[]{}^=;!'+,`~``, else double
quotes (Windows names cannot contain `"`). One table in `divider-core/src/paste/text.rs`.

**Rationale**: research table; a plain path is also what an agent can open with its read tool, so
it is the safe default; putting the rule in the daemon gives desktop and CLI identical results and
lets relayed sessions be formatted by their own daemon. The trailing space keeps consecutive pastes
apart. **Unverified**: that Claude Code and Codex attach a quoted path or one followed by a space,
and that omp attaches `@path` in the middle of a prompt — quickstart §2 checks each; a wrong entry
is a one-line change in the table.

## R7 — Paste without Enter: `session.paste`

**Decision**: method `session.paste {session, text}` → `{session, bracketed}`. Encoded with
`ghostty_vt::paste::encode` like spec 004's send (unsafe control bytes become spaces; bracketed
when mode 2004 is on). Written at once through the session owner's input queue: not delayed by
readiness, draft or `blocked` (it is the owner's own action into the owner's draft), but never
between a send's paste and its Enter (the owner thread writes commands in order). Errors:
`NO_SUCH_SESSION` (2), `EXITED` (7), `INVALID_PARAMS` (text empty or > 64 KiB). Both the desktop
and the CLI paste through it.

**Rationale**: spec 004's `send` always presses Enter and waits for the draft — the opposite of
what a paste needs. Using one RPC for both clients (instead of the desktop's attach input) puts
the encoding in the daemon (like send) and gives the client library one request to retry across a
handover. **Alternatives**: `session.send {submit: false}` (overloads send's queue/draft
semantics); desktop Input frames (dropped while reconnecting, no retry).

## R8 — The session the owner last typed into

**Decision**: `SessionInfo.last_input_ms` (u64, Unix ms, 0 = never): set by an attached client's
Input frames that are not only terminal replies (spec 002 rule) and by `session.paste`; not by
`session.send`/`keys` (agents use those). `divider paste` without `--to` picks the running session
with the largest non-zero value among `session.list` (own, relayed and cross-host sessions).
`SessionInfo` is part of 009's handover `SessionState.info`, so the value moves with a handover
without a format change.

**Alternatives**: the focused attachment (spec 003 `session.focus`) — the TUI in Windows Terminal
keeps focus on the pane, but the owner may have several clients; last input is what "where I was
typing" means.

## R9 — Relayed sessions (spec 009 instances, spec 011 host links)

**Decision**: the relay forwards `session.paste` like `session.send`, and forwards a `paste.put`
stream by opening the same kind on the owning daemon's connection with `session` mapped to the
foreign id, then piping data, credit and close codes both ways (credit is granted to the client
only as the far side grants it; a client CANCEL becomes a far CANCEL; the far result data and END
pass through unchanged). If the far connection did not negotiate `paste` (and `streams`), the
relay refuses with REFUSED "the session belongs to an older Divider (<instance or host>) that
cannot receive pastes". The owning daemon stores, formats and later deletes the file.

**Rationale**: one rule — the session's own daemon owns its paste files — covers relayed daemons
on the same host and helpers on other hosts (the file must land on the far host); spec 015 reuses
the stream forwarding. **Alternatives**: the relaying daemon writes the file itself (wrong host
for 011 helpers; cleanup by a daemon that does not know when the session ends); refusing relayed
sessions (Windows after every update would lose pastes into running agents).

## R10 — Handover and reconnects

**Decision**:
- Files, markers and folder names are on disk keyed by lineage and id, both kept by a handover.
- `last_input_ms` moves inside `SessionInfo`.
- An upload in flight dies with A's connections (009: streams are not resumed); B deletes its
  lineage's `.part` files at resume. The client keeps the bytes until the paste is done; on
  `Disconnected` it waits up to 30 s for the reconnect, and when the lineage is unchanged and the
  session still exists it restarts the upload once from the beginning. Otherwise it reports the
  failure.
- `session.paste` is retried once after reconnect when answered `HANDOVER` or cut by the
  disconnect, if the lineage is unchanged. A handover answers every request A processed before
  closing (009 handover step 7.2), so an unanswered paste was not written and the retry cannot
  type twice; after a plain network drop the answer can be lost after the write — then the path
  can appear twice in the draft (visible, harmless; recorded as a risk).

## R11 — Desktop: where the takeover happens

**Decision**:
- Clipboard classification (pure function, tested): any non-empty `ClipboardEntry::String` → text;
  else `ExternalPaths` → files; else `Image` → image; else nothing. `ClipboardItem::text()` cannot
  be used for this: it falls back to concatenating external paths.
- `Paste` action (Ctrl+Shift+V, Shift+Insert, Cmd+V on macOS, right click routes): text → today's
  `paste_text`; files/image → upload flow.
- Ctrl+V and Alt+V (Ctrl+V only on macOS, where Option types characters) are checked in the
  terminal's key path before encoding, not as a GPUI key binding: when the setting is on and the
  clipboard classifies as image or files, the upload flow runs and the key is consumed; otherwise
  the key goes to the encoder unchanged (no binding means no other behaviour changes).
- Drops: `on_drop::<ExternalPaths>` on the terminal element; drag-over state draws the drop target.
- Setting `image_paste_keys: bool` (default true) in `desktop.json` (existing `Settings`), toggled
  from the command palette.
- Progress in the pane header after 300 ms; Esc cancels only while it is shown; errors through
  gpui-kit notifications.

## R12 — CLI clipboard: `arboard`

**Decision**: `divider paste` reads the local clipboard with `arboard` 3 (Windows, macOS, Linux
X11 and Wayland via its `wayland-data-control` feature): copied files (`Get::file_list`) first,
else the image (`get_image`, RGBA) encoded to PNG with the `png` crate (already in the lock file
through `image`). New dependencies of `divider-cli`: `arboard`, `png`, `sha2` (already used by
divider-client/core). [unverified: `file_list` on all three platforms in the arboard version
chosen — T001 checks; without it, copied files fall back to file arguments.]

**Rationale**: the CLI is the TUI user's only way (round 11 #1); arboard is the standard
cross-platform clipboard crate (Codex uses it), pure Rust on Linux. **Alternatives**: own
`windows-sys` clipboard code plus `osascript`/`wl-paste` subprocesses (three code paths, DIB
decoding by hand); GPUI in the CLI (no).

## R13 — TUI hint

**Decision**: the TUI forwards every paste unchanged. If the pasted text, split on newlines and
unquoted, is one or more absolute paths (`X:\…`, `\\server\…`, or `/…`), it shows for 10 s in the
hint bar:
- TUI connected to a remote host (`--host H`, not local) and every path exists on this computer:
  `That file is on this computer. Paste it with: divider paste --host H "<path>"` (first path).
- TUI on the host itself and no path exists here:
  `That file is on your computer. Run there: divider paste --host <host> <file>`.
Nothing else changes: an image-only clipboard in Windows Terminal sends nothing to the TUI
(nothing to detect), and Alt+V reaches the agent as a key.

## R14 — Protocol additions and compatibility

**Decision**: capability `paste` (requires `streams`): stream kind `paste.put`, method
`session.paste`, field `SessionInfo.last_input_ms` (always present from 012 daemons; result
fields are ignored by older decoders, 009 compatibility rule). Client-side error
`PASTE_UNSUPPORTED` (40, like 009's 12 and 011's 32) when not negotiated. No version bump.

## R15 — Privacy

Files are owner-only and short-lived; logs carry session, size, outcome — never contents. Claude
Code and Codex copy pasted pixels into their transcripts (Codex inline base64); Divider cannot
delete those. Documented in quickstart and the CLI's `--help`.

## Decisions

(Owner reachable only through the integrator; taken from round 11 and the research.)

1. Ctrl+V/Alt+V takeover only for image-or-files-without-text clipboards; one desktop setting,
   default on; dedicated paste gestures always handle images (round 11 #1).
2. Copied files in the clipboard are treated like a drop (consistent with "file drop"; text
   still wins). Files are always uploaded, also for sessions on this computer — one path, one
   retention rule; an agent then works on a copy (risk 6).
3. No resizing; BMP/TIFF → PNG; 20 MiB images, 100 MiB files (research Q4).
4. Folder `paste/<lineage>-<session id>/` instead of `paste/<session>/` (R4).
5. Retention fixed: 24 h, 1 h after end, 512 MiB, oldest first; 10-minute sweep; end time as a
   marker file (R5, round 11 #2).
6. Paste text built by the session's own daemon; omp gets `@path`, everything else the path;
   quoted only when needed; trailing space; one paste per file (R6).
7. `session.paste` for both clients; no readiness/draft/blocked checks (R7).
8. Default CLI target = last owner input (`last_input_ms`) (R8).
9. CLI form `divider paste [--host HOST] [--to SESSION] [FILE]...`: files are positional so a
   dragged path can follow the command; the session moves to `--to` to avoid ambiguity
   (research sketch had `[SESSION] [FILE]`). No new exit code.
10. Relays forward `paste.put` streams (R9); older owning daemons → refused with a message.
11. Handover: files on disk, interrupted upload restarted once by the client, paste retried once
    (R10).
12. ADR-023 records the lasting parts (folder, retention, stream kind, per-agent text location).

## Decisions taken during implementation

Assumptions re-checked against the merged 009/010/011 code before writing any code (T001).

1. Stream acceptance: 009's `streams::Table::open` sends the acceptance credit before the kind's
   handler runs, so a handler could not refuse "before any credit". 012 defers acceptance to the
   handler: `StreamIo::accept()` sends the first credit, `StreamIo::refuse(msg)` sends REFUSED;
   a handler that calls neither is accepted at its first `recv`/`send` (009's test kinds behave
   as before). `register_stream_kind` stays test-only; `paste.put` is a production entry the
   daemon adds when it is built.
2. Relay: 009/011 relays negotiate only `instances`+`vault` (instance mode) or
   `instances`+`hosts` (link mode) and ignore stream frames. 012 adds `streams` and `paste` to
   both hellos and a small far-stream client in `relay.rs` (open, acceptance, credit-waiting
   send, END/CANCEL, far close → near, far disconnect → near `ERROR "<instance or host>
   disconnected"`). The near handler pipes: it takes the next near chunk only after the previous
   one left for the far side, so outstanding near credit stays within the near window.
3. Host links: a `paste.put` on a mapped id waits for the link like other forwarded requests
   (011 decision 7: up to 10 s, then `HOST_UNREACHABLE` text as REFUSED).
4. `Client::capabilities()`, `Client::lineage()` and `Error::Stream {code, message}` exist as the
   contracts assume; the client hello did not ask for any 012 capability: it now asks for
   `paste`. Error code 40 is free (009: 10–12, 010: 20–22, 011: 30–32).
5. `SessionInfo` is part of the handover state (`Handed.info`), so `last_input_ms` moves without
   a format change, as assumed.
6. arboard 3.7 has `Get::file_list` on Windows, macOS and Linux. It is used on Windows and Linux
   only: the macOS CLI is cross-built with `cargo zigbuild` against text stubs of two frameworks
   (spec 010), and arboard's AppKit/objc2 linking has no stubs. On macOS `divider paste` needs
   FILE arguments and says so (`reading the clipboard is not supported on macOS yet; give the
   files to paste`).
7. The whole retention sweep (not only the cap) also runs before each upload: it walks the folder
   for the cap anyway, and it makes overdue deletions observable in end-to-end tests without a
   clock hook in the daemon.
8. File names keep the sanitised original name for every upload that has one, images included
   (`divider paste shot.png` → `<time>-<sha8>-shot.png`); only clipboard images are
   `<time>-<sha8>.png`.
9. The client's tests against an in-process daemon (upload, refusals, cancel, restart after a cut
   connection, relay piping, an older daemon) live in `divider-cli/tests/v2/paste.rs`, beside
   spec 009's stream tests: `divider-client` has no daemon dev-dependency, and the full volume
   cannot hold one more test binary.
10. A cancel (button or Esc) stops the running job and drops the pane's waiting ones; a closed
    pane cancels its job too.
11. The desktop setting is one process-wide flag, set from `desktop.json` at start and by the
    palette command (which saves it at once); no restart needed.
12. GPUI has no accessibility tree: the cancel button's label is its tooltip ("Cancel paste").
13. `divider paste` without `--to`: ties of `last_input_ms` go to the newer session (higher id).
14. The TUI's "on the host" hint names the server by its hostname
    (`divider paste --host <hostname> "<path>"`), the best guess of the owner's alias for it.
15. `cargo deny` is not installed on the VPS and the repo has no `deny.toml`; the licenses of the
    new crates were read from `cargo metadata`: arboard, x11rb, wl-clipboard-rs, petgraph,
    fixedbitset, hashbrown (MIT or Apache-2.0), tree_magic_mini, os_pipe (MIT), clipboard-win,
    error-code (BSL-1.0), foldhash (Zlib); `image`'s bmp/tiff codecs come from the existing tree.
16. Desktop layout: the GPUI-free paste logic (classification, key rule, items and BMP/TIFF → PNG,
    limits, job runner, queue, words) is `divider-desktop/src/paste.rs`, tested without the
    `gui` feature; `image` becomes a plain dependency for it. The terminal (`terminal/state.rs`)
    classifies the clipboard and emits `PasteUpload`/`PasteCancel`; the pane (`ui/pane.rs`) owns
    the jobs, the header progress and the drop target, on the pane body's `on_drop` and
    `on_drag_move::<ExternalPaths>` (the terminal element is a custom element without div
    listeners). The overlay shows only while a drag is active.
17. **Artifacts** rebuilt for 012 in place: `artifacts/002` (Linux musl x86_64/aarch64, macOS
    x86_64/aarch64 with the framework stubs, `divider.exe` x64 and `arm64/divider.exe` beside the
    existing ConPTY pairs, `divider-hosts/`, `SHA256SUMS`) and `artifacts/001`
    (`divider-desktop.exe` x64, ConPTY, `divider-hosts/`); each release dir deleted after copying.
