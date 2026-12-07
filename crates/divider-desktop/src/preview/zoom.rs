//! Image zoom and pan (spec 022 data-model.md "Zoom"). Percentages are of
//! the actual size: 100 % shows one image pixel per device pixel, so its
//! logical size is `pixels / scale_factor`. `pan` is the image's top-left
//! corner in view coordinates (logical pixels).

pub const MIN: f32 = 1.0;
pub const MAX: f32 = 3200.0;
pub const STEPS: &[f32] = &[
    1., 2., 3., 5., 8., 10., 15., 20., 25., 33., 50., 67., 75., 100., 125., 150., 200., 300., 400.,
    600., 800., 1200., 1600., 2400., 3200.,
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ZoomMode {
    Fit,
    Actual,
    Percent(f32),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoomState {
    pub mode: ZoomMode,
    pub pan: (f32, f32),
}

impl Default for ZoomState {
    fn default() -> Self {
        ZoomState {
            mode: ZoomMode::Fit,
            pan: (0.0, 0.0),
        }
    }
}

type Size = (f32, f32);

fn px(img: (u32, u32)) -> Size {
    (img.0.max(1) as f32, img.1.max(1) as f32)
}

/// The largest percentage showing the whole image, never above 100 %.
pub fn fit_percent(img: (u32, u32), view: Size, scale_factor: f32) -> f32 {
    let (w, h) = px(img);
    let contain = (view.0 * scale_factor / w).min(view.1 * scale_factor / h) * 100.0;
    contain.clamp(MIN.min(contain.max(0.01)), 100.0)
}

pub fn effective_percent(state: &ZoomState, img: (u32, u32), view: Size, sf: f32) -> f32 {
    match state.mode {
        ZoomMode::Fit => fit_percent(img, view, sf),
        ZoomMode::Actual => 100.0,
        ZoomMode::Percent(p) => p.clamp(MIN, MAX),
    }
}

/// The image's logical size at `percent`.
pub fn shown_size(img: (u32, u32), percent: f32, sf: f32) -> Size {
    let (w, h) = px(img);
    (w * percent / 100.0 / sf, h * percent / 100.0 / sf)
}

/// The next step up or down from `current`.
pub fn step(current: f32, up: bool) -> f32 {
    const EPS: f32 = 0.01;
    if up {
        STEPS
            .iter()
            .copied()
            .find(|s| *s > current + EPS)
            .unwrap_or(MAX)
    } else {
        STEPS
            .iter()
            .rev()
            .copied()
            .find(|s| *s < current - EPS)
            .unwrap_or(MIN)
    }
}

/// Centred on an axis the image is smaller than; else its edges stay in view.
fn clamp_axis(pos: f32, len: f32, view: f32) -> f32 {
    if len <= view {
        (view - len) / 2.0
    } else {
        pos.clamp(view - len, 0.0)
    }
}

/// The pan actually used at the state's zoom.
pub fn clamp_pan(state: &ZoomState, img: (u32, u32), view: Size, sf: f32) -> (f32, f32) {
    let (w, h) = shown_size(img, effective_percent(state, img, view, sf), sf);
    (
        clamp_axis(state.pan.0, w, view.0),
        clamp_axis(state.pan.1, h, view.1),
    )
}

/// Zooms to `percent` keeping the image point under `anchor` in place.
pub fn zoom_at(
    state: &ZoomState,
    percent: f32,
    anchor: (f32, f32),
    img: (u32, u32),
    view: Size,
    sf: f32,
) -> ZoomState {
    let old = effective_percent(state, img, view, sf);
    let new = percent.clamp(MIN, MAX);
    let pan = clamp_pan(state, img, view, sf);
    let k = new / old;
    let next = ZoomState {
        mode: ZoomMode::Percent(new),
        pan: (
            anchor.0 - (anchor.0 - pan.0) * k,
            anchor.1 - (anchor.1 - pan.1) * k,
        ),
    };
    ZoomState {
        pan: clamp_pan(&next, img, view, sf),
        ..next
    }
}

/// Moves the image by `delta` (logical px), within its edges.
pub fn pan_by(
    state: &ZoomState,
    delta: (f32, f32),
    img: (u32, u32),
    view: Size,
    sf: f32,
) -> ZoomState {
    let pan = clamp_pan(state, img, view, sf);
    let next = ZoomState {
        pan: (pan.0 + delta.0, pan.1 + delta.1),
        ..*state
    };
    ZoomState {
        pan: clamp_pan(&next, img, view, sf),
        ..next
    }
}

/// "50 %" in the path bar.
pub fn label(percent: f32) -> String {
    if percent < 10.0 && percent.fract().abs() > 0.05 {
        format!("{percent:.1} %")
    } else {
        format!("{} %", percent.round() as i64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_never_enlarges_and_respects_scale() {
        assert_eq!(fit_percent((100, 50), (800.0, 600.0), 1.0), 100.0);
        assert_eq!(fit_percent((1600, 1200), (800.0, 600.0), 1.0), 50.0);
        // At 2× the view holds twice the device pixels.
        assert_eq!(fit_percent((1600, 1200), (800.0, 600.0), 2.0), 100.0);
        assert_eq!(fit_percent((3200, 1200), (800.0, 600.0), 1.5), 37.5);
    }

    #[test]
    fn actual_size_is_one_device_pixel_per_image_pixel() {
        let s = ZoomState {
            mode: ZoomMode::Actual,
            ..ZoomState::default()
        };
        let p = effective_percent(&s, (1000, 1000), (100.0, 100.0), 2.0);
        assert_eq!(p, 100.0);
        assert_eq!(shown_size((1000, 1000), p, 2.0), (500.0, 500.0));
        assert_eq!(shown_size((1000, 1000), p, 1.5).0.round(), 667.0);
    }

    #[test]
    fn steps_walk_the_table() {
        assert_eq!(step(100.0, true), 125.0);
        assert_eq!(step(100.0, false), 75.0);
        assert_eq!(step(37.5, true), 50.0);
        assert_eq!(step(37.5, false), 33.0);
        assert_eq!(step(3200.0, true), 3200.0);
        assert_eq!(step(1.0, false), 1.0);
    }

    #[test]
    fn small_images_are_centred_and_large_ones_keep_edges() {
        let s = ZoomState {
            mode: ZoomMode::Actual,
            pan: (500.0, -9000.0),
        };
        assert_eq!(
            clamp_pan(&s, (100, 100), (300.0, 300.0), 1.0),
            (100.0, 100.0)
        );
        assert_eq!(
            clamp_pan(&s, (1000, 1000), (300.0, 300.0), 1.0),
            (0.0, -700.0)
        );
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        for sf in [1.0, 1.5, 2.0] {
            let img = (4000, 3000);
            let view = (800.0, 600.0);
            let s = ZoomState::default();
            let old = effective_percent(&s, img, view, sf);
            let pan = clamp_pan(&s, img, view, sf);
            let anchor = (300.0, 200.0);
            let point = (
                (anchor.0 - pan.0) / shown_size(img, old, sf).0,
                (anchor.1 - pan.1) / shown_size(img, old, sf).1,
            );
            let z = zoom_at(&s, 400.0, anchor, img, view, sf);
            let (w, h) = shown_size(img, 400.0, sf);
            let after = (z.pan.0 + point.0 * w, z.pan.1 + point.1 * h);
            assert!((after.0 - anchor.0).abs() < 0.01, "{sf}: {after:?}");
            assert!((after.1 - anchor.1).abs() < 0.01, "{sf}: {after:?}");
        }
    }

    #[test]
    fn pan_stays_within_edges() {
        let s = ZoomState {
            mode: ZoomMode::Percent(200.0),
            pan: (0.0, 0.0),
        };
        let moved = pan_by(&s, (-50.0, 10.0), (500, 500), (400.0, 400.0), 1.0);
        assert_eq!(moved.pan, (-50.0, 0.0));
        let far = pan_by(&moved, (-10_000.0, 0.0), (500, 500), (400.0, 400.0), 1.0);
        assert_eq!(far.pan.0, -600.0);
        assert_eq!(label(37.5), "38 %");
        assert_eq!(label(2.5), "2.5 %");
    }
}
