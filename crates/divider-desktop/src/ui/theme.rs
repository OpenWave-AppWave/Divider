//! The Pryzmat look for GPUI (`DESIGN.md`): glass levels, the spectral edge, fonts.
//!
//! One window backdrop (Acrylic on Windows 11) with translucent tinted layers over it; when
//! blur is unavailable every level falls back to the opaque glass colour. The palette itself
//! lives in [`crate::palette`]; this module turns it into GPUI colours and pushes it into
//! the gpui-kit component theme so the dock, tabs and buttons follow it.

use gpui_kit::{App, Global, Hsla, Rgba, Window, WindowAppearance, WindowBackgroundAppearance};

use crate::palette::{self, Mode};
use crate::terminal::frame::Rgb;

/// Terminal font (bundled, static faces, ligatures off).
pub const MONO_FAMILY: &str = "Monaspace Neon";
/// Tried in order when Monaspace Neon lacks a glyph (box drawing is drawn by the renderer).
pub const MONO_FALLBACKS: &[&str] = &[
    "Cascadia Mono",
    "Consolas",
    "Segoe UI Emoji",
    "Segoe UI Symbol",
];
/// UI font (bundled).
pub const UI_FAMILY: &str = "Instrument Sans";
/// Mono size, px.
pub const MONO_SIZE: f32 = 13.0;
/// Padding around a terminal grid, px (4 px spacing grid).
pub const TERMINAL_PADDING: f32 = 4.0;
/// Radii, px.
pub const RADIUS_SM: f32 = 6.0;
pub const RADIUS_MD: f32 = 10.0;

/// Tint opacity of glass level 1 (sidebar, tab bar, status bar).
const CHROME_OPACITY: f32 = 0.55;
/// Tint opacity of glass level 2 (terminal, editor, diff).
const CONTENT_OPACITY: f32 = 0.86;
/// Tint opacity of glass level 3 (menus, dialogs, toasts).
const OVERLAY_OPACITY: f32 = 0.72;

/// The active look: mode, whether the window is glass, and the derived GPUI colours.
#[derive(Clone, Debug)]
pub struct Pryzmat {
    pub mode: Mode,
    /// Whether the window backdrop is blurred (Acrylic). False is the opaque fallback.
    pub glass: bool,
    pub text: Hsla,
    pub muted: Hsla,
    /// The glass tint colour, fully opaque.
    pub tint: Hsla,
    /// Hairline border: primary text at 10%.
    pub border: Hsla,
    /// Inner top highlight: white at 8% (dark) / 60% (light).
    pub highlight: Hsla,
    /// Level 3 surface.
    pub overlay: Hsla,
    /// Focus ring, selection, links.
    pub violet: Hsla,
    /// The One Edge: red → amber → green → blue → violet.
    pub spectrum: [Hsla; 5],
}

impl Global for Pryzmat {}

/// `Rgb` → GPUI colour at `alpha`.
#[must_use]
pub fn hsla(color: Rgb, alpha: f32) -> Hsla {
    Hsla::from(Rgba {
        r: f32::from(color.0) / 255.0,
        g: f32::from(color.1) / 255.0,
        b: f32::from(color.2) / 255.0,
        a: alpha,
    })
}

impl Pryzmat {
    #[must_use]
    pub fn new(mode: Mode, glass: bool) -> Self {
        let c = mode.colors();
        let level = |opacity: f32| if glass { opacity } else { 1.0 };
        let highlight = match mode {
            Mode::Dark => hsla(Rgb(255, 255, 255), 0.08),
            Mode::Light => hsla(Rgb(255, 255, 255), 0.60),
        };
        Self {
            mode,
            glass,
            text: hsla(c.text, 1.0),
            muted: hsla(c.muted, 1.0),
            tint: hsla(c.glass, 1.0),
            border: hsla(c.text, 0.10),
            highlight,
            overlay: hsla(c.glass, level(OVERLAY_OPACITY)),
            violet: hsla(c.violet, 1.0),
            spectrum: [c.red, c.amber, c.green, c.blue, c.violet].map(|band| hsla(band, 1.0)),
        }
    }

    /// The active look.
    #[must_use]
    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// Level 1 tint.
    #[must_use]
    pub fn chrome(&self) -> Hsla {
        self.tint.opacity(self.level(CHROME_OPACITY))
    }

    /// Level 2 tint.
    #[must_use]
    pub fn content(&self) -> Hsla {
        self.tint.opacity(self.content_opacity())
    }

    /// Level 2 opacity: 86% over glass, opaque otherwise.
    #[must_use]
    pub fn content_opacity(&self) -> f32 {
        self.level(CONTENT_OPACITY)
    }

    fn level(&self, opacity: f32) -> f32 {
        if self.glass { opacity } else { 1.0 }
    }

    /// The window background appearance for this look.
    #[must_use]
    pub fn window_background(&self) -> WindowBackgroundAppearance {
        if self.glass {
            WindowBackgroundAppearance::Blurred
        } else {
            WindowBackgroundAppearance::Opaque
        }
    }

    /// The terminal colours of this mode.
    #[must_use]
    pub fn terminal_colors(&self) -> crate::terminal::TerminalColors {
        palette::terminal_colors(self.mode)
    }
}

/// The OS appearance as a Pryzmat mode.
#[must_use]
pub fn mode_for(appearance: WindowAppearance) -> Mode {
    match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => Mode::Dark,
        WindowAppearance::Light | WindowAppearance::VibrantLight => Mode::Light,
    }
}

/// The look for the window's current appearance and glass availability.
#[must_use]
pub fn current(force_opaque: bool, window: &Window) -> Pryzmat {
    let glass = !force_opaque && crate::ui::platform::glass_available();
    Pryzmat::new(mode_for(window.appearance()), glass)
}

/// Installs `look` as the global and pushes it into the gpui-kit component theme, so the
/// dock tabs, buttons and notifications sit on the same glass.
pub fn install(look: Pryzmat, window: &mut Window, cx: &mut App) {
    use gpui_kit::component::{Theme, ThemeMode};
    let mode = match look.mode {
        Mode::Dark => ThemeMode::Dark,
        Mode::Light => ThemeMode::Light,
    };
    Theme::change(mode, Some(window), cx);
    let theme = cx.global_mut::<Theme>();
    theme.background = look.chrome();
    theme.foreground = look.text;
    theme.muted_foreground = look.muted;
    theme.border = look.border;
    theme.title_bar = look.chrome();
    theme.tab_bar = look.chrome();
    theme.tab_active = look.content();
    theme.tab = gpui_kit::transparent_black();
    theme.ring = look.violet;
    theme.font_family = UI_FAMILY.into();
    cx.set_global(look);
    cx.refresh_windows();
}
