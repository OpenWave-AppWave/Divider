//! Codex rollouts (contracts/sources.md "Codex"; shapes from upstream
//! `codex-rs/protocol` `RolloutLine`/`ResponseItem`, pinned by the fixture
//! `testdata/codex/rollout-sample.jsonl`).

use divider_proto::history::Role;
use serde_json::Value;

use super::{Message, Parsed, tool_call, tool_result};

/// User messages Codex injects as context, not typed by anyone.
const INJECTED: [&str; 4] = [
    "<environment_context>",
    "<user_instructions>",
    "# AGENTS.md instructions",
    "<user_shell_command>",
];

pub fn parse(line: &[u8]) -> Parsed {
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return Parsed::Bad;
    };
    let p = &v["payload"];
    match v["type"].as_str() {
        Some("session_meta") => {
            return Parsed::Meta {
                id: p["id"].as_str().map(str::to_owned),
                cwd: p["cwd"].as_str().map(str::to_owned),
                title: None,
            };
        }
        Some("response_item") => {}
        // event_msg, turn_context, compacted: nothing to index.
        Some(_) => return Parsed::Skip,
        None => return Parsed::Bad,
    }
    let (role, text) = match p["type"].as_str() {
        Some("message") => {
            let role = match p["role"].as_str() {
                Some("user") => Role::User,
                Some("assistant") => Role::Agent,
                // developer/system prompts are not indexed.
                Some(_) => return Parsed::Skip,
                None => return Parsed::Bad,
            };
            let Some(items) = p["content"].as_array() else {
                return Parsed::Bad;
            };
            let text = items
                .iter()
                .filter(|i| matches!(i["type"].as_str(), Some("input_text" | "output_text")))
                .filter_map(|i| i["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
            if role == Role::User && INJECTED.iter().any(|m| text.trim_start().starts_with(m)) {
                return Parsed::Skip;
            }
            (role, text)
        }
        Some("function_call") => (
            Role::Agent,
            tool_call(p["name"].as_str().unwrap_or("tool"), &p["arguments"]),
        ),
        Some("custom_tool_call") => (
            Role::Agent,
            tool_call(p["name"].as_str().unwrap_or("tool"), &p["input"]),
        ),
        Some("function_call_output" | "custom_tool_call_output") => {
            let out = &p["output"];
            // `output` is a string, or {content|output: …} in some versions.
            let out = match out {
                Value::Object(o) => o.get("content").or(o.get("output")).unwrap_or(out),
                _ => out,
            };
            (Role::Tool, tool_result(out))
        }
        // reasoning (hidden), web_search_call, local_shell_call, other.
        Some(_) => return Parsed::Skip,
        None => return Parsed::Bad,
    };
    Parsed::Message(Message {
        role,
        ts_ms: v["timestamp"].as_str().and_then(crate::usage::rfc3339_ms),
        text,
        id: None,
        cwd: None,
    })
}
