# Feature Specification: Window Management

**Feature Branch**: `021-window-management`

**Created**: 2026-12-06

**Status**: Draft

**Input**: User description: "Feature 021 window management. Decision round 12: restore the window
state on start (size, position, monitor, maximized; a missing monitor falls back to the primary
one; the window always stays within the screen; DPI and laptop screens). Multiple windows
(Ctrl+Shift+N), each remembering its layout; tear cards (a tab with its panes, single editor /
diff / explorer cards) off into a new window and drag them back into another window. Integrated
custom title bar like Windows Terminal with native Windows behaviour: Aero Snap drag, Win+arrows,
double-click, Alt+Space, the Windows 11 snap-layouts flyout on the maximize button. X closes the
app; sessions live on in the daemon; no tray, no autostart. Quake: the whole Divider workspace as
a window sliding from the top of the screen on the global hotkey Ctrl+`. F11 full screen; a focus
mode hiding the sidebar and the status line; no always-on-top. Implementation after the 020
release."

## Context

Today the desktop opens one window, always 1440 × 900 logical pixels centred on the primary
monitor, and remembers nothing about it. On a laptop at 150 % scaling that window is larger than
the screen; on a multi-monitor desk it always lands on the primary monitor. The title bar is
Divider's own (glass, tab strip, `+`, Hosts and glass buttons, window buttons), but tabs and
buttons sit inside the area Windows treats as the caption, so pressing or double-clicking a tab
can start a window move or maximize the window [INFERENCE from the code, research R3]. There is
only one window. The owner listed every one of these as a problem (`docs/decisions.md`, round 12)
and decided the behaviour above. Sessions, agents, files and connections are unaffected: they
live in the daemons (constitution I); this feature is about the desktop's windows only.

The owner works on Windows 10 build 19045 today; Windows 11 is the primary target. macOS and
Linux stay secondary: they keep compiling and keep their current behaviour, plus whatever of this
feature they get for free (research R16). The owner is reachable only through the integrator; the
open questions were answered conservatively from round 12 (Clarifications).

**Baseline, not part of this feature** (`docs/decisions.md`, round 13): pane management inside a
window ships before the release as a separate fix — close × on panes and tabs, middle-click to
close a tab, Ctrl+Shift+W also from a focused terminal, resizing panes with the mouse and with
Alt+Shift+arrows, zoom (Ctrl+Shift+Enter, double-click on a pane header), moving a pane by
dragging its header with a drop-zone preview, Ctrl+Alt+arrows to swap, and resizing and collapsing
the sidebar and the explorer. This feature builds on it: tear-off starts from the same header
drag and only adds what happens when the drop lands outside the window. File preview (images,
video, PDF, Markdown, HTML, CSV) is spec 022. None of the keys above are reused here.

## Clarifications

### Session 2026-12-06

The owner was unreachable; every answer below was **decided by integrator-proxy**, conservatively
and consistently with round 12. The reasoning and alternatives are in `research.md`
("Decisions taken while the owner was away"). After the documents were written the owner
confirmed or changed six of them (`docs/decisions.md`, round 12, "Doprecyzowanie po dokumentacji
021"): X closes only its window and the last one quits (Q1 confirmed); tear-off of a single card
**or** a card with its splits (Q2 changed); the quake window never hides by itself (confirmed);
Ctrl+` is given up only to VS Code (Q3 narrowed); editor files reopen after a restart with fresh
content from the host and no unsaved text (Q5 confirmed, ADR-029 changed); Alt+Space opens the
window's system menu and no longer reaches terminal programs (FR-015 confirmed).

- Q: What does X do when several Divider windows are open? → A: X (and Alt+F4) closes only that
  window when another normal window remains; its sessions keep running and stay in every
  window's sidebar. X on the last normal window quits Divider (the quake window included) and
  remembers every window that was open at that moment. The palette command "Quit Divider"
  closes all windows at once and remembers them all. (decided by integrator-proxy)
- Q: What is "a tab with its panes" when each title-bar tab is one card (DESIGN.md "Layout")? →
  A (owner, round 12 follow-up): either a single card **or** the card together with its splits.
  Every card can be torn off on its own: a terminal card keeps its session and everything it
  shows; the editor card keeps all its file tabs; diff and explorer cards keep what they show.
  "With its splits" is the card's split group: the smallest split that holds the card, with every
  card in it and their arrangement (Windows Terminal's tab with its panes); it moves by dragging a
  card header or title-bar tab with Shift held, or by the palette commands "Move group to new
  window" / "Move group to window…". A card that is not in a split moves alone.
- Q: How does Ctrl+` coexist with VS Code, which uses it while it has focus? → A (owner): Divider
  gives the key up only while VS Code (`Code.exe`) is in the foreground and takes it back when it
  loses the foreground; there are no other exceptions by default (the list and the key can be
  changed in `desktop.json`). If another program already owns the key, Divider says so once and
  quake stays off.
- Q: What does the quake window contain and where does it appear? → A: A separate Divider window
  of its own kind with the full workspace (sidebar, cards, status line) and its own remembered
  layout; the first summon gives it one new terminal on this computer. It drops down on the
  monitor under the mouse, full work-area width, its remembered height (default half the work
  area), and hides on the next Ctrl+` while it is in front; it does not hide by itself when it
  loses focus. (decided by integrator-proxy)
- Q: What does a window remember and reopen at the next start? → A: Its placement (monitor,
  position, size, maximized), focus mode, the sidebar's and explorer's width and collapsed state
  (from the round 13 baseline), explorer host, root and mode, its terminal cards (by session) and
  editor cards (files, read fresh from the host; never unsaved text) in their split layout, and
  the focused card. Not restored: full screen (the window reopens in the state it had before), a
  zoomed pane (reopens unzoomed), diff and history viewer cards, dialogs, unsaved editor text.
  (decided by integrator-proxy; confirmed by the owner)

## User Scenarios & Testing *(mandatory)*

### User Story 1 - The window opens where I left it, always fully on screen (Priority: P1)

The owner closes Divider on the right-hand monitor, maximized; next morning it opens there,
maximized. On the laptop alone, the same window opens on the laptop screen, inside it, at a size
that fits, never hanging off an edge or hidden under the taskbar. A window that never existed
before opens at a comfortable size centred on the primary monitor.

**Why this priority**: The owner hits this every start; it is the smallest change that removes a
daily annoyance and the base every other story persists into.

**Independent Test**: With only this story built (single window), quit and start Divider in each
monitor arrangement of quickstart §2: the window reopens in place, or on the primary monitor when
its monitor is gone, always fully inside the work area.

**Acceptance Scenarios**:

1. **Given** the window was windowed at a position and size on monitor B, **When** the owner quits
   and starts Divider, **Then** it opens on monitor B at the same position and size.
2. **Given** the window was maximized on monitor B, **When** Divider starts, **Then** it opens
   maximized on monitor B and un-maximizing gives the size it had before maximizing.
3. **Given** the window was on monitor B and monitor B is now disconnected, **When** Divider
   starts, **Then** it opens centred on the primary monitor, keeping its size if it fits, otherwise
   shrunk to fit, maximized if it was maximized.
4. **Given** the saved size is larger than the current screen (scaling raised, resolution lowered,
   laptop screen), **When** Divider starts, **Then** the window is shrunk to the work area and lies
   entirely inside it.
5. **Given** no saved state (first start, unreadable or newer-format file), **When** Divider
   starts, **Then** it opens centred on the primary monitor at 1440 × 900 or 90 % of the work area,
   whichever is smaller, and no error dialog appears.
6. **Given** the window was in full screen when Divider quit, **When** it starts, **Then** it opens
   in the state it had before entering full screen.
7. **Given** a second copy of Divider is started while one runs, **When** it opens, **Then** it
   shows one default window and neither restores nor overwrites the first copy's window state.

---

### User Story 2 - The title bar behaves like a real Windows title bar (Priority: P2)

The owner drags the empty part of the title bar to the screen edge and the window snaps to half
the screen; drags it to the top and it maximizes; drags a maximized window down and it restores;
double-clicks the empty title bar to maximize; right-clicks it or presses Alt+Space for the system
menu; uses Win+arrows; hovers the maximize button on Windows 11 and picks a snap layout. Clicking,
double-clicking or dragging a tab never moves or maximizes the window.

**Why this priority**: Every window action goes through the title bar; today it fights the owner.
Second in the MVP order after restore.

**Independent Test**: With US1 + US2 built, run quickstart §3 on Windows 10 and Windows 11: every
gesture behaves as in Notepad or Windows Terminal; tabs and buttons only do their own job.

**Acceptance Scenarios**:

1. **Given** a windowed window, **When** the owner drags the empty title bar area to a screen edge
   or corner, **Then** Windows shows the snap preview and snaps the window on release.
2. **Given** a maximized window, **When** the owner drags the empty title bar area down, **Then**
   the window restores under the cursor and follows it.
3. **Given** the empty title bar area, **When** the owner double-clicks it, **Then** the window
   toggles between maximized and restored.
4. **Given** any focus inside Divider including a terminal, **When** the owner presses Alt+Space or
   right-clicks the empty title bar area, **Then** the Windows system menu opens and its items
   (Restore, Move, Size, Minimize, Maximize, Close) work.
5. **Given** Windows 11, **When** the owner rests the pointer on the maximize button, **Then** the
   snap layouts flyout appears and choosing a zone snaps the window there.
6. **Given** a tab, the `+` button or a title-bar button, **When** the owner clicks, double-clicks
   or presses and moves a few pixels, **Then** only that control reacts; the window neither moves
   nor maximizes.
7. **Given** a focused Divider window, **When** the owner presses Win+Left/Right/Up/Down or
   Win+Shift+Left/Right, **Then** Windows snaps, maximizes, restores, minimizes or moves the window
   to the next monitor as for any window.

---

### User Story 3 - Full screen and focus mode (Priority: P3)

The owner presses F11 to give the current window the whole monitor, taskbar included, and F11
again to return. For long agent sessions the owner turns on focus mode, which hides the sidebar
and the status line of that window so the cards take the space; the app mark in the title bar
still shows the red-light dot when an agent needs the owner.

**Why this priority**: Small, independent, frequently asked for; third in the MVP order.

**Independent Test**: quickstart §4: F11 and Shift+F11 in any state; the needs-you dot appears in
focus mode when an agent blocks.

**Acceptance Scenarios**:

1. **Given** a windowed or maximized window, **When** the owner presses F11, **Then** it covers the
   whole monitor including the taskbar, the tab strip stays, the window buttons are replaced by an
   "Exit full screen" button; F11 or that button returns it to the previous state.
2. **Given** a window, **When** the owner presses Shift+F11 or runs "Toggle focus mode", **Then** its
   sidebar and status line hide (the title bar stays) and the same key shows them again.
3. **Given** focus mode, **When** an agent starts waiting for the owner, **Then** the app mark in the
   title bar shows the red-light dot, exactly as outside focus mode.
4. **Given** focus mode was on in a window, **When** Divider restarts, **Then** that window opens in
   focus mode.

---

### User Story 4 - Several windows (Priority: P4)

The owner presses Ctrl+Shift+N to open a second window for another host's agents and moves it to
the other monitor. Both windows show the same sidebar, use the same connections, keys and port
forwards, and each keeps its own cards and layout. Closing the second window with X leaves the
first one open and every session running; next start both windows come back as they were.

**Why this priority**: Needed for multi-monitor work and the prerequisite of tear-off and quake.

**Independent Test**: quickstart §5: two windows, two monitors; one connection per host (no second
password prompt); close and restart keep both.

**Acceptance Scenarios**:

1. **Given** one window, **When** the owner presses Ctrl+Shift+N or runs "New window", **Then** a new
   window opens 25 px down-right of the active one on the same monitor (inside the work area) with
   one new terminal on this computer, within 1 s.
2. **Given** two windows, **When** a host connects, an agent changes state or a port is forwarded,
   **Then** both sidebars and status lines show it, and no host is asked for a password twice.
3. **Given** a session shown in window A, **When** the owner opens it from window B's sidebar,
   palette or a link, **Then** window A comes to the front with that card focused; the session is
   never shown twice.
4. **Given** two normal windows, **When** the owner clicks X on one, **Then** only that window closes
   (after the usual unsaved-files question); its sessions keep running and remain in the sidebar.
5. **Given** one normal window left, **When** the owner clicks X, **Then** Divider quits; sessions and
   agents keep running in their daemons; there is no tray icon and nothing starts with Windows.
6. **Given** two windows open at quit, **When** Divider starts, **Then** both reopen with their
   placement, cards, layout, focus mode and explorer; cards whose sessions ended are skipped with
   one notice.
7. **Given** "Restart to update", **When** the new version starts, **Then** every window reopens as
   after a normal start; after an update from a build without this feature, the previous panes
   still reopen in one window.

---

### User Story 5 - Tear cards off and put them back (Priority: P5)

The owner drags a terminal card's header (or its title-bar tab) out of the window and lets go
over the desktop: a new window appears there with just that card, its program still running and
its output intact. Later the owner drags it over the first window and lets go: the card joins that
window and the now-empty window stays open, ready for other cards. Editor cards keep their unsaved
text; the explorer card can move to a window of its own.

**Why this priority**: The most complex story; it builds on several windows.

**Independent Test**: quickstart §6: tear off and put back a running terminal (output keeps
flowing, nothing lost), an editor card with unsaved text, a diff card and the explorer; the same
through the palette commands without a mouse.

**Acceptance Scenarios**:

1. **Given** a window with at least two cards, **When** the owner drags a card out and releases it
   over no Divider window, **Then** a new window opens with its top-left corner at the cursor
   (inside the work area), the source window's size, containing only that card, within 1 s.
2. **Given** two windows, **When** the owner drags a card from A and releases it over B, **Then** the
   card appears in B next to B's focused card and takes focus; while the cursor is over B during
   the drag, B shows where the card will land.
3. **Given** a terminal card with a running program, **When** it is moved to another window, **Then**
   the program keeps running and the card shows the same screen and scrollback; no output is lost
   or duplicated.
4. **Given** an editor card with unsaved changes, **When** it is moved, **Then** every file tab, the
   unsaved text and the cursor positions arrive intact.
5. **Given** the explorer card, **When** it is torn off or dropped on another window, **Then** the
   target window shows the explorer with the same host, root and mode, and the source window hides
   its explorer.
6. **Given** a window's only card, **When** it is released outside every Divider window, **Then**
   nothing happens (there is nothing to separate); released over another window it moves there and
   the source window stays open with an empty content area.
7. **Given** keyboard only, **When** the owner runs "Move card to new window" or "Move card to
   window…" from the palette, **Then** the focused card moves exactly as with the mouse.

---

### User Story 6 - Quake window on Ctrl+` (Priority: P6)

Wherever the owner is working, Ctrl+` drops the Divider workspace down from the top of the monitor
under the mouse, focused and ready to type; Ctrl+` again slides it back up. While VS Code is in
front, Ctrl+` still opens VS Code's own terminal.

**Why this priority**: Valuable but independent and the most platform-specific; last in the MVP
order.

**Independent Test**: quickstart §7: summon and dismiss from other programs and monitors, VS Code
pass-through, conflict notice, Windows animation effects on/off.

**Acceptance Scenarios**:

1. **Given** Divider is running and another program is in front, **When** the owner presses Ctrl+`,
   **Then** the quake window slides down from the top of the monitor under the mouse in about
   200 ms, full work-area width, at its remembered height, and receives the keyboard.
2. **Given** the quake window is in front, **When** the owner presses Ctrl+`, **Then** it slides up
   and hides, and the previously active program gets the keyboard back.
3. **Given** the quake window is visible but another window is in front, or it sits on another
   monitor than the mouse, **When** Ctrl+` is pressed, **Then** it comes to the front on the mouse's
   monitor instead of hiding.
4. **Given** VS Code is the foreground program, **When** the owner presses Ctrl+`, **Then** VS Code
   receives it and Divider does nothing; once another program is in front, Ctrl+` summons Divider
   again.
5. **Given** another program already owns Ctrl+`, **When** Divider starts, **Then** one notification
   says the key is taken and where to change it; everything else works.
6. **Given** Windows animation effects are off, **When** the quake window shows or hides, **Then** it
   appears or disappears at once.
7. **Given** the owner drags the quake window's bottom edge, **When** it is summoned next time,
   **Then** it has the new height; it cannot be moved, maximized or minimized, and X / Alt+F4 hide
   it instead of quitting.

---

### Edge Cases

- **Monitors**: the saved monitor is gone, renumbered or now has another resolution, scaling or
  taskbar position (auto-hide, vertical, top); monitors left of or above the primary (negative
  coordinates); a portrait monitor; a window spanning two monitors at quit (it belongs to the
  monitor holding most of it). Every case ends fully inside one monitor's work area.
- **Scaling**: the owner changes scaling between runs, or moves a window between monitors with
  different scaling while it runs; the window keeps its scaled size and stays crisp; a size that
  no longer fits shrinks to the work area.
- **Remote Desktop** with a smaller resolution than the console: the same clamping applies.
- **Minimized at quit**: reopens restored (maximized if it was maximized before minimizing).
- **Saved state unreadable, partially written or from a newer version**: ignored, defaults used,
  file rewritten on the next save; never a crash or an error dialog.
- **Sessions gone at restore** (ended, host forgot them) or hosts unreachable: the card is
  skipped after the existing 60 s wait and one notice per window lists what was skipped (spec 013
  rules); the window still opens.
- **Unsaved editor text at window close**: the existing question; Cancel keeps the window open.
- **Tear-off**: released over a non-Divider window that covers a Divider window (the topmost
  window decides: new window); released on the source window itself (normal in-window docking);
  the target window is the quake window (allowed while it is visible); the host of a terminal card
  is disconnected (the card moves and reconnects as usual).
- **Same item twice**: opening a session or file already shown in another window focuses it
  there, including from the quake window.
- **Quake**: summoned while a modal dialog is open in Divider; while an elevated program (Task
  Manager) is in front, Windows may refuse to give Divider the keyboard (the window shows but may
  not take focus, a known Windows limit); the work area changed since the last summon (recomputed
  every time); Divider quit — Ctrl+` does nothing until Divider runs again (no tray, no autostart).
- **Second copy of Divider**: it does not register Ctrl+` (the first copy owns it), shows no
  notice about it and never touches the window state.
- **Full screen and focus mode together**: both apply; F11 leaves full screen with focus mode
  unchanged.
- **Windows 10**: the snap layouts flyout does not exist there; everything else behaves the same.
- **Demo, benchmark, replay and `--remote` runs**: one window as today, nothing restored or saved.

## Requirements *(mandatory)*

### Functional Requirements

**Placement and restore (US1)**

- **FR-001**: Divider MUST remember, for each window, the monitor it is on, its position and size
  relative to that monitor, whether it is maximized, and the size it returns to when restored;
  the record MUST be updated within 2 s of every change and when the window closes or Divider
  quits.
- **FR-002**: At start, Divider MUST reopen every window that was open when it last quit, each with
  its remembered placement, before the first frame is shown (no visible jump from a default
  place).
- **FR-003**: A remembered monitor MUST be found by its identity; if no monitor has that identity,
  by the screen area it covered; otherwise the window MUST open centred on the primary monitor.
- **FR-004**: Every window MUST open entirely inside the work area (screen minus taskbar) of its
  monitor: a size larger than the work area MUST shrink to it, a position partly outside MUST
  move inside. The minimum window size MUST be 400 × 300 scaled pixels, or the work area if that is
  smaller.
- **FR-005**: Without usable saved state, a window MUST open centred on the primary monitor at
  1440 × 900 scaled pixels or 90 % of the work area in each direction, whichever is smaller.
- **FR-006**: A window remembered maximized MUST reopen maximized on its (or the fallback)
  monitor, with its restore size clamped as in FR-004.
- **FR-007**: Full screen MUST NOT be restored: the window reopens in the state it had before
  entering full screen. A window minimized at quit MUST reopen restored, or maximized if it was
  maximized before minimizing.
- **FR-008**: Sizes MUST be kept in scaled (logical) pixels of the window's monitor, so that a
  window keeps its apparent size when the monitor's scaling changes between runs and stays sharp
  when moved between monitors with different scaling while running.
- **FR-009**: The window state MUST be written atomically; an unreadable, partial or newer-format
  file MUST be ignored without an error dialog and replaced at the next save.
- **FR-010**: Only one running copy of Divider MUST read and write the window state; a second copy
  MUST open one default window and leave the state untouched.
- **FR-011**: The demo, benchmark, replay and `--remote` modes MUST neither read nor write the
  window state and keep a single window.

**Title bar (US2)**

- **FR-012**: The empty parts of the title bar (outside tabs and buttons) MUST behave as the system
  caption: dragging moves the window with Windows snapping (edges, corners, top to maximize,
  dragging a maximized window restores it), double-click toggles maximize, right-click opens the
  system menu.
- **FR-013**: Tabs, the `+` button and title-bar buttons MUST only perform their own action:
  pressing, double-clicking or dragging them MUST NOT move, maximize or restore the window.
- **FR-014**: The maximize/restore button MUST be reported to Windows as the maximize button, so
  that Windows 11 shows the snap layouts flyout on hover and Win+Z works.
- **FR-015**: Alt+Space MUST open the system menu whatever has focus, including a terminal (on
  Windows the terminal does not receive Alt+Space).
- **FR-016**: Win+arrow and Win+Shift+arrow MUST snap, maximize, restore, minimize and move the
  window between monitors as for any Windows window.
- **FR-017**: The title bar MUST keep DESIGN.md's layout (44 px, app mark, tab strip, `+`, Hosts and
  glass buttons, then minimize, maximize/restore with an icon matching the state, close), with hover
  and pressed states and accessible names on the window buttons.
- **FR-018**: The minimum window width MUST be at most 500 scaled pixels so snap zones fit
  (FR-004's 400 satisfies it).
- **FR-019**: On macOS the native window buttons and full screen MUST stay; on Linux the
  client-side title bar behaviour of gpui-kit (drag, double-click, window menu, buttons) MUST stay.

**Full screen and focus mode (US3)**

- **FR-020**: F11 (Ctrl+Cmd+F on macOS) MUST toggle full screen for the current window: it covers
  the whole monitor including the taskbar; the tab strip stays; the window buttons are replaced by
  an "Exit full screen" button; F11 or the button returns to the previous state.
- **FR-021**: Shift+F11 (Cmd+Shift+F11 on macOS) and the palette command "Toggle focus mode" MUST
  hide and show the sidebar and the status line of the current window; the title bar stays and
  its app mark keeps signalling that someone needs the owner. Focus mode is per window and
  remembered.
- **FR-022**: There MUST be no always-on-top option.

**Several windows (US4)**

- **FR-023**: Ctrl+Shift+N (Cmd+Shift+N on macOS) and the palette command "New window" MUST open a
  new window 25 px down-right of the active window on its monitor (clamped as FR-004), with one
  new terminal on this computer.
- **FR-024**: All windows MUST share one connection per host, the host list and states, the sidebar
  contents, port forwards and their notices, the key vault's locked/unlocked state, and the update
  state; opening or closing a window MUST NOT open or close a host connection or prompt again.
- **FR-025**: Each window MUST have its own cards, split layout, focused card, focus mode,
  sidebar and explorer width and collapsed state, and explorer, and remember them
  (Clarifications Q5).
- **FR-026**: A session or an open file MUST be shown in at most one window; opening it anywhere
  else MUST bring its window to the front and focus it.
- **FR-027**: X and Alt+F4 MUST close only that window when another normal window is open, after
  the existing question about unsaved files (Cancel keeps it open); on the last normal window they
  MUST quit Divider. The palette command "Quit Divider" MUST close all windows. Quitting MUST
  remember every window open at that moment; a window closed earlier is forgotten. Sessions and
  agents MUST keep running; there MUST be no tray icon and no autostart.
- **FR-028**: "Restart to update" MUST reopen every window as a normal start does; a restart from a
  build without this feature MUST still reopen its panes in one window.
- **FR-029**: Prompts (SSH passwords, host keys, vault unlock) MUST appear in the window the owner
  is working in (the active window).

**Tear-off (US5)**

- **FR-030**: A card MUST be draggable out of its window by its header (the round 13 header drag)
  or its title-bar tab; with Shift held at the release, the card's split group (Clarifications Q2)
  moves instead, keeping its arrangement.
  Released outside every Divider window, it MUST open in a new window whose top-left corner is at
  the cursor (clamped as FR-004), with the source window's size, holding only what moved.
- **FR-031**: Released over another Divider window, the card MUST move into it next to its focused
  card and take focus; while the drag is over that window, it MUST show a drop highlight
  (Windows; macOS and X11 where window positions are known; Wayland gets only the new window).
- **FR-032**: Moving MUST preserve each card's content: a terminal card its session (still running,
  no output lost or duplicated), screen and scrollback; an editor card every file tab, unsaved
  text and cursor; a diff card the file, scope and view mode; the explorer card its host, root and
  mode (the source window hides its explorer, the target shows it).
- **FR-033**: Everything a window holds (its only card, or a group that is the whole layout) MUST
  NOT be torn off into a new window; it MAY be moved into another window, leaving the source
  window open with an empty content area.
- **FR-034**: The palette commands "Move card to new window", "Move card to window…", "Move group
  to new window" and "Move group to window…" MUST move the focused card (or its group) as the drag
  does (keyboard path).

**Quake (US6)**

- **FR-035**: While Divider runs, Ctrl+` MUST work system-wide on Windows: if the quake window is
  hidden, it slides down from the top of the monitor under the mouse, full work-area width, at its
  remembered height (default 50 %, between 20 % and 90 % of the work area), and takes the
  keyboard; if it is in front, it slides up and hides; if it is visible but not in front or on
  another monitor than the mouse, it comes to the front on the mouse's monitor.
- **FR-036**: The quake window MUST be a full Divider workspace (sidebar, cards, status line) with
  its own remembered layout; the first summon gives it one new terminal on this computer.
- **FR-037**: The quake window MUST NOT be movable, maximizable or minimizable and MUST show no
  window buttons; X and Alt+F4 MUST hide it; dragging its bottom edge MUST change its remembered
  height. It does not count as a normal window for FR-027 and closes when Divider quits.
- **FR-038**: Showing and hiding MUST animate for about 200 ms and MUST be instant when Windows
  animation effects are off.
- **FR-039**: While a pass-through program is in the foreground (default only VS Code,
  `Code.exe`), Ctrl+` MUST reach that program; Divider MUST take the key back when that program
  leaves the foreground. The key and the list MUST be settable in `desktop.json`.
- **FR-040**: If the key cannot be registered, Divider MUST show one notification per run naming
  the key and the setting and keep everything else working; quake works as soon as the key is free
  again (Divider retries whenever the foreground program changes).
- **FR-041**: On macOS and Linux there is no global key in this feature; the quake window and its
  commands MUST be absent there and the code MUST still compile.

### Key Entities

- **Window record**: one per window — identity, kind (normal or quake), placement, focus mode,
  explorer state, layout; saved in the window state file.
- **Placement**: monitor identity and the area it covered, position relative to that monitor,
  size, maximized flag (restore size when maximized).
- **Layout**: a split tree of cards with relative sizes and the focused card.
- **Card reference**: what a card needs to come back or move — a session (host, lineage, instance,
  id, name, creation time, as spec 013 matches panes), an editor card's files, a diff card's
  file, scope and mode, or the explorer's host, root and mode.
- **Quake state**: remembered height fraction and the quake window's record; hidden or shown.
- **Quake settings**: key and pass-through program list in `desktop.json`.
- **Tear-off**: the card being dragged, its source window, and where it would land.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: In 20 quit-and-start cycles across the owner's monitor arrangements, every window
  reopens on the same monitor with the same position, size and maximized state (20/20), without
  visibly appearing elsewhere first.
- **SC-002**: For every combination in the placement test matrix (≥ 40 cases of saved state ×
  monitor layout × scaling × taskbar), the opened window lies entirely inside one monitor's work
  area (100 %); on the owner's laptop screen alone the window is never larger than the screen.
- **SC-003**: Each title-bar gesture of US2 (drag-snap, drag-restore, double-click, right-click,
  Alt+Space, Win+arrows) works 10/10 times on Windows 10 and Windows 11; on Windows 11 the snap
  layouts flyout appears on hover 10/10; 50 clicks and 20 double-clicks on tabs and buttons move or
  maximize the window 0 times.
- **SC-004**: F11 and focus mode toggle within one frame of the key press, and the needs-you signal
  stays visible in focus mode 100 % of the time.
- **SC-005**: A new window appears within 1 s of Ctrl+Shift+N, and the number of host connections
  and password prompts stays the same with 1, 2 or 4 windows open.
- **SC-006**: Tearing off and putting back a card completes within 1 s; a terminal printing
  continuously while moved shows every line exactly once (0 lost, 0 duplicated); unsaved editor
  text is identical after the move (100 %).
- **SC-007**: Ctrl+` shows the quake window fully within 300 ms of the key press and hides it
  within 300 ms, 20/20; with VS Code in front, Ctrl+` opens VS Code's terminal 10/10.
- **SC-008**: Quitting with X on the last window leaves 100 % of sessions and agents running; the
  next start restores every window that was open at quit.

## Assumptions

- Only the desktop changes: no protocol, daemon, CLI or TUI change; no new error codes (the range
  130–139 stays reserved and unused).
- Windows 11 is the primary target; the owner tests on Windows 10 build 19045, where everything
  except the snap layouts flyout (a Windows 11 feature) can be checked.
- The window state lives next to `desktop.json` on the owner's computer; it holds no secrets
  (session references and file paths only).
- macOS and Linux keep compiling; restore, several windows, tear-off (where window positions are
  known) and full screen work there as far as GPUI provides them; quake, the Windows system menu
  and snap layouts are Windows-only.
- A new window and the first quake summon create one terminal on this computer, like the `+`
  button.
- Undo history of moved editor tabs is not preserved (unsaved text is); recorded as a known limit.
- Implementation starts after the 020 release; the 013 restart flow is replaced by window restore.
