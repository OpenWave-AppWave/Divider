# Implementation Plan: File Preview

**Branch**: `022-file-preview` | **Date**: 2026-12-06 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/022-file-preview/spec.md`

## Summary

Spec 016's editor card learns to show non-text files and rendered text. Opening a file picks a
**preview kind** from its name and leading bytes; the editor card gives it a new body: an image view
(our bounded decoder → `RenderImage`, fit / zoom 1–3,200 % / pan, animation with stop, checkerboard,
SVG through our own `usvg` options that refuse every external reference), a Markdown split (016
editor + gpui-kit `TextView::markdown` fed from the buffer, approximate scroll sync, Ctrl+K V), an HTML
Page / Code switch (`TextView::html` static render, no scripts/styles/remote content, explicit
single-file "Open in browser"), a CSV table (`csv-core` + `chardetng`, sniffed delimiter, gpui-kit
`DataTable`, view-only sort), a PDF view (pure-Rust `hayro` on a worker thread, lazy pages, fit /
zoom, go to page) and a media card (poster + details + Play). The only host work is media probing:
a new capability `media` with a 009 stream kind `media.probe` running the host's `ffprobe`/`ffmpeg`
(found on the owner's login PATH like 016's language servers) with protocol whitelist, time and
output limits; hosts without the tools degrade to type + size. Play and "Open with system app"
download through 015's resumable download into a 2 GiB / 7-day preview cache in `%TEMP%\Divider\open\`
(Mark of the Web on Windows, extension allowlist) and open the copy with the system app. Markdown/HTML
images resolve only to the same host (relative paths) or `data:`; links act on click with an
allowlist; terminal `file://` links open host files in Divider. All decisions live in pure modules
under `divider-desktop/src/preview/` tested on Linux; views compile under `scripts/xwin.sh clippy`.
Codes 140–144 (145–149 reserved), ADR-033.

## Technical Context

**Language/Version**: Rust stable ≥ 1.96 (edition 2024)

**Primary Dependencies**: existing — tokio, serde/serde_json, gpui-kit 0.11 (`img`, `RenderImage`,
`TextView` markdown/html with `image_source`/`link`/`on_link_click`, `DataTable`, buttons, menus,
notifications), `image` 0.25 (desktop, already a dependency), 015 `files` client/daemon modules
(`fs.read`, `download_to`, path validation), 016 editor card and `lsp::env`/`lsp::discover` (login
PATH), 007 job-object helper, `encoding_rs` (locked).
**Already in Cargo.lock, new to the desktop**: `usvg` 0.46, `resvg` 0.46 (GPUI's versions), `image`
features `gif`, `jpeg`, `webp`, `ico` (compiled already through GPUI; declared so pure tests build
them without `gui`). **New crates**: `csv-core` 0.1 (Unlicense OR MIT), `chardetng` 1.0 (Apache-2.0
OR MIT), `hayro` 0.9 with `embed-fonts` (Apache-2.0 OR MIT; pulls `hayro-*`, `vello_cpu` 0.3,
`pic-scale`, `fearless_simd`; `kurbo` 0.13 locked). Justification: research R4, R7; Complexity
Tracking. No daemon dependency.

**Storage**: desktop — `desktop.json` `preview.markdown_side` (bool, true), `preview.html_view`
("page" | "code", "page"); preview cache `%TEMP%\Divider\open\<16 hex>\<name>` (2 GiB LRU, 7 days).
Host — none (no state, nothing in the handover state).

**Testing**: proto (serde round trips of `MediaParams`/`MediaInfo`/poster header, capability and
codes); core (ffprobe JSON → `MediaInfo` parser on recorded outputs of mp4/webm/mkv/mp3-with-cover/
wav/broken, tool discovery with a fake PATH, the `media.probe` stream in-process with fake
`ffprobe`/`ffmpeg` shell scripts: details, poster, no tool, timeout kill, busy, cancel, path rules;
real ffmpeg `#[ignore]`); client (stream parsing, `read_bytes` with progress); desktop pure logic
with `--no-default-features` (kind classification, bounded image decode with hostile fixtures, SVG
options refuse file/UNC/http hrefs, zoom math, Markdown block map, link/image resolution, CSV
encoding/sniffing/parsing/sort, PDF layout and request queue, hayro fixture render, media labels,
cache naming/sweep/allowlist, terminal file-link routing, settings); `scripts/xwin.sh clippy` for all
views and the Windows MOTW writer; owner steps in quickstart.md.

**Target Platform**: desktop Windows 11 (primary), macOS, Linux; hosts Linux x86_64/aarch64, macOS,
Windows 11; TUI/CLI unchanged.

**Project Type**: Rust workspace (proto, core, client, desktop).

**Performance Goals**: SC-001 (5 MB PNG ≤ 2 s at 100 ms RTT), SC-002 (zoom/pan 8,192² within 8.3 ms),
SC-003 (Markdown ≤ 500 ms after typing pause), SC-004 (500k-row CSV ≤ 5 s after download), SC-006
(media details ≤ 3 s), SC-008 (PDF first page ≤ 3 s, next ≤ 1 s).

**Constraints**: no network and no PC file reads from previews (FR-034); every decoder bounded and off
the window thread (FR-004); no web view (Constitution VI); the client never composes host paths except
015's `join_remote` and the new lexical normaliser whose result the daemon validates; shared cargo
target dir (no parallel builds).

**Scale/Scope**: files ≤ 64 MiB in preview; ≤ 50 images per Markdown/HTML document; ≤ 2 concurrent
media probes per host; cache ≤ 2 GiB; tens of open previews per window.

## Constitution Check

| Principle | Gate | Status |
|---|---|---|
| I. Server owns the workspace | Files stay on the host and are read through 015; media details come from the host's own tools; local copies exist only for Play / Open with system app, in a temporary cache, marked as downloaded | ✅ |
| II. One protocol | Capability `media`, stream kind `media.probe`, codes 140–144 in `divider-proto`; additive (older clients/daemons unaffected); file bytes keep using `fs.read` | ✅ |
| III. Smallest complete change | No new card type, no web view, no in-app player, no host image/PDF rendering, no preview byte cache, no settings for tools; reuse of GPUI decoders, gpui-kit `TextView`/`DataTable`, 015 downloads, 016 login PATH; three new crates each replacing hand-written parsers/renderers (Complexity Tracking) | ✅ |
| IV. Agent-agnostic, standards-first | Formats are standards (CommonMark, HTML, RFC 4180, PDF); agents unaffected; no CLI addition | ✅ |
| V. Test what can break | Parsers (ffprobe JSON, CSV, encodings, delimiters, links, file URLs), security (SVG href refusal, image bounds, allowlist, scheme allowlist), concurrency (probe limits, cancel, PDF request queue), persistence (cache sweep) tested; UI logic outside GPUI | ✅ |
| VI. Lightweight by design | Native rendering only (GPUI); decoding off the window thread; only visible PDF pages rendered; media probing on demand, bounded; binary growth measured at the hayro gate (≤ 4 MiB) | ✅ |
| VII. Every machine is a host | Windows hosts: `.exe` tools via 016's registry PATH and 007 job objects (one place: `core::media`); Windows PCs: MOTW and safe names in one place (`preview::cache`); drive-letter `file://` links decoded by the existing OSC 7 decoder | ✅ |

Re-checked after design: no change. AGENTS.md "ask the owner ≥ 3 questions": round 13 #7–#8 answered
scope and the video approach; the remaining choices are in spec Clarifications and research
"Decisions", decided by integrator-proxy.

## Project Structure

### Documentation (this feature)

```text
specs/022-file-preview/
├── spec.md, plan.md, research.md, data-model.md, quickstart.md, tasks.md, analysis.md
├── checklists/requirements.md
└── contracts/ protocol.md, media-stream.md, client-api.md, desktop.md
```

### Source Code (repository root)

```text
crates/divider-proto/src/
├── media.rs               # NEW: STREAM_MEDIA_PROBE, MediaParams, MediaInfo, VideoStream, AudioStream, PosterHeader, limits
├── rpc.rs                 # capability::MEDIA, codes 140–144 (code::MEDIA_*)
└── lib.rs                 # pub mod media
crates/divider-core/src/
├── media.rs               # NEW: tool lookup (lsp::env + lsp::discover), ffprobe JSON → MediaInfo, poster, process limits, stream opener, semaphore
├── server.rs              # capability `media` (requires streams+files), register `media.probe`
└── relay.rs / hostlink    # unchanged rule: media.* not forwarded (assert in tests)
crates/divider-client/src/
├── media.rs               # NEW: Client::media_probe(path, poster) → MediaProbe {info, poster}
└── files.rs               # read_bytes(path, max, progress): binary allowed
crates/divider-desktop/src/
├── preview/mod.rs         # NEW (pure): PreviewKind, kind_for(name, head), limits, ViewChoice
├── preview/image.rs       # NEW (pure): bounded decode → Picture {frames, delays, size, shown_size, note}
├── preview/svg.rs         # NEW (pure): safe usvg::Options, render at scale with bounds
├── preview/zoom.rs        # NEW (pure): fit, steps, anchor zoom, pan clamp, actual-size with scale factor
├── preview/links.rs       # NEW (pure): resolve image src / link href (relative, data:, schemes), normalise
├── preview/markdown.rs    # NEW (pure): top-level block map for scroll sync, debounce intervals
├── preview/csv.rs         # NEW (pure): encoding detect/decode, delimiter sniff, parse to offsets, sort, limits
├── preview/pdf.rs         # NEW (pure + worker): page layout, visible range, request queue, hayro worker thread
├── preview/media.rs       # NEW (pure): labels (duration, codecs, channels, sizes), card model from MediaProbe
├── preview/cache.rs       # NEW (pure + fs): cache key/path, safe names, sweep, allowlist, MOTW writer (Windows)
├── settings.rs            # preview.markdown_side, preview.html_view
├── keys.rs                # PREVIEW key context table (zoom, fit, actual, stop, pages, go to page), Ctrl+K V in Editor
├── terminal/links.rs      # host_file(url, host_names) → HostFile | OtherMachine | NotFile (pure)
├── terminal/state.rs      # Ctrl+click on file:// → event instead of open_url
├── ui/editor.rs           # Body::Preview, view choice in load(), view switch, path bar facts, Open with system app
├── ui/preview.rs          # NEW: ImageView, MediaCard, shared toolbar, messages
├── ui/preview_text.rs     # NEW: Markdown split / HTML page (TextView + image_source/link/on_link_click), image loader
├── ui/preview_table.rs    # NEW: CSV TableDelegate + path-bar menus
├── ui/preview_pdf.rs      # NEW: PdfView (pages list, worker bridge)
├── ui/workspace.rs        # open host file from terminal link; cache sweep at start
└── Cargo.toml             # usvg, resvg, csv-core, chardetng, hayro; image features
docs/decisions.md          # ADR-033
```

**Structure Decision**: one new desktop module `preview/` for all rules (pure, Linux-tested) next to
016's `editor/` and 015's `files/`; GPUI views in `ui/preview*.rs`; the editor card hosts them as
bodies so tabs, watching, path bar and open flow stay single-sourced. Host-side code is one module
`core::media`; protocol types in `proto::media`. No new crate.

## Complexity Tracking

| Item | Why needed | Simpler alternative rejected because |
|---|---|---|
| Own bounded image decoding instead of GPUI's loader | GPUI's animated decode has no total cap; its SVG path reads local/UNC files (research R1/R3) | GPUI's `img(bytes)`: a hostile GIF or SVG can exhaust memory or leak NTLM credentials |
| `hayro` (new, ~10 crates) | PDF is required (round 13 #7); pure Rust, no DLL, permissive licence | pdfium (DLL per OS, update packaging), MuPDF (AGPL), host rendering (tools absent, round trips) |
| `csv-core` (new) | RFC 4180 quoting with embedded newlines, streaming offsets without per-cell allocation | Hand parser (edge cases), `csv` (heavier, serde) |
| `chardetng` (new) | Polish Excel exports are Windows-1250, not UTF-8 | Assume UTF-8 (mojibake for the owner's likely files), hand heuristics (worse than Firefox's detector) |
| Capability `media` + stream kind | Details and poster need the file's bytes on the host; binary poster must not travel in JSON control frames | Download GBs to probe locally; ship ffmpeg in the desktop (tens of MB, LGPL/GPL DLLs) |
| Preview cache with sweep | Play and Open with system app need a local file that a player can open; repeated plays should not re-download | Ask for a folder every time ("Download to…"): what the owner complained about |

## Risks

1. **hayro robustness and size** (README: timeouts/OOM still possible; size unknown): gate T030
   measures size and renders fixtures; worker thread + page timeout + catch_unwind contain hangs and
   panics, OOM is residual; fallback pdfium-render named in research R4.
2. **gpui-kit `TextView` gaps**: `reveal_range` is rendered-text based (scroll sync is approximate by
   design), HTML subset is limited (plain pages for CSS-heavy HTML: labelled "Simplified page"); image
   loading through `ImageSource::Custom` polled per frame — verified first in T020.
3. **Large images and atlas**: frames ≤ 8,192 px per side; very large animations show their first
   frame only; GPUI samples bilinearly (pixel art at high zoom is blurred) — accepted, noted.
4. **ffprobe/ffmpeg absence** on most VPS hosts: the card degrades to type + size with an install hint;
   Play unaffected.
5. **ffmpeg parsing untrusted media on the host**: runs as the owner (as playing the file there
   would), protocol whitelist, time/output limits; residual risk equals any media tool use on the host.
6. **Sibling branches change shared files** (`rpc.rs` capabilities/codes, `server.rs`, desktop
   `editor.rs`, `workspace.rs`, `keys.rs`, `settings.rs`, terminal `state.rs`; spec 021 window work and
   the round-13 panes fix touch `workspace.rs`/`keys.rs`): additive edits, rebase before implementing.
   ADR numbering: ADR-031 (020) and ADR-032 (021) live on sibling branches; this branch adds ADR-033
   after the last ADR present here.
7. **Memory**: several 64 MiB previews at once (bytes + decoded pixels) can use hundreds of MB; tabs
   free their data on close; no cache of decoded data.
8. **Verification gap**: the desktop cannot run on the VPS; every view is checked only by xwin clippy
   until the owner runs quickstart.md on Windows.
