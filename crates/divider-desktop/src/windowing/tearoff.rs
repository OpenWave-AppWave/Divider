//! Where a dragged card lands when the mouse is released (data-model.md TearOff).

use super::placement::torn_off;
use super::{Point, Rect, Size};

/// The release's outcome.
#[derive(Clone, Debug, PartialEq)]
pub enum Landing {
    /// Inside the source viewport: the dock's own docking handles it.
    InWindow,
    /// Into another Divider window (its registry id).
    Window(u64),
    /// A new window at these bounds (`None`: the platform cannot place windows, default bounds).
    NewWindow(Option<Rect>),
    /// Nothing happens (the window's only card, or released over the source's own frame).
    Nothing,
}

/// The release, as the source window sees it.
#[derive(Clone, Debug)]
pub struct Release {
    pub inside_source_viewport: bool,
    /// The Divider window under the cursor (the topmost window decides), if any.
    pub hit: Option<u64>,
    pub source: u64,
    /// What moves is not everything the source holds (FR-033).
    pub leaves_something: bool,
    /// Cursor in the coordinates of `cursor_work_area`.
    pub cursor: Point,
    pub source_size: Size,
    pub cursor_work_area: Option<Rect>,
}

#[must_use]
pub fn classify_drop(r: &Release) -> Landing {
    if r.inside_source_viewport {
        return Landing::InWindow;
    }
    match r.hit {
        Some(id) if id != r.source => Landing::Window(id),
        Some(_) => Landing::Nothing,
        None if r.leaves_something => Landing::NewWindow(
            r.cursor_work_area
                .map(|work| torn_off(r.cursor, r.source_size, &work)),
        ),
        None => Landing::Nothing,
    }
}
