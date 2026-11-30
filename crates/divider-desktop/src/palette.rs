//! The Pryzmat palette (`DESIGN.md`) and the terminal colors derived from it (FR-011).
//!
//! Platform-independent: the GPUI theme (`ui::theme`) converts these to its own color type.
//!
//! Derivation of the 16 ANSI colors, for both modes:
//! - red, green, yellow, blue, magenta are the red, green, amber, blue and violet bands;
//!   cyan is the midpoint of the blue and green bands (Pryzmat has no cyan band);
//! - black and white are the neutrals: on dark, black is the glass tint lifted 6% toward
//!   the text and white sits between the muted and the primary text; on light, black is the
//!   primary text, white is the muted text moved 30% toward the text and bright white the
//!   muted text moved 5% toward the glass (light themes keep "white" readable, ≥ 4.5:1);
//! - the bright variants move each color 25% toward the primary text, so on dark they are
//!   lighter and on light they are deeper, and bright white is the primary text on dark;
//! - the background is the glass tint (the opaque fallback colour), the foreground is the
//!   primary text, the cursor is the primary text, and the selection is the violet band
//!   mixed 35% into the background (violet means focus/selection, `DESIGN.md`).

use crate::terminal::TerminalColors;
use crate::terminal::frame::Rgb;

/// Dark or light, following the OS.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Dark,
    Light,
}

/// The named Pryzmat colors of one mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colors {
    /// Glass tint over the blurred backdrop, and the opaque fallback.
    pub glass: Rgb,
    /// Primary text.
    pub text: Rgb,
    /// Secondary text, idle state.
    pub muted: Rgb,
    pub blue: Rgb,
    pub amber: Rgb,
    pub green: Rgb,
    pub red: Rgb,
    pub violet: Rgb,
}

/// "Pryzmat" (dark).
pub const DARK: Colors = Colors {
    glass: Rgb(0x0D, 0x13, 0x20),
    text: Rgb(0xE9, 0xEE, 0xF7),
    muted: Rgb(0x8F, 0x9B, 0xB3),
    blue: Rgb(0x5B, 0xC8, 0xFF),
    amber: Rgb(0xFF, 0xB5, 0x47),
    green: Rgb(0x6F, 0xE3, 0xA0),
    red: Rgb(0xFF, 0x6B, 0x8A),
    violet: Rgb(0xA7, 0x8B, 0xFA),
};

/// "Pryzmat jasny" (light).
pub const LIGHT: Colors = Colors {
    glass: Rgb(0xEE, 0xF2, 0xF8),
    text: Rgb(0x12, 0x18, 0x26),
    muted: Rgb(0x55, 0x60, 0x7A),
    blue: Rgb(0x0A, 0x6F, 0xA8),
    amber: Rgb(0x9A, 0x5A, 0x00),
    green: Rgb(0x18, 0x79, 0x4A),
    red: Rgb(0xC4, 0x2A, 0x50),
    violet: Rgb(0x6D, 0x4E, 0xD8),
};

impl Mode {
    /// The named colors of this mode.
    #[must_use]
    pub fn colors(self) -> Colors {
        match self {
            Mode::Dark => DARK,
            Mode::Light => LIGHT,
        }
    }
}

/// `a` moved `t` (0..=1) of the way toward `b`, per channel, rounded.
#[must_use]
pub fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    let channel = |x: u8, y: u8| {
        let v = f32::from(x) + (f32::from(y) - f32::from(x)) * t;
        // In range by construction: a convex combination of two u8 values.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let v = v.round().clamp(0.0, 255.0) as u8;
        v
    };
    Rgb(channel(a.0, b.0), channel(a.1, b.1), channel(a.2, b.2))
}

/// The 16 ANSI colors of `mode`, indices 0..=15.
#[must_use]
pub fn ansi16(mode: Mode) -> [Rgb; 16] {
    let c = mode.colors();
    let cyan = mix(c.blue, c.green, 0.5);
    let (black, white, bright_white) = match mode {
        Mode::Dark => (
            mix(c.glass, c.text, 0.06),
            mix(c.muted, c.text, 0.5),
            c.text,
        ),
        Mode::Light => (
            c.text,
            mix(c.muted, c.text, 0.3),
            mix(c.muted, c.glass, 0.05),
        ),
    };
    let bright = |color: Rgb| mix(color, c.text, 0.25);
    let normal = [
        black, c.red, c.green, c.amber, c.blue, c.violet, cyan, white,
    ];
    let mut out = [Rgb(0, 0, 0); 16];
    out[..8].copy_from_slice(&normal);
    // Bright black is the muted text: comments and dim UI must stay readable.
    out[8] = c.muted;
    for i in 1..7 {
        out[8 + i] = bright(normal[i]);
    }
    out[15] = bright_white;
    out
}

/// The terminal colors of `mode`: Pryzmat defaults plus the derived ANSI 16. Indices
/// 16..=255 keep the standard xterm cube and grey ramp.
#[must_use]
pub fn terminal_colors(mode: Mode) -> TerminalColors {
    let c = mode.colors();
    let mut colors = TerminalColors::new(c.text, c.glass)
        .with_cursor(c.text)
        .with_selection(mix(c.glass, c.violet, 0.35), c.text);
    for (index, color) in ansi16(mode).into_iter().enumerate() {
        // `index` < 16 by construction.
        #[allow(clippy::cast_possible_truncation)]
        let index = index as u8;
        colors = colors.with_palette_entry(index, color);
    }
    colors
}

/// WCAG 2 relative luminance.
#[must_use]
pub fn luminance(color: Rgb) -> f64 {
    let lin = |v: u8| {
        let s = f64::from(v) / 255.0;
        if s <= 0.039_28 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(color.0) + 0.7152 * lin(color.1) + 0.0722 * lin(color.2)
}

/// WCAG 2 contrast ratio between two colors (1..=21).
#[must_use]
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_text_matches_the_design_contrast() {
        // DESIGN.md: 15.9:1 dark, 15.8:1 light.
        assert!((contrast(DARK.text, DARK.glass) - 15.9).abs() < 0.1);
        assert!((contrast(LIGHT.text, LIGHT.glass) - 15.8).abs() < 0.1);
    }

    #[test]
    fn ansi_colors_use_the_bands() {
        for mode in [Mode::Dark, Mode::Light] {
            let c = mode.colors();
            let ansi = ansi16(mode);
            assert_eq!(ansi[1], c.red);
            assert_eq!(ansi[2], c.green);
            assert_eq!(ansi[3], c.amber);
            assert_eq!(ansi[4], c.blue);
            assert_eq!(ansi[5], c.violet);
            assert_eq!(ansi[6], mix(c.blue, c.green, 0.5));
            assert_eq!(ansi[8], c.muted);
        }
        assert_eq!(ansi16(Mode::Dark)[15], DARK.text);
        assert_eq!(ansi16(Mode::Light)[0], LIGHT.text);
    }

    #[test]
    fn every_ansi_text_color_is_readable_on_the_background() {
        // Text colors 1..=15 (black is a background color on dark) keep WCAG AA (4.5:1)
        // on the opaque fallback; the bands themselves reach the DESIGN.md values.
        for mode in [Mode::Dark, Mode::Light] {
            let bg = mode.colors().glass;
            let ansi = ansi16(mode);
            for (i, color) in ansi.iter().enumerate().skip(1) {
                let ratio = contrast(*color, bg);
                assert!(ratio >= 4.5, "{mode:?} ansi {i} {color:?}: {ratio:.2}");
            }
            let band_floor = if mode == Mode::Dark { 6.8 } else { 4.8 };
            for (i, band) in ansi.iter().enumerate().take(6).skip(1) {
                assert!(contrast(*band, bg) >= band_floor, "{mode:?} band {i}");
            }
        }
    }

    #[test]
    fn bright_variants_move_toward_the_text() {
        let dark = ansi16(Mode::Dark);
        let light = ansi16(Mode::Light);
        for i in 1..7 {
            assert!(luminance(dark[8 + i]) > luminance(dark[i]), "dark {i}");
            assert!(luminance(light[8 + i]) < luminance(light[i]), "light {i}");
        }
    }

    #[test]
    fn terminal_colors_carry_the_palette() {
        for mode in [Mode::Dark, Mode::Light] {
            let colors = terminal_colors(mode);
            assert_eq!(&colors.palette()[..16], &ansi16(mode)[..]);
            // The xterm cube is left as is: index 16 is black, 231 white.
            assert_eq!(colors.palette()[16], Rgb(0, 0, 0));
            assert_eq!(colors.palette()[231], Rgb(0xff, 0xff, 0xff));
        }
        assert_ne!(terminal_colors(Mode::Dark), terminal_colors(Mode::Light));
    }

    #[test]
    fn mix_is_exact_at_the_ends() {
        let a = Rgb(10, 20, 30);
        let b = Rgb(200, 100, 0);
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert_eq!(mix(a, b, 0.5), Rgb(105, 60, 15));
    }
}
