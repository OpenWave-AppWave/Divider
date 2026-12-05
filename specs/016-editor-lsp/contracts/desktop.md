# Contract: Desktop — editor card, language features, problems, keys

Implements FR-001–FR-014, FR-024–FR-026 in `crates/divider-desktop/src/editor/` and replaces 015's
`files/file_card.rs` (015 contracts/desktop.md "File card" is superseded by this file; 015's explorer,
quick open, search panel and transfers are unchanged except where stated). Look and words follow
DESIGN.md, the direction contract (`.impeccable/surfaces/crates-divider-desktop-src-ui-mod-rs.md`)
and spec 008 `contracts/desktop-ui.md`; components from gpui-kit 0.11 (read the gpui-kit Coding and
Design Guides first; verify every API in the vendored sources — research R11 lists what was read).
Types: data-model.md "Desktop".

## Opening files

`editor::open(cx, OpenRequest {host, path, position: Option<Range<LspPosition or line>>, mode:
Preview | Pinned | ToTheSide, origin: Option<LspKey> /* navigation from a server */})` — the one entry
point used by 015's explorer, quick open and search, by Problems, references, definitions and later
specs (017 "open in editor").

1. A document for `(host, path)` already in the window → focus its tab (pin it when `mode` is not
   `Preview`) and move to `position`.
2. Else target card: `ToTheSide` → new editor card split right of the focused card; else the most
   recently focused editor card; none → new card split right of the focused card (015 placement).
3. `Preview` replaces the card's preview tab (a modified preview tab cannot exist: editing pins it);
   `Pinned` adds a tab after the active one.
4. Load: `read_file(path, 64 MiB)` → view choice:
   - binary or > 64 MiB → Summary (015 wording: "Binary file · 2.3 MB" / "Too large to open · 120 MB",
     primary "Download to…");
   - not valid UTF-8 → Editor, read-only, header "Not UTF-8 — read-only";
   - over the editable limits (> 4 MiB, > 50,000 lines or a line > 20,000 chars) → Large view;
   - else Editor (decode, line endings, BOM, indentation: research R12).
5. Editor documents start language sync (below) and are added to the window's watch set
   (`fs.watch`), removed on close.

Explorer single click, quick open Enter, search result → `Preview`; explorer double-click → `Pinned`;
Ctrl+Enter (quick open, explorer) and "Open to the side" (context menu) → `ToTheSide`; definition,
reference, problem → `Preview` (an already open target is focused by rule 1 without un-pinning it).

## Editor card

Dock card (008 rules: rounded 12, hairline + catch-light, content surface at the slider's opacity,
8 px gaps; drag its tab strip's empty area to move/split as 008 card headers). Rows:

| Row | Height | Content |
|---|---|---|
| Tab strip | 32 px | tabs (below), horizontal scroll when overflowing, the active tab kept visible |
| Path bar | 28 px | left: relative folder (relative to the explorer root when inside it, else the absolute folder with `~`) · host (muted 12 px); right (muted 12 px, `·`-separated): state phrase, server state, language, `Ln 12, Col 4`, indentation (`Spaces: 4` / `Tabs`), `CRLF` / `UTF-8 BOM` / `Mixed line endings` when applicable |
| Bar (optional) | 36 px | conflict / deleted / not-editable bar (below), raised tint 55 % × t/0.85 like the active tab chip |
| Body | rest | editor (gpui-kit code editor, Geist Mono 13.5 px, line numbers, folding, indent guides, soft wrap per setting) / large view / summary |

**Tab** (28 px, max 200 px, ellipsis + tooltip with full path and host): file icon (gpui-kit set) ·
name; active = raised chip with hairline and catch-light (as title-bar tabs); inactive = muted label;
preview = muted label (accessible name ends "preview"); modified = drawn filled 8 px dot in text
colour replacing the close button (close button shows on hover or keyboard focus); accessible name
"<name>, modified". Middle click or Ctrl+W closes; double-click pins.

**Title-bar tab of the card**: file icon · active file name; the drawn modified dot when the active
document is modified; tooltip lists the card's files (≤ 10, then "and N more").

**State phrases** (right of the path bar): "Saving…", "Reloaded · 3s" (muted, 10 s), "Changed on disk"
(error colour), "Deleted on disk" (error colour), "Not connected" (error colour), "Read-only — Not UTF-8"
(muted), "Large file — read-only · 312,004 lines" (muted).

**Server state** (button look, opens a menu): "rust-analyzer" (ready), "rust-analyzer · Indexing 45 %"
(from `$/progress`: title + percentage/message), "Starting rust-analyzer…", "rust-analyzer restarting…",
"rust-analyzer failed" (error colour), "rust-analyzer stopped" (stopped from the CLI or another
window; documents stay without language features until Restart), "No language server" (tooltip: "Looked for pyright-langserver,
basedpyright-langserver, pylsp on vps"), "Language servers off on <host>", "Language features need a
newer Divider on <host>", "Open a file inside a project folder for language features"; nothing for
plain-text files. Menu: "Restart language server" (`lsp.stop {id}`, then re-open the stream and
documents), "Open server log" (opens the log path as a pinned read-only editor tab: path from
contracts/servers.md "Logs"), "Copy root path".

## Saving

- Ctrl+S → save the active document; Ctrl+K S → save all modified documents of the window; palette
  "Save", "Save all".
- Flow (research R12): optional format on save (setting `editor.format_on_save`; skipped when the
  server cannot format; 2 s limit → saved unformatted, notification "Saved without formatting:
  rust-analyzer took longer than 2 s") → `write_file(path, encoded, if_match: base_etag)`.
- Results: success → base etag, saved text, `didSave`, phrase cleared; `CONFLICT` with an etag →
  conflict bar; `CONFLICT` with `etag: null` → deleted bar; other errors → notification "Couldn't save
  <name>: <daemon message>" and the document stays modified; host not connected → notification
  "<host> is not connected. Your changes are kept; save again when it reconnects."
- Read-only documents (not UTF-8, large view): Ctrl+S does nothing, palette item disabled with the
  reason.

## Changes on disk

Every editor and large-view document is watched. On `fs.changed` for its path, a rescan or a
reconnect: `read_file(path, …)` and research R13:

| Situation | Result |
|---|---|
| bytes equal the saved bytes | base etag updated, nothing shown |
| not modified | buffer replaced with the disk text (`replace_all`, undo keeps the previous text), cursor line and scroll restored (clamped), phrase "Reloaded · <age>", language server gets full text |
| modified | conflict bar; buffer untouched |
| file gone | phrase "Deleted on disk"; content kept; modified or not, the deleted bar appears only when the owner saves |
| new version binary / over editable limits | not-editable bar: "The file on disk is now <binary / too large for the editor>." · "Reopen" (closes and opens again with the matching view; asks first when modified) · "Overwrite on disk" |

**Conflict bar** (36 px): text "<name> changed on disk since you opened it. Your changes are kept."
(13 px, text colour) · buttons "Compare", "Reload from disk", "Overwrite on disk" (gpui-kit buttons,
ghost style except Compare as default), close icon button ("Hide this message"). Actions:
- **Compare** → opens (pinned, to the right of the document's tab) a compare tab "<name> (on disk ↔
  yours)": gpui-kit `Diff` in `DiffMode::Split` of the unified patch built with `similar` from the disk
  text (left, header "On disk · changed <age>") and the buffer (right, header "Your changes"); the tab's
  bar repeats "Reload from disk" and "Overwrite on disk"; it closes itself when the conflict resolves.
- **Reload from disk** → dialog "Discard your changes to <name>?" body "The version on disk replaces
  your text. You can undo this." buttons "Reload" (danger) / "Cancel" (default) → `replace_all(disk
  text)`, base = disk etag.
- **Overwrite on disk** → `write_file(if_match: <etag of the disk version shown>)`; success → InSync;
  `CONFLICT` again → bar text updated to the newer version.
- Hide → bar hidden, phrase "Changed on disk" stays; the next save shows it again.

**Deleted bar** (on save of a deleted file): "<name> was deleted on <host>." · "Recreate" (→
`write_file(if_match: null)`; `EXISTS` → it came back: treated as a conflict) · "Close tab".

## Large-file view

Read-only virtualized list (gpui `uniform_list`), one row per line (Geist Mono 13.5 px, line number
gutter muted, lines cut at 10,000 chars with "…"), path bar phrase "Large file — read-only · N lines";
a top bar (36 px) "This file is too large for the editor (<reason>)." with "Open in terminal editor"
(new session tab on the host running 015's editor command, cwd = the explorer root or the file's
folder) and "Edit anyway" (only when ≤ 4 MiB; reopens as editor). Keys: Ctrl+F find bar (literal
input, "Match case" toggle, Enter/Shift+Enter next/previous, "N matches" up to 100,000, matched text
drawn SemiBold text colour on a 22 % text-mix fill like the terminal selection), Ctrl+G go to line,
click / Shift+click / Shift+arrows select whole lines, Ctrl+C copies them, PageUp/PageDown/Home/End.
Reload on change when ≤ 16 MiB (line position kept), else phrase "Changed on disk" with a "Reload"
button. Known limitations: reloads are not debounced (each change event reads the file again), and
"Open in terminal editor" is offered on Unix hosts only (015's editor command is a Unix shell line).

## Language features

**LspHub** (per window and host): for each editor document with `language`:
1. `lsp_resolve([path])` (cached per path until reconnect; `no_server` results are resolved again when
   a document opens after 60 s, so a newly installed server is found) — or, with `origin` = server S and the path
   outside S's root, S itself (navigation rule; `sync.via_navigation`).
2. `available` → get or open the `LspConn` for `(server, root)`; send `didOpen {uri, languageId,
   version: 1, text}` once status is known (queued by the daemon before `ready`); not available →
   server-state text from `reason`.
3. Edits → `didChange` (incremental from `InputEditsEvent`, or full text for `Full`-sync servers and
   after `documentTaken`/reload); save → `didSave`; close → `didClose`; the conn closes with its last
   document.
4. Status `ready` → capabilities and encoding stored; providers installed in each document's
   `EditorState` (`lsp_mut()`): completion (if `completionProvider`), hover, definition, code actions;
   `restarted: true` → every document re-sends `didOpen`; the server's Problems entries are replaced.
5. Host reconnect (or `Closed` with an error) → conns re-opened after the client reconnects,
   documents re-sent; `LSP_START_FAILED`/`failed` → server-state "failed" with Restart; status
   `stopped` not caused by this window's Restart → server-state "stopped" with Restart (no automatic
   re-open, so `divider lsp stop` sticks until the owner acts).

**Diagnostics**: `Diagnostics` events → for open documents, converted to buffer positions and set
through `diagnostics_mut()` (wavy underlines; colours: error = error token, warning = text, info and
hint = muted); hovering shows severity word + message + `source(code)`; all go to `ProblemsModel`.
Servers with `diagnosticProvider` are also pulled (`textDocument/diagnostic`, no `previousResultId`)
300 ms after a document opens or changes (a newer pull of the document cancels the older one) and
on `DiagnosticRefresh`; for such a server the pushed and pulled lists of a file are kept apart and
shown merged (identical entries once); a closed document's pulled entries are dropped. Push keeps
working for every server.

**Completion** (`CompletionProvider`): trigger = server `triggerCharacters` or an identifier
character after an identifier start; Ctrl+Space (`ShowCompletions`); request with `context
{triggerKind, triggerCharacter}`; items with `textEdit` converted to buffer offsets, otherwise
`insertText`/`label` replacing the word before the cursor; `completionItem/resolve` for the selected
item when the server supports it. `additionalTextEdits` (auto-imports) are **not** applied: gpui-kit
0.11 has no completion-acceptance hook (known limitation). A newer request cancels the older one.

**Hover** (`HoverProvider` + keyboard): mouse hover (gpui-kit) and Ctrl+K Ctrl+I (popover anchored
at the cursor, overlay surface 97 %, Esc closes) showing diagnostics at the position first, then the
hover markdown.

**Definition** (`DefinitionProvider` + `show_document` hook): F12 / Ctrl+click; one location →
`editor::open(… Pinned/Preview, position, origin)`; several → picker overlay (gpui-kit `Command`,
600 px, rows "file:line" + line text from `lsp.lines` / open buffers); none → transient note "No
definition found" (muted, 3 s, in the path bar).

**References** (Shift+F12): `textDocument/references {includeDeclaration: true}` → one → open; several
→ the same picker overlay as definitions ("file:line" + line text from open buffers else
`lsp.lines`). Known limitation: not the Search view with "Back to search" planned above.

**Rename** (F2): `prepareRename` when supported (range + placeholder; refusal → note "This symbol
can't be renamed"); a dialog (input pre-filled and selected, Enter rename, Esc cancel) →
`textDocument/rename` (30 s) → apply (Workspace edits). No result → note. Known limitation: a dialog,
not a popover at the symbol.

**Code actions** (Ctrl+. and gpui-kit's menu): `textDocument/codeAction` for the selection (or cursor)
with the overlapping diagnostics; perform: `codeAction/resolve` when `edit` is missing and the server
resolves; apply `edit` (Workspace edits); `command` → `workspace/executeCommand`; a forwarded
`workspace/applyEdit` is applied and answered `{applied: true}` (or `false` with the reason).

**Format** (Shift+Alt+F; palette "Format document"): `textDocument/formatting {tabSize, insertSpaces}`
from the document's indentation → `apply_lsp_edits` as one undo step; no formatting provider → note
"<server> can't format this file".

**Workspace edits** (rename, code actions, applyEdit): research R14 — stale check by revision, open
buffers edited (one undo step each, saved afterwards when they were not modified before), files not
open read/edited/conditionally written (4 at a time), notification "Renamed <old> to <new> in N files"
or "<action title>: changed N files", plus "M files changed meanwhile and were skipped: …" (≤ 5 names,
then "and K more"). `documentChanges` entries other than text edits (create/rename/delete files) are
refused ("Divider can't apply file operations from language servers") — not advertised, so not
expected.

## Problems view (explorer card)

Header switch becomes "Files · Search · Problems" (015 R11 switch); "Problems" carries the count of
listed problems ("Problems 12", accessible "12 problems"). Ctrl+Shift+M (global) shows the explorer
card in Problems mode (toggles back when already shown).

- Top row: three toggle buttons with drawn marks and counts — "× 3" errors, "△ 5" warnings (hollow
  triangle mark), "□ 2" info (hollow square mark) — accessible names "Errors: 3" etc.; all on.
- List (virtualized): file row (28 px: chevron, file name SemiBold, folder muted, counts right) and
  problem rows (28 px: mark, message one line with ellipsis and full tooltip, `source(code)` muted,
  `Ln 12, Col 4` muted right). Sorted by path, then position. ≤ 10,000 rows ("Showing the first 10,000
  of N problems"). `Truncated` → muted row "Some problems were not kept (more than 500 in this file)"
  / "(more than 20,000 from <server>)".
- Activate (click, Enter) → `editor::open(… position = range start, select range)`.
- Empty: "No problems" (muted) — or "No language servers running on <host>" when the hub has none.
- Keyboard (explorer focused, Problems shown): ↑/↓ choose a row (scrolled into view), Enter on a file
  row folds/unfolds it, on a problem opens it; a click also chooses the row. ←/→ are not bound (known
  limitation).
- Marks: error × in the error colour, warning hollow triangle in the text colour, info hollow square in
  muted — drawn like the status marks (13 px box), never glyphs; the severity is also in the accessible
  name and tooltip ("Error: …").

F8 / Shift+F8 in an editor: next/previous problem of that document (by position, wrapping) → cursor
there, range selected, hover popover with the diagnostic.

## Keys

Editor key context (`Editor`, nested in gpui-kit's `Input`), active only when an editor or large view
has focus; macOS uses Cmd for Ctrl and the noted exceptions.

| Key (Windows/Linux) | macOS | Action |
|---|---|---|
| Ctrl+S | Cmd+S | Save |
| Ctrl+K S | Cmd+K S | Save all |
| Ctrl+W, Ctrl+F4 | Cmd+W | Close tab (008's Ctrl+Shift+W still closes the card) |
| Ctrl+Tab / Ctrl+Shift+Tab | Ctrl+Tab / Ctrl+Shift+Tab | Next / previous tab |
| Ctrl+PageDown / Ctrl+PageUp | Cmd+Alt+Right / Cmd+Alt+Left | Next / previous tab |
| Ctrl+F / Ctrl+H | Cmd+F / Cmd+Alt+F | Find / replace (gpui-kit; macOS replace rebound from Cmd+Shift+F) |
| Ctrl+G | Ctrl+G | Go to line (input popover "Line[:column]") |
| Ctrl+D | Cmd+D | Add selection to next match; repeated presses add every next match, wrapping (exception: Cmd+D splits elsewhere, 008) |
| Ctrl+/ | Cmd+/ | Toggle line comment (language table token; no token → nothing) |
| Ctrl+Space | Ctrl+Space | Completions |
| Ctrl+. | Cmd+. | Code actions |
| Ctrl+K Ctrl+I | Cmd+K Cmd+I | Show hover |
| F12, Ctrl+click | F12, Cmd+click | Go to definition |
| Shift+F12 | Shift+F12 | Find all references |
| F2 | F2 | Rename symbol |
| Shift+Alt+F | Shift+Alt+F | Format document |
| F8 / Shift+F8 | F8 / Shift+F8 | Next / previous problem |
| Ctrl+Shift+[ / Ctrl+Shift+] | Cmd+Alt+[ / Cmd+Alt+] | Fold / unfold at cursor |
| Alt+Z | Alt+Z | Toggle soft wrap (persisted) |
| Ctrl+Alt+Up/Down | Cmd+Alt+Up/Down | Add cursor above/below (gpui-kit; on macOS instead of 008's focus move) |
| Ctrl+Z, Ctrl+Y / Ctrl+Shift+Z, Ctrl+A/C/X/V, Tab/Shift+Tab, Ctrl+[ / ] | Cmd equivalents | gpui-kit defaults |
| Ctrl+Shift+M | Cmd+Shift+M | Problems view (global, added to `WORKSPACE`) |

Not taken (global keys of 008/015 keep working in editors): Ctrl+Shift+P / Ctrl+P quick open,
Ctrl+Shift+K palette, Ctrl+Shift+F search, Ctrl+Shift+E explorer, Ctrl+Shift+W close card, Alt+arrows
pane focus (Windows/Linux), Alt+Shift+= / Alt+Shift+- split. Terminal panes receive every key above
unchanged (none is bound in the terminal context).

Palette commands (008 palette, Commands group): Save, Save all, Close tab, Go to line…, Format document,
Rename symbol…, Find all references, Go to definition, Show hover, Code actions…, Next problem,
Previous problem, Show problems, Toggle soft wrap, Toggle format on save, Restart language server,
Open server log, Reopen with editor (large view ≤ 4 MiB).

`keys.rs` tests: no editor key in the terminal context; editor keys pairwise distinct; editor ∩
`WORKSPACE` = ∅ on Windows/Linux and = `MAC_EDITOR_EXCEPTIONS` on macOS (Cmd+D, Cmd+W,
Cmd+Alt+Up/Down/Left/Right: VS Code's meaning wins in an editor, the global action stays in the
palette and in terminals); `PROBLEMS` distinct from every global key and never `ctrl-k`.

## Closing and quitting

- Close tab with a modified document → dialog "Save changes to <name>?" body "Your changes are lost
  if you don't save them." buttons "Save" (primary, default), "Don't save", "Cancel".
- Close card / window / app (incl. 013's restart for an update) with modified documents → dialog
  "Save changes to N files?" listing up to 5 names (then "and K more"), "Save all" / "Don't save" /
  "Cancel"; a failing save cancels the close and shows its error.
- Host removed or disconnected → tabs stay (state "Not connected").

## Settings (`desktop.json`)

`editor.format_on_save` (false; palette "Toggle format on save"), `editor.soft_wrap` (false; Alt+Z).
Older files load with defaults.

## Accessibility

Keyboard-complete (every action has a key or a palette command; bars' buttons in tab order; dialogs
default to the non-destructive button); modified, preview, read-only, severity, server state and disk
state are text (accessible names, tooltips, phrases), never colour alone; no new surface or text colour
(tab chips = 008 active chip; bars = raised 55 %; overlays 97 %; syntax colours = the ANSI-16 terminal
palette already tested on the content surface; diagnostic underlines use error/text/muted); one new
contrast test in `glass.rs`: the error colour as a 1 px mark on the content surface ≥ 3:1 at 70 % and
solid; reduced motion: no animation added.

## Tests

Pure (Linux host, no `gui`): `text.rs` decode/encode round trips (LF, CRLF, mixed → dominant flag,
BOM, no trailing newline, lossy detection), limits (4 MiB, 50,000 lines, 20,000-char line),
indentation detection table; `sync.rs` edits → incremental changes in utf-8/16/32 (multi-cursor batch,
emoji, CRLF-free buffer), full-text fallback; `model.rs` document state machine (modified/undo to
saved, reload when clean, conflict when modified, deleted, equal-bytes touch, save queueing, save
during edits keeps modified, Overwrite with a newer conflict) with injected I/O; open rules (one
document per file, preview replacement, pin on edit, target card choice, navigation rule);
`workspace_edit.rs` planning (stale revision → discard, open clean → save, open modified → keep,
unopened read/edit/write with a conflict skipped, non-text operations refused, summary text);
`problems.rs` (merge per server, replace on ready, filters, sort, cap, truncation rows); key table
tests; settings round trip. GPUI-dependent views: compiled and clippy-clean for Windows via
`scripts/xwin.sh`; behaviour checked by the owner (quickstart §2).
