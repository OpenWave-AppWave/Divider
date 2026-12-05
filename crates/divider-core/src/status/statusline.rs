//! `divider hook claude-statusline` (spec 014 contracts/claude-statusline.md):
//! Claude Code's status line command in Divider sessions. Runs the owner's
//! own status line with the same input and copies its output unchanged,
//! while the figures go to the daemon as a `usage.report`.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use divider_proto::rpc::{ClaudeLimit, ClaudeRateLimits, ClaudeReport, UsageReportParams, method};
use serde_json::Value;

use crate::ipc::call;
use crate::paths::Paths;
use crate::session::terminator::Terminator;

const MAX_INPUT: u64 = 1024 * 1024;
/// The owner's command gets this long.
const OWNER_LIMIT: Duration = Duration::from_secs(5);
/// The report is abandoned this long after the start.
const REPORT_LIMIT: Duration = Duration::from_millis(500);
/// Settings files larger than this are skipped.
const MAX_SETTINGS: u64 = 1024 * 1024;

/// The owner's status line command: project local, project, then user
/// settings; Divider's own entry is skipped (no loop).
pub fn owner_command(input: Option<&Value>, config: &Path, cwd: &Path) -> Option<String> {
    let dir = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(PathBuf::from);
    let project = input
        .and_then(|v| dir(&v["workspace"]["project_dir"]).or_else(|| dir(&v["cwd"])))
        .unwrap_or_else(|| cwd.to_path_buf());
    let files = [
        project.join(".claude").join("settings.local.json"),
        project.join(".claude").join("settings.json"),
        config.join("settings.json"),
    ];
    files.iter().find_map(|f| {
        let file = std::fs::File::open(f).ok()?;
        let mut bytes = Vec::new();
        file.take(MAX_SETTINGS).read_to_end(&mut bytes).ok()?;
        let v: Value = serde_json::from_slice(&bytes).ok()?;
        let sl = &v["statusLine"];
        let command = sl["command"].as_str()?;
        (sl["type"] == "command"
            && !command.trim().is_empty()
            && !command.contains("hook claude-statusline"))
        .then(|| command.to_owned())
    })
}

/// `$CLAUDE_CONFIG_DIR`, else `~/.claude`.
fn config_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| crate::paths::home_dir().map(|h| h.join(".claude")))
        .unwrap_or_default()
}

/// The figures of a status line input, each within the protocol limits;
/// `None` without a usable conversation id.
pub fn report_of(v: &Value) -> Option<ClaudeReport> {
    let limit = |l: &Value| {
        let used = l["used_percentage"].as_f64()?;
        Some(ClaudeLimit {
            used_percentage: used,
            resets_at: l["resets_at"].as_u64().or_else(|| {
                l["resets_at"]
                    .as_f64()
                    .filter(|f| *f >= 0.0)
                    .map(|f| f as u64)
            }),
        })
    };
    let rl = &v["rate_limits"];
    let rate_limits = ClaudeRateLimits {
        five_hour: limit(&rl["five_hour"]),
        seven_day: limit(&rl["seven_day"]),
    };
    let mut r = ClaudeReport {
        session_id: v["session_id"].as_str()?.to_owned(),
        transcript_path: v["transcript_path"].as_str().map(str::to_owned),
        model: v["model"]["id"].as_str().map(str::to_owned),
        cost_usd: v["cost"]["total_cost_usd"].as_f64(),
        rate_limits: (rate_limits.five_hour.is_some() || rate_limits.seven_day.is_some())
            .then_some(rate_limits),
    };
    let now = crate::now_ms();
    // Out-of-range fields are dropped one by one, the rest still goes.
    if crate::usage::validate(&r, now).is_err() {
        r.transcript_path = r.transcript_path.filter(|p| p.len() <= 4096);
        r.model = r
            .model
            .filter(|m| m.len() <= 64 && !m.chars().any(char::is_control));
        r.cost_usd = r
            .cost_usd
            .filter(|c| c.is_finite() && (0.0..=100_000.0).contains(c));
        if r.rate_limits
            .as_ref()
            .is_some_and(|_| crate::usage::validate(&r, now).is_err())
        {
            r.rate_limits = None;
        }
    }
    crate::usage::validate(&r, now).ok().map(|()| r)
}

/// How the owner's command runs (Claude Code's own choice per platform).
fn shell(command: &str) -> Command {
    #[cfg(unix)]
    {
        let mut c = Command::new("/bin/sh");
        c.arg("-c").arg(command);
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        c
    }
    #[cfg(windows)]
    {
        match windows_bash() {
            Some(bash) => {
                let mut c = Command::new(bash);
                c.arg("-c").arg(command);
                c
            }
            None => {
                use std::os::windows::process::CommandExt;
                let mut c = Command::new("cmd.exe");
                c.raw_arg(format!("/d /s /c \"{command}\""));
                c
            }
        }
    }
}

/// `$CLAUDE_CODE_GIT_BASH_PATH`, else Git for Windows' `bin\bash.exe`
/// two levels above the first `git.exe` on `PATH`.
#[cfg(windows)]
fn windows_bash() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("CLAUDE_CODE_GIT_BASH_PATH").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join("git.exe"))
        .find(|g| g.is_file())
        .and_then(|g| Some(g.parent()?.parent()?.join("bin").join("bash.exe")))
        .filter(|b| b.is_file())
}

/// Sends the report on its own thread; the receiver hears when it ended.
fn start_report(report: ClaudeReport) -> Option<mpsc::Receiver<Result<(), String>>> {
    let session = std::env::var("DIVIDER_SESSION").ok()?;
    let socket = std::env::var("DIVIDER_SOCKET").ok()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let r = (|| {
            let mut s = crate::ipc::connect_blocking(Path::new(&socket), Some(REPORT_LIMIT))
                .map_err(|e| format!("connect {socket}: {e}"))?;
            if !super::hooks::hello_usage(&mut s)? {
                return Ok(());
            }
            call(
                &mut s,
                2,
                method::USAGE_REPORT,
                UsageReportParams {
                    session,
                    claude: report,
                },
            )
            .map(|_| ())
        })();
        let _ = tx.send(r);
    });
    Some(rx)
}

fn log_once(e: &str) {
    let line = format!(
        "{} [{}] hook claude-statusline: {e}\n",
        crate::now_ms(),
        std::process::id()
    );
    if let Ok(paths) = Paths::from_env()
        && let Ok(mut log) = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&paths.log)
    {
        let _ = log.write_all(line.as_bytes());
    }
}

/// `divider hook claude-statusline`: the owner's exit code, else 0.
pub fn run() -> u8 {
    let start = Instant::now();
    let mut input = Vec::new();
    let _ = std::io::stdin().take(MAX_INPUT + 1).read_to_end(&mut input);
    let parsed: Option<Value> = (input.len() as u64 <= MAX_INPUT)
        .then(|| serde_json::from_slice(&input).ok())
        .flatten();
    let report = parsed.as_ref().and_then(report_of).and_then(start_report);
    let cwd = std::env::current_dir().unwrap_or_default();
    let code = match owner_command(parsed.as_ref(), &config_dir(), &cwd) {
        Some(command) => {
            let dir = parsed
                .as_ref()
                .and_then(|v| v["cwd"].as_str())
                .map(PathBuf::from)
                .filter(|d| d.is_dir())
                .unwrap_or(cwd);
            run_owner(&command, &dir, input, start)
        }
        None => 0,
    };
    if let Some(rx) = report {
        match rx.recv_timeout(REPORT_LIMIT.saturating_sub(start.elapsed())) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => log_once(&e),
            Err(_) => log_once("the daemon did not answer within 500 ms"),
        }
    }
    code
}

/// Runs the owner's command with `input`, copying its stdout to ours as it
/// comes; killed after 5 s.
fn run_owner(command: &str, dir: &Path, input: Vec<u8>, start: Instant) -> u8 {
    let mut cmd = shell(command);
    cmd.current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            log_once(&format!("cannot run the owner's status line: {e}"));
            return 0;
        }
    };
    let tree = Terminator::new(Some(child.id()));
    if let Some(mut stdin) = child.stdin.take() {
        std::thread::spawn(move || {
            let _ = stdin.write_all(&input);
        });
    }
    let (done_tx, done_rx) = mpsc::channel();
    if let Some(mut out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut stdout = std::io::stdout().lock();
            while let Ok(n) = out.read(&mut buf) {
                if n == 0
                    || stdout
                        .write_all(&buf[..n])
                        .and_then(|()| stdout.flush())
                        .is_err()
                {
                    break;
                }
            }
            let _ = done_tx.send(());
        });
    }
    let deadline = start + OWNER_LIMIT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // Whatever is still in the pipe goes out first.
                let _ = done_rx.recv_timeout(deadline.saturating_duration_since(Instant::now()));
                return status.code().map_or(0, |c| c.clamp(0, 255) as u8);
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                tree.kill();
                let _ = child.kill();
                let _ = child.wait();
                log_once("the owner's status line ran longer than 5 s and was stopped");
                return 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("divider-sl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("proj/.claude")).unwrap();
        std::fs::create_dir_all(d.join("cfg")).unwrap();
        d
    }

    fn settings(path: PathBuf, command: &str) {
        std::fs::write(
            path,
            serde_json::to_vec(&json!({"statusLine": {"type": "command", "command": command}}))
                .unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn lookup_order_project_local_then_project_then_user_and_loop_guard() {
        let d = temp("lookup");
        let (proj, cfg) = (d.join("proj"), d.join("cfg"));
        let input = json!({"workspace": {"project_dir": proj}, "cwd": "/elsewhere"});
        assert_eq!(owner_command(Some(&input), &cfg, &d), None);
        settings(cfg.join("settings.json"), "user-line");
        assert_eq!(
            owner_command(Some(&input), &cfg, &d).as_deref(),
            Some("user-line")
        );
        settings(proj.join(".claude/settings.json"), "project-line");
        assert_eq!(
            owner_command(Some(&input), &cfg, &d).as_deref(),
            Some("project-line")
        );
        settings(proj.join(".claude/settings.local.json"), "local-line");
        assert_eq!(
            owner_command(Some(&input), &cfg, &d).as_deref(),
            Some("local-line")
        );
        // Divider's own command (copied settings) is skipped: no loop.
        settings(
            proj.join(".claude/settings.local.json"),
            "'/x/divider' hook claude-statusline",
        );
        assert_eq!(
            owner_command(Some(&input), &cfg, &d).as_deref(),
            Some("project-line")
        );
        // Invalid JSON is skipped too.
        std::fs::write(proj.join(".claude/settings.json"), "{not json").unwrap();
        assert_eq!(
            owner_command(Some(&input), &cfg, &d).as_deref(),
            Some("user-line")
        );
        // Without a project dir: `cwd`, then the process cwd.
        let by_cwd = json!({"cwd": proj});
        assert_eq!(
            owner_command(Some(&by_cwd), &cfg, &d).as_deref(),
            Some("user-line")
        );
        settings(proj.join(".claude/settings.json"), "project-line");
        assert_eq!(
            owner_command(None, &cfg, &proj).as_deref(),
            Some("project-line")
        );
        // Only `type: command` counts.
        std::fs::write(
            cfg.join("settings.json"),
            r#"{"statusLine": {"type": "static", "command": "x"}}"#,
        )
        .unwrap();
        assert_eq!(owner_command(None, &cfg, &d), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn report_keeps_only_the_listed_fields_within_limits() {
        let v = json!({
            "session_id": "abc-1", "transcript_path": "/t.jsonl", "cwd": "/p",
            "model": {"id": "claude-opus-5-5", "display_name": "Opus"},
            "cost": {"total_cost_usd": 1.5, "total_duration_ms": 9},
            "rate_limits": {"five_hour": {"used_percentage": 62.5, "resets_at": 1796380000},
                            "seven_day": {"used_percentage": 81}},
            "context_window": {"x": 1}
        });
        let r = report_of(&v).unwrap();
        assert_eq!(r.session_id, "abc-1");
        assert_eq!(r.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(r.cost_usd, Some(1.5));
        let rl = r.rate_limits.unwrap();
        assert_eq!(rl.five_hour.unwrap().resets_at, Some(1_796_380_000));
        assert_eq!(rl.seven_day.unwrap().used_percentage, 81.0);
        // Out-of-range limits are dropped, the rest stays.
        let mut bad = v.clone();
        bad["rate_limits"]["five_hour"]["used_percentage"] = json!(140);
        let r = report_of(&bad).unwrap();
        assert!(r.rate_limits.is_none() && r.cost_usd == Some(1.5));
        assert!(report_of(&json!({"cost": {}})).is_none());
        assert!(report_of(&json!({"session_id": "a b"})).is_none());
        // Before the first response: no limits at all.
        assert!(
            report_of(&json!({"session_id": "x"}))
                .unwrap()
                .rate_limits
                .is_none()
        );
    }
}
