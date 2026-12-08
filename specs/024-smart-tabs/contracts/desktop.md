# Contract: Desktop (spec 024)

## Keys

| Key (Windows/Linux) | macOS | Context | Action |
|---|---|---|---|
| Ctrl+Tab | Ctrl+Tab | Editor | Recency switcher forward (`SwitchNext`) |
| Ctrl+Shift+Tab | Ctrl+Shift+Tab | Editor | Recency switcher backward (`SwitchPrevious`) |
| Ctrl+PgDn / Ctrl+PgUp | Cmd+Alt+→ / ← | Editor | Positional next / previous (unchanged) |
| Ctrl+E | Cmd+E | Editor, Preview | Search open tabs (`SearchTabs`) |
| Ctrl+K Shift+Enter | Cmd+K Shift+Enter | Editor | Pin / unpin the active tab (`TogglePin`) |
| Ctrl/Cmd+click | Cmd+click | Terminal | Open `path[:line[:col]]` / `file://…[:line]` |

While the switcher is open: Tab / Shift+Tab (with Ctrl) or ↑/↓ move, release of Ctrl or Enter or a
click opens, Esc cancels. The `Editor` context is the editor card's root, so the keys work with a
preview body focused too. None of these keys is in `keys::WORKSPACE`; terminals receive Ctrl+E,
Ctrl+Tab and Ctrl+K unchanged.

Palette commands (editor): "Search open tabs…", "Pin tab" / "Unpin tab" (one command "Toggle pin
tab"), plus workspace "Open agent's changed files" when the counter is shown.

## Switcher overlay

Raised overlay (Surface::Overlay, overlay shadow), anchored at the top centre of the card, 420 px wide,
≤ 12 rows of 28 px: file icon, name, then the muted `· suffix` for colliding names; highlight = 7 % text fill; heading
"Recently used". Drawn 150 ms after opening.

## Tab strip

`[group label]` chips precede each group when there are ≥ 2 groups: 6 px colour dot, label (12 px
muted, SemiBold), chevron; collapsed: `label (N)`. Tabs: icon, name (italic when preview), muted
`· suffix` for colliding names, then pin icon (pinned), modified dot (modified), or × (otherwise).
Right-click on a tab: Pin tab / Unpin tab, Close. Right of the tabs: set chip `⎇ branch` (tooltip:
root on host) and, when a previous set exists, a ghost button "Back to <previous>". A card whose set
has no files shows "No files on <branch>" (16 px SemiBold), one muted sentence and the same Back.

## Status line

Right side, before the update item: `Agent changed N files` (pencil icon, muted, hover text colour,
tooltip "<session> · turn <n> in <repo>"), then a 16 px × dismiss. Click opens (FR-011).

## Opening

- Path links: `open_document` with `mode: Preview`, `goto: Goto { start: (line-1, col-1), enc: Utf32 }`
  (column 0 when absent) — an open tab is focused and its cursor moves.
- Agent files: target card per spec 016 `target_card`; each file `Pinned` mode (kept) with the group
  override; then `DiffCard` on the first entry's turn-scope target.

## Persistence

`CardRef::Editor` optional fields `pinned`, `recent`, `set`, `sets` (data-model.md). Spec 021 restore
opens `files` in order, then applies pins, recency and active; `set`/`sets` go to the card unchanged.
