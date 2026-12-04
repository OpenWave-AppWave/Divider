//! omp: session log records and the `omp usage` probes (research R6).
//! Divider never asks omp for a live Anthropic reading (FR-007): Anthropic
//! figures come only from `omp usage --history`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use divider_proto::rpc::{LimitWindow, Tokens, UsageSource};
use serde_json::Value;

use super::account::{self, Identity};
use super::files;

/// One assistant message of a session log.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// The line's `id` (else the caller uses file and offset).
    pub id: Option<String>,
    pub tokens: Tokens,
    /// omp's own cost, USD.
    pub cost: Option<f64>,
    pub model: Option<String>,
    pub provider: Option<String>,
}

pub fn parse_line(line: &[u8]) -> Option<Record> {
    let v: Value = serde_json::from_slice(line).ok()?;
    let m = &v["message"];
    if v["type"] != "message" || m["role"] != "assistant" {
        return None;
    }
    let u = m.get("usage").filter(|u| u.is_object())?;
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let short = |k: &str| {
        m[k].as_str()
            .map(|s| s.chars().take(64).collect::<String>())
    };
    Some(Record {
        id: v["id"].as_str().map(str::to_owned),
        tokens: Tokens {
            input: n("input"),
            output: n("output"),
            cache_write: n("cacheWrite"),
            cache_read: n("cacheRead"),
        },
        cost: u["cost"]["total"]
            .as_f64()
            .filter(|c| c.is_finite() && *c >= 0.0),
        model: short("model"),
        provider: short("provider"),
    })
}

/// omp's folder for a working directory: `--<path without the leading
/// separator, separators as "-">--`.
pub fn slug(cwd: &str) -> String {
    let trimmed = cwd
        .trim_start_matches(['/', '\\'])
        .trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return "--".into();
    }
    format!("--{}--", trimmed.replace(['/', '\\', ':'], "-"))
}

/// The session logs of `cwd` modified at or after `since_ms`, and the
/// files of each log's own folder (subagent logs).
pub fn candidates(home: &Path, cwd: &str, since_ms: u64) -> Vec<PathBuf> {
    files::list(&home.join("sessions").join(slug(cwd)))
        .into_iter()
        .filter(|(n, p)| n.ends_with(".jsonl") && files::mtime_ms(p) >= since_ms)
        .map(|(_, p)| p)
        .collect()
}

/// `<stem>/*.jsonl` next to a log.
pub fn subagent_files(log: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(stem)) = (log.parent(), log.file_stem()) else {
        return Vec::new();
    };
    files::list(&dir.join(stem))
        .into_iter()
        .filter(|(n, _)| n.ends_with(".jsonl"))
        .map(|(_, p)| p)
        .collect()
}

/// Whether omp was used within `days` days (a log folder that recent).
pub fn used_within(home: &Path, now_ms: u64, days: u64) -> bool {
    files::list(&home.join("sessions"))
        .iter()
        .any(|(_, p)| now_ms.saturating_sub(files::mtime_ms(p)) <= days * 86_400_000)
}

/// A provider id Divider passes to `omp usage --provider`.
pub fn valid_provider(p: &str) -> bool {
    (1..=32).contains(&p.len())
        && p.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Providers of `omp usage accounts --json` with their account count.
pub fn parse_accounts(out: &[u8]) -> BTreeMap<String, usize> {
    let mut m = BTreeMap::new();
    if let Ok(v) = serde_json::from_slice::<Value>(out) {
        for a in v["accounts"].as_array().into_iter().flatten() {
            if let Some(p) = a["provider"].as_str().filter(|p| valid_provider(p)) {
                *m.entry(p.to_owned()).or_insert(0) += 1;
            }
        }
    }
    m
}

/// The argv of each probe run (tests check FR-007 against it).
pub fn live_args(provider: &str) -> Option<[String; 4]> {
    (provider != "anthropic" && valid_provider(provider)).then(|| {
        [
            "usage".into(),
            "--json".into(),
            "--provider".into(),
            provider.to_owned(),
        ]
    })
}

pub const HISTORY_ARGS: [&str; 5] = ["usage", "--history", "--json", "--days", "1"];
pub const ACCOUNTS_ARGS: [&str; 3] = ["usage", "accounts", "--json"];

/// One account's readings.
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub identity: Identity,
    pub windows: Vec<LimitWindow>,
}

fn ms(v: &Value) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_f64().filter(|f| *f >= 0.0).map(|f| f as u64))
        .or_else(|| v.as_str().and_then(super::rfc3339_ms))
}

/// `omp usage --json --provider P`.
pub fn parse_live(out: &[u8], fallback_ms: u64) -> Vec<Reading> {
    let Ok(v) = serde_json::from_slice::<Value>(out) else {
        return Vec::new();
    };
    let mut readings = Vec::new();
    for r in v["reports"].as_array().into_iter().flatten() {
        let Some(provider) = r["provider"].as_str().filter(|p| valid_provider(p)) else {
            continue;
        };
        // Never Anthropic from a live report (FR-007), even if omp sent one.
        if provider == "anthropic" {
            continue;
        }
        let md = &r["metadata"];
        let plan = md["subscriptionPlan"].as_str().filter(|p| p.len() <= 40);
        let email = md["email"].as_str().filter(|e| !e.is_empty());
        let id = md["accountId"].as_str().filter(|e| !e.is_empty()).or(email);
        let identity = match (provider, email, id) {
            ("openai-codex", Some(e), _) => {
                account::openai(e, plan, divider_proto::rpc::Billing::Subscription)
            }
            (p, _, Some(id)) => account::other(p, id, plan),
            _ => continue,
        };
        let observed = ms(&r["fetchedAt"]).unwrap_or(fallback_ms);
        let windows = r["limits"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|l| l["amount"]["unit"] == "percent")
            .filter_map(|l| {
                let minutes = l["window"]["durationMs"].as_i64()? / 60_000;
                account::window(
                    minutes,
                    l["scope"]["tier"].as_str(),
                    l["amount"]["usedFraction"].as_f64()? * 100.0,
                    ms(&l["window"]["resetsAt"]),
                    observed,
                    UsageSource::Omp,
                )
            })
            .collect();
        readings.push(Reading { identity, windows });
    }
    readings
}

/// `omp usage --history --json --days 1`: per (account, limit) the newest
/// entry; identities are email-only (history has no organisation).
pub fn parse_history(out: &[u8]) -> Vec<(String, Vec<LimitWindow>)> {
    let Ok(v) = serde_json::from_slice::<Value>(out) else {
        return Vec::new();
    };
    let mut newest: BTreeMap<(String, String), &Value> = BTreeMap::new();
    for e in v["entries"].as_array().into_iter().flatten() {
        if e["provider"] != "anthropic" {
            continue;
        }
        let (Some(email), Some(limit)) = (e["email"].as_str(), e["limitId"].as_str()) else {
            continue;
        };
        let k = (email.to_lowercase(), limit.to_owned());
        let t = ms(&e["recordedAt"]).unwrap_or(0);
        if newest
            .get(&k)
            .is_none_or(|old| ms(&old["recordedAt"]).unwrap_or(0) <= t)
        {
            newest.insert(k, e);
        }
    }
    let mut by_email: BTreeMap<String, Vec<LimitWindow>> = BTreeMap::new();
    for ((email, limit), e) in newest {
        let mut parts = limit.split(':').skip(1);
        let Some(minutes) = parts.next().and_then(window_minutes) else {
            continue;
        };
        let Some(w) = e["usedFraction"].as_f64().and_then(|f| {
            account::window(
                minutes,
                parts.next(),
                f * 100.0,
                ms(&e["resetsAt"]),
                ms(&e["recordedAt"]).unwrap_or(0),
                UsageSource::OmpHistory,
            )
        }) else {
            continue;
        };
        by_email.entry(email).or_default().push(w);
    }
    by_email.into_iter().collect()
}

/// `5h` → 300, `7d` → 10080, `30m` → 30.
fn window_minutes(s: &str) -> Option<i64> {
    let (n, unit) = s.split_at(s.len().checked_sub(1)?);
    let n: i64 = n.parse().ok()?;
    Some(match unit {
        "m" => n,
        "h" => n * 60,
        "d" => n * 1440,
        "w" => n * 10080,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_lines_count_once_with_omp_cost() {
        let text = include_str!("testdata/omp/session.jsonl");
        let recs: Vec<Record> = text
            .lines()
            .filter_map(|l| parse_line(l.as_bytes()))
            .collect();
        assert_eq!(recs.len(), 2);
        let mut sum = Tokens::default();
        let mut cost = 0.0;
        for r in &recs {
            sum += r.tokens;
            cost += r.cost.unwrap();
        }
        assert_eq!(
            sum,
            Tokens {
                input: 6,
                output: 972,
                cache_write: 21550,
                cache_read: 19648,
            }
        );
        assert!((cost - (0.16526 + 0.0305336)).abs() < 1e-9);
        assert_eq!(recs[0].model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(recs[0].provider.as_deref(), Some("anthropic"));
    }

    #[test]
    fn slugs_follow_omp_folders() {
        assert_eq!(
            slug("/mnt/HC_Volume_106431990/divider"),
            "--mnt-HC_Volume_106431990-divider--"
        );
        assert_eq!(slug("/mnt"), "--mnt--");
        assert_eq!(slug("/"), "--");
    }

    #[test]
    fn live_probes_never_ask_for_anthropic() {
        assert!(live_args("anthropic").is_none());
        assert!(live_args("mcp_oauth:profile:x").is_none());
        assert_eq!(live_args("openai-codex").unwrap()[3], "openai-codex");
        let accounts = parse_accounts(include_bytes!("testdata/omp/accounts.json"));
        assert_eq!(
            accounts.keys().cloned().collect::<Vec<_>>(),
            ["anthropic", "openai-codex"],
            "invalid provider ids dropped"
        );
    }

    #[test]
    fn live_report_maps_percent_limits_and_skips_anthropic() {
        let r = parse_live(include_bytes!("testdata/omp/usage-openai-codex.json"), 5);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].identity.provider, "openai");
        assert_eq!(
            r[0].identity.key,
            account::openai("j@example.com", None, divider_proto::rpc::Billing::Unknown).key
        );
        let w = &r[0].windows;
        assert_eq!(w.len(), 2, "the non-percent limit is skipped");
        assert_eq!((w[0].minutes, w[0].used_pct), (300, 25.0));
        assert_eq!(w[1].scope.as_deref(), Some("codex-max"));
        assert_eq!(w[0].observed_ms, 1_796_377_000_000);
        assert_eq!(w[0].source, UsageSource::Omp);
    }

    #[test]
    fn history_keeps_the_newest_entry_per_limit() {
        let h = parse_history(include_bytes!("testdata/omp/history.json"));
        assert_eq!(h.len(), 1);
        let (email, w) = &h[0];
        assert_eq!(email, "m@example.com");
        assert_eq!(w.len(), 2);
        let wk = w.iter().find(|w| w.scope.is_none()).unwrap();
        assert_eq!(
            (wk.minutes, wk.used_pct, wk.observed_ms),
            (10080, 3.0, 2_000)
        );
        let fable = w.iter().find(|w| w.scope.is_some()).unwrap();
        assert_eq!(
            (fable.minutes, fable.scope.as_deref()),
            (10080, Some("fable"))
        );
        assert_eq!(fable.source, UsageSource::OmpHistory);
        assert_eq!(window_minutes("5h"), Some(300));
    }
}
