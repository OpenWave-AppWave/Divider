//! The owner's optional `$XDG_CONFIG_HOME/divider/settings.toml`:
//! `[status] claude_hooks` (spec 003), `[helpers] reports` (spec 004) and
//! `[vault] idle_lock_minutes` (spec 010, read by the TUI) and `[update]
//! source`, `channel` (spec 013, read by `divider update` and the TUI),
//! `[usage] claude_statusline` (spec 014) and `[lsp]` (spec 016 language
//! servers).
//! Read when a session starts; an unreadable or malformed file is logged and
//! counts as the defaults (everything on, 15 minutes).

use std::collections::BTreeMap;

use serde::Deserialize;

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub status: StatusSettings,
    pub helpers: HelperSettings,
    pub vault: VaultSettings,
    pub update: UpdateSettings,
    pub usage: UsageSettings,
    pub lsp: LspSettings,
    pub history: HistorySettings,
}

/// `[history]` (spec 019 data-model.md HistorySettings). Out-of-range
/// numbers fall back to the default (and are logged).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct HistorySettings {
    /// Record sessions' text (off: nothing is recorded; history stays).
    pub record: bool,
    /// Index Claude Code / Codex / omp transcripts.
    pub transcripts: bool,
    /// Retention in days, 1-365.
    pub days: u32,
    /// Journals and index together, GB, 0.1-100.
    pub max_gb: f64,
}

impl Default for HistorySettings {
    fn default() -> Self {
        Self {
            record: true,
            transcripts: true,
            days: 30,
            max_gb: 2.0,
        }
    }
}

impl HistorySettings {
    fn normalize(&mut self) {
        let d = HistorySettings::default();
        if !(1..=365).contains(&self.days) {
            crate::log!(
                "settings: [history] days = {} is out of range (1-365); using {}",
                self.days,
                d.days
            );
            self.days = d.days;
        }
        if !(0.1..=100.0).contains(&self.max_gb) {
            crate::log!(
                "settings: [history] max_gb = {} is out of range (0.1-100); using {}",
                self.max_gb,
                d.max_gb
            );
            self.max_gb = d.max_gb;
        }
    }

    /// The limit in bytes.
    pub fn limit_bytes(&self) -> u64 {
        (self.max_gb * 1e9) as u64
    }

    /// One session's share: a quarter of the limit.
    pub fn session_cap(&self) -> u64 {
        self.limit_bytes() / 4
    }
}

/// `[lsp]` (spec 016 research R10). Numbers out of range are clamped (and
/// logged); added servers without `command` and `languages` are ignored
/// (and logged).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct LspSettings {
    pub enabled: bool,
    /// 1–1440.
    pub idle_minutes: i64,
    /// 1–32.
    pub max_servers: i64,
    /// Built-in names override; new names add servers.
    pub servers: BTreeMap<String, ServerOverride>,
}

impl Default for LspSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            idle_minutes: divider_proto::lsp::IDLE_DEFAULT_MINUTES.into(),
            max_servers: divider_proto::lsp::MAX_SERVERS_DEFAULT.into(),
            servers: BTreeMap::new(),
        }
    }
}

/// `[lsp.servers.<name>]`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct ServerOverride {
    pub command: Option<Vec<String>>,
    pub languages: Vec<String>,
    pub markers: Option<Vec<String>>,
    pub enabled: bool,
    /// `initializationOptions`.
    pub init_options: Option<toml::Value>,
    /// Answers to `workspace/configuration`.
    pub settings: Option<toml::Value>,
}

impl Default for ServerOverride {
    fn default() -> Self {
        Self {
            command: None,
            languages: Vec::new(),
            markers: None,
            enabled: true,
            init_options: None,
            settings: None,
        }
    }
}

impl LspSettings {
    /// Clamps numbers and drops added servers that cannot work, logging each.
    fn normalize(&mut self) {
        for (name, value, max) in [
            ("idle_minutes", &mut self.idle_minutes, 1440),
            ("max_servers", &mut self.max_servers, 32),
        ] {
            let clamped = (*value).clamp(1, max);
            if clamped != *value {
                crate::log!("settings: [lsp] {name} = {value} is out of range; using {clamped}");
                *value = clamped;
            }
        }
        self.servers.retain(|name, s| {
            let builtin = divider_proto::lsp::languages::builtin(name).is_some();
            let command_ok = match &s.command {
                Some(c) => !c.is_empty(),
                None => builtin,
            };
            let ok = command_ok && (builtin || !s.languages.is_empty());
            if !ok {
                crate::log!(
                    "settings: [lsp.servers.{name}] needs `command` and `languages`; ignored"
                );
            }
            ok
        });
    }
}

/// A TOML value as JSON (for `initializationOptions` and configuration).
pub fn toml_to_json(v: &toml::Value) -> serde_json::Value {
    serde_json::to_value(v).unwrap_or(serde_json::Value::Null)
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

/// `[update]`: where `divider update` reads releases (spec 013 cli.md,
/// spec 023: absent `source` = GitHub, `channel` defaults to the build's).
#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct UpdateSettings {
    /// `github`, a folder, `file://` or `http(s)://` address; absent = GitHub.
    pub source: Option<String>,
    pub channel: divider_proto::version::Channel,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self {
            source: None,
            channel: divider_proto::version::default_channel(),
        }
    }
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
    let mut s: Settings = toml::from_str(text)?;
    s.lsp.normalize();
    s.history.normalize();
    Ok(s)
}

/// The `[lsp]` table of the settings file at `path` (defaults when it is
/// missing; logged and defaults when malformed).
pub fn load_lsp(path: Option<&std::path::Path>) -> LspSettings {
    let Some(path) = path else {
        return LspSettings::default();
    };
    match std::fs::read_to_string(path) {
        Err(_) => LspSettings::default(),
        Ok(text) => parse(&text).map(|s| s.lsp).unwrap_or_else(|e| {
            crate::log!("{} ignored: {e}", path.display());
            LspSettings::default()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_bounds() {
        let s = parse("").unwrap().history;
        assert_eq!(s, HistorySettings::default());
        let s = parse("[history]\nrecord = false\ndays = 7\nmax_gb = 0.5\n")
            .unwrap()
            .history;
        assert!(!s.record && s.transcripts);
        assert_eq!(
            (s.days, s.limit_bytes(), s.session_cap()),
            (7, 500_000_000, 125_000_000)
        );
        let s = parse("[history]\ndays = 0\nmax_gb = 1000\n")
            .unwrap()
            .history;
        assert_eq!((s.days, s.max_gb), (30, 2.0));
    }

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
        let build = divider_proto::version::default_channel();
        assert_eq!((d.update.source, d.update.channel), (None, build));
        let d = parse("[update]\nsource = \"github\"\n").unwrap();
        assert_eq!(
            (d.update.source.as_deref(), d.update.channel),
            (Some("github"), build)
        );
        let d = parse("[update]\nchannel = \"stable\"\n").unwrap();
        assert_eq!(d.update.channel, Channel::Stable);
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

    #[test]
    fn lsp_table() {
        let d = parse("").unwrap().lsp;
        assert_eq!(d, LspSettings::default());
        assert!(d.enabled && d.idle_minutes == 10 && d.max_servers == 8);
        let s = parse(
            r#"
[lsp]
enabled = false
idle_minutes = 0
max_servers = 99

[lsp.servers.pyright-langserver]
markers = ["pyproject.toml"]
settings = { python = { analysis = { typeCheckingMode = "basic" } } }

[lsp.servers.mine]
command = ["my-ls", "--stdio"]
languages = ["python"]

[lsp.servers.broken]
command = ["x"]

[lsp.servers.rust-analyzer]
enabled = false
"#,
        )
        .unwrap()
        .lsp;
        assert!(!s.enabled);
        assert_eq!((s.idle_minutes, s.max_servers), (1, 32), "clamped");
        assert_eq!(
            s.servers.keys().collect::<Vec<_>>(),
            ["mine", "pyright-langserver", "rust-analyzer"],
            "a new server without languages is ignored"
        );
        let py = &s.servers["pyright-langserver"];
        assert_eq!(py.command, None);
        assert_eq!(
            py.markers.as_deref(),
            Some(&["pyproject.toml".to_owned()][..])
        );
        assert_eq!(
            toml_to_json(py.settings.as_ref().unwrap()),
            serde_json::json!({"python": {"analysis": {"typeCheckingMode": "basic"}}})
        );
        assert!(!s.servers["rust-analyzer"].enabled);
        assert!(s.servers["mine"].enabled);
        // A malformed file counts as the defaults.
        let dir = crate::fs::test_dir("settings-lsp");
        let f = dir.join("settings.toml");
        std::fs::write(&f, "[lsp]\nenabled = \"no\"\n").unwrap();
        assert_eq!(load_lsp(Some(&f)), LspSettings::default());
        assert_eq!(load_lsp(Some(&dir.join("missing"))), LspSettings::default());
        std::fs::write(&f, "[lsp]\nmax_servers = 2\n").unwrap();
        assert_eq!(load_lsp(Some(&f)).max_servers, 2);
    }
}
