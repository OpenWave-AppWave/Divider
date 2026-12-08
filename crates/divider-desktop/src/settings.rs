//! Desktop settings file (research R15): the glass opacity slider, persisted across runs, the
//! key vault's idle lock (spec 010 contracts/ui.md), image paste on Ctrl+V / Alt+V (spec 012),
//! automatic updates (spec 013 data-model.md "Desktop") and the sidebar card's width and
//! visibility.
//!
//! `%APPDATA%\Divider\desktop.json` on Windows, `$XDG_CONFIG_HOME/divider/desktop.json` (else
//! `~/.config/divider/desktop.json`) elsewhere. A missing or unreadable file means the defaults.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::glass::{TERMINAL_DEFAULT, TERMINAL_MAX, TERMINAL_MIN};

/// What the file holds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// Terminal layer opacity in percent (70–100).
    #[serde(default = "default_opacity")]
    pub terminal_opacity: u8,
    /// Minutes without a vault action before the unlocked vault is forgotten (1–1440).
    #[serde(default = "default_idle_lock")]
    pub vault_idle_lock_minutes: u32,
    /// Ctrl+V / Alt+V paste an image or copied files (no text) as an upload.
    #[serde(default = "default_true")]
    pub image_paste_keys: bool,
    /// Where and how the app looks for updates.
    #[serde(default)]
    pub updates: UpdateSettings,
    /// The sidebar card: width and visibility.
    #[serde(default)]
    pub sidebar: SidebarSettings,
    /// The explorer card (spec 015).
    #[serde(default)]
    pub explorer: ExplorerSettings,
    /// The editor (spec 016).
    #[serde(default)]
    pub editor: EditorSettings,
    /// Agent changes (spec 017).
    #[serde(default)]
    pub changes: ChangesSettings,
    /// Forward ports that sessions open or print automatically (spec 018).
    #[serde(default = "default_true")]
    pub ports_auto_forward: bool,
    /// File previews (spec 022).
    #[serde(default)]
    pub preview: PreviewSettings,
    /// The quake window's key and the programs that keep it (spec 021).
    #[serde(default)]
    pub quake: QuakeSettings,
}

/// `sidebar`: the card's width (dragged) and whether it shows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidebarSettings {
    #[serde(default = "default_true")]
    pub visible: bool,
    /// Card width in pixels (240–480).
    #[serde(default = "default_sidebar_width")]
    pub width: u16,
}

pub const SIDEBAR_WIDTH_MIN: u16 = 240;
pub const SIDEBAR_WIDTH_MAX: u16 = 480;

/// The approved mock's width.
fn default_sidebar_width() -> u16 {
    300
}

impl Default for SidebarSettings {
    fn default() -> Self {
        Self {
            visible: true,
            width: default_sidebar_width(),
        }
    }
}

/// `quake` (spec 021 data-model.md QuakeSettings): read once at start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuakeSettings {
    /// GPUI keystroke syntax.
    #[serde(default = "default_quake_hotkey")]
    pub hotkey: String,
    /// Program file names that keep the key while in the foreground (case-insensitive).
    #[serde(default = "default_pass_through")]
    pub pass_through: Vec<String>,
}

/// Entries kept in `quake.pass_through`.
pub const PASS_THROUGH_MAX: usize = 32;

fn default_quake_hotkey() -> String {
    crate::windowing::quake::DEFAULT_HOTKEY.to_owned()
}

/// Only VS Code (owner, spec 021 round 12 follow-up).
fn default_pass_through() -> Vec<String> {
    vec!["Code.exe".to_owned()]
}

impl Default for QuakeSettings {
    fn default() -> Self {
        Self {
            hotkey: default_quake_hotkey(),
            pass_through: default_pass_through(),
        }
    }
}

/// `changes` (spec 017 data-model.md "Settings").
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangesSettings {
    /// How diff cards show a file.
    #[serde(default)]
    pub diff_mode: DiffMode,
}

/// `changes.diff_mode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiffMode {
    #[default]
    Unified,
    Split,
}

/// `preview` (spec 022 data-model.md "Settings").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewSettings {
    /// Markdown opens with its preview beside the editor (Ctrl+K V).
    #[serde(default = "default_true")]
    pub markdown_side: bool,
    /// The view HTML files open in.
    #[serde(default)]
    pub html_view: HtmlView,
}

impl Default for PreviewSettings {
    fn default() -> Self {
        Self {
            markdown_side: true,
            html_view: HtmlView::Page,
        }
    }
}

/// `preview.html_view`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HtmlView {
    #[default]
    Page,
    Code,
}

/// `editor` (spec 016 data-model.md "Settings").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EditorSettings {
    /// Format with the language server before saving.
    #[serde(default)]
    pub format_on_save: bool,
    /// Wrap long lines (Alt+Z).
    #[serde(default)]
    pub soft_wrap: bool,
    /// Tabs per editor card before the least recently used close (spec 024 FR-006); 0 = off.
    #[serde(default = "default_tab_limit")]
    pub tab_limit: u8,
}

impl Default for EditorSettings {
    fn default() -> Self {
        Self {
            format_on_save: false,
            soft_wrap: false,
            tab_limit: default_tab_limit(),
        }
    }
}

impl EditorSettings {
    /// The tab limit in force: 0 = off, at most a card's persisted file count.
    #[must_use]
    pub fn tab_limit(&self) -> usize {
        usize::from(self.tab_limit).min(crate::windowing::layout::MAX_FILES)
    }
}

fn default_tab_limit() -> u8 {
    12
}

/// `explorer` (spec 015 data-model.md "Settings").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplorerSettings {
    #[serde(default = "default_true")]
    pub visible: bool,
    /// Card width in pixels (200–480).
    #[serde(default = "default_explorer_width")]
    pub width: u16,
    /// Recently opened roots per host, newest first (≤ 10 each).
    #[serde(default)]
    pub recent_roots: std::collections::BTreeMap<String, Vec<String>>,
}

pub const EXPLORER_WIDTH_MIN: u16 = 200;
pub const EXPLORER_WIDTH_MAX: u16 = 480;
const RECENT_ROOTS: usize = 10;

fn default_explorer_width() -> u16 {
    280
}

impl Default for ExplorerSettings {
    fn default() -> Self {
        Self {
            visible: true,
            width: default_explorer_width(),
            recent_roots: Default::default(),
        }
    }
}

impl ExplorerSettings {
    /// Puts `root` first in `host`'s recent roots (≤ 10).
    pub fn remember_root(&mut self, host: &str, root: &str) {
        let list = self.recent_roots.entry(host.to_owned()).or_default();
        list.retain(|r| r != root);
        list.insert(0, root.to_owned());
        list.truncate(RECENT_ROOTS);
    }
}

/// `updates` (spec 013; spec 023: an absent or empty source is GitHub, the
/// channel defaults to the build's).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateSettings {
    /// A folder, `file://` or `http(s)://` address of the release folder;
    /// absent = GitHub (saved that way so older versions read "no source").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default = "divider_client::version::default_channel")]
    pub channel: divider_client::update::Channel,
    /// Check at start and every 6 hours.
    #[serde(default = "default_true")]
    pub auto_check: bool,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            source: None,
            channel: divider_client::version::default_channel(),
            auto_check: true,
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_idle_lock() -> u32 {
    crate::vault_flow::DEFAULT_IDLE_LOCK_MINUTES
}

fn default_opacity() -> u8 {
    percent(TERMINAL_DEFAULT)
}

fn percent(level: f32) -> u8 {
    // Levels are within 0.70..=1.00, so the percent fits a u8.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let value = (level * 100.0).round() as u8;
    value
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            terminal_opacity: default_opacity(),
            vault_idle_lock_minutes: default_idle_lock(),
            image_paste_keys: true,
            updates: UpdateSettings::default(),
            sidebar: SidebarSettings::default(),
            explorer: ExplorerSettings::default(),
            editor: EditorSettings::default(),
            changes: ChangesSettings::default(),
            ports_auto_forward: true,
            preview: PreviewSettings::default(),
            quake: QuakeSettings::default(),
        }
    }
}

impl Settings {
    /// Parses `text`; anything unreadable gives the defaults, values are clamped to the range.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut settings: Self = serde_json::from_str(text).unwrap_or_default();
        settings.terminal_opacity = settings
            .terminal_opacity
            .clamp(percent(TERMINAL_MIN), percent(TERMINAL_MAX));
        settings.vault_idle_lock_minutes = settings.vault_idle_lock_minutes.clamp(1, 1440);
        settings.explorer.width = settings
            .explorer
            .width
            .clamp(EXPLORER_WIDTH_MIN, EXPLORER_WIDTH_MAX);
        settings.sidebar.width = settings
            .sidebar
            .width
            .clamp(SIDEBAR_WIDTH_MIN, SIDEBAR_WIDTH_MAX);
        let pass = &mut settings.quake.pass_through;
        pass.iter_mut().for_each(|p| *p = p.trim().to_owned());
        pass.retain(|p| !p.is_empty());
        pass.truncate(PASS_THROUGH_MAX);
        settings
    }

    /// The terminal level as a fraction.
    #[must_use]
    pub fn terminal_level(&self) -> f32 {
        f32::from(self.terminal_opacity) / 100.0
    }

    /// Settings with the terminal level `level` (clamped).
    #[must_use]
    pub fn with_terminal_level(self, level: f32) -> Self {
        Self {
            terminal_opacity: percent(level.clamp(TERMINAL_MIN, TERMINAL_MAX)),
            ..self
        }
    }

    /// Reads the file at `path`.
    #[must_use]
    pub fn load_from(path: &Path) -> Self {
        std::fs::read_to_string(path).map_or_else(|_| Self::default(), |t| Self::parse(&t))
    }

    /// Writes the file at `path`, creating its directory.
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(path, text)
    }

    /// Reads the user's settings file.
    #[must_use]
    pub fn load() -> Self {
        path().map_or_else(Self::default, |p| Self::load_from(&p))
    }

    /// Writes the user's settings file.
    pub fn save(&self) -> std::io::Result<()> {
        match path() {
            Some(path) => self.save_to(&path),
            None => Err(std::io::Error::other("no settings directory")),
        }
    }
}

/// The settings file of this user, if a configuration directory is known.
#[must_use]
pub fn path() -> Option<PathBuf> {
    let env = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let dir = if cfg!(windows) {
        env("APPDATA")?.join("Divider")
    } else {
        env("XDG_CONFIG_HOME")
            .or_else(|| env("HOME").map(|h| h.join(".config")))?
            .join("divider")
    };
    Some(dir.join("desktop.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quake_defaults_and_limits() {
        let s = Settings::parse("{}");
        assert_eq!(s.quake.hotkey, "ctrl-`");
        assert_eq!(s.quake.pass_through, vec!["Code.exe".to_owned()]);
        let many: Vec<String> = (0..40).map(|i| format!("\"p{i}.exe\"")).collect();
        let text = format!(
            r#"{{"quake": {{"hotkey": "win-`", "pass_through": ["", "  ", {}]}}}}"#,
            many.join(",")
        );
        let s = Settings::parse(&text);
        assert_eq!(s.quake.hotkey, "win-`");
        assert_eq!(s.quake.pass_through.len(), PASS_THROUGH_MAX);
        assert_eq!(s.quake.pass_through[0], "p0.exe");
    }

    #[test]
    fn preview_defaults_and_round_trip() {
        let s = Settings::parse(r#"{"terminal_opacity": 80}"#);
        assert!(s.preview.markdown_side);
        assert_eq!(s.preview.html_view, HtmlView::Page);
        let s = Settings::parse(r#"{"preview": {"html_view": "code"}}"#);
        assert!(s.preview.markdown_side);
        assert_eq!(s.preview.html_view, HtmlView::Code);
        let mut t = Settings::default();
        t.preview.markdown_side = false;
        let back = Settings::parse(&serde_json::to_string(&t).unwrap());
        assert_eq!(back.preview, t.preview);
    }

    #[test]
    fn editor_settings_default_and_round_trip() {
        let old = Settings::parse(r#"{"terminal_opacity": 80, "explorer": {"visible": false}}"#);
        assert_eq!(old.editor, EditorSettings::default());
        assert!(!old.editor.format_on_save && !old.editor.soft_wrap);
        assert_eq!(old.editor.tab_limit(), 12, "absent: the default limit");
        let limited = Settings::parse(r#"{"editor": {"tab_limit": 200}}"#);
        assert_eq!(limited.editor.tab_limit(), 64, "clamped");
        let off = Settings::parse(r#"{"editor": {"tab_limit": 0}}"#);
        assert_eq!(off.editor.tab_limit(), 0);
        let mut s = old.clone();
        s.editor.soft_wrap = true;
        let back = Settings::parse(&serde_json::to_string(&s).unwrap());
        assert_eq!(back, s);
        assert!(!back.explorer.visible, "other fields kept");
    }

    #[test]
    fn diff_mode_default_and_round_trip() {
        let old = Settings::parse(r#"{"editor": {"soft_wrap": true}}"#);
        assert_eq!(old.changes.diff_mode, DiffMode::Unified);
        let mut s = old.clone();
        s.changes.diff_mode = DiffMode::Split;
        let text = serde_json::to_string(&s).unwrap();
        assert!(text.contains(r#""diff_mode":"split""#));
        let back = Settings::parse(&text);
        assert_eq!(back, s);
        assert!(back.editor.soft_wrap, "other fields kept");
    }

    #[test]
    fn sidebar_settings_default_clamp_and_round_trip() {
        let old = Settings::parse(r#"{"explorer": {"width": 320}}"#);
        assert_eq!(old.sidebar, SidebarSettings::default());
        assert!(old.sidebar.visible && old.sidebar.width == 300);
        assert_eq!(
            Settings::parse(r#"{"sidebar": {"width": 9}}"#)
                .sidebar
                .width,
            SIDEBAR_WIDTH_MIN
        );
        let mut s = old.clone();
        s.sidebar = SidebarSettings {
            visible: false,
            width: 360,
        };
        let back = Settings::parse(&serde_json::to_string(&s).unwrap());
        assert_eq!(back, s);
        assert_eq!(back.explorer.width, 320, "other fields kept");
    }

    #[test]
    fn explorer_settings_default_clamp_and_round_trip() {
        let old = Settings::parse(r#"{"terminal_opacity": 80}"#);
        assert_eq!(old.explorer, ExplorerSettings::default());
        assert!(old.explorer.visible && old.explorer.width == 280);
        let wide = Settings::parse(r#"{"explorer": {"width": 2000}}"#);
        assert_eq!(wide.explorer.width, EXPLORER_WIDTH_MAX);
        let mut s = Settings::default();
        for i in 0..12 {
            s.explorer.remember_root("vps", &format!("/p{i}"));
        }
        s.explorer.remember_root("vps", "/p5");
        let roots = &s.explorer.recent_roots["vps"];
        assert_eq!((roots.len(), roots[0].as_str()), (10, "/p5"));
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(Settings::parse(&text), s);
    }

    #[test]
    fn idle_lock_defaults_clamps_and_survives_the_slider() {
        assert_eq!(Settings::parse("{}").vault_idle_lock_minutes, 15);
        assert_eq!(
            Settings::parse(r#"{"vault_idle_lock_minutes": 0}"#).vault_idle_lock_minutes,
            1
        );
        assert_eq!(
            Settings::parse(r#"{"vault_idle_lock_minutes": 30}"#)
                .with_terminal_level(0.9)
                .vault_idle_lock_minutes,
            30
        );
    }

    #[test]
    fn parse_clamps_and_defaults() {
        assert_eq!(Settings::parse("").terminal_opacity, 85);
        assert_eq!(Settings::parse("{}").terminal_opacity, 85);
        assert_eq!(Settings::parse("not json").terminal_opacity, 85);
        assert_eq!(
            Settings::parse(r#"{"terminal_opacity": 20}"#).terminal_opacity,
            70
        );
        assert_eq!(
            Settings::parse(r#"{"terminal_opacity": 250}"#).terminal_opacity,
            100
        );
        assert_eq!(
            Settings::parse(r#"{"terminal_opacity": 92}"#).terminal_opacity,
            92
        );
        assert!(
            (Settings::parse(r#"{"terminal_opacity": 92}"#).terminal_level() - 0.92).abs() < 1e-6
        );
        assert_eq!(
            Settings::default()
                .with_terminal_level(0.5)
                .terminal_opacity,
            70
        );
        assert_eq!(
            Settings::default()
                .with_terminal_level(0.934)
                .terminal_opacity,
            93
        );
    }

    #[test]
    fn image_paste_keys_default_on_and_round_trip_off() {
        // A file from before spec 012 has no field: on.
        assert!(Settings::parse(r#"{"terminal_opacity": 90}"#).image_paste_keys);
        let dir = std::env::temp_dir().join(format!("divider-settings-ip-{}", std::process::id()));
        let file = dir.join("desktop.json");
        let off = Settings {
            image_paste_keys: false,
            ..Settings::default()
        };
        off.save_to(&file).unwrap();
        assert!(!Settings::load_from(&file).image_paste_keys);
        assert!(
            !Settings::load_from(&file)
                .with_terminal_level(0.8)
                .image_paste_keys
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ports_auto_forward_default_on_and_round_trip_off() {
        // A file from before spec 018 has no field: on.
        assert!(Settings::parse(r#"{"terminal_opacity": 90}"#).ports_auto_forward);
        let off = Settings {
            ports_auto_forward: false,
            ..Settings::default()
        };
        let text = serde_json::to_string(&off).unwrap();
        assert_eq!(Settings::parse(&text), off);
    }

    #[test]
    fn updates_default_and_round_trip_keep_other_fields() {
        let d = Settings::parse(r#"{"terminal_opacity": 90}"#);
        assert_eq!(d.updates, UpdateSettings::default());
        assert!(d.updates.auto_check && d.updates.source.is_none());
        let dir = std::env::temp_dir().join(format!("divider-settings-up-{}", std::process::id()));
        let file = dir.join("desktop.json");
        let s = Settings {
            updates: UpdateSettings {
                source: Some("C:\\divider-feed".into()),
                channel: divider_client::update::Channel::Preview,
                auto_check: false,
            },
            ..Settings::default().with_terminal_level(0.9)
        };
        s.save_to(&file).unwrap();
        let back = Settings::load_from(&file);
        assert_eq!(back, s);
        assert_eq!(back.terminal_opacity, 90);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("\"preview\""), "{text}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn update_channel_defaults_to_the_build() {
        let d = Settings::parse(r#"{"updates": {"auto_check": true}}"#);
        assert_eq!(
            d.updates.channel,
            divider_client::version::default_channel()
        );
        let s = Settings::parse(r#"{"updates": {"channel": "stable", "source": ""}}"#);
        assert_eq!(s.updates.channel, divider_client::update::Channel::Stable);
        assert_eq!(
            divider_client::update::source_or_github(s.updates.source.as_deref()),
            Ok(divider_client::update::UpdateSource::GitHub)
        );
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = std::env::temp_dir().join(format!("divider-settings-{}", std::process::id()));
        let file = dir.join("nested").join("desktop.json");
        let settings = Settings::default().with_terminal_level(0.77);
        settings.save_to(&file).unwrap();
        assert_eq!(Settings::load_from(&file), settings);
        assert_eq!(
            Settings::load_from(&dir.join("missing.json")),
            Settings::default()
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
