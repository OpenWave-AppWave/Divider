//! Claude Code transcripts (contracts/sources.md "Claude Code").

use divider_proto::history::Role;
use serde_json::Value;

use super::{Message, Parsed, tool_call, tool_result};

pub fn parse(line: &[u8]) -> Parsed {
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return Parsed::Bad;
    };
    let kind = v["type"].as_str().unwrap_or("");
    if kind != "user" && kind != "assistant" {
        // Other record types (attachments, API records, permission modes,
        // summaries…) hold nothing to index; metadata may ride along.
        return meta(&v).unwrap_or(Parsed::Skip);
    }
    let content = &v["message"]["content"];
    let mut parts: Vec<String> = Vec::new();
    let mut only_results = true;
    match content {
        Value::String(s) => {
            parts.push(s.clone());
            only_results = false;
        }
        Value::Array(items) => {
            for p in items {
                match p["type"].as_str() {
                    Some("text") => {
                        only_results = false;
                        if let Some(t) = p["text"].as_str() {
                            parts.push(t.to_owned());
                        }
                    }
                    Some("tool_use") => {
                        only_results = false;
                        parts.push(tool_call(p["name"].as_str().unwrap_or("tool"), &p["input"]));
                    }
                    Some("tool_result") => parts.push(tool_result(&p["content"])),
                    // thinking, images, documents: not indexed.
                    _ => only_results = false,
                }
            }
        }
        _ => return Parsed::Bad,
    }
    let role = if kind == "assistant" {
        Role::Agent
    } else if only_results && !parts.is_empty() {
        Role::Tool
    } else {
        Role::User
    };
    Parsed::Message(Message {
        role,
        ts_ms: v["timestamp"].as_str().and_then(crate::usage::rfc3339_ms),
        text: parts.join("\n"),
        id: v["sessionId"].as_str().map(str::to_owned),
        cwd: v["cwd"].as_str().map(str::to_owned),
    })
}

/// `sessionId` / `cwd` of a line carrying them.
fn meta(v: &Value) -> Option<Parsed> {
    let id = v["sessionId"].as_str().map(str::to_owned);
    let cwd = v["cwd"].as_str().map(str::to_owned);
    (id.is_some() || cwd.is_some()).then_some(Parsed::Meta {
        id,
        cwd,
        title: None,
    })
}
