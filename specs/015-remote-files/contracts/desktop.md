# Contract: Desktop — explorer, file card, quick open, search, transfers

Implements FR-020–FR-030 in `crates/divider-desktop/src/files/`. Look and words follow DESIGN.md
("Obserwatorium"), the direction contract (`.impeccable/surfaces/crates-divider-desktop-src-ui-mod-rs.md`)
and spec 008 `contracts/desktop-ui.md`; components from gpui-kit 0.11 (read the gpui-kit Coding
and Design Guides before implementing; verify every API in the vendored sources — never invent
one). Drag-out: contracts/drag-out-windows.md. Types: data-model.md "Desktop".

## Layout (1440 × 900 reference)

| Region | Geometry | Surface |
|---|---|---|
| Sidebar card | unchanged (spec 008) | sidebar (30 %) |
| Explorer card | dock Left placement, x = sidebar right + 8, width 280 (200–480, drag handle), same top/bottom as the content card; radius 12; hidden → content card takes the space | sidebar tint (ink 30 %), follows the slider like the sidebar |
| Content cards | the dock's split tree (terminal panes, file cards) | content (t) |

Edges as every card (hairline + catch-light). Visibility (Ctrl+Shift+E, palette "Show files" /
"Hide files") and width persist in `desktop.json` (`explorer.visible`, `explorer.width`).

## Explorer card

**Header (42 px)**: left a two-item switch "Files" · "Search" (text buttons; active = text
colour SemiBold 13 px, inactive = muted; keyboard: Tab focus, Enter/Space selects; Ctrl+Shift+E /
Ctrl+Shift+F select directly). Right: Refresh (gpui-kit ghost icon button "Refresh", F5) and a
"…" menu (Open folder…, Upload files…, Upload folder…, Collapse all, Hide files).

**Root line (32 px, under the header, Files mode)**: host label (muted) · root folder name
(SemiBold, tooltip = full path) · right: "Following <agent or session name>" (muted 12 px) or,
when pinned, a ghost button "Follow focused session".

**Root rules**: `Following` — the focused pane's session: `SessionInfo.project`, else `cwd`, else
`fs.info.home`; focusing a file card or an empty state keeps the root. "Open folder…" → overlay
(97 %, 520 px) with a path input (accepts `~`) and the host's recent roots (≤ 10, from
`explorer.recent_roots`), Enter → `fs.list` check (errors inline: "No such folder on <host>") →
`Pinned`. No session and nothing pinned → home of "This computer".

**Tree** (gpui-kit `Tree` over `TreeState`; research R12):
- Row 28 px: indent 12 px per level, chevron for folders, icon (folder / folder-open / file /
  link from the gpui-kit icon set), name 13 px. Selection = text 7 % fill (sidebar rule), hover =
  text 4 %.
- Ignored entries: name in the recency floor colour (DESIGN.md "Brightness is recency": the
  dimmest colour keeping 4.5:1 on the sidebar surface at the thinnest glass) — no new colour, no
  new contrast test needed; tooltip and accessible name end with "— ignored by .gitignore"
  (`.git`: "— repository data").
- Links: icon with the link glyph; tooltip "Link to <target kind>" / "Broken link". Lossy names:
  muted, tooltip "Name is not valid Unicode; Divider cannot open it", actions disabled.
- Placeholders: "Loading…" (muted) while a folder loads; "(empty)" (muted) for empty folders; "Show
  N more" (button look) after 5,000 entries — loads the next page; folder errors as a muted row
  with the message ("Permission denied").
- Expand → `fs.list` + `fs.watch`; collapse → `fs.unwatch`. `fs.changed` paths → re-list those
  folders / re-stat files; `rescan` or reconnect → re-list every expanded folder. Selection and
  expansion survive reloads (selected path re-applied; a vanished selection moves to its parent).
- Disconnected host: tree kept, root line shows "Disconnected" in the error colour, actions
  disabled except Refresh; on reconnect everything is re-read.
- Not live (watch refused): no new mark (DESIGN.md); the row's tooltip adds "Not updated live
  (system limit); press F5 to refresh" and the root line shows "Some folders are not live" (muted).
- Host without `files`: card body shows "<host> runs an older Divider without file features.
  Update it from the Hosts view." (muted, centred).

**Keyboard** (when the tree is focused): ↑/↓ move, ←/→ collapse/expand (Tree defaults), Enter
open (file) / toggle (folder), Ctrl+Enter open to the side, F2 rename, Delete delete, F5 refresh,
Shift+F10 or the Menu key opens the context menu, Ctrl+P quick open.

**Context menu** (gpui-kit `context_menu` on the Tree):

| Item | File | Folder | Action |
|---|---|---|---|
| Open | ✓ | | file card (reused) |
| Open to the side | ✓ | | new file card split right of the focused card |
| New file… / New folder… | ✓ (in parent) | ✓ | name dialog → `fs.create` → select + (file) open |
| Upload files… / Upload folder… | (parent) | ✓ | `cx.prompt_for_paths` (files, multiple / folder) → upload flow |
| Download to… | ✓ | ✓ | download flow |
| Find in folder | | ✓ | Search mode with include `<rel>/**` |
| Copy path / Copy relative path | ✓ | ✓ | clipboard (host-native form; relative to the root) |
| Rename… (F2) | ✓ | ✓ | dialog, input pre-filled, file stem selected → `fs.rename` |
| Delete… (Del) | ✓ | ✓ | confirmation → `fs.delete` |
| Refresh (F5) | | ✓ | re-list |

Dialogs are gpui-kit dialogs on the overlay surface (97 %). Name dialog errors appear inline under
the input (daemon message). Delete confirmation: title "Delete <name>?", body "This permanently
deletes <name> on <host>." — for folders "This permanently deletes the folder <name> and
everything in it on <host>." plus "It holds N items." when the folder is loaded (its direct
entries; no recursive count, which could take long on large folders); buttons "Delete" (danger
style from the theme) and "Cancel" (default focus).

**Move by drag** inside the tree: dragging a row onto a folder row (or the root line) highlights
the target (1 px text-colour inner ring, as 012's drop target); drop → confirmation "Move <name>
into <folder>?" → `fs.move`. Dropping onto its own parent or itself does nothing.

## Upload (drop-in and pickers)

- External files dragged over the explorer: the row under the pointer (a folder, or a file's
  parent; empty space = root) gets the inner ring and an overlay label (97 %, radius 14, 13 px):
  "Upload 3 items to <folder> on <host>". Paths under `%TEMP%\Divider\drag\` are ignored (own
  drag-out returning, contracts/drag-out-windows.md).
- Drop / picker → preflight `fs.stat` of `<dir>/<name>` for every item → conflicts dialog when
  any exist: "2 items already exist in <folder>" with the names (≤ 5, then "and N more"), buttons
  "Replace" (hidden when a conflicting item is a folder), "Keep both", "Skip", checkbox "Apply to
  all conflicts" (on). Then each item is queued (TransferList).
- Terminal panes keep spec 012's drop behaviour (paste into the session).

## Download to…

`cx.prompt_for_paths(directories: true, multiple: false)` → local conflicts (same dialog wording,
local folder) → queued. Completion notification: "Downloaded <name> to <folder>" (+ "· 2 names
changed for Windows", "· 3 links skipped") with button "Show in folder" (`cx.reveal_path`).

## Transfers (explorer footer)

- Collapsed header row "Transfers · 2 running" (muted 12 px, chevron); expanded list ≤ 5 rows,
  scrolls beyond. Hidden when empty.
- Row (40 px): direction icon (upload/download from the icon set), name (13 px), second line
  "1.2 of 3.4 GB · 12 MB/s" / "Checking…" (hashing before upload) / "Waiting for <host>…" /
  "Queued" (muted 12 px), gpui-kit progress bar (neutral text colour, no hue), cancel ghost icon
  button (accessible label "Cancel upload of <name>" / "Cancel download of <name>").
- Failed rows: second line "Failed: <reason>" in the error colour plus "Retry" and "Dismiss";
  finished rows show "Done" and disappear after 60 s.
- One running transfer per host and direction (research R14); the rest "Queued".

## File card

Superseded by spec 016: the editor card (`specs/016-editor-lsp/contracts/desktop.md`) replaces it.

- Dock card like a terminal pane; title-bar tab = file icon + file name (tooltip: path on host).
- Header (42 px, spec 008 pane header metrics): name SemiBold · relative folder · host (muted) ·
  right: state phrase — "Read-only" (muted) normally, "Reloaded · 3s" (muted, after an automatic
  reload), "Deleted on disk" (error colour), "Not connected" (error colour); for lossy text "Not
  UTF-8 — shown with replacement characters" (muted).
- Body: gpui-kit code input (multi-line, read-only, line numbers, soft wrap off, Geist Mono 13.5 px,
  content tint per DESIGN.md "Terminals" background rules), built-in find (Ctrl+F) and copy.
  Opening at a line scrolls it to the upper third and selects the match (search) or the line
  (`:N`).
- Content comes from `read_file(path, 4 MiB)`: over 4 MiB (or binary) the client stops after the
  header, so large files are never transferred for a preview.
- Binary / too large (> 4 MiB or > 50,000 lines): centred "Binary file · 2.3 MB" / "Too large to
  preview · 12 MB" (16 px SemiBold heading style of the empty state) and a primary button
  "Download to…".
- Live: the card watches its file; `fs.changed` → `read_file`; a new etag → content replaced,
  scroll position kept (line-based), phrase "Reloaded · <age>"; gone → "Deleted on disk", content
  kept. The card unwatches on close.
- Reuse: Open replaces the most recently focused file card's file (its watch moves); "Open to the
  side" creates a new card split right of the focused card (spec 008 split rules). Closing a card
  (Ctrl+Shift+W) only closes the view.

## Quick open

- Ctrl+P (explorer, file cards, empty state), Ctrl+Shift+P everywhere, Cmd+P on macOS, palette
  "Go to file…". gpui-kit `Command` overlay like the palette (600 px, 97 %, same shadow and
  scrim), placeholder "Go to file in <root name> on <host>…".
- Each keystroke → `fs.find {root, query, limit: 50}` (the query without a trailing `:N`);
  out-of-order answers dropped by sequence number; while `complete` is false the query repeats
  every 250 ms and the footer says "Indexing… 12,345 files".
- Row (two lines, 46 px): file name with matched characters SemiBold text colour and the rest
  regular text; second line the folder part of `rel` (muted) with its matched characters in text
  colour SemiBold. No colour-only emphasis.
- Empty query: files opened in this window under this root (≤ 20, most recent first), else the
  hint "Type to find among <indexed> files".
- Enter opens (reused card), Ctrl+Enter to the side; `name:42` opens at line 42. Footer: "↑↓
  select · ↵ open · Ctrl ↵ to the side · Esc close" and, when `capped`, "Showing files from the
  first 300,000".

## Search panel (explorer card, Search mode)

- Inputs: query (gpui-kit input, placeholder "Search in <root name>"), three toggle icon buttons
  with tooltips and accessible labels: "Match case", "Match whole word", "Use regular expression";
  a second input "Files to include" (placeholder "e.g. src/**, *.rs"); checkbox "Include ignored
  files". Enter runs at once; typing runs after 300 ms of no input when the query has ≥ 2
  characters; any edit cancels the running search first; Esc cancels.
- Summary line (muted 12 px): "Searching… 1,204 files" / "48 results in 12 files · 0.4 s" /
  "Showing the first 10,000 results — refine the search" / "No results" / the refusal message
  (invalid regex) in the error colour.
- Results (virtualized list): file row (name SemiBold, folder muted, count right muted, chevron
  to collapse), match rows (line number muted, right-aligned tabular, 12 px mono; text Geist Mono
  12 px muted with matched ranges in text colour SemiBold); "more matches in this file" row when
  `more`. Click / Enter → file card at that line with the match selected.
- Reconnect during a search → re-run once (results replaced).

## Keys (added to `keys.rs` and the spec 008 key table)

| Key | Action | Scope |
|---|---|---|
| Ctrl+Shift+P (Cmd+P) | quick open | global |
| Ctrl+P | quick open | explorer, file card, empty state (never a terminal) |
| Ctrl+Shift+F (Cmd+Shift+F) | search panel | global |
| Ctrl+Shift+E (Cmd+Shift+E) | show / hide explorer (focus it when shown) | global |
| F2, Delete, F5, Enter, Ctrl+Enter, Shift+F10 | explorer actions | explorer tree |

`keys.rs` tests: none equals `ctrl-k`, `ctrl-p` is never bound in the terminal context, all
global keys distinct from terminal bindings (spec 001 list).

## Accessibility

Keyboard-complete (every action above has a key or a menu reachable by keyboard); ignored state,
link state, transfer state and errors are text (tooltips, accessible names, phrases), never colour
alone; buttons have accessible labels; no new text colour or surface (ignored = recency floor
already tested on the sidebar surface; file card = content surface; overlays 97 %), so `glass.rs`
tests stay as they are; reduced motion: no animations added (progress bars change value only).

## Tests (headless / unit)

Explorer model: root resolution (project → cwd → home; pinned survives focus changes), placeholder
items (unloaded, empty, paging), selection re-applied after `set_items`, `fs.changed` → re-list
only affected folders, rescan → all expanded, disconnected state; upload preflight and conflict
decisions ("Replace" hidden for folders, apply-to-all); transfer queue (one per host and direction,
resume on reconnect, finished removal after 60 s with an injected clock); quick open sequence
dropping and `:N` parsing; search debounce and cancel-on-edit; file card view choice (binary,
4 MiB, 50,000 lines, lossy) and reload keeping the line; keys tests above; settings round trip with
the new fields (old files → defaults).
