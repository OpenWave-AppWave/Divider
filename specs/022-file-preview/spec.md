# Feature Specification: File Preview

**Feature Branch**: `022-file-preview`

**Created**: 2026-12-06

**Status**: Draft

**Input**: Integrator brief: "Spec 022 file preview. Owner round 13 #7–#8: preview files that live on a
remote host, opened from the 015 explorer, quick open, the history/changes cards and links. Images:
png, jpg, gif (animated), webp, svg, ico; zoom, fit, pixel size shown. Video: a card with a poster
frame and info (duration, resolution, codec) plus Play, which downloads the file in the background and
opens it in the system player; no in-app video player. Audio: decide conservatively (same system-player
approach plus info is a likely fit). PDF. Markdown: preview beside the editor. HTML: a page/code
switch. CSV: shown as a table. Research GPUI image support, where decoding happens (host
ffmpeg/ffprobe vs client), PDF engines with licence and size in mind, HTML page preview without a
webview, CSV encodings and delimiters, size caps, caching, security, accessibility. UI logic outside
GPUI; error codes 140–149; ADR-033; MVP order images → Markdown/CSV → HTML → PDF → video/audio."

## Context

After the first run of preview 225 on Windows the owner found no way to look at a screenshot, a plot
or a recording an agent left on the server (round 13): every non-text file opened as "Binary file ·
2.3 MB" with "Download to…" (spec 015/016). Agents produce exactly these files — screenshots from
browser tests, charts, generated PDFs and CSV reports, demo videos — and the owner wants to see them
where the work is, without downloading by hand. The files stay on the host (Principle I); the desktop
shows them. The desktop has no web engine and must not get one (Principle VI), so every preview is
drawn natively, and files written by anyone (an agent, a dependency, a cloned repository) are treated
as untrusted: a preview never runs scripts, never reaches the network and never reads the owner's own
disk because a file asked it to.

## Clarifications

### Session 2026-12-06

Owner unreachable: every answer below was **decided by integrator-proxy**, conservatively, from round
13 #7–#8, the constitution, specs 015/016/017/018 and the research in research.md (details there,
"Decisions").

- Q: Where does a preview appear — a new kind of card or inside the editor card? → A: Inside spec 016's editor card, as a tab like any file (same preview-tab / pinned-tab rules, path bar, one tab per file per window). Opening a file chooses its view from its type; nothing else about opening changes. (decided by integrator-proxy)
- Q: Which image formats? → A: PNG, JPEG, GIF (animated), WebP (animated too), SVG, ICO as asked, plus BMP and TIFF because their decoders already ship in the app. AVIF, HEIC, PSD and RAW are not previewed. (decided by integrator-proxy)
- Q: How does Markdown appear "beside the editor"? → A: A Markdown file opens in the editor with its rendered preview beside it in the same tab; one control (and Ctrl+K V) hides or shows the preview, remembered as the app-wide default for Markdown. The preview shows the unsaved text and follows the editor's scroll position approximately. (decided by integrator-proxy)
- Q: How is an HTML "page" shown without a web engine? → A: As a simplified page drawn natively: headings, paragraphs, lists, tables, links, code and images from the same host — no styles, no scripts, no forms, no remote content, labelled "Simplified page". The switch Page / Code is remembered app-wide; the first default is Page. "Open in browser" (explicit click) starts a small static web server on the host, bound to 127.0.0.1 and serving the file's folder, forwards its port to the PC through spec 018 and opens the page in the default browser, so CSS, scripts and relative paths work. No embedded web view (Principle VI). (owner, round 13 follow-up; the simplified Page view as decided by integrator-proxy)
- Q: Which PDF features? → A: Pages drawn in the app, scrolled continuously, with fit-width / fit-page / zoom, page number and "go to page". No text selection, search, forms, annotations or printing; "Open with system app" covers those. Password-protected or unrenderable PDFs say so and offer that action. (decided by integrator-proxy)
- Q: Where do video and audio details come from, and what if the host lacks the tools? → A: The host reads them with ffprobe and draws the poster frame with ffmpeg when those programs are on the owner's login PATH there; without them the card shows the file's type and size and says "Install ffmpeg on <host> to see details"; Play always works. (decided by integrator-proxy)
- Q: Audio? → A: Same as video: an info card (duration, codec, sample rate, channels, bit rate, title/artist when tagged, embedded cover art as the picture) and Play in the system player; no in-app playback. (decided by integrator-proxy)
- Q: What does Play do with big files and repeated plays? → A: It downloads the file in the background into the app's preview cache on the PC (resumable, progress and Cancel in the card), marks it as coming from the internet on Windows, and opens it with the system's default app. Files over 500 MB ask for confirmation first; files over 4 GiB are not played from the cache (Download to… instead). A cached copy of the same file version is reused. The cache keeps at most 2 GiB (least recently used removed first) and nothing older than 7 days. (owner for the 4 GiB limit and the 500 MB confirmation; the rest decided by integrator-proxy)
- Q: Size limits? → A: Images, PDF and CSV preview files up to 64 MiB (the editor's read limit); larger files keep the summary with "Download to…" and, for previewable types, "Open with system app". Decoding is bounded (pixels, frames, memory, time) so a hostile file can never take the app down; a file over a bound shows what it can (for example the first frame) and says why. (decided by integrator-proxy)
- Q: Remote content and links inside Markdown, HTML and SVG? → A: Images referenced by a relative path are loaded from the same host folder; `data:` images are shown; web images (`http`/`https`) in the **Markdown** preview always load, fetched by the PC within the same size and decoding caps (owner); in the simplified HTML page web images show their alt text; `file:` and network-share references are never loaded; SVG references to files or the network are ignored. Links act only on a click: web and mail links open in the system browser/mail app, relative links to other files open them in Divider on the same host, anything else is plain text. (owner for Markdown web images; the rest decided by integrator-proxy)
- Q: Do previews follow changes on the host? → A: Yes, as the editor does (spec 016): when the file changes on disk the preview reloads by itself and keeps zoom, page and scroll position; a deleted file says so. (decided by integrator-proxy)
- Q: How does a CSV table behave? → A: Read-only table: first row as header (toggle), delimiter and text encoding detected (comma, semicolon, tab, pipe; UTF-8, UTF-16, or a legacy encoding such as Windows-1250 for Excel exports) and both changeable from the path bar; sticky header, row numbers, resizable columns, sort by clicking a header (view only). Up to 1,000,000 rows and 1,000 columns, more is cut with a note. Editing happens in the Code view (the editor) when the file is within the editor's limits. (decided by integrator-proxy)
- Q: Are Markdown, HTML, SVG and CSV still editable? → A: Yes: their Code view is spec 016's editor (with saving and conflict protection), and the preview draws the current, unsaved text. (decided by integrator-proxy)
- Q: Which "links" open files? → A: Links inside Markdown and HTML previews (relative paths) and `file://` links Ctrl+clicked in a terminal: those open in Divider on that session's host instead of being handed to the PC's file handler (which cannot see host files). Web links in terminals keep opening in the browser. (decided by integrator-proxy)
- Q: Terminal UI and CLI? → A: Unchanged: the TUI keeps opening files in the host's `$EDITOR` (spec 015) and the CLI gets nothing new. (decided by integrator-proxy)

## User Scenarios & Testing *(mandatory)*

### User Story 1 - See an image on a host (Priority: P1) 🎯 MVP

The owner clicks a screenshot an agent saved on the VPS — in the explorer, quick open, the Changes
list or a diff card — and the image appears in a tab, fitted to the card, with its pixel size, format
and file size. They zoom in to check a detail, see actual pixels, pan around, and zoom back to fit.
Animated GIFs play. SVG icons stay sharp at any zoom. When the agent overwrites the screenshot, the
tab shows the new one.

**Why this priority**: Round 13 started from "no preview of pictures"; images are the most common
non-text output of agents (screenshots, plots, icons) and the base the other previews reuse (pictures
inside Markdown, HTML, video posters).

**Independent Test**: On a VPS host, open a PNG screenshot, a 2 MB JPEG photo taken in portrait, an
animated GIF, an SVG icon, an ICO, a transparent WebP; zoom with keys and Ctrl+wheel, switch fit /
100 %; overwrite the PNG on the host and see the tab follow; open a 30000 × 30000 PNG and a broken
JPEG and see messages instead of a hang.

**Acceptance Scenarios**:

1. **Given** a PNG, JPEG, GIF, WebP, BMP, TIFF, ICO or SVG file on a connected host, **When** the owner opens it from the explorer, quick open, search, the Changes list or a diff card, **Then** it opens as a tab in an editor card showing the image fitted to the card (never enlarged beyond 100 % by fitting), and the path bar shows its pixel size, format, file size and current zoom.
2. **Given** an image tab, **When** the owner zooms (Ctrl+= / Ctrl+-, Ctrl+mouse wheel around the pointer, toolbar buttons) or chooses Fit (Ctrl+0) or Actual size (Ctrl+1), **Then** the image scales accordingly, between 1 % and 3,200 %, and can be panned by dragging or scrolling when larger than the card.
3. **Given** a JPEG with a rotation tag, **When** it opens, **Then** it is shown upright and the pixel size is that of the upright picture.
4. **Given** an animated GIF or WebP, **When** it opens, **Then** it plays with its own timing; a control (and Space) stops and resumes it; with the system's reduce-motion setting on it shows the first frame until started.
5. **Given** an SVG, **When** the owner zooms, **Then** the drawing stays sharp; references inside it to files or web addresses are not loaded; a Code switch shows its source in the editor.
6. **Given** transparent pixels, **When** an image is shown, **Then** they are drawn over a neutral checkerboard so transparency is visible.
7. **Given** an open image, **When** the file changes on the host, **Then** the tab shows the new version within 1 second of the change notice, keeping the zoom mode; **When** it is deleted, **Then** the tab says "Deleted on disk" and keeps the last picture.
8. **Given** an image whose decoded size exceeds the preview's bounds, or a damaged or mislabelled file, **When** it opens, **Then** the tab shows a message saying why (for example "Too large to preview: 30000 × 30000 px") with "Download to…" and "Open with system app", and the window stays responsive throughout.

---

### User Story 2 - Read Markdown beside its source (Priority: P2)

The owner opens a README or a plan an agent wrote; the editor shows the source on the left and the
rendered document on the right. While they edit, the rendered side follows. Pictures referenced by
relative paths appear; clicking a link to another file in the repository opens it.

**Why this priority**: Round 13 #7 "Markdown obok edytora"; agents write most of their reports and
plans in Markdown.

**Independent Test**: Open a repository README with headings, a table, code blocks, a relative image
and a web badge; type into the source and watch the preview; click a relative link and a web link;
hide the preview and reopen another Markdown file (preview stays hidden).

**Acceptance Scenarios**:

1. **Given** a `.md` / `.markdown` file within the editor's limits, **When** it opens, **Then** the tab shows the editor and, beside it, the rendered document (headings, emphasis, lists, task lists, tables, block quotes, highlighted code blocks, images, links).
2. **Given** the side-by-side view, **When** the owner edits, **Then** the preview shows the unsaved text within 500 ms of a pause in typing, keeping its scroll position.
3. **Given** the owner scrolls the editor, **When** the top visible line changes, **Then** the preview scrolls to the matching part of the document (approximately).
4. **Given** an image with a relative path, **When** the preview renders, **Then** it is loaded from that path on the same host; a web (`http`/`https`) image is fetched by the PC and shown (≤ 16 MiB, decoded under the image bounds; a failure shows its alt text); a `data:` image is shown; `file:` and network-share images are never loaded.
5. **Given** a link, **When** the owner clicks it, **Then** a relative link to a file opens that file in Divider on the same host, a web or mail link opens in the system browser or mail app, and other kinds do nothing (shown as text).
6. **Given** the preview control or Ctrl+K V, **When** the owner hides the preview, **Then** the editor takes the full width and later Markdown files open without the preview until it is shown again.
7. **Given** a Markdown file over the editor's limits, **When** it opens, **Then** it opens in the large-file view (spec 016) with "Preview" available as a read-only rendered view (up to 4 MiB of text).

---

### User Story 3 - Look at a CSV as a table (Priority: P2)

An agent exports results as CSV; the owner opens it and sees a table with a header row, readable
columns and row numbers, even for a large file or a semicolon-separated Excel export in a Polish
legacy encoding. They sort by a column to find the largest values.

**Why this priority**: Round 13 #7 "CSV jako tabela"; reports and data dumps are routine agent output.

**Independent Test**: Open a comma-separated UTF-8 file with quoted fields containing commas and line
breaks, a semicolon-separated Windows-1250 export with Polish letters, a TSV, and a 50 MB file with
500,000 rows; switch the delimiter and encoding by hand; sort a numeric column; switch to Code.

**Acceptance Scenarios**:

1. **Given** a `.csv` or `.tsv` file up to 64 MiB, **When** it opens, **Then** it shows as a table with the first row as a sticky header, row numbers, and columns sized to their content (resizable).
2. **Given** a file separated by commas, semicolons, tabs or pipes, **When** it opens, **Then** the separator is detected; quoted fields with separators, quotes and line breaks are one cell each.
3. **Given** a file in UTF-8 (with or without byte-order mark), UTF-16 with byte-order mark, or a legacy encoding, **When** it opens, **Then** the text is decoded correctly (Polish letters intact for a Windows-1250 export) and the path bar names the encoding and separator, each changeable from a menu.
4. **Given** the table, **When** the owner clicks a header, **Then** rows sort by that column (numbers as numbers, then text), again for descending, a third time back to file order; the file is not changed.
5. **Given** the toggle "First row is header", **When** turned off, **Then** the first row becomes data and columns are named A, B, C….
6. **Given** a file over 1,000,000 rows or 1,000 columns, or a cell over 10,000 characters, **When** it opens, **Then** the excess is not shown and a note says so; the window stays responsive while it loads.
7. **Given** a CSV within the editor's limits, **When** the owner switches to Code, **Then** it opens in the editor; edits show in the table after a pause in typing, and saving works as for any file.

---

### User Story 4 - Switch an HTML file between page and code (Priority: P3)

The owner opens an HTML report an agent generated and sees it as a readable page; one switch shows
the source in the editor. For a faithful rendering with styles and scripts they can open it in their
browser on purpose.

**Why this priority**: Round 13 #7 "HTML z przełącznikiem strona / kod"; less common than images,
Markdown and CSV, and limited by the no-web-engine rule.

**Independent Test**: Open an HTML report with headings, a table, inline and relative images, a
`<script>` that would change the page, a remote stylesheet and an `<iframe>`; check that only the
content shows (no script effect, nothing fetched); switch to Code and back; use "Open in browser".

**Acceptance Scenarios**:

1. **Given** an `.html` / `.htm` file, **When** it opens, **Then** it shows the Page view: headings, paragraphs, emphasis, lists, tables, preformatted text, links and images, labelled "Simplified page — no styles or scripts".
2. **Given** the Page view, **When** the document contains scripts, styles, forms, frames, embedded objects or remote resources, **Then** none of them runs, loads or is fetched; images follow the Markdown rules (relative from the host, `data:` shown, web images as alt text).
3. **Given** the Page / Code switch, **When** the owner switches to Code, **Then** the file opens in the editor (when within the editor's limits) and the choice becomes the default for HTML files; edits show in Page after a pause.
4. **Given** "Open in browser", **When** the owner clicks it, **Then** Divider starts a static web server on the host (127.0.0.1 only, serving the file's folder, no folder listings, no hidden files, nothing outside the folder), forwards its port to the PC (spec 018) and opens the page in the default browser; the server stops when the tab closes, after 15 minutes without requests, or when the connection to the host ends. The control's tooltip says that the page's scripts run in the browser and can read the files of that folder. A host without this capability falls back to copying that single file to the PC's preview cache and opening it.
5. **Given** a link in the page, **When** clicked, **Then** it behaves as in Markdown (US2 #5).

---

### User Story 5 - Read a PDF (Priority: P3)

An agent produced a PDF (a report, a rendered paper); the owner opens it and scrolls through its
pages, zooms to read small print, jumps to a page.

**Why this priority**: Round 13 #7 "PDF"; needs a rendering engine, so it comes after the cheaper
views.

**Independent Test**: Open a 100-page text PDF, a scanned image PDF, a vector diagram PDF and a
password-protected PDF; scroll, change zoom, jump to page 57; overwrite the PDF on the host.

**Acceptance Scenarios**:

1. **Given** a PDF up to 64 MiB, **When** it opens, **Then** its pages appear one below another, fitted to the card width, with the current page and the page count in the path bar ("Page 3 of 100").
2. **Given** the PDF view, **When** the owner zooms (fit width, fit page, Ctrl+= / Ctrl+-, Ctrl+wheel, 10 %–800 %), scrolls, presses Page Up / Page Down / Home / End or Ctrl+G and a page number, **Then** the view follows; pages are drawn sharp at the current zoom and screen scale.
3. **Given** a page that cannot be drawn in time or at all, **When** it is shown, **Then** that page shows "This page could not be drawn" while the others keep working.
4. **Given** a password-protected or damaged PDF, **When** it opens, **Then** the tab says so and offers "Open with system app" and "Download to…".
5. **Given** an open PDF, **When** it changes on the host, **Then** it reloads by itself and stays on the same page number when it still exists.

---

### User Story 6 - Check a video or audio file and play it (Priority: P4)

An agent recorded a demo video of a browser test; the owner opens it and sees a frame from it with
its length, resolution and codec. They press Play; the file downloads in the background and opens in
the PC's video player. An audio file shows its length, format and cover art the same way.

**Why this priority**: Round 13 #8; it needs the host-side media tools and the background download,
and it is the least frequent case.

**Independent Test**: On a host with ffmpeg, open an MP4 (H.264), a WebM (VP9), an MKV, an MP3 with
cover art, a WAV; check the details; Play the MP4 (progress, Cancel, then Play again from cache); on a
host without ffmpeg, open the MP4 and Play it.

**Acceptance Scenarios**:

1. **Given** a video file (mp4, m4v, mov, mkv, webm, avi, wmv, flv, mpg/mpeg, 3gp, ogv) on a host with ffprobe and ffmpeg, **When** it opens, **Then** the tab shows a poster frame from early in the video (scaled to at most 640 px wide) and the duration, resolution, frame rate, video and audio codecs, container and file size, and a primary "Play" button naming the download size.
2. **Given** an audio file (mp3, wav, flac, ogg, oga, opus, m4a, aac, wma, aif/aiff), **When** it opens, **Then** the tab shows the duration, codec, sample rate, channels, bit rate, title and artist when tagged, and the embedded cover art when there is one, with "Play".
3. **Given** a host without ffprobe/ffmpeg (or an older Divider there), **When** a media file opens, **Then** the tab shows its type and size and "Install ffmpeg on <host> to see details" (or "Details need a newer Divider on <host>"), and Play still works.
4. **Given** Play, **When** pressed, **Then** (after a confirmation for files over 500 MB) the file downloads in the background with progress and Cancel in the tab, survives a short disconnect (resumes), and when complete opens in the PC's default app for its type; a cached copy of the same version opens at once without downloading and without the confirmation.
5. **Given** a download in progress, **When** the tab is closed or Cancel is pressed, **Then** the download stops and its partial file is removed.
6. **Given** probing takes too long or fails (damaged file), **When** the tab shows, **Then** it says details are unavailable with the reason, and Play still works.

---

### User Story 7 - Open host files from links and with system apps (Priority: P4)

The owner Ctrl+clicks a `file://` link an agent printed in its terminal on the VPS and the file opens
in Divider (previewed or edited) instead of failing on the PC. For anything Divider cannot show fully
— a PDF to search, an image to edit — "Open with system app" hands a local copy to the right program.

**Why this priority**: The brief names links as an entry point; system apps are the fallback every
other story uses, so it closes the feature.

**Independent Test**: In a VPS session, `printf '\e]8;;file:///home/u/shot.png\e\\shot\e]8;;\e\\\n'`
and Ctrl+click it; `echo file:///home/u/report.pdf` and Ctrl+click; use "Open with system app" on an
image and a PDF; try it on a `.sh` file (not offered).

**Acceptance Scenarios**:

1. **Given** a `file://` link (explicit or detected) in a terminal whose session runs on a host, **When** the owner Ctrl+clicks it, **Then** the file opens in Divider on that host with the view for its type; a link naming another machine is refused with a message; web and mail links keep opening in the browser.
2. **Given** a preview of a previewable type (image, SVG, PDF, HTML, CSV, video, audio), **When** the owner chooses "Open with system app", **Then** the file (≤ 4 GiB) is copied to the preview cache and opened with the PC's default app for that type.
3. **Given** any other file type (programs, scripts, shortcuts, unknown), **When** it is shown, **Then** "Open with system app" is not offered.

### Edge Cases

- A file with the wrong extension (a JPEG named `.png`, an HTML file named `.csv`): raster images are recognised by their content; a file whose content does not match its type shows "Not a valid <type> file" with "Open as text" when it is text and "Download to…".
- An image larger than the screen's texture limit (over 8,192 px on a side): shown reduced to 8,192 px on the long side; the path bar keeps the real pixel size and adds "shown reduced".
- An animated image whose frames would need more than 256 MiB decoded: only the first frame is shown, with a note.
- An SVG with external references, scripts, fonts from the web or billion-laughs-style entity expansion: references and scripts are ignored, rendering is bounded in size and time, a failure shows a message.
- Markdown or HTML with hundreds of relative images: at most 50 are loaded per document (each ≤ 16 MiB); the rest show their alt text and a note.
- A relative link or image path that leaves the host's filesystem root, or names a drive or another host: ignored.
- Text views of a Markdown/HTML/SVG/CSV file that is not valid UTF-8: the Code view is read-only (spec 016); CSV uses its detected encoding; Markdown/HTML/SVG previews decode as UTF-8 with replacement characters.
- The host disconnects while a preview loads: the tab says the host is not connected and loads when it is back; a Play download resumes within 30 s.
- A file changes on disk while it is being read: the read is retried once; a second failure says "Changed while reading — Reload".
- Two windows preview the same file: each loads it on its own; a cached Play copy is shared.
- The preview cache folder cannot be written (disk full, permissions): Play and "Open with system app" fail with the reason; previews that do not need the cache keep working.
- The PC has no app for the type: the system's "choose an app" dialog or its error is shown; Divider adds no own player.
- Media files with hundreds of streams or absurd metadata: the card lists at most the first video and the first audio stream plus a count; texts are cut at 200 characters.
- A Windows host: ffprobe.exe/ffmpeg.exe on the user's PATH are used; drive-letter paths work everywhere.
- A file name with characters not allowed on Windows (Play/Open on a Windows PC): the cached copy gets a safe name with the same extension.
- A video on a host whose disk is a slow network mount: probing is limited to 10 s and the poster to 15 s; afterwards the card shows what it has.

## Requirements *(mandatory)*

### Functional Requirements

**Opening and choosing a view**

- **FR-001**: Opening a file from any entry point of spec 016 (explorer, quick open, search, Problems, references, Changes list, diff cards) and from links (FR-030, FR-031) MUST choose its view by type: image, SVG, Markdown, HTML, CSV/TSV, PDF, video, audio, otherwise spec 016's rules unchanged; previews MUST be tabs of the editor card following spec 016's preview-tab, pinning, "open to the side" and one-tab-per-file rules.
- **FR-002**: The type MUST be decided by the file name's extension (case-insensitive), and for raster images and PDF confirmed by the file's leading bytes (a raster image whose content is another raster format MUST be shown as that format); a mismatch MUST show "Not a valid <type> file" with "Open as text" (when text) and "Download to…".
- **FR-003**: Images, PDF and CSV files up to 64 MiB, and the text of Markdown/HTML/SVG within the editor's limits (rendered views of larger Markdown/HTML text up to 4 MiB), MUST be previewed; larger files MUST show spec 016's summary with "Download to…" plus "Open with system app" for previewable types.
- **FR-004**: Loading MUST show progress (bytes of total) after 300 ms, MUST be cancelled when the tab closes, and MUST never block the window for more than 100 ms at a time (download, decoding, parsing and rendering happen off the window's thread).
- **FR-005**: Every preview MUST follow changes on the host as spec 016 documents do: changed → reload within 1 second of the change notice keeping zoom, page and scroll position where possible; deleted → "Deleted on disk" with the last content kept; reconnect → re-check.
- **FR-006**: The path bar MUST show for each preview its type-specific facts (image: pixel size, format, file size, zoom; PDF: page of pages, zoom; CSV: rows × columns, separator, encoding; media: duration, file size) and its view switch where one exists (Code / Image for SVG, Code / Preview / Side by side for Markdown, Page / Code for HTML, Table / Code for CSV).

**Images**

- **FR-007**: Images MUST be shown fitted to the card (never enlarged by fitting), with zoom between 1 % and 3,200 % by keys (Ctrl+=, Ctrl+-, Ctrl+0 fit, Ctrl+1 actual size where one image pixel equals one screen pixel), Ctrl+wheel anchored at the pointer and toolbar buttons, and panning by drag, wheel and arrow keys when larger than the card.
- **FR-008**: Decoding MUST respect the orientation tag, keep transparency (drawn over a neutral checkerboard), and be bounded: at most 100 megapixels per frame and 512 MiB of decoded memory per image, animations at most 256 MiB of frames (else first frame only, with a note), images over 8,192 px on a side shown reduced with the real size kept in the path bar.
- **FR-009**: Animated GIF and WebP MUST play with their frame timing, with a stop/resume control (button and Space); with reduce motion on, the first frame MUST show until started.
- **FR-010**: SVG MUST be drawn by Divider's own renderer configuration that ignores every reference to files, other hosts or the network (images, fonts, stylesheets), keeps only embedded `data:` raster images, is bounded in output size (8,192 px per side) and time (5 s), and re-draws sharp at the current zoom.

**Markdown, HTML and links inside them**

- **FR-011**: Markdown files MUST open with the editor and the rendered preview side by side in the tab; Ctrl+K V and a path-bar control MUST toggle the preview, persisted as the app-wide default; a Preview-only mode MUST exist (Markdown over the editor's limits, and on request).
- **FR-012**: The Markdown preview MUST render the current buffer (unsaved changes included) within 500 ms of a pause in typing without losing its scroll position, MUST follow the editor's top visible line approximately, and MUST support headings, emphasis, lists, task lists (read-only), tables, block quotes, fenced code with highlighting, images and links.
- **FR-013**: HTML files MUST open in the Page view (first default; the Page / Code choice persisted app-wide) drawn natively from the document's text structure; scripts, styles, forms, frames, objects and every remote resource MUST be ignored; the view MUST say "Simplified page — no styles or scripts".
- **FR-014**: "Open in browser" on an HTML preview MUST, on an explicit click, start a static web server on the host that binds only to 127.0.0.1, serves only the HTML file's folder (no folder listing, no hidden files or folders, no path leaving the folder, symbolic links leaving it refused, GET/HEAD only, an unguessable URL prefix, loopback `Host` names only), forward its port through spec 018 and open the page in the default browser; the server MUST stop when the tab closes, after 15 minutes without requests, and when the connection that started it ends; hosts without the capability fall back to a single-file copy through the preview cache. The tooltip MUST state that scripts run in the browser and can read that folder's files.
- **FR-015**: Images in Markdown and HTML MUST be resolved as: relative path → the file at that path relative to the document's folder on the same host (normalised; paths leaving the filesystem root, absolute paths, other drives and hosts ignored), at most 50 images per document and 16 MiB each, decoded under FR-008/FR-010 bounds; `data:` → decoded locally (≤ 4 MiB); `http`/`https` → in Markdown fetched by the PC (≤ 16 MiB, 10 s, ≤ 5 redirects, no cookies or credentials, counted in the 50) and decoded under the same bounds, in HTML alt text; `file`, UNC and other schemes → never fetched, alt text shown.
- **FR-016**: Links in Markdown and HTML previews MUST act only on click: relative path → open that file in Divider on the same host (FR-001); `http`, `https`, `mailto` → system handler; anything else → not clickable; the link's target MUST be shown as a tooltip before the click.

**CSV**

- **FR-017**: CSV and TSV MUST be parsed by the quoting rules of RFC 4180 (separators, quotes and line breaks inside quoted fields; doubled quotes), tolerant of ragged rows (missing cells empty, extra cells shown in extra columns).
- **FR-018**: The separator MUST be detected among comma, semicolon, tab and pipe from the first lines (TSV defaults to tab) and the encoding detected (byte-order mark → UTF-8/UTF-16; valid UTF-8 → UTF-8; else a legacy-encoding guess); both MUST be shown and changeable from the path bar, re-parsing in the background.
- **FR-019**: The table MUST have a sticky header row (first row by default; toggle "First row is header" — columns then named A, B, C…), row numbers, resizable columns sized to content within limits, keyboard navigation and cell/row copy, and sorting by a column (ascending, descending, file order; numbers before text, numbers compared numerically) that never changes the file.
- **FR-020**: The table MUST hold at most 1,000,000 rows and 1,000 columns and show at most 10,000 characters per cell (full text on copy); the excess MUST be stated; loading 64 MiB MUST keep FR-004.
- **FR-021**: Markdown, HTML, SVG and CSV within the editor's limits MUST offer their Code view as spec 016's editor (editing, saving, conflicts); the rendered views MUST draw the current buffer.

**PDF**

- **FR-022**: PDF files MUST be rendered in the app, pages stacked vertically with gaps, initially fitted to width, with fit width, fit page and zoom 10 %–800 % (keys, Ctrl+wheel, toolbar), Page Up/Down, Home/End and Ctrl+G "go to page", and "Page N of M" in the path bar.
- **FR-023**: Only visible pages (and their neighbours) MUST be rendered, at the current zoom times the screen scale, at most 8,192 px per side; rendering MUST run off the window's thread, be abandoned for pages scrolled away, and a page that fails or takes over 10 s MUST show "This page could not be drawn" while other pages keep working.
- **FR-024**: Password-protected, damaged or unsupported PDFs MUST show the reason with "Open with system app" and "Download to…".

**Video and audio**

- **FR-025**: For video and audio files the host MUST report, when its media tools are available, the container, duration, overall bit rate, and per stream (first video, first audio, and counts of others): codec, resolution, frame rate, sample rate, channels, and the title/artist tags; and MUST produce a poster picture (a frame from early in the video, or embedded cover art) no wider than 640 px.
- **FR-026**: The host MUST find its media tools on the owner's login PATH there (as for language servers, spec 016), run them only on the requested regular file, never let them open other files or network addresses, limit them to 10 s (details) and 15 s (poster), at most 2 at a time per host, and stop them when the request is cancelled or the connection ends.
- **FR-027**: The media card MUST show the poster (or a type glyph), the details in words, and "Play (<size>)"; without tools on the host, with an older host daemon, or after a failure it MUST say which (US6 #3, #6) and keep Play.
- **FR-028**: Play MUST download the file (up to 4 GiB; larger files offer "Download to…" instead; over 500 MB only after a confirmation naming the size) into the preview cache in the background (resumable as spec 015 downloads, progress and Cancel in the card; closing the tab cancels and removes the partial file), then open it with the PC's default app for its type; a cached copy of the same file version MUST be reused without downloading.

**Preview cache and system apps**

- **FR-029**: The preview cache MUST live in the PC's temporary folder under Divider, keyed by host, path and file version, keep at most 2 GiB (least recently used first, files in use by a running download excluded) and remove entries older than 7 days at start; copies MUST get a name safe on the PC with the original extension, and on Windows be marked as downloaded from the internet.
- **FR-030**: "Open with system app" MUST be offered only for previewable types (FR-001 list) and for files up to 4 GiB; it MUST copy through the cache (FR-029) and open the copy with the system's default app; programs, scripts, shortcuts and unknown types MUST never be opened this way.
- **FR-031**: Ctrl+click on a `file://` link in a terminal MUST open the file in Divider on that session's host when the link names no machine, `localhost`, or the host's own name, with the view for its type; a link naming another machine MUST be refused with a message; `http`, `https` and `mailto` links keep their spec behaviour.

**Protocol, platforms and robustness**

- **FR-032**: Host-side media details MUST be a protocol capability negotiated per connection; clients MUST work with hosts without it (FR-027) and older clients MUST keep working with new hosts; error codes MUST be in the range 140–149.
- **FR-033**: Media requests MUST not survive a handover or disconnect: the desktop MUST request again once after reconnecting; nothing is added to the handover state; instance relays and host links MUST NOT forward media requests (files belong to their host).
- **FR-034**: No preview may execute content, contact the network (except web images of the Markdown preview, FR-015, and the explicit "Open in browser", FR-014), or read files on the PC other than Divider's own cache and bundled assets; every decoder MUST be bounded in memory and time, and a failure MUST produce a message, never a crash or a frozen window.
- **FR-035**: Previews MUST be accessible: every control reachable by keyboard and named for screen readers; the image's accessible name gives file name, pixel size and format; the PDF view announces the page; the table exposes header and cell text; colours and contrast follow DESIGN.md; motion follows the reduce-motion setting.
- **FR-036**: Logs MUST record preview kinds, sizes, durations and failures, never file contents, media tags or document text.

### Key Entities

- **Preview kind**: the view a file gets — image, SVG, Markdown, HTML, CSV, PDF, video, audio — decided from name and leading bytes.
- **Preview document**: one previewed file in a window: host, path, version, kind, load state (loading with progress, ready, failed with reason, deleted), and the kind's view state (zoom and pan; page and zoom; table sort, separator, encoding, header toggle; view switch).
- **Decoded picture**: frames and timings of an image within the bounds, its real and shown pixel size.
- **Media details**: what the host reports about a video or audio file — container, duration, bit rate, streams, tags — plus an optional poster picture.
- **Cached copy**: a local copy of one version of a host file in the preview cache, with last use time and size.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: A 5 MB PNG on a host 100 ms away is visible within 2 s of the click on the owner's connection (progress visible within 300 ms when it takes longer), and switching through 20 screenshots with the explorer's preview tab never shows a stale image.
- **SC-002**: Zooming and panning an 8,192 × 8,192 image keeps every frame within the 120 Hz budget (8.3 ms) on the owner's PC.
- **SC-003**: The Markdown preview of a 2,000-line document reflects an edit within 500 ms of a pause in typing, and typing keeps frames within the budget.
- **SC-004**: A 50 MB CSV with 500,000 rows shows its first rows within 5 s after its download completes, and scrolling it stays within the frame budget.
- **SC-005**: Hostile fixtures — a 30000 × 30000 PNG, a 10,000-frame GIF, a billion-laughs SVG, an SVG and HTML referencing `http://`, `file://` and `\\host\share` resources, a malformed PDF — produce a message within 15 s each, with no network request (Markdown web images aside), no read outside the cache, no crash, and no frame over 100 ms (automated where possible, owner check on Windows).
- **SC-006**: On a host with ffmpeg, the details and poster of a 1 GB MP4 appear within 3 s of opening it; without ffmpeg the card says so immediately.
- **SC-007**: Play on a 200 MB video opens the system player when the download completes; a second Play of the same version opens within 1 s without network traffic.
- **SC-008**: The first page of a 100-page PDF is visible within 3 s after its download, and moving to another typical page draws it within 1 s.
- **SC-009**: After a sweep the preview cache holds at most 2 GiB plus the copy just opened, and no entry is older than 7 days after the app starts.
- **SC-010**: The owner can open, zoom, page through and switch every preview by keyboard alone, and a screen reader names every control (owner check on Windows with Narrator).

## Assumptions

- Specs 015 (files: explorer, `fs.read` with version tags, watching, resumable downloads) and 016
  (editor card, preview tab, path bar, large-file view, summary) are merged; 017's Changes mode and
  diff cards open files through spec 016's single open entry point.
- ffprobe/ffmpeg are installed on hosts by the owner when wanted; Divider does not install or bundle
  them. Their licences do not matter to Divider because it only runs them as separate programs.
- The PC has default apps for video, audio, PDF and HTML (Windows 11 ships Media Player, Edge).
- Each preview loads the whole file into memory (≤ 64 MiB); several big previews at once use memory
  accordingly — accepted at this size.
- Not in this feature: in-app video/audio playback, PDF text selection/search/forms/printing, HTML
  with styles or scripts inside the app (the real page opens in the browser through the host's
  static server), image editing, image diffs in the Changes view, AVIF/HEIC/PSD/RAW, Office
  documents, previews in the TUI or CLI, a byte cache of previews across tabs.
