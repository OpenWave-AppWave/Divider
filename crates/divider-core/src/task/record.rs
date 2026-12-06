//! Task records (spec 020 data-model.md "Task record", research R12):
//! `~/.divider/state/tasks/<id>.json`, format 1, folder 0700, files 0600,
//! written by tmp + fsync + rename; unknown fields kept on rewrite. Only the
//! owning daemon (`instance`) writes a record.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use divider_proto::task::{
    Credential, EntryState, IssueRef, PromptState, SessionState, WriteBackEntry, WriteBackSettings,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const FORMAT: u32 = 1;
/// Posted entries kept per task.
pub const POSTED_KEPT: usize = 50;

fn one() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub format: u32,
    pub id: String,
    pub issue: IssueRef,
    pub title: String,
    pub repo: String,
    #[serde(default)]
    pub base: Option<String>,
    pub base_sha: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub worktree: Option<String>,
    pub agent: Vec<String>,
    #[serde(default)]
    pub created_branch: bool,
    #[serde(default)]
    pub created_worktree: bool,
    pub instance: String,
    #[serde(default)]
    pub session: Option<u64>,
    pub session_state: SessionState,
    #[serde(default)]
    pub exit_code: Option<u32>,
    pub prompt: String,
    pub prompt_state: PromptState,
    #[serde(default)]
    pub prompt_error: Option<String>,
    #[serde(default)]
    pub delivered_turn: Option<u64>,
    pub write_back: WriteBackSettings,
    #[serde(default)]
    pub last_written_head: Option<String>,
    /// A comment was enqueued at least once.
    #[serde(default)]
    pub written: bool,
    #[serde(default)]
    pub finish_transition_done: bool,
    #[serde(default)]
    pub entries: Vec<WriteBackEntry>,
    #[serde(default = "one")]
    pub next_seq: u32,
    pub credential: Credential,
    pub created_ms: u64,
    pub updated_ms: u64,
    /// Fields of newer builds, written back as they were.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Record {
    /// Entries still to be sent (pending or waiting for sign-in).
    pub fn open_entries(&self) -> usize {
        self.entries
            .iter()
            .filter(|e| matches!(e.state, EntryState::Pending | EntryState::NeedsCredential))
            .count()
    }

    pub fn running(&self) -> bool {
        self.session_state == SessionState::Running
    }

    /// Drops the oldest posted entries beyond [`POSTED_KEPT`].
    pub fn prune(&mut self) {
        let posted = self
            .entries
            .iter()
            .filter(|e| e.state == EntryState::Posted)
            .count();
        let mut extra = posted.saturating_sub(POSTED_KEPT);
        self.entries.retain(|e| {
            if extra > 0 && e.state == EntryState::Posted {
                extra -= 1;
                false
            } else {
                true
            }
        });
    }
}

/// `<dir>/<id>.json` for a valid id (8 lowercase hex characters).
pub fn path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.json"))
}

pub fn valid_id(id: &str) -> bool {
    id.len() == 8
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A new random id.
pub fn new_id() -> String {
    let mut b = [0u8; 4];
    getrandom::getrandom(&mut b).expect("OS random source");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn create_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}

/// Writes `r` atomically.
pub fn save(dir: &Path, r: &Record) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    create_dir(dir)?;
    let bytes = serde_json::to_vec_pretty(r).map_err(std::io::Error::other)?;
    let tmp = dir.join(format!(
        ".{}.{}.{}.tmp",
        r.id,
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(&bytes)?;
            f.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, path(dir, &r.id)));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

pub fn remove(dir: &Path, id: &str) -> std::io::Result<()> {
    match std::fs::remove_file(path(dir, id)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Every readable record (temporary and malformed files skipped).
pub fn load_all(dir: &Path) -> Vec<Record> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<Record> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let id = name.strip_suffix(".json")?;
            if !valid_id(id) {
                return None;
            }
            let bytes = std::fs::read(e.path()).ok()?;
            match serde_json::from_slice::<Record>(&bytes) {
                Ok(r) if r.id == id && r.format == FORMAT => Some(r),
                Ok(_) => None,
                Err(err) => {
                    crate::log!("task record {name} unreadable: {err}");
                    None
                }
            }
        })
        .collect();
    out.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then(a.id.cmp(&b.id)));
    out
}

/// Whether instance `instance`'s daemon runs (its pid file names a live
/// process; spec 009 `other_daemons`).
pub fn instance_alive(root: &Path, instance: &str) -> bool {
    std::fs::read_to_string(root.join("run").join(instance).join("daemon.pid"))
        .ok()
        .and_then(|p| p.trim().parse::<u32>().ok())
        .is_some_and(crate::daemon::alive)
}

/// What a daemon does with a record it finds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ownership {
    Own,
    /// Another running daemon's.
    Foreign,
    /// Its owner is gone: this daemon takes it over.
    Adopt,
}

pub fn ownership(r: &Record, me: &str, alive: impl Fn(&str) -> bool) -> Ownership {
    if r.instance == me {
        Ownership::Own
    } else if alive(&r.instance) {
        Ownership::Foreign
    } else {
        Ownership::Adopt
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use divider_proto::task::Tracker;

    pub(crate) fn sample(id: &str, instance: &str) -> Record {
        Record {
            format: FORMAT,
            id: id.into(),
            issue: IssueRef {
                tracker: Tracker::Jira,
                account: "jira:acme.atlassian.net".into(),
                key: "PROJ-1".into(),
                url: "https://acme.atlassian.net/browse/PROJ-1".into(),
            },
            title: "Fix".into(),
            repo: "/r".into(),
            base: Some("main".into()),
            base_sha: "abc".into(),
            branch: Some("PROJ-1-fix".into()),
            worktree: Some("/r.worktrees/PROJ-1-fix".into()),
            agent: vec!["claude".into()],
            created_branch: true,
            created_worktree: true,
            instance: instance.into(),
            session: Some(1),
            session_state: SessionState::Running,
            exit_code: None,
            prompt: "p".into(),
            prompt_state: PromptState::Waiting,
            prompt_error: None,
            delivered_turn: None,
            write_back: WriteBackSettings::default(),
            last_written_head: None,
            written: false,
            finish_transition_done: false,
            entries: Vec::new(),
            next_seq: 1,
            credential: Credential::Held,
            created_ms: 1,
            updated_ms: 1,
            extra: Map::new(),
        }
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("taskrec-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn round_trip_keeps_unknown_fields_and_ignores_torn_files() {
        let d = dir("rt");
        let mut r = sample("0a1b2c3d", "me");
        r.extra.insert("future".into(), serde_json::json!({"x": 1}));
        save(&d, &r).unwrap();
        // A torn temporary file and junk are ignored.
        std::fs::write(d.join(".0a1b2c3d.1.1.tmp"), b"{\"format\":").unwrap();
        std::fs::write(d.join("zzzzzzzz.json"), b"{}").unwrap();
        std::fs::write(d.join("0000000f.json"), b"{not json").unwrap();
        let all = load_all(&d);
        assert_eq!(all, vec![r.clone()]);
        let text = std::fs::read_to_string(path(&d, "0a1b2c3d")).unwrap();
        assert!(text.contains("\"future\""));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path(&d, "0a1b2c3d"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
            let dmode = std::fs::metadata(&d).unwrap().permissions().mode();
            assert_eq!(dmode & 0o777, 0o700);
        }
        remove(&d, "0a1b2c3d").unwrap();
        remove(&d, "0a1b2c3d").unwrap();
        assert!(load_all(&d).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ownership_and_adoption() {
        let r = sample("0a1b2c3d", "old");
        assert_eq!(ownership(&r, "old", |_| true), Ownership::Own);
        assert_eq!(ownership(&r, "new", |_| true), Ownership::Foreign);
        assert_eq!(ownership(&r, "new", |_| false), Ownership::Adopt);
        let d = dir("alive");
        std::fs::create_dir_all(d.join("run/live")).unwrap();
        std::fs::write(
            d.join("run/live/daemon.pid"),
            std::process::id().to_string(),
        )
        .unwrap();
        std::fs::create_dir_all(d.join("run/dead")).unwrap();
        std::fs::write(d.join("run/dead/daemon.pid"), "999999999").unwrap();
        assert!(instance_alive(&d, "live"));
        assert!(!instance_alive(&d, "dead"));
        assert!(!instance_alive(&d, "never"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ids_and_pruning() {
        let id = new_id();
        assert!(valid_id(&id), "{id}");
        assert!(!valid_id("0A1B2C3D") && !valid_id("abc") && !valid_id("../../x1"));
        let mut r = sample("0a1b2c3d", "me");
        for seq in 1..=60 {
            r.entries.push(WriteBackEntry {
                seq,
                kind: divider_proto::task::EntryKind::Comment,
                marker: String::new(),
                facts: None,
                target: None,
                state: if seq == 60 {
                    EntryState::Pending
                } else {
                    EntryState::Posted
                },
                attempts: 1,
                first_ms: 0,
                next_ms: 0,
                in_flight: false,
                last_error: None,
                link: None,
                posted_ms: None,
                transitions_available: None,
            });
        }
        r.prune();
        assert_eq!(r.entries.len(), 51);
        assert_eq!(r.entries[0].seq, 10);
        assert_eq!(r.open_entries(), 1);
    }
}
