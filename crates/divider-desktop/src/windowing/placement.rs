//! Where a window opens (research R6, data-model.md Placement): the saved monitor (uuid, then
//! the same bounds, then the primary), the saved size shrunk to the work area and never below
//! 400 × 300, the rectangle shifted inside the work area. Also the capture rules, the new-window
//! cascade and the torn-off window's bounds.

use serde::{Deserialize, Serialize};

use super::{Monitor, Point, Rect, Size, primary_index};

/// The smallest window (logical pixels), or the work area when that is smaller.
pub const MIN_SIZE: Size = Size { w: 400., h: 300. };
/// A first window: this size or 90 % of the work area, whichever is smaller.
pub const FIRST_RUN: Size = Size { w: 1440., h: 900. };
/// A new window's offset from the active one (GPUI's own cascade step).
pub const CASCADE: f32 = 25.;
/// Bounds of the same monitor may differ by rounding.
const BOUNDS_TOLERANCE: f32 = 1.;

/// A window's remembered place, relative to its monitor (research R2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    #[serde(default)]
    pub monitor_uuid: Option<String>,
    pub monitor_bounds: Rect,
    /// Restore-rectangle origin minus the monitor origin.
    pub offset: Point,
    /// Restore-rectangle size.
    pub size: Size,
    /// Also true when the window was minimized after being maximized.
    #[serde(default)]
    pub maximized: bool,
}

/// What `resolve` answers: open on `monitor` (index) with `bounds` (logical, inside its work area).
#[derive(Clone, Debug, PartialEq)]
pub struct Opening {
    pub monitor: usize,
    pub bounds: Rect,
    pub maximized: bool,
}

/// The window state GPUI reports (a GPUI-free mirror of `WindowBounds`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Snapshot {
    Windowed(Rect),
    Maximized(Rect),
    /// Restore bounds while in full screen.
    Fullscreen(Rect),
    Minimized,
}

/// The minimum size on a work area: 400 × 300, or the work area when smaller.
fn min_size(work: &Rect) -> Size {
    Size {
        w: MIN_SIZE.w.min(work.w),
        h: MIN_SIZE.h.min(work.h),
    }
}

/// `size` shrunk to `work` and grown to the minimum; a non-finite side takes the first-run size.
fn clamp_size(size: Size, work: &Rect) -> Size {
    let min = min_size(work);
    let side = |v: f32, fallback: f32, lo: f32, hi: f32| {
        let v = if v.is_finite() { v } else { fallback };
        v.max(lo).min(hi)
    };
    Size {
        w: side(size.w, FIRST_RUN.w, min.w, work.w),
        h: side(size.h, FIRST_RUN.h, min.h, work.h),
    }
}

/// `rect` with its size clamped to `work` and its origin shifted so it lies inside.
#[must_use]
pub fn fit(rect: Rect, work: &Rect) -> Rect {
    let size = clamp_size(rect.size(), work);
    let along = |v: f32, lo: f32, len: f32, total: f32| {
        let v = if v.is_finite() { v } else { lo };
        v.min(lo + total - len).max(lo)
    };
    Rect {
        x: along(rect.x, work.x, size.w, work.w),
        y: along(rect.y, work.y, size.h, work.h),
        w: size.w,
        h: size.h,
    }
}

/// `size` centred in `work` (then fitted).
fn centred(size: Size, work: &Rect) -> Rect {
    let size = clamp_size(size, work);
    fit(
        Rect {
            x: work.x + (work.w - size.w) / 2.,
            y: work.y + (work.h - size.h) / 2.,
            w: size.w,
            h: size.h,
        },
        work,
    )
}

/// The first-run size on `work`: 1440 × 900 or 90 % of the work area.
fn first_run(work: &Rect) -> Size {
    Size {
        w: FIRST_RUN.w.min(0.9 * work.w),
        h: FIRST_RUN.h.min(0.9 * work.h),
    }
}

/// The monitor a saved placement belongs to and whether it matched (uuid, then bounds).
fn find_monitor(saved: &Placement, monitors: &[Monitor]) -> Option<usize> {
    if let Some(uuid) = &saved.monitor_uuid
        && let Some(i) = monitors
            .iter()
            .position(|m| m.uuid.as_deref() == Some(uuid))
    {
        return Some(i);
    }
    monitors
        .iter()
        .position(|m| m.bounds.approx_eq(&saved.monitor_bounds, BOUNDS_TOLERANCE))
}

/// Where a window opens (data-model.md Placement "Resolution" 1–5); `None` without monitors.
#[must_use]
pub fn resolve(saved: Option<&Placement>, monitors: &[Monitor]) -> Option<Opening> {
    if monitors.is_empty() {
        return None;
    }
    let primary = primary_index(monitors);
    let Some(saved) = saved else {
        let work = &monitors[primary].work_area;
        return Some(Opening {
            monitor: primary,
            bounds: centred(first_run(work), work),
            maximized: false,
        });
    };
    let (monitor, matched) = match find_monitor(saved, monitors) {
        Some(i) => (i, true),
        None => (primary, false),
    };
    let m = &monitors[monitor];
    let work = &m.work_area;
    let size = clamp_size(saved.size, work);
    let bounds = if matched && saved.offset.x.is_finite() && saved.offset.y.is_finite() {
        fit(
            Rect {
                x: m.bounds.x + saved.offset.x,
                y: m.bounds.y + saved.offset.y,
                w: size.w,
                h: size.h,
            },
            work,
        )
    } else {
        centred(size, work)
    };
    Some(Opening {
        monitor,
        bounds,
        maximized: saved.maximized,
    })
}

/// A new placement from what GPUI reports (data-model.md Placement "Capture"); `None` keeps
/// `previous` (a minimized window, or bounds that make no sense).
#[must_use]
pub fn capture(
    snapshot: Snapshot,
    monitor: &Monitor,
    previous: Option<&Placement>,
) -> Option<Placement> {
    let (bounds, maximized) = match snapshot {
        Snapshot::Windowed(b) => (b, false),
        Snapshot::Maximized(b) => (b, true),
        // Full screen is not restored: the window reopens as it was before (spec FR-007).
        Snapshot::Fullscreen(b) => (b, previous.is_some_and(|p| p.maximized)),
        Snapshot::Minimized => return None,
    };
    if !bounds.is_valid() {
        return None;
    }
    Some(Placement {
        monitor_uuid: monitor.uuid.clone(),
        monitor_bounds: monitor.bounds,
        offset: Point {
            x: bounds.x - monitor.bounds.x,
            y: bounds.y - monitor.bounds.y,
        },
        size: Size {
            w: bounds.w.max(1.),
            h: bounds.h.max(1.),
        },
        maximized,
    })
}

/// A new window's bounds (research R6 step 6): the active window's + 25 px, wrapped to the work
/// area's top-left when it would leave it, then fitted.
#[must_use]
pub fn cascade(active: Rect, work: &Rect) -> Rect {
    let size = clamp_size(active.size(), work);
    let mut x = active.x + CASCADE;
    let mut y = active.y + CASCADE;
    if !x.is_finite() || !y.is_finite() || x + size.w > work.right() || y + size.h > work.bottom() {
        x = work.x;
        y = work.y;
    }
    fit(
        Rect {
            x,
            y,
            w: size.w,
            h: size.h,
        },
        work,
    )
}

/// A torn-off window (research R6 step 7): top-left at the cursor, the source window's size,
/// fitted into the cursor's work area.
#[must_use]
pub fn torn_off(cursor: Point, size: Size, work: &Rect) -> Rect {
    fit(
        Rect {
            x: cursor.x,
            y: cursor.y,
            w: size.w,
            h: size.h,
        },
        work,
    )
}
