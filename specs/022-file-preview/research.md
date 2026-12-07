# Research: File Preview (spec 022)

Owner unreachable for this pass: every choice below that the owner did not make in round 13 #7–#8 is
marked **decided by integrator-proxy** and listed again under "Decisions". Sources are at the end;
local sources are the vendored/extracted crate sources read on the dev VPS (`vendor/gpui-pre-windows`,
and a temporary extract `.dev/tmp/src021/{gpui-pre-0.3.14,gpui-base-0.11.0,gpui-component-0.11.0}`
of the crates.io packages — the exact versions the desktop builds with, gpui-kit 0.11.0 pinning
gpui-pre 0.3.14; the extract may be gone later, the same files are in the crates.io packages).

## R1 — What GPUI and gpui-kit already do for pictures, Markdown, HTML and tables

**`img()` and `ImageSource`** (`gpui-pre-0.3.14/src/elements/img.rs`): `img(source)` takes
`ImageSource::{Resource(Uri|Path|Embedded), Render(Arc<RenderImage>), Image(Arc<Image>),
Custom(Fn(&mut Window,&mut App) -> Option<Result<Arc<RenderImage>,_>>)}`. `ObjectFit` (contain,
cover, fill, scale-down, none) is on the element; the default is `Contain`. `Img::extensions()` lists
avif, jpg/jpeg, png, gif, webp, tif/tiff, tga, dds, bmp, ico, hdr, exr, pnm family, ff, qoi, svg — but
the decoders actually compiled in are the `image` 0.25 features GPUI enables: bmp, dds, exr, ff, gif,
hdr, ico, jpeg, png, pnm, qoi, tga, tiff, webp (no avif) (`gpui-pre` `Cargo.toml`). Cargo feature
unification means the desktop already ships these decoders; using them costs no binary size.

**Animation**: `RenderImage` holds `SmallVec<[Frame;1]>` with per-frame delays; `img` advances frames
by elapsed time, requests animation frames only while more than one frame exists, and shows frame 0
when `cx.reduce_motion()` (img.rs lines ~294–383). GIF decodes through `GifDecoder`, animated WebP
through `WebPDecoder::has_animation()` (`platform.rs` `decode_gif_image`/`decode_webp_image`). There is
no pause API: the element owns its frame index.

**Decoding paths and their limits**: `ImageAssetLoader` (for `Resource`) and `Image::to_image_data`
(for `Image`) call `decode_static_image` → `image::ImageReader::with_format(..).into_decoder()`, which
carries `image`'s default `Limits` (512 MiB allocation cap, no width/height cap), applies EXIF
orientation and converts RGBA → BGRA. The animated paths construct `GifDecoder`/`WebPDecoder` directly
and collect **all** frames as full-canvas RGBA buffers with no total cap: a 10,000-frame or very large
animation exhausts memory. Non-raster bytes fall through to `svg_renderer.render_single_frame`.

**SVG** (`svg_renderer.rs`): GPUI parses with `usvg 0.46` using `usvg::Options { font_resolver, ..Default }`
and rasterises with `resvg 0.46` (features text, system-fonts, raster-images). `usvg`'s default
`ImageHrefResolver::default_string_resolver` resolves `<image href>` strings as **file paths on the
machine doing the rendering** (`opts.get_abs_path(href)`, then `std::fs::read` when it exists) and
nested SVGs recursively. On Windows a `\\server\share\x.png` href makes the PC open an SMB connection
(NTLM credential leak class); on any OS it reads arbitrary local files into the picture, and a device
path can hang the loader. So **GPUI's default SVG path must not see untrusted SVGs**.

**URIs**: a `Resource::Uri` makes GPUI fetch through `cx.http_client()`: using `img("https://…")`, or
letting gpui-kit's Markdown view resolve image URLs by default, would contact the network.

**Atlas limit** (`vendor/gpui-pre-windows/src/directx_atlas.rs`): textures are at most 16,384 ×
16,384 (Direct3D 11 limit); a larger image cannot be allocated. Every animation frame is its own
atlas tile.

**gpui-kit 0.11** (`gpui-component-0.11.0/src/text/compat.rs`, `gpui-base-0.11.0/src/text/`):
- `TextView::markdown(id, text)` and **`TextView::html(id, text)`** over `TextViewState`
  (`set_text` for live updates, `scrollable`, `selectable`, `list_state()` for scrolling,
  `reveal_range` — Markdown only, in rendered-text coordinates).
- `.image_source(|uri| ImageSource)` "overrides the source of every document image, including
  embedded data URLs … the returned source is authoritative: pending or failed loads never fall back
  to the document URL" — exactly the hook needed to deny remote images and serve host images.
- `.on_link_click(f)` replaces the default (which opens the URL) and `.link(f)` can rewrite a link or
  draw it as plain text; `.link_tooltip(f)`.
- HTML is parsed by `html5ever` 0.27 into the same rich-text document model as Markdown
  (`format/html.rs`): headings, p, em/strong/del/u/code/mark, a, br, img, ul/ol/li, table/thead/tbody
  /td/th, blockquote, pre; **`style` and `script` elements are dropped** (line 683); other elements
  contribute their children's text. No CSS, no layout engine, no scripts, no forms.
- Markdown uses the `markdown` 1.0 crate (mdast with positions) and tree-sitter code highlighting
  (the 15 grammars the desktop already enables, spec 016).
- `DataTable` + `TableDelegate` (`table/`): virtualised rows, `columns_count`/`rows_count`/`column`,
  `perform_sort`, `fit_column`, column resizing, `accessibility_label`, scrollbars, stripes.

**Conclusion**: GPUI can draw everything we need, but we decode ourselves (bounded) and hand GPUI
`ImageSource::Render(Arc<RenderImage>)`; SVG goes through our own `usvg::Options`; Markdown/HTML
through `TextView` with our `image_source`, `link` and `on_link_click`; CSV through `DataTable`.

## R2 — Where decoding happens: host or client

| Work | Host (daemon) | Client (desktop) | Choice |
|---|---|---|---|
| Raster images, SVG | Would need `image`/`resvg` in the static `divider` binary (+ several MB on every host), still sends pixels | Decoders already in the desktop (R1); sends the original file (usually smaller than pixels) | **Client** |
| Thumbnails of huge images | Saves bandwidth for 30–64 MiB images | Must download the whole file | **Client** (rare case; 64 MiB cap; spec 015 throughput measured at ≈46 % of `scp` — 64 MiB ≈ 10–30 s on the owner's link) |
| PDF pages | Host renderer: binary size on every host, or `pdftoppm` (poppler) often absent; each zoom/page = round trip | Pure-Rust renderer in the desktop (R4); pages render instantly at any zoom once downloaded | **Client** |
| Markdown, HTML, CSV | Nothing to gain | Text is needed by the editor anyway | **Client** |
| Video/audio details and poster | `ffprobe`/`ffmpeg` read only the headers/one frame locally (milliseconds over a 1 GB file) | Would need the whole file (GBs) or an ffmpeg in the desktop (LGPL/GPL DLLs, tens of MB) | **Host**, optional tools |

The **only new host-side work is media probing**. It needs a protocol capability (Principle II, R15).
Bandwidth bounds come from spec 015: `fs.read` sends the file at 009 `Bulk` priority under a 1 MiB
credit window (`divider-proto::stream::{DEFAULT_WINDOW = 1 MiB, MAX_DATA = 64 KiB}`), with whole-file
hashing ≤ 16 MiB and resume via `offset` + `if_match` (spec 015 contracts/streams.md). The desktop's
`read_file(path, max)` today returns `Skipped` for binary files (`divider-client/src/files.rs`), so the
client gains a variant that returns binary bytes with progress (contracts/client-api.md).

## R3 — SVG and image safety

- **Own SVG options** (decided by integrator-proxy): a `usvg::Options` with
  `image_href_resolver = ImageHrefResolver { resolve_data: default data resolver restricted to PNG/
  JPEG/GIF/WebP (nested SVG data URLs refused), resolve_string: |_, _| None }`, `resources_dir: None`,
  GPUI's system font database (fonts on the PC are not a privacy issue: they are read by the renderer,
  never sent), `default_size` 100 × 100. `usvg` does not fetch web fonts or CSS imports. Text-only
  XML entity expansion: `roxmltree` (usvg's parser) does not expand external entities and limits
  entity depth [INFERENCE from roxmltree's documented "no DTD external entities" design; T009 has a
  billion-laughs fixture].
- `usvg 0.46` and `resvg 0.46` are already in Cargo.lock through GPUI; adding them as direct desktop
  dependencies adds no crate.
- **Bounds**: parse + render in a background task with a 5 s budget (checked between parse and
  render; a runaway render cannot be interrupted, so the result is discarded and the tab shows the
  timeout message while the task finishes on its own); output ≤ 8,192 px per side (R1 atlas limit,
  halved for memory: 8,192² × 4 B = 256 MiB).
- **Raster bounds**: `image::Limits { max_image_width: 32_768, max_image_height: 32_768, max_alloc:
  512 MiB }`, ≤ 100 megapixels per frame (checked from the header before decoding), animations
  decoded frame by frame with a running total ≤ 256 MiB (over → keep frame 0, note), then
  `imageops::resize` (Triangle) to ≤ 8,192 px on the long side when needed. EXIF orientation applied
  as GPUI does.
- **Format by content**: `image::guess_format` on the leading bytes decides the decoder; the extension
  only selects the preview kind. A `.png` that is a JPEG decodes as JPEG; a `.png` that is text →
  "Not a valid image file".

## R4 — PDF engine

| Option | Licence | Size / shipping | Quality | Verdict |
|---|---|---|---|---|
| **hayro 0.9** (LaurenzV) | Apache-2.0 OR MIT | Pure Rust, `#![forbid(unsafe_code)]`, no DLL; deps: hayro-interpret/-syntax/-font/-jpeg2000/-jbig2/-ccitt, vello_cpu 0.3, kurbo 0.13 (already locked), pic-scale, image; `embed-fonts` +240 KB for the 14 standard fonts; MSRV 1.92 | "basically expect almost any PDF that renders in Chrome or Firefox to render correctly"; 1,600+ regression PDFs from pdf.js/PDFBox; remaining work: robustness ("still many ways to trigger timeouts and OOM"), performance; docs still list encrypted files as unsupported | **Chosen** |
| pdfium-render + PDFium | MIT/Apache (binding) + BSD-3/Apache (PDFium) | Ships a `pdfium.dll` (several MB; bblanchon binaries ≈ 6 MB per platform [INFERENCE from a downstream report of 6.5 MB iOS dylibs]); loaded at run time; a second artifact in the 013 update folders and for each OS | Chrome's engine, very robust | Fallback if hayro fails the gate (T030) |
| MuPDF (`mupdf` crate) | **AGPL-3.0** or commercial | — | Excellent | **Rejected**: AGPL is incompatible with distributing an Apache-2.0 app without releasing under AGPL; `cargo deny` would fail |
| Host rendering (`pdftoppm`/poppler, or hayro in the daemon) | GPL (poppler, as a separate program is fine) | Not on most hosts / adds MB to every static host binary | Round trip per page and zoom | Rejected: worse interaction, optional tool |
| pdf.js in a web view | Apache-2.0 | Needs a web engine | — | Rejected with R5 |

**Decision (integrator-proxy)**: hayro on the client, `embed-fonts` on, behind a gate task (T030):
add the crate, `scripts/xwin.sh clippy`, measure the `divider-desktop.exe` size delta (budget ≤ 4 MiB;
over → reconsider), render a fixture set (text, scanned, vector, CJK, broken, encrypted) in a unit
test on the VPS. **Robustness plan**: one dedicated worker thread per PDF document (hayro's types are
`Rc`, not `Send`, so the parsed document lives on that thread); the UI sends page requests (page,
scale) through a channel, newest-first, dropping requests for pages no longer visible; each page
renders at ≤ 8,192 px per side; a page not finished in 10 s is marked failed in the UI (the worker
finishes it and continues; the next request waits); a panic is caught (`catch_unwind`) and fails the
page; the whole document is bounded by the 64 MiB file cap. OOM inside hayro remains a residual risk
(plan Risks). Text selection, search, outlines, links, forms: not in scope; "Open with system app"
covers them.

## R5 — HTML page view without a web view

| Option | Security | Fit | Verdict |
|---|---|---|---|
| WebView2 through `wry` in a child HWND (Windows), WKWebView/WebKitGTK elsewhere | Runs page scripts inside the app process tree; needs navigation/CSP lockdown, a custom protocol to serve host files, per-OS engines (WebKitGTK quality issues, ADR-004) | Violates **Constitution VI** ("Native rendering only — no webview") and ADR-004; GPUI cannot composite a child HWND inside its glass, so overlays and focus would break | **Rejected** |
| Temporary local HTTP server (or spec 018 forwarding) serving the HTML's folder to the system browser | The page's scripts could read every file in the served folder (e.g. `.env` next to `index.html`) and send it anywhere: a repository file would get read access to its neighbours | Faithful rendering | **Rejected** as an automatic path; spec 018 already serves running dev servers |
| **Static native render** (`TextView::html`) | No scripts, no CSS, no network (with our `image_source`/`link` hooks); html5ever is a robust parser | Readable content (reports, docs); layout-heavy pages look plain | **Chosen as the Page view** |
| Explicit "Open in browser" with a single-file copy | Runs scripts only in the browser's `file://` sandbox, which cannot read other local files (Chrome: opaque `file://` origins; Firefox: `security.fileuri.strict_origin_policy` since 68 [INFERENCE from browser docs]); linked files are absent; marked as downloaded (MOTW) | Faithful for self-contained reports (inline CSS/JS, as most generated reports are) | **Chosen as an explicit action** with a tooltip |

**Decision (integrator-proxy)**: Page = static render, labelled "Simplified page — no styles or
scripts"; Code = spec 016 editor; "Open in browser" = explicit single-file copy. First default Page,
the switch remembered app-wide (`desktop.json preview.html_view`).

## R6 — Markdown beside the editor

- The editor card's body for a Markdown document becomes a horizontal split: the 016 `Editor` and a
  `TextView` over a `TextViewState::markdown` entity; the split ratio is fixed at 50 % (resizable
  splitter not needed — a later small change can add one).
- **Live updates**: on `InputEditsEvent` (016) restart a 300 ms timer; then `set_text(rope.to_string())`.
  2,000-line documents parse in a few ms [INFERENCE: `markdown` crate is a CommonMark parser with
  linear behaviour]; the 500 ms budget leaves room. Large documents (> 1 MiB) use 600 ms.
- **Scroll sync** (approximate, editor → preview only, decided by integrator-proxy): `reveal_range`
  works in rendered-text coordinates and has no source mapping, so the preview's `list_state()` is
  scrolled to the block whose index is proportional to the editor's top line within the document's
  top-level blocks, computed from a pure mapping `source line → block index` built from the mdast
  positions of top-level nodes (the `markdown` crate is already a dependency through gpui-base). Pure
  function, unit-tested.
- Default visible, Ctrl+K V toggles (VS Code's "Open Preview to the Side" chord), persisted app-wide
  (`desktop.json preview.markdown_side`). Preview-only mode for Markdown over the editor limits (large
  view) up to 4 MiB of text.

## R7 — CSV

- **Parser**: `csv-core` 0.1 (Unlicense OR MIT, no dependencies, the state machine under `csv`)
  writes field bytes and reports field/record ends; we keep `Vec<u32>` field end offsets per record
  into one decoded `String` (no per-cell allocation; 64 MiB of text ≈ 64 MiB + offsets). RFC 4180
  quoting, doubled quotes, CR/LF/CRLF terminators, ragged rows. Rejected: `csv` (pulls serde paths we
  do not use), hand-written parser (quoting edge cases are where bugs live).
- **Encoding**: BOM → UTF-8 / UTF-16LE / UTF-16BE; else valid UTF-8 → UTF-8; else `chardetng` 1.0
  (Apache-2.0 OR MIT, Mozilla's detector used by Firefox, depends on `encoding_rs` already locked)
  with TLD hint none → e.g. `windows-1250` for a Polish Excel export; decode with `encoding_rs`.
  Menu offers UTF-8, UTF-16LE, UTF-16BE, Windows-1250, Windows-1252, ISO-8859-2 and the detected one.
- **Delimiter sniffing** (pure, tested): over the first 64 records (quote-aware, ≤ 64 KiB), for each
  candidate `,` `;` `\t` `|` count fields per record; score = number of records whose count equals
  the most common count (> 1); highest score wins, ties by order `,` `;` `\t` `|`; `.tsv` → tab
  without sniffing; no candidate with > 1 field → comma (single column).
- **Limits**: 1,000,000 records, 1,000 columns, cell text shown ≤ 10,000 chars (copy gives all).
  Parse in a background task with a cancel flag checked every 64 KiB.
- **Sort**: stable sort of a row-index permutation; key per column parsed once: number (accepting
  `-`, `.`/`,` decimal per the detected delimiter — comma decimal only when the delimiter is `;`,
  thousands separators not parsed) before text (case-insensitive, Unicode-aware via `to_lowercase`
  compare). View only.
- `DataTable` delegate renders cells from offsets; column widths from the first 200 rows' max
  character count × the mono advance, clamped 48–480 px.

## R8 — Video and audio on the host

- **Tools**: `ffprobe` and `ffmpeg` found with spec 016's login environment (`divider-core::lsp::env`
  `LoginEnv::path()` + `lsp::discover::which_in`) — the same PATH where the owner's tools live; Windows
  hosts use the registry PATH (016) and `.exe`. Looked up once per daemon, re-checked after 60 s when
  missing. No settings (decided by integrator-proxy: one more knob is not needed until asked).
- **Details**: `ffprobe -v error -hide_banner -protocol_whitelist file -print_format json
  -show_format -show_streams -i file:<path>` — `file:` makes a path containing `:` or starting with
  `-` unambiguous; `-protocol_whitelist file` stops a container from making ffmpeg open network URLs
  (HLS/DASH manifests, `concat` lists). JSON parsed into `MediaInfo` (data-model.md); first video
  stream (excluding `disposition.attached_pic`), first audio stream, counts of others; tags `title`,
  `artist`, `album` (case-insensitive keys), each ≤ 200 chars.
- **Poster**: only when a video stream (or attached picture) exists: `ffmpeg -v error -nostdin
  -protocol_whitelist file -ss <t> -i file:<path> -map 0:v:0 -frames:v 1 -vf
  "scale='min(640,iw)':-2" -f image2pipe -c:v png -` with `t` = min(10 % of duration, 10 s), 0 for
  attached pictures and unknown durations; output ≤ 2 MiB.
- **Process hygiene** (as 017's git and 016's servers): cleared environment except PATH/HOME/
  SystemRoot/TEMP, `LC_ALL=C`; stdin null; stdout capped (probe 1 MiB, poster 2 MiB), stderr first
  4 KiB kept for the message; 10 s / 15 s limits; process group kill (Unix) / job object (Windows,
  007 helper); at most 2 concurrent, 8 queued per daemon (more → `MEDIA_BUSY`).
- **Formats**: video mp4, m4v, mov, mkv, webm, avi, wmv, flv, mpg, mpeg, 3gp, ogv; audio mp3, wav,
  flac, ogg, oga, opus, m4a, aac, wma, aif, aiff. `.ts` stays TypeScript.
- **No ffmpeg**: card shows type, size, "Install ffmpeg on <host> to see details" and Play.
  Considered and rejected: a pure-Rust MP4 box parser on the host for duration/resolution without
  ffmpeg (covers only MP4/MOV, no poster, more code than value).
- **Audio** (decided by integrator-proxy): identical card, cover art = attached picture via the same
  poster command. No in-app playback (a GPUI audio stack would add `cpal`/codecs, against Principle III).

## R9 — Size caps and streaming

| What | Cap | Why |
|---|---|---|
| Image, PDF, CSV file | 64 MiB | spec 016 `READ_MAX`; whole file in memory once |
| Decoded image | 100 MP/frame, 512 MiB alloc, animation 256 MiB, shown ≤ 8,192 px | R1 atlas, R3 |
| SVG output | 8,192 px/side, 5 s | R3 |
| Images inside Markdown/HTML | 50 per document, 16 MiB each, `data:` ≤ 4 MiB | bounded fan-out over SSH |
| Markdown/HTML rendered text | 4 MiB | `TextView` parses the whole text |
| CSV | 1,000,000 rows, 1,000 cols, 10,000 chars/cell shown | DataTable memory and widths |
| PDF page bitmap | 8,192 px/side, 10 s/page | R4 |
| Media poster | 640 px wide, 2 MiB PNG | card size |
| Play / Open with system app | 4 GiB per file, cache 2 GiB LRU, 7 days | R10 |

Loading uses one `fs.read` stream per preview with progress (bytes/size from the header); closing the
tab cancels it (009 CANCEL). No range reads: every preview needs the whole file.

## R10 — Client cache and opening with system apps

- **Cache folder** (decided by integrator-proxy): `%TEMP%\Divider\open\` (macOS/Linux:
  `$TMPDIR/Divider/open/`), next to spec 015's `drag\`. Entry = folder `<16 hex>` of
  SHA-256(`host \0 path \0 size \0 mtime_ms`) — the version from `fs.stat`, whose `Entry` has no
  etag — holding the file under its safe local name (015's `local_name_for`) and 015's partial file
  while downloading. Last use = folder mtime touched on use. Sweep at app start and after each
  completed download: remove entries older than 7 days, then least recently used until ≤ 2 GiB,
  keeping running downloads and the entry just made (a 3 GiB video stays until the next sweep).
- **Download**: spec 015's resumable `download_to` (offset + `if_match`) into `.part`, renamed on
  completion; a `CONFLICT` (file changed meanwhile) restarts once as 015 does.
- **Open**: `cx.open_with_system(path)` (GPUI: `ShellExecuteW` "open" on Windows, `open` on macOS,
  `xdg-open`/portal on Linux).
- **Allowlist**: only the preview kinds' extensions (R8 list, image list, `pdf`, `html`/`htm`, `svg`,
  `csv`/`tsv`, `md`/`markdown`); never programs or scripts (`exe`, `bat`, `cmd`, `ps1`, `vbs`, `js`,
  `hta`, `lnk`, `msi`, `scr`, `jar`, `reg`, …) because opening a host file with the PC's default
  handler would execute it.
- **Mark of the Web**: on Windows the copy gets an alternate data stream `:Zone.Identifier` with
  `[ZoneTransfer]\r\nZoneId=3\r\n` so SmartScreen, Office/Edge protected modes treat it as downloaded.
- **No byte cache for in-app previews** (decided by integrator-proxy): a preview re-reads the file
  when reopened; the version check would cost a round trip anyway and memory is the scarcer resource.

## R11 — Threat model summary

| Threat | Source | Mitigation |
|---|---|---|
| Decompression bomb, huge animation | any image | R3 bounds, header check before decode, background thread |
| SVG reading PC files / UNC NTLM leak / network | `<image href>`, fonts, CSS | own `usvg::Options` (resolve_string → None), no URIs to GPUI |
| Remote tracking pixels, network from previews | Markdown/HTML images | `image_source` override: only host-relative and `data:` |
| Script execution | HTML, SVG `<script>` | No engine; html5ever drops scripts; usvg ignores scripts |
| Link to dangerous scheme | Markdown/HTML/terminal | allowlist `http`, `https`, `mailto`; host files open in Divider |
| Malicious media file exploiting ffmpeg | video on host | runs on the host as the owner (same as playing it there), protocol whitelist, time/output limits, only regular files, no network protocols |
| Opening host programs on the PC | "Open with system app" | extension allowlist, MOTW |
| hayro crash/OOM on hostile PDF | PDF | worker thread, catch_unwind, page timeouts, 64 MiB cap; OOM residual |
| Path traversal in relative links/images | Markdown/HTML | lexical normalisation; daemon validates every path (015) |

## R12 — Accessibility

- Image: the image element has an accessible label "<name>, <w> × <h> px, <format>"; zoom controls
  are buttons with names and shortcuts in tooltips; the zoom value is text in the path bar.
- Animation: stop/resume (WCAG 2.2.2 Pause, Stop, Hide for motion lasting > 5 s); reduce motion starts
  stopped (GPUI shows frame 0 under reduce motion already).
- PDF: page images labelled "Page N of M"; the path bar's page text updates; keyboard paging.
- CSV: `DataTable::accessibility_label("<name>, R rows, C columns")`; header/cell text exposed by
  gpui-kit; keyboard cell navigation.
- Markdown/HTML: `TextView` text is real text (selectable, copyable).
- Colours from DESIGN.md; checkerboard uses two neutral greys at low contrast (not status colours);
  media details are words, never colour alone.

## R13 — Terminal `file://` links

Today `TerminalState::on_mouse_down` hands every openable link to `cx.open_url` (terminal/state.rs),
so `file:///home/u/x.png` printed on a VPS opens a non-existent path on the PC. The change: for
`file://` with an empty authority, `localhost`, or the session host's name, decode the path with the
same decoder as the OSC 7 cwd (`terminal/core.rs reported_cwd`, drive letters included) and emit an
"open host file" event handled by the workspace through spec 016's `open`. Other authorities → a
notification "Link points to another machine (<name>)". `http(s)`/`mailto` unchanged.

## R14 — Where previews live in the UI

Spec 016's editor card already chooses a body per document (`Body::{Loading, Editor, Large, Summary,
Failed}`, `ui/editor.rs`) after `read_file`, and its tabs, preview tab, path bar, watch set and
`DownloadTo` event are what previews need. Previews become new bodies (`Body::Preview(Entity<…>)`)
and, for text kinds, a view switch over the existing `Body::Editor`. Alternative rejected: a separate
"viewer card" (duplicates tab/watch/open logic and breaks "one tab per file").

## R15 — Protocol shape

New capability `media` (requires `streams` and `files`), stream kind `media.probe` (daemon → client):
JSON header line with `MediaInfo`, then optionally a poster line + PNG bytes, then END (contracts/
media-stream.md). A stream rather than an RPC because the poster is binary (up to 2 MiB) and must not
sit in the JSON control channel; the shape mirrors `fs.read`. Codes 140–144 (`MEDIA_UNSUPPORTED`,
`MEDIA_NO_TOOL`, `MEDIA_PROBE_FAILED`, `MEDIA_TIMEOUT`, `MEDIA_BUSY`), 145–149 reserved. The stream
kind is registered daemon-wide (009) and refused with `MEDIA_UNSUPPORTED` when the connection did not
negotiate `media`. Relays and host links do not forward it (as `fs.*`).

## R16 — Verification reality

The desktop cannot be built for Linux nor run on the VPS; verification is `scripts/xwin.sh clippy`
plus unit tests of every pure module with `cargo test -p divider-desktop --no-default-features`
(spec 016's convention), daemon/client/proto tests on Linux (the media stream with a fake ffprobe/
ffmpeg script on PATH, and a real ffmpeg test marked `#[ignore]` when installed), and the owner's
quickstart on Windows. New pure crates (`csv-core`, `chardetng`, `hayro`, `usvg`/`resvg`) are
non-optional desktop dependencies so their logic is tested on Linux.

## Decisions (decided by integrator-proxy, owner unreachable)

1. Previews are editor-card tabs (R14), not a new card type.
2. Image formats: PNG, JPEG, GIF, WebP, SVG, ICO + BMP, TIFF (decoders already shipped); no AVIF/HEIC.
3. Decode on the client with explicit bounds; GPUI's own loaders are not used for untrusted bytes (R1, R3).
4. SVG through our own `usvg` options with every external reference refused.
5. Markdown: side-by-side by default, Ctrl+K V toggle persisted, live from the buffer, approximate one-way scroll sync (R6).
6. HTML: static native "Simplified page" by default, Code switch persisted; no web view. "Open in browser" was a single-file copy; **superseded by the owner** (round 13 follow-up): a static server on the host through a forwarded port (R17), the copy kept only as the fallback for older hosts.
7. PDF: hayro on the client behind a size/quality gate; pdfium-render as the named fallback; MuPDF rejected (AGPL) (R4).
8. Video and audio: host ffprobe/ffmpeg found on the login PATH; graceful degradation without them; same card for audio with cover art; no in-app playback (R8).
9. Play / Open with system app: resumable download into `%TEMP%\Divider\open\`, 2 GiB LRU + 7 days, MOTW, extension allowlist (R10); Play ≤ 4 GiB with a confirmation above 500 MB (owner).
10. Remote content is never fetched by previews, **except** web images in the Markdown preview, which always load (owner, R18); links act on click with an allowlist (R11).
11. CSV: csv-core + chardetng; sniffed delimiter; header toggle; view-only sort; limits (R7).
12. Previews follow host changes like editor documents.
13. Terminal `file://` links open in Divider on the session's host (R13).
14. No TUI/CLI changes; no byte cache for in-app previews; no media settings.
15. Capability `media`, stream `media.probe`, codes 140–144 (R15); ADR-033.

## R17 — "Open in browser" through a static server on the host (owner, round 13 follow-up)

The owner chose a faithful page over R5's single-file copy: CSS, scripts and relative paths must
work. The shape follows the owner's words (server on the host, 127.0.0.1, the file's folder, a
spec 018 forwarded port); the rest is decided by integrator-proxy, conservatively:

- **Protocol**: capability `serve` (needs `streams` and `ports`), RPCs `serve.start {path}` →
  `{id, port, url_path}` and `serve.stop {id}`; codes 145 `SERVE_UNSUPPORTED` (client-side) and 146
  `SERVE_LIMIT`; 147–149 reserved. `path` follows 015's rules and must be a regular `.html`/`.htm`/
  `.xhtml` file (else `WRONG_KIND`).
- **Server** (`divider-core::serve`, hyper 1 http1, already a core dependency): binds `127.0.0.1:0`
  only (never a wildcard or another address); every URL is `/<32 hex random token>/<path below the
  folder>`; anything else → 404. `Host` must name `127.0.0.1`, `localhost` or `[::1]` (any port), else
  403 (DNS rebinding). GET and HEAD only (405). Each path segment is percent-decoded and refused when
  empty, `.`/`..`, hidden (leading `.`: `.env`, `.git`), or holding `/`, `\`, `:` or NUL; the joined path
  is canonicalised and must stay under the canonical folder (symbolic links leaving it → 404); only
  regular files are served — folders get 404 (no listing, no index file). Responses carry
  `Content-Type` from a small extension table, `X-Content-Type-Options: nosniff`, `Cache-Control:
  no-store`, `Referrer-Policy: no-referrer`; files are streamed in 64 KiB chunks.
- **Reuse and limits**: one server per (connection, folder) — a second `serve.start` for the same
  folder on the same connection returns the running one; at most 4 per connection and 16 per
  daemon (`SERVE_LIMIT`).
- **Lifetime**: stopped by `serve.stop` (the desktop sends it when the tab or card closes), after
  15 minutes without a request (idle), when the connection that started it ends (disconnect,
  handover, app exit), and with the daemon. Nothing goes into the handover state.
- **Port forwarding**: spec 018's `port.connect` refuses ports only Divider listens on; a served
  port is registered with the port service while its server lives and is dialled at `127.0.0.1`
  only. The desktop forwards it with the host's `Forwarder` (manual forward, visible in the Ports
  view) and opens `http://127.0.0.1:<local>/<token>/<name>`; closing the tab stops the forward.
- **Residual risk (stated in the tooltip)**: the page's scripts run in the browser and can read the
  other (non-hidden) files of that folder and send them anywhere; another local user of the host
  cannot guess the token. Hosts without `serve` (older daemons): the R5 single-file copy.

## R18 — Web images in the Markdown preview (owner, round 13 follow-up)

The owner wants web images (README badges, screenshots on GitHub) to always load; there is no
click-to-load gate. Decided by integrator-proxy: the **PC** fetches them (as a browser or VS Code
does; the host may have no outbound network), with `ureq` 3 (rustls, already in Cargo.lock through
`ghostty-vt-sys`'s build script) under the `gui` feature: `http`/`https` only, 10 s timeout, ≤ 5
redirects, no cookies, no credentials (URLs with user info refused), body ≤ 16 MiB, counted in the
50-image budget, decoded by the same bounded decoder (SVG badges through the safe `usvg` options).
The simplified HTML page keeps web images as alt text (the owner named Markdown only).

## Decisions taken during implementation

(Owner reachable only through the integrator; each item decided conservatively.)

1. Re-check after merging main (specs 009–020, ADR-034 panes): the editor card's `Body`, the
   `fs.read` client path, `keys.rs`/`settings.rs`, terminal links and the port service match the
   assumptions; the dock tab × (ADR-034) closes editor tabs through `Panel::on_removed`, so a
   tab's preview resources (loads, downloads, HTML servers) are released on drop of its document.
2. **Web pictures on the PC, Markdown only** (R18): fetched with `ureq` by the desktop under the R18
   caps (URLs with user info refused, `http`/`https`, 10 s, ≤ 5 redirects, ≤ 16 MiB), inside the
   50-picture budget and the same bounded decoder (SVG badges through the safe `usvg` options). The
   simplified HTML page keeps web pictures as alt text. Residual risk: a document can make the PC
   send GET requests to addresses it names (the owner chose "always load").
3. **`serve` is its own capability**; "Open in browser" falls back to the R5 single-file copy when the
   host lacks `serve` *or* the window has no port forwarder for it. A second click reuses the tab's
   server and forward; the forward is a manual one (visible in the Ports view, not saved).
4. **`media.probe` is not refused per connection**: the stream handler cannot see a connection's
   negotiated capabilities, and an older client never opens the stream; the client refuses with
   `MEDIA_UNSUPPORTED` itself.
5. **HTML attack test without `html5ever`** (T022): the `src`/`href` values a parser would extract
   are listed by hand in the test, so no new dev-dependency.
6. **Large text files**: Markdown/HTML/SVG over the editor limits but ≤ 4 MiB keep the view switch
   with Code = 016's read-only large view (Preview/Page/Image selected by default); Side by side is
   not offered for them.
7. **CSV Code side**: 016's editor exists only when the bytes are within `EDIT_MAX_BYTES`; the table
   always decodes the file's bytes itself. A read-only (lossy) buffer never feeds the table; a
   change on disk re-reads the bytes for the table, owner edits feed it after the pause.
8. **Preview-only bodies** (image, PDF, media, CSV over the editor limits) have no `DocModel`: a
   change on disk reloads the view; "Deleted on disk" and "Could not reload: …" appear in 016's bar
   style with Reload. A read refused as `FS_CONFLICT` shows "Changed while reading"; 016's failure
   body gained a Reload button for it.
9. **Terminal `file://` links**: the session host's names are its host id, its label, the part after
   `@`, and for "This computer" `COMPUTERNAME`/`HOSTNAME`. A `/X:/…` path loses its first slash on
   every host (the pane does not know the daemon's platform, and only a Windows drive looks like
   that).
10. **Media card**: re-probes on every `fs.changed` and rescan (which also covers "once after a
    reconnect"); Play shows its progress in the card, the > 500 MB question uses 016's dialog.
11. **Polling instead of wakers**: the PDF worker's pages and copy progress are read by the UI on a
    timer (PDF 30 ms while pages are pending, 250 ms idle; copies 200 ms).
12. **Buttons with symbols** (`−`, `+`, `1:1`) carry accessible names ("Zoom out", …) and the view
    switch segments "View: Page" etc. (`Button::accessibility_label`).
13. **Preview cache sweep** at start runs on a plain thread, for normal windows only (not `--demo`
    or `--bench`).
14. **T023 size gate — over budget, not switched**: Windows release `divider-desktop.exe` (thin LTO,
    `codegen-units = 1`, xwin) is 70,900,224 bytes with `hayro` 0.9 + `embed-fonts` and 64,857,600
    bytes with `hayro` removed (PDF worker stubbed for the measurement only): **+6,042,624 bytes
    (5.76 MiB)**, over the 4 MiB budget. Owner decision (2026-12-07): keep `hayro` — `pdfium` needs
    a DLL of similar size and an extra shipped file.

## Sources

- GPUI 0.3.14 (gpui-pre): `src/elements/img.rs`, `src/platform.rs` (Image, decoders), `src/svg_renderer.rs`, `src/elements/image_cache.rs`, `Cargo.toml` (image/resvg/usvg features) — local extract `.dev/tmp/src021/gpui-pre-0.3.14/`.
- Vendored Windows backend: `vendor/gpui-pre-windows/src/directx_atlas.rs` (16,384 px texture limit); D3D11 limits: https://learn.microsoft.com/en-us/windows/win32/direct3d11/overviews-direct3d-11-resources-limits
- gpui-kit 0.11: `gpui-component-0.11.0/src/text/compat.rs`, `src/table/`; `gpui-base-0.11.0/src/text/{text_view.rs,state.rs,format/html.rs}`; skill `.claude/skills/gpui-kit` (Coding Guides: async work, lists/tables, testing); https://gpui-kit.com/component/data-table.md
- usvg 0.46 image href resolution (default string resolver reads files): https://docs.rs/crate/usvg/0.46.0/source/src/parser/image.rs ; `Options`: https://docs.rs/usvg/0.46.0/usvg/struct.Options.html
- image 0.25 limits: https://docs.rs/image/0.25/image/struct.Limits.html
- hayro: https://github.com/LaurenzV/hayro (README: development state, crates), https://docs.rs/hayro/latest/src/hayro/lib.rs.html (limitations), https://docs.rs/hayro-interpret/latest/hayro_interpret/ (`embed-fonts` ≈ 240 KB), https://crates.io/crates/hayro (0.9.0, Apache-2.0 OR MIT, MSRV 1.92, dependencies)
- PDFium binaries: https://github.com/bblanchon/pdfium-binaries ; pdfium-render: https://crates.io/crates/pdfium-render ; binary size note: https://github.com/bettongia/pdfium/blob/main/docs/spec/01_binary_distribution.md
- MuPDF licensing (AGPL or commercial): https://mupdf.com/licensing/
- wry / WebView2: https://github.com/tauri-apps/wry ; Constitution VI (`.specify/memory/constitution.md`), ADR-004
- Chrome `file://` origin isolation: https://chromium.googlesource.com/chromium/src/+/main/docs/security/faq.md ; Firefox strict file origin: https://www.mozilla.org/en-US/security/advisories/mfsa2019-21/
- csv-core: https://crates.io/crates/csv-core ; RFC 4180: https://www.rfc-editor.org/rfc/rfc4180
- chardetng 1.0 (Apache-2.0 OR MIT): https://github.com/hsivonen/chardetng ; encoding_rs: https://docs.rs/encoding_rs
- ffprobe: https://ffmpeg.org/ffprobe.html ; protocol whitelist: https://ffmpeg.org/ffmpeg-protocols.html ; image2pipe: https://ffmpeg.org/ffmpeg-formats.html#image2-1
- Mark of the Web (`Zone.Identifier`): https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-fscc/6e3f7352-d11c-4d76-8c39-2516a9df36e8
- NTLM leak via UNC paths (class of issue, e.g. CVE-2023-23397): https://msrc.microsoft.com/update-guide/vulnerability/CVE-2023-23397
- WCAG 2.2 SC 2.2.2 Pause, Stop, Hide: https://www.w3.org/WAI/WCAG22/Understanding/pause-stop-hide
- Divider specs: 009 streams, 015 contracts/streams.md + client-api.md + research (throughput), 016 contracts/desktop.md "Opening files", `crates/divider-desktop/src/ui/editor.rs` (`Body`, `READ_MAX`), `crates/divider-client/src/files.rs` (`read_file`), `crates/divider-desktop/src/terminal/{links.rs,state.rs,core.rs}`, `crates/divider-core/src/lsp/{env.rs,discover.rs}`.
