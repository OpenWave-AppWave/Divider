//! Desktop settings file (research R15): the glass opacity slider, persisted across runs.
//!
//! `%APPDATA%\Divider\desktop.json` on Windows, `$XDG_CONFIG_HOME/divider/desktop.json` (else
//! `~/.config/divider/desktop.json`) elsewhere. A missing or unreadable file means the defaults.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::glass::{TERMINAL_DEFAULT, TERMINAL_MAX, TERMINAL_MIN};

/// What the file holds.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// Terminal layer opacity in percent (70–100).
    #[serde(default = "default_opacity")]
    pub terminal_opacity: u8,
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
        settings
    }

    /// The terminal level as a fraction.
    #[must_use]
    pub fn terminal_level(self) -> f32 {
        f32::from(self.terminal_opacity) / 100.0
    }

    /// Settings with the terminal level `level` (clamped).
    #[must_use]
    pub fn with_terminal_level(self, level: f32) -> Self {
        Self {
            terminal_opacity: percent(level.clamp(TERMINAL_MIN, TERMINAL_MAX)),
        }
    }

    /// Reads the file at `path`.
    #[must_use]
    pub fn load_from(path: &Path) -> Self {
        std::fs::read_to_string(path).map_or_else(|_| Self::default(), |t| Self::parse(&t))
    }

    /// Writes the file at `path`, creating its directory.
    pub fn save_to(self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(&self).map_err(std::io::Error::other)?;
        std::fs::write(path, text)
    }

    /// Reads the user's settings file.
    #[must_use]
    pub fn load() -> Self {
        path().map_or_else(Self::default, |p| Self::load_from(&p))
    }

    /// Writes the user's settings file.
    pub fn save(self) -> std::io::Result<()> {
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
