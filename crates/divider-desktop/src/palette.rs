//! The "Obserwatorium" colours (`DESIGN.md`): night and dawn tokens, the dedicated ANSI-16
//! palette for terminals, and the colour arithmetic behind them (OKLab/OKLCH, WCAG contrast,
//! alpha compositing, the cell minimum-contrast safeguard).
//!
//! Platform-independent: the GPUI look (`ui::theme`) converts these to its own colour type, and
//! the Linux build host tests every rule here.
//!
//! Token values come from the owner-approved mocks (`.impeccable/mocks/008`); each is documented
//! with its OKLCH coordinates `(L, C, h°)`, checked by a test. Four values were moved from the
//! mocks to pass the worst-case glass contrast (`crate::glass`, research R1).

use crate::terminal::TerminalColors;
use crate::terminal::frame::Rgb;

/// Night ("dark") or dawn ("light"), following the OS.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    Dark,
    Light,
}

/// A colour with an alpha, for hairlines drawn over glass.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tinted {
    pub color: Rgb,
    pub alpha: f32,
}

/// The named colours of one mode (data-model "Tokens").
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    /// Chrome tint: title bar and sidebar glass.
    pub ink: Rgb,
    /// Terminal / content glass, and the terminal background.
    pub content: Rgb,
    /// Tab chip, in-pane cards, overlays.
    pub raised: Rgb,
    /// Primary text, focus ring, tracking arc.
    pub text: Rgb,
    /// Secondary text, idle ring.
    pub muted: Rgb,
    /// Non-text only: exited ring, hairline dividers.
    pub faint: Rgb,
    /// "Needs you" — the only warm colour.
    pub red_light: Rgb,
    /// Done mark.
    pub done: Rgb,
    /// Error mark.
    pub error: Rgb,
    /// Terminal default foreground (softer than UI text for long reading).
    pub terminal_fg: Rgb,
    /// Outer hairline of every glass card.
    pub edge_outer: Tinted,
    /// Inner catch-light (inset hairline).
    pub edge_inner: Tinted,
    /// Peak of the top-edge highlight on the content card.
    pub catch_light: Tinted,
}

const WHITE: Rgb = Rgb(0xff, 0xff, 0xff);
const BLACK: Rgb = Rgb(0, 0, 0);

/// Night.
pub const NIGHT: Tokens = Tokens {
    ink: Rgb(0x0d, 0x13, 0x24),         // (0.191, 0.036, 268)
    content: Rgb(0x0f, 0x15, 0x26),     // (0.199, 0.036, 268)
    raised: Rgb(0x1a, 0x22, 0x36),      // (0.255, 0.040, 267)
    text: Rgb(0xe8, 0xec, 0xf5),        // (0.943, 0.013, 267)
    muted: Rgb(0x90, 0x98, 0xb1),       // (0.680, 0.034, 270)  mock #8d95ab
    faint: Rgb(0x6e, 0x77, 0x92),       // (0.570, 0.041, 271)  mock #5f6780
    red_light: Rgb(0xff, 0x8a, 0x5c),   // (0.753, 0.155, 42)
    done: Rgb(0x9f, 0xe3, 0xff),        // (0.880, 0.078, 226)
    error: Rgb(0xf0, 0x50, 0x8a),       // (0.665, 0.200, 2)
    terminal_fg: Rgb(0xc9, 0xd1, 0xe3), // (0.860, 0.026, 267)
    edge_outer: Tinted {
        color: BLACK,
        alpha: 0.45,
    },
    edge_inner: Tinted {
        color: WHITE,
        alpha: 0.08,
    },
    catch_light: Tinted {
        color: WHITE,
        alpha: 0.35,
    },
};

/// Dawn: cool milky glass, navy text, the red-light darkened for contrast.
pub const DAWN: Tokens = Tokens {
    ink: Rgb(0xe9, 0xee, 0xf6),         // (0.948, 0.012, 260)
    content: Rgb(0xf4, 0xf7, 0xfb),     // (0.975, 0.006, 255)
    raised: Rgb(0xff, 0xff, 0xff),      // (1.000, 0.000, —)
    text: Rgb(0x14, 0x1a, 0x2c),        // (0.221, 0.037, 269)
    muted: Rgb(0x55, 0x5e, 0x75),       // (0.483, 0.035, 267)  mock #5b6479
    faint: Rgb(0x72, 0x7a, 0x91),       // (0.581, 0.033, 270)  mock #8a93a8
    red_light: Rgb(0xa1, 0x3a, 0x20),   // (0.487, 0.143, 35)   mock #c2410c
    done: Rgb(0x0e, 0x74, 0x90),        // (0.520, 0.094, 223)
    error: Rgb(0xbe, 0x18, 0x5d),       // (0.525, 0.199, 4)
    terminal_fg: Rgb(0x1f, 0x27, 0x40), // (0.274, 0.050, 268)
    edge_outer: Tinted {
        color: Rgb(0x0d, 0x13, 0x24),
        alpha: 0.12,
    },
    edge_inner: Tinted {
        color: WHITE,
        alpha: 0.70,
    },
    catch_light: Tinted {
        color: WHITE,
        alpha: 0.90,
    },
};

impl Mode {
    /// The tokens of this mode.
    #[must_use]
    pub fn tokens(self) -> Tokens {
        match self {
            Mode::Dark => NIGHT,
            Mode::Light => DAWN,
        }
    }
}

/// sRGB byte → linear light, precomputed: the cell contrast check runs per styled run.
static LINEAR: std::sync::LazyLock<[f64; 256]> = std::sync::LazyLock::new(|| {
    std::array::from_fn(|i| {
        // `i` < 256.
        #[allow(clippy::cast_precision_loss)]
        let s = i as f64 / 255.0;
        if s <= 0.040_45 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    })
});

fn to_linear(v: u8) -> f64 {
    LINEAR[usize::from(v)]
}

fn from_linear(v: f64) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    };
    // In range by the clamp above.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let byte = (s * 255.0).round().clamp(0.0, 255.0) as u8;
    byte
}

/// sRGB → OKLab `[L, a, b]` (Björn Ottosson's matrices).
#[must_use]
pub fn to_oklab(color: Rgb) -> [f64; 3] {
    let (r, g, b) = (to_linear(color.0), to_linear(color.1), to_linear(color.2));
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    [
        0.210_454_255_3 * l + 0.793_617_785_0 * m - 0.004_072_046_8 * s,
        1.977_998_495_1 * l - 2.428_592_205_0 * m + 0.450_593_709_9 * s,
        0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766_0 * s,
    ]
}

/// OKLab → sRGB, clipped to the gamut per channel.
#[must_use]
pub fn from_oklab([lightness, a, b]: [f64; 3]) -> Rgb {
    let l = (lightness + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
    let m = (lightness - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
    let s = (lightness - 0.089_484_177_5 * a - 1.291_485_548_0 * b).powi(3);
    Rgb(
        from_linear(4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s),
        from_linear(-1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s),
        from_linear(-0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701_0 * s),
    )
}

/// sRGB → OKLCH `(L, C, h°)`.
#[must_use]
pub fn to_oklch(color: Rgb) -> (f64, f64, f64) {
    let [l, a, b] = to_oklab(color);
    (l, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0))
}

/// OKLCH → sRGB (clipped).
#[must_use]
pub fn oklch(lightness: f64, chroma: f64, hue: f64) -> Rgb {
    let (sin, cos) = hue.to_radians().sin_cos();
    from_oklab([lightness, chroma * cos, chroma * sin])
}

/// `a` moved `t` (0..=1) of the way toward `b` in OKLab (perceptually even; no muddy middle).
#[must_use]
pub fn lerp_oklab(a: Rgb, b: Rgb, t: f64) -> Rgb {
    let (a, b) = (to_oklab(a), to_oklab(b));
    from_oklab([0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t))
}

/// Euclidean distance in OKLab (ΔE_ok).
#[must_use]
pub fn delta_e(a: Rgb, b: Rgb) -> f64 {
    let (a, b) = (to_oklab(a), to_oklab(b));
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// `a` moved `t` (0..=1) of the way toward `b`, per sRGB channel, rounded.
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

/// `layer` painted at `alpha` over `below` (sRGB source-over, as the compositor does).
#[must_use]
pub fn over(layer: Rgb, alpha: f32, below: Rgb) -> Rgb {
    mix(below, layer, alpha.clamp(0.0, 1.0))
}

/// WCAG 2 relative luminance.
#[must_use]
pub fn luminance(color: Rgb) -> f64 {
    0.2126 * to_linear(color.0) + 0.7152 * to_linear(color.1) + 0.0722 * to_linear(color.2)
}

/// WCAG 2 contrast ratio between two colours (1..=21).
#[must_use]
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// `fg` unchanged when it reaches `min` against `bg`; otherwise moved toward white or black
/// (whichever pole contrasts more with `bg`) just far enough to reach it (research R6).
#[must_use]
pub fn ensure_contrast(fg: Rgb, bg: Rgb, min: f64) -> Rgb {
    if contrast(fg, bg) >= min {
        return fg;
    }
    let pole = if contrast(WHITE, bg) >= contrast(BLACK, bg) {
        WHITE
    } else {
        BLACK
    };
    let (mut lo, mut hi) = (0.0_f32, 1.0_f32);
    for _ in 0..12 {
        let mid = (lo + hi) / 2.0;
        if contrast(mix(fg, pole, mid), bg) >= min {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    mix(fg, pole, hi)
}

/// Minimum contrast for terminal cells (Ghostty's "readable" level).
pub const CELL_MIN_CONTRAST: f64 = 3.0;

/// ANSI hues, OKLCH degrees: red, green, yellow, blue, magenta, cyan (ANSI order 1..=6).
/// Dawn's red turns toward crimson and its cyan toward teal: the darkened red-light sits at 35°
/// and the done colour at 223°.
const ANSI_HUES_NIGHT: [f64; 6] = [20.0, 150.0, 95.0, 255.0, 320.0, 205.0];
const ANSI_HUES_DAWN: [f64; 6] = [5.0, 150.0, 95.0, 255.0, 320.0, 180.0];

/// The 16 ANSI colours of `mode`, indices 0..=15, tuned for glass (research R5) and separate
/// from the status colours: night normal colours at L 0.76 / C 0.115 and bright at
/// L 0.83 / C 0.095; dawn mirrors it at L 0.50 / C 0.12 and bright (deeper) L 0.44.
#[must_use]
pub fn ansi16(mode: Mode) -> [Rgb; 16] {
    let t = mode.tokens();
    let ((normal_l, normal_c), (bright_l, bright_c), black, white, bright_black, bright_white) =
        match mode {
            Mode::Dark => (
                (0.76, 0.115),
                (0.83, 0.095),
                Rgb(0x2f, 0x35, 0x46), // (0.330, 0.030, 268)
                Rgb(0xcd, 0xd1, 0xdf), // (0.860, 0.012, 266)
                Rgb(0x84, 0x8c, 0xa2), // (0.640, 0.030, 268)
                t.text,
            ),
            Mode::Light => (
                (0.50, 0.12),
                (0.44, 0.12),
                t.text,
                Rgb(0x46, 0x4d, 0x5f), // (0.420, 0.030, 267)
                Rgb(0x5e, 0x65, 0x7a), // (0.510, 0.030, 267)
                Rgb(0x55, 0x5c, 0x70), // (0.480, 0.030, 267)
            ),
        };
    let mut out = [Rgb(0, 0, 0); 16];
    out[0] = black;
    out[7] = white;
    out[8] = bright_black;
    out[15] = bright_white;
    let hues = match mode {
        Mode::Dark => ANSI_HUES_NIGHT,
        Mode::Light => ANSI_HUES_DAWN,
    };
    for (i, hue) in hues.iter().enumerate() {
        out[1 + i] = oklch(normal_l, normal_c, *hue);
        out[9 + i] = oklch(bright_l, bright_c, *hue);
    }
    out
}

/// A tab group's colour dot (spec 024 research R6): one of the cool ANSI hues — green, blue,
/// violet, cyan — already ΔE-separated from the status colours; never warm, never a fill.
#[must_use]
pub fn group_colour(mode: Mode, index: u8) -> Rgb {
    ansi16(mode)[[2, 4, 5, 6][usize::from(index % 4)]]
}

/// The terminal colours of `mode`: the content tint as background, the soft terminal
/// foreground, text-coloured cursor, a starlight selection, the ANSI 16 above. Indices
/// 16..=255 keep the standard xterm cube and grey ramp.
#[must_use]
pub fn terminal_colors(mode: Mode) -> TerminalColors {
    let t = mode.tokens();
    let selection = lerp_oklab(t.content, t.text, 0.22);
    let mut colors = TerminalColors::new(t.terminal_fg, t.content)
        .with_cursor(t.text)
        .with_selection(selection, t.text);
    for (index, color) in ansi16(mode).into_iter().enumerate() {
        // `index` < 16 by construction.
        #[allow(clippy::cast_possible_truncation)]
        let index = index as u8;
        colors = colors.with_palette_entry(index, color);
    }
    colors
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The OKLCH documented next to each token.
    fn documented(tokens: &Tokens, mode: Mode) -> Vec<(&'static str, Rgb, (f64, f64, f64))> {
        let night = mode == Mode::Dark;
        let pick = |n: (f64, f64, f64), d: (f64, f64, f64)| if night { n } else { d };
        vec![
            (
                "ink",
                tokens.ink,
                pick((0.191, 0.036, 268.), (0.948, 0.012, 260.)),
            ),
            (
                "content",
                tokens.content,
                pick((0.199, 0.036, 268.), (0.975, 0.006, 255.)),
            ),
            (
                "raised",
                tokens.raised,
                pick((0.255, 0.040, 267.), (1.0, 0.0, 0.)),
            ),
            (
                "text",
                tokens.text,
                pick((0.943, 0.013, 267.), (0.221, 0.037, 269.)),
            ),
            (
                "muted",
                tokens.muted,
                pick((0.680, 0.034, 270.), (0.483, 0.035, 267.)),
            ),
            (
                "faint",
                tokens.faint,
                pick((0.570, 0.041, 271.), (0.581, 0.033, 270.)),
            ),
            (
                "red",
                tokens.red_light,
                pick((0.753, 0.155, 42.), (0.487, 0.143, 35.)),
            ),
            (
                "done",
                tokens.done,
                pick((0.880, 0.078, 226.), (0.520, 0.094, 223.)),
            ),
            (
                "error",
                tokens.error,
                pick((0.665, 0.200, 2.), (0.525, 0.199, 4.)),
            ),
            (
                "terminal",
                tokens.terminal_fg,
                pick((0.860, 0.026, 267.), (0.274, 0.050, 268.)),
            ),
        ]
    }

    #[test]
    fn tokens_match_their_documented_oklch() {
        for mode in [Mode::Dark, Mode::Light] {
            let tokens = mode.tokens();
            for (name, color, (l, c, h)) in documented(&tokens, mode) {
                let (al, ac, ah) = to_oklch(color);
                assert!((al - l).abs() <= 0.01, "{mode:?} {name} L {al:.3} vs {l}");
                assert!((ac - c).abs() <= 0.01, "{mode:?} {name} C {ac:.3} vs {c}");
                if c > 0.02 {
                    let dh = (ah - h).rem_euclid(360.0).min((h - ah).rem_euclid(360.0));
                    assert!(dh <= 3.0, "{mode:?} {name} h {ah:.1} vs {h}");
                }
            }
        }
    }

    #[test]
    fn oklab_round_trips() {
        for color in [NIGHT.red_light, DAWN.done, Rgb(1, 2, 3), WHITE, BLACK] {
            assert_eq!(from_oklab(to_oklab(color)), color);
        }
        let (l, c, _) = to_oklch(WHITE);
        assert!((l - 1.0).abs() < 1e-3 && c < 1e-3);
    }

    #[test]
    fn red_light_is_the_only_warm_token() {
        for mode in [Mode::Dark, Mode::Light] {
            let t = mode.tokens();
            for (name, color) in [
                ("ink", t.ink),
                ("content", t.content),
                ("text", t.text),
                ("muted", t.muted),
                ("faint", t.faint),
                ("done", t.done),
                ("terminal", t.terminal_fg),
            ] {
                let (_, c, h) = to_oklch(color);
                let warm = c > 0.04 && (20.0..=110.0).contains(&h);
                assert!(!warm, "{mode:?} {name} is warm");
            }
            let (_, c, h) = to_oklch(t.red_light);
            assert!(c > 0.1 && (25.0..=60.0).contains(&h), "{mode:?} red-light");
        }
    }

    #[test]
    fn ansi_colours_sit_in_the_glass_band() {
        let dark = ansi16(Mode::Dark);
        for i in (1..7).chain(9..15) {
            let (l, c, _) = to_oklch(dark[i]);
            assert!((0.72..=0.85).contains(&l), "night ansi {i} L {l:.3}");
            assert!(c <= 0.13, "night ansi {i} C {c:.3}");
        }
        let light = ansi16(Mode::Light);
        for i in (1..7).chain(9..15) {
            let (_, c, _) = to_oklch(light[i]);
            assert!(c <= 0.13, "dawn ansi {i} C {c:.3}");
        }
    }

    #[test]
    fn ansi_colours_never_collide_with_status_colours() {
        for mode in [Mode::Dark, Mode::Light] {
            let t = mode.tokens();
            for (i, color) in ansi16(mode).iter().enumerate() {
                for (name, status) in [
                    ("red-light", t.red_light),
                    ("done", t.done),
                    ("error", t.error),
                ] {
                    let d = delta_e(*color, status);
                    assert!(d >= 0.06, "{mode:?} ansi {i} vs {name}: ΔE {d:.3}");
                }
            }
        }
    }

    #[test]
    fn group_colours_are_cool_marks_with_contrast() {
        for mode in [Mode::Dark, Mode::Light] {
            let t = mode.tokens();
            for i in 0..4 {
                let c = group_colour(mode, i);
                assert!(
                    delta_e(c, t.red_light) >= 0.06,
                    "{mode:?} {i}: not the warm hue"
                );
                let ratio = contrast(c, t.content);
                assert!(ratio >= 3.0, "{mode:?} {i}: mark contrast {ratio:.2}");
            }
            assert_eq!(group_colour(mode, 4), group_colour(mode, 0));
        }
    }

    #[test]
    fn bright_variants_move_away_from_the_background() {
        let dark = ansi16(Mode::Dark);
        let light = ansi16(Mode::Light);
        for i in 1..7 {
            assert!(luminance(dark[8 + i]) > luminance(dark[i]), "night {i}");
            assert!(luminance(light[8 + i]) < luminance(light[i]), "dawn {i}");
        }
    }

    #[test]
    fn terminal_colors_carry_the_palette() {
        for mode in [Mode::Dark, Mode::Light] {
            let colors = terminal_colors(mode);
            assert_eq!(&colors.palette()[..16], &ansi16(mode)[..]);
            assert_eq!(colors.palette()[16], Rgb(0, 0, 0));
            assert_eq!(colors.palette()[231], Rgb(0xff, 0xff, 0xff));
        }
        assert_ne!(terminal_colors(Mode::Dark), terminal_colors(Mode::Light));
    }

    #[test]
    fn ensure_contrast_moves_only_what_fails() {
        let bg = NIGHT.content;
        assert_eq!(ensure_contrast(NIGHT.text, bg, 3.0), NIGHT.text);
        let dark_blue = Rgb(0x10, 0x20, 0x60);
        let fixed = ensure_contrast(dark_blue, bg, 3.0);
        assert!(contrast(fixed, bg) >= 3.0);
        assert!(
            luminance(fixed) > luminance(dark_blue),
            "lifted toward white"
        );
        let pale = Rgb(0xe0, 0xe8, 0xf0);
        let fixed = ensure_contrast(pale, DAWN.content, 3.0);
        assert!(contrast(fixed, DAWN.content) >= 3.0);
        assert!(luminance(fixed) < luminance(pale), "deepened toward black");
        // Same colour on itself still ends readable.
        assert!(contrast(ensure_contrast(bg, bg, 3.0), bg) >= 3.0);
    }

    #[test]
    fn mix_and_over_are_exact_at_the_ends() {
        let a = Rgb(10, 20, 30);
        let b = Rgb(200, 100, 0);
        assert_eq!(mix(a, b, 0.0), a);
        assert_eq!(mix(a, b, 1.0), b);
        assert_eq!(mix(a, b, 0.5), Rgb(105, 60, 15));
        assert_eq!(over(b, 1.0, a), b);
        assert_eq!(over(b, 0.0, a), a);
        assert_eq!(lerp_oklab(a, b, 0.0), a);
        assert_eq!(lerp_oklab(a, b, 1.0), b);
    }
}

/// The terminal colour schemes Divider ships (spec 005 FR-009, contracts/themes.md):
/// `(path under assets/themes, file text)`, generated from the tokens and `ansi16`.
#[cfg(test)]
fn shipped_terminal_themes() -> Vec<(String, String)> {
    let hex = |c: Rgb| format!("#{:02X}{:02X}{:02X}", c.0, c.1, c.2);
    let wt_names = [
        "black",
        "red",
        "green",
        "yellow",
        "blue",
        "purple",
        "cyan",
        "white",
        "brightBlack",
        "brightRed",
        "brightGreen",
        "brightYellow",
        "brightBlue",
        "brightPurple",
        "brightCyan",
        "brightWhite",
    ];
    let mut out = Vec::new();
    let mut wt = Vec::new();
    for (mode, name, slug) in [
        (Mode::Dark, "Obserwatorium Night", "night"),
        (Mode::Light, "Obserwatorium Dawn", "dawn"),
    ] {
        let t = mode.tokens();
        let ansi = ansi16(mode);
        let selection = lerp_oklab(t.content, t.text, 0.22);
        let mut o = format!(
            "  {{\n    \"name\": \"{name}\",\n    \"background\": \"{}\",\n    \"foreground\": \"{}\",\n    \"cursorColor\": \"{}\",\n    \"selectionBackground\": \"{}\"",
            hex(t.content),
            hex(t.terminal_fg),
            hex(t.text),
            hex(selection)
        );
        for (n, c) in wt_names.iter().zip(ansi) {
            o.push_str(&format!(",\n    \"{n}\": \"{}\"", hex(c)));
        }
        o.push_str("\n  }");
        wt.push(o);
        let mut g = format!("# {name} — Divider (DESIGN.md); generated from palette.rs\n");
        for (i, c) in ansi.iter().enumerate() {
            g.push_str(&format!("palette = {i}={}\n", hex(*c)));
        }
        g.push_str(&format!(
            "background = {}\nforeground = {}\ncursor-color = {}\nselection-background = {}\nselection-foreground = {}\n",
            hex(t.content),
            hex(t.terminal_fg),
            hex(t.text),
            hex(selection),
            hex(t.text)
        ));
        out.push((format!("ghostty/obserwatorium-{slug}"), g));
        let list = |cs: &[Rgb]| {
            cs.iter()
                .map(|c| format!("\"{}\"", hex(*c)))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let w = format!(
            "# {name} — Divider (DESIGN.md); generated from palette.rs\n[colors]\nforeground = \"{}\"\nbackground = \"{}\"\ncursor_bg = \"{}\"\ncursor_fg = \"{}\"\ncursor_border = \"{}\"\nselection_bg = \"{}\"\nselection_fg = \"{}\"\nansi = [{}]\nbrights = [{}]\n\n[metadata]\nname = \"{name}\"\n",
            hex(t.terminal_fg),
            hex(t.content),
            hex(t.text),
            hex(t.content),
            hex(t.text),
            hex(selection),
            hex(t.text),
            list(&ansi[..8]),
            list(&ansi[8..])
        );
        out.push((format!("wezterm/obserwatorium-{slug}.toml"), w));
    }
    out.push((
        "windows-terminal.json".into(),
        format!("[\n{}\n]\n", wt.join(",\n")),
    ));
    out
}

#[cfg(test)]
mod themes {
    /// `DIVIDER_WRITE_THEMES=1` rewrites the files instead of comparing.
    #[test]
    fn shipped_terminal_themes_match_the_palette() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/themes");
        let write = std::env::var_os("DIVIDER_WRITE_THEMES").is_some();
        for (path, text) in super::shipped_terminal_themes() {
            let file = root.join(&path);
            if write {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, &text).unwrap();
            } else {
                let shipped = std::fs::read_to_string(&file).unwrap_or_default();
                assert!(
                    shipped == text,
                    "assets/themes/{path} differs from palette.rs; regenerate with \
                     DIVIDER_WRITE_THEMES=1 cargo test -p divider-desktop --no-default-features shipped_terminal_themes"
                );
            }
        }
        // The Windows Terminal file is valid JSON with both schemes.
        let wt: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("windows-terminal.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(wt.as_array().map(Vec::len), Some(2));
        assert_eq!(wt[0]["background"], "#0F1526");
    }
}
