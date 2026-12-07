//! Platform specifics in one place (constitution VII): glass availability, process metrics,
//! machine information. Windows implementations; other platforms report "unknown".

use std::time::Duration;

/// Whether the window may use the blurred backdrop: Windows "Transparency effects" on and
/// not a Remote Desktop session (research.md R10).
#[must_use]
pub fn glass_available() -> bool {
    imp::glass_available()
}

/// Whether the user turned animation effects off (Windows: Settings → Accessibility → Animation
/// effects); the tracking arc then stands still (spec 008 R16).
#[must_use]
pub fn reduced_motion() -> bool {
    imp::reduced_motion()
}

/// CPU time (kernel + user) used by this process so far.
#[must_use]
pub fn process_cpu_time() -> Option<Duration> {
    imp::process_cpu_time()
}

/// Private bytes of this process.
#[must_use]
pub fn private_bytes() -> Option<u64> {
    imp::private_bytes()
}

/// "Windows 11 Pro 26100"-style OS description.
#[must_use]
pub fn os_description() -> Option<String> {
    imp::os_description()
}

/// CPU model name.
#[must_use]
pub fn cpu_name() -> Option<String> {
    imp::cpu_name()
}

#[cfg(windows)]
mod imp {
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{ERROR_SUCCESS, FILETIME};
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_REMOTESESSION, SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn reg_dword(root: HKEY, key: &str, value: &str) -> Option<u32> {
        let (key, value) = (wide(key), wide(value));
        let mut data = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: valid NUL-terminated strings and a DWORD-sized buffer.
        let status = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&raw mut data).cast(),
                &raw mut size,
            )
        };
        (status == ERROR_SUCCESS).then_some(data)
    }

    fn reg_string(root: HKEY, key: &str, value: &str) -> Option<String> {
        let (key, value) = (wide(key), wide(value));
        let mut buffer = vec![0u16; 512];
        let mut size = (buffer.len() * 2) as u32;
        // SAFETY: valid NUL-terminated strings; `size` is the buffer size in bytes.
        let status = unsafe {
            RegGetValueW(
                root,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &raw mut size,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        let len = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
        Some(String::from_utf16_lossy(&buffer[..len]).trim().to_owned())
    }

    pub fn glass_available() -> bool {
        // SAFETY: no preconditions.
        let remote = unsafe { GetSystemMetrics(SM_REMOTESESSION) } != 0;
        let transparency = reg_dword(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "EnableTransparency",
        )
        // Missing value: Windows' default is on.
        .is_none_or(|v| v != 0);
        transparency && !remote
    }

    pub fn reduced_motion() -> bool {
        let mut enabled: i32 = 1;
        // SAFETY: SPI_GETCLIENTAREAANIMATION writes one BOOL into the given buffer.
        let ok = unsafe {
            SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0)
        };
        ok != 0 && enabled == 0
    }

    fn duration(time: FILETIME) -> Duration {
        let ticks = (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
        Duration::from_nanos(ticks.saturating_mul(100))
    }

    pub fn process_cpu_time() -> Option<Duration> {
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: the pseudo handle of this process and valid out pointers.
        let ok = unsafe {
            GetProcessTimes(
                GetCurrentProcess(),
                &raw mut created,
                &raw mut exited,
                &raw mut kernel,
                &raw mut user,
            )
        };
        (ok != 0).then(|| duration(kernel) + duration(user))
    }

    pub fn private_bytes() -> Option<u64> {
        // SAFETY: zeroed is a valid value for this plain C struct.
        let mut counters: PROCESS_MEMORY_COUNTERS_EX = unsafe { std::mem::zeroed() };
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        // SAFETY: the EX struct starts with PROCESS_MEMORY_COUNTERS and `cb` says its size.
        let ok = unsafe {
            GetProcessMemoryInfo(
                GetCurrentProcess(),
                (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
                counters.cb,
            )
        };
        (ok != 0).then_some(counters.PrivateUsage as u64)
    }

    pub fn os_description() -> Option<String> {
        let key = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
        let build = reg_string(HKEY_LOCAL_MACHINE, key, "CurrentBuild")?;
        // ProductName still says "Windows 10" on Windows 11; the build number decides.
        let name = if build.parse::<u32>().is_ok_and(|b| b >= 22_000) {
            "Windows 11"
        } else {
            "Windows 10"
        };
        let edition = reg_string(HKEY_LOCAL_MACHINE, key, "EditionID").unwrap_or_default();
        let display = reg_string(HKEY_LOCAL_MACHINE, key, "DisplayVersion").unwrap_or_default();
        Some(format!("{name} {edition} {display} build {build}").replace("  ", " "))
    }

    pub fn cpu_name() -> Option<String> {
        reg_string(
            HKEY_LOCAL_MACHINE,
            r"HARDWARE\DESCRIPTION\System\CentralProcessor\0",
            "ProcessorNameString",
        )
    }
}

#[cfg(not(windows))]
mod imp {
    use std::time::Duration;

    pub fn glass_available() -> bool {
        false
    }
    pub fn reduced_motion() -> bool {
        false
    }
    pub fn process_cpu_time() -> Option<Duration> {
        None
    }
    pub fn private_bytes() -> Option<u64> {
        None
    }
    pub fn os_description() -> Option<String> {
        None
    }
    pub fn cpu_name() -> Option<String> {
        None
    }
}

// ----- window helpers (spec 021 contracts/platform.md) ---------------------------------------

use gpui_kit::Window;

use crate::windowing::quake::RectPx;

/// The window's `HWND` (Windows; `None` elsewhere).
#[must_use]
pub fn hwnd(window: &Window) -> Option<isize> {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        match HasWindowHandle::window_handle(window).ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        None
    }
}

/// The window is minimized (its reported bounds are then not a place to remember).
#[must_use]
pub fn is_minimized(window: &Window) -> bool {
    hwnd(window).is_some_and(win::is_minimized)
}

/// The cursor in physical screen pixels (Windows).
#[must_use]
pub fn cursor_screen() -> Option<(i32, i32)> {
    win::cursor_screen()
}

/// The top-level window under a physical screen point (Windows).
#[must_use]
pub fn top_window_at(point: (i32, i32)) -> Option<isize> {
    win::top_window_at(point)
}

/// The monitor under the cursor: its handle and physical work area (Windows).
#[must_use]
pub fn monitor_at_cursor() -> Option<(isize, RectPx)> {
    win::monitor_at_cursor()
}

/// The window's physical frame (Windows).
#[must_use]
pub fn window_rect(window: &Window) -> Option<RectPx> {
    hwnd(window).and_then(win::window_rect)
}

/// Moves and sizes the window in physical pixels without activating it.
pub fn place(window: &Window, rect: RectPx) {
    if let Some(h) = hwnd(window) {
        win::place(h, rect);
    }
}

/// Clips the window to its top `height` pixels (`None`: no clip) — the quake reveal.
pub fn set_reveal(window: &Window, width: i32, height: Option<i32>) {
    if let Some(h) = hwnd(window) {
        win::set_reveal(h, width, height);
    }
}

/// Hides the window (no taskbar button).
pub fn hide(window: &Window) {
    if let Some(h) = hwnd(window) {
        win::show(h, false);
    }
}

/// Shows the window without activating it.
pub fn show_no_activate(window: &Window) {
    if let Some(h) = hwnd(window) {
        win::show(h, true);
    }
}

/// Brings the window to the foreground (with the `AttachThreadInput` fallback on Windows).
pub fn bring_to_front(window: &Window) {
    match hwnd(window) {
        Some(h) => win::bring_to_front(h),
        None => window.activate_window(),
    }
}

/// The window is the foreground window.
#[must_use]
pub fn is_foreground(window: &Window) -> bool {
    match hwnd(window) {
        Some(h) => win::foreground() == Some(h),
        None => window.is_window_active(),
    }
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateRectRgn, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
        SetWindowRgn,
    };
    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, GA_ROOT, GetAncestor, GetCursorPos, GetForegroundWindow, GetWindowRect,
        GetWindowThreadProcessId, IsIconic, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOZORDER,
        SetForegroundWindow, SetWindowPos, ShowWindow, WindowFromPoint,
    };

    use crate::windowing::quake::RectPx;

    fn h(hwnd: isize) -> HWND {
        hwnd as HWND
    }

    pub fn is_minimized(hwnd: isize) -> bool {
        // SAFETY: plain query on a window handle.
        unsafe { IsIconic(h(hwnd)) != 0 }
    }

    pub fn cursor_screen() -> Option<(i32, i32)> {
        let mut p = POINT { x: 0, y: 0 };
        // SAFETY: `p` is a valid out pointer.
        (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
    }

    pub fn top_window_at((x, y): (i32, i32)) -> Option<isize> {
        // SAFETY: plain queries.
        let w = unsafe { WindowFromPoint(POINT { x, y }) };
        if w.is_null() {
            return None;
        }
        let root = unsafe { GetAncestor(w, GA_ROOT) };
        (!root.is_null()).then_some(root as isize)
    }

    pub fn monitor_at_cursor() -> Option<(isize, RectPx)> {
        let (x, y) = cursor_screen()?;
        // SAFETY: plain query; the info struct carries its size.
        let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
        if monitor.is_null() {
            return None;
        }
        let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
            return None;
        }
        Some((monitor as isize, rect_px(&info.rcWork)))
    }

    fn rect_px(r: &RECT) -> RectPx {
        RectPx {
            x: r.left,
            y: r.top,
            w: r.right - r.left,
            h: r.bottom - r.top,
        }
    }

    pub fn window_rect(hwnd: isize) -> Option<RectPx> {
        let mut r: RECT = unsafe { std::mem::zeroed() };
        // SAFETY: `r` is a valid out pointer.
        (unsafe { GetWindowRect(h(hwnd), &mut r) } != 0).then(|| rect_px(&r))
    }

    pub fn place(hwnd: isize, r: RectPx) {
        // SAFETY: plain call on a window handle.
        unsafe {
            SetWindowPos(
                h(hwnd),
                std::ptr::null_mut(),
                r.x,
                r.y,
                r.w,
                r.h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
    }

    pub fn set_reveal(hwnd: isize, width: i32, height: Option<i32>) {
        // SAFETY: the system owns the region after a successful SetWindowRgn.
        unsafe {
            let region = match height {
                Some(height) => CreateRectRgn(0, 0, width.max(1), height.max(0)),
                None => std::ptr::null_mut(),
            };
            SetWindowRgn(h(hwnd), region, 1);
        }
    }

    pub fn show(hwnd: isize, visible: bool) {
        // SAFETY: plain call on a window handle.
        unsafe { ShowWindow(h(hwnd), if visible { SW_SHOWNA } else { SW_HIDE }) };
    }

    pub fn foreground() -> Option<isize> {
        // SAFETY: plain query.
        let w = unsafe { GetForegroundWindow() };
        (!w.is_null()).then_some(w as isize)
    }

    /// `SetForegroundWindow`; when Windows refuses (another process has the foreground), the
    /// input of the foreground thread is attached for the call (Windows Terminal's fallback).
    pub fn bring_to_front(hwnd: isize) {
        // SAFETY: plain calls on window handles and thread ids; the attach is undone.
        unsafe {
            if SetForegroundWindow(h(hwnd)) != 0 {
                return;
            }
            let fg = GetForegroundWindow();
            let fg_thread = GetWindowThreadProcessId(fg, std::ptr::null_mut());
            let me = GetCurrentThreadId();
            let attached =
                fg_thread != 0 && fg_thread != me && AttachThreadInput(fg_thread, me, 1) != 0;
            BringWindowToTop(h(hwnd));
            SetActiveWindow(h(hwnd));
            SetForegroundWindow(h(hwnd));
            if attached {
                AttachThreadInput(fg_thread, me, 0);
            }
        }
    }
}

#[cfg(not(windows))]
mod win {
    use crate::windowing::quake::RectPx;

    pub fn is_minimized(_: isize) -> bool {
        false
    }
    pub fn cursor_screen() -> Option<(i32, i32)> {
        None
    }
    pub fn top_window_at(_: (i32, i32)) -> Option<isize> {
        None
    }
    pub fn monitor_at_cursor() -> Option<(isize, RectPx)> {
        None
    }
    pub fn window_rect(_: isize) -> Option<RectPx> {
        None
    }
    pub fn place(_: isize, _: RectPx) {}
    pub fn set_reveal(_: isize, _: i32, _: Option<i32>) {}
    pub fn show(_: isize, _: bool) {}
    pub fn foreground() -> Option<isize> {
        None
    }
    pub fn bring_to_front(_: isize) {}
}
