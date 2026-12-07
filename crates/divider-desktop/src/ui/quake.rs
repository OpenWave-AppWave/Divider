//! The quake window (spec 021 US6, research R14–R15): a whole Divider workspace that drops down
//! from the top of the monitor under the mouse on a system-wide key (Windows). The key comes from
//! the `divider-hotkey` thread; the frame, the toggle and the 200 ms reveal are
//! `windowing::quake`'s; Win32 window calls are `ui::platform`'s. It never hides by itself
//! (owner, round 12 follow-up): only the key, Alt+F4 or the system menu's Close hide it.

use std::time::Duration;

use gpui_kit::component::WindowExt as _;
use gpui_kit::*;

use crate::settings::Settings;
use crate::ui::platform;
use crate::ui::shell::{Registered, Shell, WindowKind, shell};
use crate::ui::sidebar::now_ms;
use crate::ui::window as window_ui;
use crate::ui::workspace::Workspace;
use crate::windowing::hotkey::{self, HotkeyEvent, HotkeyThread};
use crate::windowing::quake::{
    Hotkey, QuakeState, REVEAL_MS, RectPx, Step, Visible, height_of, quake_frame,
};
use crate::windowing::state::WindowRecord;

/// One animation frame (≈ 120 Hz, as Windows Terminal's region steps).
const FRAME: Duration = Duration::from_millis(8);

struct Quake {
    state: QuakeState,
    thread: Option<HotkeyThread>,
    /// The key as the notice names it ("Ctrl+`").
    label: String,
    /// The key is registered (the palette offers the command).
    available: bool,
    /// The remembered quake window, opened at the first summon.
    record: Option<WindowRecord>,
    /// The frame of the running animation.
    frame: RectPx,
    animation: Option<Task<()>>,
}

impl Global for Quake {}

/// Starts the key thread (Windows; only the process that owns the window state). `record` is
/// the quake window remembered in `windows.json`.
pub fn start(record: Option<WindowRecord>, cx: &mut App) {
    let settings = Settings::load().quake;
    let key = Hotkey::from_setting(&settings.hotkey);
    let label = key.label();
    let (thread, events) = match hotkey::start(key, settings.pass_through) {
        Ok(started) => started,
        Err(hotkey::HotkeyError::Unsupported) => return,
        Err(hotkey::HotkeyError::Thread(e)) => {
            eprintln!("divider: the quake key thread did not start: {e}");
            return;
        }
    };
    cx.set_global(Quake {
        state: QuakeState::default(),
        thread: Some(thread),
        label,
        available: true,
        record,
        frame: RectPx::default(),
        animation: None,
    });
    cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            cx.update(|cx| match event {
                HotkeyEvent::Pressed => toggle(cx),
                HotkeyEvent::Unavailable { reason } => unavailable(&reason, cx),
            });
        }
    })
    .detach();
}

/// Stops the key thread (quit).
pub fn stop(cx: &mut App) {
    if cx.try_global::<Quake>().is_none() {
        return;
    }
    if let Some(thread) = cx.global_mut::<Quake>().thread.take() {
        thread.stop();
    }
}

/// The quake key is registered (the palette's "Toggle quake window").
#[must_use]
pub fn available(cx: &App) -> bool {
    cx.try_global::<Quake>().is_some_and(|q| q.available)
}

/// The key is taken by another program: one notice per run; quake is off until it is free.
fn unavailable(reason: &str, cx: &mut App) {
    eprintln!("divider: the quake key is not registered: {reason}");
    let label = {
        let q = cx.global_mut::<Quake>();
        q.available = false;
        q.label.clone()
    };
    let text = format!(
        "{label} is used by another program, so the quake window is off. Change quake.hotkey \
         in desktop.json and restart Divider."
    );
    let handle = shell(cx).read(cx).active_handle();
    if let Some(handle) = handle {
        cx.defer(move |cx| {
            let _ = handle.update(cx, |_, window, cx| window.push_notification(text, cx));
        });
    }
}

/// The window, opened hidden at the first summon (its remembered cards, or a new terminal on
/// this computer).
fn quake_window(shell: &Entity<Shell>, cx: &mut App) -> Option<Registered> {
    if let Some(w) = shell.read(cx).quake_window().cloned() {
        return Some(w);
    }
    let record = cx.global_mut::<Quake>().record.take();
    let id = record
        .as_ref()
        .map(|r| r.id)
        .unwrap_or_else(|| crate::windowing::state::new_id(&shell.read(cx).ids()));
    window_ui::open(
        shell,
        WindowKind::Quake,
        id,
        None,
        cx,
        move |ws, window, cx| match record {
            Some(record) if record.layout.is_some() => ws.apply_record(record, window, cx),
            _ => ws.add_remote("local", window, cx),
        },
    )?;
    shell.read(cx).quake_window().cloned()
}

/// A press of the key (or the palette command): show, hide or bring forward (data-model.md
/// QuakeState).
pub fn toggle(cx: &mut App) {
    if cx.try_global::<Quake>().is_none() {
        return;
    }
    let shell = shell(cx);
    let Some((monitor, work)) = platform::monitor_at_cursor() else {
        return;
    };
    let Some(w) = quake_window(&shell, cx) else {
        return;
    };
    let foreground = w
        .handle
        .update(cx, |_, window, _| platform::is_foreground(window))
        .unwrap_or(false);
    let duration = if platform::reduced_motion() {
        0
    } else {
        REVEAL_MS
    };
    let frame = quake_frame(work, shell.read(cx).quake_height);
    let step = {
        let q = cx.global_mut::<Quake>();
        let step = q.state.toggle(now_ms(), duration, foreground, monitor);
        if matches!(step, Step::Show | Step::BringForward) {
            q.frame = frame;
        }
        step
    };
    match step {
        Step::Show => {
            let _ = w.handle.update(cx, |_, window, _| {
                platform::place(window, frame);
                platform::set_reveal(window, frame.w, Some(0));
                platform::show_no_activate(window);
                platform::bring_to_front(window);
            });
            settle_or_animate(&w, duration, cx);
        }
        Step::BringForward => {
            let _ = w.handle.update(cx, |_, window, _| {
                platform::place(window, frame);
                platform::set_reveal(window, frame.w, None);
                platform::bring_to_front(window);
            });
        }
        Step::Hide | Step::Reverse => settle_or_animate(&w, duration, cx),
    }
}

/// Without animation the state is already settled; otherwise one task steps the region until
/// the reveal or conceal ends (a press meanwhile turns it around).
fn settle_or_animate(w: &Registered, duration: u64, cx: &mut App) {
    if duration == 0 {
        apply_frame(w, None, cx);
        return;
    }
    if cx.global::<Quake>().animation.is_some() {
        return;
    }
    let w = w.clone();
    let task = cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(FRAME).await;
            let more = cx.update(|cx| {
                let full = cx.global::<Quake>().frame.h;
                let tick = cx
                    .global_mut::<Quake>()
                    .state
                    .tick(now_ms(), duration, full);
                match tick {
                    Some((height, false)) => {
                        apply_frame(&w, Some(height), cx);
                        true
                    }
                    _ => {
                        apply_frame(&w, None, cx);
                        false
                    }
                }
            });
            if !more {
                break;
            }
        }
        cx.update(|cx| cx.global_mut::<Quake>().animation = None);
    });
    cx.global_mut::<Quake>().animation = Some(task);
}

/// Shows `height` px of the window, or (`None`) the settled state: fully shown, or hidden.
fn apply_frame(w: &Registered, height: Option<i32>, cx: &mut App) {
    let (visible, frame) = {
        let q = cx.global::<Quake>();
        (q.state.visible, q.frame)
    };
    let _ = w.handle.update(cx, |_, window, _| match height {
        Some(h) => platform::set_reveal(window, frame.w, Some(h)),
        None if visible == Visible::Hidden => {
            platform::hide(window);
            platform::set_reveal(window, frame.w, None);
        }
        None => platform::set_reveal(window, frame.w, None),
    });
}

/// Alt+F4 or the system menu's Close on the quake window: it hides (FR-037).
pub fn hide(window: &mut Window, cx: &mut App) {
    platform::hide(window);
    if cx.try_global::<Quake>().is_some() {
        cx.global_mut::<Quake>().state.hidden();
    }
}

/// The quake window was resized while shown: a new height from its bottom edge is remembered
/// (other changes are undone at the next summon).
pub fn bounds_changed(ws: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let settled = cx
        .try_global::<Quake>()
        .is_some_and(|q| q.state.visible == Visible::Shown && !q.state.animating());
    if !settled {
        return;
    }
    let (Some(frame), Some((_, work))) =
        (platform::window_rect(window), platform::monitor_at_cursor())
    else {
        return;
    };
    let height = height_of(frame.h, work.h);
    let shell = ws.shell_entity();
    shell.update(cx, |s, cx| {
        if (s.quake_height - height).abs() > 0.005 {
            s.quake_height = height;
            s.changed(cx);
        }
    });
}
