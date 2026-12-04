//! Codex: rollout records (research R5) and the `codex app-server` probe.
//! Field names follow upstream `codex-rs` at
//! 6943c606257ab7c04937708cbd88bfc47fc725ef (fixture headers).

use std::path::{Path, PathBuf};

use divider_proto::rpc::{Billing, LimitWindow, Tokens, UsageSource};
use serde_json::{Value, json};

use super::account::{self, Identity};
use super::{files, rfc3339_ms};

/// What one rollout line says.
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    /// `session_meta`: the session's working directory.
    Meta { cwd: String },
    /// `turn_context`: the model.
    Model(String),
    /// `token_count`: cumulative tokens and/or limit windows.
    Count {
        tokens: Option<Tokens>,
        limits: Option<Limits>,
    },
}

/// Limit windows of one snapshot, classified by length.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    pub windows: Vec<LimitWindow>,
    pub plan: Option<String>,
}

pub fn parse_line(line: &[u8]) -> Option<Line> {
    let v: Value = serde_json::from_slice(line).ok()?;
    let p = &v["payload"];
    match v["type"].as_str()? {
        "session_meta" => Some(Line::Meta {
            cwd: p["cwd"].as_str()?.to_owned(),
        }),
        "turn_context" => Some(Line::Model(p["model"].as_str()?.chars().take(64).collect())),
        "event_msg" if p["type"] == "token_count" => {
            let observed = v["timestamp"].as_str().and_then(rfc3339_ms).unwrap_or(0);
            let tokens = p["info"]["total_token_usage"]
                .as_object()
                .map(|u| tokens(&Value::Object(u.clone())));
            let limits = snapshot(
                &p["rate_limits"],
                "window_minutes",
                "used_percent",
                "resets_at",
                "plan_type",
                "limit_id",
                observed,
                UsageSource::CodexRollout,
            );
            (tokens.is_some() || limits.is_some()).then_some(Line::Count { tokens, limits })
        }
        _ => None,
    }
}

/// Cumulative token usage: input excludes cached input (upstream
/// `non_cached_input`), reasoning is part of output.
fn tokens(u: &Value) -> Tokens {
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let cached = n("cached_input_tokens");
    Tokens {
        input: n("input_tokens").saturating_sub(cached),
        output: n("output_tokens"),
        cache_write: 0,
        cache_read: cached,
    }
}

/// A rate-limit snapshot (rollout: snake_case; app server: camelCase).
#[allow(clippy::too_many_arguments)]
fn snapshot(
    s: &Value,
    minutes_key: &str,
    pct_key: &str,
    resets_key: &str,
    plan_key: &str,
    limit_key: &str,
    observed_ms: u64,
    source: UsageSource,
) -> Option<Limits> {
    if !s.is_object() || s[limit_key] == "premium" {
        return None;
    }
    let windows: Vec<LimitWindow> = ["primary", "secondary"]
        .iter()
        .filter_map(|slot| {
            let w = s[slot].as_object()?;
            account::window(
                w.get(minutes_key)?.as_i64()?,
                None,
                w.get(pct_key)?.as_f64()?,
                w.get(resets_key)
                    .and_then(Value::as_u64)
                    .map(|s| s.saturating_mul(1000)),
                observed_ms,
                source,
            )
        })
        .collect();
    if windows.is_empty() {
        return None;
    }
    Some(Limits {
        windows,
        plan: s[plan_key]
            .as_str()
            .filter(|p| p.len() <= 40)
            .map(str::to_owned),
    })
}

/// Rollouts of the last two days under `home` (newest folders first).
pub fn recent_rollouts(home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let sessions = home.join("sessions");
    let mut days = Vec::new();
    for (_, y) in files::list(&sessions).into_iter().rev() {
        for (_, m) in files::list(&y).into_iter().rev() {
            for (_, d) in files::list(&m).into_iter().rev() {
                days.push(d);
                if days.len() == 2 {
                    break;
                }
            }
            if days.len() == 2 {
                break;
            }
        }
        if days.len() == 2 {
            break;
        }
    }
    for d in days {
        out.extend(
            files::list(&d)
                .into_iter()
                .filter(|(n, _)| n.starts_with("rollout-") && n.ends_with(".jsonl"))
                .map(|(_, p)| p),
        );
    }
    out
}

/// Whether Codex was used under `home` within `days` days (a day folder
/// of the rollout tree that recent).
pub fn used_within(home: &Path, now_ms: u64, days: u64) -> bool {
    let sessions = home.join("sessions");
    files::list(&sessions)
        .into_iter()
        .rev()
        .take(1)
        .any(|(_, y)| {
            files::list(&y).into_iter().rev().take(2).any(|(_, m)| {
                files::list(&m)
                    .into_iter()
                    .any(|(_, d)| now_ms.saturating_sub(files::mtime_ms(&d)) <= days * 86_400_000)
            })
        })
}

/// What `codex app-server` reported.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppServer {
    pub identity: Option<Identity>,
    /// `account/read` said API key or nobody signed in.
    pub no_subscription: bool,
    pub limits: Option<Limits>,
}

/// The requests sent to `codex app-server` (one per line).
pub fn requests() -> Vec<u8> {
    let msgs = [
        json!({"id": 1, "method": "initialize",
               "params": {"clientInfo": {"name": "divider", "version": divider_proto::VERSION}}}),
        json!({"method": "initialized"}),
        json!({"id": 2, "method": "account/read", "params": {}}),
        json!({"id": 3, "method": "account/rateLimits/read", "params": {}}),
    ];
    let mut out = Vec::new();
    for m in msgs {
        out.extend(serde_json::to_vec(&m).expect("json"));
        out.push(b'\n');
    }
    out
}

/// The output holds everything needed: the last answer, or an account
/// answer without ChatGPT sign-in (no limits will come).
pub fn answered(out: &[u8]) -> bool {
    out.split(|b| *b == b'\n')
        .filter_map(|l| serde_json::from_slice::<Value>(l).ok())
        .any(|v| {
            v["id"] == 3
                || (v["id"] == 2 && v["result"]["account"]["type"] != "chatgpt")
                || (v["id"] == 2 && v.get("error").is_some())
        })
}

/// Parses `codex app-server`'s answers; `observed_ms` = arrival.
pub fn parse_app_server(out: &[u8], observed_ms: u64) -> Result<AppServer, String> {
    let mut r = AppServer::default();
    let mut seen = false;
    for v in out
        .split(|b| *b == b'\n')
        .filter_map(|l| serde_json::from_slice::<Value>(l).ok())
    {
        // Rate limits are refused without ChatGPT sign-in: then no windows.
        if let Some(e) = v.get("error").filter(|_| v["id"] == 2) {
            return Err(format!(
                "codex app-server: {}",
                e["message"].as_str().unwrap_or("error")
            ));
        }
        let res = &v["result"];
        match v["id"].as_u64() {
            Some(2) => {
                seen = true;
                let a = &res["account"];
                match a["type"].as_str() {
                    Some("chatgpt") => {
                        let plan = a["planType"].as_str().filter(|p| p.len() <= 40);
                        r.identity = a["email"]
                            .as_str()
                            .filter(|e| !e.is_empty())
                            .map(|e| account::openai(e, plan, Billing::Subscription));
                    }
                    _ => r.no_subscription = true,
                }
            }
            Some(3) => {
                r.limits = snapshot(
                    &res["rateLimits"],
                    "windowDurationMins",
                    "usedPercent",
                    "resetsAt",
                    "planType",
                    "limitId",
                    observed_ms,
                    UsageSource::CodexAppServer,
                );
            }
            _ => {}
        }
    }
    if seen {
        Ok(r)
    } else {
        Err("codex app-server gave no account answer".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROLLOUT: &str = include_str!("testdata/codex/rollout.jsonl");

    fn lines(text: &str) -> Vec<Line> {
        text.lines()
            .filter_map(|l| parse_line(l.as_bytes()))
            .collect()
    }

    #[test]
    fn rollout_tokens_are_cumulative_and_windows_classified_by_length() {
        let all = lines(ROLLOUT);
        assert_eq!(
            all[0],
            Line::Meta {
                cwd: "/home/kc/proj".into()
            }
        );
        assert_eq!(all[1], Line::Model("gpt-5.3-codex".into()));
        let counts: Vec<&Line> = all
            .iter()
            .filter(|l| matches!(l, Line::Count { .. }))
            .collect();
        // The last cumulative total wins: input excludes cached input.
        let last = counts
            .iter()
            .rev()
            .find_map(|l| match l {
                Line::Count {
                    tokens: Some(t), ..
                } => Some(*t),
                _ => None,
            })
            .unwrap();
        assert_eq!(
            last,
            Tokens {
                input: 30000 - 24000,
                output: 2100,
                cache_write: 0,
                cache_read: 24000,
            }
        );
        let limits: Vec<&Limits> = counts
            .iter()
            .filter_map(|l| match l {
                Line::Count {
                    limits: Some(l), ..
                } => Some(l),
                _ => None,
            })
            .collect();
        // 5h + weekly; weekly-only in `primary`; the premium snapshot with
        // null windows is skipped entirely.
        assert_eq!(limits.len(), 2);
        let m: Vec<u32> = limits[0].windows.iter().map(|w| w.minutes).collect();
        assert_eq!(m, [300, 10080]);
        assert_eq!(limits[0].windows[0].used_pct, 12.5);
        assert_eq!(limits[0].windows[0].resets_ms, Some(1_796_115_691_000));
        assert_eq!(
            limits[0].windows[0].observed_ms,
            rfc3339_ms("2026-12-04T10:00:05.123Z").unwrap()
        );
        assert_eq!(limits[0].plan.as_deref(), Some("plus"));
        let weekly_only: Vec<u32> = limits[1].windows.iter().map(|w| w.minutes).collect();
        assert_eq!(weekly_only, [10080], "never a 5h window");
    }

    #[test]
    fn app_server_signed_in_api_key_and_none() {
        let ok = include_bytes!("testdata/codex-app-server/chatgpt.jsonl");
        let r = parse_app_server(ok, 77).unwrap();
        let id = r.identity.unwrap();
        assert_eq!(
            id.key,
            account::openai("j@example.com", None, Billing::Unknown).key
        );
        assert_eq!(id.label, "Codex Plus · j…@e…");
        let l = r.limits.unwrap();
        assert_eq!(
            l.windows.iter().map(|w| w.minutes).collect::<Vec<_>>(),
            [300, 10080]
        );
        assert!(
            l.windows
                .iter()
                .all(|w| w.observed_ms == 77 && w.source == UsageSource::CodexAppServer)
        );
        let api =
            parse_app_server(include_bytes!("testdata/codex-app-server/apikey.jsonl"), 1).unwrap();
        assert!(api.no_subscription && api.identity.is_none());
        let none =
            parse_app_server(include_bytes!("testdata/codex-app-server/none.jsonl"), 1).unwrap();
        assert!(none.no_subscription && none.limits.is_none());
        assert!(parse_app_server(b"", 1).is_err());
        assert!(answered(ok) && !answered(b"{\"id\":1}\n"));
    }
}
