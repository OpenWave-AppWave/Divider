# Quickstart: Window Management (spec 021) — owner steps on Windows

What to check, on your Windows 10 PC (and a Windows 11 machine for §3.5). The VPS cannot run the
desktop; these steps are the acceptance test. Report each numbered step as OK or what you saw.
Contracts: [desktop.md](contracts/desktop.md), [storage.md](contracts/storage.md).

## 1. Setup

1. Install the build from `artifacts/` (or let "Restart to update" install it from the feed).
   The first start after updating from a build without this feature should reopen the panes you
   had open (one window) — that is §5.7.
2. Your state lives in `%APPDATA%\Divider\`: `windows.json` (window layout), `windows.lock`,
   `desktop.json` (settings). To start from scratch, quit Divider and delete `windows.json`.
3. Have at least: one session on this computer and one on a remote host; ideally two monitors
   (laptop + external), and VS Code installed for §7.

## 2. Window opens where you left it (US1)

1. Move the window to the second monitor, resize it, quit with X, start Divider → same monitor,
   position and size; it does not flash elsewhere first.
2. Maximize it on the second monitor, quit, start → maximized there; Restore gives the earlier size.
3. Quit, unplug the second monitor (or set "Show only on 1" with Win+P), start → centred on the
   primary monitor, fully visible, maximized if it was.
4. Set display scaling to 175 % (or lower the resolution) on the laptop screen, start → the window
   fits inside the screen above the taskbar. Move the taskbar to the left or set it to auto-hide →
   still fully visible.
5. Delete `windows.json`, start → centred, 1440 × 900 or smaller on a small screen, no error.
6. Write `garbage` into `windows.json`, start → same as 5, no error dialog; quit → the file is
   valid JSON again.
7. Press F11, quit, start → opens in the state before full screen (not full screen).
8. Minimize a maximized window, quit from the taskbar menu, start → maximized.
9. Start Divider a second time while it runs (Start menu) → a second app with one default window;
   quit it; the first copy's layout is unchanged at its next start.

## 3. Title bar (US2) — compare with Notepad

1. Drag the empty title bar space (right of `+`, or around the app mark) to the left/right edge
   and to a corner → snap preview and snap; to the top → maximize.
2. Drag a maximized window down by the empty title bar → it restores under the cursor.
3. Double-click the empty title bar → maximize / restore.
4. Right-click the empty title bar → system menu; with the cursor in a terminal press Alt+Space →
   system menu; try Move (arrow keys) and Size, Minimize, Close.
5. **Windows 11 only**: rest the pointer on the maximize button → snap layouts flyout; pick a zone
   → the window snaps there. Win+Z → the flyout.
6. Click, double-click and press-and-drag-a-little on tabs, `+`, Hosts and glass buttons 20 times
   → the window never moves or maximizes; tabs still activate, buttons still open their views.
7. Win+Left / Right / Up / Down and Win+Shift+Left / Right → snap, maximize, restore, minimize,
   move to the other monitor.
8. Resize from each edge and corner, including the top edge.

Known change: programs inside a terminal no longer receive Alt+Space.

## 4. Full screen and focus mode (US3)

1. F11 → whole monitor, taskbar hidden, tabs visible, "Exit full screen" instead of the window
   buttons; F11 again → back (also from maximized).
2. Shift+F11 → sidebar and status line disappear; Shift+F11 → back. Palette "Toggle focus mode"
   does the same.
3. In focus mode, make an agent wait for you (e.g. a Claude permission prompt) → the app mark in
   the title bar shows the red-light dot.
4. Leave focus mode on, quit, start → that window is in focus mode.

## 5. Several windows (US4)

1. Ctrl+Shift+N → a new window slightly offset, with a new terminal on this computer, within 1 s.
2. Move it to the other monitor. Connect a remote host in one window → both sidebars show it; no
   second password prompt anywhere. Forward a port → the Ports view of both windows lists it once.
3. In window B click a session shown in window A → window A comes to the front with that pane
   focused. Same with Ctrl+P on a file open in A.
4. Close window B with X → A stays; B's sessions are still in the sidebar and still running.
5. With one window left, X → Divider quits; `divider ls` (or the TUI) shows every session still
   running; no tray icon.
6. Open two windows with different cards and splits, focus mode in one, quit with "Quit Divider" →
   start → both come back with their cards, splits, focused card, explorer and focus mode. Kill
   one session from the CLI before starting → its card is skipped with one notice.
7. Restart to update (when a newer build is in the feed) → all windows come back.
8. Unlock the key vault in one window → the other window is unlocked too.

## 6. Tear-off (US5)

1. In a window with two or more cards, drag a running terminal (e.g. `ping -t localhost` or an
   agent working) by its header onto the desktop → a new window there with only that card; the
   program keeps running; scrolling back shows no gap and no repeated lines.
2. Drag the same card by its header over the first window → the first window shows a faint frame
   while the cursor is over it; release → the card joins it, focused; the now-empty window stays
   open with "Drag a card here or press +".
3. Do 1–2 with a title-bar tab instead of the header.
4. Edit a file without saving, drag its editor card to the other window → all tabs and the
   unsaved text arrive; Ctrl+S saves it. (Undo history starts fresh — expected.)
5. Drag a diff card and the explorer to the other window → same file and mode; the explorer shows
   the same host and folder, and disappears from the source window.
6. Drag a window's only card onto the desktop → nothing happens.
7. Without the mouse: palette "Move card to new window", then "Move card to window…" → same
   results.
8. Drag a card and release it over a non-Divider window that covers a Divider window → a new
   window opens (the top window decides).
9. Split a terminal twice (Alt+Shift+= then Alt+Shift+-), hold Shift and drag one of the split
   cards' headers onto the desktop → a new window with that card's whole split group, in the same
   arrangement. Palette "Move group to window…" does the same into another window.
10. Quit with editor files open, start again → the editor cards are back with the files read
    fresh from the host (unsaved text is not kept; the quit asks about it first).

## 7. Quake (US6)

1. Click into another program (e.g. File Explorer), press Ctrl+` → the Divider quake window drops
   down from the top of the monitor under the mouse, full width, half height, with a new terminal
   focused; type something.
2. Ctrl+` → it slides up and the other program has the keyboard again.
3. Show it, click another program, Ctrl+` → it comes to the front (does not hide). Move the mouse
   to the other monitor, Ctrl+` → it moves there.
4. Drag its bottom edge to make it taller, hide, show → the new height. It has no window buttons;
   Alt+F4 hides it; it cannot be dragged or maximized.
5. Focus VS Code, press Ctrl+` → VS Code's terminal toggles, Divider stays hidden. Click another
   program, Ctrl+` → Divider's quake window.
6. Settings → Accessibility → Visual effects → Animation effects off → show/hide is instant.
7. Close all normal windows with X → Divider quits; Ctrl+` does nothing until Divider starts again.
8. To test the conflict notice: run Windows Terminal (it registers Win+` for its own quake
   window), set `"quake": { "hotkey": "win-`" }` in `desktop.json`, restart Divider → one notice
   "Win+` is used by another program …"; the rest works. Put the setting back.
9. Quake window cards survive a restart (its layout is remembered).

## 8. Regression

1. `divider-desktop --demo` and `--bench` behave as before: one window, nothing in `windows.json`
   changes.
2. Pane management from the round 13 fix (close ×, middle-click, Ctrl+Shift+W in a terminal,
   resize, Ctrl+Shift+Enter zoom, drag with drop zones, Ctrl+Alt+arrows, sidebar/explorer resize
   and collapse) still works in every window, including the quake window.

## What to send back

Step numbers that failed, with a screenshot or a short description, your monitor setup (sizes,
scaling, taskbar position), and the Windows build (`winver`).
