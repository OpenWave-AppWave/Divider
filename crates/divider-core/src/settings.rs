//! The owner's optional `$XDG_CONFIG_HOME/divider/settings.toml`:
//! `[status] claude_hooks` (spec 003), `[helpers] reports` (spec 004) and
//! `[vault] idle_lock_minutes` (spec 010, read by the TUI) and `[update]
//! source`, `channel` (spec 013, read by `divider update` and the TUI) and
//! `[usage] claude_statusline` (spec 014).
//! Read when a session starts; an unreadable or malformed file is logged and
//! counts as the defaults (everything on, 15 minutes).

use serde::Deserialize;

#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    pub status: StatusSettings,
    pub helpers: HelperSettings,
    pub vault: VaultSettings,
    pub update: UpdateSettings,
    pub usage: UsageSettings,
}

/// `[usage]` (spec 014 contracts/claude-statusline.md).
#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UsageSettings {
    /// Put Divider's status line command in front of the owner's in new
    /// Claude Code sessions.
    pub claude_statusline: bool,
}

impl Default for UsageSettings {
    fn default() -> Self {
        Self {
            claude_statusline: true,
        }
    }
}

/// `[update]`: where `divider update` reads releases (spec 013 cli.md).
#[derive(Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UpdateSettings {
    /// A folder, `file://` or `http(s)://` address; none by default.
    pub source: Option<String>,
    pub channel: divider_proto::version::Channel,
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

/// `settings.toml`'s path.
pub fn path() -> Option<std::path::PathBuf> {
    crate::config_dir().map(|d| d.join("settings.toml"))
}

/// The settings, or the parse error naming the file and key (an owner
/// command reports it instead of falling back to the defaults).
pub fn load_checked() -> Result<Settings, String> {
    let Some(path) = path() else {
        return Ok(Settings::default());
    };
    match std::fs::read_to_string(&path) {
        Err(_) => Ok(Settings::default()),
        Ok(text) => parse(&text).map_err(|e| format!("{}: {e}", path.display())),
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

    #[test]
    fn update_table() {
        use divider_proto::version::Channel;
        let d = parse("").unwrap();
        assert_eq!((d.update.source, d.update.channel), (None, Channel::Stable));
        let s =
            parse("[update]\nsource = \"/srv/feed\"\nchannel = \"preview\"\nother = 1\n").unwrap();
        assert_eq!(s.update.source.as_deref(), Some("/srv/feed"));
        assert_eq!(s.update.channel, Channel::Preview);
        let e = parse("[update]\nsource = 3\n").unwrap_err().to_string();
        assert!(e.contains("source"), "{e}");
        let e = parse("[update]\nchannel = \"nightly\"\n")
            .unwrap_err()
            .to_string();
        assert!(e.contains("channel") || e.contains("nightly"), "{e}");
    }

    #[test]
    fn usage_table() {
        assert!(parse("").unwrap().usage.claude_statusline);
        assert!(parse("[usage]\n").unwrap().usage.claude_statusline);
        let s = parse("[usage]\nclaude_statusline = false\n").unwrap();
        assert!(!s.usage.claude_statusline && s.status.claude_hooks);
        // A malformed file counts as the defaults in `load`.
        assert!(parse("[usage]\nclaude_statusline = \"off\"\n").is_err());
    }
}
