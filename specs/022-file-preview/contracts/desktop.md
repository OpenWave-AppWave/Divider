# Contract: Desktop (previews in the editor card)

Extends spec 016 `contracts/desktop.md` ("Opening files", "Editor card", path bar, summary) and
spec 008/DESIGN.md (glass, type, colour rules). Pure rules: `crates/divider-desktop/src/preview/`
(data-model.md); views: `ui/preview*.rs`; host: contracts/media-stream.md.

## Opening files (016 step 4 replaced)

`editor::open(OpenRequest)` keeps 016's steps 1–3 (focus existing tab, target card, preview/pinned
tab). Step 4 becomes:

1. `kind_for_name(name)`:

   | Extensions (case-insensitive) | Kind |
   |---|---|
   | png, jpg, jpeg, jpe, gif, webp, bmp, dib, tif, tiff, ico | Image |
   | svg | Svg (text) |
   | md, markdown, mdown, mkd | Markdown (text) |
   | html, htm, xhtml | Html (text) |
   | csv, tsv | Csv |
   | pdf | Pdf |
   | mp4, m4v, mov, mkv, webm, avi, wmv, flv, mpg, mpeg, 3gp, ogv | Video |
   | mp3, wav, flac, ogg, oga, opus, m4a, aac, wma, aif, aiff | Audio |
   | anything else | none → 016 rules unchanged |

2. **Video / Audio**: no file read; the media card opens at once (below).
3. **Image / Pdf / Csv**: `read_bytes(path, 64 MiB, progress)`; > 64 MiB → 016 Summary ("Too large to
   preview · 120 MB") with "Download to…" and "Open with system app". Bytes → `confirm(kind, head)`:
   Image may switch format by magic; `NotValid{text}` → message "Not a valid <PNG image | PDF file>"
   with "Open as text" (text only; opens 016's editor body for this tab) and "Download to…".
4. **Svg / Markdown / Html**: 016's `read_file` path (text, editor limits). Within limits → editor body
   plus the rendered view per the switch below. Over the editable limits but ≤ 4 MiB → large view
   (016) with the rendered view available as Preview (Markdown/HTML) or Image (SVG); > 4 MiB → 016
   rules. Binary-flagged SVG/HTML (NUL bytes) → 016 Summary.
5. Every preview document joins the window's watch set (016) and leaves it on close.

The load is a background task bound to the document (dropped with the tab: the `fs.read` is
cancelled). `Body::Loading` shows nothing for 300 ms, then a centred 200 px progress bar (gpui-kit
`Progress`) with "Loading 3.1 of 12.4 MB" (12 px muted).

## Path bar (016 row, right side extended)

Right side, `·`-separated, muted 12 px, then controls (gpui-kit ghost xsmall buttons with tooltips):

| Kind | Facts | Controls |
|---|---|---|
| Image | `1920 × 1080 px` · `PNG` · `2.3 MB` · `50 %` (+ `· shown reduced` / `· first frame only`) | `−` `+` `Fit` `1:1`, animation `Stop`/`Play` (animated only) |
| Svg | Image facts with intrinsic size (`24 × 24 px`) | as Image + switch `Image | Code` |
| Markdown | 016 editor facts | switch `Code | Side by side | Preview` |
| Html | 016 editor facts in Code; `Simplified page` in Page | switch `Page | Code`, `Open in browser` |
| Csv | `12,431 rows × 8 columns` · `Semicolon ▾` · `Windows-1250 ▾` · (`· cut to 1,000,000 rows`) | `First row is header` toggle, switch `Table | Code` |
| Pdf | `Page 3 of 100` · `125 %` | `−` `+` `Fit width` `Fit page`, `Go to page…` |
| Video/Audio | `1:02:03` · `412 MB` | — (Play is in the card) |

Every preview's overflow menu (`⋯`, last control): **Open with system app** (FR-030 allowlist),
**Download to…** (015), **Copy path**. The view switch is a gpui-kit button group with one selected
segment (selected = raised chip tint as 016's active tab; accessible name "View: Page", etc.).

## Image view

- Body: content surface; image centred; neutral checkerboard behind the image's rectangle only
  (8 px squares, night: raised and content tints; dawn: `#FFFFFF`/`#E9EEF6`; no warm or status colour).
- Fit (default): `fit_percent` (never above 100 % at actual size); Actual (`1:1`): one image pixel per
  device pixel; Percent: `STEPS` with `+`/`−`, Ctrl+wheel = one step anchored at the pointer
  (`zoom_at`); touchpad pinch arrives as Ctrl+wheel on Windows precision touchpads and needs nothing more.
- Pan when larger than the body: drag (cursor grab/grabbing), wheel/shift+wheel, arrow keys 40 px,
  Page keys one body height; `clamp_pan` keeps edges in view; smaller images stay centred.
- Animation: GPUI frame timing; `Stop` shows frame 0 (a single-frame `RenderImage` from the same
  frames); Space toggles; reduce motion → starts stopped with `Play` visible.
- SVG: rasterised at `effective_percent × scale_factor` (≤ 8,192 px per side), re-rendered 150 ms after
  zoom settles, previous raster shown scaled meanwhile.
- Messages (centred, 13 px text + 12 px muted second line, buttons below):
  - `Too large to preview` / `30000 × 30000 px — more than 100 megapixels` · [Download to…] [Open with system app]
  - `Not a valid PNG image` / `<decoder message>` · [Open as text] (only when the bytes are text) [Download to…]
  - `Could not draw this SVG` / `<reason or "took longer than 5 seconds">` (the Image | Code switch stays available)
- Accessible: image role with label `<name>, 1920 × 1080 px, PNG`; zoom buttons named "Zoom in",
  "Zoom out", "Fit to window", "Actual size" with shortcuts in tooltips.

## Markdown

- Side by side: the body splits 50/50 (8 px gap, hairline divider in the 016 line colour): editor left,
  `TextView` right (padding 24 px, max text width 760 px centred, selectable, scrollable).
- Preview text = editor buffer, refreshed `debounce(len)` after the last edit; first render on open.
- Scroll sync: on editor scroll, `block_for_line(map, top_line)` → preview `list_state().scroll_to(block)`
  (map rebuilt with each refresh); preview scrolling does not move the editor.
- Code = 016 editor only; Preview = `TextView` only (also the only mode for large-view Markdown ≤ 4 MiB).
- Ctrl+K V (Editor and Preview contexts) toggles Side by side ↔ Code and persists
  `preview.markdown_side`; choosing Code/Side in the switch persists it too; Preview does not.
- Images and links: section "Links and images in documents".

## HTML

- Page: `TextView::html` of the buffer (or file text), same container as the Markdown preview, with a
  one-line muted notice at the top: `Simplified page — no styles or scripts. Open in browser for the
  real page.` (the last words are a link-styled button running Open in browser).
- Code: 016 editor. The switch persists `preview.html_view`.
- Open in browser (owner, research R17): host with `serve` and `ports` → `serve_start(path)` →
  the host's `Forwarder::forward(port, Same)` → `cx.open_url("http://127.0.0.1:<local>/<token>/<name>")`;
  the tab remembers `(server id, port)` and on close sends `serve_stop` and stops the forward. Older
  host → `ensure_local` (cache) → `open_with_system`. Tooltip: `Serves this file's folder from
  <host> to your browser through a forwarded port. Scripts in the page run in your browser and can
  read the other files in this folder.` (fallback: `Copies this file to your PC and opens it in your
  browser. Scripts in it will run there; linked files are not copied.`)

## Links and images in documents (Markdown, HTML)

- `TextView::image_source(resolver)`: `resolve_image(src, doc_dir, platform)` →
  `Host(path)` → per-document loader (≤ 50 images, `read_bytes(path, 16 MiB)`, `image::decode`/`svg`
  under the same bounds) exposed as `ImageSource::Custom` returning `None` while loading, the
  `RenderImage` when ready, an error (alt text drawn) when failed or over the budget;
  `Data{..}` → decoded the same way (≤ 4 MiB); `Web(url)` (Markdown only, research R18) → fetched by
  the PC (`ureq`, ≤ 16 MiB, 10 s, ≤ 5 redirects) and decoded the same way, within the 50-image
  budget; `Blocked` (and `Web` in HTML) → error (alt text).
- `.link(f)`: `resolve_link` → `None` → drawn as plain text; else kept. `.link_tooltip`: the target
  (`Opens <path> on <host>` / the URL). `.on_link_click`: `Host(path)` → `editor::open` (Preview mode,
  same host); `External(url)` → `cx.open_url(url)`.
- Images re-load when the document's own file changes; individual image files are not watched.

## CSV

- Body: gpui-kit `DataTable` over a `TableDelegate` reading `Table::cell`; row-number column (muted,
  tabular, fixed); header row sticky (SemiBold 12 px); cells 13 px Geist Mono, one line, ellipsis,
  full text in tooltip; columns sized by `column_widths` (48–480 px), resizable; stripes off; hover
  row 4 % text tint (DESIGN selection rules).
- Keyboard: arrows move the cell selection (gpui-kit), Ctrl+C copies the cell (or selected rows as
  TSV), Ctrl+Home/End.
- Sort: header click cycles Asc → Desc → file order (sort icon in the header); `sort()` runs in the
  background for > 100,000 rows with a "Sorting…" note.
- Delimiter menu: Comma, Semicolon, Tab, Pipe (current checked); Encoding menu: detected first
  (`Windows-1250 (detected)`), then UTF-8, UTF-16 LE, UTF-16 BE, Windows-1250, Windows-1252,
  ISO-8859-2. A change re-decodes/re-parses in the background (table stays until the new one is ready).
- Header toggle off → column names `A`, `B`, … and the first row becomes data.
- Truncation note (muted, under the path bar): `Showing the first 1,000,000 rows` / `… 1,000 columns` /
  `12 long cells are cut — copy a cell for its full text`.
- Code: 016 editor when the file is within the editor limits (else the switch is absent); edits reach
  the table after `debounce(len)`; the delimiter/encoding chosen stay.
- Accessible: table label `<name>, 12,431 rows, 8 columns`.

## PDF

- Body: vertical list of pages (8 px gaps, each page on white with the card hairline), horizontally
  centred; initial zoom Fit width; scroll restores per tab on reload.
- Rendering: `visible_pages` ± 1 requested from the document's worker at `page_scale × scale_factor`
  (≤ 8,192 px); placeholders sized from the page box (raised tint, `Page 7` muted centred) until ready;
  failed page: `This page could not be drawn` (muted) in its box.
- Zoom: `−`/`+` steps 10–800 %, Ctrl+wheel anchored, `Fit width`, `Fit page`; Ctrl+0 = Fit width.
- Navigation: Page Up/Down = one page, Home/End, Ctrl+G opens a small input `Go to page (1–100)`;
  `Page N of M` in the path bar updates while scrolling.
- Open errors: `This PDF is password-protected` / `This PDF could not be opened: <reason>` with
  [Open with system app] [Download to…].
- Accessible: each page image labelled `Page N of M`; the go-to input is a labelled text field.

## Media card (video and audio)

- Body: centred column, max 720 px wide: poster (≤ 640 px wide, rounded 8, hairline) or a 96 px
  muted glyph (gpui-kit `IconName` film / music) when none; under it the file name (16 px SemiBold);
  a facts list (two columns: muted 12 px labels, 13 px values):
  - Video: Duration, Resolution (`1920 × 1080`, `· rotated 90°` when rotated), Frame rate (`29.97 fps`),
    Video (`H.264 High`), Audio (`AAC · 48 kHz · Stereo`), Container (`MP4`), Size (`412 MB`), Bit rate,
    `+2 audio tracks · 1 subtitle` when present.
  - Audio: Duration, Title, Artist, Album, Codec, Sample rate, Channels, Bit rate, Size.
  - then the primary button `Play (412 MB)` (gpui-kit primary; `Play` when cached); files over 4 GiB
    show `Download to…` (015) as the primary button instead, with the muted line `Too large to play from the cache`.
- Opening: `fs_stat` (size and modification time for Type/Size, the Play label and the 4 GiB rule)
  and, when `has_media()`, `media_probe(path, poster: true)` in parallel.
- States: Probing → skeleton lines (gpui-kit `Skeleton`, static under reduce motion); NoTool → facts
  `Type`, `Size` + muted line `Install ffmpeg on <host> to see details and a preview frame.`; Old →
  `Details need a newer Divider on <host>.`; Failed → `Details unavailable: <reason>.`; poster
  `no_tool` → glyph + `Install ffmpeg on <host> for a preview frame.`
- Play: files over 500 MB not in the cache → confirmation dialog `Download 1.2 GB to play it?`
  [Cancel] [Download and play]; cache hit → `Opening…` then idle; miss → the button becomes a progress row
  `Downloading 120 of 412 MB` + `Cancel` (ghost); completion → `open_with_system`; failure → muted
  error line + `Play` again. Closing the tab cancels.
- The card re-probes when the file changes on disk (fs.changed) and once after a reconnect.

## Open with system app

`⋯ › Open with system app` (FR-030): only when `openable_externally(name)` and size ≤ 4 GiB; runs
`ensure_local` with progress in a notification (`Copying shot.png to your PC… 40 %`, Cancel), then
`open_with_system`. Not offered otherwise (absent from the menu, not disabled).

## Changes on disk

As 016 documents: `fs.changed` → re-read in the background; success → swap content keeping
`ZoomState` (Fit stays Fit; Percent kept; pan clamped), PDF page number (clamped), CSV sort/delimiter
/encoding/header and scroll row (clamped); failure → keep the old content with the 016 bar style
message `Could not reload: <reason>` [Reload]; deleted → 016 "Deleted on disk" bar, content kept.

## Terminal `file://` links

Ctrl+click (Cmd+click) on a link: `file_link(url, names)` with the session host's names (SSH alias,
`HostName`, the daemon's `hostname`, `localhost`; "This computer" sessions: the PC's name):
`Host(path)` → workspace `open_document(OpenRequest{host: session host, path, mode: Preview})`;
`OtherMachine(name)` → notification `This link points to another machine (<name>).`; `NotFile` → 008
behaviour (`open_url` for http/https/mailto). The hover underline is unchanged.

## Keys (`Preview` key context; active when an image, PDF, table or media body has focus)

| Key (Windows/Linux) | macOS | Action |
|---|---|---|
| Ctrl+= / Ctrl++ | Cmd+= | Zoom in (image, PDF) |
| Ctrl+- | Cmd+- | Zoom out |
| Ctrl+0 | Cmd+0 | Fit (image) / Fit width (PDF) |
| Ctrl+1 | Cmd+1 | Actual size (image) |
| Space | Space | Stop / play animation |
| Arrows, Page Up/Down, Home/End | same | Pan (image) / pages (PDF) / cells (table) |
| Ctrl+G | Cmd+G | Go to page (PDF) — the 016 "Go to line" key, same meaning per view |
| Ctrl+K V | Cmd+K V | Markdown preview beside / hide (also in `Editor` context for Markdown) |
| Ctrl+C | Cmd+C | Copy cell / rows (table) |

These keys never reach terminals (different context) and do not shadow global keys (Alt+arrows,
Ctrl+Shift+…); tests in `keys.rs` assert no collision with `WORKSPACE` and the terminal's font keys
live only in the terminal context.

## Visual rules (DESIGN.md)

Previews sit on the content surface (glass at the slider's opacity); overlays and menus use overlay
glass; no warm colour anywhere in previews (red-light stays "needs you"); errors in previews are
words in text/muted colours, never error-red fills (the `×` error mark only where 016 uses it);
checkerboard and placeholders use existing neutral tints; 4 px rhythm, 8 px radius for posters/pages.
