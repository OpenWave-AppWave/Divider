//! Agent changes (spec 017 contracts/protocol.md): the `changes.*` methods'
//! params and results, `changes.changed`, and the `changes.diff` stream
//! kind's header line. Every object ignores unknown fields.

use std::time::Duration;

use serde::{Deserialize, Serialize};

pub const STREAM_CHANGES_DIFF: &str = "changes.diff";

/// Entries per `changes.list` answer.
pub const MAX_ENTRIES: usize = 5_000;
/// Largest patch sent by `changes.diff`.
pub const MAX_PATCH: usize = 4 << 20;
/// Untracked files above this size are not captured in checkpoints.
pub const MAX_CAPTURE_FILE: u64 = 16 << 20;
/// More new files than this in one capture → the capture is skipped.
pub const MAX_NEW_FILES: usize = 10_000;
/// More excluded large files than this → the capture is skipped.
pub const MAX_SKIPPED: usize = 100;
/// Turns kept per live session namespace.
pub const KEEP_TURNS: usize = 200;
/// Days ended namespaces and revert backups are kept.
pub const KEEP_DAYS: u64 = 7;
/// Longest wait of a hook's `status.report` for the start checkpoint.
pub const HOOK_WAIT: Duration = Duration::from_secs(2);
/// Watched repositories per connection.
pub const MAX_WATCHED: usize = 16;
/// Longest `path` parameter.
pub const MAX_PATH: usize = 4_096;

fn is_false(b: &bool) -> bool {
    !*b
}

/// Which change set: since HEAD, one turn of a session, or a revert backup
/// (restore only).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Scope {
    Head,
    Turn { ns: String, turn: u64 },
    Backup { backup: String },
}

impl Scope {
    /// The `INVALID_PARAMS` message when a field breaks its rule.
    pub fn check(&self) -> Result<(), String> {
        match self {
            Scope::Head => Ok(()),
            Scope::Turn { ns, turn } => {
                if !valid_ns(ns) {
                    return Err("ns is <16 hex digits>-<session id>".into());
                }
                if *turn == 0 {
                    return Err("turn is 1 or more".into());
                }
                Ok(())
            }
            Scope::Backup { backup } => {
                if valid_oid(backup) {
                    Ok(())
                } else {
                    Err("backup is a 40 or 64 hex digit commit".into())
                }
            }
        }
    }
}

/// `<16 lowercase hex>-<1..20 digits>`.
pub fn valid_ns(ns: &str) -> bool {
    let Some((lineage, sid)) = ns.split_once('-') else {
        return false;
    };
    lineage.len() == 16
        && lineage
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && (1..=20).contains(&sid.len())
        && sid.bytes().all(|b| b.is_ascii_digit())
}

/// A full SHA-1 or SHA-256 object id in lowercase hex.
pub fn valid_oid(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64)
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A repo-relative path parameter: `/` separators, no leading `/`, no
/// `.`/`..`/empty components, no NUL or backslash, ≤ 4,096 bytes.
pub fn check_path(path: &str) -> Result<(), String> {
    if path.is_empty() || path.len() > MAX_PATH {
        return Err(format!("path has 1-{MAX_PATH} bytes"));
    }
    if path.contains('\0') {
        return Err("path contains NUL".into());
    }
    if path
        .split('/')
        .any(|c| c.is_empty() || c == "." || c == "..")
    {
        return Err("path is repo-relative with / and no empty, . or .. parts".into());
    }
    Ok(())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub unborn: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Changed,
    Untracked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    Typechange,
    Conflicted,
    Submodule,
}

impl ChangeKind {
    /// The one-letter column (`?` is drawn by the caller for untracked).
    pub fn letter(self) -> char {
        match self {
            ChangeKind::Modified => 'M',
            ChangeKind::Added => 'A',
            ChangeKind::Deleted => 'D',
            ChangeKind::Renamed => 'R',
            ChangeKind::Copied => 'C',
            ChangeKind::Typechange => 'T',
            ChangeKind::Conflicted => 'U',
            ChangeKind::Submodule => 'S',
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            ChangeKind::Modified => "modified",
            ChangeKind::Added => "added",
            ChangeKind::Deleted => "deleted",
            ChangeKind::Renamed => "renamed",
            ChangeKind::Copied => "copied",
            ChangeKind::Typechange => "type changed",
            ChangeKind::Conflicted => "conflicted",
            ChangeKind::Submodule => "submodule",
        }
    }
}

/// One changed file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeEntry {
    /// Repo-relative, `/` separators.
    pub path: String,
    /// Absolute host-native path.
    pub abs: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    pub group: Group,
    pub kind: ChangeKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dels: Option<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub binary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub skipped: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub lossy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToKind {
    /// The working tree now (scope head).
    Work,
    /// The turn's end checkpoint.
    End,
    /// The namespace's next checkpoint (interrupted turn).
    Next,
    /// A live tree of the working files now (running or interrupted turn).
    Live,
}

/// What the newer side of a list is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToSide {
    pub kind: ToKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<u64>,
}

/// `changes.list` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListParams {
    pub root: String,
    pub scope: Scope,
}

/// `changes.list` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListResult {
    pub root: String,
    pub head: HeadInfo,
    pub scope: Scope,
    pub entries: Vec<ChangeEntry>,
    pub total: u32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub capped: bool,
    pub to: ToSide,
    /// The reason a capture of this turn was skipped (no files listed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `changes.turns`, `changes.watch`, `changes.unwatch` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootParams {
    pub root: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnState {
    Running,
    Ended,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Turn {
    pub turn: u64,
    pub state: TurnState,
    pub start_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub files: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adds: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dels: Option<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub late: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overlap: Vec<String>,
    #[serde(default)]
    pub skipped: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Namespace {
    pub ns: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<u64>,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub ended: bool,
    /// Newest first.
    pub turns: Vec<Turn>,
}

/// `changes.turns` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnsResult {
    pub root: String,
    pub namespaces: Vec<Namespace>,
}

/// One side of a file diff: blob id and git mode (`100644`, `100755`,
/// `120000`, `160000`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Side {
    pub blob: String,
    pub mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hunk {
    pub old_start: u32,
    pub old_lines: u32,
    pub new_start: u32,
    pub new_lines: u32,
    /// The exact `@@ … @@` line.
    pub header: String,
}

/// Whether the file or its hunks can be reverted, and why not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Restorable {
    #[serde(default)]
    pub file: bool,
    #[serde(default)]
    pub hunks: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `changes.diff` stream params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffParams {
    pub root: String,
    pub scope: Scope,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
}

/// The first line of a `changes.diff` stream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffHeader {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    #[serde(default)]
    pub old: Option<Side>,
    #[serde(default)]
    pub new: Option<Side>,
    #[serde(default)]
    pub current: Option<Side>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_size: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub binary: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub too_large: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub skipped: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub submodule: bool,
    #[serde(default)]
    pub hunks: Vec<Hunk>,
    #[serde(default)]
    pub restore: Restorable,
    pub patch_len: u64,
}

impl DiffHeader {
    /// Both sides absent or equal: the file is not changed in the scope.
    pub fn unchanged(&self) -> bool {
        self.old == self.new && !self.skipped && !self.too_large && self.patch_len == 0
    }
}

/// `changes.restore` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreParams {
    pub root: String,
    pub scope: Scope,
    pub path: String,
    /// The working file's blob the caller saw; `None` = absent.
    pub expect: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hunk: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hunk_header: Option<String>,
}

/// `changes.restore` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestoreResult {
    pub path: String,
    pub abs: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub deleted: bool,
    /// The working file's blob after the restore; `None` = deleted.
    pub current: Option<String>,
    /// The backup commit (undo = restore from `Scope::Backup`).
    pub backup: String,
}

/// `changes.watch` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchResult {
    pub root: String,
}

/// `changes.changed` notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangesChanged {
    pub root: String,
    #[serde(default)]
    pub list: bool,
    #[serde(default)]
    pub turns: bool,
}

/// `data.reason` words of `CHANGES_NOT_RESTORABLE`.
pub mod reason {
    pub const SUBMODULE: &str = "submodule";
    pub const NOT_CAPTURED: &str = "not_captured";
    pub const LOSSY_NAME: &str = "lossy_name";
    pub const SYMLINK: &str = "symlink";
    pub const OUTSIDE: &str = "outside";
    pub const CONVERTED: &str = "converted";
    pub const BINARY: &str = "binary";
    pub const BUSY: &str = "busy";
    pub const PERMISSION: &str = "permission";
    pub const IO: &str = "io";
    /// The file did not change in the scope (nothing to revert).
    pub const UNCHANGED: &str = "unchanged";
    /// The file changed after the scope (hunks would not match).
    pub const LATER_CHANGES: &str = "later_changes";
}

/// A reason word in a sentence for people.
pub fn reason_words(reason: &str) -> &'static str {
    match reason {
        reason::SUBMODULE => "it is a submodule",
        reason::NOT_CAPTURED => "it was not captured (larger than 16 MB)",
        reason::LOSSY_NAME => "its name is not valid UTF-8",
        reason::SYMLINK => "symbolic links cannot be restored on this host",
        reason::OUTSIDE => "it is outside the working tree",
        reason::CONVERTED => "git converts its line endings or content",
        reason::BINARY => "it is a binary file",
        reason::BUSY => "it is in use by another program",
        reason::PERMISSION => "permission was denied",
        reason::UNCHANGED => "it did not change",
        reason::LATER_CHANGES => "it changed again after this turn",
        _ => "it cannot be restored",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn scope_round_trips_and_validates() {
        for (s, j) in [
            (Scope::Head, json!({"kind": "head"})),
            (
                Scope::Turn {
                    ns: "0123456789abcdef-4".into(),
                    turn: 12,
                },
                json!({"kind": "turn", "ns": "0123456789abcdef-4", "turn": 12}),
            ),
            (
                Scope::Backup {
                    backup: "a".repeat(40),
                },
                json!({"kind": "backup", "backup": "a".repeat(40)}),
            ),
        ] {
            assert_eq!(serde_json::to_value(&s).unwrap(), j);
            assert_eq!(serde_json::from_value::<Scope>(j).unwrap(), s);
            assert!(s.check().is_ok());
        }
        let bad = [
            Scope::Turn {
                ns: "0123456789ABCDEF-4".into(),
                turn: 1,
            },
            Scope::Turn {
                ns: "0123456789abcdef-".into(),
                turn: 1,
            },
            Scope::Turn {
                ns: "0123456789abcdef-4".into(),
                turn: 0,
            },
            Scope::Turn {
                ns: "abc-4".into(),
                turn: 1,
            },
            Scope::Backup {
                backup: "g".repeat(40),
            },
            Scope::Backup {
                backup: "a".repeat(41),
            },
        ];
        for s in bad {
            assert!(s.check().is_err(), "{s:?}");
        }
        assert!(valid_oid(&"0".repeat(64)));
    }

    #[test]
    fn paths_follow_the_repo_relative_rule() {
        assert!(check_path("src/main.rs").is_ok());
        for p in ["", "/abs", "a//b", "a/./b", "../x", "a/..", "a\0b", "x/"] {
            assert!(check_path(p).is_err(), "{p:?}");
        }
        assert!(check_path(&"a".repeat(MAX_PATH + 1)).is_err());
    }

    #[test]
    fn optional_fields_are_skipped_and_unknown_ones_ignored() {
        let e = ChangeEntry {
            path: "a".into(),
            abs: "/r/a".into(),
            old_path: None,
            group: Group::Untracked,
            kind: ChangeKind::Added,
            adds: None,
            dels: None,
            binary: false,
            size: Some(3),
            skipped: false,
            lossy: false,
        };
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(
            v,
            json!({"path": "a", "abs": "/r/a", "group": "untracked", "kind": "added", "size": 3})
        );
        let mut more = v.clone();
        more["future"] = json!(1);
        assert_eq!(serde_json::from_value::<ChangeEntry>(more).unwrap(), e);

        let h = DiffHeader {
            path: "a".into(),
            patch_len: 0,
            ..DiffHeader::default()
        };
        let v = serde_json::to_value(&h).unwrap();
        assert_eq!(v["old"], json!(null));
        assert!(v.get("binary").is_none());
        assert_eq!(serde_json::from_value::<DiffHeader>(v).unwrap(), h);
        assert!(h.unchanged());

        let r = RestoreParams {
            root: "/r".into(),
            scope: Scope::Head,
            path: "a".into(),
            expect: None,
            hunk: None,
            hunk_header: None,
        };
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["expect"], json!(null));
        assert!(v.get("hunk").is_none());
        assert_eq!(serde_json::from_value::<RestoreParams>(v).unwrap(), r);
    }

    #[test]
    fn results_round_trip() {
        let t = TurnsResult {
            root: "/r".into(),
            namespaces: vec![Namespace {
                ns: "0123456789abcdef-1".into(),
                session: Some(1),
                name: "claude-1".into(),
                agent: Some("claude".into()),
                ended: false,
                turns: vec![Turn {
                    turn: 2,
                    state: TurnState::Ended,
                    start_ms: 1,
                    end_ms: Some(2),
                    files: Some(1),
                    adds: Some(3),
                    dels: Some(0),
                    late: true,
                    overlap: vec!["reviewer".into()],
                    skipped: 0,
                    error: None,
                }],
            }],
        };
        let s = serde_json::to_string(&t).unwrap();
        assert_eq!(serde_json::from_str::<TurnsResult>(&s).unwrap(), t);
        let c = ChangesChanged {
            root: "/r".into(),
            list: true,
            turns: false,
        };
        let s = serde_json::to_string(&c).unwrap();
        assert_eq!(serde_json::from_str::<ChangesChanged>(&s).unwrap(), c);
    }
}
