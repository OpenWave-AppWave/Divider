# Implementation Plan: Screenshot Paste

**Branch**: `012-screenshot-paste` | **Date**: 2026-12-01 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/012-screenshot-paste/spec.md`

## Summary

A pasted or dropped image (or file) is uploaded to the session's host over a spec 009 byte stream
of the new kind `paste.put`, stored privately under `~/.divider/paste/<lineage>-<session>/`
outside every repository, and its host path — formatted by the session's own daemon for the
identified agent — is pasted into the session without Enter through a new `session.paste` method.
The desktop takes over Ctrl+V/Alt+V only for image-or-files clipboards (setting, default on) and
handles Ctrl+Shift+V, Shift+Insert, right click and drops; `divider paste` brings the same flow
to the owner's PC for TUI users; the TUI hints when a pasted path exists only on the PC. Each
daemon sweeps the paste folder (24 h, 1 h after session end, 512 MiB cap). Relays forward the new
stream and method to the owning daemon; files and their deadlines survive handovers.

## Technical Context

**Language/Version**: Rust stable ≥ 1.96 (edition 2024)

**Primary Dependencies**: existing — tokio, serde/serde_json, sha2 0.10 (core, client), ghostty-vt
0.9 (`paste::encode`), gpui-kit 0.11 (clipboard entries, `on_drop::<ExternalPaths>`), `image` 0.25
(desktop; add features `png`, `bmp`, `tiff` for BMP/TIFF → PNG). **New** in `divider-cli`:
`arboard` 3 (local clipboard: image and copied files; `wayland-data-control` feature), `png`
(encode arboard's RGBA; already in the lock file through `image`), `sha2` (workspace already uses
0.10). Justification in Complexity Tracking.

**Storage**: host files under `~/.divider/paste/` (contracts/storage.md); desktop setting in
`desktop.json`.

**Testing**: cargo test — proto (params/result serde, `last_input_ms` default), core unit tests
(name sanitiser, timestamp, quoting/paste text table, upload state machine, store sweep with
injected clock and `File::set_modified`, cap eviction, unsafe folder refusal, `session.paste`
ordering vs send), core in-process tests (stream kind end to end, refusals, cancel removes temp,
relay piping between two in-process daemons with a too-old far daemon), client tests (reconnect
restart), desktop unit/headless (classification, key routing, conversion, job queue), TUI insta
(hint), e2e through the throwaway sshd (`divider paste --host … FILE` into a session; handover
mid-upload), ignored long test (100 MiB upload while a terminal echoes, SC-003).

**Target Platform**: hosts Linux x86_64/aarch64, macOS, Windows 11 (daemon side identical; Windows
path quoting); desktop Windows (primary), macOS, Linux; CLI clipboard on Windows, macOS, Linux
(X11/Wayland). Windows code: compile + clippy via `scripts/xwin.sh`.

**Project Type**: Rust workspace (proto, core, client, cli, desktop).

**Performance Goals**: 1 MiB paste < 1.5 s over 100 ms RTT / 20 Mbit/s (SC-001); terminal echo
within 2× during a 100 MiB upload (SC-003, Bulk priority from 009).

**Constraints**: no file inside a repository; owner-only permissions; no partial files; text
paste byte-identical to today; behind the `paste` capability; no daemon-side image decoding
(magic bytes only); the shared cargo target dir (no parallel builds).

**Scale/Scope**: one upload per pane at a time; ≤ 100 MiB per file; ≤ 512 MiB per host.

## Constitution Check

| Principle | Gate | Status |
|---|---|---|
| I. Server owns the workspace | Files live on the session's host, owned and cleaned by its daemon; the client only supplies bytes | ✅ |
| II. One protocol | Stream kind, method and field behind capability `paste`; compatibility rule in contracts/protocol.md; no side channel (desktop, CLI both use the protocol) | ✅ |
| III. Smallest complete change | One stream kind, one method, one field; one receive-verify-rename module shared with 015; per-agent table in one file; no resizing, no shims, no retention settings; new crates only where the platform needs them (arboard, png in CLI) | ✅ |
| IV. Agent-agnostic | Works with any agent by pasting a path; agent-specific text is a two-row table with a plain-path fallback | ✅ |
| V. Test what can break | Parsers (sanitiser, quoting, path recogniser), persistence (store, sweep, cap), concurrency (send/paste ordering, relay piping, reconnect restart), security (unsafe folder, permissions) all tested | ✅ |
| VI. Lightweight | Bulk priority; no image decoding on the daemon; sweep is one directory walk every 10 min | ✅ |
| VII. Every machine is a host | Platform differences in one place each: paths/permissions in `paste/store.rs`, quoting in `paste/text.rs`, clipboard in desktop `terminal/paste.rs` and CLI `paste.rs` | ✅ |

Re-checked after design: no change.

## Project Structure

### Documentation (this feature)

```text
specs/012-screenshot-paste/
├── spec.md, plan.md, research.md, data-model.md, quickstart.md, tasks.md, analysis.md
├── checklists/requirements.md
└── contracts/ protocol.md, storage.md, paste-text.md, client-api.md, cli.md, desktop.md, tui.md
```

### Source Code (repository root)

```text
crates/divider-proto/src/
└── rpc.rs                 # CAP_PASTE, PasteParams, PasteResult, SessionPaste*, SessionInfo.last_input_ms, limits, code 40
crates/divider-core/src/
├── upload.rs              # NEW: temp file, size/sha256/magic checks, commit by rename (015 extends)
├── paste/mod.rs           # NEW: `paste.put` opener (registered in production), session.paste glue
├── paste/store.rs         # NEW: paths, sanitiser, timestamp, permissions/safety, sweep, cap, markers
├── paste/text.rs          # NEW: quoting + per-agent text table
├── session.rs             # Cmd::Paste, last_input_ms on owner input, end hook → mark_ended
├── server.rs              # register kind, `session.paste`, capability, sweep timer at start/resume
└── relay.rs               # forward session.paste; pipe paste.put streams (StreamIo ↔ far stream)
crates/divider-client/src/
└── paste.rs               # NEW: paste_upload, paste_text, sniff_mime, paste_limit, reconnect restart
crates/divider-desktop/src/
├── terminal/paste.rs      # NEW: classification, conversion, PasteJob queue (pure parts tested)
├── terminal/state.rs      # paste() routes Text vs upload; Ctrl+V/Alt+V check before encoding; drop handler
├── terminal/element.rs    # on_drop::<ExternalPaths>, drag-over state, Esc while progress shown
├── ui/pane.rs             # header progress + cancel; drop target overlay
├── ui/palette_view.rs     # toggle command
└── settings.rs            # image_paste_keys
crates/divider-cli/src/
├── paste.rs               # NEW: `divider paste` (arboard clipboard, files, target, output)
├── main.rs                # subcommand wiring
└── tui/app.rs             # paste hint
crates/divider-cli/tests/  # e2e: paste over sshd, handover mid-upload; local: Unix permissions
```

**Structure Decision**: daemon logic in `divider-core/src/paste/` (one module per concern) with
the reusable upload core in `upload.rs` for spec 015; the client library owns the reconnect rule
so desktop and CLI share it; no new crate.

## Complexity Tracking

| Item | Why needed | Simpler alternative rejected because |
|---|---|---|
| `arboard` in divider-cli | `divider paste` must read the PC's clipboard image and copied files on Windows, macOS, Linux | Hand-written Win32 clipboard + DIB decoding, plus subprocesses on macOS/Linux: three code paths and more code than the crate's surface we use |
| `png` in divider-cli | arboard returns RGBA; agents need a file format | `image` would pull more codecs; `png` is already in the lock file |
| Relay stream piping (≈120 lines) | Relayed sessions (Windows after every update) and helpers on other hosts must receive pastes on their own host | Writing files from the relaying daemon puts them on the wrong host (011) and outside the owning daemon's cleanup |
| Timestamp formatting without a date crate (≈15 lines, tested) | File names need UTC time | chrono/jiff for one format string |

## Risks

1. Agents change how they treat pasted paths (quotes, trailing space, `@` mid-prompt, Codex's
   single-path rule) — verified by hand in quickstart §2; fix is one table row (paste/text.rs).
2. Clipboard quirks: GPUI takes the first image format (DIB without alpha, DIBV5); browsers put
   text with images (text wins); arboard `file_list` support per platform [unverified, T001].
3. Ctrl+V/Alt+V takeover can surprise programs binding them when the clipboard holds an image —
   mitigated by the "no text" rule and the setting.
4. Privacy: agents keep pixels in their transcripts; Divider cannot delete them (documented).
5. After a plain network drop (not a handover) a retried `session.paste` can duplicate the path
   in the draft (visible, harmless).
6. Files dropped on sessions of this computer are copies: an agent asked to edit "that file" edits
   the copy in the paste folder.
7. Spec 015 must keep `upload.rs` and the `{path, …}` reply shape, or migrate `paste.put` when it
   generalises the upload.
