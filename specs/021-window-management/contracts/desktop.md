# Contract: Desktop windows (spec 021)

The user-visible contract of the desktop client. Visuals follow DESIGN.md ("Obserwatorium");
nothing here adds a colour, a surface or motion beyond the quake reveal. Pane management inside a
window (close ×, middle-click, Ctrl+Shift+W, resize, zoom, drag with drop zones, swap, sidebar and
explorer resize/collapse) is the round 13 baseline and not specified here.

## Keys

| Key (Windows / Linux) | macOS | Scope | Action |
|---|---|---|---|
| Ctrl+Shift+N | Cmd+Shift+N | global | New window (FR-023) |
| F11 | Ctrl+Cmd+F | global | Toggle full screen of this window (FR-020) |
| Shift+F11 | Cmd+Shift+F11 | global | Toggle focus mode of this window (FR-021) |
| Ctrl+` (setting `quake.hotkey`) | — | system-wide while Divider runs (Windows) | Toggle the quake window (FR-035) |
| Alt+Space | — | Windows, everywhere incl. terminals | System menu (FR-015; the terminal no longer receives it) |
| Alt+F4 | Cmd+W (unchanged) | window | Close this window / quit on the last one / hide quake (FR-027, FR-037) |

Constants live in `crates/divider-desktop/src/keys.rs` (`NEW_WINDOW`, `FULL_SCREEN`, `FOCUS_MODE`)
and join `keys::WORKSPACE`. Taken and not reused: Ctrl+Shift+Enter, Alt+Shift+arrows,
Ctrl+Alt+arrows, Ctrl+Shift+W (round 13), and every key already in `keys.rs`.

## Palette commands

| Command | Notes |
|---|---|
| New window | as Ctrl+Shift+N |
| Toggle full screen | |
| Toggle focus mode | |
| Move card to new window | focused card; disabled when it is the window's only card (FR-033) |
| Move card to window… | second step lists the other windows as "Window n — <focused card label>" (quake: "Quake window") |
| Move group to new window | the focused card's split group (research D1), arrangement kept; disabled when the group is the whole layout |
| Move group to window… | as "Move card to window…" for the group |
| Quit Divider | closes every window, remembers them all (FR-027) |
| Toggle quake window | Windows only, when the key is registered |

## Title bar (normal windows)

Order unchanged (DESIGN.md "Layout"): app mark · tab strip · `+` · flexible space · Hosts · glass ·
window buttons. Height 44 px.

| Region | Windows hit test | Behaviour |
|---|---|---|
| App mark, empty strip space, flexible space | caption | drag = move with snapping; drag a maximized window = restore under the cursor; double-click = maximize/restore; right-click = system menu |
| Tabs, `+`, Hosts, glass | client (occluding) | their own click / double-click / drag only; a tab drag starts a card drag (tear-off) |
| Minimize | min button | minimize |
| Maximize / Restore | max button | toggle; hover shows the Windows 11 snap layouts flyout; icon follows the state |
| Close | close button | FR-027 |

Accessible names: "Minimize", "Maximize" / "Restore", "Close", "Exit full screen".

**Full screen**: the title bar stays with the tab strip; the three window buttons are replaced by
one ghost button "Exit full screen" (icon `Minimize` from the gpui-kit set or the closest
exit-full-screen icon in it); no caption region.

**Focus mode**: sidebar card and status line are not rendered; the content row starts at the
window edge with the usual 8 px gap; the app mark's red-light dot is the needs-you signal
(already in the title bar).

## Windows

- **New window**: placement per research R6 step 6; content = one new terminal on this computer;
  focused.
- **Shared**: sidebar, status line counts, host states, ports view, port notices (each notice
  shows in the active window only), vault lock state, Updates panel state.
- **Per window**: cards, layout, focused card, title-bar tabs, explorer, focus mode, full screen,
  sidebar/explorer widths and collapsed state, dialogs.
- **One place per item**: opening a session (sidebar row, palette, jump, port link, history
  "open in pane") or a file (Ctrl+P, explorer, problems, definitions) that another window shows
  activates that window and focuses the card; a document opened from window B while shown in A
  focuses A.
- **Window title** (taskbar): unchanged badge text per window.
- **Close**: `should_close` → existing unsaved-documents question for this window's documents →
  if another normal window remains: remove the window's items from the index, forget its record,
  close; else flush `windows.json` and quit.
- **Prompts**: SSH, host-key and vault dialogs open in the active Divider window (or the most
  recently active one when Divider is in the background).

## Restore at start

1. `windows.lock` held? else one default window (FR-010).
2. Read `windows.json` (storage.md). No usable file → legacy `restart.json` (one window with its
   panes) → else one default window with this computer's detached sessions (today's start).
3. For each record, back to front: resolve placement, open hidden, build the layout with the cards
   whose content is known now (editor cards, explorer); terminal cards attach as their hosts list
   (spec 013 `Restore`, ≤ 60 s), then show the window (`activate_window`). The front window is
   activated last so it ends in front.
4. One notice per window for skipped cards (013 wording: "n panes were not reopened: …").

## Tear-off

- Sources: a pane/card header (the baseline drag) and a title-bar tab.
- While the cursor is outside the source window: the Divider window under it draws a 2 px
  hairline in `text` at 40 % around its content area (no colour, DESIGN.md "Don't"); nothing over
  foreign windows or the desktop.
- Release: per data-model.md TearOff `classify_drop`. New window: placement R6 step 7, content =
  the card, focused, activated. Into a window: the card is added beside that window's focused card
  (right of it; below it when the focused card is narrower than tall), focused, window activated.
- Only card of a window released outside: nothing happens (no message).
- The source window with no cards left shows its empty content area (not the global empty state)
  with the line "Drag a card here or press +" in `muted`.

## Quake window (Windows)

- No window buttons, no caption region; title bar = app mark · tab strip · `+` · Hosts · glass.
- Frame: full work-area width of the mouse's monitor, top edge at the work-area top, height =
  `QuakeRecord.height`. Bottom edge resizable; other changes are undone at the next summon.
- Reveal / conceal: 200 ms top-down, instant with animation effects off.
- X (none drawn), Alt+F4, system menu Close → hide.
- First summon: one new terminal on this computer.
- Notices: key taken → "Ctrl+` is used by another program, so the quake window is off. Change
  quake.hotkey in desktop.json and restart Divider." (key text from the setting). Shown once per
  run in the front window.

## Not in this contract

Always-on-top, tray icon, autostart, group tear-off, single-instance forwarding, a settings UI for
the quake key, macOS/Linux global keys.
