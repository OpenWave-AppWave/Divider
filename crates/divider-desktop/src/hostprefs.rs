//! Host preferences, `hosts.json` next to `desktop.json` (spec 011 research R6, data-model
//! `HostPrefs`): pinned hosts, when each host was last used, and the session list of the last
//! connection of pinned and recent hosts, shown dimmed while they are offline.
//!
//! No secrets, no screen contents, no status messages. Written atomically (temporary file +
//! rename) at most every 10 s and at exit; a pin toggle is written at once. An unreadable file or
//! another `version` reads as empty.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use divider_client::SessionInfo;

use crate::roster::project_of;

/// The file format this build reads and writes.
pub const VERSION: u32 = 1;
/// At most this many hosts are remembered (oldest unpinned dropped).
pub const MAX_HOSTS: usize = 500;
/// At most this many sessions are cached per host.
pub const MAX_CACHED: usize = 200;
/// "Recently used": within this many days …
pub const RECENT_MS: u64 = 14 * 24 * 3_600_000;
/// … and at most this many hosts.
pub const MAX_RECENT: usize = 10;
/// Unpinned changes are written at most this often.
pub const SAVE_EVERY_MS: u64 = 10_000;

/// One session as remembered (data-model `CachedSession`): no status, no screen, no command.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedSession {
    pub id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default)]
    pub project: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub last_activity_ms: u64,
}

impl CachedSession {
    fn from_session(session: &SessionInfo) -> Self {
        Self {
            id: session.id,
            name: session.name.clone(),
            agent: session.status.agent.clone().filter(|a| !a.is_empty()),
            project: project_of(&session.cwd),
            cwd: session.cwd.clone(),
            last_activity_ms: session.last_activity_ms,
        }
    }
}

/// The session list of a host's last connection.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cache {
    #[serde(default)]
    pub at_ms: u64,
    #[serde(default)]
    pub sessions: Vec<CachedSession>,
}

/// What is remembered of one host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostPref {
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub last_used_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<Cache>,
}

/// The whole file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostPrefs {
    version: u32,
    #[serde(default)]
    hosts: BTreeMap<String, HostPref>,
}

impl Default for HostPrefs {
    fn default() -> Self {
        Self {
            version: VERSION,
            hosts: BTreeMap::new(),
        }
    }
}

impl HostPrefs {
    /// Parses `text`; anything unreadable, or another version, is empty. Limits are applied.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut prefs: Self = serde_json::from_str(text).unwrap_or_default();
        if prefs.version != VERSION {
            return Self::default();
        }
        prefs.limit();
        prefs
    }

    /// The file's JSON.
    #[must_use]
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }

    #[must_use]
    pub fn get(&self, host: &str) -> Option<&HostPref> {
        self.hosts.get(host)
    }

    /// Every host with an entry (Hosts view "Not in ssh config").
    pub fn addresses(&self) -> impl Iterator<Item = &String> {
        self.hosts.keys()
    }

    #[must_use]
    pub fn is_pinned(&self, host: &str) -> bool {
        self.hosts.get(host).is_some_and(|h| h.pinned)
    }

    /// Pinned hosts, in address order.
    #[must_use]
    pub fn pinned(&self) -> Vec<String> {
        self.hosts
            .iter()
            .filter(|(_, h)| h.pinned)
            .map(|(a, _)| a.clone())
            .collect()
    }

    pub fn set_pinned(&mut self, host: &str, pinned: bool) {
        self.hosts.entry(host.to_owned()).or_default().pinned = pinned;
        self.limit();
    }

    /// The owner created, attached or opened a session on `host`.
    pub fn touch(&mut self, host: &str, now_ms: u64) {
        let entry = self.hosts.entry(host.to_owned()).or_default();
        entry.last_used_ms = entry.last_used_ms.max(now_ms);
        self.limit();
    }

    /// Removes everything remembered of `host` ("Forget").
    pub fn forget(&mut self, host: &str) {
        self.hosts.remove(host);
    }

    /// Used within 14 days (at `now_ms`).
    #[must_use]
    pub fn used_recently(&self, host: &str, now_ms: u64) -> bool {
        self.hosts.get(host).is_some_and(|h| {
            h.last_used_ms > 0 && now_ms.saturating_sub(h.last_used_ms) <= RECENT_MS
        })
    }

    /// The recent set: used within 14 days, newest first, at most 10, not pinned.
    #[must_use]
    pub fn recent(&self, now_ms: u64) -> Vec<String> {
        let mut recent: Vec<(&String, u64)> = self
            .hosts
            .iter()
            .filter(|(a, h)| !h.pinned && self.used_recently(a, now_ms))
            .map(|(a, h)| (a, h.last_used_ms))
            .collect();
        recent.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        recent
            .into_iter()
            .take(MAX_RECENT)
            .map(|(a, _)| a.clone())
            .collect()
    }

    /// Remembers `host`'s session list when it is pinned or used recently (else drops any old
    /// cache): most recent activity first, at most 200. `true` when the file changed.
    pub fn record_sessions(&mut self, host: &str, sessions: &[SessionInfo], now_ms: u64) -> bool {
        let keep = self.is_pinned(host) || self.used_recently(host, now_ms);
        let Some(entry) = self.hosts.get_mut(host) else {
            return false;
        };
        if !keep {
            return entry.cache.take().is_some();
        }
        let mut cached: Vec<CachedSession> = sessions
            .iter()
            .filter(|s| s.remote.is_none())
            .map(CachedSession::from_session)
            .collect();
        cached.sort_by(|a, b| {
            b.last_activity_ms
                .cmp(&a.last_activity_ms)
                .then(a.id.cmp(&b.id))
        });
        cached.truncate(MAX_CACHED);
        if entry.cache.as_ref().is_some_and(|c| c.sessions == cached) {
            return false;
        }
        entry.cache = Some(Cache {
            at_ms: now_ms,
            sessions: cached,
        });
        true
    }

    /// The cached sessions of `host` (empty when none).
    #[must_use]
    pub fn cached(&self, host: &str) -> &[CachedSession] {
        self.hosts
            .get(host)
            .and_then(|h| h.cache.as_ref())
            .map_or(&[], |c| c.sessions.as_slice())
    }

    /// At most 500 hosts (the least recently used unpinned go first), at most 200 sessions each.
    fn limit(&mut self) {
        for entry in self.hosts.values_mut() {
            if let Some(cache) = &mut entry.cache {
                cache.sessions.truncate(MAX_CACHED);
            }
        }
        while self.hosts.len() > MAX_HOSTS {
            let oldest = self
                .hosts
                .iter()
                .filter(|(_, h)| !h.pinned)
                .min_by_key(|(a, h)| (h.last_used_ms, (*a).clone()))
                .map(|(a, _)| a.clone());
            match oldest {
                Some(host) => {
                    self.hosts.remove(&host);
                }
                None => break,
            }
        }
    }

    /// Reads the file at `path`; missing or unreadable is empty.
    #[must_use]
    pub fn load_from(path: &Path) -> Self {
        std::fs::read_to_string(path).map_or_else(|_| Self::default(), |t| Self::parse(&t))
    }

    /// Writes the file at `path` atomically (temporary file in the same folder, then rename).
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, self.to_json())?;
        std::fs::rename(&tmp, path)
    }
}

/// The user's `hosts.json`, beside `desktop.json`.
#[must_use]
pub fn path() -> Option<PathBuf> {
    crate::settings::path().map(|p| p.with_file_name("hosts.json"))
}

/// The preferences with their file and the write debounce: changes are written at most every
/// 10 s, a pin toggle and exit write at once.
#[derive(Debug)]
pub struct PrefsFile {
    pub prefs: HostPrefs,
    path: Option<PathBuf>,
    dirty: bool,
    saved_ms: u64,
}

impl PrefsFile {
    /// The preferences at `path` (`None`: kept in memory only, e.g. the demo).
    #[must_use]
    pub fn open(path: Option<PathBuf>) -> Self {
        let prefs = path
            .as_deref()
            .map_or_else(HostPrefs::default, HostPrefs::load_from);
        Self {
            prefs,
            path,
            dirty: false,
            saved_ms: 0,
        }
    }

    /// Something changed; written by the next due [`save_if_due`](Self::save_if_due).
    pub fn changed(&mut self) {
        self.dirty = true;
    }

    /// Writes when changed and the last write is at least 10 s ago; `Ok(true)` when written.
    pub fn save_if_due(&mut self, now_ms: u64) -> std::io::Result<bool> {
        if !self.dirty || now_ms.saturating_sub(self.saved_ms) < SAVE_EVERY_MS {
            return Ok(false);
        }
        self.flush(now_ms)
    }

    /// Writes now when changed (pin toggle, exit); `Ok(true)` when written.
    pub fn flush(&mut self, now_ms: u64) -> std::io::Result<bool> {
        if !self.dirty {
            return Ok(false);
        }
        if let Some(path) = &self.path {
            self.prefs.save_to(path)?;
        }
        self.dirty = false;
        self.saved_ms = now_ms;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use divider_client::{RemoteRef, SessionState, SessionStatus};

    use super::*;

    const DAY: u64 = 24 * 3_600_000;

    fn session(id: u64, activity: u64) -> SessionInfo {
        SessionInfo {
            id,
            name: format!("s{id}"),
            command: vec!["claude".into()],
            cwd: "/srv/api".into(),
            cols: 80,
            rows: 24,
            state: SessionState::Running,
            exit_code: None,
            created_ms: 0,
            last_activity_ms: activity,
            attached: 0,
            seq: 0,
            status: SessionStatus {
                agent: Some("claude".into()),
                message: Some("secret question about prod".into()),
                ..SessionStatus::default()
            },
            parent: None,
            outlive: false,
            project: String::new(),
            instance: None,
            keys: Vec::new(),
            remote: None,
            origin: None,
            last_input_ms: 0,
            record: true,
            task: None,
        }
    }

    fn dir(name: &str) -> PathBuf {
        let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
        let dir = base.join(format!("divider-hostprefs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn round_trip_keeps_pins_use_and_cache_without_messages() {
        let now = 100 * DAY;
        let mut prefs = HostPrefs::default();
        prefs.set_pinned("vps", true);
        prefs.touch("gpu", now - DAY);
        assert!(prefs.record_sessions("vps", &[session(1, 5), session(2, 9)], now));
        assert!(!prefs.record_sessions("vps", &[session(1, 5), session(2, 9)], now));
        let json = prefs.to_json();
        assert!(!json.contains("secret"), "status messages are never stored");
        assert!(!json.contains("\"command\""));
        let back = HostPrefs::parse(&json);
        assert_eq!(back, prefs);
        assert!(back.is_pinned("vps"));
        let ids: Vec<u64> = back.cached("vps").iter().map(|c| c.id).collect();
        assert_eq!(ids, [2, 1], "most recent activity first");
        assert_eq!(back.cached("vps")[0].project, "api");
        assert_eq!(back.cached("vps")[0].agent.as_deref(), Some("claude"));
        assert!(back.cached("nowhere").is_empty());

        let dir = dir("roundtrip");
        let path = dir.join("hosts.json");
        prefs.save_to(&path).unwrap();
        assert_eq!(HostPrefs::load_from(&path), prefs);
        assert!(!path.with_extension("json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_file_or_another_version_reads_as_empty() {
        assert_eq!(HostPrefs::parse("{not json"), HostPrefs::default());
        assert_eq!(HostPrefs::parse(""), HostPrefs::default());
        assert_eq!(
            HostPrefs::parse(r#"{"version":2,"hosts":{"vps":{"pinned":true}}}"#),
            HostPrefs::default()
        );
        assert_eq!(
            HostPrefs::load_from(Path::new("/nonexistent/divider/hosts.json")),
            HostPrefs::default()
        );
        let ok = HostPrefs::parse(r#"{"version":1,"hosts":{"vps":{"pinned":true}}}"#);
        assert_eq!(ok.pinned(), ["vps"]);
        assert_eq!(ok.get("vps").unwrap().last_used_ms, 0);
    }

    #[test]
    fn limits_hold_hosts_and_cached_sessions() {
        let now = 30 * DAY;
        let mut prefs = HostPrefs::default();
        prefs.set_pinned("pinned-old", true);
        for i in 0..MAX_HOSTS as u64 + 5 {
            prefs.touch(&format!("h{i:03}"), 1 + i);
        }
        assert_eq!(prefs.addresses().count(), MAX_HOSTS);
        assert!(
            prefs.is_pinned("pinned-old"),
            "pinned hosts are never dropped"
        );
        assert!(prefs.get("h000").is_none(), "the oldest unpinned go first");
        assert!(prefs.get(&format!("h{:03}", MAX_HOSTS + 4)).is_some());

        prefs.touch("busy", now);
        let many: Vec<SessionInfo> = (0..250).map(|i| session(i, i)).collect();
        prefs.record_sessions("busy", &many, now);
        assert_eq!(prefs.cached("busy").len(), MAX_CACHED);
        assert_eq!(prefs.cached("busy")[0].id, 249);

        let mut big = HostPrefs::default();
        big.hosts.insert(
            "x".into(),
            HostPref {
                cache: Some(Cache {
                    at_ms: 0,
                    sessions: (0..300)
                        .map(|i| CachedSession::from_session(&session(i, i)))
                        .collect(),
                }),
                ..HostPref::default()
            },
        );
        assert_eq!(
            HostPrefs::parse(&big.to_json()).cached("x").len(),
            MAX_CACHED
        );
    }

    #[test]
    fn the_recent_set_is_fourteen_days_ten_hosts_newest_first_and_unpinned() {
        let now = 100 * DAY;
        let mut prefs = HostPrefs::default();
        for i in 0..12 {
            prefs.touch(&format!("r{i:02}"), now - i * 3_600_000);
        }
        prefs.touch("old", now - 15 * DAY);
        prefs.touch("pinned", now);
        prefs.set_pinned("pinned", true);
        let recent = prefs.recent(now);
        assert_eq!(recent.len(), MAX_RECENT);
        assert_eq!(recent[0], "r00");
        assert_eq!(recent[9], "r09");
        assert!(!recent.contains(&"old".to_owned()));
        assert!(!recent.contains(&"pinned".to_owned()));

        // The cache is kept for pinned and recent hosts only.
        assert!(!prefs.record_sessions("old", &[session(1, 1)], now));
        assert!(prefs.cached("old").is_empty());
        assert!(prefs.record_sessions("pinned", &[session(1, 1)], now));
        assert!(prefs.record_sessions("r11", &[session(1, 1)], now));
        // Cross-host helpers belong to another host: not cached here.
        let mut helper = session(2, 2);
        helper.remote = Some(RemoteRef {
            host: "gpu".into(),
            id: 1,
            lineage: String::new(),
            reachable: true,
        });
        prefs.record_sessions("pinned", &[helper], now);
        assert!(prefs.cached("pinned").is_empty());
        prefs.forget("pinned");
        assert!(prefs.get("pinned").is_none());
    }

    #[test]
    fn writes_are_debounced_to_ten_seconds_and_flushed_at_once_when_asked() {
        let dir = dir("debounce");
        let path = dir.join("hosts.json");
        let mut file = PrefsFile::open(Some(path.clone()));
        assert_eq!(file.prefs, HostPrefs::default());
        assert!(!file.save_if_due(50_000).unwrap(), "nothing changed");
        file.prefs.touch("vps", 1);
        file.changed();
        assert!(file.save_if_due(50_000).unwrap());
        assert!(HostPrefs::load_from(&path).get("vps").is_some());
        file.prefs.touch("gpu", 2);
        file.changed();
        assert!(
            !file.save_if_due(55_000).unwrap(),
            "within 10 s of the last write"
        );
        assert!(file.save_if_due(60_000).unwrap());
        file.prefs.set_pinned("gpu", true);
        file.changed();
        assert!(
            file.flush(60_001).unwrap(),
            "a pin toggle is written at once"
        );
        assert!(HostPrefs::load_from(&path).is_pinned("gpu"));
        assert!(!file.flush(60_002).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
