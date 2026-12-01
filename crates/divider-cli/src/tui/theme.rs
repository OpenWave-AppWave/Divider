//! "Obserwatorium" in a terminal (DESIGN.md, TUI / CLI): the tokens the
//! chrome uses, the drawn status marks, and the colour depth. The chrome
//! never sets a background colour: the terminal's own (and its blur) shows.

use divider_client::{AgentState, SessionInfo, SessionState};
use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// The tokens of one mode (DESIGN.md front matter). Text is the terminal's
/// default foreground; `text` here is only the catch-light's peak.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tokens {
    pub text: Rgb,
    pub muted: Rgb,
    pub faint: Rgb,
    pub red_light: Rgb,
    pub done: Rgb,
    pub error: Rgb,
    pub terminal_fg: Rgb,
    pub content: Rgb,
}

pub const NIGHT: Tokens = Tokens {
    text: Rgb(0xe8, 0xec, 0xf5),
    muted: Rgb(0x90, 0x98, 0xb1),
    faint: Rgb(0x6e, 0x77, 0x92),
    red_light: Rgb(0xff, 0x8a, 0x5c),
    done: Rgb(0x9f, 0xe3, 0xff),
    error: Rgb(0xf0, 0x50, 0x8a),
    terminal_fg: Rgb(0xc9, 0xd1, 0xe3),
    content: Rgb(0x0f, 0x15, 0x26),
};

pub const DAWN: Tokens = Tokens {
    text: Rgb(0x14, 0x1a, 0x2c),
    muted: Rgb(0x55, 0x5e, 0x75),
    faint: Rgb(0x72, 0x7a, 0x91),
    red_light: Rgb(0xa1, 0x3a, 0x20),
    done: Rgb(0x0e, 0x74, 0x90),
    error: Rgb(0xbe, 0x18, 0x5d),
    terminal_fg: Rgb(0x1f, 0x27, 0x40),
    content: Rgb(0xf4, 0xf7, 0xfb),
};

/// Colours the terminal can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth {
    TrueColor,
    Ansi256,
}

impl Depth {
    /// From the environment: `COLORTERM`, Windows Terminal, known terminals.
    pub fn detect(var: impl Fn(&str) -> Option<String>) -> Depth {
        let truecolor = var("COLORTERM").is_some_and(|c| c == "truecolor" || c == "24bit")
            || var("WT_SESSION").is_some()
            || var("TERM_PROGRAM").is_some_and(|p| {
                ["ghostty", "WezTerm", "iTerm.app", "vscode"].contains(&p.as_str())
            });
        if truecolor {
            Depth::TrueColor
        } else {
            Depth::Ansi256
        }
    }
}

/// `theme` in `tui.toml`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeSetting {
    #[default]
    Auto,
    Night,
    Dawn,
}

impl ThemeSetting {
    /// Auto is dawn when `COLORFGBG` (`fg;bg`) names a light background.
    pub fn tokens(self, colorfgbg: Option<&str>) -> Tokens {
        let light = || {
            colorfgbg
                .and_then(|v| v.rsplit(';').next())
                .and_then(|bg| bg.parse::<u8>().ok())
                .is_some_and(|bg| bg == 7 || bg == 15)
        };
        match self {
            ThemeSetting::Dawn => DAWN,
            ThemeSetting::Auto if light() => DAWN,
            _ => NIGHT,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub tokens: Tokens,
    pub depth: Depth,
}

impl Theme {
    pub fn color(&self, rgb: Rgb) -> Color {
        match self.depth {
            Depth::TrueColor => Color::Rgb(rgb.0, rgb.1, rgb.2),
            Depth::Ansi256 => Color::Indexed(nearest_256(rgb)),
        }
    }

    pub fn muted(&self) -> Style {
        Style::new().fg(self.color(self.tokens.muted))
    }

    pub fn faint(&self) -> Style {
        Style::new().fg(self.color(self.tokens.faint))
    }

    pub fn red_light(&self) -> Style {
        Style::new().fg(self.color(self.tokens.red_light))
    }

    pub fn error(&self) -> Style {
        Style::new().fg(self.color(self.tokens.error))
    }

    /// Primary text: the terminal's default foreground.
    pub fn text(&self) -> Style {
        Style::new()
    }

    pub fn strong(&self) -> Style {
        Style::new().add_modifier(Modifier::BOLD)
    }

    pub fn mark(&self, mark: Mark) -> Style {
        let t = &self.tokens;
        match mark {
            Mark::Blocked => Style::new().fg(self.color(t.red_light)),
            Mark::Error => Style::new().fg(self.color(t.error)),
            Mark::Done => Style::new().fg(self.color(t.done)),
            Mark::Working => Style::new(),
            Mark::Idle => Style::new().fg(self.color(t.muted)),
            Mark::Exited => Style::new().fg(self.color(t.faint)),
        }
    }

    /// The focused pane's top edge at column `i` of `width`: a catch-light
    /// from muted to text and back (truecolor), bold text otherwise.
    pub fn catch_light(&self, i: u16, width: u16) -> Style {
        match self.depth {
            Depth::Ansi256 => Style::new().add_modifier(Modifier::BOLD),
            Depth::TrueColor => {
                let half = f32::from(width.max(2) - 1) / 2.0;
                let t = 1.0 - ((f32::from(i) - half).abs() / half).min(1.0);
                let (a, b) = (self.tokens.muted, self.tokens.text);
                let mix = |x: u8, y: u8| {
                    // In range: a convex combination of two bytes.
                    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                    let v = (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
                    v
                };
                Style::new().fg(Color::Rgb(mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2)))
            }
        }
    }
}

/// The xterm-256 colour nearest to `rgb` (cube 16–231 and grey ramp 232–255,
/// squared sRGB distance weighted for perceived brightness).
pub fn nearest_256(rgb: Rgb) -> u8 {
    const LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let dist = |c: (u8, u8, u8)| {
        let d = |a: u8, b: u8| i32::from(a) - i32::from(b);
        let (r, g, b) = (d(c.0, rgb.0), d(c.1, rgb.1), d(c.2, rgb.2));
        3 * r * r + 4 * g * g + 2 * b * b
    };
    let mut best = (i32::MAX, 16u8);
    for (i, r) in LEVELS.iter().enumerate() {
        for (j, g) in LEVELS.iter().enumerate() {
            for (k, b) in LEVELS.iter().enumerate() {
                let d = dist((*r, *g, *b));
                if d < best.0 {
                    // i, j, k < 6.
                    #[allow(clippy::cast_possible_truncation)]
                    let index = (16 + 36 * i + 6 * j + k) as u8;
                    best = (d, index);
                }
            }
        }
    }
    for n in 0..24u8 {
        let v = 8 + 10 * n;
        let d = dist((v, v, v));
        if d < best.0 {
            best = (d, 232 + n);
        }
    }
    best.1
}

/// A session's drawn status mark. Order = urgency (a space rolls up to its
/// most urgent session).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mark {
    Blocked,
    Error,
    Done,
    Working,
    Idle,
    Exited,
}

impl Mark {
    pub fn of(info: &SessionInfo) -> Mark {
        if info.state == SessionState::Exited {
            return Mark::Exited;
        }
        match info.status.state {
            AgentState::Blocked => Mark::Blocked,
            AgentState::Error => Mark::Error,
            AgentState::Done if !info.status.seen => Mark::Done,
            AgentState::Working => Mark::Working,
            _ => Mark::Idle,
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Mark::Blocked => "◆",
            Mark::Error => "×",
            Mark::Done => "✓",
            Mark::Working => "◔",
            Mark::Idle => "○",
            Mark::Exited => "◌",
        }
    }

    /// Sidebar and picker group (DESIGN.md): needs you, working, done, idle
    /// (idle, seen done, error), exited last.
    pub fn group(self) -> u8 {
        match self {
            Mark::Blocked => 0,
            Mark::Working => 1,
            Mark::Done => 2,
            Mark::Idle | Mark::Error => 3,
            Mark::Exited => 4,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `"#RRGGBB"` of `key` in DESIGN.md's front matter.
    fn design(key: &str) -> Rgb {
        let doc = include_str!("../../../../DESIGN.md");
        let line = doc
            .lines()
            .find(|l| l.trim_start().starts_with(&format!("{key}:")))
            .unwrap_or_else(|| panic!("{key} in DESIGN.md"));
        let hex = line.split('"').nth(1).expect("quoted colour");
        let v = u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap();
        Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    #[test]
    fn tokens_are_design_md() {
        for (mode, t) in [("night", NIGHT), ("dawn", DAWN)] {
            assert_eq!(t.text, design(&format!("{mode}-text")), "{mode}");
            assert_eq!(t.muted, design(&format!("{mode}-muted")), "{mode}");
            assert_eq!(t.faint, design(&format!("{mode}-faint")), "{mode}");
            assert_eq!(t.red_light, design(&format!("{mode}-red-light")), "{mode}");
            assert_eq!(t.done, design(&format!("{mode}-done")), "{mode}");
            assert_eq!(t.error, design(&format!("{mode}-error")), "{mode}");
            assert_eq!(
                t.terminal_fg,
                design(&format!("{mode}-terminal-fg")),
                "{mode}"
            );
            assert_eq!(t.content, design(&format!("{mode}-content")), "{mode}");
        }
    }

    #[test]
    fn nearest_256_hits_exact_entries_and_keeps_status_apart() {
        assert_eq!(nearest_256(Rgb(0xff, 0x87, 0x5f)), 209);
        assert_eq!(nearest_256(Rgb(0, 0, 0)), 16);
        assert_eq!(nearest_256(Rgb(0x80, 0x80, 0x80)), 244);
        let t = NIGHT;
        let marks = [t.red_light, t.done, t.error, t.muted];
        let idx: Vec<u8> = marks.iter().map(|c| nearest_256(*c)).collect();
        for (i, a) in idx.iter().enumerate() {
            for b in &idx[i + 1..] {
                assert_ne!(a, b, "status colours collapse in 256 colours: {idx:?}");
            }
        }
    }

    #[test]
    fn depth_and_mode_detection() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        assert_eq!(
            Depth::detect(env(&[("COLORTERM", "truecolor")])),
            Depth::TrueColor
        );
        assert_eq!(Depth::detect(env(&[("WT_SESSION", "x")])), Depth::TrueColor);
        assert_eq!(Depth::detect(env(&[("TERM", "xterm")])), Depth::Ansi256);
        assert_eq!(ThemeSetting::Auto.tokens(Some("0;15")), DAWN);
        assert_eq!(ThemeSetting::Auto.tokens(Some("15;0")), NIGHT);
        assert_eq!(ThemeSetting::Auto.tokens(None), NIGHT);
        assert_eq!(ThemeSetting::Night.tokens(Some("0;15")), NIGHT);
        assert_eq!(ThemeSetting::Dawn.tokens(None), DAWN);
    }

    #[test]
    fn marks_order_by_urgency_and_group() {
        let mut v = [
            Mark::Exited,
            Mark::Idle,
            Mark::Working,
            Mark::Done,
            Mark::Error,
            Mark::Blocked,
        ];
        v.sort();
        assert_eq!(v[0], Mark::Blocked);
        assert_eq!(v[5], Mark::Exited);
        assert!(Mark::Blocked.group() < Mark::Working.group());
        assert!(Mark::Working.group() < Mark::Done.group());
        assert_eq!(Mark::Error.group(), Mark::Idle.group());
        // Shape carries the state: every mark has its own glyph.
        let glyphs: std::collections::HashSet<_> = v.iter().map(|m| m.glyph()).collect();
        assert_eq!(glyphs.len(), 6);
    }

    #[test]
    fn catch_light_peaks_in_the_middle() {
        let t = Theme {
            tokens: NIGHT,
            depth: Depth::TrueColor,
        };
        let fg = |i| t.catch_light(i, 21).fg.unwrap();
        let c = |c: Rgb| Color::Rgb(c.0, c.1, c.2);
        assert_eq!(fg(0), c(NIGHT.muted));
        assert_eq!(fg(10), c(NIGHT.text));
        assert_eq!(fg(20), c(NIGHT.muted));
        let t256 = Theme {
            depth: Depth::Ansi256,
            ..t
        };
        assert!(t256.catch_light(3, 21).fg.is_none());
    }
}
