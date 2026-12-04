//! The owner's optional `$XDG_CONFIG_HOME/divider/settings.toml`:
//! `[status] claude_hooks` (spec 003), `[helpers] reports` (spec 004) and
//! `[vault] idle_lock_minutes` (spec 010, read by the TUI).
//! Read when a session starts; an unreadable or malformed file is logged and
//! counts as the defaults (everything on, 15 minutes).

use serde::Deserialize;

#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    pub status: StatusSettings,
    pub helpers: HelperSettings,
    pub vault: VaultSettings,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct StatusSettings {
    /// Give Claude Code session-only status hooks.
    pub claude_hooks: bool,
}

impl Default for StatusSettings {
    fn default() -> Self {
        Self { claude_hooks: true }
    }
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct HelperSettings {
    /// Type helper reports into the parent agent's input.
    pub reports: bool,
}

impl Default for HelperSettings {
    fn default() -> Self {
        Self { reports: true }
    }
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct VaultSettings {
    /// Forget an unlocked vault after this many minutes without vault use.
    pub idle_lock_minutes: u64,
}

impl Default for VaultSettings {
    fn default() -> Self {
        Self {
            idle_lock_minutes: 15,
        }
    }
}

/// The current settings (defaults when the file is missing or bad).
pub fn load() -> Settings {
    let Some(path) = crate::config_dir().map(|d| d.join("settings.toml")) else {
        return Settings::default();
    };
    match std::fs::read_to_string(&path) {
        Err(_) => Settings::default(),
        Ok(text) => parse(&text).unwrap_or_else(|e| {
            crate::log!("{} ignored: {e}", path.display());
            Settings::default()
        }),
    }
}

fn parse(text: &str) -> Result<Settings, toml::de::Error> {
    toml::from_str(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_keys() {
        let all_on = parse("").unwrap();
        assert!(all_on.status.claude_hooks && all_on.helpers.reports);
        let s = parse("[helpers]\nreports = false\n").unwrap();
        assert!(s.status.claude_hooks && !s.helpers.reports);
        let s = parse("[status]\nclaude_hooks = false\n[other]\nx = 1\n").unwrap();
        assert!(!s.status.claude_hooks && s.helpers.reports);
        assert!(parse("[helpers]\nreports = \"no\"\n").is_err());
        assert_eq!(all_on.vault.idle_lock_minutes, 15);
        let s = parse("[vault]\nidle_lock_minutes = 5\n").unwrap();
        assert_eq!(s.vault.idle_lock_minutes, 5);
        assert!(s.status.claude_hooks && s.helpers.reports);
        assert!(parse("[vault]\nidle_lock_minutes = -1\n").is_err());
    }
}
