//! The "Obserwatorium" look for GPUI (`DESIGN.md`): tokens as GPUI colours, glass levels,
//! hairline cards with an inner catch-light, fonts, and the gpui-kit component theme.
//!
//! One window backdrop (Acrylic on Windows 11) with tinted layers over it; in the solid fallback
//! every level is opaque. The colours and the glass model live in [`crate::palette`] and
//! [`crate::glass`] (tested on the build host); this module only maps them to GPUI.

use gpui_kit::{
    App, BoxShadow, Div, Global, Hsla, Rgba, Styled as _, Window, WindowAppearance,
    WindowBackgroundAppearance, div, point, px,
};

use crate::glass::{Glass, Surface, recency_floor};
use crate::palette::{Mode, Tinted, Tokens};
use crate::terminal::frame::Rgb;

/// Terminal font (bundled, static faces).
pub const MONO_FAMILY: &str = "Geist Mono";
/// Tried in order when Geist Mono lacks a glyph (box drawing is drawn by the renderer).
pub const MONO_FALLBACKS: &[&str] = &[
    "Cascadia Mono",
    "Consolas",
    "Segoe UI Symbol",
    "Segoe UI Emoji",
];
/// UI font (bundled).
pub const UI_FAMILY: &str = "Geist";
/// Mono size, px.
pub const MONO_SIZE: f32 = 13.5;
/// Padding around a terminal grid, px.
pub const TERMINAL_PADDING: f32 = 12.0;
/// UI type: names and body, second lines, group headers (rank by weight, one family).
pub const TEXT_BODY: f32 = 13.0;
pub const TEXT_SMALL: f32 = 12.0;
pub const TEXT_LABEL: f32 = 11.0;
/// Radii, px: rows, chips and inputs; cards; overlays.
pub const RADIUS_SM: f32 = 8.0;
pub const RADIUS_MD: f32 = 12.0;
pub const RADIUS_LG: f32 = 14.0;
/// Gap between cards and around the window edge (4 px rhythm).
pub const GAP: f32 = 8.0;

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

fn tinted(color: Tinted) -> Hsla {
    hsla(color.color, color.alpha)
}

/// The active look: mode, glass, reduced motion, and the derived GPUI colours.
#[derive(Clone, Debug)]
pub struct Look {
    pub mode: Mode,
    pub glass: Glass,
    /// Animation effects off (the tracking arc stands still).
    pub reduced_motion: bool,
    pub tokens: Tokens,
    pub text: Hsla,
    pub muted: Hsla,
    pub faint: Hsla,
    pub red_light: Hsla,
    pub done: Hsla,
    pub error: Hsla,
    pub edge_outer: Hsla,
    pub edge_inner: Hsla,
    pub catch_light: Hsla,
    /// Hairline divider inside cards: text at 7 %.
    pub divider: Hsla,
    /// Hover / selection fill: text at 7 %.
    pub hover: Hsla,
    /// Dimmest name colour recency reaches.
    floor: Rgb,
}

impl Global for Look {}

impl Look {
    #[must_use]
    pub fn new(mode: Mode, glass: Glass, reduced_motion: bool) -> Self {
        let tokens = mode.tokens();
        Self {
            mode,
            glass,
            reduced_motion,
            tokens,
            text: hsla(tokens.text, 1.0),
            muted: hsla(tokens.muted, 1.0),
            faint: hsla(tokens.faint, 1.0),
            red_light: hsla(tokens.red_light, 1.0),
            done: hsla(tokens.done, 1.0),
            error: hsla(tokens.error, 1.0),
            edge_outer: tinted(tokens.edge_outer),
            edge_inner: tinted(tokens.edge_inner),
            catch_light: tinted(tokens.catch_light),
            divider: hsla(tokens.text, 0.07),
            hover: hsla(tokens.text, 0.07),
            floor: recency_floor(mode),
        }
    }

    /// The active look.
    #[must_use]
    pub fn get(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    /// The tint of `surface` at its glass level.
    #[must_use]
    pub fn fill(&self, surface: Surface) -> Hsla {
        hsla(surface.tint(&self.tokens), self.glass.level(surface))
    }

    /// The active tab chip.
    #[must_use]
    pub fn chip(&self) -> Hsla {
        hsla(self.tokens.raised, self.glass.chip())
    }

    /// Terminal layer opacity (the slider value, or opaque when solid).
    #[must_use]
    pub fn content_opacity(&self) -> f32 {
        self.glass.level(Surface::Content)
    }

    /// The inner catch-light: a 1 px inset hairline.
    #[must_use]
    pub fn catch_light_edge(&self) -> BoxShadow {
        BoxShadow {
            color: self.edge_inner,
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: true,
        }
    }

    /// A glass card on `surface`: tint, outer hairline, inner catch-light, 12 px radius.
    #[must_use]
    pub fn card(&self, surface: Surface) -> Div {
        div()
            .rounded(px(RADIUS_MD))
            .bg(self.fill(surface))
            .border_1()
            .border_color(self.edge_outer)
            .shadow(vec![self.catch_light_edge()])
    }

    /// Overlays (palette, dialogs): catch-light plus a two-layer shadow that deepens with height.
    #[must_use]
    pub fn overlay_shadow(&self) -> Vec<BoxShadow> {
        let black = |a| hsla(Rgb(0, 0, 0), a);
        vec![
            self.catch_light_edge(),
            BoxShadow {
                color: black(0.35),
                offset: point(px(0.), px(18.)),
                blur_radius: px(36.),
                spread_radius: px(0.),
                inset: false,
            },
            BoxShadow {
                color: black(0.25),
                offset: point(px(0.), px(2.)),
                blur_radius: px(6.),
                spread_radius: px(0.),
                inset: false,
            },
        ]
    }

    /// Name colour for a recency weight (brightness is recency, research R8).
    #[must_use]
    pub fn name_color(&self, weight: f64) -> Hsla {
        hsla(
            crate::roster::recency_color(self.tokens.text, self.floor, weight),
            1.0,
        )
    }

    /// The window background appearance for this look.
    #[must_use]
    pub fn window_background(&self) -> WindowBackgroundAppearance {
        if self.glass.solid() {
            WindowBackgroundAppearance::Opaque
        } else {
            WindowBackgroundAppearance::Blurred
        }
    }

    /// The terminal colours of this mode.
    #[must_use]
    pub fn terminal_colors(&self) -> crate::terminal::TerminalColors {
        crate::palette::terminal_colors(self.mode)
    }
}

/// A gpui-kit dialog on overlay glass (97 %), with the card hairline and the overlay radius.
/// The component theme's background is transparent so the Root surface shows the glass;
/// dialogs therefore set their own fill.
#[must_use]
pub fn overlay_dialog(
    dialog: gpui_kit::component::dialog::Dialog,
    cx: &App,
) -> gpui_kit::component::dialog::Dialog {
    let look = Look::get(cx);
    dialog
        .bg(look.fill(Surface::Overlay))
        .border_color(look.edge_outer)
        .rounded(px(RADIUS_LG))
}

/// The OS appearance as a mode.
#[must_use]
pub fn mode_for(appearance: WindowAppearance) -> Mode {
    match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => Mode::Dark,
        WindowAppearance::Light | WindowAppearance::VibrantLight => Mode::Light,
    }
}

/// Installs `look` as the global and pushes it into the gpui-kit component theme (research
/// R17), so dock, buttons, inputs, sliders, dialogs and notifications share it.
pub fn install(look: Look, window: &mut Window, cx: &mut App) {
    use gpui_kit::component::{Theme, ThemeMode};
    let mode = match look.mode {
        Mode::Dark => ThemeMode::Dark,
        Mode::Light => ThemeMode::Light,
    };
    Theme::change(mode, Some(window), cx);
    let clear = gpui_kit::transparent_black();
    let text = look.text;
    let on_text = match look.mode {
        Mode::Dark => hsla(look.tokens.ink, 1.0),
        Mode::Light => hsla(look.tokens.raised, 1.0),
    };
    let overlay = look.fill(Surface::Overlay);
    Theme::update(cx, |theme| {
        // The Root surface and dock groups must not paint over the glass.
        theme.background = clear;
        theme.foreground = text;
        theme.muted = text.opacity(0.06);
        theme.muted_foreground = look.muted;
        theme.border = text.opacity(0.12);
        theme.input = text.opacity(0.14);
        theme.title_bar = clear;
        theme.title_bar_border = clear;
        theme.tab_bar = clear;
        theme.tab = clear;
        theme.tab_active = look.chip();
        theme.tab_foreground = look.muted;
        theme.tab_active_foreground = text;
        theme.popover = overlay;
        theme.popover_foreground = text;
        theme.accent = look.hover;
        theme.accent_foreground = text;
        theme.list_hover = look.hover;
        // A dragged card's drop zone and tab target: a quiet text tint, no accent hue.
        theme.drop_target = text.opacity(0.10);
        theme.drag_border = text;
        theme.list_active = text.opacity(0.10);
        theme.list_active_border = clear;
        theme.primary = text;
        theme.primary_hover = text.opacity(0.9);
        theme.primary_active = text.opacity(0.8);
        theme.primary_foreground = on_text;
        theme.button_primary = text;
        theme.button_primary_hover = text.opacity(0.9);
        theme.button_primary_active = text.opacity(0.8);
        theme.button_primary_foreground = on_text;
        theme.secondary = text.opacity(0.08);
        theme.secondary_hover = text.opacity(0.12);
        theme.secondary_active = text.opacity(0.16);
        theme.secondary_foreground = text;
        theme.ring = text;
        theme.caret = text;
        theme.selection = text.opacity(0.22);
        theme.overlay = hsla(Rgb(0, 0, 0), 0.28);
        theme.slider_bar = text;
        theme.slider_thumb = text;
        theme.scrollbar = clear;
        theme.scrollbar_thumb = text.opacity(0.18);
        theme.scrollbar_thumb_hover = text.opacity(0.28);
        theme.danger = look.error;
        // Spec 017: added lines in diffs use the ANSI green (removed lines use danger = error);
        // `warning` (warm) is never passed to `Diff`.
        theme.success = hsla(crate::palette::ansi16(look.mode)[2], 1.0);
        theme.font_family = UI_FAMILY.into();
        theme.mono_font_family = MONO_FAMILY.into();
        theme.radius = px(RADIUS_SM);
        theme.radius_lg = px(RADIUS_MD);
        theme.highlight_theme = std::sync::Arc::new(highlight_theme(&look, &theme.highlight_theme));
    });
    cx.set_global(look);
    cx.refresh_windows();
}

/// The editor's syntax colours from the terminal ANSI-16 palette (spec 016 research R11: already
/// ≥ 4.5:1 on the content surface, apart from the status colours) and its diagnostic underlines
/// from existing tokens: error = error, warning = text, info and hint = muted.
fn highlight_theme(
    look: &Look,
    base: &gpui_kit::component::highlighter::HighlightTheme,
) -> gpui_kit::component::highlighter::HighlightTheme {
    let a = crate::palette::ansi16(look.mode);
    let hex = |c: Rgb| format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2);
    let hsla_hex = |h: Hsla| {
        let c = Rgba::from(h);
        let b = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
        format!("#{:02x}{:02x}{:02x}{:02x}", b(c.r), b(c.g), b(c.b), b(c.a))
    };
    let color = |c: Rgb| serde_json::json!({ "color": hex(c) });
    let (red, green, yellow, blue, magenta, cyan) = (a[1], a[2], a[3], a[4], a[5], a[6]);
    let comment = serde_json::json!({ "color": hsla_hex(look.muted), "font_style": "italic" });
    let punctuation = serde_json::json!({ "color": hsla_hex(look.muted) });
    let syntax = serde_json::json!({
        "keyword": color(magenta),
        "preproc": color(magenta),
        "label": color(magenta),
        "string": color(green),
        "string.special": color(green),
        "string.escape": color(cyan),
        "string.regex": color(cyan),
        "number": color(yellow),
        "boolean": color(yellow),
        "constant": color(yellow),
        "comment": comment,
        "comment_doc": comment,
        "type": color(cyan),
        "enum": color(cyan),
        "constructor": color(cyan),
        "attribute": color(cyan),
        "function": color(blue),
        "tag": color(blue),
        "title": color(blue),
        "link_uri": color(blue),
        "variable.special": color(red),
        "punctuation": punctuation,
        "punctuation.bracket": punctuation,
        "punctuation.delimiter": punctuation,
        "operator": punctuation,
    });
    let status = serde_json::json!({
        "error": hsla_hex(look.error),
        "warning": hsla_hex(look.text),
        "info": hsla_hex(look.muted),
        "hint": hsla_hex(look.muted),
    });
    let mut theme = base.clone();
    if let Ok(s) = serde_json::from_value(syntax) {
        theme.style.syntax = s;
    }
    if let Ok(s) = serde_json::from_value(status) {
        theme.style.status = s;
    }
    theme
}
