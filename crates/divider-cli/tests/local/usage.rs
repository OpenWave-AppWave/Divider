//! Spec 014 end to end on this computer: the chained Claude status line
//! (T030), `divider usage` (T031), usage through another daemon's relay
//! (T034) and usage across a handover and a restart (T035).
//!
//! The suite's `PATH` starts with fake `claude`, `codex` and `omp`
//! (`setup` in `local.rs`), so probes never reach the owner's real tools;
//! `claude.sleep` in their folder makes `claude auth status` hang.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use divider_client::{Client, UsageSnapshot};
use divider_core::paths::Paths;
use divider_core::server::Daemon;
use serde_json::{Value, json};

use super::common::{create, endpoint_client, median_p95};
use super::sshd::divider_bin;

pub struct Ctx {
    pub base: PathBuf,
    pub home: PathBuf,
    /// Folder of the fake `claude`, `codex` and `omp`.
    pub fakes: PathBuf,
    /// `--host-binaries` (the build the suite installed).
    pub hosts: PathBuf,
    pub client: Client,
    pub socket: PathBuf,
}

/// The fake tools; every call is logged next to them.
pub const FAKE_CLAUDE: &str = r#"#!/bin/sh
d=$(dirname "$0")
echo "$*" >> "$d/claude.log"
[ -f "$d/claude.sleep" ] && sleep "$(cat "$d/claude.sleep")"
[ "$1 $2" = "auth status" ] && echo '{"loggedIn":false}'
exit 0
"#;
pub const FAKE_OTHER: &str = r#"#!/bin/sh
echo "$(basename "$0") $*" >> "$(dirname "$0")/other.log"
exit 1
"#;

/// The owner's own status line: ANSI colours, UTF-8, two lines, no final
/// newline, depending on its input.
const OWNER_LINE: &str = r#"#!/bin/sh
input=$(cat)
printf '\033[1;35m◆ opus\033[0m \033[2m%s\033[22m\n' "${#input}"
printf 'ctx \033[38;5;208m42%%\033[0m'
"#;

const CONVERSATION: &str = "0b6f3c2e-5d1a-4e7b-9c3f-2a1d4e5f6a7b";

fn now_s() -> u64 {
    divider_core::now_ms() / 1000
}

/// What Claude Code sends to a status line command.
fn input(cwd: &Path, transcript: Option<&Path>) -> Vec<u8> {
    let mut v = json!({
        "session_id": CONVERSATION,
        "cwd": cwd,
        "model": {"id": "claude-opus-5-5", "display_name": "Opus"},
        "cost": {"total_cost_usd": 0.42},
        "rate_limits": {
            "five_hour": {"used_percentage": 62.4, "resets_at": now_s() + 4440},
            "seven_day": {"used_percentage": 40.0, "resets_at": now_s() + 3 * 86_400},
        },
    });
    if let Some(t) = transcript {
        v["transcript_path"] = json!(t);
    }
    serde_json::to_vec(&v).unwrap()
}

/// `command` with `stdin`, timed.
fn timed(mut command: Command, stdin: &[u8]) -> (Output, Duration) {
    let started = Instant::now();
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    let out = child.wait_with_output().unwrap();
    (out, started.elapsed())
}

/// `divider hook claude-statusline` as Claude Code runs it in session
/// `session` of the daemon at `socket`; `config` is `CLAUDE_CONFIG_DIR`
/// (`None`: `~/.claude`).
fn statusline(socket: &Path, session: u64, config: Option<&Path>) -> Command {
    let mut c = Command::new(divider_bin());
    c.args(["hook", "claude-statusline"])
        .env("DIVIDER_SESSION", session.to_string())
        .env("DIVIDER_SOCKET", socket);
    match config {
        Some(dir) => c.env("CLAUDE_CONFIG_DIR", dir),
        None => c.env_remove("CLAUDE_CONFIG_DIR"),
    };
    c
}

/// Sends a status line report without an owner command.
fn report(ctx: &Ctx, socket: &Path, session: u64, transcript: Option<&Path>) {
    let empty = ctx.base.join("no-claude-config");
    std::fs::create_dir_all(&empty).unwrap();
    let (out, _) = timed(
        statusline(socket, session, Some(&empty)),
        &input(&ctx.base, transcript),
    );
    assert!(out.status.success(), "{out:?}");
}

async fn snapshot_until(
    client: &Client,
    what: &str,
    secs: u64,
    mut cond: impl FnMut(&UsageSnapshot) -> bool,
) -> (UsageSnapshot, Duration) {
    let started = Instant::now();
    loop {
        let snap = client.usage(false).await.unwrap();
        if cond(&snap) {
            return (snap, started.elapsed());
        }
        assert!(
            started.elapsed() < Duration::from_secs(secs),
            "timed out: {what}: {snap:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn has_limits(s: &UsageSnapshot) -> bool {
    s.accounts.iter().any(|a| {
        a.provider == "anthropic"
            && a.windows
                .iter()
                .any(|w| w.minutes == 300 && (w.used_pct - 62.4).abs() < 0.01)
            && a.windows.iter().any(|w| w.minutes == 10080)
    })
}

fn cli(ctx: &Ctx, args: &[&str]) -> (Output, Duration) {
    let started = Instant::now();
    let out = Command::new(divider_bin())
        .arg("--host-binaries")
        .arg(&ctx.hosts)
        .args(args)
        .env_remove("DIVIDER_SESSION")
        .env_remove("DIVIDER_SOCKET")
        .env("HOME", &ctx.home)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (out, started.elapsed())
}

/// T030 (SC-003, SC-001 automated part) and T031 (SC-007).
pub async fn statusline_and_cli(ctx: Ctx) {
    let info = create(&ctx.client, "claude-sl", &["sleep", "600"]).await;
    let project = ctx.base.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let owner = ctx.base.join("owner-statusline.sh");
    std::fs::write(&owner, OWNER_LINE).unwrap();
    let exec = <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(0o755);
    std::fs::set_permissions(&owner, exec).unwrap();
    let config = ctx.home.join(".claude");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("settings.json"),
        json!({"statusLine": {"type": "command", "command": owner}}).to_string(),
    )
    .unwrap();
    let stdin = input(&project, None);
    let direct = || {
        let mut c = Command::new("/bin/sh");
        c.arg("-c").arg(&owner).current_dir(&project);
        timed(c, &stdin)
    };

    // The owner's bytes, unchanged; the report reaches the daemon within 5 s.
    let (mine, _) = direct();
    assert!(mine.status.success());
    assert!(mine.stdout.starts_with(b"\x1b[1;35m"), "{mine:?}");
    let (chained, _) = timed(statusline(&ctx.socket, info.id, None), &stdin);
    assert!(chained.status.success(), "{chained:?}");
    assert_eq!(chained.stdout, mine.stdout, "byte-identical status line");
    let (_, seen) = snapshot_until(&ctx.client, "report in usage.get", 5, has_limits).await;
    println!("  report visible after {seen:?}");

    // Overhead p95 ≤ 50 ms over 100 runs (interleaved with direct runs).
    let (mut hook_ms, mut direct_ms) = (Vec::new(), Vec::new());
    for _ in 0..100 {
        let (out, took) = timed(statusline(&ctx.socket, info.id, None), &stdin);
        assert_eq!(out.stdout, mine.stdout);
        hook_ms.push(took.as_secs_f64() * 1e3);
        direct_ms.push(direct().1.as_secs_f64() * 1e3);
    }
    let (hook_med, hook_p95) = median_p95(hook_ms);
    let (direct_med, direct_p95) = median_p95(direct_ms);
    println!(
        "  status line: direct {direct_med:.1}/{direct_p95:.1} ms, chained {hook_med:.1}/{hook_p95:.1} ms (median/p95)"
    );
    assert!(
        hook_p95 - direct_p95 <= 50.0,
        "overhead p95 {:.1} ms",
        hook_p95 - direct_p95
    );

    // `divider usage`: JSON shape, ≤ 6 s with a hanging probe, fast without refresh.
    std::fs::write(ctx.fakes.join("claude.sleep"), "30").unwrap();
    let (out, took) = cli(&ctx, &["usage", "--host", "local", "--json"]);
    assert!(out.status.success(), "{out:?}");
    assert!(
        took <= Duration::from_secs(6),
        "divider usage took {took:?}"
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(v["now_ms"].as_u64().is_some(), "{v}");
    let account = v["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["provider"] == "anthropic")
        .unwrap_or_else(|| panic!("{v}"));
    let minutes: Vec<u64> = account["windows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["minutes"].as_u64().unwrap())
        .collect();
    assert_eq!(minutes, [300, 10080], "{v}");
    assert_eq!(account["windows"][0]["source"], "claude_statusline");
    let session = v["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["session"] == info.id)
        .unwrap_or_else(|| panic!("{v}"));
    assert_eq!(session["agent"], "claude");
    assert!((session["cost_usd"].as_f64().unwrap() - 0.42).abs() < 1e-9);
    let log = std::fs::read_to_string(ctx.fakes.join("claude.log")).unwrap_or_default();
    assert!(
        log.contains("auth status --json"),
        "the refresh started the probe: {log}"
    );
    println!("  divider usage with a hanging probe: {took:?}");
    let (out, took) = cli(
        &ctx,
        &["usage", "--host", "local", "--no-refresh", "--json"],
    );
    assert!(out.status.success());
    assert!(took < Duration::from_secs(2), "--no-refresh took {took:?}");
    let _ = std::fs::remove_file(ctx.fakes.join("claude.sleep"));

    // Outside a session without --host: exit 1.
    let (out, _) = cli(&ctx, &["usage"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");

    std::fs::remove_file(config.join("settings.json")).unwrap();
    ctx.client.kill_session("claude-sl").await.unwrap();
}

/// FR-003 switch: `[usage] claude_statusline = false` gives new sessions the
/// settings file without `statusLine`.
pub async fn statusline_switch(ctx: Ctx) {
    let settings_of = |name: &'static str| {
        let client = &ctx.client;
        let out = ctx.base.join(format!("{name}.settings"));
        async move {
            let cmd = format!(
                "cat \"$DIVIDER_CLAUDE_SETTINGS\" > '{}'; exec sleep 600",
                out.display()
            );
            create(client, name, &["sh", "-c", &cmd]).await;
            let deadline = Instant::now() + Duration::from_secs(10);
            let text = loop {
                let text = std::fs::read_to_string(&out).unwrap_or_default();
                if !text.is_empty() {
                    break text;
                }
                assert!(Instant::now() < deadline, "no settings file from {name}");
                tokio::time::sleep(Duration::from_millis(50)).await;
            };
            client.kill_session(name).await.unwrap();
            text
        }
    };
    assert!(settings_of("sl-on").await.contains("statusLine"));
    let dir = ctx.home.join(".config/divider");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("settings.toml"),
        "[usage]\nclaude_statusline = false\n",
    )
    .unwrap();
    let off = settings_of("sl-off").await;
    std::fs::remove_file(dir.join("settings.toml")).unwrap();
    assert!(!off.contains("statusLine"), "{off}");
    assert!(off.contains("hooks"), "{off}");
}

/// A daemon of `instance` under `root`, serving in this process.
async fn daemon(root: &Path, instance: &str) -> (Arc<Daemon>, PathBuf) {
    let paths = Paths::new(root, instance);
    paths.create().unwrap();
    std::fs::write(&paths.pid, std::process::id().to_string()).unwrap();
    let listener = divider_core::ipc::Listener::bind(&paths).unwrap();
    let socket = paths.socket.clone();
    let d = Daemon::new(paths, 0);
    tokio::spawn(d.clone().serve(vec![(instance.to_owned(), listener)]));
    (d, socket)
}

/// T034 (FR-020): a report to daemon A shows up through daemon B under the
/// same root: the session record with B's id, the account merged.
pub async fn relay(ctx: Ctx) {
    let root = ctx.base.join("rl");
    let (_a, a_socket) = daemon(&root, "0.0.1-aaaaaaaaaaaaaaaa").await;
    let a = endpoint_client(&a_socket).await.unwrap();
    let far = create(&a, "far", &["sleep", "600"]).await;
    let (_b, b_socket) = daemon(&root, "0.0.1-bbbbbbbbbbbbbbbb").await;
    let b = endpoint_client(&b_socket).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let shown = loop {
        if let Some(s) = b
            .list_sessions()
            .await
            .unwrap()
            .into_iter()
            .find(|s| s.name == "far")
        {
            break s;
        }
        assert!(Instant::now() < deadline, "B does not show A's session");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    report(&ctx, &a_socket, far.id, None);
    let (on_a, _) = snapshot_until(&a, "report on A", 5, has_limits).await;
    let key = on_a
        .accounts
        .iter()
        .find(|a| a.provider == "anthropic")
        .unwrap()
        .key
        .clone();
    let (on_b, _) = snapshot_until(&b, "A's usage through B", 15, |s| {
        has_limits(s) && s.sessions.iter().any(|u| u.session == shown.id)
    })
    .await;
    assert!(
        on_b.accounts.iter().any(|a| a.key == key),
        "the same account key on both: {on_b:?}"
    );
    let record = on_b
        .sessions
        .iter()
        .find(|u| u.session == shown.id)
        .unwrap();
    assert_eq!(record.agent, "claude");
    assert_eq!(record.cost_usd, Some(0.42));
    if shown.id != far.id {
        assert!(
            on_b.sessions.iter().all(|u| u.session != far.id),
            "A's own id is never shown by B: {on_b:?}"
        );
    }
    a.kill_session("far").await.unwrap();
}

/// T035 (FR-019): after a handover the snapshot has the same session totals
/// and accounts; after a fresh daemon only the accounts remain.
pub async fn handover(ctx: Ctx, new_build: PathBuf) -> u32 {
    let info = create(&ctx.client, "claude-ho", &["sleep", "600"]).await;
    let projects = ctx.home.join(".claude/projects/-srv-api");
    std::fs::create_dir_all(&projects).unwrap();
    let transcript = projects.join(format!("{CONVERSATION}.jsonl"));
    std::fs::write(
        &transcript,
        include_str!("../../../divider-core/src/usage/testdata/claude/transcript.jsonl"),
    )
    .unwrap();
    report(&ctx, &ctx.socket, info.id, Some(&transcript));
    let (before, _) = snapshot_until(&ctx.client, "session totals", 15, |s| {
        has_limits(s)
            && s.sessions
                .iter()
                .any(|u| u.session == info.id && u.tokens.total() > 0)
    })
    .await;
    let totals = |s: &UsageSnapshot| {
        s.sessions
            .iter()
            .find(|u| u.session == info.id)
            .map(|u| (u.tokens, u.cost_usd, u.model.clone()))
    };
    let accounts = |s: &UsageSnapshot| {
        let mut v: Vec<(String, Vec<(u32, u64, u64)>)> = s
            .accounts
            .iter()
            .map(|a| {
                (
                    a.key.clone(),
                    a.windows
                        .iter()
                        .map(|w| (w.minutes, (w.used_pct * 10.0) as u64, w.observed_ms))
                        .collect(),
                )
            })
            .collect();
        v.sort();
        v
    };

    let mut opts = divider_client::ConnectOptions::new("local");
    opts.host_binaries = Some(new_build);
    let new = Client::connect(opts, super::sshd::no_prompts())
        .await
        .expect("new build");
    assert_eq!(
        new.info().pid,
        ctx.client.info().pid,
        "handed over in place"
    );
    let (after, _) = snapshot_until(&new, "totals after the handover", 15, |s| {
        totals(s) == totals(&before)
    })
    .await;
    assert_eq!(accounts(&after), accounts(&before));

    // The stored file has the account (written ≤ 10 s after a change).
    let stored = ctx.home.join(".divider/state/usage.json");
    let key = before.accounts[0].key.clone();
    let deadline = Instant::now() + Duration::from_secs(15);
    while !std::fs::read_to_string(&stored).is_ok_and(|t| t.contains(&key)) {
        assert!(Instant::now() < deadline, "usage.json without the account");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let pid = new.info().pid;
    new.close().await;
    pid
}

/// The second half of T035, after the daemon was killed: a fresh daemon
/// keeps the accounts and has no session records.
pub async fn after_restart(ctx: Ctx) {
    let snap = ctx.client.usage(false).await.unwrap();
    assert!(has_limits(&snap), "accounts kept: {snap:?}");
    assert!(snap.sessions.is_empty(), "{snap:?}");
}
