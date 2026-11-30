//! Spec 005 end to end: the real `divider tui` in a pseudo-terminal against
//! this computer's daemon (`--host local`), and the SC-001/SC-002 numbers.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use divider_client::{Client, ConnectOptions, CreateParams, SessionState};
use serde_json::json;

use super::common::{TuiPty, cpu_time, median_p95};
use super::sshd::no_prompts;

pub struct Ctx {
    pub hosts: PathBuf,
}

fn tui(ctx: &Ctx, cols: u16, rows: u16) -> TuiPty {
    let args: [&OsStr; 5] = [
        "--host-binaries".as_ref(),
        ctx.hosts.as_os_str(),
        "tui".as_ref(),
        "--host".as_ref(),
        "local".as_ref(),
    ];
    TuiPty::spawn(&args, cols, rows)
}

async fn client(ctx: &Ctx) -> Client {
    let mut o = ConnectOptions::new("local");
    o.host_binaries = Some(ctx.hosts.clone());
    Client::connect(o, no_prompts()).await.unwrap()
}

/// Waits (10 s) until the host's sessions satisfy `done`.
async fn sessions_until(
    c: &Client,
    what: &str,
    done: impl Fn(&[divider_client::SessionInfo]) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let list = c.list_sessions().await.unwrap();
        if done(&list) {
            return;
        }
        assert!(Instant::now() < deadline, "{what}: {list:#?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// US1 / SC-005 / FR-004: create, type, split, a second tab (the hidden
/// tab's sessions stop streaming), quit (everything keeps running), start
/// again: the same tabs and panes.
pub async fn workspace_survives_quit(ctx: Ctx) {
    let mut t = tui(&ctx, 120, 30);
    let first = t.wait_text("No sessions yet");
    let hint = first.lines().last().unwrap_or_default();
    assert!(
        hint.contains("^B prefix") && hint.contains("^B q quit"),
        "{hint}"
    );
    t.send(b"\x02c");
    t.wait_for("a pane", |s| {
        s.lines()
            .nth(1)
            .is_some_and(|l| l.matches('╭').count() == 2)
    });
    t.send(b"echo e2e-$((6*7))\r");
    t.wait_text("e2e-42");
    t.send(b"\x02v");
    t.wait_for("two panes", |s| {
        s.lines()
            .nth(1)
            .is_some_and(|l| l.matches('╭').count() == 3)
    });
    t.send(b"echo right-$((1+1))\r");
    t.wait_text("right-2");
    t.send(b"\x02c");
    let c = client(&ctx).await;
    sessions_until(&c, "three sessions, only the visible one attached", |l| {
        l.len() == 3 && l.iter().map(|s| s.attached).sum::<u32>() == 1
    })
    .await;
    t.send(b"\x02q");
    assert!(t.wait_exit(), "quit exits 0");
    sessions_until(&c, "all running, none attached", |l| {
        l.len() == 3
            && l.iter()
                .all(|s| s.state == SessionState::Running && s.attached == 0)
    })
    .await;

    let mut t = tui(&ctx, 120, 30);
    t.wait_for("both tabs restored", |s| {
        s.lines()
            .next()
            .is_some_and(|l| l.matches(" shell").count() == 2)
    });
    t.send(b"\x02p");
    t.wait_for("the restored split", |s| {
        s.contains("e2e-42") && s.contains("right-2")
    });
    t.send(b"\x02q");
    assert!(t.wait_exit());
}

/// SC-001: typing echo in a pane, on the host (`cat` echoes through the
/// session's tty).
pub async fn typing_latency(ctx: Ctx) {
    let mut t = tui(&ctx, 120, 30);
    t.wait_text("No sessions yet");
    t.send(b"\x02C");
    t.wait_text("Run command");
    t.send(b"cat\r");
    t.wait_for("cat running", |s| {
        s.lines().nth(1).is_some_and(|l| l.contains("cat"))
    });
    std::thread::sleep(Duration::from_millis(500));
    let base = t.screen().matches('z').count();
    let samples: Vec<f64> = (1..=60).map(|i| t.echo_ms(b'z', base + i)).collect();
    let (median, p95) = median_p95(samples[10..].to_vec());
    println!("SC-001 local: typing echo median {median:.1} ms, p95 {p95:.1} ms (50 keys)");
    t.send(b"\x02q");
    assert!(t.wait_exit());
    assert!(p95 < 30.0, "p95 {p95:.1} ms");
}

/// SC-002: 20 sessions, 6 visible panes printing 50 lines/s each; the TUI's
/// CPU over 10 s.
pub async fn cpu_20_sessions_6_panes(ctx: Ctx) {
    let c = client(&ctx).await;
    let mk = |name: String, cmd: &str| CreateParams {
        name: Some(name),
        command: vec!["sh".into(), "-c".into(), cmd.into()],
        cwd: None,
        cols: 80,
        rows: 24,
    };
    for i in 0..14 {
        c.create_session(mk(format!("idle{i}"), "sleep 600"))
            .await
            .unwrap();
    }
    let stream = "i=0; while :; do i=$((i+1)); \
        printf 'line %06d the quick brown fox jumps over the lazy dog 0123456789 abcdefghij %s\\n' $i $i; \
        sleep 0.02; done";
    let mut leaves = Vec::new();
    let mut project = String::new();
    for i in 0..6 {
        let s = c
            .create_session(mk(format!("stream{i}"), stream))
            .await
            .unwrap();
        project = s.project.clone();
        leaves.push(json!({"leaf": {"session": s.id, "created": s.created_ms}}));
    }
    let split = |dir: &str, a: serde_json::Value, b: serde_json::Value| json!({"split": {"dir": dir, "ratio": 500, "a": a, "b": b}});
    let col = |l: &[serde_json::Value]| {
        split(
            "down",
            l[0].clone(),
            split("down", l[1].clone(), l[2].clone()),
        )
    };
    let root = split("right", col(&leaves[..3]), col(&leaves[3..]));
    let focus = leaves[0]["leaf"]["session"].clone();
    c.set_layout(
        "tui",
        json!({"version": 1, "active": 0, "spaces": [
            {"project": project, "active": 0, "tabs": [{"root": root, "focus": focus}]}]}),
    )
    .await
    .unwrap();
    let mut t = tui(&ctx, 200, 50);
    t.wait_for("six streaming panes", |s| {
        s.lines()
            .filter(|l| l.matches("the quick brown fox").count() >= 2)
            .count()
            >= 6
    });
    let pid = t.child.process_id().unwrap();
    std::thread::sleep(Duration::from_secs(2));
    let (cpu0, wall0) = (cpu_time(pid), Instant::now());
    // Keep reading the output like a terminal would, for 10 s.
    while wall0.elapsed() < Duration::from_secs(10) {
        let _ = t.screen();
        std::thread::sleep(Duration::from_millis(16));
    }
    let used = (cpu_time(pid) - cpu0).as_secs_f64() / wall0.elapsed().as_secs_f64();
    println!(
        "SC-002: TUI CPU {:.1} % of one core (20 sessions, 6 visible panes at 50 lines/s each)",
        used * 100.0
    );
    t.send(b"\x02q");
    assert!(t.wait_exit());
    // The budget is for the shipped (optimised) binary: DIVIDER_TEST_BIN.
    if std::env::var_os("DIVIDER_TEST_BIN").is_some() {
        assert!(used < 0.15, "{:.1} %", used * 100.0);
    }
}
