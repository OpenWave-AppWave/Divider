//! The editor (spec 016), the platform-independent part: text rules, sync
//! with language servers, the document state machine and tab rules,
//! workspace edits, problems, the compare patch and the server-state words.
//! The GPUI views are in `ui::editor`.

pub mod compare;
pub mod edits;
pub mod large;
pub mod model;
pub mod problems;
pub mod sync;
pub mod tabs;
pub mod text;
pub mod workspace_edit;

use divider_client::lsp::{Reason, Resolved, ServerState};

/// The path bar's language-server text, whether it is in the error colour,
/// and its tooltip; `None` for plain-text files.
pub fn resolved_words(r: &Resolved, host: &str) -> Option<(String, bool, Option<String>)> {
    if r.available {
        return None;
    }
    Some(match r.reason? {
        Reason::UnknownLanguage => return None,
        Reason::NoServer => (
            "No language server".into(),
            false,
            Some(format!("Looked for {} on {host}", r.tried.join(", "))),
        ),
        Reason::Disabled => (format!("Language servers off on {host}"), false, None),
        Reason::NoRoot => (
            "Open a file inside a project folder for language features".into(),
            false,
            None,
        ),
    })
}

/// The server state as words, and whether they are in the error colour.
pub fn state_words(server: &str, state: ServerState, progress: Option<&str>) -> (String, bool) {
    match state {
        ServerState::Starting => (format!("Starting {server}…"), false),
        ServerState::Ready => match progress {
            Some(p) => (format!("{server} · {p}"), false),
            None => (server.to_owned(), false),
        },
        ServerState::Restarting => (format!("{server} restarting…"), false),
        ServerState::Failed => (format!("{server} failed"), true),
        ServerState::Stopping | ServerState::Stopped => (format!("{server} stopped"), false),
    }
}

/// `$/progress` as words: "Indexing 45 %" (title, then percentage or message).
pub fn progress_words(value: &serde_json::Value) -> Option<String> {
    let title = value
        .get("title")
        .and_then(|t| t.as_str())
        .unwrap_or("Working");
    if let Some(p) = value.get("percentage").and_then(|p| p.as_u64()) {
        return Some(format!("{title} {p} %"));
    }
    match value.get("message").and_then(|m| m.as_str()) {
        Some(m) => Some(format!("{title} {m}")),
        None => Some(title.to_owned()),
    }
}

/// "Language features need a newer Divider on <host>".
pub fn older_host(host: &str) -> String {
    format!("Language features need a newer Divider on {host}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn words() {
        let mut r = Resolved {
            reason: Some(Reason::NoServer),
            tried: vec!["pyright-langserver".into(), "pylsp".into()],
            ..Default::default()
        };
        let (t, err, tip) = resolved_words(&r, "vps").unwrap();
        assert_eq!((t.as_str(), err), ("No language server", false));
        assert_eq!(tip.unwrap(), "Looked for pyright-langserver, pylsp on vps");
        r.reason = Some(Reason::UnknownLanguage);
        assert_eq!(resolved_words(&r, "vps"), None);
        r.available = true;
        assert_eq!(resolved_words(&r, "vps"), None);
        assert_eq!(
            state_words("ra", ServerState::Failed, None),
            ("ra failed".into(), true)
        );
        assert_eq!(
            state_words("ra", ServerState::Ready, Some("Indexing 45 %")).0,
            "ra · Indexing 45 %"
        );
        assert_eq!(
            progress_words(&json!({"title": "Indexing", "percentage": 45})).unwrap(),
            "Indexing 45 %"
        );
        assert_eq!(
            progress_words(&json!({"title": "Loading", "message": "3/9"})).unwrap(),
            "Loading 3/9"
        );
    }
}
