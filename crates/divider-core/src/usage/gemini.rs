//! Gemini CLI chat logs (JSONL, upstream google-gemini/gemini-cli at
//! d2d10b90a3213704c77c31b58cbb5669cfdadecd, research R16): tokens only.

use std::path::{Path, PathBuf};

use divider_proto::rpc::Tokens;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::files;

/// One model message with tokens.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub id: String,
    pub tokens: Tokens,
    pub model: Option<String>,
}

fn record(m: &Value) -> Option<Record> {
    if m["type"] != "gemini" {
        return None;
    }
    let t = m.get("tokens").filter(|t| t.is_object())?;
    let n = |k: &str| t[k].as_u64().unwrap_or(0);
    let cached = n("cached");
    Some(Record {
        id: m["id"].as_str()?.to_owned(),
        tokens: Tokens {
            input: n("input").saturating_sub(cached).saturating_add(n("tool")),
            output: n("output").saturating_add(n("thoughts")),
            cache_write: 0,
            cache_read: cached,
        },
        model: m["model"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(64).collect()),
    })
}

/// The messages with tokens a line carries (a message record, or a
/// `$set.messages` rewrite).
pub fn parse_line(line: &[u8]) -> Vec<Record> {
    let Ok(v) = serde_json::from_slice::<Value>(line) else {
        return Vec::new();
    };
    match v["$set"]["messages"].as_array() {
        Some(list) => list.iter().filter_map(record).collect(),
        None => record(&v).into_iter().collect(),
    }
}

/// sha256 hex of the project root, as Gemini CLI writes it.
pub fn project_hash(cwd: &str) -> String {
    Sha256::digest(cwd.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The first record's `projectHash`.
fn first_hash(path: &Path, home: &Path) -> Option<String> {
    let line = files::first_line(path, files::Agent::Gemini, home)?;
    let v: Value = serde_json::from_slice(&line).ok()?;
    v["projectHash"].as_str().map(str::to_owned)
}

/// Chat logs of `cwd` modified at or after `since_ms`.
pub fn candidates(home: &Path, cwd: &str, since_ms: u64) -> Vec<PathBuf> {
    let want = project_hash(cwd);
    let mut out = Vec::new();
    for (_, project) in files::list(&home.join("tmp")) {
        for (name, p) in files::list(&project.join("chats")) {
            if name.starts_with("session-")
                && name.ends_with(".jsonl")
                && files::mtime_ms(&p) >= since_ms
                && first_hash(&p, home).as_deref() == Some(want.as_str())
            {
                out.push(p);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_dedupe_by_id_and_set_records_count() {
        let text = include_str!("testdata/gemini/session.jsonl");
        let mut map = std::collections::HashMap::new();
        for l in text.lines() {
            for r in parse_line(l.as_bytes()) {
                map.insert(r.id.clone(), r);
            }
        }
        assert_eq!(map.len(), 2);
        let mut sum = Tokens::default();
        for r in map.values() {
            sum += r.tokens;
        }
        assert_eq!(
            sum,
            Tokens {
                input: (1200 - 1000 + 10) + (3000 - 2000),
                // output + thoughts; the second message has no thoughts.
                output: (50 + 20) + 70,
                cache_write: 0,
                cache_read: 3000,
            }
        );
        assert_eq!(map["m-2"].model.as_deref(), Some("gemini-3.8-flash"));
    }

    #[test]
    fn candidates_match_the_project_hash() {
        let t = super::super::testutil::TempDir::new("gemini");
        let home = t.path().join(".gemini");
        let chats = home.join("tmp/proj-1/chats");
        std::fs::create_dir_all(&chats).unwrap();
        let mine = chats.join("session-2026-12-04T10-00-abcd.jsonl");
        let other = chats.join("session-2026-12-04T10-01-efgh.jsonl");
        std::fs::write(
            &mine,
            format!(
                "{{\"sessionId\":\"s\",\"projectHash\":\"{}\"}}\n",
                project_hash("/w/p")
            ),
        )
        .unwrap();
        std::fs::write(
            &other,
            format!(
                "{{\"sessionId\":\"s\",\"projectHash\":\"{}\"}}\n",
                project_hash("/w/q")
            ),
        )
        .unwrap();
        assert_eq!(candidates(&home, "/w/p", 0), [mine]);
        assert!(candidates(&home, "/w/p", u64::MAX).is_empty());
    }
}
