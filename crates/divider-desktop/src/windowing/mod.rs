//! Window management without GPUI (spec 021): geometry and monitors, placement resolution and
//! clamping, the window-state file and its lock, the layout tree of cards, the tear-off drop
//! decision, the quake window's logic and its system-wide key thread. Built without the `gui`
//! feature so the Linux host tests it; the GPUI layer (`ui::window`, `ui::shell`, `ui::quake`)
//! only feeds it numbers and applies the answers.

pub mod hotkey;
pub mod layout;
pub mod placement;
pub mod quake;
pub mod state;
pub mod tearoff;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

/// A point in logical pixels of one monitor (or physical pixels where a caller says so).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

/// A size; each side ≥ 1 once normalised.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Size {
    pub w: f32,
    pub h: f32,
}

/// An axis-aligned rectangle (origin may be negative: monitors left of or above the primary).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    #[must_use]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    #[must_use]
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    #[must_use]
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    #[must_use]
    pub fn origin(&self) -> Point {
        Point {
            x: self.x,
            y: self.y,
        }
    }

    #[must_use]
    pub fn size(&self) -> Size {
        Size {
            w: self.w,
            h: self.h,
        }
    }

    /// `p` lies inside (left/top edges included, right/bottom excluded).
    #[must_use]
    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }

    /// `other` lies entirely inside (edges included), with `tol` slack for rounding.
    #[must_use]
    pub fn contains_rect(&self, other: &Rect, tol: f32) -> bool {
        other.x >= self.x - tol
            && other.y >= self.y - tol
            && other.right() <= self.right() + tol
            && other.bottom() <= self.bottom() + tol
    }

    /// Same rectangle within `tol` on every coordinate.
    #[must_use]
    pub fn approx_eq(&self, other: &Rect, tol: f32) -> bool {
        (self.x - other.x).abs() <= tol
            && (self.y - other.y).abs() <= tol
            && (self.w - other.w).abs() <= tol
            && (self.h - other.h).abs() <= tol
    }

    /// Every coordinate is finite and both sides are positive.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        [self.x, self.y, self.w, self.h]
            .iter()
            .all(|v| v.is_finite())
            && self.w > 0.
            && self.h > 0.
    }
}

/// What the placement rules need about one monitor (data-model.md Monitor).
#[derive(Clone, Debug, PartialEq)]
pub struct Monitor {
    /// The platform's persistable id, hyphenated; `None` when the platform fails.
    pub uuid: Option<String>,
    /// The whole monitor.
    pub bounds: Rect,
    /// The part not covered by the taskbar; equals `bounds` with an auto-hide taskbar.
    pub work_area: Rect,
    pub primary: bool,
}

/// The primary monitor's index: the first marked primary, else the first (one primary enforced).
#[must_use]
pub fn primary_index(monitors: &[Monitor]) -> usize {
    monitors.iter().position(|m| m.primary).unwrap_or(0)
}

/// The monitor whose bounds contain `p`, else the nearest one by its centre.
#[must_use]
pub fn monitor_at(monitors: &[Monitor], p: Point) -> Option<usize> {
    monitors
        .iter()
        .position(|m| m.bounds.contains(p))
        .or_else(|| {
            monitors
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    let cx = m.bounds.x + m.bounds.w / 2.;
                    let cy = m.bounds.y + m.bounds.h / 2.;
                    (i, (cx - p.x).powi(2) + (cy - p.y).powi(2))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
        })
}
