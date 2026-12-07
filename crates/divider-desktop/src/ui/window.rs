//! Opening one Divider window (spec 021 contracts/platform.md "GPUI-level contract"): the
//! monitors as the placement rules see them, `WindowOptions` with clamped bounds, hidden until
//! the root view exists, then shown in place; the look installed; the window registered in the
//! shell.

use std::rc::Rc;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

use crate::glass::Glass;
use crate::settings::Settings;
use crate::ui::platform;
use crate::ui::shell::{Registered, Shell, WindowKind};
use crate::ui::theme::{self, Look};
use crate::ui::workspace::{Kind, Workspace};
use crate::windowing::placement::{MIN_SIZE, Opening};
use crate::windowing::{Monitor, Rect};

/// A GPUI rectangle as the placement rules' rectangle.
#[must_use]
pub fn rect(b: Bounds<Pixels>) -> Rect {
    Rect::new(
        f32::from(b.origin.x),
        f32::from(b.origin.y),
        f32::from(b.size.width),
        f32::from(b.size.height),
    )
}

/// The placement rules' rectangle as GPUI bounds.
#[must_use]
pub fn bounds(r: Rect) -> Bounds<Pixels> {
    Bounds::new(point(px(r.x), px(r.y)), size(px(r.w), px(r.h)))
}

/// The connected monitors (data-model.md Monitor) with the GPUI displays in the same order.
#[must_use]
pub fn monitors(cx: &App) -> (Vec<Monitor>, Vec<Rc<dyn PlatformDisplay>>) {
    let displays = cx.displays();
    let primary = cx.primary_display().map(|d| d.id());
    let mut monitors: Vec<Monitor> = displays
        .iter()
        .map(|d| Monitor {
            uuid: d.uuid().ok().map(|u| u.to_string()),
            bounds: rect(d.bounds()),
            work_area: rect(d.visible_bounds()),
            primary: Some(d.id()) == primary,
        })
        .collect();
    if !monitors.iter().any(|m| m.primary)
        && let Some(first) = monitors.first_mut()
    {
        first.primary = true;
    }
    (monitors, displays)
}

/// The monitor a window is on, as the placement rules see it.
#[must_use]
pub fn monitor_of(window: &Window, cx: &App) -> Option<Monitor> {
    let display = window.display(cx)?;
    let primary = cx.primary_display().map(|d| d.id());
    Some(Monitor {
        uuid: display.uuid().ok().map(|u| u.to_string()),
        bounds: rect(display.bounds()),
        work_area: rect(display.visible_bounds()),
        primary: Some(display.id()) == primary,
    })
}

/// Where a new window goes: resolved bounds on one display.
pub struct Place {
    pub opening: Opening,
    pub display: Option<DisplayId>,
}

impl Place {
    /// `opening` on the display at its monitor index.
    #[must_use]
    pub fn on(opening: Opening, displays: &[Rc<dyn PlatformDisplay>]) -> Self {
        let display = displays.get(opening.monitor).map(|d| d.id());
        Self { opening, display }
    }
}

/// Opens a window of `kind` with record id `id` at `place` (GPUI's default when `None`); `init`
/// fills the new workspace. Normal windows are shown (already in place) once the root view
/// exists; the quake window stays hidden until it is summoned.
pub fn open(
    shell: &Entity<Shell>,
    kind: WindowKind,
    id: u64,
    place: Option<Place>,
    cx: &mut App,
    init: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static,
) -> Option<(AnyWindowHandle, Entity<Workspace>)> {
    let (app_kind, opaque) = {
        let s = shell.read(cx);
        (s.kind(), s.opaque)
    };
    let level = match app_kind {
        Kind::Live => Settings::load().terminal_level(),
        Kind::Demo | Kind::Bench => crate::glass::TERMINAL_DEFAULT,
    };
    let mut options = TitleBar::window_options();
    options.window_min_size = Some(size(px(MIN_SIZE.w), px(MIN_SIZE.h)));
    match place {
        Some(place) => {
            let b = bounds(place.opening.bounds);
            options.window_bounds = Some(if place.opening.maximized {
                WindowBounds::Maximized(b)
            } else {
                WindowBounds::Windowed(b)
            });
            options.display_id = place.display;
        }
        None => {
            options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1440.), px(900.)),
                cx,
            )));
        }
    }
    // Hidden until the root view exists, so a maximized window appears maximized (research R1).
    options.show = false;
    if kind == WindowKind::Quake {
        options.is_movable = false;
        options.is_minimizable = false;
        options.is_resizable = true;
        options.focus = false;
    }
    let shell_for_view = shell.clone();
    let result = gpui_kit::open_window(options, cx, move |window, cx| {
        let solid = opaque || !platform::glass_available();
        let look = Look::new(
            theme::mode_for(window.appearance()),
            Glass::new(level, solid),
            app_kind == Kind::Bench || platform::reduced_motion(),
        );
        window.set_background_appearance(look.window_background());
        theme::install(look, window, cx);
        cx.new(|cx| {
            let mut workspace = Workspace::new(
                app_kind,
                opaque,
                level,
                shell_for_view,
                kind,
                id,
                window,
                cx,
            );
            init(&mut workspace, window, cx);
            workspace
        })
    });
    let (handle, workspace) = match result {
        Ok(opened) => opened,
        Err(error) => {
            eprintln!("divider: cannot open a window: {error}");
            return None;
        }
    };
    let hwnd = handle
        .update(cx, |_, window, _| platform::hwnd(window))
        .ok()
        .flatten();
    shell.update(cx, |s, cx| {
        s.register(Registered {
            id,
            handle,
            workspace: workspace.downgrade(),
            kind,
            hwnd,
        });
        s.changed(cx);
    });
    if kind == WindowKind::Normal {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
    }
    Some((handle, workspace))
}
