//! `divider usage` (spec 014 contracts/cli.md): the host's account windows
//! and session figures, a table on a terminal and JSON when piped.

use std::collections::HashMap;
use std::io::IsTerminal;
use std::process::ExitCode;

use divider_client::{Client, Error, UsageSnapshot, UsageSource, code, usage_fmt};
use serde_json::json;

use crate::term;

pub async fn run(
    client: &Client,
    host: &str,
    json: bool,
    refresh: bool,
) -> Result<ExitCode, Error> {
    let json = json || !std::io::stdout().is_terminal();
    let snap = match client.usage(refresh).await {
        Ok(s) => s,
        Err(Error::Rpc(r)) if r.code == code::USAGE_UNSUPPORTED => {
            let message =
                format!("the Divider daemon on {host} is older than this client (no usage)");
            term::note(&format!("divider: {message}"));
            if json {
                println!(
                    "{}",
                    json!({"error": {"code": "usage_unsupported", "message": message}})
                );
            }
            return Ok(ExitCode::from(1));
        }
        Err(e) => return Err(e),
    };
    if json {
        println!("{}", serde_json::to_string(&snap).expect("json"));
        return Ok(ExitCode::SUCCESS);
    }
    let names: HashMap<u64, String> = client
        .list_sessions()
        .await
        .map(|l| l.into_iter().map(|s| (s.id, s.name)).collect())
        .unwrap_or_default();
    let color = std::env::var_os("NO_COLOR").is_none();
    print!(
        "{}",
        table(&snap, &names, usage_fmt::local_offset_minutes(), color)
    );
    Ok(ExitCode::SUCCESS)
}

fn source_name(s: UsageSource) -> &'static str {
    match s {
        UsageSource::ClaudeStatusline => "claude status line",
        UsageSource::CodexRollout => "codex session",
        UsageSource::CodexAppServer => "codex app-server",
        UsageSource::Omp => "omp",
        UsageSource::OmpHistory => "omp (recorded)",
    }
}

/// `text` padded to `width` characters.
fn pad(text: &str, width: usize) -> String {
    let n = text.chars().count();
    if n >= width {
        text.chars().take(width).collect()
    } else {
        format!("{text}{}", " ".repeat(width - n))
    }
}

/// The terminal table: accounts, then sessions (no colour thresholds).
pub fn table(
    snap: &UsageSnapshot,
    names: &HashMap<u64, String>,
    offset_min: i32,
    color: bool,
) -> String {
    let muted = |s: &str| {
        if color {
            format!("\x1b[2m{s}\x1b[22m")
        } else {
            s.to_owned()
        }
    };
    let now = snap.now_ms;
    let mut out = String::new();
    if snap.accounts.iter().all(|a| a.windows.is_empty()) {
        out.push_str("no limit readings yet\n");
    } else {
        out.push_str(&format!(
            "{}{}  USED  {}{}AGE\n",
            pad("ACCOUNT", 31),
            pad("WINDOW", 9),
            pad("RESETS", 16),
            pad("SOURCE", 22)
        ));
        for a in snap.accounts.iter().filter(|a| !a.windows.is_empty()) {
            for (i, w) in a.windows.iter().enumerate() {
                let label = if i == 0 { a.label.as_str() } else { "" };
                let reset = w.resets_ms.is_some_and(|r| r <= now);
                let used = if reset {
                    "reset".to_owned()
                } else {
                    format!("{:>4}%", w.used_pct.round() as u32)
                };
                let resets = match w.resets_ms {
                    Some(_) if reset => "-".to_owned(),
                    Some(r) if r - now < 24 * 3_600_000 => {
                        format!("in {}", usage_fmt::countdown(r - now))
                    }
                    Some(r) => usage_fmt::reset_in_at(now, r, offset_min),
                    None => "-".to_owned(),
                };
                let age_ms = now.saturating_sub(w.observed_ms);
                let age = usage_fmt::duration(age_ms);
                let age = if age_ms > divider_client::usage::STALE_MS {
                    age
                } else {
                    muted(&age)
                };
                out.push_str(&format!(
                    "{}{}{:>5}  {}{}{}\n",
                    pad(label, 31),
                    pad(&usage_fmt::window_label(w.minutes, w.scope.as_deref()), 9),
                    used,
                    pad(&resets, 16),
                    muted(&pad(source_name(w.source), 22)),
                    age
                ));
            }
        }
    }
    if !snap.sessions.is_empty() {
        out.push_str(&format!(
            "\n{}{}{}{}{:>8}   COST\n",
            pad("SESSION", 9),
            pad("NAME", 10),
            pad("AGENT", 8),
            pad("MODEL", 19),
            "TOKENS"
        ));
        for s in &snap.sessions {
            let cost = match s.cost_usd {
                Some(c) => format!(
                    "{} {}",
                    usage_fmt::dollars(c),
                    muted(usage_fmt::cost_label(s.billing))
                ),
                None => "no price".to_owned(),
            };
            out.push_str(&format!(
                "{}{}{}{}{:>8}   {}\n",
                pad(&s.session.to_string(), 9),
                pad(names.get(&s.session).map_or("", String::as_str), 10),
                pad(&s.agent, 8),
                pad(s.model.as_deref().unwrap_or("-"), 19),
                usage_fmt::tokens(s.tokens.total()),
                cost
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use divider_client::{
        AccountUsage, Billing, CostSource, LimitWindow, Merge, SessionUsage, Tokens,
    };

    use super::*;

    const NOW: u64 = 1_796_111_251_023;

    fn snap() -> UsageSnapshot {
        let w = |minutes, scope: Option<&str>, pct, resets: Option<u64>, age_min: u64, source| {
            LimitWindow {
                minutes,
                scope: scope.map(str::to_owned),
                used_pct: pct,
                resets_ms: resets,
                observed_ms: NOW - age_min * 60_000,
                source,
            }
        };
        UsageSnapshot {
            now_ms: NOW,
            accounts: vec![AccountUsage {
                key: "ak_3f9c0a1b2c3d4e5f".into(),
                provider: "anthropic".into(),
                label: "Claude Max 20x · m…@d…".into(),
                plan: Some("max_20x".into()),
                billing: Billing::Subscription,
                merge: Merge::Global,
                windows: vec![
                    w(
                        300,
                        None,
                        62.0,
                        Some(NOW + 74 * 60_000),
                        2,
                        UsageSource::ClaudeStatusline,
                    ),
                    w(
                        10080,
                        None,
                        81.0,
                        Some(NOW - 1),
                        2,
                        UsageSource::ClaudeStatusline,
                    ),
                    w(
                        10080,
                        Some("fable"),
                        11.4,
                        Some(NOW + 3 * 86_400_000),
                        41,
                        UsageSource::OmpHistory,
                    ),
                ],
                observed_ms: NOW,
            }],
            sessions: vec![
                SessionUsage {
                    session: 7,
                    agent: "claude".into(),
                    account: None,
                    model: Some("claude-opus-5-5".into()),
                    tokens: Tokens {
                        input: 812,
                        output: 40211,
                        cache_write: 51022,
                        cache_read: 320114,
                    },
                    cost_usd: Some(3.1),
                    cost_source: CostSource::Agent,
                    no_price_model: None,
                    billing: Billing::Subscription,
                    observed_ms: NOW,
                },
                SessionUsage {
                    session: 12,
                    agent: "gemini".into(),
                    account: None,
                    model: Some("gemini-x".into()),
                    tokens: Tokens {
                        input: 12000,
                        ..Tokens::default()
                    },
                    cost_usd: None,
                    cost_source: CostSource::None,
                    no_price_model: Some("gemini-x".into()),
                    billing: Billing::Unknown,
                    observed_ms: NOW,
                },
            ],
        }
    }

    #[test]
    fn table_shape() {
        let names: HashMap<u64, String> = [(7, "api".to_owned())].into();
        let t = table(&snap(), &names, 0, false);
        let lines: Vec<&str> = t.lines().collect();
        assert!(lines[0].starts_with("ACCOUNT") && lines[0].ends_with("AGE"));
        assert!(lines[1].starts_with("Claude Max 20x · m…@d…"));
        assert!(
            lines[1].contains("5h") && lines[1].contains(" 62%") && lines[1].contains("in 1h14m")
        );
        assert!(lines[1].contains("claude status line") && lines[1].ends_with("2m"));
        assert!(lines[2].contains("wk") && lines[2].contains("reset") && lines[2].contains(" - "));
        assert!(
            lines[3].contains("wk fable")
                && lines[3].contains("11%")
                && lines[3].contains("omp (recorded)")
        );
        assert!(lines[3].ends_with("41m"));
        assert!(lines[5].starts_with("SESSION"));
        assert!(
            lines[6].contains("api")
                && lines[6].contains("412k")
                && lines[6].ends_with("≈$3.10 API price est.")
        );
        assert!(lines[7].ends_with("no price"));
        // Colour only mutes; no thresholds.
        let c = table(&snap(), &names, 0, true);
        assert!(!c.contains("\x1b[3") && c.contains("\x1b[2m"));
        let empty = UsageSnapshot {
            now_ms: NOW,
            ..Default::default()
        };
        assert_eq!(table(&empty, &names, 0, false), "no limit readings yet\n");
    }
}
