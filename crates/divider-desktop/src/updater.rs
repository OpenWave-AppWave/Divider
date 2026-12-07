//! Desktop updates (spec 013 contracts/desktop-install.md, desktop-ui.md, data-model.md
//! "Desktop update state", "Restart record"): the state machine and schedule, download and
//! apply into the launcher's install folder, confirmation and cleanup, "Use previous version",
//! the restart record and pane restore matching, the restart confirm and the texts the Updates
//! panel shows. Platform-independent and blocking where it does I/O: the GPUI side runs the
//! jobs on a background thread and only renders what this module decides.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use divider_client::SessionInfo;
use divider_client::update::{
    self, Channel, CheckOutcome, CheckRequest, Kind, Release, UpdateError, UpdateSource,
};
use divider_launcher::state::{self as launcher, CURRENT, PREVIOUS, TRIAL, write_atomic};
use serde::{Deserialize, Serialize};

/// The first check after the main window's first frame, then the interval.
pub const FIRST_CHECK: Duration = Duration::from_secs(10);
pub const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
/// Progress reaches the UI at most this often.
pub const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// A restart record older than this is ignored.
pub const RESTART_MAX_AGE_MS: u64 = 10 * 60 * 1000;
/// How long a restored pane waits for its host's first session list.
pub const RESTORE_WAIT: Duration = Duration::from_secs(60);

const LAUNCHER: &str = if cfg!(windows) {
    "Divider.exe"
} else {
    "Divider"
};
const STAGING: &str = "staging";

/// The launcher's install folder and the version folder this process runs from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Install {
    pub root: PathBuf,
    pub running: String,
}

impl Install {
    /// The managed-install test of data-model.md for `exe`.
    pub fn of(exe: &Path) -> Option<Install> {
        update::managed_root(exe).map(|(root, running)| Install { root, running })
    }

    /// This process's install, if the launcher manages it.
    pub fn current() -> Option<Install> {
        std::env::current_exe().ok().as_deref().and_then(Self::of)
    }

    /// The previous version folder, when it exists and is not the running one.
    pub fn previous(&self) -> Option<String> {
        launcher::read_folder(&self.root.join(PREVIOUS))
            .filter(|p| *p != self.running && launcher::complete(&self.root, p))
    }

    /// Version folders the launcher rolled back from (never offered again).
    pub fn failed(&self) -> Vec<String> {
        launcher::read_failed(&self.root)
    }
}

/// The version part of a folder name (`app-<version>-<sha16>`).
pub fn folder_version(folder: &str) -> String {
    launcher::version_of(folder).unwrap_or(folder).to_owned()
}

// ----- state ------------------------------------------------------------------------------------

/// How the last check ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckResult {
    UpToDate,
    /// GitHub has no release of this channel yet (spec 023).
    NoRelease(Channel),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub at_ms: u64,
    pub result: CheckResult,
}

/// data-model.md "Desktop update state" (spec 023: a source always exists).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Idle {
        last: Option<Check>,
    },
    Checking,
    Downloading {
        version: String,
        done: u64,
        total: u64,
    },
    Ready {
        version: String,
        notes: String,
        /// The folder now in `current` (what the restart starts).
        id: String,
        /// The manifest's `min_protocol` (restart confirm).
        min_protocol: u32,
    },
    Unmanaged {
        latest: String,
        notes: String,
        zip: String,
    },
}

impl State {
    /// A check or download runs.
    pub fn busy(&self) -> bool {
        matches!(self, State::Checking | State::Downloading { .. })
    }

    /// The panel's state line; `clock` formats an epoch-ms time as `HH:MM`.
    pub fn line(&self, clock: &dyn Fn(u64) -> String) -> String {
        match self {
            State::Idle { last: None } => "Not checked yet".into(),
            State::Idle {
                last:
                    Some(Check {
                        at_ms,
                        result: CheckResult::UpToDate,
                    }),
            } => format!("Up to date · checked {}", clock(*at_ms)),
            State::Idle {
                last:
                    Some(Check {
                        at_ms,
                        result: CheckResult::NoRelease(channel),
                    }),
            } => format!(
                "{} · checked {}",
                UpdateError::NoRelease { channel: *channel },
                clock(*at_ms)
            ),
            State::Idle {
                last:
                    Some(Check {
                        at_ms,
                        result: CheckResult::Failed(reason),
                    }),
            } => format!("Update check failed · {} · {reason}", clock(*at_ms)),
            State::Checking => "Checking…".into(),
            State::Downloading {
                version,
                done,
                total,
            } => {
                let pct = if *total == 0 { 0 } else { done * 100 / total };
                format!(
                    "Downloading {version} · {pct} % · {} of {} MB",
                    done / 1_000_000,
                    total.div_ceil(1_000_000)
                )
            }
            State::Ready { version, .. } => format!("{version} is ready · Restart to update"),
            State::Unmanaged { latest, zip, .. } if zip.starts_with("https://github.com/") => {
                format!(
                    "{latest} is available. This copy isn't installed with the Divider launcher; \
                     install it with the command in the README or from {zip}"
                )
            }
            State::Unmanaged { latest, zip, .. } => format!(
                "{latest} is available. This copy isn't installed with the Divider launcher; \
                 install from {zip}"
            ),
        }
    }

    /// "What's new in X" and the notes (at most 8 lines) when a release is ready or available.
    pub fn notes(&self) -> Option<(String, String)> {
        let (version, notes) = match self {
            State::Ready { version, notes, .. }
            | State::Unmanaged {
                latest: version,
                notes,
                ..
            } => (version, notes),
            _ => return None,
        };
        let body: Vec<&str> = notes.lines().take(8).collect();
        (!body.is_empty()).then(|| (format!("What's new in {version}"), body.join("\n")))
    }
}

/// The ready prompt (desktop-ui.md "Ready prompt").
pub fn ready_notification(version: &str) -> String {
    format!("Divider {version} is ready. Agents keep running while Divider restarts.")
}

/// After a rollback (desktop-ui.md "Rolled back").
pub fn rolled_back_notification(failed: &str, running: &str) -> String {
    format!(
        "Divider {failed} did not start, so {running} was restored. {failed} won't be offered again."
    )
}

/// The confirm of "Use previous version".
pub fn use_previous_question(previous_version: &str) -> String {
    format!("Go back to {previous_version}? Divider restarts; agents keep running.")
}

// ----- schedule ---------------------------------------------------------------------------------

/// When automatic checks are due (desktop-install.md "Check schedule").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Schedule {
    first_frame_ms: Option<u64>,
    last_start_ms: Option<u64>,
}

impl Schedule {
    pub fn first_frame(&mut self, now_ms: u64) {
        self.first_frame_ms.get_or_insert(now_ms);
    }

    /// A check started (automatic or Check now): the interval counts from here.
    pub fn started(&mut self, now_ms: u64) {
        self.last_start_ms = Some(now_ms);
    }

    /// An automatic check is due.
    pub fn due(&self, now_ms: u64, auto_check: bool) -> bool {
        if !auto_check {
            return false;
        }
        let Some(frame) = self.first_frame_ms else {
            return false;
        };
        match self.last_start_ms {
            None => now_ms >= frame + FIRST_CHECK.as_millis() as u64,
            Some(last) => now_ms >= last + CHECK_EVERY.as_millis() as u64,
        }
    }

    /// Milliseconds until the next automatic check could be due.
    pub fn wait_ms(&self, now_ms: u64) -> u64 {
        let at = match (self.first_frame_ms, self.last_start_ms) {
            (_, Some(last)) => last + CHECK_EVERY.as_millis() as u64,
            (Some(frame), None) => frame + FIRST_CHECK.as_millis() as u64,
            (None, None) => return FIRST_CHECK.as_millis() as u64,
        };
        at.saturating_sub(now_ms).max(1000)
    }
}

// ----- source choice (spec 023 contracts/desktop-ui.md) ---------------------------------------

/// The Updates panel's "Source" choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    GitHub,
    Folder,
}

/// GitHub when the saved text (absent, empty or `github`) means GitHub,
/// else Folder (also for invalid text, which the field then shows).
pub fn kind_of(saved: Option<&str>) -> SourceKind {
    match update::source_or_github(saved) {
        Ok(UpdateSource::GitHub) => SourceKind::GitHub,
        _ => SourceKind::Folder,
    }
}

/// The muted line under the GitHub choice.
pub fn github_source_line() -> String {
    format!("Releases from {}", UpdateSource::GitHub)
}

// ----- jobs -------------------------------------------------------------------------------------

/// One background job: check, and on a managed install download and apply.
#[derive(Clone, Debug)]
pub struct Job {
    pub source: UpdateSource,
    pub channel: Channel,
    pub platform: String,
    pub running: String,
    pub install: Option<Install>,
    /// The id of a release already applied and waiting for the restart.
    pub ready: Option<String>,
    /// Trusted public keys (`update::trusted_keys()`).
    pub keys: Vec<String>,
}

/// What a job ended with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    UpToDate,
    /// GitHub has no release of this channel yet.
    NoRelease(Channel),
    Ready {
        version: String,
        notes: String,
        id: String,
        min_protocol: u32,
    },
    Unmanaged {
        latest: String,
        notes: String,
        zip: String,
    },
    Failed(String),
}

/// Runs `job` (blocking). `progress(version, done, total)` is called at most every 250 ms.
pub fn run(job: &Job, progress: &mut dyn FnMut(&str, u64, u64)) -> Outcome {
    let skip = job
        .install
        .as_ref()
        .map(Install::failed)
        .unwrap_or_default();
    let checked = update::check_with(
        &CheckRequest {
            source: &job.source,
            channel: job.channel,
            kind: Kind::Desktop,
            platform: &job.platform,
            running: &job.running,
            skip: &skip,
        },
        &job.keys,
    );
    let release = match checked {
        Ok(CheckOutcome::UpToDate { .. } | CheckOutcome::Skipped { .. }) => {
            return Outcome::UpToDate;
        }
        Ok(CheckOutcome::Available(r)) => *r,
        Err(UpdateError::NoRelease { channel }) => return Outcome::NoRelease(channel),
        Err(e) => return Outcome::Failed(e.to_string()),
    };
    let notes = release.manifest.notes_shown();
    let Some(install) = &job.install else {
        return Outcome::Unmanaged {
            latest: release.version().to_owned(),
            notes,
            zip: job.source.zip(release.version(), &job.platform),
        };
    };
    let id = release.id.clone().unwrap_or_default();
    if job.ready.as_deref() == Some(id.as_str()) {
        return ready_outcome(&release, notes);
    }
    let version = release.version().to_owned();
    match download_and_apply(
        install,
        &release,
        job.ready.as_deref(),
        &mut |done, total| {
            progress(&version, done, total);
        },
    ) {
        Ok(()) => ready_outcome(&release, notes),
        Err(e) => Outcome::Failed(e.to_string()),
    }
}

fn ready_outcome(release: &Release, notes: String) -> Outcome {
    Outcome::Ready {
        version: release.version().to_owned(),
        notes,
        id: release.id.clone().unwrap_or_default(),
        min_protocol: release.manifest.min_protocol,
    }
}

impl Outcome {
    /// The state after this outcome, checked at `now_ms`.
    pub fn state(self, now_ms: u64) -> State {
        match self {
            Outcome::UpToDate => State::Idle {
                last: Some(Check {
                    at_ms: now_ms,
                    result: CheckResult::UpToDate,
                }),
            },
            Outcome::NoRelease(channel) => State::Idle {
                last: Some(Check {
                    at_ms: now_ms,
                    result: CheckResult::NoRelease(channel),
                }),
            },
            Outcome::Failed(reason) => State::Idle {
                last: Some(Check {
                    at_ms: now_ms,
                    result: CheckResult::Failed(reason),
                }),
            },
            Outcome::Ready {
                version,
                notes,
                id,
                min_protocol,
            } => State::Ready {
                version,
                notes,
                id,
                min_protocol,
            },
            Outcome::Unmanaged { latest, notes, zip } => State::Unmanaged { latest, notes, zip },
        }
    }
}

/// desktop-install.md "Download and apply" steps 2–5. `superseded`: a ready release this
/// one replaces (its folder is removed after the switch).
pub fn download_and_apply(
    install: &Install,
    release: &Release,
    superseded: Option<&str>,
    progress: &mut dyn FnMut(u64, u64),
) -> Result<(), UpdateError> {
    let root = &install.root;
    let id = release
        .id
        .clone()
        .ok_or_else(|| UpdateError::Io("the release has no desktop id".into()))?;
    let io = |e: std::io::Error| UpdateError::Io(e.to_string());
    let target = root.join(&id);
    if !launcher::complete(root, &id) {
        // Step 2: only this release's partial folder survives.
        let staging = root.join(STAGING);
        let partial_name = format!("{id}.partial");
        if let Ok(entries) = std::fs::read_dir(&staging) {
            for e in entries.flatten() {
                if e.file_name() != partial_name.as_str() {
                    let _ = remove_any(&e.path());
                }
            }
        }
        let partial = staging.join(&partial_name);
        match update::download(release, &partial, progress) {
            Ok(()) => {}
            Err(e @ UpdateError::DiskFull { .. }) => {
                let _ = std::fs::remove_dir_all(&partial);
                return Err(e);
            }
            Err(e) => return Err(e),
        }
        // Step 3.
        let _ = std::fs::remove_dir_all(&target);
        std::fs::rename(&partial, &target).map_err(io)?;
    }
    // Step 4: trial, previous, current; each atomic.
    apply(root, &id, &install.running).map_err(io)?;
    // Step 5: a changed launcher replaces the old one in place.
    replace_launcher(root, &target);
    if let Some(old) = superseded.filter(|old| *old != id && *old != install.running) {
        let _ = std::fs::remove_dir_all(root.join(old));
    }
    Ok(())
}

/// desktop-install.md "Download and apply" step 4.
pub fn apply(root: &Path, id: &str, running: &str) -> std::io::Result<()> {
    write_atomic(&root.join(TRIAL), &format!("{id}\n"))?;
    write_atomic(&root.join(PREVIOUS), &format!("{running}\n"))?;
    write_atomic(&root.join(CURRENT), &format!("{id}\n"))
}

/// Replaces `<root>/Divider.exe` by the package's copy when they differ: `.new`, rename the
/// running one to `.old`, rename `.new` into place. Any failure keeps the old launcher.
pub fn replace_launcher(root: &Path, version_dir: &Path) -> bool {
    let new = version_dir.join(LAUNCHER);
    let current = root.join(LAUNCHER);
    let (Ok(new_bytes), Ok(old_bytes)) = (std::fs::read(&new), std::fs::read(&current)) else {
        return false;
    };
    if new_bytes == old_bytes {
        return false;
    }
    let staged = root.join(format!("{LAUNCHER}.new"));
    let old = root.join(format!("{LAUNCHER}.old"));
    if std::fs::write(&staged, &new_bytes).is_err() {
        let _ = std::fs::remove_file(&staged);
        return false;
    }
    let _ = std::fs::remove_file(&old);
    if std::fs::rename(&current, &old).is_err() {
        let _ = std::fs::remove_file(&staged);
        return false;
    }
    if std::fs::rename(&staged, &current).is_err() {
        // Restore the old name; the next update tries again.
        let _ = std::fs::rename(&old, &current);
        let _ = std::fs::remove_file(&staged);
        return false;
    }
    true
}

fn remove_any(path: &Path) -> std::io::Result<()> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

// ----- confirmation, cleanup, use previous --------------------------------------------------------

/// After the first frame: the start of the running folder is confirmed (`trial` removed when
/// it names it). Returns whether this start was on probation.
pub fn confirm(install: &Install) -> bool {
    let on_trial = launcher::read_trial(&install.root).is_some_and(|t| t.folder == install.running);
    if on_trial {
        let _ = std::fs::remove_file(install.root.join(TRIAL));
    }
    on_trial
}

/// Background cleanup after a confirmed start: version folders other than `current`,
/// `previous` and the running one, staging leftovers that are not resumable partial downloads,
/// and `Divider.exe.old`. Failures (locked files) are left for the next start.
pub fn cleanup(install: &Install) {
    let root = &install.root;
    let keep: Vec<String> = [CURRENT, PREVIOUS]
        .iter()
        .filter_map(|f| launcher::read_folder(&root.join(f)))
        .chain([install.running.clone()])
        .collect();
    if let Ok(entries) = std::fs::read_dir(root) {
        for e in entries.flatten() {
            let Ok(name) = e.file_name().into_string() else {
                continue;
            };
            if launcher::valid_folder(&name) && !keep.contains(&name) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(root.join(STAGING)) {
        for e in entries.flatten() {
            let resumable = e.file_name().to_str().is_some_and(|n| {
                n.strip_suffix(".partial")
                    .is_some_and(launcher::valid_folder)
            });
            if !resumable {
                let _ = remove_any(&e.path());
            }
        }
    }
    let _ = std::fs::remove_file(root.join(format!("{LAUNCHER}.old")));
}

/// "Use previous version": the running folder is marked failed, `current` and `previous`
/// swap, `trial` goes. Returns the folder the restart starts.
pub fn use_previous(install: &Install) -> std::io::Result<String> {
    let root = &install.root;
    let previous = install
        .previous()
        .ok_or_else(|| std::io::Error::other(launcher::NO_PREVIOUS))?;
    launcher::add_failed(root, &install.running)?;
    write_atomic(&root.join(CURRENT), &format!("{previous}\n"))?;
    write_atomic(&root.join(PREVIOUS), &format!("{}\n", install.running))?;
    match std::fs::remove_file(root.join(TRIAL)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    Ok(previous)
}

/// Starts `<root>/Divider.exe` detached (the app quits right after).
pub fn spawn_launcher(root: &Path) -> std::io::Result<()> {
    let mut cmd = std::process::Command::new(root.join(LAUNCHER));
    cmd.current_dir(root)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    cmd.spawn().map(drop)
}

// ----- restart record ---------------------------------------------------------------------------

/// `restart.json` (data-model.md "Restart record").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestartRecord {
    pub written_ms: u64,
    pub from_version: String,
    pub panes: Vec<PaneRef>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneRef {
    pub host: String,
    #[serde(default)]
    pub lineage: String,
    pub id: u64,
    /// The daemon instance that owned the session.
    #[serde(default)]
    pub instance: Option<String>,
    pub name: String,
    pub created_ms: u64,
    #[serde(default)]
    pub focused: bool,
}

/// `restart.json` next to `desktop.json`: written by builds before spec 021, read once.
pub fn restart_path() -> Option<PathBuf> {
    crate::settings::path().and_then(|p| p.parent().map(|d| d.join("restart.json")))
}

/// Reads and deletes the record; `None` when absent, unreadable or older than 10 minutes.
pub fn take_restart(path: &Path, now_ms: u64) -> Option<RestartRecord> {
    let text = std::fs::read_to_string(path).ok();
    let _ = std::fs::remove_file(path);
    let record: RestartRecord = serde_json::from_str(&text?).ok()?;
    (now_ms.saturating_sub(record.written_ms) <= RESTART_MAX_AGE_MS).then_some(record)
}

/// What the workspace knows about one connected host.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HostView {
    pub lineage: String,
    /// The serving daemon's instance and version (`hello`).
    pub instance: String,
    pub daemon_version: String,
    pub handover: bool,
    pub sessions: Vec<SessionInfo>,
}

/// The `PaneRef` of session `id` on `host` (`None` when it is not in the last list).
pub fn pane_ref(host: &str, view: &HostView, id: u64, focused: bool) -> Option<PaneRef> {
    let s = view.sessions.iter().find(|s| s.id == id)?;
    Some(PaneRef {
        host: host.to_owned(),
        lineage: view.lineage.clone(),
        id,
        instance: s
            .instance
            .clone()
            .or_else(|| (!view.instance.is_empty()).then(|| view.instance.clone())),
        name: s.name.clone(),
        created_ms: s.created_ms,
        focused,
    })
}

/// The session `pane` names in `view` after the restart: same lineage and id, or (a session
/// moved to another daemon or now relayed) the same owning instance, name and creation time.
pub fn match_pane(pane: &PaneRef, view: &HostView) -> Option<u64> {
    if !pane.lineage.is_empty()
        && pane.lineage == view.lineage
        && view
            .sessions
            .iter()
            .any(|s| s.id == pane.id && s.instance.is_none())
    {
        return Some(pane.id);
    }
    view.sessions
        .iter()
        .find(|s| {
            let owner = s
                .instance
                .clone()
                .or_else(|| (!view.instance.is_empty()).then(|| view.instance.clone()));
            owner.is_some()
                && owner == pane.instance
                && s.name == pane.name
                && s.created_ms == pane.created_ms
        })
        .map(|s| s.id)
}

/// Pane restore after a restart or at start (desktop-install.md "Restoring panes", spec 021
/// per window): panes wait for their host's first list (or 60 s), then open in record order.
#[derive(Clone, Debug, Default)]
pub struct Restore {
    /// Waiting panes with their index in the record.
    pending: Vec<(usize, PaneRef)>,
    /// Resolved panes in record order: `Some(session id)` or `None` (unmatched).
    resolved: Vec<(PaneRef, Option<u64>)>,
    ended: usize,
    unreachable: Vec<String>,
    /// Other cards (editor cards) whose host never connected.
    other_missing: usize,
}

/// A pane to open: its index in the record, host, session id and whether it had focus.
pub type Reopen = (usize, String, u64, bool);

impl Restore {
    pub fn new(record: RestartRecord) -> Restore {
        Self::of(record.panes)
    }

    /// A restore of `panes` (a window record's terminal cards in leaf order).
    pub fn of(panes: Vec<PaneRef>) -> Restore {
        Restore {
            pending: panes.into_iter().enumerate().collect(),
            ..Restore::default()
        }
    }

    /// Hosts with panes waiting.
    pub fn hosts(&self) -> Vec<String> {
        let mut hosts: Vec<String> = Vec::new();
        for (_, p) in &self.pending {
            if !hosts.contains(&p.host) {
                hosts.push(p.host.clone());
            }
        }
        hosts
    }

    pub fn done(&self) -> bool {
        self.pending.is_empty()
    }

    /// `host`'s first list arrived: its panes are matched. Returns the sessions to open, in
    /// record order, with the focused flag.
    pub fn listed(&mut self, host: &str, view: &HostView) -> Vec<Reopen> {
        let (mine, rest): (Vec<_>, Vec<_>) =
            self.pending.drain(..).partition(|(_, p)| p.host == host);
        self.pending = rest;
        let mut open = Vec::new();
        for (index, p) in mine {
            match match_pane(&p, view) {
                Some(id) => {
                    open.push((index, p.host.clone(), id, p.focused));
                    self.resolved.push((p, Some(id)));
                }
                None => {
                    self.ended += 1;
                    self.resolved.push((p, None));
                }
            }
        }
        open
    }

    /// A card that is not a terminal could not open because `host` never connected.
    pub fn missed(&mut self, host: &str) {
        self.other_missing += 1;
        if !self.unreachable.iter().any(|h| h == host) {
            self.unreachable.push(host.to_owned());
        }
    }

    /// The wait ended: panes of hosts that never listed count as unreachable.
    pub fn give_up(&mut self) {
        for (_, p) in self.pending.drain(..) {
            if !self.unreachable.contains(&p.host) {
                self.unreachable.push(p.host.clone());
            }
            self.resolved.push((p, None));
        }
    }

    /// The one notice for unmatched panes, once everything resolved.
    pub fn notice(&self, label: &dyn Fn(&str) -> String) -> Option<String> {
        let missing =
            self.resolved.iter().filter(|(_, id)| id.is_none()).count() + self.other_missing;
        if missing == 0 || !self.pending.is_empty() {
            return None;
        }
        let panes = if missing == 1 {
            "1 pane was".to_owned()
        } else {
            format!("{missing} panes were")
        };
        let why = if self.unreachable.is_empty() {
            "their sessions ended".to_owned()
        } else {
            let hosts: Vec<String> = self.unreachable.iter().map(|h| label(h)).collect();
            let verb = if hosts.len() == 1 { "is" } else { "are" };
            if self.ended > 0 {
                format!(
                    "sessions ended or {} {verb} not reachable",
                    hosts.join(", ")
                )
            } else {
                format!("{} {verb} not reachable", hosts.join(", "))
            }
        };
        Some(format!("{panes} not reopened: {why}"))
    }
}

// ----- restart confirm --------------------------------------------------------------------------

/// A connected host as the restart confirm sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostRisk {
    pub label: String,
    pub handover: bool,
    /// Own sessions of the serving daemon, and sessions it relays (older daemons).
    pub own: usize,
    pub relayed: usize,
}

/// desktop-ui.md "Restart confirm": `None` restarts at once; otherwise the title and lines.
pub fn restart_confirm(
    version: &str,
    running: &str,
    vault_open: bool,
    min_protocol: u32,
    hosts: &[HostRisk],
) -> Option<(String, Vec<String>)> {
    let mut lines = Vec::new();
    if vault_open {
        lines.push("Your key vault will lock; you'll need your master password again.".to_owned());
    }
    if min_protocol > divider_client::PROTOCOL_VERSION {
        let affected: Vec<String> = hosts
            .iter()
            .filter_map(|h| {
                let n = if h.handover {
                    h.relayed
                } else {
                    h.own + h.relayed
                };
                (n > 0)
                    .then(|| format!("{} ({n} session{})", h.label, if n == 1 { "" } else { "s" }))
            })
            .collect();
        if !affected.is_empty() {
            lines.push(format!(
                "{version} can't show sessions that keep running on today's daemons on: {}. \
                 They keep running and stay reachable from {running}.",
                affected.join(", ")
            ));
        }
    }
    (!lines.is_empty()).then(|| (format!("Restart to update to {version}?"), lines))
}

// ----- hosts view -------------------------------------------------------------------------------

/// desktop-ui.md "Hosts view": ` · <daemon version>` and ` · N on <version>` for sessions of
/// older builds (oldest first, at most two groups, then `…`).
pub fn build_suffix(daemon_version: &str, sessions: &[SessionInfo]) -> String {
    if daemon_version.is_empty() {
        return String::new();
    }
    let mut counts: HashMap<String, usize> = HashMap::new();
    for s in sessions {
        if let Some(i) = &s.instance {
            let v = divider_client::version::of_instance(i).to_owned();
            if v != daemon_version {
                *counts.entry(v).or_default() += 1;
            }
        }
    }
    let mut groups: Vec<(String, usize)> = counts.into_iter().collect();
    groups.sort_by(|a, b| {
        divider_client::version::cmp(&a.0, &b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then(a.0.cmp(&b.0))
    });
    let mut out = format!(" · {daemon_version}");
    for (i, (v, n)) in groups.iter().enumerate() {
        if i == 2 {
            out.push_str(" · …");
            break;
        }
        out.push_str(&format!(" · {n} on {v}"));
    }
    out
}

// ----- clock ------------------------------------------------------------------------------------

/// `HH:MM` of `at_ms` in local time (UTC where the offset is unknown).
pub fn clock(at_ms: u64) -> String {
    let local = (at_ms / 60_000) as i64 + i64::from(local_offset_minutes());
    let minutes = local.rem_euclid(24 * 60);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

#[cfg(windows)]
fn local_offset_minutes() -> i32 {
    use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    // SAFETY: the structure is plain data filled by the call.
    unsafe {
        let mut tz: TIME_ZONE_INFORMATION = std::mem::zeroed();
        let id = GetTimeZoneInformation(&raw mut tz);
        let daylight = if id == 2 {
            tz.DaylightBias
        } else {
            tz.StandardBias
        };
        -(tz.Bias + daylight)
    }
}

#[cfg(not(windows))]
fn local_offset_minutes() -> i32 {
    0
}

#[cfg(test)]
mod tests;
