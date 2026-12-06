# Contract: Platform seam (spec 021)

Constitution VII: one place per concern. All Win32 code for this feature sits in two modules;
every other module calls the functions below and never `windows_sys` directly.

- `crates/divider-desktop/src/windowing/hotkey.rs` — GPUI-free: the hotkey thread (builds without
  the `gui` feature; the Windows body is `#[cfg(windows)]`).
- `crates/divider-desktop/src/ui/platform.rs` — existing "platform specifics in one place"; gains
  the window helpers that need a GPUI `Window` (its `HWND` via `raw_window_handle`).

Non-Windows builds compile the same signatures with the fallbacks listed.

## `windowing::hotkey`

```rust
pub struct HotkeyThread { /* thread id, join handle */ }
pub enum HotkeyEvent { Pressed, Unavailable { reason: String } }

/// Starts the thread; events arrive on the returned receiver (smol channel, unbounded).
pub fn start(hotkey: Hotkey, pass_through: Vec<String>)
    -> Result<(HotkeyThread, smol::channel::Receiver<HotkeyEvent>), HotkeyError>;
impl HotkeyThread { pub fn stop(self); }   // PostThreadMessageW(WM_QUIT) + join
```

Windows behaviour (research R14):
1. Thread `divider-hotkey`: `PeekMessageW` once to create its queue, then
   `RegisterHotKey(NULL, 1, mods | MOD_NOREPEAT, vk)` with `vk` from `VkKeyScanW(char)` (low byte;
   `-1` → `VK_OEM_3` for `` ` ``, else `Unavailable`) or the named key's VK.
2. `SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, NULL, cb, 0, 0,
   WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS)`; also evaluated once for the current
   `GetForegroundWindow()` at start.
3. Foreground callback: image name of the window's process (`GetWindowThreadProcessId`,
   `OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION)`, `QueryFullProcessImageNameW`, file name
   only); `windowing::quake::passes_through(name, list)` → `UnregisterHotKey` if registered, else
   `RegisterHotKey` if not registered. Unknown image (access denied) = not pass-through.
4. `WM_HOTKEY` → `HotkeyEvent::Pressed`. A failed registration (start or re-registration) →
   `HotkeyEvent::Unavailable` once; the thread keeps running and retries at the next foreground
   change (another program may release the key).
5. `stop`: `UnhookWinEvent`, `UnregisterHotKey`, leave the loop.

Other platforms: `start` returns `Err(HotkeyError::Unsupported)`; the quake command is not
registered.

## `ui::platform` window helpers (Windows; fallbacks in brackets)

| Function | Win32 | Fallback |
|---|---|---|
| `hwnd(window) -> Option<isize>` | `HasWindowHandle` → `Win32WindowHandle.hwnd` | `None` |
| `cursor_screen() -> Option<(i32, i32)>` (pp) | `GetCursorPos` | `None` (callers use GPUI positions) |
| `top_window_at(point) -> Option<isize>` | `WindowFromPoint` → `GetAncestor(GA_ROOT)` | `None` |
| `monitor_work_area_at(point) -> Option<RectPx>` | `MonitorFromPoint(MONITOR_DEFAULTTONEAREST)` + `GetMonitorInfoW.rcWork` | `None` |
| `place(window, RectPx)` | `SetWindowPos(SWP_NOZORDER \| SWP_NOACTIVATE)` | no-op |
| `set_reveal(window, height_px: Option<i32>)` | `SetWindowRgn(CreateRectRgn(0,0,w,h), TRUE)`; `None` → `SetWindowRgn(NULL)` | no-op |
| `hide(window)` / `show_no_activate(window)` | `ShowWindow(SW_HIDE)` / `ShowWindow(SW_SHOWNA)` | no-op |
| `bring_to_front(window)` | `SetForegroundWindow`; on failure `AttachThreadInput(fg, self)` + `BringWindowToTop` + `SetActiveWindow`, detached after | `Window::activate_window()` |
| `is_foreground(window) -> bool` | `GetForegroundWindow() == hwnd` | `Window::is_window_active()` |
| `reduced_motion()` | existing (`SPI_GETCLIENTAREAANIMATION`) | existing |

## GPUI-level contract used by the UI (all platforms)

- Placement: `WindowOptions { window_bounds, display_id, window_min_size: 400 × 300, show: false }`,
  then `Window::activate_window()` (research R1).
- Snapshot: `cx.observe_window_bounds` → `Window::window_bounds()` + `Window::display(cx)`.
- Title-bar hit testing: gpui-kit `TitleBar` (drag area) with occluding children; maximize keeps
  `WindowControlArea::Max` (research R3–R4). No fork patch.
- Full screen: `Window::toggle_fullscreen()`, `Window::is_fullscreen()`.
- Close: `Window::on_window_should_close`, `App::quit()`.

## `windows-sys` features added to `crates/divider-desktop/Cargo.toml`

`Win32_Graphics_Gdi` (regions, monitors), `Win32_UI_Input_KeyboardAndMouse` (`RegisterHotKey`,
`VkKeyScanW`), `Win32_UI_Accessibility` (`SetWinEventHook`); already present:
`Win32_Foundation`, `Win32_System_Threading` (`OpenProcess`, `QueryFullProcessImageNameW`,
`AttachThreadInput`), `Win32_UI_WindowsAndMessaging`. New direct dependency (gui only):
`raw-window-handle = "0.6"` (already in the graph through gpui).
