//! Claude Code: transcript records (research R3) and `claude auth status
//! --json` identity (research R4). Never a credential file.

use std::path::{Path, PathBuf};

use divider_proto::rpc::{Billing, Tokens};
use serde::Deserialize;
use serde_json::Value;

use super::account::{self, Identity};
use super::files;

/// One request's figures from a transcript line.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// `message.id:requestId`, else the line's `uuid`.
    pub key: String,
    pub tokens: Tokens,
    pub model: Option<String>,
}

/// An `assistant` line with `message.usage`; anything else is `None`.
pub fn parse_line(line: &[u8]) -> Option<Record> {
    let v: Value = serde_json::from_slice(line).ok()?;
    if v["type"] != "assistant" {
        return None;
    }
    let m = &v["message"];
    let u = m.get("usage").filter(|u| u.is_object())?;
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let key = match (m["id"].as_str(), v["requestId"].as_str()) {
        (Some(id), Some(req)) => format!("{id}:{req}"),
        _ => v["uuid"].as_str()?.to_owned(),
    };
    Some(Record {
        key,
        tokens: Tokens {
            input: n("input_tokens"),
            output: n("output_tokens"),
            cache_write: n("cache_creation_input_tokens"),
            cache_read: n("cache_read_input_tokens"),
        },
        model: m["model"]
            .as_str()
            .filter(|s| !s.is_empty() && !s.starts_with('<'))
            .map(|s| s.chars().take(64).collect()),
    })
}

/// `<dir>/<stem>/subagents/*.jsonl` next to a transcript.
pub fn subagent_files(transcript: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(stem)) = (transcript.parent(), transcript.file_stem()) else {
        return Vec::new();
    };
    files::list(&dir.join(stem).join("subagents"))
        .into_iter()
        .filter(|(n, _)| n.ends_with(".jsonl"))
        .map(|(_, p)| p)
        .collect()
}

/// The fields of `claude auth status --json` Divider keeps; the rest is
/// dropped while parsing.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatus {
    #[serde(default)]
    pub logged_in: bool,
    pub email: Option<String>,
    pub org_id: Option<String>,
    pub org_name: Option<String>,
    pub subscription_type: Option<String>,
    pub plan_tier: Option<String>,
    pub auth_method: Option<String>,
    pub api_provider: Option<String>,
}

pub fn parse_auth(out: &[u8]) -> Option<AuthStatus> {
    serde_json::from_slice::<AuthStatus>(out)
        .ok()
        .filter(|a| a.logged_in)
}

/// The account of a logged-in Claude Code, when its identity is known.
pub fn identity(a: &AuthStatus) -> Option<Identity> {
    let email = a.email.as_deref().filter(|e| !e.is_empty())?;
    let org = a.org_id.as_deref().filter(|o| !o.is_empty())?;
    let billing = match a.auth_method.as_deref() {
        Some("claude.ai") => Billing::Subscription,
        Some(m) if m.contains("api") || m.contains("key") || m == "console" => Billing::Api,
        _ => Billing::Unknown,
    };
    let plan = a
        .plan_tier
        .as_deref()
        .or(a.subscription_type.as_deref())
        .filter(|p| !p.is_empty() && p.len() <= 40);
    Some(account::anthropic(org, email, plan, billing))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &str = include_str!("testdata/claude/transcript.jsonl");
    const SUBAGENT: &str = include_str!("testdata/claude/subagent.jsonl");

    fn totals(text: &str) -> (std::collections::HashMap<String, Tokens>, Option<String>) {
        let mut map = std::collections::HashMap::new();
        let mut model = None;
        for l in text.lines() {
            if let Some(r) = parse_line(l.as_bytes()) {
                model = r.model.clone().or(model);
                map.insert(r.key, r.tokens);
            }
        }
        (map, model)
    }

    #[test]
    fn repeated_requests_count_once_with_their_last_values() {
        let (map, model) = totals(FIXTURE);
        assert_eq!(map.len(), 3, "three requests, one written three times");
        let mut sum = Tokens::default();
        for t in map.values() {
            sum += *t;
        }
        // Hand-computed from the fixture: the last line of msg_A has 412 output.
        assert_eq!(
            sum,
            Tokens {
                input: 2 + 5 + 7,
                output: 412 + 90 + 33,
                // The third request writes no cache; the first reads none.
                cache_write: 61802 + 1200,
                cache_read: 61802 + 63002,
            }
        );
        assert_eq!(model.as_deref(), Some("claude-opus-5-5"));
        let (sub, _) = totals(SUBAGENT);
        assert_eq!(sub.len(), 1);
        assert_eq!(sub.values().next().unwrap().output, 21);
    }

    #[test]
    fn auth_status_keeps_only_identity_fields() {
        let out = br#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty",
            "email":"Mark@Example.com","orgId":"org-1","orgName":"Mark","subscriptionType":"max",
            "planTier":"max_20x","configDirectory":"/x","loginExpiresAt":1,"other":"x"}"#;
        let a = parse_auth(out).unwrap();
        let id = identity(&a).unwrap();
        assert_eq!(id.billing, Billing::Subscription);
        assert_eq!(id.label, "Claude Max 20x · m…@e…");
        assert_eq!(
            id.key,
            account::anthropic("org-1", "mark@example.com", None, Billing::Unknown).key
        );
        assert!(parse_auth(br#"{"loggedIn":false}"#).is_none());
        assert!(parse_auth(b"not json").is_none());
        let api = AuthStatus {
            auth_method: Some("api_key".into()),
            ..a
        };
        assert_eq!(identity(&api).unwrap().billing, Billing::Api);
    }
}
