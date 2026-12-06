# Tasks: File Preview

**Input**: `specs/022-file-preview/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required (constitution V: parsers, security bounds, concurrency, protocol
encoding, cache persistence). The desktop cannot be built or run on the Linux VPS: every pure module
lives in `crates/divider-desktop/src/preview/` (no GPUI) and is tested with
`cargo test -p divider-desktop --no-default-features`; GPUI views and Windows-only code are checked by
`scripts/xwin.sh clippy`; behaviour by the owner's steps in quickstart.md on Windows.
Prerequisites: specs 015, 016, 017 merged (they are on `main`); rebase on `main` before starting
(round-13 panes fix and spec 021 touch `ui/workspace.rs`, `keys.rs`).

Format: `- [ ] T### [P?] [US?] description — file(s)`. `[P]` = different file, no dependency on an
unfinished task. MVP order (brief): images (US1) → Markdown (US2) and CSV (US3) → HTML (US4) → PDF
(US5) → video/audio (US6) → links (US7).

## Phase 1: Setup

- [ ] T001 Dependencies: `divider-desktop` gains non-optional `usvg = "=0.46.0"`, `resvg = { version = "=0.46.0", default-features = false, features = ["text", "system-fonts", "memmap-fonts", "raster-images"] }` (GPUI's versions/features, already locked), `image` features `gif`, `jpeg`, `webp`, `ico` added to the existing entry, `csv-core = "0.1"`, `chardetng = "1"`; run `cargo deny check licenses` if configured and record the result in research.md R7; confirm Cargo.lock adds only `csv-core` and `chardetng` — `crates/divider-desktop/Cargo.toml`, `Cargo.lock`.

## Phase 2: Foundational (blocks every story)

- [ ] T002 [P] Preview kinds: `PreviewKind`, `ImageFormat`, `kind_for_name` (contracts/desktop.md table), `confirm(kind, head)` (raster magic via `image::guess_format`, may switch format; `%PDF-` within the first 1024 bytes; `NotValid{text}` with a UTF-8/NUL check), `PREVIEW_MAX`, `RENDER_TEXT_MAX`, `openable_externally`; tests: every extension in both cases, `.ts` is not media, unknown → None, JPEG bytes in `.png` → Jpeg, text in `.png` → NotValid{text:true}, PDF magic after a BOM/garbage prefix ≤ 1024, allowlist refuses `exe bat cmd ps1 vbs js hta lnk msi scr jar reg sh` — `crates/divider-desktop/src/preview/mod.rs`, `crates/divider-desktop/src/lib.rs`.
- [ ] T003 [P] Client `read_bytes(path, max, progress)` (contracts/client-api.md): binary allowed, progress per chunk, `Skipped` above `max`, two tries like `read_file`; tests with the in-process daemon: binary file returned whole, progress monotonic ending at size, `max` exceeded → Skipped, cut connection → resumed result identical — `crates/divider-client/src/files.rs`.
- [ ] T004 [P] Preview cache rules: `root`, `key(host, path, size, mtime_ms)`, `entry_path` (015 `local_name_for`), `Entry`, `plan_sweep` (age 7 days first, then LRU to 2 GiB, `keep` entries never planned), `OPEN_MAX`, `mark_downloaded` (Windows: write `:Zone.Identifier` `[ZoneTransfer]\r\nZoneId=3\r\n`; elsewhere no-op); tests: key stable and distinct per size/mtime, reserved Windows names/characters made safe with the extension kept, sweep order and totals, kept entries never planned (also a single 3 GiB entry), mark is a no-op on Linux — `crates/divider-desktop/src/preview/cache.rs`.
- [ ] T005 Cache operations: `ensure_local` (`fs_stat` → key; hit → touch; miss → 015 `download_to(…, Conflict::Replace, …)`, second stat re-keys a changed file, mark, sweep keeping the new entry; refusals `NotAllowed`/`TooLarge`), `sweep_now`; tests on a temp root with a fake stat/download pair (hit, miss, changed during download, cancel removes the partial file, sweep after completion) — `crates/divider-desktop/src/preview/cache.rs`.
- [ ] T006 Settings and keys: `preview.markdown_side` (true), `preview.html_view` ("page") with serde defaults; `PREVIEW` key-context table (contracts/desktop.md "Keys", macOS via `pick`), Ctrl+K V in `Editor` and `Preview`; tests: defaults, round trip, no `PREVIEW` key equals a `WORKSPACE` key, Ctrl+K alone never bound, `ctrl-=`/`ctrl-0` absent from `WORKSPACE` (terminal-only font keys stay) — `crates/divider-desktop/src/settings.rs`, `crates/divider-desktop/src/keys.rs`.
- [ ] T007 Editor-card integration skeleton: `Body::Loading{progress}` (300 ms delay, progress bar), `Body::Preview(PreviewBody)`, `Document.kind/switch`, step 4 of contracts/desktop.md "Opening files" dispatching by kind (media → card without read; image/pdf/csv → `read_bytes`; text kinds → existing `read_file`), `NotValid` message with "Open as text"/"Download to…", a read refused as `CONFLICT` after the client's retry → "Changed while reading" with Reload, Summary gains "Open with system app" for previewable kinds, the path bar's facts slot and `⋯` menu (Open with system app via `ensure_local` + notification with progress/Cancel + `open_with_system`, Download to…, Copy path), preview documents in the watch set, cache `sweep_now` at window start (background), log lines with kind, size, duration and failure only (FR-036) — `crates/divider-desktop/src/ui/editor.rs`, `crates/divider-desktop/src/ui/workspace.rs`.

**Checkpoint**: `scripts/xwin.sh clippy` clean. A kind is dispatched to a preview only by the story that adds its view; until then it keeps 016's Summary (now with "Open with system app"), so no intermediate build shows an unfinished view.

## Phase 3: User Story 1 — See an image on a host (P1) 🎯 MVP

- [ ] T008 [P] [US1] Bounded decoding `preview::image::decode` (data-model.md "Image"): header dimensions checked before decoding (> 100 MP → `TooLarge`), `image::Limits` (32,768 px, 512 MiB), EXIF orientation, GIF/WebP animation frame by frame with a running total ≤ 256 MiB (else frame 0 + `FirstFrameOnly`), reduce to ≤ 8,192 px (`Reduced`), RGBA→BGRA; tests (fixtures generated in the test with `image` encoders, plus ≤ 20 KB committed files for EXIF-rotated JPEG, ICO, animated WebP in `crates/divider-desktop/tests/fixtures/preview/`): 30000 × 30000 IHDR with tiny data → TooLarge without allocating, 2,000-frame 512 × 512 GIF → first frame only, rotated JPEG upright size, transparent PNG alpha kept, 9,000 × 100 PNG reduced to 8,192 wide with real size kept, truncated JPEG → NotValid, BMP/TIFF/ICO decode — `crates/divider-desktop/src/preview/image.rs`.
- [ ] T009 [P] [US1] Safe SVG `preview::svg` (research R3): `options()` with `resolve_string → None` and data resolver limited to PNG/JPEG/GIF/WebP, `parse`, `intrinsic`, `render(scale, 8192)`; tests: `<image href="/etc/hostname">`, `href="file:///…"`, `href="\\\\host\\share\\x.png"`, `href="http://…"` all produce no image and no file access (a temp file referenced by absolute path stays unread: assert via a path that would fail the test if read — a FIFO on Unix), data PNG drawn, nested SVG data refused, billion-laughs entities bounded (error or small tree within 1 s), 100,000 × 100,000 viewBox clamped to 8,192 — `crates/divider-desktop/src/preview/svg.rs`.
- [ ] T010 [P] [US1] Zoom math `preview::zoom` (data-model.md "Zoom"): fit never above actual size, actual size uses the scale factor, `step` through `STEPS`, `zoom_at` keeps the anchor point, `clamp_pan` centres smaller images and keeps edges for larger; tests with scale factors 1.0/1.5/2.0 — `crates/divider-desktop/src/preview/zoom.rs`.
- [ ] T011 [US1] `ImageView` (contracts/desktop.md "Image view"): decode in `background_spawn` with a revision guard, one `Arc<RenderImage>` (+ frame-0 image for Stop), checkerboard, Fit/Actual/Percent, Ctrl+wheel anchored zoom, drag/wheel/keys pan, Stop/Play + Space + reduce motion, messages, accessible labels, path-bar facts and controls; dispatch Image kind to it in the editor card — `crates/divider-desktop/src/ui/preview.rs`, `crates/divider-desktop/src/ui/editor.rs`.
- [ ] T012 [US1] SVG in `ImageView`: render at `effective_percent × scale_factor` off-thread with a 5 s budget (result discarded after it, message shown), 150 ms re-render debounce on zoom, `Image | Code` switch (Code = the 016 editor body for this tab, Image re-renders from the current buffer after `debounce`) — `crates/divider-desktop/src/ui/preview.rs`, `crates/divider-desktop/src/ui/editor.rs`.
- [ ] T013 [US1] Changes on disk for previews (contracts/desktop.md "Changes on disk"): reload in the background keeping `ZoomState`, failure keeps the old picture with "Could not reload", deleted → 016 bar; check that the explorer, quick open, search, the Changes list and diff cards (017 `DiffCardEvent::OpenFile`) all reach `editor::open` for images (fix any path that still special-cases binary files) — `crates/divider-desktop/src/ui/editor.rs`, `crates/divider-desktop/src/ui/changes.rs`.

**Checkpoint (MVP)**: xwin clippy clean, desktop pure tests green; quickstart §2 rows 1–8 ready for the owner.

## Phase 4: User Story 2 — Read Markdown beside its source (P2)

- [ ] T014 [P] [US2] Links and document images `preview::links` (data-model.md): `normalise` (percent-decoding, `?`/`#` stripped, `.`/`..`, refusal above the root, absolute/drive/UNC/scheme refused, Windows hosts with `\`), `resolve_image` (`Host`, `Data` ≤ 4 MiB with base64 and percent forms, `Blocked{http,https,file,unc,other,too_large}`), `resolve_link` (`Host`, `External` for http/https/mailto, `None`); tests: table of ~40 cases for Unix and Windows hosts — `crates/divider-desktop/src/preview/links.rs`.
- [ ] T015 [P] [US2] Markdown helpers `preview::markdown`: `block_map` from `markdown::to_mdast` positions of top-level nodes (front matter, lists, tables, fenced code), `block_for_line`, `debounce(len)`; tests: line → block for a mixed document, empty document, document edited at the top — `crates/divider-desktop/src/preview/markdown.rs`.
- [ ] T016 [US2] `RenderedView` (contracts/desktop.md "Links and images in documents"): `TextViewState` markdown/html with `set_text`, `image_source` resolver backed by a per-document loader (≤ 50 images, `read_bytes(…, 16 MiB)`, decode under T008/T009 bounds, `ImageSource::Custom` pending/ready/failed), `.link` (plain text for `None`), `.link_tooltip`, `.on_link_click` (host → `editor::open` Preview on the same host; external → `cx.open_url`) — `crates/divider-desktop/src/ui/preview_text.rs`.
- [ ] T017 [US2] Markdown in the editor card: `Code | Side by side | Preview` switch, 50/50 split with the 016 editor, refresh after `debounce`, scroll sync editor → preview, Ctrl+K V and persistence (`preview.markdown_side`), Preview mode for large-view Markdown ≤ 4 MiB — `crates/divider-desktop/src/ui/editor.rs`, `crates/divider-desktop/src/ui/preview_text.rs`.

## Phase 5: User Story 3 — Look at a CSV as a table (P2)

- [ ] T018 [P] [US3] CSV core `preview::csv` (data-model.md "CSV", research R7): `detect_encoding` (BOMs, UTF-8 validity, `chardetng`), `decode`, `sniff` (64 records, quote-aware, ties `,` `;` `\t` `|`, `.tsv` → tab), `parse` with `csv-core` into offsets (doubled quotes into `unescaped`, CR/LF/CRLF, ragged rows, limits 1,000,000 × 1,000, cancel flag every 64 KiB), `Table::cell`; tests: RFC 4180 examples (quoted separators, quotes, line breaks), Excel `;` export in Windows-1250 with "Zażółć gęślą jaźń" round-tripped, UTF-16LE BOM, UTF-8 BOM stripped, ragged rows, a single-column file, 1,000,001 rows → truncated flag, cancel stops — `crates/divider-desktop/src/preview/csv.rs`.
- [ ] T019 [US3] CSV view helpers in the same module: `sort` (numbers before text, comma decimals only with `;`, stable, header excluded), `column_widths` (first 200 rows, clamp), `column_name` (A…Z, AA…), cell display cut at 10,000 chars; tests: mixed numeric/text column, negative and decimal numbers, `1,5` with `;` vs `,`, stability, names past Z — `crates/divider-desktop/src/preview/csv.rs`.
- [ ] T020 [US3] `TableView` (contracts/desktop.md "CSV"): `DataTable` delegate over `Table`, row numbers, sticky header, sort cycle with background sort > 100,000 rows, delimiter and encoding menus (re-parse in the background, keep the old table until ready), header toggle, truncation note, copy cell/rows, accessible label, reload on change keeping sort, delimiter, encoding, header toggle and scroll row (clamped), `Table | Code` switch with the editor buffer feeding the table after `debounce` — `crates/divider-desktop/src/ui/preview_table.rs`, `crates/divider-desktop/src/ui/editor.rs`.

## Phase 6: User Story 4 — Switch an HTML file between page and code (P3)

- [ ] T021 [US4] HTML in the editor card: `Page | Code` switch persisted in `preview.html_view`, Page = `RenderedView` html of the buffer with the "Simplified page" notice, large-view HTML ≤ 4 MiB as Page only, "Open in browser" (`ensure_local` → `open_with_system`) with the contract tooltip — `crates/divider-desktop/src/ui/editor.rs`, `crates/divider-desktop/src/ui/preview_text.rs`.
- [ ] T022 [P] [US4] HTML security fixture test (pure): a document with `<script>`, `<style>`, `<link rel=stylesheet href=http…>`, `<iframe>`, `<img src=http…>`, `<img src="\\host\share\a.png">`, `<img src=data:…>`, `<img src=../img/a.png>`, `<a href=javascript:…>` run through `resolve_image`/`resolve_link` for every `src`/`href` extracted with `html5ever` (already locked through gpui-base; dev-dependency) — only the data and relative images and no `javascript:` link survive — `crates/divider-desktop/src/preview/links.rs`.

## Phase 7: User Story 5 — Read a PDF (P3)

- [ ] T023 [US5] **Gate**: add `hayro = { version = "0.9", features = ["embed-fonts"] }`; `scripts/xwin.sh clippy`; build the Windows release desktop once and record the `divider-desktop.exe` size delta in research.md R4 (budget ≤ 4 MiB; over → stop and ask Main whether to switch to pdfium-render); unit test renders fixtures (hand-written ASCII PDFs: text page, vector page, two pages of different sizes, broken xref; `locked.pdf` ≤ 10 KB with a user password, produced by a short Python script implementing the standard security handler, committed next to it) and records which open, which fail with which error (an empty-password encrypted file that hayro cannot open is also "password-protected" in the UI) — `crates/divider-desktop/Cargo.toml`, `crates/divider-desktop/tests/fixtures/preview/`, `crates/divider-desktop/src/preview/pdf.rs`, `specs/022-file-preview/research.md`.
- [ ] T024 [US5] PDF layout and queue (pure): `PdfLayout`, `PdfZoom`, `page_scale`, `visible_pages` (± 1), `page_at`, `Queue` (newest first, dedup by page, stale generations dropped), go-to-page parsing (1–M); tests — `crates/divider-desktop/src/preview/pdf.rs`.
- [ ] T025 [US5] PDF worker: thread owning the parsed document, requests over a channel, render at ≤ 8,192 px, `catch_unwind` per page, open errors `Encrypted`/`Damaged`, results with generation; UI-side 10 s page timeout marking; tests on the T023 fixtures (pages render with expected sizes, panic-free on the broken file, stale requests skipped) — `crates/divider-desktop/src/preview/pdf.rs`.
- [ ] T026 [US5] `PdfView` (contracts/desktop.md "PDF"): page list with placeholders, requests for visible pages, zoom controls and Ctrl+wheel, Page Up/Down/Home/End, Ctrl+G input, "Page N of M", open errors with actions, reload keeping the page — `crates/divider-desktop/src/ui/preview_pdf.rs`, `crates/divider-desktop/src/ui/editor.rs`.

## Phase 8: User Story 6 — Check a video or audio file and play it (P4)

- [ ] T027 [P] [US6] Protocol: `media.rs` with every type of data-model.md "Protocol", `STREAM_MEDIA_PROBE`, limits; `rpc.rs` `capability::MEDIA`, codes 140–144 (`code::MEDIA_*`), 145–149 reserved in the comment; tests: serde round trips, `PosterPlan` snake_case, unknown fields ignored, absent `poster` param = true — `crates/divider-proto/src/media.rs`, `crates/divider-proto/src/rpc.rs`, `crates/divider-proto/src/lib.rs`.
- [ ] T028 [US6] Host media service (contracts/media-stream.md): tool lookup through `lsp::env`/`lsp::discover::which_in` with 60 s re-check, `parse_ffprobe` (recorded JSON fixtures: H.264 MP4, VP9 WebM, MKV with 2 audio + subtitles, MP3 with cover, WAV, rotated phone video, garbage/empty JSON), `poster_seek`, command lines, child hygiene (cleared env, null stdin, output caps, 10 s/15 s limits, process group kill / 007 job object), 2 slots + 8 queued (`MEDIA_BUSY`), stream opener with refusals, capability `media` announced with `streams`+`files`, refusal `MEDIA_UNSUPPORTED` without negotiation, log lines with outcome and duration only (no tags, no stderr text: FR-036); tests in-process with fake `ffprobe`/`ffmpeg` shell scripts on a temp PATH: details + poster, no ffprobe → `MEDIA_NO_TOOL`, no ffmpeg → `poster: no_tool`, sleeping ffprobe killed at the limit → `MEDIA_TIMEOUT` and no process left, oversize output → failure, CANCEL kills, 11 parallel → one `MEDIA_BUSY`, folder → `WRONG_KIND`; `#[ignore]` test with the real ffmpeg on the VPS generating a 2 s `testsrc` MP4 — `crates/divider-core/src/media.rs`, `crates/divider-core/src/server.rs`, `crates/divider-core/src/lib.rs`.
- [ ] T029 [P] [US6] Relay and host links do not forward `media.probe` (as `fs.*`): test through an instance relay and a host link that the open is refused, not forwarded — `crates/divider-core/src/relay.rs`, `crates/divider-core/src/hostlink.rs`.
- [ ] T030 [US6] Client `media_probe`/`has_media` (contracts/client-api.md): header, optional poster line + bytes, poster error, one retry after a cut; `MEDIA_UNSUPPORTED` client-side without sending; tests with the in-process daemon and the fake tools — `crates/divider-client/src/media.rs`, `crates/divider-client/src/lib.rs`.
- [ ] T031 [P] [US6] Media card model `preview::media`: `duration_label`, `codec_label`, `channels_label`, `facts` for video/audio, sizes; tests: table of codec names, 0 s/59 s/1 h durations, missing fields omitted, 29.97 fps formatting, rotation note — `crates/divider-desktop/src/preview/media.rs`.
- [ ] T032 [US6] `MediaView` (contracts/desktop.md "Media card"): on open `fs_stat` + `media_probe` in parallel (no file read), states Probing/Ready/NoTool/Old/Failed, poster decode through T008 bounds, Play via `ensure_local` with progress/Cancel (files > 4 GiB: Download to… instead), cache hit shortcut, open with system app, re-probe on `fs.changed` and once after reconnect, cancel on tab close — `crates/divider-desktop/src/ui/preview.rs`, `crates/divider-desktop/src/ui/editor.rs`.

## Phase 9: User Story 7 — Open host files from links and with system apps (P4)

- [ ] T033 [P] [US7] `terminal::links::file_link(url, host_names)`: empty authority, `localhost`, host names (case-insensitive) → `Host(path)` decoded with the OSC 7 decoder (percent-encoding, `/C:/…` drive form), other authority → `OtherMachine`, non-file → `NotFile`; tests — `crates/divider-desktop/src/terminal/links.rs`.
- [ ] T034 [US7] Terminal Ctrl+click routing: `file://` links emit an open-host-file event handled by the workspace (`open_document` on the session's host, Preview mode) or a notification for another machine; http/https/mailto unchanged — `crates/divider-desktop/src/terminal/state.rs`, `crates/divider-desktop/src/ui/pane.rs`, `crates/divider-desktop/src/ui/workspace.rs`.

## Phase 10: Polish & cross-cutting

- [ ] T035 [P] Sample generator for quickstart §2: `scripts/preview-samples.sh <dir>` writing exactly the files the quickstart names — with `ffmpeg`: `shot.png`, `shot2.png`, `portrait.jpg` (rotation tag), `spinner.gif`, `alpha.webp`, `favicon.ico`, `old.bmp`, `img/diagram.png`, `demo.mp4` (H.264 + AAC, 10 s, 1280 × 720), `clip.webm` (VP9), `song.mp3` (tags + cover); with `printf`/`python3`: `bomb.png` (30000² IHDR, tiny IDAT), `icon.svg`, `hostile.svg` (file/UNC/http hrefs), `README.md` (+ `docs/other.md`, relative/remote/data images, links), `CHANGELOG.md`, `report.html` (script, iframe, remote image, local image), `excel-pl.csv` (Windows-1250, `;`, column `Kwota`), `big.csv` (500,000 rows), `paper.pdf` (multi-page text PDF), `notes.sh`; `locked.pdf` copied from the T023 fixture — `scripts/preview-samples.sh`.
- [ ] T036 Accessibility and DESIGN pass over every preview view: names/roles (contracts/desktop.md), focus order, keyboard-only walkthrough in the code paths, no warm colour, reduce motion respected (animations, skeletons); fix findings — `crates/divider-desktop/src/ui/preview*.rs`.
- [ ] T037 ADR-033 checked against the final contracts and implementation (Polish ADR text in `docs/decisions.md`; add the "Stan" line), research "Decisions taken during implementation" if any — `docs/decisions.md`, `specs/022-file-preview/research.md`.
- [ ] T038 Gate before commit: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` (Linux), `scripts/xwin.sh clippy`, tests of proto/core/client/desktop (`--no-default-features`) touched; `cargo test -p divider-core media -- --ignored` with the VPS ffmpeg; Windows artifact to `artifacts/022/` for the owner — workspace.

## Dependencies & Execution Order

- Phase 1 → Phase 2 → stories. Within Phase 2: T002, T003, T004, T006 in parallel; T005 after T004;
  T007 after T002–T006.
- US1 (T008–T013) is the MVP and also provides the bounded decoders US2/US4 (document images) and US6
  (posters) reuse: T008/T009 before T016 and T032.
- US2 and US3 are independent of each other after US1; T014 before T016; T016 before T021 (US4 reuses
  `RenderedView`).
- US5: gate T023 → T024 → T025 → T026 (one module `preview/pdf.rs`, sequential).
- US6: T027 → T028 → T030 → T032; T029, T031 in parallel after T027.
- US7 independent after Phase 2 (T033 anytime).
- Polish after the stories it covers; T038 last.

### Parallel opportunities

- After T001: T002 ∥ T003 ∥ T004 ∥ T006.
- US1: T008 ∥ T009 ∥ T010, then T011 → T012 → T013.
- US2 ∥ US3 (different files) once US1 lands; T014 ∥ T015 ∥ T018.
- US6 host side (T027–T030) can be built by another agent while US2–US5 desktop work proceeds (different crates); avoid simultaneous cargo builds on the shared target dir.

## Implementation Strategy

1. **MVP** = Phases 1–3: images from every entry point, bounded and safe, with "Open with system app".
   Stop, xwin clippy, hand quickstart §2 rows 1–8 to the owner.
2. Add US2 + US3 (Markdown, CSV), then US4 (HTML), then US5 (PDF, after its gate), then US6
   (media, the only protocol change), then US7 (terminal links).
3. Each story ends with xwin clippy and its quickstart rows; ADR-033 status updated at the end.
