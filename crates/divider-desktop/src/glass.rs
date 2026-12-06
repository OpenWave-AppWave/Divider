//! Glass levels and the worst-case contrast model (research R3, R4).
//!
//! One blurred window (Acrylic) with tinted layers over it. Each surface has a tint opacity
//! ("level"); the transparency slider sets the terminal level and the chrome levels follow
//! proportionally; overlays stay thick. A surface's worst case is its tint over the system
//! material over a pure white and a pure black wallpaper; the solid fallback is opaque. Every text
//! colour the build uses is tested against every surface it sits on.

use crate::palette::{Mode, Tokens, contrast, lerp_oklab, over};
use crate::terminal::frame::Rgb;

/// Slider range and default for the terminal level.
pub const TERMINAL_MIN: f32 = 0.70;
pub const TERMINAL_MAX: f32 = 1.00;
pub const TERMINAL_DEFAULT: f32 = 0.85;

/// Levels at the default terminal opacity; chrome levels scale with `terminal / default`.
const TITLE: f32 = 0.18;
const SIDEBAR: f32 = 0.30;
const CHIP: f32 = 0.55;
const RAISED: f32 = 0.92;
/// Overlays never thin out with the slider (research-ui: thicker than chrome, ≥ 95 %).
const OVERLAY: f32 = 0.97;

/// WCAG AA for body text, and for status marks / non-text graphics (1.4.11).
pub const TEXT_MIN: f64 = 4.5;
pub const GRAPHIC_MIN: f64 = 3.0;

/// A tinted layer of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// Title bar (tab strip), status line.
    Title,
    /// Sidebar card.
    Sidebar,
    /// Terminal / content card.
    Content,
    /// Cards inside a pane, the active tab chip.
    Raised,
    /// Palette, menus, dialogs, popovers.
    Overlay,
}

impl Surface {
    pub const ALL: [Surface; 5] = [
        Surface::Title,
        Surface::Sidebar,
        Surface::Content,
        Surface::Raised,
        Surface::Overlay,
    ];

    /// The tint this surface lays over the glass.
    #[must_use]
    pub fn tint(self, tokens: &Tokens) -> Rgb {
        match self {
            Surface::Title | Surface::Sidebar => tokens.ink,
            Surface::Content => tokens.content,
            Surface::Raised | Surface::Overlay => tokens.raised,
        }
    }
}

/// The glass state: the slider value and whether the window is solid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glass {
    terminal: f32,
    solid: bool,
}

impl Default for Glass {
    fn default() -> Self {
        Self::new(TERMINAL_DEFAULT, false)
    }
}

impl Glass {
    /// `terminal` is clamped to the slider range; `solid` is the opaque fallback.
    #[must_use]
    pub fn new(terminal: f32, solid: bool) -> Self {
        let terminal = if terminal.is_finite() {
            terminal.clamp(TERMINAL_MIN, TERMINAL_MAX)
        } else {
            TERMINAL_DEFAULT
        };
        Self { terminal, solid }
    }

    #[must_use]
    pub fn solid(self) -> bool {
        self.solid
    }

    /// The slider value (terminal level), even when solid.
    #[must_use]
    pub fn terminal(self) -> f32 {
        self.terminal
    }

    #[must_use]
    pub fn with_solid(self, solid: bool) -> Self {
        Self { solid, ..self }
    }

    #[must_use]
    pub fn with_terminal(self, terminal: f32) -> Self {
        Self::new(terminal, self.solid)
    }

    fn scaled(self, level: f32) -> f32 {
        if self.solid {
            1.0
        } else {
            (level * self.terminal / TERMINAL_DEFAULT).min(1.0)
        }
    }

    /// Tint opacity of `surface`.
    #[must_use]
    pub fn level(self, surface: Surface) -> f32 {
        if self.solid {
            return 1.0;
        }
        match surface {
            Surface::Title => self.scaled(TITLE),
            Surface::Sidebar => self.scaled(SIDEBAR),
            Surface::Content => self.terminal,
            Surface::Raised => self.scaled(RAISED),
            Surface::Overlay => OVERLAY,
        }
    }

    /// Tint opacity of the active tab chip (drawn over the title bar).
    #[must_use]
    pub fn chip(self) -> f32 {
        self.scaled(CHIP)
    }
}

/// The system material behind our layers, modelled from Fluent's Acrylic defaults
/// (research R3; to be confirmed on the owner's captures): colour and luminosity opacity.
#[must_use]
pub fn material(mode: Mode) -> (Rgb, f32) {
    match mode {
        Mode::Dark => (Rgb(0x2c, 0x2c, 0x2c), 0.96),
        Mode::Light => (Rgb(0xfc, 0xfc, 0xfc), 0.85),
    }
}

/// Opacity of the faint track under a usage meter (spec 014 Limits block); the fill is text.
pub const METER_TRACK_ALPHA: f32 = 0.4;

/// History search matches (spec 019): text at this opacity behind the matched characters (the
/// terminal selection mix), drawn SemiBold in text colour on the overlay and content surfaces.
pub const MATCH_ALPHA: f32 = 0.22;

/// What a text pixel on `surface` sits on in the two worst cases (white and black wallpaper).
#[must_use]
pub fn worst_backdrops(mode: Mode, glass: Glass, surface: Surface) -> [Rgb; 2] {
    let tokens = mode.tokens();
    let tint = surface.tint(&tokens);
    if glass.solid() {
        return [tint, tint];
    }
    let (material, luminosity) = material(mode);
    let level = glass.level(surface);
    [Rgb(0xff, 0xff, 0xff), Rgb(0, 0, 0)].map(|wallpaper| {
        let behind = over(material, luminosity, wallpaper);
        over(tint, level, behind)
    })
}

/// The lowest contrast of `fg` on `surface` over both worst cases.
#[must_use]
pub fn worst_contrast(mode: Mode, glass: Glass, surface: Surface, fg: Rgb) -> f64 {
    worst_backdrops(mode, glass, surface)
        .into_iter()
        .map(|bg| contrast(fg, bg))
        .fold(f64::INFINITY, f64::min)
}

/// Colours drawn as text, and where (data-model "Tokens" use column).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ink {
    Text,
    Muted,
    /// Needs-you header, status-line count, "Waiting for you".
    RedLight,
}

/// Every (text colour, surface) pair the build draws; all must reach [`TEXT_MIN`].
pub const TEXT_USAGE: &[(Ink, &[Surface])] = &[
    (Ink::Text, &Surface::ALL),
    (Ink::Muted, &Surface::ALL),
    (
        Ink::RedLight,
        &[
            Surface::Title,
            Surface::Sidebar,
            Surface::Content,
            Surface::Overlay,
        ],
    ),
];

impl Ink {
    #[must_use]
    pub fn color(self, tokens: &Tokens) -> Rgb {
        match self {
            Ink::Text => tokens.text,
            Ink::Muted => tokens.muted,
            Ink::RedLight => tokens.red_light,
        }
    }
}

/// The dimmest name colour recency may reach (research R8): the furthest point on the line from
/// text toward the sidebar tint that keeps [`TEXT_MIN`] on the sidebar at the thinnest glass.
#[must_use]
pub fn recency_floor(mode: Mode) -> Rgb {
    let tokens = mode.tokens();
    let thinnest = Glass::new(TERMINAL_MIN, false);
    let toward = Surface::Sidebar.tint(&tokens);
    let passes = |t: f64| {
        worst_contrast(
            mode,
            thinnest,
            Surface::Sidebar,
            lerp_oklab(tokens.text, toward, t),
        ) >= TEXT_MIN + 0.1
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..16 {
        let mid = (lo + hi) / 2.0;
        if passes(mid) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lerp_oklab(tokens.text, toward, lo)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cases() -> Vec<(&'static str, Glass)> {
        vec![
            ("70%", Glass::new(0.70, false)),
            ("85%", Glass::default()),
            ("100%", Glass::new(1.0, false)),
            ("solid", Glass::default().with_solid(true)),
        ]
    }

    #[test]
    fn every_text_colour_passes_on_every_surface_it_is_drawn_on() {
        for mode in [Mode::Dark, Mode::Light] {
            let tokens = mode.tokens();
            for (name, glass) in cases() {
                for (ink, surfaces) in TEXT_USAGE {
                    for surface in *surfaces {
                        let ratio = worst_contrast(mode, glass, *surface, ink.color(&tokens));
                        assert!(
                            ratio >= TEXT_MIN,
                            "{mode:?} {name} {ink:?} on {surface:?}: {ratio:.2}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn marks_and_hairline_graphics_pass_three_to_one() {
        for mode in [Mode::Dark, Mode::Light] {
            let t = mode.tokens();
            for (name, glass) in cases() {
                for surface in [Surface::Title, Surface::Sidebar, Surface::Overlay] {
                    for (mark, color) in [
                        ("red-light", t.red_light),
                        ("done", t.done),
                        ("error", t.error),
                        ("faint", t.faint),
                        ("text", t.text),
                    ] {
                        let ratio = worst_contrast(mode, glass, surface, color);
                        assert!(
                            ratio >= GRAPHIC_MIN,
                            "{mode:?} {name} {mark} on {surface:?}: {ratio:.2}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn usage_meter_fill_stands_out_from_its_track() {
        for mode in [Mode::Dark, Mode::Light] {
            let t = mode.tokens();
            for (name, glass) in cases() {
                for bg in worst_backdrops(mode, glass, Surface::Sidebar) {
                    let track = crate::palette::over(t.faint, METER_TRACK_ALPHA, bg);
                    let ratio = crate::palette::contrast(t.text, track);
                    assert!(
                        ratio >= GRAPHIC_MIN,
                        "{mode:?} {name} meter fill: {ratio:.2}"
                    );
                }
            }
        }
    }

    #[test]
    fn ansi_text_colours_pass_on_the_terminal_layer() {
        for mode in [Mode::Dark, Mode::Light] {
            let ansi = crate::palette::ansi16(mode);
            let fg = mode.tokens().terminal_fg;
            for (name, glass) in cases() {
                let ratio = worst_contrast(mode, glass, Surface::Content, fg);
                assert!(ratio >= 7.0, "{mode:?} {name} terminal fg {ratio:.2}");
                // Black (0) is a background colour on night, white (7)... both are text on dawn.
                let first = if mode == Mode::Dark { 1 } else { 0 };
                for (i, color) in ansi.iter().enumerate().skip(first) {
                    let ratio = worst_contrast(mode, glass, Surface::Content, *color);
                    assert!(ratio >= TEXT_MIN, "{mode:?} {name} ansi {i}: {ratio:.2}");
                }
            }
        }
    }

    #[test]
    fn the_slider_scales_chrome_and_never_thins_overlays() {
        let thin = Glass::new(0.70, false);
        let default = Glass::default();
        let thick = Glass::new(1.0, false);
        assert!((default.level(Surface::Sidebar) - 0.30).abs() < 1e-6);
        assert!((default.level(Surface::Title) - 0.18).abs() < 1e-6);
        assert!((default.level(Surface::Content) - 0.85).abs() < 1e-6);
        for surface in [Surface::Title, Surface::Sidebar, Surface::Raised] {
            assert!(thin.level(surface) < default.level(surface));
            assert!(default.level(surface) < thick.level(surface));
        }
        for glass in [thin, default, thick] {
            assert!(glass.level(Surface::Overlay) >= 0.95);
            for surface in [Surface::Title, Surface::Sidebar] {
                assert!(glass.level(Surface::Overlay) > glass.level(surface));
            }
        }
        // Clamped to the slider range, NaN falls back to the default.
        assert_eq!(Glass::new(0.2, false).terminal(), TERMINAL_MIN);
        assert_eq!(Glass::new(3.0, false).terminal(), TERMINAL_MAX);
        assert_eq!(Glass::new(f32::NAN, false).terminal(), TERMINAL_DEFAULT);
    }

    #[test]
    fn solid_is_opaque_everywhere() {
        let solid = Glass::new(0.7, true);
        for surface in Surface::ALL {
            assert_eq!(solid.level(surface), 1.0);
        }
        assert_eq!(solid.chip(), 1.0);
        let tokens = Mode::Dark.tokens();
        assert_eq!(
            worst_backdrops(Mode::Dark, solid, Surface::Content),
            [tokens.content; 2]
        );
    }

    #[test]
    fn the_recency_floor_is_dimmer_than_text_and_still_readable() {
        for mode in [Mode::Dark, Mode::Light] {
            let tokens = mode.tokens();
            let floor = recency_floor(mode);
            let thinnest = Glass::new(TERMINAL_MIN, false);
            let ratio = worst_contrast(mode, thinnest, Surface::Sidebar, floor);
            assert!(ratio >= TEXT_MIN, "{mode:?} floor {ratio:.2}");
            let text = worst_contrast(mode, thinnest, Surface::Sidebar, tokens.text);
            assert!(text - ratio > 3.0, "{mode:?} floor too close to text");
        }
    }

    /// Spec 016: diagnostic underlines and the Problems × use the error colour as a 1 px mark
    /// on the editor's content surface (non-text contrast ≥ 3:1).
    #[test]
    fn the_error_mark_reads_on_the_content_surface() {
        for mode in [Mode::Dark, Mode::Light] {
            for glass in [Glass::new(TERMINAL_MIN, false), Glass::new(0.7, true)] {
                let ratio = worst_contrast(mode, glass, Surface::Content, mode.tokens().error);
                assert!(ratio >= 3.0, "{mode:?} error mark {ratio:.2}");
            }
        }
    }

    /// Spec 017: diff change backgrounds as gpui-kit's `Diff` composes them, of `success` =
    /// ANSI green or `danger` = error: the whole row at 12 % (line numbers, muted) and an inline
    /// change at 30 % over it behind code text. Both keep text readable on the content surface;
    /// the green stays clear of the status colours.
    #[test]
    fn diff_change_tints_keep_text_readable() {
        use crate::palette::{ansi16, contrast, delta_e, over};
        for mode in [Mode::Dark, Mode::Light] {
            let t = mode.tokens();
            let green = ansi16(mode)[2];
            for (name, glass) in cases() {
                for bg in worst_backdrops(mode, glass, Surface::Content) {
                    for (tint_name, tint) in [("green", green), ("error", t.error)] {
                        let row = over(tint, 0.12, bg);
                        let inline = over(tint, 0.30, row);
                        for (ink, fg, under) in [("text", t.text, inline), ("muted", t.muted, row)]
                        {
                            let r = contrast(fg, under);
                            assert!(
                                r >= TEXT_MIN,
                                "{mode:?} {name} {ink} on {tint_name}: {r:.2}"
                            );
                        }
                    }
                }
            }
            assert!(delta_e(green, t.done) >= 0.06, "{mode:?} green vs done");
            assert!(
                delta_e(green, t.red_light) >= 0.06,
                "{mode:?} green vs red-light"
            );
        }
    }

    /// Spec 019: a history match (text SemiBold over text at [`MATCH_ALPHA`]) stays readable on
    /// the overlay (results) and the content surface (viewer card, terminal), worst case.
    #[test]
    fn history_match_highlight_keeps_text_readable() {
        use crate::palette::{contrast, over};
        for mode in [Mode::Dark, Mode::Light] {
            let t = mode.tokens();
            for (name, glass) in cases()
                .into_iter()
                .chain([("thinnest", Glass::new(TERMINAL_MIN, false))])
            {
                for surface in [Surface::Overlay, Surface::Content] {
                    for bg in worst_backdrops(mode, glass, surface) {
                        let mark = over(t.text, MATCH_ALPHA, bg);
                        let r = contrast(t.text, mark);
                        assert!(
                            r >= TEXT_MIN,
                            "{mode:?} {name} match on {surface:?}: {r:.2}"
                        );
                    }
                }
            }
        }
    }

    /// Spec 020: the pane header's issue chip (muted on the content card), the task dialog's
    /// notes (text and muted on overlays) and its inline errors (error on overlays).
    #[test]
    fn task_chip_notes_and_errors_are_readable() {
        for mode in [Mode::Dark, Mode::Light] {
            let t = mode.tokens();
            for (name, glass) in cases() {
                for (role, surface, color) in [
                    ("chip", Surface::Content, t.muted),
                    ("external note", Surface::Overlay, t.text),
                    ("note", Surface::Overlay, t.muted),
                    ("error", Surface::Overlay, t.error),
                ] {
                    let ratio = worst_contrast(mode, glass, surface, color);
                    assert!(
                        ratio >= TEXT_MIN,
                        "{mode:?} {name} {role} on {surface:?}: {ratio:.2}"
                    );
                }
            }
        }
    }
}
