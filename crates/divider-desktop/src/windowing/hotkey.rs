//! The system-wide quake key (contracts/platform.md `windowing::hotkey`, research R14): a
//! `divider-hotkey` thread with its own message loop owns `RegisterHotKey`, and a foreground
//! WinEvent hook gives the key up while a pass-through program (VS Code) is in front. Other
//! platforms have no global key in this feature.

#[cfg(not(windows))]
use super::quake::Hotkey;

/// What the thread reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyEvent {
    Pressed,
    /// Registration failed (another program owns the key); sent once per run.
    Unavailable {
        reason: String,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum HotkeyError {
    /// No global key on this platform.
    Unsupported,
    /// The thread could not start.
    Thread(String),
}

/// The running thread; [`HotkeyThread::stop`] ends it.
pub struct HotkeyThread {
    #[cfg(windows)]
    thread_id: u32,
    #[cfg(windows)]
    join: Option<std::thread::JoinHandle<()>>,
}

/// Starts the key thread; presses arrive on the receiver.
#[cfg(not(windows))]
pub fn start(
    _hotkey: Hotkey,
    _pass_through: Vec<String>,
) -> Result<(HotkeyThread, smol::channel::Receiver<HotkeyEvent>), HotkeyError> {
    Err(HotkeyError::Unsupported)
}

#[cfg(not(windows))]
impl HotkeyThread {
    pub fn stop(self) {}
}

#[cfg(windows)]
pub use imp::start;

#[cfg(windows)]
mod imp {
    use std::cell::RefCell;

    use windows_sys::Win32::Foundation::{CloseHandle, HWND};
    use windows_sys::Win32::System::Threading::{
        GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey, UnregisterHotKey,
        VkKeyScanW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, EVENT_SYSTEM_FOREGROUND, GetForegroundWindow, GetMessageW,
        GetWindowThreadProcessId, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
        TranslateMessage, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WM_HOTKEY, WM_QUIT,
        WM_USER,
    };

    use super::{HotkeyError, HotkeyEvent, HotkeyThread};
    use crate::windowing::quake::{Hotkey, Key, VK_OEM_3, passes_through, virtual_key};

    const HOTKEY_ID: i32 = 1;
    /// Posted by `start` once the thread's queue exists.
    const WM_READY: u32 = WM_USER + 1;

    /// The thread's state, reached from the WinEvent callback (it runs on this thread).
    struct State {
        mods: u32,
        vk: u32,
        pass_through: Vec<String>,
        registered: bool,
        told_unavailable: bool,
        events: smol::channel::Sender<HotkeyEvent>,
    }

    thread_local! {
        static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    }

    pub fn start(
        hotkey: Hotkey,
        pass_through: Vec<String>,
    ) -> Result<(HotkeyThread, smol::channel::Receiver<HotkeyEvent>), HotkeyError> {
        let (tx, rx) = smol::channel::unbounded();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<u32>();
        let join = std::thread::Builder::new()
            .name("divider-hotkey".into())
            .spawn(move || run(hotkey, pass_through, tx, &ready_tx))
            .map_err(|e| HotkeyError::Thread(e.to_string()))?;
        let thread_id = ready_rx
            .recv()
            .map_err(|_| HotkeyError::Thread("the key thread ended".into()))?;
        Ok((
            HotkeyThread {
                thread_id,
                join: Some(join),
            },
            rx,
        ))
    }

    impl HotkeyThread {
        /// Unhooks, unregisters and joins the thread.
        pub fn stop(mut self) {
            // SAFETY: posting to a thread id is valid even when the thread already ended.
            unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
    }

    fn modifiers(h: &Hotkey) -> u32 {
        let mut mods = MOD_NOREPEAT;
        if h.ctrl {
            mods |= MOD_CONTROL;
        }
        if h.alt {
            mods |= MOD_ALT;
        }
        if h.shift {
            mods |= MOD_SHIFT;
        }
        if h.win {
            mods |= MOD_WIN;
        }
        mods
    }

    /// The key's virtual-key code in the current layout (`` ` `` falls back to `VK_OEM_3`).
    fn vk_of(key: Key) -> Option<u32> {
        match key {
            Key::Char(c) => {
                let mut units = [0u16; 2];
                let unit = *c.encode_utf16(&mut units).first()?;
                // SAFETY: plain value call.
                let scan = unsafe { VkKeyScanW(unit) };
                if scan == -1 {
                    (c == '`').then_some(VK_OEM_3)
                } else {
                    Some(u32::from((scan as u16) & 0xFF))
                }
            }
            other => virtual_key(other),
        }
    }

    fn run(
        hotkey: Hotkey,
        pass_through: Vec<String>,
        events: smol::channel::Sender<HotkeyEvent>,
        ready: &std::sync::mpsc::Sender<u32>,
    ) {
        let mut msg: MSG = unsafe { std::mem::zeroed() };
        // SAFETY: creates this thread's message queue so PostThreadMessageW reaches it.
        unsafe {
            PeekMessageW(
                &mut msg,
                std::ptr::null_mut(),
                WM_READY,
                WM_READY,
                PM_NOREMOVE,
            )
        };
        // SAFETY: plain value call.
        let _ = ready.send(unsafe { GetCurrentThreadId() });
        let Some(vk) = vk_of(hotkey.key) else {
            let _ = events.try_send(HotkeyEvent::Unavailable {
                reason: "the key is not on this keyboard layout".into(),
            });
            return;
        };
        STATE.with(|s| {
            *s.borrow_mut() = Some(State {
                mods: modifiers(&hotkey),
                vk,
                pass_through,
                registered: false,
                told_unavailable: false,
                events,
            });
        });
        // SAFETY: an out-of-context hook; the callback runs on this thread's message loop.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_FOREGROUND,
                std::ptr::null_mut(),
                Some(on_foreground),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        // SAFETY: plain value call.
        evaluate(unsafe { GetForegroundWindow() });
        loop {
            // SAFETY: `msg` is a valid MSG; a null window takes thread messages too.
            let got = unsafe { GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) };
            if got <= 0 {
                break;
            }
            if msg.message == WM_HOTKEY && msg.wParam == HOTKEY_ID as usize {
                STATE.with(|s| {
                    if let Some(state) = s.borrow().as_ref() {
                        let _ = state.events.try_send(HotkeyEvent::Pressed);
                    }
                });
                continue;
            }
            // SAFETY: standard dispatch of a message this thread received.
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if !hook.is_null() {
            // SAFETY: the hook was created above on this thread.
            unsafe { UnhookWinEvent(hook) };
        }
        STATE.with(|s| {
            if let Some(state) = s.borrow_mut().take()
                && state.registered
            {
                // SAFETY: the key was registered by this thread.
                unsafe { UnregisterHotKey(std::ptr::null_mut(), HOTKEY_ID) };
            }
        });
    }

    unsafe extern "system" fn on_foreground(
        _hook: HWINEVENTHOOK,
        _event: u32,
        hwnd: HWND,
        _object: i32,
        _child: i32,
        _thread: u32,
        _time: u32,
    ) {
        evaluate(hwnd);
    }

    /// The foreground changed to `hwnd`: give the key up for a pass-through program, take it
    /// (back) otherwise; a failed registration is reported once and retried next time.
    fn evaluate(hwnd: HWND) {
        let image = image_of(hwnd);
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            let Some(state) = s.as_mut() else { return };
            let keep_off = image
                .as_deref()
                .is_some_and(|i| passes_through(i, &state.pass_through));
            if keep_off && state.registered {
                // SAFETY: the key was registered by this thread.
                unsafe { UnregisterHotKey(std::ptr::null_mut(), HOTKEY_ID) };
                state.registered = false;
            } else if !keep_off && !state.registered {
                // SAFETY: registers for this thread's queue (null window).
                let ok = unsafe {
                    RegisterHotKey(std::ptr::null_mut(), HOTKEY_ID, state.mods, state.vk)
                } != 0;
                state.registered = ok;
                if !ok && !state.told_unavailable {
                    state.told_unavailable = true;
                    let reason = std::io::Error::last_os_error().to_string();
                    let _ = state.events.try_send(HotkeyEvent::Unavailable { reason });
                }
            }
        });
    }

    /// The image path of the process owning `hwnd` (`None`: no window or access denied).
    fn image_of(hwnd: HWND) -> Option<String> {
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        // SAFETY: `pid` is a valid out pointer.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == 0 {
            return None;
        }
        // SAFETY: plain value call; the handle is closed below.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: `buf` holds `len` units.
        let ok = unsafe {
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len)
        } != 0;
        // SAFETY: `process` was opened above.
        unsafe { CloseHandle(process) };
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}
