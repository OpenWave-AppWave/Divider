//! The usage worker end to end on fixtures: reports, discovery, totals,
//! accounts and rekeying, probes, delivery, persistence, the file boundary.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use divider_proto::rpc::{
    AgentState, Billing, ClaudeLimit, ClaudeRateLimits, ClaudeReport, CostSource, Merge, Message,
    Tokens, UsageSource,
};
use divider_proto::{Frame, Priority};
use serde_json::Value;

use super::testutil::TempDir;
use super::*;
use crate::status::hub::Hub;

const NOW: u64 = 1_796_377_000_000;

struct Env {
    t: TempDir,
    hub: Arc<Hub>,
    usage: Arc<Usage>,
    w: Worker,
}

fn env(name: &str) -> Env {
    env_in(TempDir::new(name), "L1")
}

fn env_in(t: TempDir, lineage: &str) -> Env {
    let hub = Arc::new(Hub::default());
    let usage = Usage::new(
        t.path().join("state/usage.json"),
        lineage.into(),
        hub.clone(),
    );
    hub.set_usage(usage.sender());
    let mut w = usage.worker.lock().unwrap().take().unwrap();
    w.user = t.path().join("home");
    w.host = "testhost".into();
    w.prices = Prices::with_override(None, |_| {});
    Env { t, hub, usage, w }
}

impl Env {
    fn home(&self) -> PathBuf {
        self.w.user.clone()
    }

    fn start(&mut self, session: u64, cwd: &str) {
        self.w.handle_at(
            Event::Started {
                session,
                meta: Meta {
                    cwd: cwd.into(),
                    ..Meta::default()
                },
            },
            NOW,
        );
    }

    fn agent(&mut self, session: u64, agent: &str) {
        self.w.handle_at(
            Event::Status {
                session,
                agent: Some(agent.into()),
                state: AgentState::Working,
            },
            NOW,
        );
    }

    fn record(&self, session: u64) -> Option<SessionUsage> {
        self.usage.lock().sessions.get(&session).cloned()
    }

    fn account(&self, key: &str) -> Option<AccountUsage> {
        self.usage.lock().accounts.get(key).cloned()
    }
}

fn write(path: &Path, text: &str) -> PathBuf {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
    path.to_path_buf()
}

fn limits(five: f64, week: f64) -> ClaudeRateLimits {
    ClaudeRateLimits {
        five_hour: Some(ClaudeLimit {
            used_percentage: five,
            resets_at: Some(NOW / 1000 + 3600),
        }),
        seven_day: Some(ClaudeLimit {
            used_percentage: week,
            resets_at: None,
        }),
    }
}

fn auth(email: &str) -> claude::AuthStatus {
    claude::AuthStatus {
        logged_in: true,
        email: Some(email.into()),
        org_id: Some("org-1".into()),
        plan_tier: Some("max_20x".into()),
        auth_method: Some("claude.ai".into()),
        ..Default::default()
    }
}

/// Notifications queued on an outbox: (method, params).
fn notes(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<(Priority, Vec<u8>)>,
) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    while let Ok((p, bytes)) = rx.try_recv() {
        assert_eq!(p, Priority::Control);
        let Ok(Some((Frame::Control(json), _))) = Frame::decode(&bytes) else {
            panic!("not a control frame");
        };
        if let Ok(Message::Notification { method, params }) = Message::decode(&json) {
            out.push((method, params));
        }
    }
    out
}

const TRANSCRIPT: &str = include_str!("testdata/claude/transcript.jsonl");
const SUBAGENT: &str = include_str!("testdata/claude/subagent.jsonl");

/// A Claude session with a reported transcript (and its subagent file).
fn claude_session(
    e: &mut Env,
    session: u64,
    cost: Option<f64>,
    rl: Option<ClaudeRateLimits>,
) -> PathBuf {
    let cfg = e.home().join(".claude");
    let tr = write(&cfg.join("projects/-p/abc.jsonl"), TRANSCRIPT);
    write(
        &cfg.join("projects/-p/abc/subagents/agent-1.jsonl"),
        SUBAGENT,
    );
    e.start(session, "/p");
    e.w.handle_at(
        Event::Report {
            session,
            report: ClaudeReport {
                session_id: "abc".into(),
                transcript_path: Some(tr.to_string_lossy().into_owned()),
                model: Some("claude-opus-5-5".into()),
                cost_usd: cost,
                rate_limits: rl,
            },
        },
        NOW,
    );
    e.w.read_session(session, NOW);
    cfg
}

#[test]
fn rfc3339_times() {
    assert_eq!(rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(
        rfc3339_ms("2026-12-04T10:00:05.123Z"),
        Some(1_796_378_405_123)
    );
    assert_eq!(
        rfc3339_ms("2026-12-04T11:00:05.1+01:00"),
        Some(1_796_378_405_100)
    );
    assert_eq!(rfc3339_ms("yesterday"), None);
}

#[test]
fn report_validation_at_the_trust_boundary() {
    let ok = ClaudeReport {
        session_id: "a-1".into(),
        rate_limits: Some(limits(10.0, 20.0)),
        cost_usd: Some(1.0),
        ..Default::default()
    };
    assert!(validate(&ok, NOW).is_ok());
    let bad = |f: &dyn Fn(&mut ClaudeReport)| {
        let mut r = ok.clone();
        f(&mut r);
        validate(&r, NOW).unwrap_err()
    };
    assert!(bad(&|r| r.session_id = "a/b".into()).contains("session_id"));
    assert!(bad(&|r| r.session_id = "x".repeat(65)).contains("session_id"));
    assert!(bad(&|r| r.cost_usd = Some(f64::NAN)).contains("cost_usd"));
    assert!(bad(&|r| r.cost_usd = Some(-1.0)).contains("cost_usd"));
    assert!(bad(&|r| r.model = Some("m".repeat(65))).contains("model"));
    assert!(bad(&|r| r.transcript_path = Some("p".repeat(4097))).contains("transcript_path"));
    assert!(bad(&|r| r.rate_limits = Some(limits(101.0, 0.0))).contains("five_hour"));
    assert!(
        bad(&|r| r
            .rate_limits
            .as_mut()
            .unwrap()
            .five_hour
            .as_mut()
            .unwrap()
            .resets_at = Some(NOW / 1000 + 400 * 86_400))
        .contains("resets_at")
    );
}

#[test]
fn claude_totals_dedupe_and_count_subagents_with_agent_cost() {
    let mut e = env("claude");
    let cfg = claude_session(&mut e, 7, Some(1.25), Some(limits(62.0, 81.0)));
    let r = e.record(7).unwrap();
    // Main transcript (3 requests, one written three times) + subagent.
    assert_eq!(
        r.tokens,
        Tokens {
            input: 14 + 3,
            output: 535 + 21,
            cache_write: 63002 + 500,
            cache_read: 124804,
        }
    );
    assert_eq!((r.cost_usd, r.cost_source), (Some(1.25), CostSource::Agent));
    assert_eq!(r.billing, Billing::Subscription);
    assert_eq!(r.agent, "claude");
    // Until Claude's identity is known: a host-scoped account.
    let provisional = account::fallback("anthropic", "testhost", &cfg.to_string_lossy()).key;
    assert_eq!(r.account.as_deref(), Some(provisional.as_str()));
    let a = e.account(&provisional).unwrap();
    assert_eq!(a.merge, Merge::Host);
    assert_eq!(a.windows.len(), 2);
    assert_eq!((a.windows[0].minutes, a.windows[0].used_pct), (300, 62.0));
    assert_eq!(a.windows[0].resets_ms, Some((NOW / 1000 + 3600) * 1000));
    assert_eq!(a.windows[0].source, UsageSource::ClaudeStatusline);
    // The same transcript reported again (a second status line run) and a
    // re-read add nothing.
    e.w.trackers.get_mut(&7).unwrap().due = true;
    e.w.read_session(7, NOW);
    assert_eq!(e.record(7).unwrap().tokens, r.tokens);

    // Identity arrives: the readings move to the real account, which
    // makes the next push a full snapshot.
    let _ = e.usage.take_changes();
    e.w.probe_done(
        ProbeKey::ClaudeAuth(cfg.clone()),
        ProbeResult::Claude(Ok(Some(auth("m@example.com")))),
        NOW + 1,
    );
    let real = account::anthropic("org-1", "m@example.com", None, Billing::Unknown).key;
    assert!(e.account(&provisional).is_none());
    let a = e.account(&real).unwrap();
    assert_eq!(
        (a.merge, a.label.as_str()),
        (Merge::Global, "Claude Max 20x · m…@e…")
    );
    assert_eq!(a.windows.len(), 2);
    let msg = e.usage.take_changes().unwrap();
    let Message::Notification { method, .. } = msg else {
        panic!()
    };
    assert_eq!(method, method::USAGE_SNAPSHOT);
    e.w.read_session(7, NOW + 2);
    assert_eq!(e.record(7).unwrap().account.as_deref(), Some(real.as_str()));
}

#[test]
fn table_cost_without_agent_cost_and_no_price_for_unknown_models() {
    let mut e = env("table");
    claude_session(&mut e, 7, None, None);
    let r = e.record(7).unwrap();
    assert_eq!(r.cost_source, CostSource::Table);
    let opus = e.w.prices.find("claude-opus-5-5").unwrap().clone();
    let haiku = e.w.prices.find("claude-haiku-4-5").unwrap().clone();
    let want = opus.cost(&Tokens {
        input: 14,
        output: 535,
        cache_write: 63002,
        cache_read: 124804,
    }) + haiku.cost(&Tokens {
        input: 3,
        output: 21,
        cache_write: 500,
        cache_read: 0,
    });
    assert!((r.cost_usd.unwrap() - want).abs() < 1e-9);
    assert_eq!(r.billing, Billing::Unknown, "no limits, no identity");
    // A model without a price.
    let cfg = e.home().join(".claude");
    let other = write(
        &cfg.join("projects/-q/def.jsonl"),
        &TRANSCRIPT.replace("claude-opus-5-5", "mystery-model"),
    );
    e.start(8, "/q");
    e.w.handle_at(
        Event::Report {
            session: 8,
            report: ClaudeReport {
                session_id: "def".into(),
                transcript_path: Some(other.to_string_lossy().into_owned()),
                ..Default::default()
            },
        },
        NOW,
    );
    e.w.read_session(8, NOW);
    let r = e.record(8).unwrap();
    assert_eq!((r.cost_usd, r.cost_source), (None, CostSource::None));
    assert_eq!(r.no_price_model.as_deref(), Some("mystery-model"));
    // An API key in the session's environment: API billing.
    let mut m = Meta::new(
        "/q".into(),
        None,
        &[("ANTHROPIC_API_KEY".into(), "x".into())],
    );
    m.homes.clear();
    assert!(m.api.contains(&Agent::Claude) && !m.api.contains(&Agent::Codex));
}

#[test]
fn delivery_order_coalescing_and_no_usage_without_the_flag() {
    let mut e = env("hub");
    e.hub.add(7);
    let (with, mut with_rx) = tokio::sync::mpsc::unbounded_channel();
    let (without, mut without_rx) = tokio::sync::mpsc::unbounded_channel();
    e.hub.subscribe(1, &with, Some(&e.usage));
    e.hub.subscribe(2, &without, None);
    assert!(e.hub.usage_watchers());
    let first: Vec<String> = notes(&mut with_rx).into_iter().map(|n| n.0).collect();
    assert_eq!(first, [method::STATUS_SNAPSHOT, method::USAGE_SNAPSHOT]);
    assert_eq!(notes(&mut without_rx).len(), 1, "status snapshot only");
    // Several changes between two pushes: one notification, latest values.
    claude_session(&mut e, 7, Some(1.0), Some(limits(10.0, 20.0)));
    for pct in [30.0, 40.0] {
        e.w.handle_at(
            Event::Report {
                session: 7,
                report: ClaudeReport {
                    session_id: "abc".into(),
                    rate_limits: Some(limits(pct, 20.0)),
                    ..Default::default()
                },
            },
            NOW + pct as u64,
        );
    }
    e.hub.flush_usage(&e.usage);
    e.hub.flush_usage(&e.usage);
    let n = notes(&mut with_rx);
    assert_eq!(n.len(), 1, "{n:?}");
    assert_eq!(n[0].0, method::USAGE_CHANGED);
    assert_eq!(n[0].1["accounts"][0]["windows"][0]["used_pct"], 40.0);
    assert_eq!(n[0].1["sessions"][0]["session"], 7);
    assert!(notes(&mut without_rx).is_empty());
    // Unsubscribing ends usage too; nothing watches any more.
    e.hub.unsubscribe(1);
    assert!(!e.hub.usage_watchers());
}

#[test]
fn probes_only_while_watched_at_most_every_five_minutes_per_home() {
    let mut e = env("sched");
    let home = e.home();
    std::fs::create_dir_all(home.join(".codex/sessions/2026/12/04")).unwrap();
    std::fs::create_dir_all(home.join(".omp/agent/sessions/--p--")).unwrap();
    let sh = PathBuf::from("/bin/sh");
    e.w.claude_bin = Some(sh.clone());
    e.w.codex_bin = Some(sh.clone());
    e.w.omp_bin = Some(sh);
    e.start(7, "/p");
    e.agent(7, "claude");
    let day = 24 * 60;
    for watching in [false, true] {
        e.w.probes.clear();
        e.w.home_reading_ms.clear();
        e.w.fake_probes = Some(Vec::new());
        let mut runs: HashMap<ProbeKey, Vec<u64>> = HashMap::new();
        for minute in 0..day {
            let now = NOW + minute * 60_000;
            e.w.schedule_probes(watching, now);
            for key in std::mem::take(e.w.fake_probes.as_mut().unwrap()) {
                runs.entry(key.clone()).or_default().push(now);
                let result = match &key {
                    ProbeKey::ClaudeAuth(_) => ProbeResult::Claude(Ok(None)),
                    ProbeKey::Codex(_) => ProbeResult::Codex(Ok(codex::AppServer::default())),
                    ProbeKey::Omp(_) => ProbeResult::Omp(Ok(OmpResult {
                        providers: BTreeMap::new(),
                        live: Vec::new(),
                        history: Vec::new(),
                    })),
                };
                e.w.probes.get_mut(&key).unwrap().running = false;
                e.w.probe_done(key, result, now);
            }
        }
        if !watching {
            assert!(runs.is_empty(), "no probe without a watcher: {runs:?}");
            continue;
        }
        assert_eq!(runs.len(), 3, "claude identity, codex, omp: {runs:?}");
        for (key, times) in &runs {
            let gap = if matches!(key, ProbeKey::ClaudeAuth(_)) {
                CLAUDE_AUTH_EVERY_MS
            } else {
                PROBE_EVERY_MS
            };
            assert!(times.windows(2).all(|w| w[1] - w[0] >= gap), "{key:?}");
            assert!(times.len() as u64 <= day * 60_000 / gap + 1, "{key:?}");
        }
    }
}

fn codex_rollout(home: &Path, name: &str) -> PathBuf {
    write(
        &home.join(format!(".codex/sessions/2026/12/04/{name}")),
        include_str!("testdata/codex/rollout.jsonl"),
    )
}

#[test]
fn codex_session_discovery_tokens_windows_and_identity() {
    let mut e = env("codex");
    let home = e.home();
    codex_rollout(&home, "rollout-2026-12-04T10-00-00-a.jsonl");
    e.start(9, "/home/kc/proj");
    e.agent(9, "codex");
    e.w.read_session(9, NOW);
    let r = e.record(9).unwrap();
    let tokens = Tokens {
        input: 6000,
        output: 2100,
        cache_write: 0,
        cache_read: 24000,
    };
    assert_eq!(r.tokens, tokens);
    assert_eq!(r.model.as_deref(), Some("gpt-5.3-codex"));
    let price = e.w.prices.find("gpt-5.3-codex").unwrap().cost(&tokens);
    assert_eq!(
        (r.cost_usd, r.cost_source),
        (Some(price), CostSource::Table)
    );
    assert_eq!(r.billing, Billing::Subscription);
    let codex_home = home.join(".codex");
    let provisional = account::fallback("openai", "testhost", &codex_home.to_string_lossy()).key;
    let a = e.account(&provisional).unwrap();
    let minutes: Vec<u32> = a.windows.iter().map(|w| w.minutes).collect();
    assert_eq!(minutes, [300, 10080]);
    // The weekly-only snapshot came later: the weekly window is its reading.
    assert_eq!(a.windows[1].used_pct, 3.0);
    // `account/read` gives the identity: rekeyed.
    e.w.probe_done(
        ProbeKey::Codex(codex_home.clone()),
        ProbeResult::Codex(Ok(codex::AppServer {
            identity: Some(account::openai(
                "j@example.com",
                Some("plus"),
                Billing::Subscription,
            )),
            ..Default::default()
        })),
        NOW,
    );
    let real = account::openai("j@example.com", None, Billing::Unknown).key;
    assert!(e.account(&provisional).is_none());
    assert_eq!(e.account(&real).unwrap().windows.len(), 2);

    // Two candidate rollouts for one cwd: no usage rather than a wrong one.
    codex_rollout(&home, "rollout-2026-12-04T10-00-00-b.jsonl");
    e.start(10, "/home/kc/proj");
    e.agent(10, "codex");
    e.w.read_session(10, NOW);
    assert!(e.record(10).is_none());
    assert_eq!(e.w.trackers[&10].discovery, Discovery::Gone);
}

#[test]
fn omp_session_cost_account_link_and_email_fold() {
    let mut e = env("omp");
    let home = e.home();
    write(
        &home.join(".omp/agent/sessions/--home-kc-proj--/2026-12-04T10-00-00-000Z_x.jsonl"),
        include_str!("testdata/omp/session.jsonl"),
    );
    e.start(11, "/home/kc/proj");
    e.agent(11, "omp");
    e.w.read_session(11, NOW);
    let r = e.record(11).unwrap();
    assert_eq!(r.tokens.output, 972);
    assert_eq!(r.cost_source, CostSource::Agent);
    assert!((r.cost_usd.unwrap() - 0.1957936).abs() < 1e-9);
    assert_eq!(r.account, None, "no omp account known yet");
    // omp's history (email-only Anthropic account), one account for the
    // provider: the session links to it.
    let w = account::window(10080, None, 3.0, None, NOW - 1000, UsageSource::OmpHistory).unwrap();
    e.w.omp_readings(
        OmpResult {
            providers: [("anthropic".to_owned(), 1)].into(),
            live: Vec::new(),
            history: vec![("m@example.com".into(), vec![w])],
        },
        NOW,
    );
    let email_only = account::anthropic_email_key("m@example.com");
    assert!(e.account(&email_only).is_some());
    e.w.read_session(11, NOW);
    assert_eq!(
        e.record(11).unwrap().account.as_deref(),
        Some(email_only.as_str())
    );
    // Claude Code reports the org account with that email: folded into one.
    let cfg = e.home().join(".claude");
    e.w.probe_done(
        ProbeKey::ClaudeAuth(cfg),
        ProbeResult::Claude(Ok(Some(auth("M@example.com")))),
        NOW,
    );
    assert!(e.account(&email_only).is_none());
    let org = account::anthropic("org-1", "m@example.com", None, Billing::Unknown).key;
    assert_eq!(e.account(&org).unwrap().windows[0].used_pct, 3.0);
}

#[test]
fn readings_survive_a_restart_and_sessions_a_handover() {
    let t = TempDir::new("restart");
    let root = t.path().to_path_buf();
    let mut e = env_in(t, "L1");
    let cfg = claude_session(&mut e, 7, Some(2.5), Some(limits(50.0, 60.0)));
    let tokens = e.record(7).unwrap().tokens;
    e.w.save(NOW);
    let provisional = account::fallback("anthropic", "testhost", &cfg.to_string_lossy()).key;
    let t = e.t;
    drop((e.hub, e.usage, e.w));
    // A handover keeps the lineage: the session's files are read again.
    let mut e = env_in(t, "L1");
    assert_eq!(e.account(&provisional).unwrap().windows[0].used_pct, 50.0);
    e.start(7, "/p");
    e.w.read_session(7, NOW);
    let r = e.record(7).unwrap();
    assert_eq!((r.tokens, r.cost_usd), (tokens, Some(2.5)));
    let t = e.t;
    drop((e.hub, e.usage, e.w));
    // A fresh daemon (new lineage): only the accounts remain.
    let mut e = env_in(t, "L2");
    assert!(e.account(&provisional).is_some());
    e.start(7, "/p");
    e.w.read_session(7, NOW);
    assert!(e.record(7).is_none());
    assert!(root.join("state/usage.json").is_file());
    // Identity arrives: the provisional account is rekeyed, and the stored
    // file's old copy does not bring it back after the next restart.
    e.w.probe_done(
        ProbeKey::ClaudeAuth(cfg),
        ProbeResult::Claude(Ok(Some(auth("m@example.com")))),
        NOW,
    );
    assert!(e.account(&provisional).is_none());
    e.w.save(NOW);
    let t = e.t;
    drop((e.hub, e.usage, e.w));
    let e = env_in(t, "L3");
    assert!(
        e.account(&provisional).is_none(),
        "a rekeyed account never returns from the file"
    );
    let org = account::anthropic("org-1", "m@example.com", None, Billing::Unknown).key;
    assert_eq!(e.account(&org).unwrap().windows[0].used_pct, 50.0);
}

#[cfg(unix)]
#[test]
fn probes_run_the_tools_as_the_contract_says() {
    use super::testutil::script;
    let t = TempDir::new("tools");
    let dir = t.path();
    let log = dir.join("argv.log");
    let fx = |n: &str| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/usage/testdata")
            .join(n)
    };
    let omp = script(
        dir,
        "omp",
        &format!(
            "echo \"$*\" >> '{log}'\ncase \"$*\" in\n\
             'usage accounts --json') cat '{a}';;\n\
             'usage --json --provider openai-codex') cat '{l}';;\n\
             'usage --history --json --days 1') cat '{h}';;\n\
             *) exit 2;;\nesac",
            log = log.display(),
            a = fx("omp/accounts.json").display(),
            l = fx("omp/usage-openai-codex.json").display(),
            h = fx("omp/history.json").display(),
        ),
    );
    let r = run_omp(&omp).unwrap();
    assert_eq!(r.live.len(), 1);
    assert_eq!(r.history.len(), 1);
    let calls = std::fs::read_to_string(&log).unwrap();
    for line in calls.lines() {
        assert_ne!(line, "usage --json", "never the bare live call (FR-007)");
        assert!(!line.contains("--provider anthropic"), "{line}");
    }
    assert_eq!(calls.lines().count(), 3);

    // codex app-server: answers after reading the requests; a hang is cut.
    let codex = script(
        dir,
        "codex",
        &format!(
            "[ \"$1\" = app-server ] || exit 2\nread a; read b; read c; read d\ncat '{}'\nsleep 30",
            fx("codex-app-server/chatgpt.jsonl").display()
        ),
    );
    let started = std::time::Instant::now();
    let a = run_codex(&codex, dir, probe::LIMIT).unwrap();
    assert!(a.identity.is_some() && a.limits.is_some());
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "stdin closed once answered"
    );
    let hang = script(dir, "codex-hang", "sleep 30");
    assert!(run_codex(&hang, dir, Duration::from_millis(300)).is_err());

    // claude auth status: CLAUDE_CONFIG_DIR only when the session set it.
    let claude = script(
        dir,
        "claude",
        "[ \"$*\" = 'auth status --json' ] || exit 2\n\
         printf '{\"loggedIn\":true,\"email\":\"e@x\",\"orgId\":\"o\",\"cfg\":\"%s\"}' \"$CLAUDE_CONFIG_DIR\"",
    );
    let s = run_claude(&claude, Some(Path::new("/c"))).unwrap().unwrap();
    assert_eq!(s.email.as_deref(), Some("e@x"));
    let out = probe::run(&probe::Run {
        bin: &claude,
        args: &["auth", "status", "--json"],
        env: &[],
        stdin: None,
        done: None,
        limit: probe::LIMIT,
    })
    .unwrap();
    assert!(String::from_utf8_lossy(&out).contains("\"cfg\":\"\""));
}

#[cfg(unix)]
#[test]
fn credential_files_are_never_opened() {
    let mut e = env("decoys");
    let home = e.home();
    let decoys = [
        write(&home.join(".claude/.credentials.json"), "{\"secret\":1}"),
        write(&home.join(".claude.json"), "{\"primaryApiKey\":\"x\"}"),
        write(&home.join(".codex/auth.json"), "{\"tokens\":1}"),
        write(&home.join(".gemini/oauth_creds.json"), "{\"t\":1}"),
    ];
    // A symlink inside the projects folder pointing at a credential file.
    let link = home.join(".claude/projects/-p/link.jsonl");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&decoys[0], &link).unwrap();
    claude_session(&mut e, 7, None, None);
    for p in decoys.iter().chain([&link]) {
        e.w.handle_at(
            Event::Report {
                session: 7,
                report: ClaudeReport {
                    session_id: "abc".into(),
                    transcript_path: Some(p.to_string_lossy().into_owned()),
                    ..Default::default()
                },
            },
            NOW,
        );
    }
    codex_rollout(&home, "rollout-2026-12-04T10-00-00-a.jsonl");
    write(
        &home.join(".gemini/tmp/x/chats/session-1.jsonl"),
        &format!(
            "{{\"projectHash\":\"{}\"}}\n{}\n",
            gemini::project_hash("/home/kc/proj"),
            r#"{"id":"m","type":"gemini","model":"gemini-3.8-flash","tokens":{"input":5,"output":1,"cached":0}}"#
        ),
    );
    for (id, agent) in [(9, "codex"), (10, "omp"), (11, "gemini")] {
        e.start(id, "/home/kc/proj");
        e.agent(id, agent);
        e.w.read_session(id, NOW);
    }
    e.w.read_session(7, NOW);
    assert!(e.record(11).is_some(), "the gemini log was found");
    let opened = files::OPENED.lock().unwrap().clone();
    assert!(
        opened.iter().any(|p| p.starts_with(e.t.path())),
        "the session files were read"
    );
    for d in &decoys {
        let d = d.canonicalize().unwrap();
        assert!(!opened.contains(&d), "{} was opened", d.display());
    }
    // The stored file holds no token counts or emails.
    e.w.save(NOW);
    let stored = std::fs::read_to_string(e.t.path().join("state/usage.json")).unwrap();
    assert!(
        !stored.contains("cache_read") && !stored.contains('@'),
        "{stored}"
    );
}
