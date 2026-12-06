//! Session history (spec 019): the per-user store under `~/.divider/history`
//! — folder checks, settings, the redaction set, election of the one indexer
//! (`index.lock`), crash recovery — shared by every session's journal, the
//! indexer thread and the search handlers.

pub mod disk;
pub mod files;
pub mod index;
pub mod indexer;
pub mod journal;
pub mod redact;
pub mod search;
#[cfg(test)]
mod tests;
pub mod transcripts;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use divider_proto::history::{EndReason, HistoryState, IndexState, PausedReason, SourceId, Usage};
use divider_proto::rpc::Secret;

use crate::log;
use crate::settings::HistorySettings;
use crate::usage::files::Agent;

/// Settings are re-read this often.
const SETTINGS_EVERY: Duration = Duration::from_secs(60);

/// Env-mode values held by sessions: `(generation, [(name, value)])`.
pub type Values = Box<dyn Fn() -> (u64, Vec<(String, Secret)>) + Send + Sync>;
pub type Generation = Box<dyn Fn() -> u64 + Send + Sync>;

pub struct Store {
    pub dir: PathBuf,
    sessions: PathBuf,
    pub lineage: String,
    pub instance: String,
    /// Why history cannot be used in this daemon run (folder check).
    error: Option<String>,
    settings: Mutex<(Option<Instant>, HistorySettings)>,
    /// Tests: settings that never reload.
    fixed_settings: Mutex<Option<HistorySettings>>,
    pub disk: disk::Guard,
    redact: Mutex<Arc<redact::Set>>,
    values: Values,
    generation: Generation,
    /// The indexer, while this daemon holds `index.lock`.
    indexer: Mutex<Option<indexer::Handle>>,
    lineage_lock: Mutex<Option<File>>,
    /// Agent homes seen in sessions' environments.
    homes: Mutex<Vec<(Agent, PathBuf)>>,
    /// The user's home (transcript default homes); tests point it elsewhere.
    pub user_home: Option<PathBuf>,
    /// Tests: the clock of retention.
    clock: Mutex<Option<u64>>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "history::Store({})", self.dir.display())
    }
}

/// Checks the folder (contracts/storage.md "Folder"): a real directory, not a
/// symlink, owned by us, 0700 on Unix; created when missing.
pub fn check_dir(dir: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(dir) {
        Err(_) => {
            let mut b = std::fs::DirBuilder::new();
            b.recursive(true);
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
            b.create(dir)
                .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        Ok(m) if m.file_type().is_symlink() || !m.is_dir() => {
            return Err(format!("{} is not a plain folder", dir.display()));
        }
        Ok(_) => {}
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let m = std::fs::symlink_metadata(dir).map_err(|e| e.to_string())?;
        // SAFETY: geteuid has no preconditions.
        if m.uid() != unsafe { libc::geteuid() } {
            return Err(format!("{} belongs to another user", dir.display()));
        }
        if m.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

impl Store {
    /// The daemon's store: `~/.divider/history` (`history-admin` for an
    /// elevated Windows daemon), crash recovery and the first election.
    pub fn open(
        paths: &crate::paths::Paths,
        lineage: &str,
        values: Values,
        generation: Generation,
    ) -> Arc<Store> {
        let store = Store::at(
            paths.history(),
            lineage,
            &paths.instance,
            values,
            generation,
            crate::paths::home_dir(),
        );
        if let Some(e) = &store.error {
            log!("history unavailable: {e}");
        }
        store
    }

    /// A store at `dir` (tests use temporary folders).
    pub fn at(
        dir: PathBuf,
        lineage: &str,
        instance: &str,
        values: Values,
        generation: Generation,
        user_home: Option<PathBuf>,
    ) -> Arc<Store> {
        let sessions = dir.join("sessions");
        let error = check_dir(&dir).and_then(|()| check_dir(&sessions)).err();
        let store = Arc::new(Store {
            disk: disk::Guard::new(dir.clone()),
            sessions,
            lineage: lineage.to_owned(),
            instance: instance.to_owned(),
            error,
            settings: Mutex::new((None, HistorySettings::default())),
            fixed_settings: Mutex::new(None),
            redact: Mutex::new(Arc::new(redact::Set::default())),
            values,
            generation,
            indexer: Mutex::new(None),
            lineage_lock: Mutex::new(None),
            homes: Mutex::new(Vec::new()),
            user_home,
            clock: Mutex::new(None),
            dir,
        });
        if store.usable() {
            store.take_lineage_lock();
            store.recover();
        }
        store
    }

    /// Now, Unix ms (tests may fix it).
    pub fn now_ms(&self) -> u64 {
        self.clock
            .lock()
            .expect("clock")
            .unwrap_or_else(crate::now_ms)
    }

    pub fn set_now(&self, ms: Option<u64>) {
        *self.clock.lock().expect("clock") = ms;
    }

    pub fn usable(&self) -> bool {
        self.error.is_none()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn sessions_dir(&self) -> &Path {
        &self.sessions
    }

    pub fn journal_dir(&self, source: &SourceId) -> PathBuf {
        self.sessions
            .join(source.journal_dir().unwrap_or("invalid"))
    }

    /// `[history]`, re-read every 60 s.
    pub fn settings(&self) -> HistorySettings {
        if let Some(s) = self.fixed_settings.lock().expect("settings").clone() {
            return s;
        }
        let mut s = self.settings.lock().expect("settings");
        if s.0.is_none_or(|t| t.elapsed() >= SETTINGS_EVERY) {
            *s = (Some(Instant::now()), crate::settings::load().history);
        }
        s.1.clone()
    }

    /// Tests: settings that do not come from the file.
    pub fn set_settings(&self, s: HistorySettings) {
        *self.fixed_settings.lock().expect("settings") = Some(s);
    }

    /// The redaction set, rebuilt when the vault's generation changed.
    pub fn redaction(&self) -> Arc<redact::Set> {
        let generation = (self.generation)();
        let mut set = self.redact.lock().expect("redact");
        if set.generation() != Some(generation) {
            let (g, values) = (self.values)();
            *set = Arc::new(redact::Set::new(g, values));
        }
        set.clone()
    }

    /// A journal of this daemon has new text.
    pub fn journal_grew(&self, source: &SourceId) {
        if let Some(h) = self.indexer.lock().expect("indexer").as_ref() {
            h.send(indexer::Msg::Journal(source.clone()));
        }
    }

    /// A journal was forgotten (files deleted): its rows go now when this
    /// daemon indexes, else at the indexer's next scan.
    pub fn forgotten(&self, source: &SourceId) {
        if let Some(h) = self.indexer.lock().expect("indexer").as_ref() {
            h.send(indexer::Msg::Forget(source.clone()));
        }
    }

    /// An agent home seen in a session's environment.
    pub fn seen_home(&self, agent: Agent, path: &Path) {
        let Ok(canon) = path.canonicalize() else {
            return;
        };
        let mut homes = self.homes.lock().expect("homes");
        if homes.iter().any(|(a, p)| *a == agent && *p == canon) {
            return;
        }
        homes.push((agent, canon.clone()));
        drop(homes);
        if let Some(h) = self.indexer.lock().expect("indexer").as_ref() {
            h.send(indexer::Msg::Home(agent, canon));
        }
    }

    pub fn seen_homes(&self) -> Vec<(Agent, PathBuf)> {
        self.homes.lock().expect("homes").clone()
    }

    /// Holds `history/lineages/<lineage>.lock` while this lineage lives, so
    /// other daemons' crash recovery knows it is alive.
    fn take_lineage_lock(&self) {
        let dir = self.dir.join("lineages");
        if check_dir(&dir).is_err() {
            return;
        }
        match crate::daemon::try_lock(&dir.join(format!("{}.lock", self.lineage))) {
            Ok(Some(f)) => *self.lineage_lock.lock().expect("lock") = Some(f),
            Ok(None) => {}
            Err(e) => log!("history: lineage lock: {e}"),
        }
    }

    fn lineage_alive(&self, lineage: &str) -> bool {
        if lineage == self.lineage {
            return true;
        }
        let path = self.dir.join("lineages").join(format!("{lineage}.lock"));
        if !path.exists() {
            return false;
        }
        match crate::daemon::try_lock(&path) {
            Ok(Some(f)) => {
                drop(f);
                let _ = std::fs::remove_file(&path);
                false
            }
            Ok(None) => true,
            Err(_) => true,
        }
    }

    /// Crash recovery (research R12): journals without `ended_ms` whose
    /// lineage is not alive end at their newest write, `daemon_stopped`.
    pub fn recover(&self) {
        let Ok(rd) = std::fs::read_dir(&self.sessions) else {
            return;
        };
        let mut alive = std::collections::HashMap::new();
        for e in rd.flatten() {
            let dir = e.path();
            let Some(mut meta) = files::read_meta(&dir) else {
                continue;
            };
            if meta.ended_ms.is_some() {
                continue;
            }
            let live = *alive
                .entry(meta.lineage.clone())
                .or_insert_with(|| self.lineage_alive(&meta.lineage));
            if live {
                continue;
            }
            meta.ended_ms = Some(files::newest_mtime_ms(&dir));
            meta.end_reason = Some(EndReason::DaemonStopped);
            if let Err(e) = files::write_meta(&dir, &meta) {
                log!("history: recovery of {}: {e}", dir.display());
            }
        }
    }

    /// Tries to become the indexer (at start and every 30 s).
    pub fn elect(self: &Arc<Self>) {
        if !self.usable() {
            return;
        }
        let mut slot = self.indexer.lock().expect("indexer");
        if slot.as_ref().is_some_and(|h| !h.finished()) {
            return;
        }
        match crate::daemon::try_lock(&self.dir.join("index.lock")) {
            Ok(Some(lock)) => {
                log!("history: this daemon indexes");
                *slot = Some(indexer::start(self.clone(), lock));
            }
            Ok(None) => {}
            Err(e) => log!("history: index.lock: {e}"),
        }
    }

    pub fn is_indexer(&self) -> bool {
        self.indexer
            .lock()
            .expect("indexer")
            .as_ref()
            .is_some_and(|h| !h.finished())
    }

    /// Stops the indexer (it commits and closes) and releases `index.lock`
    /// (handover step 7.4, or daemon end).
    pub fn release(&self) {
        let h = self.indexer.lock().expect("indexer").take();
        if let Some(h) = h {
            h.stop();
        }
    }

    /// `history.state`.
    pub fn state(&self) -> HistoryState {
        let s = self.settings();
        let free = self.disk.free_bytes();
        let journals = files_bytes(&self.sessions);
        let index = index::index_bytes(&self.dir);
        let sessions = std::fs::read_dir(&self.sessions)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.path().join(files::META).exists())
                    .count()
            })
            .unwrap_or(0) as u32;
        let (status, progress) = self
            .indexer
            .lock()
            .expect("indexer")
            .as_ref()
            .map(|h| h.status())
            .unwrap_or_default();
        let reader = index::Reader::open(&self.dir);
        let (transcripts_indexed, oldest_ms, skipped) = match &reader {
            Ok(Some(r)) => r.counts(),
            _ => (0, None, Default::default()),
        };
        let paused_reason = if !s.record && !s.transcripts {
            Some(PausedReason::Setting)
        } else if self.disk.paused() {
            Some(PausedReason::Disk)
        } else {
            None
        };
        let state = if !self.usable() || reader.is_err() {
            IndexState::Unavailable
        } else if paused_reason.is_some() {
            IndexState::Paused
        } else if status == IndexState::Indexing {
            IndexState::Indexing
        } else {
            IndexState::Idle
        };
        HistoryState {
            record: s.record,
            transcripts: s.transcripts,
            indexer: self.is_indexer(),
            state,
            paused_reason,
            progress: (state == IndexState::Indexing).then_some(progress),
            usage: Usage {
                journals,
                index,
                total: journals + index,
                limit: s.limit_bytes(),
                free,
            },
            days: s.days,
            sessions,
            transcripts_indexed,
            skipped,
            oldest_ms,
            note: self.error.clone().or(reader.err()),
        }
    }
}

/// The meta of a new journal for session `info` of this daemon.
pub fn session_meta(
    store: &Store,
    info: &divider_proto::rpc::SessionInfo,
    parent: Option<u64>,
    record: bool,
) -> files::SessionMeta {
    files::SessionMeta {
        version: files::META_VERSION,
        source: SourceId::session(&store.lineage, info.id),
        lineage: store.lineage.clone(),
        session: info.id,
        instance: store.instance.clone(),
        name: info.name.clone(),
        command: info.command.clone(),
        cwd: Some(info.cwd.clone()).filter(|c| !c.is_empty()),
        project: Some(info.project.clone()).filter(|p| !p.is_empty()),
        agent: info.status.agent.clone(),
        parent: parent.map(|p| SourceId::session(&store.lineage, p)),
        started_ms: info.created_ms,
        ended_ms: None,
        end_reason: None,
        exit_code: None,
        record,
        transcript: None,
    }
}

/// Bytes of every journal file under `sessions/`.
pub fn files_bytes(sessions: &Path) -> u64 {
    std::fs::read_dir(sessions)
        .map(|rd| rd.flatten().map(|e| files::dir_bytes(&e.path())).sum())
        .unwrap_or(0)
}

impl Drop for Store {
    fn drop(&mut self) {
        if let Some(h) = self.indexer.get_mut().expect("indexer").take() {
            h.stop();
        }
    }
}
