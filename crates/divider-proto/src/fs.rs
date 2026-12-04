//! Remote files (spec 015 contracts/protocol.md, contracts/streams.md):
//! the `fs.*` methods' params and results, `fs.changed`, and the stream
//! kinds `fs.read`, `fs.write` and `fs.search` with their JSON lines. Every
//! object ignores unknown fields, so later specs can add some.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::rpc::{RpcError, code};

pub const STREAM_FS_READ: &str = "fs.read";
pub const STREAM_FS_WRITE: &str = "fs.write";
pub const STREAM_FS_SEARCH: &str = "fs.search";

/// Entries per `fs.list` page (default and maximum).
pub const LIST_PAGE_MAX: u32 = 5_000;
/// Paths per `fs.stat` / `fs.watch` request.
pub const PATHS_MAX: usize = 1_000;
pub const FIND_LIMIT_MAX: u16 = 200;
pub const FIND_LIMIT_DEFAULT: u16 = 50;
pub const INDEX_MAX_FILES: usize = 300_000;
pub const SEARCH_MAX_MATCHES: u32 = 10_000;
pub const SEARCH_MAX_PER_FILE: usize = 100;
pub const SEARCH_LINE_MAX: usize = 500;
pub const SEARCH_QUERY_MAX: usize = 1_000;
pub const SEARCH_INCLUDE_MAX: usize = 20;
/// Files up to this size are hashed for their version tag.
pub const HASH_MAX: u64 = 16 * 1024 * 1024;
/// Free space an upload must leave on the host.
pub const FREE_RESERVE: u64 = 64 * 1024 * 1024;
/// Watched paths per daemon.
pub const WATCH_MAX: usize = 4_096;
/// Longest JSON error object in a stream close message.
pub const CLOSE_MESSAGE_MAX: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EntryKind {
    File,
    Dir,
    Symlink,
    Other,
}

/// What a link points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkTarget {
    File,
    Dir,
    Missing,
    Other,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// One folder entry, or a stat result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    /// Absolute host path.
    pub path: String,
    pub kind: EntryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<LinkTarget>,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub mtime_ms: u64,
    #[serde(default)]
    pub ignored: bool,
    /// The name is not valid Unicode: shown with U+FFFD, operations refused.
    #[serde(default, skip_serializing_if = "is_false")]
    pub lossy: bool,
    /// Unix permission bits; absent on Windows hosts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<u32>,
}

impl Entry {
    /// A folder, or a link to one.
    pub fn is_dir(&self) -> bool {
        self.kind == EntryKind::Dir
            || (self.kind == EntryKind::Symlink && self.target == Some(LinkTarget::Dir))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostPlatform {
    Unix,
    Windows,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsInfo {
    pub home: String,
    pub platform: HostPlatform,
}

fn list_limit() -> u32 {
    LIST_PAGE_MAX
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListParams {
    pub path: String,
    #[serde(default)]
    pub offset: u32,
    #[serde(default = "list_limit")]
    pub limit: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListResult {
    pub path: String,
    pub entries: Vec<Entry>,
    pub total: u32,
    /// The folder itself is ignored (then every entry is).
    #[serde(default)]
    pub ignored: bool,
}

/// `fs.stat`, `fs.watch` and `fs.unwatch` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PathsParams {
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatResult {
    pub entries: Vec<Option<Entry>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchResult {
    pub watching: Vec<String>,
    #[serde(default)]
    pub refused: Vec<Refused>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CreateKind {
    File,
    Dir,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateParams {
    pub dir: String,
    pub name: String,
    pub kind: CreateKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameParams {
    pub path: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveParams {
    pub path: String,
    pub dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteParams {
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteResult {
    pub deleted: u64,
}

fn find_limit() -> u16 {
    FIND_LIMIT_DEFAULT
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindParams {
    pub root: String,
    pub query: String,
    #[serde(default = "find_limit")]
    pub limit: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindItem {
    /// Path relative to the root, with the host's separator.
    pub rel: String,
    pub path: String,
    pub score: u32,
    /// Char indices into `rel`, ascending.
    #[serde(default)]
    pub positions: Vec<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindResult {
    pub items: Vec<FindItem>,
    pub matched: u32,
    pub indexed: u32,
    /// The first walk of the root finished.
    pub complete: bool,
    /// The walk stopped at `INDEX_MAX_FILES`.
    #[serde(default)]
    pub capped: bool,
}

/// Notification `fs.changed`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FsChanged {
    #[serde(default)]
    pub paths: Vec<String>,
    /// Notifications were lost: re-read every watched path.
    #[serde(default)]
    pub rescan: bool,
}

/// Stream kind `fs.read`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadParams {
    pub path: String,
    #[serde(default)]
    pub offset: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub if_match: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub archive: bool,
}

/// `fs.read`'s first line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ReadHeader {
    File {
        size: u64,
        etag: String,
        binary: bool,
        mtime_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<u32>,
    },
    Archive {
        /// Regular files and their total size, for progress.
        files: u64,
        bytes: u64,
    },
}

/// Stream kind `fs.write`. `if_match`: a tag (replace that version), `"*"`
/// (replace or create), absent/null (create only).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteParams {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default)]
    pub if_match: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<u32>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub keep_both: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub archive: bool,
    /// Archives: total size of the files, for the free-space check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
}

/// `fs.write`'s first daemon line: where the client continues.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteStart {
    pub offset: u64,
}

/// `fs.write`'s last line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteResult {
    pub entry: Entry,
    #[serde(default)]
    pub etag: Option<String>,
    #[serde(default)]
    pub skipped_links: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaseMode {
    #[default]
    Smart,
    Sensitive,
    Insensitive,
}

/// Stream kind `fs.search`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchParams {
    pub root: String,
    pub query: String,
    #[serde(default)]
    pub regex: bool,
    #[serde(default)]
    pub case: CaseMode,
    #[serde(default)]
    pub word: bool,
    #[serde(default)]
    pub include: Vec<String>,
    #[serde(default)]
    pub ignored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchMatch {
    /// 1-based line number.
    pub line: u32,
    pub text: String,
    /// Byte ranges into `text`.
    #[serde(default)]
    pub ranges: Vec<[u32; 2]>,
}

/// One file's matches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchFile {
    /// Relative to the root, host separator.
    pub file: String,
    pub path: String,
    pub matches: Vec<SearchMatch>,
    #[serde(default)]
    pub more: bool,
}

/// `fs.search`'s last line.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchSummary {
    pub done: bool,
    pub files: u32,
    pub matches: u32,
    pub searched: u64,
    pub truncated: bool,
    pub ms: u32,
}

/// A line of `fs.search`: a file's matches or the summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SearchLine {
    Done(SearchSummary),
    File(SearchFile),
}

/// The close message of a refused or failed `fs.*` stream: the error
/// object as JSON, at most `CLOSE_MESSAGE_MAX` bytes (`data` is dropped
/// when it does not fit).
pub fn close_message(e: &RpcError) -> String {
    let full = serde_json::to_string(e).expect("error serializes");
    if full.len() <= CLOSE_MESSAGE_MAX {
        return full;
    }
    let mut message = e.message.clone();
    while message.len() > CLOSE_MESSAGE_MAX - 64 {
        message.pop();
    }
    serde_json::to_string(&RpcError::new(e.code, message)).expect("error serializes")
}

/// An `fs.*` stream's close message as an error; plain text becomes
/// `FS_IO_ERROR` with the text.
pub fn parse_close_message(message: &str) -> RpcError {
    match serde_json::from_str::<RpcError>(message) {
        Ok(e) => e,
        Err(_) => RpcError::new(code::FS_IO_ERROR, message),
    }
}

/// `data` of an error, as a typed value.
pub fn error_data<T: for<'de> Deserialize<'de>>(e: &RpcError) -> Option<T> {
    e.data
        .clone()
        .and_then(|d: Value| serde_json::from_value(d).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn round<T: Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug>(v: T) {
        let s = serde_json::to_string(&v).unwrap();
        assert_eq!(serde_json::from_str::<T>(&s).unwrap(), v, "{s}");
    }

    fn entry() -> Entry {
        Entry {
            name: "a.rs".into(),
            path: "/p/a.rs".into(),
            kind: EntryKind::File,
            target: None,
            size: 3,
            mtime_ms: 7,
            ignored: false,
            lossy: false,
            mode: Some(0o644),
        }
    }

    #[test]
    fn every_type_round_trips() {
        round(entry());
        round(FsInfo {
            home: "/h".into(),
            platform: HostPlatform::Windows,
        });
        round(ListResult {
            path: "/p".into(),
            entries: vec![entry()],
            total: 1,
            ignored: true,
        });
        round(StatResult {
            entries: vec![Some(entry()), None],
        });
        round(WatchResult {
            watching: vec!["/p".into()],
            refused: vec![Refused {
                path: "/q".into(),
                reason: "limit".into(),
            }],
        });
        round(CreateParams {
            dir: "/p".into(),
            name: "x".into(),
            kind: CreateKind::Dir,
        });
        round(FindResult {
            items: vec![FindItem {
                rel: "src/main.rs".into(),
                path: "/p/src/main.rs".into(),
                score: 9,
                positions: vec![4, 5],
            }],
            matched: 1,
            indexed: 2,
            complete: true,
            capped: false,
        });
        round(FsChanged {
            paths: vec!["/p".into()],
            rescan: false,
        });
        round(ReadHeader::File {
            size: 1,
            etag: "t".into(),
            binary: false,
            mtime_ms: 2,
            mode: None,
        });
        round(ReadHeader::Archive { files: 1, bytes: 2 });
        round(WriteResult {
            entry: entry(),
            etag: None,
            skipped_links: 2,
        });
        round(SearchLine::File(SearchFile {
            file: "a".into(),
            path: "/p/a".into(),
            matches: vec![SearchMatch {
                line: 1,
                text: "x".into(),
                ranges: vec![[0, 1]],
            }],
            more: false,
        }));
        round(SearchLine::Done(SearchSummary {
            done: true,
            ..Default::default()
        }));
    }

    #[test]
    fn defaults_and_skip_rules() {
        let e: Entry =
            serde_json::from_value(json!({"name": "a", "path": "/a", "kind": "dir"})).unwrap();
        assert!(!e.ignored && !e.lossy && e.mode.is_none() && e.is_dir());
        let s = serde_json::to_value(entry()).unwrap();
        assert!(s.get("lossy").is_none() && s.get("target").is_none());
        let l: ListParams = serde_json::from_value(json!({"path": "~"})).unwrap();
        assert_eq!((l.offset, l.limit), (0, LIST_PAGE_MAX));
        let f: FindParams = serde_json::from_value(json!({"root": "~", "query": "m"})).unwrap();
        assert_eq!(f.limit, 50);
        let s: SearchParams = serde_json::from_value(json!({"root": "~", "query": "m"})).unwrap();
        assert_eq!(s.case, CaseMode::Smart);
        // `if_match` absent = null = create only; a tag and `keep_both`
        // together are representable (the daemon refuses them).
        let w: WriteParams = serde_json::from_value(json!({"path": "/a"})).unwrap();
        assert_eq!(w.if_match, None);
        let w: WriteParams =
            serde_json::from_value(json!({"path": "/a", "if_match": "t", "keep_both": true}))
                .unwrap();
        assert!(w.keep_both && w.if_match.as_deref() == Some("t"));
        assert_eq!(serde_json::to_value(&w).unwrap()["if_match"], "t");
    }

    #[test]
    fn close_messages_carry_the_error_object() {
        let e = RpcError::new(code::FS_CONFLICT, "changed").with_data(json!({"etag": null}));
        assert_eq!(parse_close_message(&close_message(&e)), e);
        let plain = parse_close_message("disk on fire");
        assert_eq!(
            (plain.code, plain.message.as_str()),
            (code::FS_IO_ERROR, "disk on fire")
        );
        let long = RpcError::new(code::FS_IO_ERROR, "x".repeat(10_000)).with_data(json!(1));
        let m = close_message(&long);
        assert!(m.len() <= CLOSE_MESSAGE_MAX);
        assert_eq!(parse_close_message(&m).code, code::FS_IO_ERROR);
    }

    #[test]
    fn v1_error_bytes_unchanged() {
        let e = RpcError::new(code::FS_NOT_FOUND, "gone");
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"code":71,"message":"gone"}"#
        );
    }
}
