# Quickstart: File Preview

Contracts: [protocol](contracts/protocol.md), [media-stream](contracts/media-stream.md),
[client-api](contracts/client-api.md), [desktop](contracts/desktop.md).

## 1. Automated (dev VPS)

```sh
. scripts/dev-env.sh
cargo test -p divider-proto media                                  # types, capability, codes 140–144
cargo test -p divider-core media                                   # ffprobe parsing, tools lookup, media.probe with fake tools, limits, busy, cancel, relay refusal
cargo test -p divider-core media -- --ignored                      # real ffmpeg/ffprobe on the VPS (generated 2 s MP4 + MP3)
cargo test -p divider-client media files                           # media_probe, read_bytes with progress and resume
cargo test -p divider-desktop --no-default-features preview keys settings terminal::links   # all pure preview logic, hostile fixtures, keys, settings, file links
scripts/xwin.sh clippy                                             # Windows: every preview view, MOTW writer
```

The desktop itself cannot be built or run on the VPS; everything below is checked by the owner.

## 2. Owner — Windows 11 PC, desktop, VPS host

Prepare:
- The desktop build from `artifacts/022/` (it installs the matching `divider` on the VPS).
- On the VPS (it has `ffmpeg`, `ffprobe` and `python3`): `scripts/preview-samples.sh ~/preview-samples`
  from the Divider checkout. It writes the files named below.
- In the desktop: connect the VPS, open the explorer (Ctrl+Shift+E) on `~/preview-samples`.

### Images (US1, MVP)

| # | Do | Expect |
|---|---|---|
| 1 | Click `shot.png` | A tab (muted label = preview tab) shows the screenshot fitted to the card; the path bar reads `1920 × 1080 px · PNG · … · <n> %`. |
| 2 | Press Ctrl+= three times, then Ctrl+wheel over a corner | The image grows; wheel zoom keeps the point under the pointer still. Drag to pan; arrow keys pan. |
| 3 | Press Ctrl+1, then Ctrl+0 | Actual size (crisp pixels at 100 % Windows scaling), then fitted again. |
| 4 | Click `portrait.jpg` | Shown upright (not lying on its side); size reads as a portrait (height > width). |
| 5 | Click `spinner.gif`, press Space twice | It animates; Space stops it on the first frame and resumes it. With Windows "Animation effects" off it opens stopped with a Play control. |
| 6 | Click `icon.svg`, zoom to 1600 %; switch to Code | Edges stay sharp; Code shows the SVG text in the editor; Image again shows it. |
| 7 | Click `hostile.svg` | It draws its shapes only; no picture from `C:\Windows\…`, no network share, no web image appears; no Windows credential prompt or delay. |
| 8 | Click `alpha.webp`, `favicon.ico`, `old.bmp` | Transparent parts over a grey checkerboard; ICO and BMP shown. |
| 9 | On the VPS: `cp shot2.png shot.png` while `shot.png` is open | Within about a second the tab shows the new picture, zoom mode unchanged. |
| 10 | Click `bomb.png` | Within a moment: "Too large to preview · 30000 × 30000 px — more than 100 megapixels" with Download to… and Open with system app; the window stays responsive. |
| 11 | On `shot.png`: `⋯ › Open with system app` | A notification shows copying, then Photos (or your image viewer) opens the picture. |
| 12 | Right-click `notes.sh` in the explorer and open it | It opens in the editor; its `⋯` menu has no "Open with system app". |

### Markdown and CSV (US2, US3)

| # | Do | Expect |
|---|---|---|
| 13 | Click `README.md` | Editor on the left, rendered document on the right (headings, table, highlighted code, the local picture `img/diagram.png`, the web badge (fetched by your PC) and the small data picture). |
| 14 | Type a new heading in the editor | The right side shows it about half a second after you stop typing; scrolling the editor moves the preview to the same part. |
| 15 | Click the link `docs/other.md` in the preview; then the link `https://example.com` | `other.md` opens in Divider; the web link opens in your browser. Hover shows the target first. |
| 16 | Press Ctrl+K V; open `CHANGELOG.md` | The preview hides; the next Markdown file opens without it. Ctrl+K V brings it back. |
| 17 | Click `excel-pl.csv` | A table; path bar `… rows × 5 columns · Semicolon · Windows-1250`; Polish letters correct ("Zażółć gęślą jaźń"). |
| 18 | Click the `Kwota` header twice, then again | Sorted ascending by number, descending, then file order. |
| 19 | Change Encoding to UTF-8 | Letters become garbled; back to Windows-1250 fixes them (the file is never changed). |
| 20 | Click `big.csv` (500,000 rows) | Progress while loading, then the table within a few seconds; scrolling to the end is smooth. |
| 21 | Turn off "First row is header" | Columns become A, B, C…; the old header is row 1. |

### HTML (US4)

| # | Do | Expect |
|---|---|---|
| 22 | Click `report.html` | Page view: headings, table, the local image; notice "Simplified page — no styles or scripts…"; the script's text change does not happen; the iframe and remote image are absent. |
| 23 | Switch to Code, close the tab, open `report.html` again | It opens in Code (choice remembered); switch back to Page. |
| 24 | Click "Open in browser" (read its tooltip first) | Edge (your default browser) opens `http://127.0.0.1:<port>/<token>/report.html` served from the VPS through a forwarded port (listed in the Ports view): the script runs there and the local image loads. Closing the tab stops the server and the forward. |

### PDF (US5)

| # | Do | Expect |
|---|---|---|
| 25 | Click `paper.pdf` | Pages one below another, fitted to width; `Page 1 of N`. |
| 26 | Ctrl+G, type 3, Enter; Page Down; Ctrl+= twice | Jumps to page 3, next page, zooms; text stays sharp. |
| 27 | Click `locked.pdf` | "This PDF is password-protected" with Open with system app (opens Edge's viewer) and Download to…. |

### Video and audio (US6)

| # | Do | Expect |
|---|---|---|
| 28 | Click `demo.mp4` | A frame from the video, Duration `0:10`, Resolution `1280 × 720`, Frame rate, Video `H.264 …`, Audio `AAC …`, Size, and `Play (… MB)`. |
| 29 | Press Play | Progress "Downloading … of … MB" with Cancel; then Media Player opens the video. Press Play again: opens at once (cached). |
| 30 | Click `song.mp3` | Cover art, Title/Artist/Album, Duration, Codec `MP3`, Sample rate, Channels; Play opens it in your music player. |
| 31 | Click `clip.webm`, press Play, then close the tab during the download | The download stops; `%TEMP%\Divider\open\` holds no partial file for it. |
| 32 | Connect "This computer" (Windows host, usually without ffmpeg), open any `.mp4` there | "Install ffmpeg on This computer to see details and a preview frame."; Play still works. |

### Links (US7)

| # | Do | Expect |
|---|---|---|
| 33 | In a VPS terminal: `printf '\e]8;;file://%s/preview-samples/shot.png\e\\shot\e]8;;\e\\\n' "$HOME"`, Ctrl+click "shot" | `shot.png` opens in Divider (from the VPS), not an error on the PC. |
| 34 | `echo file://otherbox/tmp/x.png`, Ctrl+click it | Notification "This link points to another machine (otherbox)." |
| 35 | Keyboard only: Tab/arrow through a preview's path-bar controls; with Narrator on, focus the image and a CSV cell | Every control is reachable and spoken with its name; the image is announced with name, size and format; the cell with its header. |

## 3. Report back

For each row: ✓, or what happened instead (a screenshot helps). Note the PC's display scaling, and
whether Windows "Animation effects" and transparency were on.
