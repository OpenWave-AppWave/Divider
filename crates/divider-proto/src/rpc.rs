//! JSON-RPC 2.0 control messages and the typed parameters of each method.
//! See `specs/002-daemon-ssh-reattach/contracts/rpc-methods.md`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::frame::{Frame, FrameError};
pub use crate::hosts::*;

/// Wire protocol version, exchanged in `hello`. Bump on any change that
/// cannot be expressed as a capability.
pub const PROTOCOL_VERSION: u32 = 2;
/// Oldest protocol a daemon still serves (specs/009 contracts/protocol-v2.md).
pub const MIN_PROTOCOL: u32 = 1;

/// The version a connection uses when the client speaks up to `client`, or
/// `None` when the client is too old.
pub fn negotiate(client: u32) -> Option<u32> {
    (client >= MIN_PROTOCOL).then(|| client.min(PROTOCOL_VERSION))
}

/// Optional protocol features, announced in `hello` by both sides; only
/// common ones are used (protocol 2).
pub mod capability {
    /// Byte streams: frame kinds 8–11.
    pub const STREAMS: &str = "streams";
    /// `daemon.handover` and `HelloResult.lineage`.
    pub const HANDOVER: &str = "handover";
    /// Sessions of other running daemons, `SessionInfo.instance`.
    pub const INSTANCES: &str = "instances";
    /// Key grants in `session.create`, `SessionInfo.keys`, `vault.*`
    /// methods (spec 010).
    pub const VAULT: &str = "vault";
    /// Host lists and daemon host links: `host.*`, `session.list {host}`,
    /// `session.create {on}`, `SessionInfo.{remote,origin}` (spec 011).
    pub const HOSTS: &str = "hosts";
    /// Screenshot and file paste (spec 012): stream kind `paste.put`,
    /// `session.paste`, `SessionInfo.last_input_ms`. Needs `streams`.
    pub const PASTE: &str = "paste";
    /// `daemon.retire`: a newer daemon stops this older, empty one (spec
    /// 013). Announced by daemons and by their relay connections only.
    pub const RETIRE: &str = "retire";
    /// Usage and subscription limits (spec 014): `status.subscribe
    /// {usage}`, `usage.get`, `usage.report`, `usage.snapshot`,
    /// `usage.changed`.
    pub const USAGE: &str = "usage";
    /// Remote files (spec 015): `fs.*` methods, notification `fs.changed`,
    /// stream kinds `fs.read`, `fs.write`, `fs.search`. Needs `streams`.
    pub const FILES: &str = "files";
    /// Language servers on the host (spec 016): `lsp.*` methods and stream
    /// kind `lsp`. Used only together with `files` and `streams`.
    pub const LSP: &str = "lsp";
    /// Agent changes (spec 017): `changes.*` methods, notification
    /// `changes.changed`, stream kind `changes.diff`. Needs `streams`.
    pub const CHANGES: &str = "changes";
    /// Port forwarding (spec 018): `ports.*` methods and notifications,
    /// stream kind `port.connect`. Needs `streams`.
    pub const PORTS: &str = "ports";
    /// Session history search (spec 019): stream kind `history.search`,
    /// `history.{state,read,locate,forget}`, `session.record`,
    /// `CreateOptions.record`, `SessionInfo.record`. Needs `streams`.
    pub const HISTORY: &str = "history";
    /// Tasks from tracker issues (spec 020): `tracker.*`, `task.*`,
    /// `SessionInfo.task`.
    pub const TASKS: &str = "tasks";
    /// Video and audio details on the host (spec 022): stream kind
    /// `media.probe`. Used only with `files` and `streams`.
    pub const MEDIA: &str = "media";
    /// "Open in browser" (spec 022 research R17): `serve.start`,
    /// `serve.stop`, a static server reached through a `port.connect`
    /// forward. Used only with `ports` and `streams`.
    pub const SERVE: &str = "serve";
}

/// Method and notification names.
pub mod method {
    pub const HELLO: &str = "hello";
    pub const SESSION_LIST: &str = "session.list";
    pub const SESSION_CREATE: &str = "session.create";
    pub const SESSION_RENAME: &str = "session.rename";
    pub const SESSION_KILL: &str = "session.kill";
    pub const SESSION_ATTACH: &str = "session.attach";
    pub const SESSION_DETACH: &str = "session.detach";
    pub const SESSION_RESIZE: &str = "session.resize";
    /// Daemon → client: the session's size changed.
    pub const SESSION_RESIZED: &str = "session.resized";
    /// Daemon → client: the session's program exited.
    pub const SESSION_EXITED: &str = "session.exited";
    /// Daemon → client: this attachment was detached by someone else.
    pub const SESSION_DETACHED: &str = "session.detached";
    /// The owner is (not) looking at an attachment (spec 003).
    pub const SESSION_FOCUS: &str = "session.focus";
    /// Subscribe this connection to every session's status.
    pub const STATUS_SUBSCRIBE: &str = "status.subscribe";
    pub const STATUS_UNSUBSCRIBE: &str = "status.unsubscribe";
    /// Summary and records of one session.
    pub const STATUS_GET: &str = "status.get";
    /// A hook event about a session's agent (source `hook`).
    pub const STATUS_REPORT: &str = "status.report";
    /// Daemon → client: every session's status, first after `status.subscribe`.
    pub const STATUS_SNAPSHOT: &str = "status.snapshot";
    /// Daemon → client: a session's status changed.
    pub const STATUS_CHANGED: &str = "status.changed";
    /// Daemon → client: a session was removed.
    pub const STATUS_REMOVED: &str = "status.removed";
    /// Type text into a session like a human: paste, then Enter (spec 004).
    pub const SESSION_SEND: &str = "session.send";
    /// Press named keys in a session.
    pub const SESSION_KEYS: &str = "session.keys";
    /// A session's screen (and history) as plain text.
    pub const SESSION_READ: &str = "session.read";
    /// Until a session stops working, exits or prints something.
    pub const SESSION_WAIT: &str = "session.wait";
    /// A client's layout saved on this host (spec 005).
    pub const LAYOUT_GET: &str = "layout.get";
    pub const LAYOUT_SET: &str = "layout.set";
    /// Hand every session to another installed build (spec 009, Unix).
    pub const DAEMON_HANDOVER: &str = "daemon.handover";
    /// Key vault (spec 010 contracts/rpc.md).
    pub const VAULT_GRANTS: &str = "vault.grants";
    pub const VAULT_REVOKE: &str = "vault.revoke";
    pub const VAULT_AUDIT: &str = "vault.audit";
    pub const VAULT_RESOLVE: &str = "vault.resolve";
    /// Hosts the daemon's machine can reach, with link states (spec 011).
    pub const HOST_LIST: &str = "host.list";
    pub const HOST_CONNECT: &str = "host.connect";
    /// Paste text into a session without Enter (spec 012).
    pub const SESSION_PASTE: &str = "session.paste";
    /// Ask an older, empty daemon to exit (spec 013 contracts/rpc.md).
    pub const DAEMON_RETIRE: &str = "daemon.retire";
    /// One-shot usage of the host (spec 014).
    pub const USAGE_GET: &str = "usage.get";
    /// Claude Code status line and hook figures (spec 014).
    pub const USAGE_REPORT: &str = "usage.report";
    /// Notification: every account and session usage (spec 014).
    pub const USAGE_SNAPSHOT: &str = "usage.snapshot";
    /// Notification: changed accounts and session usage (spec 014).
    pub const USAGE_CHANGED: &str = "usage.changed";
    /// Remote files (spec 015 contracts/protocol.md).
    pub const FS_INFO: &str = "fs.info";
    pub const FS_LIST: &str = "fs.list";
    pub const FS_STAT: &str = "fs.stat";
    pub const FS_WATCH: &str = "fs.watch";
    pub const FS_UNWATCH: &str = "fs.unwatch";
    pub const FS_CREATE: &str = "fs.create";
    pub const FS_RENAME: &str = "fs.rename";
    pub const FS_MOVE: &str = "fs.move";
    pub const FS_DELETE: &str = "fs.delete";
    pub const FS_FIND: &str = "fs.find";
    /// Notification: watched paths changed (spec 015).
    pub const FS_CHANGED: &str = "fs.changed";
    pub const LSP_RESOLVE: &str = "lsp.resolve";
    pub const LSP_LIST: &str = "lsp.list";
    pub const LSP_STOP: &str = "lsp.stop";
    pub const LSP_LINES: &str = "lsp.lines";
    pub const CHANGES_LIST: &str = "changes.list";
    pub const CHANGES_TURNS: &str = "changes.turns";
    pub const CHANGES_RESTORE: &str = "changes.restore";
    pub const CHANGES_WATCH: &str = "changes.watch";
    pub const CHANGES_UNWATCH: &str = "changes.unwatch";
    /// Notification: a watched working tree's changes or turns changed (spec 017).
    pub const CHANGES_CHANGED: &str = "changes.changed";
    /// Port forwarding (spec 018 contracts/protocol.md).
    pub const PORTS_LIST: &str = "ports.list";
    pub const PORTS_SUBSCRIBE: &str = "ports.subscribe";
    pub const PORTS_UNSUBSCRIBE: &str = "ports.unsubscribe";
    /// Notification: every port, first after `ports.subscribe`.
    pub const PORTS_SNAPSHOT: &str = "ports.snapshot";
    /// Notification: a port appeared or changed.
    pub const PORTS_CHANGED: &str = "ports.changed";
    /// Notification: a port went away.
    pub const PORTS_REMOVED: &str = "ports.removed";
    /// Static server for "Open in browser" (spec 022 contracts/protocol.md).
    pub const SERVE_START: &str = "serve.start";
    pub const SERVE_STOP: &str = "serve.stop";
    /// Session history (spec 019 contracts/protocol.md).
    pub const HISTORY_STATE: &str = "history.state";
    pub const HISTORY_READ: &str = "history.read";
    pub const HISTORY_LOCATE: &str = "history.locate";
    pub const HISTORY_FORGET: &str = "history.forget";
    pub const SESSION_RECORD: &str = "session.record";
    /// Tracker calls run on the host (spec 020 contracts/rpc.md).
    pub const TRACKER_CHECK: &str = "tracker.check";
    pub const TRACKER_SEARCH: &str = "tracker.search";
    pub const TRACKER_ISSUE: &str = "tracker.issue";
    /// Tasks (spec 020).
    pub const TASK_REPO: &str = "task.repo";
    pub const TASK_CREATE: &str = "task.create";
    pub const TASK_LIST: &str = "task.list";
    pub const TASK_SHOW: &str = "task.show";
    pub const TASK_FINISH: &str = "task.finish";
    pub const TASK_RETRY: &str = "task.retry";
    pub const TASK_ARM: &str = "task.arm";
    pub const TASK_DELIVER: &str = "task.deliver";
    pub const TASK_WRITE_BACK: &str = "task.write_back";
    pub const TASK_REMOVE: &str = "task.remove";
    pub const TASK_CLEANUP: &str = "task.cleanup";
}

/// Error codes: JSON-RPC's own, then Divider's (positive).
pub mod code {
    pub const PARSE_ERROR: i64 = -32700;
    pub const INVALID_REQUEST: i64 = -32600;
    pub const METHOD_NOT_FOUND: i64 = -32601;
    pub const INVALID_PARAMS: i64 = -32602;
    pub const INTERNAL: i64 = -32603;
    pub const PROTOCOL_MISMATCH: i64 = 1;
    pub const NO_SUCH_SESSION: i64 = 2;
    pub const NAME_TAKEN: i64 = 3;
    pub const SPAWN_FAILED: i64 = 4;
    pub const CHANNEL_IN_USE: i64 = 5;
    /// `session.send` refused: the target is blocked (spec 004).
    pub const BLOCKED: i64 = 6;
    /// The session's program has exited.
    pub const EXITED: i64 = 7;
    /// The program did not become ready for input in time.
    pub const NOT_READY: i64 = 8;
    /// The owner's unsent draft did not clear in time.
    pub const DRAFT_PENDING: i64 = 9;
    /// The daemon is handing over to a new build: retry after reconnecting.
    pub const HANDOVER: i64 = 10;
    /// `daemon.handover` was refused.
    pub const HANDOVER_REFUSED: i64 = 11;
    /// Client side: the daemon did not negotiate `streams`.
    pub const STREAMS_UNSUPPORTED: i64 = 12;
    /// A key grant failed validation (spec 010); `data: {item, reason}`.
    pub const KEY_REJECTED: i64 = 20;
    /// A grant's project does not match the session's project.
    pub const KEY_PROJECT_MISMATCH: i64 = 21;
    /// `vault.revoke` matched nothing.
    pub const NO_SUCH_GRANT: i64 = 22;
    /// The host link cannot be (re)established within the deadline
    /// (spec 011); `data: {host, link: LinkInfo}`.
    pub const HOST_UNREACHABLE: i64 = 30;
    /// Key grants cannot travel over a host link.
    pub const KEYS_NOT_FORWARDED: i64 = 31;
    /// Client side: the daemon did not negotiate `hosts`.
    pub const HOSTS_UNSUPPORTED: i64 = 32;
    /// Client side: the daemon did not negotiate `paste` and `streams`
    /// (spec 012).
    pub const PASTE_UNSUPPORTED: i64 = 40;
    /// Client side: the daemon did not negotiate `usage` (spec 014).
    pub const USAGE_UNSUPPORTED: i64 = 60;
    /// Client side: the daemon did not negotiate `files` and `streams`
    /// (spec 015).
    pub const FILES_UNSUPPORTED: i64 = 70;
    /// The path (or its folder) does not exist.
    pub const FS_NOT_FOUND: i64 = 71;
    /// The destination exists; `data: {path}`.
    pub const FS_EXISTS: i64 = 72;
    /// Version tag mismatch, or changed while read; `data: {etag}`.
    pub const FS_CONFLICT: i64 = 73;
    pub const FS_PERMISSION_DENIED: i64 = 74;
    /// A folder where a file is needed, or the reverse.
    pub const FS_WRONG_KIND: i64 = 75;
    /// Not enough free space; `data: {needed, free}`.
    pub const FS_NO_SPACE: i64 = 76;
    pub const FS_INVALID_PATH: i64 = 77;
    /// In use by another program, or too many searches.
    pub const FS_BUSY: i64 = 78;
    pub const FS_IO_ERROR: i64 = 79;
    /// Client-side: the daemon did not negotiate `ports` (or `streams`).
    pub const PORTS_UNSUPPORTED: i64 = 80;
    /// Client-side: an explicitly requested local port cannot be bound.
    pub const LOCAL_PORT_UNAVAILABLE: i64 = 81;
    /// The host's listener table cannot be read.
    pub const PORT_SCAN_FAILED: i64 = 82;
    // 83–89 reserved (spec 018).
    /// Client side: the daemon did not negotiate `history` and `streams`
    /// (spec 019).
    pub const HISTORY_UNSUPPORTED: i64 = 90;
    /// A search query shorter than 3 characters.
    pub const QUERY_TOO_SHORT: i64 = 91;
    /// `session.record {record: true}` while the host turned recording off.
    pub const HISTORY_OFF: i64 = 92;
    /// Unknown, forgotten or expired history source, or a position outside it.
    pub const NO_SUCH_SOURCE: i64 = 93;
    /// `history.locate`: the line left the session's scrollback.
    pub const LINE_GONE: i64 = 94;
    // 95–99 reserved (spec 019).
    /// Client side only: the host offers no language features (spec 016).
    pub const LSP_UNSUPPORTED: i64 = 100;
    /// `data: {language?, tried}`.
    pub const LSP_NO_SERVER: i64 = 101;
    /// `data: {server, reason, stderr}`.
    pub const LSP_START_FAILED: i64 = 102;
    pub const LSP_SERVER_EXITED: i64 = 103;
    /// `data: {max}`.
    pub const LSP_LIMIT: i64 = 104;
    /// `data: {server?}`.
    pub const LSP_DISABLED: i64 = 105;
    // 106–109 reserved for later language-feature work.
    /// Client side only: the host offers no changes view (spec 017).
    pub const CHANGES_UNSUPPORTED: i64 = 110;
    pub const CHANGES_NOT_A_REPOSITORY: i64 = 111;
    /// `data: {found}` when a too-old git was found.
    pub const CHANGES_GIT_UNAVAILABLE: i64 = 112;
    /// `data: {stderr}`.
    pub const CHANGES_GIT_FAILED: i64 = 113;
    pub const CHANGES_NO_SUCH_TURN: i64 = 114;
    /// `data: {current}`.
    pub const CHANGES_CHANGED_SINCE: i64 = 115;
    /// `data: {reason}`.
    pub const CHANGES_NOT_RESTORABLE: i64 = 116;
    pub const CHANGES_GIT_TIMEOUT: i64 = 117;
    // 118–119 unused.
    /// Client side only: the host offers no tasks (spec 020).
    pub const TASKS_UNSUPPORTED: i64 = 120;
    /// The tracker refused the token, `gh` is missing or signed out, or no
    /// token is held.
    pub const TRACKER_AUTH: i64 = 121;
    /// `data: {retryable, status?}`.
    pub const TRACKER_FAILED: i64 = 122;
    pub const TRACKER_ISSUE_NOT_FOUND: i64 = 123;
    // 124 unused (CLI exit 124 means timeout).
    /// `data: {host, key}`.
    pub const TRACKER_DOMAIN: i64 = 125;
    /// `data: {reason}`.
    pub const TASK_REPO_INVALID: i64 = 126;
    /// `data: {path}`.
    pub const TASK_BRANCH_IN_USE: i64 = 127;
    pub const TASK_NOT_FOUND: i64 = 128;
    /// `data: {reasons}`.
    pub const TASK_REFUSED: i64 = 129;
    /// Client side only, or REFUSED by a daemon: `media` not negotiated
    /// (spec 022).
    pub const MEDIA_UNSUPPORTED: i64 = 140;
    /// `data: {tool, tried}`.
    pub const MEDIA_NO_TOOL: i64 = 141;
    /// `data: {stderr}`.
    pub const MEDIA_PROBE_FAILED: i64 = 142;
    /// `data: {seconds}`.
    pub const MEDIA_TIMEOUT: i64 = 143;
    pub const MEDIA_BUSY: i64 = 144;
    /// Client side only: the host offers no static server (spec 022).
    pub const SERVE_UNSUPPORTED: i64 = 145;
    /// 4 servers per connection or 16 per daemon are running.
    pub const SERVE_LIMIT: i64 = 146;
    // 147–149 reserved (spec 022).
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    /// Structured details (JSON-RPC `data`), e.g. the refused key of
    /// `KEY_REJECTED` (spec 010).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (code {})", self.message, self.code)
    }
}

impl std::error::Error for RpcError {}

/// One JSON-RPC 2.0 message. Batches are not used.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    Request {
        id: u64,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    Response {
        id: u64,
        result: Result<Value, RpcError>,
    },
}

#[derive(Serialize, Deserialize)]
struct Raw {
    jsonrpc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    params: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<RpcError>,
}

impl Message {
    pub fn request(id: u64, method: &str, params: impl Serialize) -> Self {
        Self::Request {
            id,
            method: method.to_owned(),
            params: serde_json::to_value(params).expect("params serialize"),
        }
    }

    pub fn notification(method: &str, params: impl Serialize) -> Self {
        Self::Notification {
            method: method.to_owned(),
            params: serde_json::to_value(params).expect("params serialize"),
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut raw = Raw {
            jsonrpc: "2.0".into(),
            id: None,
            method: None,
            params: None,
            result: None,
            error: None,
        };
        match self {
            Self::Request { id, method, params } => {
                raw.id = Some(*id);
                raw.method = Some(method.clone());
                raw.params = Some(params.clone());
            }
            Self::Notification { method, params } => {
                raw.method = Some(method.clone());
                raw.params = Some(params.clone());
            }
            Self::Response { id, result } => {
                raw.id = Some(*id);
                match result {
                    Ok(v) => raw.result = Some(v.clone()),
                    Err(e) => raw.error = Some(e.clone()),
                }
            }
        }
        serde_json::to_vec(&raw).expect("message serialize")
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, RpcError> {
        let raw: Raw = serde_json::from_slice(bytes).map_err(|e| {
            RpcError::new(code::PARSE_ERROR, format!("invalid JSON-RPC message: {e}"))
        })?;
        if raw.jsonrpc != "2.0" {
            return Err(RpcError::new(
                code::INVALID_REQUEST,
                "jsonrpc must be \"2.0\"",
            ));
        }
        let params = raw.params.unwrap_or(Value::Null);
        Ok(match (raw.method, raw.id) {
            (Some(method), Some(id)) => Self::Request { id, method, params },
            (Some(method), None) => Self::Notification { method, params },
            (None, Some(id)) => Self::Response {
                id,
                result: match raw.error {
                    Some(e) => Err(e),
                    None => Ok(raw.result.unwrap_or(Value::Null)),
                },
            },
            (None, None) => {
                return Err(RpcError::new(
                    code::INVALID_REQUEST,
                    "message has neither method nor id",
                ));
            }
        })
    }
}

/// Encodes `msg` as a control frame. A response too large for one frame is
/// replaced by an `INTERNAL` error response, so the peer still gets an
/// answer; other messages that are too large are an error.
pub fn control_frame(msg: &Message) -> Result<Vec<u8>, FrameError> {
    match Frame::Control(msg.encode()).to_bytes() {
        Err(e) => match msg {
            Message::Response { id, .. } => Frame::Control(
                Message::Response {
                    id: *id,
                    result: Err(RpcError::new(
                        code::INTERNAL,
                        format!("response too large: {e}"),
                    )),
                }
                .encode(),
            )
            .to_bytes(),
            _ => Err(e),
        },
        ok => ok,
    }
}

/// Parses method params, mapping failures to `INVALID_PARAMS`.
pub fn params<T: for<'de> Deserialize<'de>>(value: Value) -> Result<T, RpcError> {
    serde_json::from_value(value).map_err(|e| RpcError::new(code::INVALID_PARAMS, e.to_string()))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloParams {
    /// The highest protocol the client speaks.
    pub protocol: u32,
    pub client_version: String,
    /// Capabilities the client understands (protocol 2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HelloResult {
    /// The protocol this connection uses.
    pub protocol: u32,
    pub daemon_version: String,
    /// `<version>-<sha16>` of the running binary.
    pub instance: String,
    pub pid: u32,
    /// Sessions a previous daemon of this instance had when it ended
    /// without shutting down (host reboot, kill): they are gone.
    pub lost_sessions: u32,
    /// Other Divider daemons of this user still running on the host.
    pub other_daemons: Vec<String>,
    /// The daemon runs elevated (administrator) on Windows: a separate
    /// instance only elevated clients reach (spec 007). Absent: `false`.
    #[serde(default)]
    pub elevated: bool,
    /// Everything the daemon supports (protocol 2; empty from older daemons
    /// and on protocol-1 connections).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
    /// Identity of the session set, kept across handovers (spec 009):
    /// equal lineage means the same sessions behind the same ids.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub lineage: String,
}

impl HelloResult {
    /// Whether the daemon offers capability `name`.
    pub fn has(&self, name: &str) -> bool {
        self.capabilities.iter().any(|c| c == name)
    }

    /// Whether a reconnect reached the daemon holding `previous`'s sessions
    /// (spec 002: same process and build; spec 009: same lineage).
    pub fn same_sessions_as(&self, previous: &HelloResult) -> bool {
        if !previous.lineage.is_empty() || !self.lineage.is_empty() {
            return previous.lineage == self.lineage;
        }
        previous.pid == self.pid && previous.instance == self.instance
    }
}

/// Result of `daemon.retire` (spec 013 contracts/rpc.md).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetireResult {
    pub retired: bool,
    /// Why not, when `retired` is false.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Params of `daemon.handover` (spec 009 contracts/handover.md).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoverParams {
    /// Absolute path of the target build's binary.
    pub exe: String,
    /// The target's instance (`<version>-<sha16>`).
    pub instance: String,
    /// Capabilities of the target build (spec 010: a daemon holding keys
    /// hands over only to a build listing `vault`). Absent from 009 proxies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SessionState {
    Running,
    Exited,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: u64,
    pub name: String,
    /// argv; empty means the user's login shell.
    pub command: Vec<String>,
    pub cwd: String,
    pub cols: u16,
    pub rows: u16,
    pub state: SessionState,
    pub exit_code: Option<u32>,
    /// Unix epoch milliseconds.
    pub created_ms: u64,
    pub last_activity_ms: u64,
    /// Number of attached clients.
    pub attached: u32,
    /// Output position: bytes of the session's output stream (the program's
    /// output without OSC 7501 capability probes, spec 003).
    pub seq: u64,
    /// What the session's agent is doing (spec 003); default from an older daemon.
    #[serde(default)]
    pub status: SessionStatus,
    /// The session this one was started from (a helper's parent, spec 004).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<u64>,
    /// A helper that survives its parent's end.
    #[serde(default, skip_serializing_if = "is_false")]
    pub outlive: bool,
    /// Repository root of the session's start directory, else that
    /// directory (spec 005 spaces); empty from an older daemon.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project: String,
    /// The instance of the other running daemon that holds this session,
    /// shown through this one (spec 009); absent for own sessions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    /// Keys the session holds (spec 010): names and modes, never values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<KeyBadge>,
    /// Where a session reached through a host link runs (spec 011):
    /// cross-host helpers and `session.list {host}` items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteRef>,
    /// `"<host label>/<id> <name>"` of the session on another host that
    /// started this one through a host link (spec 011), ≤ 128 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// Unix ms of the owner's last input: typed in an attached client (not
    /// terminal replies) or `session.paste` (spec 012); 0 = never or an
    /// older daemon.
    #[serde(default)]
    pub last_input_ms: u64,
    /// Whether the session is being recorded into history now (spec 019);
    /// `true` from daemons without `history`, which clients ignore.
    #[serde(default = "yes")]
    pub record: bool,
    /// The tracker issue this session works on (spec 020); absent for
    /// other sessions and from older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<crate::task::TaskLink>,
}

fn is_false(b: &bool) -> bool {
    !b
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateParams {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub command: Vec<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    pub cols: u16,
    pub rows: u16,
}

/// Options of `session.create` that are not in [`CreateParams`] (sent in the
/// same params object). Build from `CreateOptions::default()`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CreateOptions {
    /// Inject Claude Code's session-only status hooks (default true).
    #[serde(default = "yes")]
    pub hooks: bool,
    /// Start the session as a helper of this session (spec 004).
    #[serde(default)]
    pub parent: Option<u64>,
    /// The helper survives its parent's end.
    #[serde(default)]
    pub outlive: bool,
    /// Report the helper's state changes into the parent (default true).
    #[serde(default = "yes")]
    pub report: bool,
    /// Keys for the session (spec 010); sent only to daemons offering
    /// `capability::VAULT`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grants: Vec<Grant>,
    /// Start the session on this host through the daemon's host link
    /// (spec 011); sent only to daemons offering `capability::HOSTS`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    /// Who started the session, set by a daemon creating it over a host
    /// link; ignored from other callers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// Record the session into history (spec 019); absent: the parent's for
    /// helpers, else the host setting. Sent only to daemons with `history`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<bool>,
}

impl Default for CreateOptions {
    fn default() -> Self {
        Self {
            hooks: true,
            parent: None,
            outlive: false,
            report: true,
            grants: Vec::new(),
            on: None,
            origin: None,
            record: None,
        }
    }
}

/// A session by id (decimal) or name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionRef {
    pub session: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameParams {
    pub session: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachParams {
    pub session: String,
    /// Chosen by the client, non-zero, unique on its connection.
    pub channel: u32,
    pub cols: u16,
    pub rows: u16,
    /// Resume from this output position if the daemon still holds it.
    #[serde(default)]
    pub last_seq: Option<u64>,
    /// Output of visible terminals drains before background ones.
    #[serde(default = "yes")]
    pub visible: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Resume {
    /// Output frames continue from the requested `last_seq`.
    Replay,
    /// A snapshot tagged with its position comes first.
    Snapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachResult {
    pub session: SessionInfo,
    pub resume: Resume,
}

/// Detach one attachment (`channel`) or every client of a `session`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetachParams {
    #[serde(default)]
    pub channel: Option<u32>,
    #[serde(default)]
    pub session: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResizeParams {
    pub channel: u32,
    pub cols: u16,
    pub rows: u16,
}

/// Body of `session.resized`.
pub type ResizedNotice = ResizeParams;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExitedNotice {
    pub channel: u32,
    pub exit_code: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetachedNotice {
    pub channel: u32,
    /// Sent only to connections with `hosts` (spec 011).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<DetachReason>,
}

/// An agent's state as Divider shows it (spec 003, OSC 7501 states).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentState {
    /// Nothing known.
    #[default]
    Unknown,
    Idle,
    Working,
    Blocked,
    Done,
    Error,
}

impl AgentState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Error => "error",
        }
    }
}

/// What a blocked agent needs from the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockedKind {
    Permission,
    Question,
    Auth,
}

impl BlockedKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Permission => "permission",
            Self::Question => "question",
            Self::Auth => "auth",
        }
    }
}

/// Where a status came from, most authoritative first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StatusSource {
    /// The program's own OSC 7501 reports.
    Program,
    /// Session-only agent hooks (Claude Code).
    Hook,
    /// Inferred from the screen by per-agent rules.
    Screen,
}

/// A session's status summary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionStatus {
    pub state: AgentState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<BlockedKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<StatusSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Goes up each time the agent starts working on a new task.
    #[serde(default)]
    pub turn: u64,
    /// `done` was viewed: `state` shows `idle`.
    #[serde(default)]
    pub seen: bool,
    /// Epoch ms of the last change.
    #[serde(default)]
    pub changed_ms: u64,
}

/// One status record (an OSC 7501 record, or the hook / inferred state).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusRecord {
    /// `""` is the root record.
    pub id: String,
    pub state: AgentState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<BlockedKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub source: StatusSource,
    pub updated_ms: u64,
}

/// Result of `status.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusDetail {
    pub session: u64,
    pub status: SessionStatus,
    pub records: Vec<StatusRecord>,
}

/// One session's status; also the body of `status.changed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusEntry {
    pub session: u64,
    pub status: SessionStatus,
}

/// Body of `status.snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusSnapshot {
    pub sessions: Vec<StatusEntry>,
}

/// Body of `status.removed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovedNotice {
    pub session: u64,
}

/// What a `status.report` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportState {
    Idle,
    Working,
    Blocked,
    Done,
    Error,
    /// Forget the hook state.
    Clear,
}

/// Params of `status.report`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportParams {
    pub session: String,
    pub state: ReportState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<BlockedKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

/// Params of `status.subscribe` (spec 003, extended by spec 014).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusSubscribeParams {
    /// Also deliver `usage.snapshot` / `usage.changed` (only where `usage`
    /// is negotiated).
    #[serde(default, skip_serializing_if = "is_false")]
    pub usage: bool,
}

/// Params of `usage.get`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageGetParams {
    /// Run due refreshes first (answer within 5 s).
    #[serde(default = "yes")]
    pub refresh: bool,
}

impl Default for UsageGetParams {
    fn default() -> Self {
        Self { refresh: true }
    }
}

/// How a session or account pays.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Billing {
    Subscription,
    Api,
    #[default]
    Unknown,
}

/// Whether an account key is valid across hosts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Merge {
    /// Identity known: the same key on every host.
    Global,
    /// Fallback key scoped to one host and config folder.
    #[default]
    Host,
}

/// Where a session's dollar figure comes from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CostSource {
    /// The agent's own figure.
    Agent,
    /// Tokens × the price table.
    Table,
    /// No price known.
    #[default]
    None,
}

/// Where a limit reading came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageSource {
    ClaudeStatusline,
    CodexRollout,
    CodexAppServer,
    Omp,
    OmpHistory,
}

/// One limit window of an account (data-model.md LimitWindow).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LimitWindow {
    /// Window length, 1–525600.
    pub minutes: u32,
    /// Model-specific window (`fable`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// 0–100.
    pub used_pct: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_ms: Option<u64>,
    /// Time of the reading.
    pub observed_ms: u64,
    pub source: UsageSource,
}

impl LimitWindow {
    /// Identity of the window within an account.
    pub fn id(&self) -> (u32, Option<&str>) {
        (self.minutes, self.scope.as_deref())
    }
}

/// One subscription or API account (data-model.md AccountUsage).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountUsage {
    /// `ak_` + 16 lowercase hex digits.
    pub key: String,
    pub provider: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default)]
    pub billing: Billing,
    #[serde(default)]
    pub merge: Merge,
    /// Ordered by `minutes`, then `scope`.
    #[serde(default)]
    pub windows: Vec<LimitWindow>,
    pub observed_ms: u64,
}

/// Token counts by kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    #[serde(default)]
    pub input: u64,
    #[serde(default)]
    pub output: u64,
    #[serde(default)]
    pub cache_write: u64,
    #[serde(default)]
    pub cache_read: u64,
}

impl Tokens {
    pub fn total(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cache_write)
            .saturating_add(self.cache_read)
    }
}

impl std::ops::AddAssign for Tokens {
    fn add_assign(&mut self, o: Self) {
        self.input = self.input.saturating_add(o.input);
        self.output = self.output.saturating_add(o.output);
        self.cache_write = self.cache_write.saturating_add(o.cache_write);
        self.cache_read = self.cache_read.saturating_add(o.cache_read);
    }
}

/// What one agent session used (data-model.md SessionUsage).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionUsage {
    pub session: u64,
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default)]
    pub tokens: Tokens,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub cost_source: CostSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_price_model: Option<String>,
    #[serde(default)]
    pub billing: Billing,
    pub observed_ms: u64,
}

/// `usage.snapshot` params and `usage.get` result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageSnapshot {
    /// The daemon's clock when built: ages are computed against it.
    pub now_ms: u64,
    #[serde(default)]
    pub accounts: Vec<AccountUsage>,
    #[serde(default)]
    pub sessions: Vec<SessionUsage>,
}

/// `usage.changed` params: each record replaces the one with the same key
/// or session.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageChanged {
    pub now_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accounts: Vec<AccountUsage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<SessionUsage>,
}

/// Largest `usage.report` params, bytes.
pub const USAGE_REPORT_MAX: usize = 16 * 1024;

/// Params of `usage.report` (Claude Code status line and hooks).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageReportParams {
    /// Session id or name.
    pub session: String,
    pub claude: ClaudeReport,
}

/// The figures of one Claude Code status line or hook input.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ClaudeReport {
    /// Claude Code's conversation id, ≤ 64 of `[A-Za-z0-9-]`.
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_limits: Option<ClaudeRateLimits>,
}

/// Claude Code's `rate_limits` (each window optional).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ClaudeRateLimits {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub five_hour: Option<ClaudeLimit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seven_day: Option<ClaudeLimit>,
}

/// One Claude Code limit window.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ClaudeLimit {
    /// 0–100.
    pub used_percentage: f64,
    /// Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
}

/// Params of `session.focus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FocusParams {
    pub channel: u32,
    pub focused: bool,
}

/// Params of `session.send`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendParams {
    pub session: String,
    pub text: String,
    /// Send even while the target is blocked.
    #[serde(default)]
    pub force: bool,
    /// How long to wait for readiness and the owner's draft (default 60 s).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

/// Stream kind of a paste upload (spec 012 contracts/protocol.md).
pub const STREAM_PASTE_PUT: &str = "paste.put";
/// Session history search (spec 019 contracts/protocol.md).
pub use crate::history::STREAM_HISTORY_SEARCH;
/// Language servers (spec 016 contracts/lsp-stream.md).
pub use crate::lsp::STREAM_LSP;
/// Largest pasted image and other file (spec 012 FR-002).
pub const PASTE_IMAGE_MAX: u64 = 20 * 1024 * 1024;
pub const PASTE_FILE_MAX: u64 = 100 * 1024 * 1024;
/// Largest `session.paste` text.
pub const PASTE_TEXT_MAX: usize = 64 * 1024;
/// MIME types a paste may declare; the first four are images.
pub const PASTE_IMAGE_MIMES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];
pub const PASTE_FILE_MIME: &str = "application/octet-stream";

/// `StreamOpen` params of `paste.put`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasteParams {
    pub session: String,
    pub mime: String,
    pub size: u64,
    /// 64 lowercase hex digits of the whole content.
    pub sha256: String,
    /// The original file name; absent for clipboard images.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

/// The one `StreamData` of a successful `paste.put`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PasteResult {
    /// Absolute path on the session's host.
    pub path: String,
    /// What to paste into the session for this file.
    pub text: String,
}

/// Params of `session.paste`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPasteParams {
    pub session: String,
    pub text: String,
}

/// Result of `session.paste`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPasteResult {
    pub session: u64,
    /// Written as a bracketed paste (the program enabled mode 2004).
    pub bracketed: bool,
}

/// Result of `session.send`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SendResult {
    pub session: u64,
    pub delivered: bool,
    /// Sent as a bracketed paste (the program enabled mode 2004).
    pub bracketed: bool,
}

/// Params and result of `session.keys`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeysParams {
    pub session: String,
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeysResult {
    pub session: u64,
    pub keys: Vec<String>,
}

/// Params of `session.read`: without `lines`, the visible screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadParams {
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<u32>,
}

/// Result of `session.read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadResult {
    pub session: u64,
    pub name: String,
    pub text: String,
    pub lines: u32,
    /// History was asked for but could not be included.
    pub incomplete: bool,
}

/// What `session.wait` waits for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WaitUntil {
    /// The program stops working (or exits).
    #[default]
    Stop,
    Exit,
    /// Given text appears in the output.
    Output,
}

/// Params of `session.wait`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitParams {
    pub session: String,
    #[serde(default)]
    pub until: WaitUntil,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Default 180 s.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
}

/// Why a `session.wait` returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WaitReason {
    Done,
    Idle,
    Output,
    Blocked,
    Error,
    Exited,
    Timeout,
}

impl WaitReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Idle => "idle",
            Self::Output => "output",
            Self::Blocked => "blocked",
            Self::Error => "error",
            Self::Exited => "exited",
            Self::Timeout => "timeout",
        }
    }
}

/// Result of `session.wait`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WaitResult {
    pub session: u64,
    pub name: String,
    pub reason: WaitReason,
    pub state: AgentState,
    pub turn: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<u32>,
}

/// Params of `layout.get` (spec 005).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutKey {
    pub key: String,
}

/// Params of `layout.set`: any JSON value, stored as is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutParams {
    pub key: String,
    pub layout: Value,
}

/// Result of `layout.get`: `null` when nothing was saved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutResult {
    pub key: String,
    pub layout: Value,
}

/// A key value or placeholder: plain JSON string on the wire, `***` in
/// `Debug`/`Display`, wiped from memory when dropped (spec 010).
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Secret {
        Secret(value)
    }

    /// The value itself; never log or display it.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

impl std::fmt::Display for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

/// How a key reaches the session (data-model.md Item.mode).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GrantMode {
    /// A placeholder in the environment; the real key only in HTTPS headers.
    #[default]
    Hidden,
    /// The real value in the environment: the agent can read it.
    Env,
}

impl GrantMode {
    /// The label every surface shows (contracts/ui.md T-ENV-LABEL).
    pub fn label(self) -> &'static str {
        match self {
            GrantMode::Hidden => "hidden",
            GrantMode::Env => "env — agent can read this",
        }
    }
}

/// Why a session holds a key (data-model.md Grant.source).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KeySource {
    /// Picked by the owner for this session.
    Owner,
    /// Shared from the parent session (a helper in the same project).
    Inherited,
}

/// A key for one new session, in `CreateOptions.grants` (contracts/rpc.md).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    /// The vault item's id.
    pub item: String,
    pub version: u32,
    pub name: String,
    pub env: String,
    #[serde(default)]
    pub mode: GrantMode,
    pub value: Secret,
    /// The vault project's folder on this host.
    pub project: String,
    #[serde(default)]
    pub hosts: Vec<String>,
    #[serde(default)]
    pub methods: Option<Vec<String>>,
    #[serde(default)]
    pub header: Option<String>,
}

/// A key a session holds, as listed (`SessionInfo.keys`): never a value
/// or placeholder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBadge {
    pub name: String,
    pub env: String,
    pub mode: GrantMode,
    pub source: KeySource,
}

/// Params of `vault.grants`: one session (id or name), or every session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultGrantsParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

/// One (session, grant) row of `vault.grants`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GrantRow {
    pub session: u64,
    pub item: String,
    pub version: u32,
    pub name: String,
    pub env: String,
    pub mode: GrantMode,
    pub source: KeySource,
    pub hosts: Vec<String>,
    pub methods: Option<Vec<String>>,
    pub header: Option<String>,
    pub project: String,
    pub granted_ms: u64,
    pub uses: u64,
    pub last_use_ms: u64,
    /// Other sessions sharing this grant.
    #[serde(default)]
    pub shared_with: Vec<u64>,
    /// The other daemon holding the session (relayed, spec 009).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultGrantsResult {
    pub grants: Vec<GrantRow>,
}

/// Params of `vault.revoke`: a session's grant of an item, every grant of a
/// session, or an item in every session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultRevokeParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevokedRow {
    pub session: u64,
    pub name: String,
    pub mode: GrantMode,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultRevokeResult {
    pub revoked: Vec<RevokedRow>,
    /// Env-mode keys whose values stay in the session processes.
    pub exposed: Vec<String>,
}

/// Params of `vault.audit`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultAuditParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Only entries older than this (Unix ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultAuditResult {
    pub entries: Vec<AuditEntry>,
}

/// What an audit entry records (data-model.md Audit entry.event).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditEvent {
    // Host.
    Grant,
    Inherit,
    Revoke,
    Use,
    Refuse,
    End,
    Handover,
    Veto,
    // Client.
    Create,
    Unlock,
    UnlockFailed,
    Lock,
    Add,
    Edit,
    Delete,
    Reveal,
    Import,
    GrantSent,
    Password,
    Backup,
    RecoveryShown,
    Recovered,
    RecoveryFailed,
    RecoveryReplaced,
    // Spec 020: host, then client.
    TrackerUse,
    TaskHold,
    TaskDrop,
    TrackerSent,
}

/// One line of a vault audit log (host or client). Holds names, ids,
/// domains, methods and status codes only: no field can carry a value,
/// placeholder, path, query or header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub t: u64,
    pub event: AuditEvent,
    #[serde(default)]
    pub host: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<GrantMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    /// `skipped` when a response body was compressed and not scrubbed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scrub: Option<String>,
    /// Tracker account id (spec 020).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// Task id (spec 020).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

impl AuditEntry {
    /// An entry of `event` now, every optional field empty.
    pub fn new(event: AuditEvent, host: &str) -> AuditEntry {
        AuditEntry {
            t: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
            event,
            host: host.to_owned(),
            session: None,
            project: None,
            key: None,
            mode: None,
            domain: None,
            method: None,
            status: None,
            reason: None,
            count: None,
            scrub: None,
            account: None,
            task: None,
        }
    }
}

/// Params of `vault.resolve`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultResolveParams {
    pub path: String,
}

/// Result of `vault.resolve`: the folder's project, and for a linked
/// worktree its main repository folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultResolveResult {
    pub project: String,
    pub main: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn retire_result_round_trips_and_omits_absent_reason() {
        let yes = RetireResult {
            retired: true,
            reason: None,
        };
        assert_eq!(
            serde_json::to_value(&yes).unwrap(),
            json!({"retired": true})
        );
        let no: RetireResult =
            serde_json::from_value(json!({"retired": false, "reason": "2 sessions"})).unwrap();
        assert_eq!(no.reason.as_deref(), Some("2 sessions"));
        assert_eq!(
            serde_json::from_value::<RetireResult>(serde_json::to_value(&no).unwrap()).unwrap(),
            no
        );
        // A protocol-1 hello result (no capabilities) still decodes.
        let old: HelloResult = serde_json::from_value(json!({
            "protocol": 1, "daemon_version": "0.0.1", "instance": "0.0.1-0123456789abcdef",
            "pid": 1, "lost_sessions": 0, "other_daemons": []
        }))
        .unwrap();
        assert!(!old.has(capability::RETIRE));
    }

    #[test]
    fn hello_result_elevated_is_additive() {
        let old = r#"{"protocol":1,"daemon_version":"0.0.1","instance":"0.0.1-x","pid":7,"lost_sessions":0,"other_daemons":[]}"#;
        let r: HelloResult = serde_json::from_str(old).unwrap();
        assert!(!r.elevated);
        let new = HelloResult {
            elevated: true,
            ..r
        };
        let back: HelloResult =
            serde_json::from_str(&serde_json::to_string(&new).unwrap()).unwrap();
        assert_eq!(back, new);
    }

    #[test]
    fn negotiation_serves_protocol_one_and_caps_newer_clients() {
        assert_eq!(negotiate(0), None);
        assert_eq!(negotiate(1), Some(1));
        assert_eq!(negotiate(2), Some(2));
        assert_eq!(negotiate(7), Some(PROTOCOL_VERSION));
    }

    #[test]
    fn v1_messages_decode_into_v2_types_and_back() {
        // A protocol-1 client's hello: no capabilities, none written back.
        let p: HelloParams =
            serde_json::from_str(r#"{"protocol":1,"client_version":"0.0.1"}"#).unwrap();
        assert!(p.capabilities.is_empty());
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            json!({"protocol": 1, "client_version": "0.0.1"})
        );
        // A v1 session listing: no instance; written back without it.
        let v1 = json!({"id": 1, "name": "a", "command": [], "cwd": "", "cols": 80, "rows": 24,
            "state": "running", "exit_code": null, "created_ms": 0, "last_activity_ms": 0,
            "attached": 0, "seq": 0});
        let info: SessionInfo = serde_json::from_value(v1).unwrap();
        assert_eq!(info.instance, None);
        assert!(
            serde_json::to_value(&info)
                .unwrap()
                .get("instance")
                .is_none()
        );
        // A v2 answer decoded by a v1 client's type: unknown fields ignored.
        #[derive(Deserialize)]
        struct V1Hello {
            protocol: u32,
        }
        let v2 = json!({"protocol": 1, "daemon_version": "0.0.1", "instance": "0.0.1-x",
            "pid": 1, "lost_sessions": 0, "other_daemons": [], "capabilities": ["streams"],
            "lineage": "00ff"});
        assert_eq!(serde_json::from_value::<V1Hello>(v2).unwrap().protocol, 1);
    }

    #[test]
    fn same_sessions_by_lineage_else_pid_and_instance() {
        let base: HelloResult = serde_json::from_str(
            r#"{"protocol":2,"daemon_version":"0.0.1","instance":"0.0.1-a","pid":7,"lost_sessions":0,"other_daemons":[],"capabilities":["streams"],"lineage":"l1"}"#,
        )
        .unwrap();
        assert!(base.has(capability::STREAMS) && !base.has(capability::HANDOVER));
        let handed = HelloResult {
            instance: "0.0.1-b".into(),
            pid: 9,
            ..base.clone()
        };
        assert!(
            handed.same_sessions_as(&base),
            "a handover keeps the lineage"
        );
        let restarted = HelloResult {
            lineage: "l2".into(),
            ..base.clone()
        };
        assert!(!restarted.same_sessions_as(&base));
        let v1 = HelloResult {
            lineage: String::new(),
            ..base.clone()
        };
        assert!(v1.same_sessions_as(&v1.clone()));
        assert!(
            !HelloResult {
                pid: 8,
                ..v1.clone()
            }
            .same_sessions_as(&v1)
        );
        assert!(
            !v1.same_sessions_as(&base),
            "lineage vanished: another daemon"
        );
    }

    #[test]
    fn round_trips() {
        let msgs = [
            Message::request(
                1,
                method::HELLO,
                HelloParams {
                    protocol: PROTOCOL_VERSION,
                    client_version: "0.0.1".into(),
                    capabilities: vec![capability::STREAMS.into()],
                },
            ),
            Message::notification(
                method::SESSION_EXITED,
                ExitedNotice {
                    channel: 3,
                    exit_code: Some(0),
                },
            ),
            Message::Response {
                id: 9,
                result: Ok(json!({"a": 1})),
            },
            Message::Response {
                id: 9,
                result: Ok(Value::Null),
            },
            Message::Response {
                id: 10,
                result: Err(RpcError::new(code::NO_SUCH_SESSION, "no session x")),
            },
        ];
        for m in msgs {
            assert_eq!(Message::decode(&m.encode()), Ok(m));
        }
    }

    #[test]
    fn rejects_malformed() {
        assert_eq!(Message::decode(b"{").unwrap_err().code, code::PARSE_ERROR);
        assert_eq!(
            Message::decode(br#"{"jsonrpc":"1.0","id":1,"method":"x"}"#)
                .unwrap_err()
                .code,
            code::INVALID_REQUEST
        );
        assert_eq!(
            Message::decode(br#"{"jsonrpc":"2.0"}"#).unwrap_err().code,
            code::INVALID_REQUEST
        );
    }

    #[test]
    fn attach_defaults_and_param_errors() {
        let p: AttachParams =
            params(json!({"session": "s1", "channel": 1, "cols": 80, "rows": 24})).unwrap();
        assert!(p.visible);
        assert_eq!(p.last_seq, None);
        let err = params::<AttachParams>(json!({"session": "s1"})).unwrap_err();
        assert_eq!(err.code, code::INVALID_PARAMS);
    }

    #[test]
    fn oversized_response_becomes_internal_error() {
        let big = Message::Response {
            id: 7,
            result: Ok(json!({"x": "y".repeat(crate::MAX_PAYLOAD)})),
        };
        let bytes = control_frame(&big).unwrap();
        let (frame, _) = Frame::decode(&bytes).unwrap().unwrap();
        let Frame::Control(json) = frame else {
            panic!("control frame")
        };
        match Message::decode(&json).unwrap() {
            Message::Response {
                id: 7,
                result: Err(e),
            } => assert_eq!(e.code, code::INTERNAL),
            other => panic!("{other:?}"),
        }
        let note = Message::notification("x", json!({"x": "y".repeat(crate::MAX_PAYLOAD)}));
        assert!(control_frame(&note).is_err());
    }

    #[test]
    fn session_state_is_lowercase() {
        assert_eq!(
            serde_json::to_value(SessionState::Exited).unwrap(),
            json!("exited")
        );
        assert_eq!(
            serde_json::to_value(Resume::Snapshot).unwrap(),
            json!("snapshot")
        );
    }

    #[test]
    fn status_fields_are_optional_on_the_wire() {
        // A SessionInfo from a daemon without spec 003 has no status.
        let old = json!({"id": 1, "name": "a", "command": [], "cwd": "/", "cols": 80,
            "rows": 24, "state": "running", "exit_code": null, "created_ms": 1,
            "last_activity_ms": 1, "attached": 0, "seq": 0});
        let info: SessionInfo = serde_json::from_value(old).unwrap();
        assert_eq!(info.status, SessionStatus::default());
        assert_eq!(info.status.state, AgentState::Unknown);
        let status = SessionStatus {
            state: AgentState::Blocked,
            kind: Some(BlockedKind::Permission),
            message: Some("Allow?".into()),
            source: Some(StatusSource::Program),
            turn: 2,
            ..SessionStatus::default()
        };
        let v = serde_json::to_value(&status).unwrap();
        assert_eq!(v["state"], "blocked");
        assert_eq!(v["kind"], "permission");
        assert_eq!(v["source"], "program");
        assert!(v.get("progress").is_none(), "absent fields are omitted");
        assert_eq!(serde_json::from_value::<SessionStatus>(v).unwrap(), status);
    }

    #[test]
    fn create_options_ride_along_create_params() {
        let v = json!({"cols": 80, "rows": 24, "hooks": false});
        let p: CreateParams = params(v.clone()).unwrap();
        assert_eq!((p.cols, p.rows), (80, 24));
        assert!(!params::<CreateOptions>(v).unwrap().hooks);
        assert!(params::<CreateOptions>(json!({"cols": 1})).unwrap().hooks);
        let r: ReportParams =
            params(json!({"session": "3", "state": "clear", "agent": "claude"})).unwrap();
        assert_eq!(r.state, ReportState::Clear);
        assert!(params::<ReportParams>(json!({"session": "3", "state": "busy"})).is_err());
    }

    #[test]
    fn agent_cli_fields_are_optional_on_the_wire() {
        let old = json!({"id": 1, "name": "a", "command": [], "cwd": "/", "cols": 80,
            "rows": 24, "state": "running", "exit_code": null, "created_ms": 1,
            "last_activity_ms": 1, "attached": 0, "seq": 0});
        let info: SessionInfo = serde_json::from_value(old).unwrap();
        assert_eq!((info.parent, info.outlive), (None, false));
        let v = serde_json::to_value(&info).unwrap();
        assert!(v.get("parent").is_none() && v.get("outlive").is_none());
        let o: CreateOptions = params(json!({"cols": 80, "rows": 24})).unwrap();
        assert_eq!(o, CreateOptions::default());
        assert!(o.report && o.hooks && !o.outlive && o.parent.is_none());
        let o: CreateOptions =
            params(json!({"parent": 3, "outlive": true, "report": false})).unwrap();
        assert_eq!((o.parent, o.outlive, o.report), (Some(3), true, false));
        let w: WaitParams = params(json!({"session": "x"})).unwrap();
        assert_eq!(
            (w.until, w.output, w.timeout_ms),
            (WaitUntil::Stop, None, None)
        );
        let r = WaitResult {
            session: 7,
            name: "t".into(),
            reason: WaitReason::Exited,
            state: AgentState::Unknown,
            turn: 0,
            message: None,
            exit_code: Some(0),
        };
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["reason"], "exited");
        assert!(v.get("message").is_none());
        assert_eq!(serde_json::from_value::<WaitResult>(v).unwrap(), r);
        let s: SendParams = params(json!({"session": "x", "text": "hi"})).unwrap();
        assert!(!s.force && s.timeout_ms.is_none());
    }

    #[test]
    fn layout_methods_and_project_field() {
        let old = json!({"id": 1, "name": "a", "command": [], "cwd": "/", "cols": 80,
            "rows": 24, "state": "running", "exit_code": null, "created_ms": 1,
            "last_activity_ms": 1, "attached": 0, "seq": 0});
        let mut info: SessionInfo = serde_json::from_value(old).unwrap();
        assert_eq!(info.project, "");
        assert!(
            serde_json::to_value(&info)
                .unwrap()
                .get("project")
                .is_none()
        );
        info.project = "/src/app".into();
        assert_eq!(serde_json::to_value(&info).unwrap()["project"], "/src/app");
        let p: LayoutParams = params(json!({"key": "tui", "layout": {"version": 1}})).unwrap();
        assert_eq!(p.layout["version"], 1);
        assert!(params::<LayoutParams>(json!({"key": "tui"})).is_err());
        let r = LayoutResult {
            key: "tui".into(),
            layout: Value::Null,
        };
        let v = serde_json::to_value(&r).unwrap();
        assert!(v["layout"].is_null());
        assert_eq!(serde_json::from_value::<LayoutResult>(v).unwrap(), r);
    }

    fn grant(value: &str) -> Grant {
        Grant {
            item: "b2a0".into(),
            version: 3,
            name: "OpenAI".into(),
            env: "OPENAI_API_KEY".into(),
            mode: GrantMode::Hidden,
            value: Secret::new(value.into()),
            project: "/home/kc/shop".into(),
            hosts: vec!["api.openai.com".into()],
            methods: None,
            header: None,
        }
    }

    #[test]
    fn vault_types_round_trip_and_never_print_values() {
        let g = grant("sk-proj-MARKERVALUE");
        assert!(!format!("{g:?}").contains("MARKER"));
        assert_eq!(format!("{}", g.value), "***");
        let v = serde_json::to_value(&g).unwrap();
        assert_eq!(v["value"], "sk-proj-MARKERVALUE");
        assert_eq!(v["mode"], "hidden");
        assert_eq!(serde_json::from_value::<Grant>(v).unwrap(), g);
        let mut opts = CreateOptions::default();
        assert!(serde_json::to_value(&opts).unwrap().get("grants").is_none());
        opts.grants.push(g);
        let back: CreateOptions =
            serde_json::from_value(serde_json::to_value(&opts).unwrap()).unwrap();
        assert_eq!(back, opts);
        // Defaults: mode hidden, rules empty.
        let g: Grant = params(json!({"item": "i", "version": 1, "name": "n", "env": "E",
            "value": "v", "project": "/p"}))
        .unwrap();
        assert_eq!(g.mode, GrantMode::Hidden);
        assert!(g.hosts.is_empty() && g.methods.is_none() && g.header.is_none());
    }

    #[test]
    fn session_keys_are_additive_and_handover_capabilities_optional() {
        let old = json!({"id": 1, "name": "a", "command": [], "cwd": "/", "cols": 80,
            "rows": 24, "state": "running", "exit_code": null, "created_ms": 1,
            "last_activity_ms": 1, "attached": 0, "seq": 0});
        let mut info: SessionInfo = serde_json::from_value(old).unwrap();
        assert!(info.keys.is_empty());
        assert!(serde_json::to_value(&info).unwrap().get("keys").is_none());
        info.keys.push(KeyBadge {
            name: "Postgres".into(),
            env: "DATABASE_URL".into(),
            mode: GrantMode::Env,
            source: KeySource::Inherited,
        });
        let v = serde_json::to_value(&info).unwrap();
        assert_eq!(v["keys"][0]["mode"], "env");
        assert_eq!(v["keys"][0]["source"], "inherited");
        assert_eq!(serde_json::from_value::<SessionInfo>(v).unwrap(), info);
        let p: HandoverParams = params(json!({"exe": "/x", "instance": "0.0.1-a"})).unwrap();
        assert!(p.capabilities.is_empty());
        assert_eq!(GrantMode::Env.label(), "env — agent can read this");
    }

    #[test]
    fn vault_method_params_and_audit_entries() {
        let p: VaultRevokeParams = params(json!({"item": "b2a0"})).unwrap();
        assert!(p.session.is_none());
        let p: VaultAuditParams = params(json!({})).unwrap();
        assert!(p.limit.is_none() && p.before.is_none());
        let mut e = AuditEntry::new(AuditEvent::RecoveryShown, "vps");
        e.status = Some(200);
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["event"], "recovery_shown");
        assert!(v.get("key").is_none());
        assert_eq!(serde_json::from_value::<AuditEntry>(v).unwrap(), e);
    }

    #[test]
    fn hosts_fields_are_additive() {
        // A 009/010 session item decodes without the new fields.
        let old = json!({"id": 3, "name": "a", "command": [], "cwd": "/", "cols": 80, "rows": 24,
            "state": "running", "exit_code": null, "created_ms": 1, "last_activity_ms": 2,
            "attached": 0, "seq": 0});
        let info: SessionInfo = serde_json::from_value(old).unwrap();
        assert_eq!((info.remote.as_ref(), info.origin.as_ref()), (None, None));
        let v = serde_json::to_value(&info).unwrap();
        assert!(v.get("remote").is_none() && v.get("origin").is_none());
        // New fields round-trip.
        let with = SessionInfo {
            remote: Some(RemoteRef {
                host: "b".into(),
                id: 9,
                lineage: "ab".into(),
                reachable: false,
            }),
            origin: Some("vps/7 claude".into()),
            ..info
        };
        let back: SessionInfo =
            serde_json::from_value(serde_json::to_value(&with).unwrap()).unwrap();
        assert_eq!(back, with);
        // Options: `on`/`origin` omitted when unset; old params decode.
        let o = serde_json::to_value(CreateOptions::default()).unwrap();
        assert!(o.get("on").is_none() && o.get("origin").is_none());
        let o: CreateOptions = serde_json::from_value(json!({"parent": 4})).unwrap();
        assert_eq!((o.parent, o.on), (Some(4), None));
        // `session.detached` without a reason is the 002 body.
        let d = DetachedNotice {
            channel: 2,
            reason: None,
        };
        assert_eq!(serde_json::to_value(d).unwrap(), json!({"channel": 2}));
        let d: DetachedNotice =
            serde_json::from_value(json!({"channel": 2, "reason": "link"})).unwrap();
        assert_eq!(d.reason, Some(DetachReason::Link));
        assert_eq!(
            serde_json::from_value::<ListParams>(json!({})).unwrap(),
            ListParams::default()
        );
    }

    #[test]
    fn paste_types_round_trip_and_last_input_defaults() {
        let p: PasteParams = params(json!({"session": "7", "mime": "image/png", "size": 3,
            "sha256": "ab"}))
        .unwrap();
        assert_eq!(p.name, None);
        assert!(serde_json::to_value(&p).unwrap().get("name").is_none());
        let p = PasteParams {
            name: Some("a b.pdf".into()),
            ..p
        };
        let back: PasteParams = serde_json::from_value(serde_json::to_value(&p).unwrap()).unwrap();
        assert_eq!(back, p);
        let r = PasteResult {
            path: "/h/.divider/paste/x".into(),
            text: "/h/.divider/paste/x ".into(),
        };
        assert_eq!(
            serde_json::from_value::<PasteResult>(serde_json::to_value(&r).unwrap()).unwrap(),
            r
        );
        let sp: SessionPasteParams = params(json!({"session": "a", "text": "x"})).unwrap();
        assert_eq!(sp.text, "x");
        let sr: SessionPasteResult =
            serde_json::from_value(json!({"session": 3, "bracketed": true})).unwrap();
        assert!(sr.bracketed);
        // A 009/010/011 session item decodes with `last_input_ms = 0`.
        let old = json!({"id": 3, "name": "a", "command": [], "cwd": "/", "cols": 80, "rows": 24,
            "state": "running", "exit_code": null, "created_ms": 1, "last_activity_ms": 2,
            "attached": 0, "seq": 0});
        let info: SessionInfo = serde_json::from_value(old).unwrap();
        assert_eq!(info.last_input_ms, 0);
        let v = serde_json::to_value(SessionInfo {
            last_input_ms: 5,
            record: true,
            ..info
        })
        .unwrap();
        assert_eq!(v["last_input_ms"], 5);
    }

    #[test]
    fn session_task_link_is_optional_and_errors_without_data_stay_the_same() {
        let old = json!({"id": 3, "name": "a", "command": [], "cwd": "/", "cols": 80, "rows": 24,
            "state": "running", "exit_code": null, "created_ms": 1, "last_activity_ms": 2,
            "attached": 0, "seq": 0});
        let info: SessionInfo = serde_json::from_value(old).unwrap();
        assert_eq!(info.task, None);
        assert!(serde_json::to_value(&info).unwrap().get("task").is_none());
        let link = crate::task::TaskLink {
            id: "7f3a9c21".into(),
            key: "PROJ-1".into(),
            title: "Fix".into(),
            url: "https://acme.atlassian.net/browse/PROJ-1".into(),
        };
        let with = SessionInfo {
            task: Some(link.clone()),
            ..info
        };
        let back: SessionInfo =
            serde_json::from_value(serde_json::to_value(&with).unwrap()).unwrap();
        assert_eq!(back.task, Some(link));
        let e = RpcError::new(code::TASK_NOT_FOUND, "no task");
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"code":128,"message":"no task"}"#
        );
    }

    #[test]
    fn usage_types_round_trip_and_omit_absent_fields() {
        let snap = UsageSnapshot {
            now_ms: 10,
            accounts: vec![AccountUsage {
                key: "ak_0123456789abcdef".into(),
                provider: "anthropic".into(),
                label: "Claude Max 20x".into(),
                plan: None,
                billing: Billing::Subscription,
                merge: Merge::Global,
                windows: vec![LimitWindow {
                    minutes: 300,
                    scope: None,
                    used_pct: 62.0,
                    resets_ms: None,
                    observed_ms: 9,
                    source: UsageSource::ClaudeStatusline,
                }],
                observed_ms: 9,
            }],
            sessions: vec![SessionUsage {
                session: 7,
                agent: "claude".into(),
                account: None,
                model: None,
                tokens: Tokens {
                    input: 1,
                    output: 2,
                    cache_write: 3,
                    cache_read: 4,
                },
                cost_usd: None,
                cost_source: CostSource::None,
                no_price_model: None,
                billing: Billing::Unknown,
                observed_ms: 9,
            }],
        };
        let v = serde_json::to_value(&snap).unwrap();
        assert_eq!(
            v["accounts"][0]["windows"][0]["source"],
            "claude_statusline"
        );
        assert!(v["accounts"][0].get("plan").is_none());
        assert!(v["accounts"][0]["windows"][0].get("resets_ms").is_none());
        assert!(v["sessions"][0].get("cost_usd").is_none());
        assert_eq!(v["sessions"][0]["cost_source"], "none");
        assert_eq!(serde_json::from_value::<UsageSnapshot>(v).unwrap(), snap);
        assert_eq!(snap.sessions[0].tokens.total(), 10);
        let changed = serde_json::to_value(UsageChanged {
            now_ms: 1,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(changed, json!({"now_ms": 1}));
    }

    #[test]
    fn status_subscribe_without_usage_still_decodes_and_encodes_as_before() {
        let p: StatusSubscribeParams = serde_json::from_value(json!({})).unwrap();
        assert!(!p.usage);
        assert_eq!(serde_json::to_value(p).unwrap(), json!({}));
        let p: StatusSubscribeParams = serde_json::from_value(json!({"usage": true})).unwrap();
        assert!(p.usage);
        let g: UsageGetParams = serde_json::from_value(json!({})).unwrap();
        assert!(g.refresh);
        let r: UsageReportParams = serde_json::from_value(json!({
            "session": "7",
            "claude": {"session_id": "abc", "rate_limits": {"five_hour": {"used_percentage": 3.5}}}
        }))
        .unwrap();
        assert_eq!(
            r.claude
                .rate_limits
                .unwrap()
                .five_hour
                .unwrap()
                .used_percentage,
            3.5
        );
    }
}
