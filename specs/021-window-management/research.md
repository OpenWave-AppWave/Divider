# Research: Window Management (spec 021)

Sources were read on 2026-12-06. Code references are to this repository (`crates/`, `vendor/`)
and to the exact crate versions in `Cargo.lock` (`gpui-pre` 0.3.14, `gpui-kit` / `gpui-component`
/ `gpui-base` 0.11.0), extracted from the local cargo cache. Nothing was built or run: the VPS
cannot build GPUI for Linux and another agent owned the shared target dir. Every claim about
runtime behaviour on Windows that was not observed is marked [INFERENCE]; the owner's quickstart
confirms or refutes it.

## Summary of decisions

| # | Topic | Decision |
|---|---|---|
| R1 | GPUI window API | Use `WindowOptions { window_bounds, display_id, window_min_size, show }`, `Window::window_bounds()`, `observe_window_bounds`, `display()`, `App::displays()/primary_display()`, `on_window_should_close`, `toggle_fullscreen`; no fork patch needed for restore |
| R2 | Coordinates and monitor identity | Store bounds in the monitor's own logical pixels relative to its origin, plus the monitor's uuid and bounds; match by uuid, then by bounds, then primary |
| R3 | Title bar | Keep gpui-kit `TitleBar` (Linux CSD and macOS behaviour for free); make tabs and buttons **occlude** so they leave the caption hit test; 44 px; Windows does snap, double-click, system menu natively |
| R4 | Snap layouts | Already reachable: GPUI maps `WindowControlArea::Max` to `HTMAXBUTTON` in `WM_NCHITTEST` and forwards non-client mouse moves for hover; nothing to add |
| R5 | Alt+Space | The focused terminal must not consume Alt+Space on Windows, so the key reaches `DefWindowProc` and opens the system menu |
| R6 | Clamping | Pure function over (saved placement, monitors, primary) → (monitor, bounds, maximized); size ≤ work area, rectangle inside work area, min 400 × 300 |
| R7 | DPI | Per-Monitor V2 comes from gpui-pre's manifest; `WM_DPICHANGED` is handled by the fork; the logical-relative storage of R2 keeps apparent size; Win32 cursor queries use physical pixels |
| R8 | Persistence | Own file `windows.json` (versioned, atomic) beside `desktop.json`; read layout from the dock's `dump`, store our own tree, rebuild with `DockLayout`; `windows.lock` keeps one writer; 013's `restart.json` only read once for migration |
| R9 | Several windows | Hoist app-wide state out of `Workspace` into one `Shell` global (roster, host watchers, forwarders, host prefs, updates, vault, editor registry, window registry, item index); `Workspace` stays per window |
| R10 | Close semantics | X closes a window; the last normal window calls `cx.quit()` explicitly (a hidden quake window would otherwise keep the process alive) |
| R11 | Tear-off | Record the dragged card when the drag starts; on mouse-up outside the source viewport ask Win32 which top-level window is under the cursor; move the card into it or open a new window |
| R12 | Moving a card | Terminal: move the live entities and re-create their window-bound hooks (nothing detaches). Editor: move the documents, rebuild the gpui-kit `InputState` in the target window (undo lost). Diff: rebuild from its descriptor. Explorer: transfer its state |
| R13 | Full screen and focus mode | `Window::toggle_fullscreen` (Windows: borderless monitor-sized); focus mode is two per-window flags |
| R14 | Quake hotkey | `RegisterHotKey` on a dedicated thread with its own message loop + `SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` to release the key while a pass-through program (VS Code) is in front |
| R15 | Quake window | Separate window kind; frame = full work-area width of the mouse's monitor × height fraction; reveal with `SetWindowRgn` over 200 ms like Windows Terminal; hide with `SW_HIDE` |
| R16 | macOS / Linux | Compile everywhere; restore, windows, full screen through GPUI; tear-off target detection from GPUI window bounds (not Wayland); no global hotkey |

## R1 — GPUI's window API (gpui-pre 0.3.14 and the vendored Windows backend)

- `WindowOptions` (`gpui-pre/src/platform.rs:2691`): `window_bounds: Option<WindowBounds>`,
  `display_id: Option<DisplayId>`, `show`, `focus`, `kind`, `is_movable`, `is_resizable`,
  `is_minimizable`, `window_min_size`, `titlebar`, `app_owns_titlebar_drag`.
  `WindowBounds::{Windowed, Maximized, Fullscreen}(Bounds)` carries the restore bounds for the
  last two (`platform.rs:2848`).
- `Window::window_bounds()` (`window.rs:2885`) returns the state *to reopen with*. On Windows it
  reads `GetWindowPlacement`: `rcNormalPosition` (restore rectangle, converted to logical pixels
  with the window's current scale) and `showCmd == SW_SHOWMAXIMIZED`; full screen returns
  `Fullscreen(restore bounds)` (`vendor/gpui-pre-windows/src/window.rs:218-249`). A minimized
  window reports `Windowed(rcNormalPosition)` and loses "was maximized" (`WPF_RESTORETOMAXIMIZED`
  is not read), so Divider keeps the last snapshot taken while the window was not minimized.
- `cx.observe_window_bounds(window, …)` (`app/context.rs:397`) fires on move/resize/maximize;
  Zed saves from it (below). `Window::display(cx)` gives the window's current monitor;
  `App::displays()`, `primary_display()`, `find_display(id)` (`app.rs:1705-1731`).
- `PlatformDisplay` (`platform.rs:674`): `id()` (an `HMONITOR` on Windows — not persistent),
  `uuid()` (persistable), `bounds()`, `visible_bounds()` (work area, excludes the taskbar).
- Opening (`window.rs:1680-1760`): with explicit `window_bounds` GPUI uses `display_id` or the
  primary display, calls the platform with `bounds`, then `zoom()` for `Maximized` and
  `toggle_fullscreen()` for `Fullscreen`. The Windows backend converts the logical bounds with
  **the target display's** scale (`retrieve_window_placement`, `window.rs:1620`) and, if the
  bounds' centre is not on that display, silently replaces them with `display.default_bounds()`
  (`display.rs:104` `check_given_bounds`). Divider therefore clamps first and always passes
  bounds that lie on the chosen display.
- Maximized start: with `show: true` the window appears restored and then maximizes
  (`ShowWindowAsync(SW_MAXIMIZE)` after it is visible). With `show: false` the backend keeps the
  placement and the requested state (`initial_placement`, `zoom()`/`toggle_fullscreen()` update
  it) and applies it on the first `activate()` (`window.rs:820`, `set_window_placement`).
  **Decision**: open restored windows hidden and call `activate_window()` once after the root view
  exists, so a maximized window appears maximized (FR-002) [INFERENCE until quickstart §2.2].
  Fallback if it misbehaves: `show: true` (a short maximize animation).
- Closing: `Window::on_window_should_close` (`window.rs:7410`, already used by
  `Workspace::should_close`), `App::on_window_closed`, `Window::remove_window()`.
  The Windows platform quits the application when its window list becomes empty
  (`platform.rs:1293` `close_one_window`).
- Several windows: `App::open_window` any number of times; `App::windows()`,
  `active_window()`, `window_stack()`; entities are app-owned and not tied to a window (R12).
- Raw handle: `Window` implements `raw_window_handle::HasWindowHandle` (`window.rs:8112`), the only
  route to the `HWND` for the Win32 pieces (R11, R14, R15). `raw-window-handle` 0.6 is already in
  the graph (through gpui); Divider adds it as a direct dependency of the `gui` feature.

Existing Divider patches in the fork (`vendor/README.md`): runtime shader compilation, the Windows
11 Acrylic backdrop (`window.rs`, `DWMWA_SYSTEMBACKDROP_TYPE`), drag-out to Explorer
(`drag_source.rs`: `can_start_external_drag` returns true and a drag with an
`external_payload_source` leaving the window becomes an OLE drag). None of them touch hit testing,
placement or full screen; the drag-out patch only acts on drags with an external payload (file
rows of the explorer), never on card drags (`DragPanel` has none), so tear-off does not collide
with it. **No fourth fork patch is needed** for this feature.

## R2 — Coordinates and monitor identity

- On Windows each monitor's logical coordinates are its physical coordinates divided by **its
  own** scale (`display.rs:39-77`), so logical coordinates of two monitors with different scaling
  are not one consistent space. Storing absolute logical coordinates would drift when monitors
  change. **Decision**: store the window's position *relative to its monitor's origin* and its size,
  both in that monitor's logical pixels, plus the monitor's `uuid` and its logical bounds at save
  time. On restore, origin = chosen monitor origin + offset, then clamp (R6).
- GPUI's Windows `uuid` is a UUIDv5 of the monitor's device name `\\.\DISPLAYn` (`display.rs:230`),
  stable across runs but not tied to the physical monitor: docking can renumber. Matching order:
  same uuid → same bounds (origin and size) → primary. A wrong-but-existing match still ends on
  screen thanks to clamping. macOS uses the CoreGraphics display UUID (stable).
- A window spanning two monitors belongs to `Window::display()`, i.e. the monitor the backend
  tracks from `WM_MOVE` (nearest monitor by centre) — the same one Windows maximizes onto.

## R3 — Title bar and hit testing

What exists: Divider renders gpui-kit's `TitleBar` with its tab strip, `+`, Hosts and glass
buttons as children (`ui/workspace.rs` `title_bar`), opened with `TitleBar::window_options()`
(`appears_transparent: true`, so the Windows backend hides the system caption).

How Windows sees it (`vendor/gpui-pre-windows/src/events.rs:976-1033`): `WM_NCHITTEST` asks GPUI
for the window-control area under the pointer — the first `(area, hitbox)` whose hitbox is in the
current mouse hit test (`gpui-pre/src/window.rs:2299`) — and maps `Drag → HTCAPTION`,
`Close → HTCLOSE`, `Max → HTMAXBUTTON`, `Min → HTMINBUTTON`, adding the top resize band itself.
gpui-kit puts `window_control_area(Drag)` on the bar element that **contains all children**
(`gpui-component/src/title_bar.rs`, element `"bar"`). A child's ordinary hitbox does not block
the hit test, so over a tab or button the drag hitbox is still "hit": Windows gets `HTCAPTION`,
sends `WM_NCLBUTTONDOWN`, GPUI dispatches it as a mouse-down and, unless a handler stops it, falls
through to `DefWindowProc`, which runs the system move loop — the release is swallowed (no click),
a small motion moves the window, and a double-click maximizes. Buttons that stop propagation
survive; plain tabs do not. This matches the owner's complaint list [INFERENCE: not observed].

**Decision**: keep gpui-kit's `TitleBar` (it already implements Linux client-side decorations —
`start_window_move`, double-click zoom, right-click window menu, button layout — and macOS traffic
lights) and make every interactive child **occlude** (`.occlude()` gives the hitbox
`BlockMouse`, which ends the hit test above the drag area). The empty parts of the bar keep
`HTCAPTION`, so Windows itself provides drag-to-move with Aero Snap, drag-from-maximized restore,
double-click maximize/restore (`WM_NCLBUTTONDBLCLK` → `DefWindowProc`) and the right-click system
menu (`WM_NCRBUTTONUP` → `DefWindowProc`), exactly like Notepad. Tabs become ordinary client
area: clicks, double-clicks and drags (needed for tear-off) reach GPUI normally. The bar is set to
44 px (`.h(px(44.))` overrides gpui-kit's 34 px via `refine_style`), per DESIGN.md.

Alternatives: (a) replace `TitleBar` with a Divider element — full control of the 46 px Windows
button width and colours, but re-implements Linux CSD and macOS spacing; rejected (constitution
III). (b) Patch the fork's hit test — unnecessary once children occlude.

Windows behaviours that need nothing from Divider (window style has `WS_SYSMENU | WS_THICKFRAME |
WS_MAXIMIZEBOX | WS_MINIMIZEBOX`, `window.rs:500`): Win+arrows, Win+Shift+arrows, Alt+F4
(`SC_CLOSE` → `WM_CLOSE` → `on_window_should_close`), the system menu items, edge resizing (the
fork computes the top band, `DefWindowProc` the other edges).

## R4 — Windows 11 snap layouts with a custom title bar

Microsoft: "If the app's window has the maximize caption button available, the system will
automatically show snap layouts … For Win32 apps [with a custom title bar], make sure you are
responding appropriately to WM_NCHITTEST (with a return value of HTMAXBUTTON for the
maximize/restore button)" and "support a minimum width of at most 500 effective pixels … we
recommend … 330 epx or less" ([Support snap layouts for desktop apps on Windows
11](https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/ui/apply-snap-layout-menu);
also [WPF #4825](https://github.com/dotnet/wpf/issues/4825)).

GPUI already does this: gpui-kit's maximize/restore control carries `WindowControlArea::Max`
(Windows only), mapped to `HTMAXBUTTON`; while the pointer is over a non-client area the fork
forwards `WM_NCMOUSEMOVE` as GPUI mouse moves (`events.rs` `handle_nc_mouse_move_msg`), so the
button's hover style works, and it performs the click itself on `WM_NCLBUTTONUP` (min / max-toggle
/ `WM_CLOSE`), because `DefWindowProc` would draw classic buttons. So the flyout and Win+Z work as
soon as the maximize button keeps its `Max` area and nothing above it occludes it. Divider's
minimum width 400 is under Microsoft's 500 ceiling (not under the 330 recommendation: below 400 the
300 px sidebar leaves no room; focus mode helps). Windows 10 has no flyout; nothing to do there.

## R5 — Alt+Space

`WM_SYSKEYDOWN` goes through the fork's `translate_accelerator` first (`platform.rs:1184`): GPUI
gets the key down and, if a handler consumes it, the message is not translated or dispatched. The
focused terminal encodes Alt+Space for the program (ESC SP), so the system menu never opens.
If nothing consumes it, `TranslateMessage` produces `WM_SYSCHAR`, `DefWindowProc` turns it into
`WM_SYSCOMMAND SC_KEYMENU` and the system menu opens. **Decision**: the terminal's key handler
skips Alt+Space on Windows (as Windows Terminal leaves it to the system by default). Programs that
wanted Alt+Space inside the terminal lose it on Windows — recorded in the quickstart.

## R6 — Clamping and placement rules (pure, unit-tested)

Inputs: saved `Placement` (optional), current monitors `{uuid, bounds, work_area, scale}`, the
primary monitor. Output: `{monitor, bounds (logical, that monitor), maximized}`.

1. Monitor: uuid match → bounds match → primary (R2). No saved placement → primary.
2. Size: `min(saved, work_area)` per axis, then `max(·, min_size)` where `min_size =
   min(400×300, work_area)`.
3. Position: saved offset added to the monitor origin when the monitor matched; centred in the work
   area when it fell back to primary or nothing was saved; then shifted so the rectangle lies
   inside the work area (left/top win when it cannot fit — cannot happen after step 2).
4. First run: size `min(1440×900, 90 % of work area)`, centred.
5. Maximized: restore bounds from steps 2–3, opened as `WindowBounds::Maximized(bounds)`.
6. New window cascade: active window's restore bounds + 25 px (GPUI's own cascade offset,
   `window.rs:1593`), clamped on the active window's monitor; wraps to the work area's top-left
   when it would leave it.
7. Torn-off window: top-left at the cursor, source window's size, clamped on the cursor's
   monitor.

Test matrix (≥ 40 cases, SC-002): monitors left/above primary (negative origins), portrait, 100 /
125 / 150 / 175 % scale, taskbar bottom/left/top/auto-hide (work area = bounds), saved larger than
work area, saved partly off-screen, monitor gone, monitor renumbered, minimized-maximized.

## R7 — Per-monitor DPI v2

- gpui-pre embeds `resources/windows/gpui.manifest.xml` with `<dpiAwareness>PerMonitorV2</dpiAwareness>`
  (`dpiAware true/pm` fallback) through `embed-resource` (`scripts/xwin.sh` notes it; feature
  `windows-manifest`). The process is PMv2 aware: window and cursor APIs report physical pixels.
- The fork handles `WM_DPICHANGED` (`events.rs:875`): updates the scale, the border offsets and
  applies the suggested rectangle (work area when maximized), as Microsoft requires
  ([WM_DPICHANGED](https://learn.microsoft.com/en-us/windows/win32/hidpi/wm-dpichanged),
  [High DPI desktop application development](https://learn.microsoft.com/en-us/windows/win32/hidpi/high-dpi-desktop-application-development-on-windows)).
- Logical sizes per monitor (R2) give FR-008: at a new scale the window keeps its logical size,
  i.e. its apparent size relative to text; if that no longer fits, R6 shrinks it.
- Win32 queries in tear-off and quake (`GetCursorPos`, `WindowFromPoint`, `MonitorFromPoint`,
  `GetMonitorInfoW`, `SetWindowPos`) all work in physical pixels under PMv2 and are never mixed with
  GPUI's logical values; conversions happen only in the pure helpers with an explicit scale.

## R8 — Persistence and restore

Prior art — Zed: saves on every bounds change (`observe_window_bounds` → `save_window_bounds`)
`(display uuid, inner_window_bounds)` per workspace in SQLite, and reopens with
`build_window_options(display_uuid)` → `WindowOptions { display_id, window_bounds }`
(`crates/workspace/src/workspace.rs` `save_window_bounds`, `crates/zed/src/zed.rs`
`build_window_options`, [workspace persistence](https://github.com/zed-industries/zed/blob/main/crates/workspace/src/persistence.rs)).
Zed does not clamp: it relies on GPUI's `check_given_bounds` fallback to default bounds — which
loses the size and does not handle "larger than the screen". Zed restores all windows of the last
session (`restore_on_startup`) and has `on_last_window_closed` (quit or keep running).

Decisions:
- **File**: `windows.json` next to `desktop.json` and `hosts.json` (`%APPDATA%\Divider\`), JSON with
  `version: 1`, written with the launcher's `write_atomic` (temp + rename), debounced 1 s after
  the last change and flushed on window close and quit (FR-001's 2 s). A missing, unreadable or
  higher-version file → defaults (FR-009). Separate from `desktop.json` because it changes far more
  often and is state, not settings.
- **Layout**: read from the dock with gpui-kit's `DockArea::dump()` (`gpui-base/src/dock/dock_area.rs:895`,
  measured split sizes) and each panel's own `PanelInfo` JSON, converted to Divider's own
  `LayoutNode` tree (relative sizes, `CardRef` leaves) in a GPUI-free module so it is unit-tested
  on Linux; rebuilt with the `DockLayout` builder the benchmark grid already uses
  (`Workspace::set_grid`). Not `DockArea::load` + `PanelRegistry`: its builders are synchronous,
  while a terminal card's session is only known after its host lists (spec 013 `Restore`).
- **Terminal cards** are referenced by spec 013's `PaneRef` (host, lineage, instance, id, name,
  created) and resolved by 013's `Restore` (wait for each host's first list, ≤ 60 s, then one
  notice) — generalised from "one window" to "every window record".
- **013 migration**: "Restart to update" now just flushes `windows.json` and starts the launcher; the
  writer of `restart.json` goes. A build with this feature still reads a `restart.json` left by a
  pre-021 build once, if `windows.json` does not exist yet, and opens those panes in one window
  (FR-028): the owner's update to 021 itself goes through that path.
- **One writer**: `windows.lock` beside the file, held with `std::fs::File::try_lock` (stable since
  Rust 1.89; the toolchain is ≥ 1.96) for the process lifetime. A second process that cannot take
  it opens one default window and never writes (FR-010). Single-instance forwarding ("open a window
  in the running copy") is out of scope.

## R9 — Several windows: what is app-wide

Today one `Workspace` (the window's root view) owns everything. Connections are already
process-wide (`remote.rs` `CLIENTS`: one `Client` per host shared by every pane, ADR-002), but
`Workspace` also owns host watchers (`watchers`, `host_events`), the roster entity, port
forwarders (`forwarders` — a second window would bind the same local ports twice), port notices,
`hosts.json` (`prefs`), updates, the vault state ("the window's key vault"), the prompter and the
editor registry (documents and LSP hubs). Duplicating those per window would break FR-024 and
constitution VI.

**Decision**: one `Shell` entity stored in a GPUI `Global` (Coding Guides "State ownership":
"shared application services may be stored as GPUI globals"; "Common failure modes": one entity
with the whole app's unrelated state) owning: roster, watchers and their event loop, forwarders
and port notices, `PrefsFile`, `Updates`, `VaultState`, `EditorRegistry` (documents and LSP hubs
become app-wide, so one stream per host and server instead of one per window), the window registry
(`WindowId → {Workspace, kind, HWND}`), the item index (session key / document key → window, for
FR-026), the window-state store (R8) and the quake controller (R14–R15). `Workspace` keeps the
dock, cards, title bar, sidebar view, explorer view, focus mode and its prompter's dialogs. The
prompter routes each request to the active window (FR-029). The `EditorRegistry.explorer` field
(the explorer's host and root used for path bars) moves to the window that renders the card.

## R10 — Close semantics

- Windows Terminal: X / Alt+F4 = `closeWindow` (that window); `quit` closes all with a confirmation
  ([WT actions](https://learn.microsoft.com/en-us/windows/terminal/customize-settings/actions)).
  Zed: closing a window closes it; `on_last_window_closed` decides about the app.
- Round 12 #4 "X closes the app" was written with one window in mind; with several windows the
  conservative reading is per-window close plus quit on the last one (Clarifications Q1).
- GPUI quits when the platform window list empties (R1). A hidden quake window is still a window,
  so the last normal window's `should_close` flushes `windows.json` and calls `cx.quit()` itself.
  The quake window's `should_close` hides it and returns `false`.

## R11 — Tear-off feasibility in GPUI

Facts:
- GPUI has no cross-window drag and drop: `App::active_drag` is app-wide but only the source
  window draws it and only that window's elements receive `on_drop` (`window.rs:4132-4170`, 6485).
- On Windows a mouse press calls `SetCapture` (`events.rs:487`), so the source window keeps getting
  mouse moves and the release even outside its bounds; positions are then outside the viewport.
  On release with no drop target GPUI clears the drag (`window.rs:6493`). `on_mouse_up_out`
  exists on elements (`elements/div.rs:283`).
- There is no typed accessor for the active drag's payload, so Divider records the dragged card
  itself when the drag starts — the pane header already builds its `DragPanel` in an `on_drag`
  closure (`ui/pane.rs:845`).
- Prior art: Zed PR #59312 (VS Code-style tab tear-out, not merged) records `last_dragged_tab` in
  `on_drag`, detects the release with `on_mouse_up_out`, removes the item and opens it in a new
  window from a stateless description; tested on Windows 11
  ([zed#59312](https://github.com/zed-industries/zed/pull/59312), request
  [zed#6722](https://github.com/zed-industries/zed/issues/6722)).

Design:
1. Card drag start (pane header via the round 13 baseline's drag, title-bar tab) → `Shell`
   records `TearOff { source window, card }`.
2. While dragging, the source window's mouse moves outside its viewport ask the platform which
   top-level window is under the cursor (Windows: `GetCursorPos` → `WindowFromPoint` →
   `GetAncestor(GA_ROOT)`, compared with the registry's HWNDs; the topmost window wins, so a
   foreign window covering Divider means "new window"). The target window is told to draw its drop
   highlight (it receives no mouse events itself — the source holds capture).
3. Mouse-up (window-level listener on the source root, capture phase) outside the viewport → pure
   `classify_drop` → `NewWindow { origin }`, `Window(id)` or `Nothing` (last card, FR-033). Inside
   the viewport, the baseline's in-window docking handles it and the record is dropped. Any
   mouse-up clears the record.
4. Move the card (R12); focus it; activate the target window.

macOS / X11: no HWND; the screen point is `window.bounds().origin + position` and the target is
the registered window whose `bounds()` contains it (z-order unknown: the active window first).
Wayland: window positions are unknown, so only "new window" (default placement).

Limits: the drag preview is drawn only inside the source window; outside it the owner sees the
cursor and the target window's highlight.

## R12 — Moving a card between windows

GPUI entities are app-owned and any window can render them; what binds to a window are
subscriptions and tasks created with `window` (`subscribe_in`, `on_focus`, `on_blur`,
`on_focus_in/out`, `observe_window_*`, `spawn_in`) and `window.use_state`.

- **Terminal card**: `TerminalPane` / `TerminalState` hold the attachment and the emulator. Their
  window-bound hooks are all Divider's own: `on_focus_in/out` (`terminal/state.rs:209`),
  `on_focus`/`on_blur` and the remote event pump `spawn_in` (`ui/pane.rs:211-309`).
  **Decision**: move the live entities: remove the panel from the source `DockArea`, add it to the
  target's, re-create the window-bound hooks through a `rebind(window, cx)` on both types (the
  event pump keeps its channel in the pane, so re-spawning it loses nothing), re-create the
  workspace-side bookkeeping (`track_pane`). Nothing detaches, so no output can be lost or
  duplicated (SC-006). Alternative: detach and re-attach with `AttachParams.last_seq`
  (`divider-proto/src/rpc.rs:676`) — needs the emulator moved anyway; rejected.
- **Editor card**: gpui-kit's `InputState::new(window, …)` subscribes privately to that window
  (`on_focus`, `on_blur`, `observe_window_activation`, `observe_window_bounds`;
  `gpui-base/src/input/base/state.rs:972-987`); these cannot be re-created from outside, so a
  moved `InputState` would lose focus and blink handling. **Decision**: `Document` entities (with
  `DocModel`: saved text, etag, modified state) move through the app-wide registry; the card is
  rebuilt in the target window and each document gets a fresh `InputState` filled with its current
  text, selections and scroll position. Undo history is lost (spec Assumptions).
- **Diff card**: rebuilt from `(host, path, scope, view mode)` — the diff is re-read from the
  daemon, as when it was opened.
- **Explorer**: each window has its own explorer view; moving it transfers `(host, root, mode)` to
  the target's explorer (shown) and hides the source's.
- The same descriptors serve restore (R8) and the palette commands (FR-034).

## R13 — Full screen and focus mode

- `Window::toggle_fullscreen()` on Windows saves the style and rectangle, strips `WS_CAPTION |
  WS_THICKFRAME | WS_SYSMENU | WS_MAXIMIZEBOX | WS_MINIMIZEBOX`, covers the monitor's physical
  bounds, marks the window "non-rude" so the taskbar hides, and restores everything on the second
  call (`window.rs:309-368`); the hit test returns nothing in full screen (no caption, no buttons).
  So the title bar in full screen keeps the tab strip and shows an "Exit full screen" button
  instead of the window buttons. macOS: native full-screen space (Ctrl+Cmd+F); Linux: the
  compositor's.
- Windows Terminal offers the same split: full screen, focus mode (hides tabs and title bar) and
  quake ([WT tips](https://learn.microsoft.com/en-us/windows/terminal/tips-and-tricks)). Divider's
  focus mode hides the sidebar and status line only (round 12 #6); the title bar stays because it
  carries the window buttons and the needs-you dot of the app mark.

## R14 — Quake hotkey

Windows Terminal: `globalSummon` / `quakeMode` keys are registered with `RegisterHotKey` on the
emperor's window (`WindowEmperor::_registerHotKey`, [source](https://github.com/microsoft/terminal/blob/main/src/cascadia/WindowsTerminal/WindowEmperor.cpp));
`quakeMode` = `globalSummon { name: "_quake", dropdownDuration: 200, toggleVisibility: true,
monitor: "toMouse", desktop: "toCurrent" }`; "Any keys bound to globalSummon actions … will not work
in other applications while the terminal is running"; the hotkey needs a running Terminal
([actions](https://learn.microsoft.com/en-us/windows/terminal/customize-settings/actions),
[megathread #8888](https://github.com/microsoft/terminal/issues/8888) incl. German-layout and
Task-Manager-foreground issues).

Decisions:
- **Own thread**: `RegisterHotKey(NULL, id, MOD_CONTROL | MOD_NOREPEAT, vk)` posts `WM_HOTKEY` to the
  calling thread's queue ([RegisterHotKey](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-registerhotkey)).
  GPUI owns the main thread's message loop and would drop a thread message, so a dedicated thread
  (`divider-hotkey`) runs `GetMessageW`, forwards presses to GPUI through a `smol` channel, and
  takes commands (stop) via `PostThreadMessageW`.
- **Key**: `desktop.json` `quake.hotkey`, GPUI keystroke syntax, default `ctrl-\``; the character is
  mapped to a virtual key with `VkKeyScanW` for the current layout (falls back to `VK_OEM_3`), which
  covers Polish programmer and German layouts (WT #10203).
- **VS Code**: VS Code binds Ctrl+` to "Toggle Terminal" while focused
  ([VS Code terminal basics](https://code.visualstudio.com/docs/terminal/basics)). A registered
  hotkey would always win. The same thread installs `SetWinEventHook(EVENT_SYSTEM_FOREGROUND, …,
  WINEVENT_OUTOFCONTEXT)` (out-of-context: no DLL injection; callbacks arrive on that thread's
  message loop, [SetWinEventHook](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwineventhook));
  on each foreground change it reads the owner's image name (`GetWindowThreadProcessId` →
  `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)` → `QueryFullProcessImageNameW`) and
  `UnregisterHotKey`s while it matches `quake.pass_through` (default `Code.exe` only — owner,
  round 12 follow-up; case-insensitive file name), re-registering when it no longer matches.
  Rejected: a low-level keyboard hook (`WH_KEYBOARD_LL`) that swallows the key selectively — runs in
  every keystroke's path, subject to `LowLevelHooksTimeout`, flagged by security tools.
- **Conflicts**: registration failure (`ERROR_HOTKEY_ALREADY_REGISTERED`) at start or at a
  re-registration → one notification per run ("Ctrl+` is used by another program; quake is off.
  Change `quake.hotkey` in desktop.json and restart Divider."); the thread retries at every
  foreground change, so quake comes back if the other program releases the key (FR-040).
- **Foreground**: the process that receives the hotkey may take the foreground
  ([SetForegroundWindow](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setforegroundwindow)
  rules: the process "received the last input event") [INFERENCE]; as in WT
  (`IslandWindow::_globalActivateWindow`), fall back to `AttachThreadInput` with the foreground
  thread + `BringWindowToTop` + `SetActiveWindow`. Elevated foreground windows (Task Manager) may
  still refuse — documented (WT #8888 known issue).
- Inside Divider Ctrl+` also toggles quake (the hotkey is global); terminal programs never see it.

## R15 — Quake window

- Kind and options: a normal GPUI window with `is_movable: false`, `is_minimizable: false`,
  `is_resizable: true`, opened hidden; its bar is the same tab strip without gpui-kit `TitleBar`'s
  window controls (it always draws Close) and without a drag area.
- Frame on summon (pure helper over physical pixels): monitor under the cursor
  (`MonitorFromPoint(GetCursorPos)`), its work area, `x = work.left`, `y = work.top`,
  `w = work.width`, `h = round(work.height × fraction)`, fraction ∈ [0.2, 0.9], default 0.5;
  applied with `SetWindowPos` (GPUI follows through `WM_MOVE`/`WM_SIZE`/`WM_DPICHANGED`). After the
  owner drags the bottom edge (`observe_window_bounds` while shown), the new fraction is stored;
  any other change (Win+Up, side edges) is undone at the next summon.
- Toggle (as WT `SummonWindow` with `toggleVisibility`): hidden → show on the mouse's monitor;
  foreground and on the mouse's monitor → hide; otherwise → bring to front on the mouse's monitor.
- Animation: WT grows a window region with `SetWindowRgn` from 0 to the full height over
  `dropdownDuration` (200 ms) and skips it when `SPI_GETCLIENTAREAANIMATION` is off
  (`IslandWindow::_doSlideAnimation`, [source](https://github.com/microsoft/terminal/blob/main/src/cascadia/WindowsTerminal/IslandWindow.cpp)).
  Divider does the same from a GPUI timer (≈ 8 ms steps, the window keeps rendering) via
  `SetWindowRgn` ([docs](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setwindowrgn)),
  reverse on hide followed by `ShowWindow(SW_HIDE)` (no taskbar button while hidden), region reset
  at the end. Reduced motion = existing `platform::reduced_motion()`. Moving the window from above
  the screen instead was rejected: on stacked monitors it would show on the upper one (WT #10201).
  Risk: region clipping of a DirectComposition swap chain (`WS_EX_NOREDIRECTIONBITMAP`) is not
  verified [INFERENCE: DWM clips the whole window visual]; fallback = no animation.
- Not topmost (round 12 #6 "no always-on-top"), no auto-hide on focus loss (WT default
  `autoHideWindow: false`).

## R16 — macOS and Linux

- Restore: GPUI's macOS displays have stable UUIDs; the same pure rules apply. Linux X11 reports
  positions; Wayland does not let clients place windows (only size applies).
- Title bar: gpui-kit `TitleBar` keeps macOS traffic lights and Linux CSD (R3).
- Full screen through GPUI on both. Tear-off as R11's fallback. Quake and the global key are
  Windows-only (macOS would need Carbon `RegisterEventHotKey` or an event tap with accessibility
  permission; X11 `XGrabKey`; Wayland has no portable global shortcut until the GlobalShortcuts
  portal) — out of scope; the code is `cfg`-gated with "unsupported" stubs so every target
  compiles. The VPS can check only the Windows build (`scripts/xwin.sh clippy`) and the GPUI-free
  logic (Linux unit tests); macOS/Linux GUI compilation is unverified until someone builds there.

## Decisions taken while the owner was away

Owner unreachable (integrator only). Each item chooses the conservative option within round 12.

1. **X with several windows** (Q1): per-window close, quit on the last normal window, "Quit Divider"
   closes all. Alternative "X always quits everything" (literal round 12 #4) rejected: it closes
   windows the owner did not click.
2. **Tear-off unit** (Q2): one card at a time. Divider's title-bar tab is one card (DESIGN.md
   "Layout"), unlike Windows Terminal where a tab holds panes. **Changed by the owner**: a single
   card or the card with its splits (see "Decisions taken during implementation", D1).
3. **Ctrl+` and VS Code** (Q3): pass-through list with foreground tracking (R14).
4. **Quake window** (Q4): its own window kind and layout (like WT's `_quake`), mouse monitor, half
   height, toggle, no auto-hide, hidden on X.
5. **What is restored** (Q5): placement, focus mode, sidebar/explorer widths and collapsed state,
   explorer target, terminal and editor cards, layout, focused card; not full screen, zoom, diff /
   history viewer cards or unsaved text. This reverses ADR-029's "no tab restore after restart" for
   editor cards because round 12 #2 asks each window to remember its layout; unsaved text is still
   not recovered.
6. **New window content**: one new terminal on this computer (like `+` and WT's new window).
7. **Last card**: not torn off into a new window (nothing to separate); may move to another window,
   leaving an empty window open rather than closing it under the owner.
8. **Full screen not restored**: avoids starting in a state with no visible window controls.
9. **Second copy**: single writer by lock; no instance forwarding.
10. **Pane management inside a window** (round 13) is a baseline delivered separately; file preview
    is spec 022; 021 reuses none of their keys (Ctrl+Shift+Enter, Alt+Shift+arrows,
    Ctrl+Alt+arrows, Ctrl+Shift+W).
11. **Keys**: Ctrl+Shift+N new window, F11 full screen, Shift+F11 focus mode, Ctrl+` quake (all free
    in `keys.rs` and the round 13 list); quit has no key on Windows (Alt+F4 on the last window).

## Owner answers after the documents (round 12 follow-up)

`docs/decisions.md`, round 12, "Doprecyzowanie po dokumentacji 021": X closes only its own window
and the last one quits (decision 1 confirmed); tear-off of a single card **or** a whole card with
its splits (decision 2 changed); the quake window does not hide on focus loss (confirmed); Ctrl+`
is given back only to VS Code, `Code.exe` (the Insiders entry is dropped from the default);
editor files reopen after a restart with fresh content from the host and no unsaved text
(decision 5 confirmed; ADR-029 changed); Alt+Space opens the window's system menu and no longer
reaches terminal programs (R5 confirmed).

## Decisions taken during implementation

The owner is reachable only through the integrator; nothing was asked. Each item picks the
conservative option.

- **D0 — Baseline re-check (T003)** against merged `main` (specs 009–022, ADR-033/034): the
  title bar holds the app mark, the sidebar and explorer toggles (round 13), one tab per terminal
  card and one per editor card (diff and history cards have no title-bar tab), `+`, a spacer,
  Hosts and glass; all interactive ones need `occlude()`. The card header drag is
  `ui/dock_chrome.rs::header` (`DragPanel`), not `ui/pane.rs`. Sidebar and explorer store
  `visible` + `width` in `desktop.json` (`sidebar` 240–480, `explorer` 200–480); `PanelSide.collapsed`
  is their inverse. spec 013's restart path (`ui/mod.rs`, `Workspace::restart`) is unchanged.
  The editor card (016) now also holds spec 022's preview views; a restored editor card reopens
  its files as normal tabs and each view (preview or code) follows its file type. `Document::new`
  takes the window (its `InputState` binds to it).
- **D1 — "A card with its splits"**: the card's split group is the smallest split holding it,
  moved with its arrangement. Shift held at the release of a header or title-bar tab drag moves
  the group; palette "Move group to new window" / "Move group to window…" are its keyboard path.
  A card outside any split moves alone; a group that is the whole layout cannot go to a new
  window (FR-033). Rejected: the whole window content (that is "merge windows", not tear-off) and
  only the dock's stacked tabs (rarely used; already covered by moving the card that holds them).
- **D2 — Editor registry stays per window**: each `Document` owns a gpui-kit `InputState` bound to
  the window it was created in (R12), so documents cannot be shared between windows anyway. Each
  window keeps its `EditorRegistry`; the daemon already multiplexes language servers (ADR-029), so
  a second window costs one more `lsp` stream per host and server, not one more server. A document
  is still shown in only one window (D3). Moving an editor card rebuilds its documents in the
  target window's registry.
- **D3 — Item index by lookup**: instead of a stored `ItemKey → window` map, `Shell` asks every
  registered window for its sessions and documents when something opens (≤ 17 windows, a few
  cards each). Nothing to keep in sync on close or move.
- **D4 — One prompter**: SSH, host-key and vault prompts go through one app-wide channel whose
  receiver shows each request in the most recently active Divider window (FR-029).
- **D5 — Restore builds the layout as cards arrive**: a restored window rebuilds its dock from
  the remembered tree each time a host lists (terminal cards, matched by spec 013's
  `match_pane`) or connects (editor cards, files read fresh; owner answer). Once the owner changes
  the layout meanwhile, late cards are added beside the focused card instead. One notice per
  window for what did not come back (60 s wait).
- **D6 — Editor cards move by their files**: a moved editor card reopens its files in the target
  window and each document takes over the unsaved text of the source (it stays modified); the
  cursor position and undo history are not carried. Diff cards are reopened from their target;
  history viewer cards do not move. The explorer moves only by the palette while it has focus.
- **D7 — Records never read the window being updated**: closing, quitting and restarting hand
  the shell the asking window's own record (GPUI cannot read an entity during its update).
- **D8 — Title-bar tooltips**: gpui-kit's window buttons keep their own (no tooltips); adding
  "Minimize / Maximize / Restore / Close" needs a gpui-kit change and is left out.
- **D9 — Quake height** is taken from the window's frame against the work area of the monitor
  under the cursor when its bottom edge is dragged; other changes are undone at the next summon.
- **D10 — macOS check not run**: the desktop (GPUI with Metal) has no cross-build from this Linux
  VPS — `scripts/macos-sdk-stubs.sh` stubs only the daemon's frameworks; the Win32 code is
  `cfg(windows)` with stubs elsewhere. The first Mac build is the check.
- **D11 — A moved editor keeps its base version** (integrator, data-loss review): the carried
  unsaved text travels with the file version (etag) it was based on, and the new document saves
  against that version, so a change on disk between load and move is a save conflict (the 016
  conflict bar), never a silent overwrite.
