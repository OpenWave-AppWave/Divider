//! Drawn status marks (research R7): state by shape first, colour second.
//!
//! Diamond (needs you, red-light), tracking arc (working, colourless), check on a disc (done),
//! × (error), hollow ring (idle), dashed ring (exited). 13 px box, drawn with quads and paths so
//! no glyph or icon font is involved.

use std::f32::consts::{FRAC_PI_2, TAU};

use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::{
    AnyElement, BorderStyle, Bounds, Hsla, IntoElement, ParentElement as _, PathBuilder, Pixels,
    Point, Styled as _, Window, canvas, div, point, px, quad, transparent_black,
};

use crate::roster::{HostMark, Mark};
use crate::ui::theme::Look;

/// A host's mark (spec 011 research R17): the tracking arc while connecting, the faint dashed
/// ring offline, a hollow ring with the key icon when sign-in is needed, × on an error.
pub fn host_mark(mark: HostMark, look: &Look, sweep: f32) -> AnyElement {
    match mark {
        HostMark::Arc => status_mark(Mark::Arc, look, sweep).into_any_element(),
        HostMark::DashedRing => status_mark(Mark::DashedRing, look, 0.).into_any_element(),
        HostMark::Cross => status_mark(Mark::Cross, look, 0.).into_any_element(),
        HostMark::SignIn => gpui_kit::base::h_flex()
            .flex_none()
            .gap(px(3.))
            .items_center()
            .child(status_mark(Mark::Ring, look, 0.))
            .child(
                Icon::new(gpui_kit::assets::IconName::Key)
                    .xsmall()
                    .text_color(look.text),
            )
            .into_any_element(),
    }
}

/// Edge length of a mark's box, px.
pub const MARK_SIZE: f32 = 13.0;
/// One sweep of the tracking arc, ms.
pub const SWEEP_MS: u64 = 2_400;

/// Colours a mark needs, copied out of the look so the paint closure owns them.
#[derive(Clone, Copy)]
struct Ink {
    text: Hsla,
    muted: Hsla,
    faint: Hsla,
    red_light: Hsla,
    done: Hsla,
    error: Hsla,
}

/// The mark for `mark`; `sweep` (0..1) turns the tracking arc.
pub fn status_mark(mark: Mark, look: &Look, sweep: f32) -> impl IntoElement {
    let ink = Ink {
        text: look.text,
        muted: look.muted,
        faint: look.faint,
        red_light: look.red_light,
        done: look.done,
        error: look.error,
    };
    div().size(px(MARK_SIZE)).flex_none().child(
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| paint(mark, ink, sweep, bounds, window),
        )
        .size_full(),
    )
}

/// The sweep phase (0..1) at `now_ms`, or a fixed phase when motion is reduced.
#[must_use]
pub fn sweep_at(now_ms: u64, reduced_motion: bool) -> f32 {
    if reduced_motion {
        return 0.0;
    }
    // Below 2400, exact in f32.
    #[allow(clippy::cast_precision_loss)]
    let phase = (now_ms % SWEEP_MS) as f32 / SWEEP_MS as f32;
    phase
}

fn circle_bounds(center: Point<Pixels>, radius: f32) -> Bounds<Pixels> {
    Bounds::new(
        point(center.x - px(radius), center.y - px(radius)),
        gpui_kit::size(px(radius * 2.), px(radius * 2.)),
    )
}

fn ring(window: &mut Window, center: Point<Pixels>, radius: f32, width: f32, color: Hsla) {
    window.paint_quad(quad(
        circle_bounds(center, radius),
        px(radius),
        transparent_black(),
        px(width),
        color,
        BorderStyle::Solid,
    ));
}

fn stroke(window: &mut Window, width: f32, color: Hsla, build: impl FnOnce(&mut PathBuilder)) {
    let mut path = PathBuilder::stroke(px(width));
    build(&mut path);
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn at(center: Point<Pixels>, dx: f32, dy: f32) -> Point<Pixels> {
    point(center.x + px(dx), center.y + px(dy))
}

fn paint(mark: Mark, ink: Ink, sweep: f32, bounds: Bounds<Pixels>, window: &mut Window) {
    let c = bounds.center();
    match mark {
        Mark::Diamond => {
            let mut path = PathBuilder::fill();
            path.add_polygon(
                &[
                    at(c, 0., -6.5),
                    at(c, 6.5, 0.),
                    at(c, 0., 6.5),
                    at(c, -6.5, 0.),
                ],
                true,
            );
            if let Ok(path) = path.build() {
                window.paint_path(path, ink.red_light);
            }
        }
        Mark::Arc => {
            ring(window, c, 5.5, 1.4, ink.muted.opacity(0.3));
            // A quarter arc starting at `sweep` of a turn, clockwise from 12 o'clock.
            let start = sweep * TAU - FRAC_PI_2;
            let end = start + FRAC_PI_2;
            let on = |angle: f32| at(c, 5.5 * angle.cos(), 5.5 * angle.sin());
            stroke(window, 1.6, ink.text, |path| {
                path.move_to(on(start));
                path.arc_to(point(px(5.5), px(5.5)), px(0.), false, true, on(end));
            });
        }
        Mark::Check => {
            window.paint_quad(quad(
                circle_bounds(c, 7.0),
                px(7.0),
                ink.done.opacity(0.16),
                px(0.),
                transparent_black(),
                BorderStyle::Solid,
            ));
            stroke(window, 1.7, ink.done, |path| {
                path.move_to(at(c, -3.2, 0.2));
                path.line_to(at(c, -1.0, 2.5));
                path.line_to(at(c, 3.2, -2.1));
            });
        }
        Mark::Cross => {
            stroke(window, 1.8, ink.error, |path| {
                path.move_to(at(c, -4., -4.));
                path.line_to(at(c, 4., 4.));
                path.move_to(at(c, 4., -4.));
                path.line_to(at(c, -4., 4.));
            });
        }
        Mark::Ring => ring(window, c, 4.5, 1.3, ink.muted.opacity(0.62)),
        Mark::DashedRing => {
            let mut path = PathBuilder::stroke(px(1.3)).dash_array(&[px(2.), px(2.)]);
            path.move_to(at(c, 0., -4.5));
            path.arc_to(point(px(4.5), px(4.5)), px(0.), false, true, at(c, 0., 4.5));
            path.arc_to(
                point(px(4.5), px(4.5)),
                px(0.),
                false,
                true,
                at(c, 0., -4.5),
            );
            if let Ok(path) = path.build() {
                window.paint_path(path, ink.faint);
            }
        }
    }
}

/// The key glyph of a session holding keys (spec 010 contracts/ui.md): a ring with a toothed
/// shaft, drawn like the status marks.
pub fn key_mark(color: Hsla) -> impl IntoElement {
    div().size(px(MARK_SIZE)).flex_none().child(
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let c = bounds.center();
                ring(window, at(c, -3.0, 0.), 2.6, 1.3, color);
                stroke(window, 1.3, color, |path| {
                    path.move_to(at(c, -0.4, 0.));
                    path.line_to(at(c, 6.0, 0.));
                    path.move_to(at(c, 3.4, 0.));
                    path.line_to(at(c, 3.4, 2.6));
                    path.move_to(at(c, 5.4, 0.));
                    path.line_to(at(c, 5.4, 2.0));
                });
            },
        )
        .size_full(),
    )
}

/// The open-eye glyph of env mode, always shown with "agent can read this" (never colour
/// alone): an almond with a pupil, drawn.
pub fn eye_mark(color: Hsla) -> impl IntoElement {
    div().size(px(MARK_SIZE)).flex_none().child(
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let c = bounds.center();
                stroke(window, 1.3, color, |path| {
                    path.move_to(at(c, -6.0, 0.));
                    path.arc_to(point(px(8.), px(8.)), px(0.), false, true, at(c, 6.0, 0.));
                    path.arc_to(point(px(8.), px(8.)), px(0.), false, true, at(c, -6.0, 0.));
                });
                window.paint_quad(quad(
                    circle_bounds(c, 1.9),
                    px(1.9),
                    color,
                    px(0.),
                    transparent_black(),
                    BorderStyle::Solid,
                ));
            },
        )
        .size_full(),
    )
}

/// A problem's severity (spec 016 "Problems view"): × in the error colour, a hollow triangle in
/// the text colour, a hollow square in muted; drawn, never glyphs.
pub fn severity_mark(severity: crate::editor::problems::Severity, look: &Look) -> impl IntoElement {
    use crate::editor::problems::Severity;
    let (error, text, muted) = (look.error, look.text, look.muted);
    div().size(px(MARK_SIZE)).flex_none().child(
        canvas(
            |_, _, _| (),
            move |bounds, (), window, _| {
                let c = bounds.center();
                match severity {
                    Severity::Error => stroke(window, 1.8, error, |path| {
                        path.move_to(at(c, -4., -4.));
                        path.line_to(at(c, 4., 4.));
                        path.move_to(at(c, 4., -4.));
                        path.line_to(at(c, -4., 4.));
                    }),
                    Severity::Warning => stroke(window, 1.3, text, |path| {
                        path.move_to(at(c, 0., -5.));
                        path.line_to(at(c, 5., 4.));
                        path.line_to(at(c, -5., 4.));
                        path.close();
                    }),
                    Severity::Info | Severity::Hint => window.paint_quad(quad(
                        Bounds::new(at(c, -4., -4.), gpui_kit::size(px(8.), px(8.))),
                        px(1.),
                        transparent_black(),
                        px(1.3),
                        muted,
                        BorderStyle::Solid,
                    )),
                }
            },
        )
        .size_full(),
    )
}
