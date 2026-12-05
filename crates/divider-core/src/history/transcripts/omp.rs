//! omp transcripts (contracts/sources.md "omp").

use divider_proto::history::Role;
use serde_json::Value;

use super::{Message, Parsed, tool_call, tool_result};

pub fn parse(line: &[u8]) -> Parsed {
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return Parsed::Bad;
    };
    match v["type"].as_str() {
        Some("session") => {
            return Parsed::Meta {
                id: v["id"].as_str().map(str::to_owned),
                cwd: v["cwd"].as_str().map(str::to_owned),
                // The `title` line (rewritten in place) is authoritative.
                title: None,
            };
        }
        Some("title") => {
            return Parsed::Meta {
                id: None,
                cwd: None,
                title: v["title"].as_str().map(str::to_owned),
            };
        }
        Some("message") => {}
        // session_init, model_usage, custom, custom_message, model_change,
        // credential_pin, title_change, thinking_level_change, …
        Some(_) => return Parsed::Skip,
        None => return Parsed::Bad,
    }
    let m = &v["message"];
    let role = match m["role"].as_str() {
        Some("user") => Role::User,
        Some("assistant") => Role::Agent,
        Some("toolResult") => Role::Tool,
        Some(_) => return Parsed::Skip,
        None => return Parsed::Bad,
    };
    let text = match &m["content"] {
        Value::String(s) => s.clone(),
        Value::Array(items) if role == Role::Tool => tool_result(&Value::Array(items.clone())),
        Value::Array(items) => items
            .iter()
            .filter_map(|p| match p["type"].as_str() {
                Some("text") => p["text"].as_str().map(str::to_owned),
                Some("toolCall") => Some(tool_call(
                    p["name"].as_str().unwrap_or("tool"),
                    &p["arguments"],
                )),
                // thinking, images: not indexed.
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => return Parsed::Bad,
    };
    Parsed::Message(Message {
        role,
        ts_ms: v["timestamp"].as_str().and_then(crate::usage::rfc3339_ms),
        text,
        id: None,
        cwd: None,
    })
}
