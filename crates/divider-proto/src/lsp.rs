//! Language servers on the host (spec 016 contracts/protocol.md,
//! contracts/lsp-stream.md): the `lsp.*` methods' params and results, the
//! `lsp` stream kind's params and Divider notifications, limits, and the
//! fixed client capabilities the daemon initialises every server with.
//! Every object ignores unknown fields, so later specs can add some.

pub mod languages;
pub mod uri;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const STREAM_LSP: &str = "lsp";

/// One LSP message, either direction.
pub const LSP_MESSAGE_MAX: usize = 16 * 1024 * 1024;
/// Client notifications queued before the server is ready, per stream.
pub const LSP_QUEUE_MAX: usize = 32 * 1024 * 1024;
pub const LSP_STREAMS_PER_CONN: usize = 16;
pub const RESOLVE_PATHS_MAX: usize = 100;
pub const LINES_MAX: usize = 1_000;
/// Bytes of one `lsp.lines` line (then `…`).
pub const LINE_TEXT_MAX: usize = 500;
pub const DIAG_PER_FILE: usize = 500;
pub const DIAG_PER_SERVER: usize = 20_000;
pub const INIT_TIMEOUT_SECS: u64 = 60;
pub const IDLE_DEFAULT_MINUTES: u32 = 10;
pub const MAX_SERVERS_DEFAULT: u32 = 8;
/// Restarts allowed within `RESTART_WINDOW_SECS`.
pub const RESTARTS: usize = 3;
pub const RESTART_WINDOW_SECS: u64 = 300;

/// Divider notifications on an `lsp` stream (daemon → client).
pub const STATUS: &str = "$/divider/status";
pub const DOCUMENT_TAKEN: &str = "$/divider/documentTaken";
pub const TRUNCATED: &str = "$/divider/truncated";
/// The server sent `workspace/diagnostic/refresh`: pull diagnostics again.
pub const DIAGNOSTIC_REFRESH: &str = "$/divider/diagnosticRefresh";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolveParams {
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ResolveResult {
    #[serde(default)]
    pub items: Vec<Resolved>,
}

/// Why a path has no language server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    UnknownLanguage,
    NoServer,
    Disabled,
    NoRoot,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Resolved {
    pub path: String,
    pub language: Option<String>,
    /// Set when a server is configured for the language, even if not available.
    pub server: Option<String>,
    pub root: Option<String>,
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<Reason>,
    /// Command names looked up (`no_server`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tried: Vec<String>,
}

/// A server's lifecycle state; `Stopped` appears only in `$/divider/status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerState {
    #[default]
    Starting,
    Ready,
    Restarting,
    Failed,
    Stopping,
    Stopped,
}

impl ServerState {
    pub fn as_str(self) -> &'static str {
        match self {
            ServerState::Starting => "starting",
            ServerState::Ready => "ready",
            ServerState::Restarting => "restarting",
            ServerState::Failed => "failed",
            ServerState::Stopping => "stopping",
            ServerState::Stopped => "stopped",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerInfo {
    pub id: u32,
    pub name: String,
    pub root: String,
    pub languages: Vec<String>,
    pub state: ServerState,
    pub pid: Option<u32>,
    pub started_ms: u64,
    pub streams: u32,
    pub documents: u32,
    pub diagnostics: u32,
    /// Resident memory of the server process (Linux).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rss: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// The server's log file on the host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ListResult {
    #[serde(default)]
    pub servers: Vec<ServerInfo>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct StopParams {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<u32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub all: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StopResult {
    #[serde(default)]
    pub stopped: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineLocation {
    pub path: String,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinesParams {
    pub locations: Vec<LineLocation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct LinesResult {
    #[serde(default)]
    pub lines: Vec<Option<String>>,
}

/// Params of an `lsp` stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspParams {
    pub server: String,
    pub root: String,
}

/// `$/divider/status` params.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Status {
    pub state: ServerState,
    pub server: ServerInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position_encoding: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_info: Option<Value>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub restarted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// `data` of `LSP_START_FAILED` with `failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

/// Client requests the daemon forwards (contracts/lsp-stream.md).
pub const ALLOWED_REQUESTS: &[&str] = &[
    "textDocument/completion",
    "completionItem/resolve",
    "textDocument/hover",
    "textDocument/definition",
    "textDocument/references",
    "textDocument/prepareRename",
    "textDocument/rename",
    "textDocument/formatting",
    "textDocument/codeAction",
    "codeAction/resolve",
    "workspace/executeCommand",
    "textDocument/diagnostic",
];

/// The fixed client capabilities of every server's `initialize` (research R3).
pub fn client_capabilities() -> Value {
    json!({
        "general": {"positionEncodings": ["utf-32", "utf-16"]},
        "textDocument": {
            "synchronization": {"didSave": true, "dynamicRegistration": false},
            "completion": {
                "completionItem": {
                    "snippetSupport": false,
                    "documentationFormat": ["markdown", "plaintext"],
                    "resolveSupport": {"properties": ["documentation", "detail", "additionalTextEdits"]},
                    "labelDetailsSupport": true
                },
                "contextSupport": true
            },
            "hover": {"contentFormat": ["markdown", "plaintext"]},
            "definition": {"linkSupport": true},
            "references": {},
            "rename": {"prepareSupport": true},
            "formatting": {},
            "codeAction": {
                "codeActionLiteralSupport": {"codeActionKind": {"valueSet": [
                    "", "quickfix", "refactor", "refactor.extract", "refactor.inline",
                    "refactor.rewrite", "source", "source.organizeImports", "source.fixAll"
                ]}},
                "isPreferredSupport": true,
                "dataSupport": true,
                "resolveSupport": {"properties": ["edit"]}
            },
            "publishDiagnostics": {
                "relatedInformation": true,
                "tagSupport": {"valueSet": [1, 2]},
                "versionSupport": false
            },
            "diagnostic": {"dynamicRegistration": false, "relatedDocumentSupport": false}
        },
        "workspace": {
            "applyEdit": true,
            "workspaceEdit": {"documentChanges": true},
            "configuration": true,
            "workspaceFolders": true,
            "executeCommand": {},
            "diagnostics": {"refreshSupport": true}
        },
        "window": {"workDoneProgress": true}
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_unknown_fields() {
        for reason in [
            Reason::UnknownLanguage,
            Reason::NoServer,
            Reason::Disabled,
            Reason::NoRoot,
        ] {
            let r = Resolved {
                path: "/a.rs".into(),
                reason: Some(reason),
                tried: vec!["x".into()],
                ..Default::default()
            };
            let back: Resolved = serde_json::from_value(json!(r)).unwrap();
            assert_eq!(back, r);
        }
        assert_eq!(
            json!(Reason::UnknownLanguage),
            json!("unknown_language"),
            "wire names are snake_case"
        );
        let r: Resolved =
            serde_json::from_value(json!({"path": "/a", "available": true, "later": 1})).unwrap();
        assert!(r.available && r.server.is_none());
        let s: Status = serde_json::from_value(json!({
            "state": "ready", "server": {"id": 3, "name": "ra", "x": 1},
            "positionEncoding": "utf-32", "restarted": true, "new": {}
        }))
        .unwrap();
        assert_eq!(s.state, ServerState::Ready);
        assert_eq!(s.server.id, 3);
        assert_eq!(s.position_encoding.as_deref(), Some("utf-32"));
        assert!(s.restarted);
        let info = ServerInfo {
            id: 1,
            state: ServerState::Failed,
            message: Some("m".into()),
            ..Default::default()
        };
        assert_eq!(
            serde_json::from_value::<ServerInfo>(json!(info)).unwrap(),
            info
        );
        assert_eq!(
            json!(StopParams {
                id: None,
                all: true
            }),
            json!({"all": true})
        );
    }

    #[test]
    fn client_capabilities_shape() {
        let c = client_capabilities();
        assert_eq!(
            c["general"]["positionEncodings"],
            json!(["utf-32", "utf-16"])
        );
        assert_eq!(
            c["textDocument"]["completion"]["completionItem"]["snippetSupport"],
            json!(false)
        );
        assert!(c["workspace"].get("didChangeWatchedFiles").is_none());
        assert!(!c.to_string().contains("didChangeWatchedFiles"));
        assert!(
            c["workspace"]["workspaceEdit"]
                .get("resourceOperations")
                .is_none()
        );
    }
}
