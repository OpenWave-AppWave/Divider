# Contract: Desktop paste and drop

Implements FR-009–FR-015 in `crates/divider-desktop`. Look and words follow DESIGN.md
("Obserwatorium") and `.impeccable/surfaces/crates-divider-desktop-src-ui-mod-rs.md`; key rules
extend spec 001 (`terminal/clipboard.rs`, `terminal/mod.rs`) and spec 008 `contracts/desktop-ui.md`.

## Clipboard classification (`terminal/paste.rs`, pure, unit-tested)

| Clipboard entries | Class |
|---|---|
| any `String` entry with non-empty text | Text |
| else any `ExternalPaths` | Files (every path) |
| else an `Image` | Image (format, bytes) |
| else | Nothing |

`ClipboardItem::text()` is not used for this (it falls back to concatenated paths).

## Triggers

| Gesture | Text | Files / Image | Nothing |
|---|---|---|---|
| `Paste` action: Ctrl+Shift+V, Shift+Insert, Cmd+V (macOS); right click / Shift+right click per spec 001 routes | paste text (today) | upload flow | nothing |
| Ctrl+V; Alt+V (Windows, Linux) — `image_paste_keys` on | key to the program (today) | upload flow, key consumed | key to the program |
| Ctrl+V; Alt+V — `image_paste_keys` off | key to the program | key to the program | key to the program |
| Files dropped on a terminal pane | — | upload flow (dropped paths) | — |

Ctrl+V/Alt+V are checked in the terminal's key handler before the key encoder (no GPUI key
binding): when the check does not take the key, the encoder receives it exactly as before.

## Upload flow

1. Build items: Image → PNG/JPEG/WebP/GIF as is; BMP and TIFF converted to PNG; SVG/ICO/PNM →
   notification "This image format (SVG) cannot be pasted; copy it as PNG". Files → each path in
   order; folders → notification "<name> is a folder; drop files" (others continue); content read
   from disk when the item starts; kind from `sniff_mime`.
2. Check limits before any upload: notification "<label> is 34 MB; the limit is 20 MB".
3. The pane's session (its host's `Client`) is the target; a pane without a live session →
   notification "Not connected to <host>".
4. For each item: `paste_upload` → `paste_text(text)`. Jobs of one pane run one at a time, in
   order (a second Ctrl+V queues).
5. Failure: notification "Paste failed: <reason>" (the daemon's message), or "Pasted 2 of 3;
   report.pdf failed: <reason>"; remaining items dropped.

## Progress (pane header)

Shown when a job is still running 300 ms after it started, left of the status phrase in the pane
header (spec 008 header, 12 px, muted text): `Uploading image · 1.2 of 3.4 MB` / `Uploading 2 of 3
files · 0.4 of 8.0 MB`, followed by a gpui-kit ghost icon button (close icon, tooltip and
accessible label "Cancel paste"). Esc cancels while the progress is shown and is then not sent to
the program; at other times Esc goes to the program as usual. No colour (DESIGN.md "colour lives
in marks"); no animation besides the changing numbers.

## Drop target

While external files are dragged over a terminal pane: the card's hairline becomes a 1 px
text-colour inner ring and a centred overlay label (overlay glass 97 %, radius 14, 13 px text)
reads `Paste 2 files into <agent or session name> on <host>`. It disappears on leave or drop. The
label uses the existing overlay surface (DESIGN.md: overlays 97 %), so no new surface or text
colour needs a contrast test.

## Setting

`desktop.json` gains `"image_paste_keys": true` (serde default true). The command palette's
Commands group lists one entry, worded by state: "Turn off image paste on Ctrl+V and Alt+V" /
"Turn on image paste on Ctrl+V and Alt+V". The change applies at once and is saved.

## Accessibility

Keyboard-complete (Ctrl+Shift+V pastes images without a mouse; Esc cancels); every message is
text, never colour alone; the cancel button has an accessible label; contrast of the progress text
is muted on the header surface, already tested in `glass.rs` (no new text colour or surface).

## Tests

Headless/unit: classification table; key routing (Ctrl+V/Alt+V with Text/Nothing/setting off →
key encoder input identical to today, SC-002; with Image/Files → upload requested); BMP→PNG and
TIFF→PNG conversion; job queue order and cancel; progress text thresholds; settings round trip
with the new field (old files without it → true).
