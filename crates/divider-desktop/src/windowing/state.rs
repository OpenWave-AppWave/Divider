//! `windows.json` (contracts/storage.md, data-model.md WindowsFile) and `windows.lock`: what every
//! window remembers, written atomically by the one process that holds the lock.

use std::fs::File;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::layout::LayoutNode;
use super::placement::Placement;
use crate::settings::{
    EXPLORER_WIDTH_MAX, EXPLORER_WIDTH_MIN, SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN,
};

/// The file format this build writes and reads.
pub const VERSION: u32 = 1;
/// Normal windows remembered.
pub const MAX_WINDOWS: usize = 16;
/// The quake window's height as a fraction of the work area.
pub const QUAKE_HEIGHT_MIN: f32 = 0.2;
pub const QUAKE_HEIGHT_MAX: f32 = 0.9;
pub const QUAKE_HEIGHT_DEFAULT: f32 = 0.5;
const SIDEBAR_DEFAULT: u16 = 300;
const EXPLORER_DEFAULT: u16 = 280;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowsFile {
    pub version: u32,
    /// Normal windows, front first.
    #[serde(default)]
    pub windows: Vec<WindowRecord>,
    #[serde(default)]
    pub quake: Option<QuakeRecord>,
}

impl Default for WindowsFile {
    fn default() -> Self {
        Self {
            version: VERSION,
            windows: Vec::new(),
            quake: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowRecord {
    pub id: u64,
    /// `None` only in the quake record.
    #[serde(default)]
    pub placement: Option<Placement>,
    #[serde(default)]
    pub focus_mode: bool,
    #[serde(default = "PanelSide::sidebar")]
    pub sidebar: PanelSide,
    #[serde(default)]
    pub explorer: ExplorerRecord,
    #[serde(default)]
    pub layout: Option<LayoutNode>,
    /// The focused card's depth-first index in `layout`.
    #[serde(default)]
    pub focused: Option<u32>,
}

impl WindowRecord {
    /// A fresh record with defaults (sidebar and explorer from `desktop.json`'s last values).
    #[must_use]
    pub fn new(id: u64) -> Self {
        Self {
            id,
            placement: None,
            focus_mode: false,
            sidebar: PanelSide::sidebar(),
            explorer: ExplorerRecord::default(),
            layout: None,
            focused: None,
        }
    }

    fn normalise(&mut self) {
        self.sidebar.width = clamp_width(
            self.sidebar.width,
            SIDEBAR_DEFAULT,
            SIDEBAR_WIDTH_MIN,
            SIDEBAR_WIDTH_MAX,
        );
        self.explorer.side.width = clamp_width(
            self.explorer.side.width,
            EXPLORER_DEFAULT,
            EXPLORER_WIDTH_MIN,
            EXPLORER_WIDTH_MAX,
        );
        if let Some(p) = &mut self.placement
            && !(p.size.w.is_finite() && p.size.h.is_finite() && p.monitor_bounds.is_valid())
        {
            self.placement = None;
        }
        if let Some(p) = &mut self.placement {
            p.size.w = p.size.w.max(1.);
            p.size.h = p.size.h.max(1.);
        }
        self.layout = self.layout.take().and_then(LayoutNode::load_rules);
        let leaves = self.layout.as_ref().map_or(0, LayoutNode::leaf_count);
        self.focused = match (self.focused, leaves) {
            (_, 0) => None,
            (Some(i), n) if (i as usize) < n => Some(i),
            _ => Some(0),
        };
    }
}

/// A width of 0 (missing) takes the default; anything else is clamped to the baseline's range.
fn clamp_width(width: u16, default: u16, min: u16, max: u16) -> u16 {
    if width == 0 {
        default
    } else {
        width.clamp(min, max)
    }
}

/// A side card: width and collapsed state (the baseline stores `visible`, the inverse).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelSide {
    #[serde(default)]
    pub width: u16,
    #[serde(default)]
    pub collapsed: bool,
}

impl PanelSide {
    #[must_use]
    pub fn sidebar() -> Self {
        Self {
            width: SIDEBAR_DEFAULT,
            collapsed: false,
        }
    }

    #[must_use]
    pub fn explorer() -> Self {
        Self {
            width: EXPLORER_DEFAULT,
            collapsed: false,
        }
    }
}

/// The explorer's view.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum ExplorerMode {
    #[default]
    Files,
    Problems,
    Changes,
}

impl From<String> for ExplorerMode {
    fn from(text: String) -> Self {
        match text.as_str() {
            "problems" => Self::Problems,
            "changes" => Self::Changes,
            _ => Self::Files,
        }
    }
}

impl From<ExplorerMode> for String {
    fn from(mode: ExplorerMode) -> Self {
        match mode {
            ExplorerMode::Files => "files",
            ExplorerMode::Problems => "problems",
            ExplorerMode::Changes => "changes",
        }
        .to_owned()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExplorerRecord {
    #[serde(default = "yes")]
    pub visible: bool,
    #[serde(default = "PanelSide::explorer")]
    pub side: PanelSide,
    /// `None` = follow the focused session.
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub mode: ExplorerMode,
}

fn yes() -> bool {
    true
}

impl Default for ExplorerRecord {
    fn default() -> Self {
        Self {
            visible: true,
            side: PanelSide::explorer(),
            host: None,
            root: None,
            mode: ExplorerMode::Files,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuakeRecord {
    #[serde(default = "quake_default")]
    pub height: f32,
    pub window: WindowRecord,
}

fn quake_default() -> f32 {
    QUAKE_HEIGHT_DEFAULT
}

/// A quake height within 20–90 % (non-finite → 50 %).
#[must_use]
pub fn clamp_quake_height(height: f32) -> f32 {
    if height.is_finite() {
        height.clamp(QUAKE_HEIGHT_MIN, QUAKE_HEIGHT_MAX)
    } else {
        QUAKE_HEIGHT_DEFAULT
    }
}

impl WindowsFile {
    /// Parses `text`; `None` when it is not a usable version-1 file.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let value: serde_json::Value = serde_json::from_str(text).ok()?;
        let version = value.get("version")?.as_u64()?;
        if version != u64::from(VERSION) {
            return None;
        }
        let mut file: WindowsFile = serde_json::from_value(value).ok()?;
        file.normalise();
        Some(file)
    }

    /// Unique ids (the first wins), ≤ 16 windows, every record within its limits.
    pub fn normalise(&mut self) {
        let mut seen = Vec::new();
        self.windows.retain(|w| {
            let fresh = !seen.contains(&w.id);
            seen.push(w.id);
            fresh
        });
        self.windows.truncate(MAX_WINDOWS);
        for w in &mut self.windows {
            w.normalise();
        }
        if let Some(q) = &mut self.quake {
            q.height = clamp_quake_height(q.height);
            q.window.normalise();
            q.window.placement = None;
        }
        self.version = VERSION;
    }

    /// Writes the file atomically (temp file + rename), creating its folder.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        divider_launcher::state::write_atomic(path, &text)
    }
}

/// Reads `path`: `None` when the file is missing, or (logged once) unreadable, invalid or of a
/// newer version; the file is then left alone until the next save replaces it.
#[must_use]
pub fn load(path: &Path) -> Option<WindowsFile> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            eprintln!("divider: {} not read: {e}", path.display());
            return None;
        }
    };
    let file = WindowsFile::parse(&text);
    if file.is_none() {
        eprintln!(
            "divider: {} ignored (invalid or from a newer version)",
            path.display()
        );
    }
    file
}

/// `windows.json` beside `desktop.json`.
#[must_use]
pub fn windows_path() -> Option<PathBuf> {
    beside_settings("windows.json")
}

/// `windows.lock` beside `desktop.json`.
#[must_use]
pub fn lock_path() -> Option<PathBuf> {
    beside_settings("windows.lock")
}

fn beside_settings(name: &str) -> Option<PathBuf> {
    crate::settings::path().and_then(|p| p.parent().map(|d| d.join(name)))
}

/// A new record id, not in `taken`; small enough for any JSON reader (< 2^53).
#[must_use]
pub fn new_id(taken: &[u64]) -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let state = std::collections::hash_map::RandomState::new();
    let mut salt = 0u64;
    loop {
        let mut h = state.build_hasher();
        h.write_u64(salt);
        h.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        let id = (h.finish() & ((1 << 53) - 1)).max(1);
        if !taken.contains(&id) {
            return id;
        }
        salt += 1;
    }
}

/// The single-writer lock (data-model.md WindowLock), held for the process lifetime.
pub struct WindowLock {
    _file: File,
}

impl WindowLock {
    /// Takes the lock at `path` (created if missing); `None` when another process holds it or the
    /// file cannot be opened.
    #[must_use]
    pub fn acquire(path: &Path) -> Option<Self> {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)
            .ok()?;
        file.try_lock().ok()?;
        Some(Self { _file: file })
    }
}
