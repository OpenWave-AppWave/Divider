//! Claude Code session-only hooks (contracts/claude-hooks.md): the files the
//! daemon writes, what a session's environment gets, and the
//! `divider hook claude` command that reports hook events back. Spec 014
//! adds Divider's status line to the settings (a second file without it is
//! used when `[usage] claude_statusline` is off).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use divider_proto::PROTOCOL_VERSION;
use divider_proto::rpc::{
    BlockedKind, ClaudeReport, HelloParams, HelloResult, ReportParams, ReportState,
    UsageReportParams, capability, method,
};
use serde_json::{Value, json};

use crate::ipc::call;
use crate::paths::Paths;

/// Largest hook input read from stdin.
const MAX_INPUT: u64 = 1024 * 1024;
/// Longest message kept from a hook event.
pub const MAX_MESSAGE: usize = 2048;

/// What the daemon wrote for this instance.
#[derive(Debug, Clone)]
pub struct HookFiles {
    /// Directory with the `claude` wrapper, put first on sessions' PATH.
    pub bin_dir: PathBuf,
    pub wrapper: PathBuf,
    /// Hooks and Divider's status line (spec 014).
    pub settings: PathBuf,
    /// Hooks only (`[usage] claude_statusline = false`).
    pub settings_hooks: PathBuf,
    /// Session-only Claude Code plugin with the Divider skill (spec 004).
    pub plugin: PathBuf,
}

/// Writes the wrapper, the settings file and the skill plugin under the
/// instance's run dir.
pub fn install(paths: &Paths, divider: &Path) -> std::io::Result<HookFiles> {
    let bin_dir = paths.run.join("agent-bin");
    std::fs::create_dir_all(&bin_dir)?;
    let files = HookFiles {
        wrapper: bin_dir.join("claude"),
        settings: paths.run.join("claude-settings.json"),
        settings_hooks: paths.run.join("claude-settings-hooks.json"),
        plugin: paths.run.join("claude-plugin"),
        bin_dir,
    };
    let bin = divider.to_string_lossy();
    let command = hook_command(&bin, cfg!(windows));
    let hook = json!([{"hooks": [{"type": "command", "command": command, "timeout": 5}]}]);
    let mut settings = json!({
        "hooks": {
            "UserPromptSubmit": hook,
            "PostToolUse": hook,
            "PreToolUse": [{"matcher": "AskUserQuestion", "hooks": hook[0]["hooks"]}],
            "PermissionRequest": hook,
            "Notification": hook,
            "Stop": hook,
        }
    });
    write_atomic(
        &files.settings_hooks,
        &serde_json::to_vec_pretty(&settings).expect("json"),
        0o600,
    )?;
    settings["statusLine"] = json!({
        "type": "command",
        "command": statusline_command(&bin, cfg!(windows)),
    });
    write_atomic(
        &files.settings,
        &serde_json::to_vec_pretty(&settings).expect("json"),
        0o600,
    )?;
    let manifest = files.plugin.join(".claude-plugin");
    let skill = files.plugin.join("skills").join("divider");
    std::fs::create_dir_all(&manifest)?;
    std::fs::create_dir_all(&skill)?;
    write_atomic(
        &manifest.join("plugin.json"),
        divider_proto::skill::plugin_json().as_bytes(),
        0o644,
    )?;
    write_atomic(
        &skill.join("SKILL.md"),
        divider_proto::skill::skill_md().as_bytes(),
        0o644,
    )?;
    // Windows sessions get the hooks through argv and shell functions
    // (specs/007 contracts/sessions.md), never a wrapper on PATH.
    if !cfg!(windows) {
        let wrapper = WRAPPER
            .replace("@DIR@", &sh_quote(&files.bin_dir.to_string_lossy()))
            .replace("@BIN@", &sh_quote(&bin))
            .replace("@SETTINGS@", &sh_quote(&files.settings.to_string_lossy()))
            .replace("@PLUGIN@", &sh_quote(&files.plugin.to_string_lossy()))
            .replace("@LOG@", &sh_quote(&paths.log.to_string_lossy()));
        write_atomic(&files.wrapper, wrapper.as_bytes(), 0o755)?;
    }
    Ok(files)
}

/// The hook command in the settings file. On Windows Claude Code may run
/// it through Git Bash, PowerShell or cmd, which quote paths differently;
/// the session's PATH starts with the daemon's bin directory, so the bare
/// name works in all of them.
fn hook_command(divider: &str, windows: bool) -> String {
    if windows {
        "divider hook claude".to_owned()
    } else {
        format!("{} hook claude", sh_quote(divider))
    }
}

/// Divider's status line command (contracts/claude-statusline.md).
fn statusline_command(divider: &str, windows: bool) -> String {
    if windows {
        "divider hook claude-statusline".to_owned()
    } else {
        format!("{} hook claude-statusline", sh_quote(divider))
    }
}

const WRAPPER: &str = r#"#!/bin/sh
# Written by Divider (dividerd) for its sessions: runs the real Claude Code with
# session-only status hooks (--settings) and the Divider skill (--plugin-dir).
# Your own settings files are never changed.
dir=@DIR@
settings=@SETTINGS@
real=
oldifs=$IFS
set -f
IFS=:
for p in $PATH; do
  [ "$p" = "$dir" ] && continue
  [ -n "$p" ] || p=.
  if [ -f "$p/claude" ] && [ -x "$p/claude" ]; then real=$p/claude; break; fi
done
IFS=$oldifs
set +f
if [ -z "$real" ]; then echo "claude: command not found" >&2; exit 127; fi
if [ -t 0 ] && [ -t 1 ] && [ -n "${DIVIDER_SESSION:-}" ]; then
  if [ -x @BIN@ ]; then exec "$real" --settings "${DIVIDER_CLAUDE_SETTINGS:-$settings}" --plugin-dir @PLUGIN@ "$@"; fi
  echo "$(date +%s)000 [wrapper] "@BIN@" is missing; Claude Code runs without Divider status hooks" >> @LOG@
fi
exec "$real" "$@"
"#;

fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    #[cfg(unix)]
    std::fs::set_permissions(&tmp, std::os::unix::fs::PermissionsExt::from_mode(mode))?;
    #[cfg(not(unix))]
    let _ = mode;
    std::fs::rename(&tmp, path)
}

/// `'…'` for POSIX sh.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `'…'` for PowerShell.
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// The daemon's `PATH`, which sessions inherit.
pub fn daemon_path() -> String {
    std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".into())
}

/// `dir` first in the `PATH` value `path` (`:` or `;` per platform).
pub fn prepend_path(dir: &Path, path: &str) -> String {
    let dirs = std::iter::once(dir.to_path_buf()).chain(std::env::split_paths(path));
    std::env::join_paths(dirs)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_owned())
}

/// Environment and argv changes that give Claude Code the hooks in a
/// session: (extra variables, replacement argv). Nothing when disabled.
/// `statusline` picks the settings file with Divider's status line.
pub fn session_setup(
    files: Option<&HookFiles>,
    enabled: bool,
    statusline: bool,
    command: &[String],
) -> (Vec<(String, String)>, Option<Vec<String>>) {
    setup_for(files, enabled, statusline, command, cfg!(windows))
}

fn setup_for(
    files: Option<&HookFiles>,
    enabled: bool,
    statusline: bool,
    command: &[String],
    windows: bool,
) -> (Vec<(String, String)>, Option<Vec<String>>) {
    let Some(f) = files.filter(|_| enabled) else {
        return (Vec::new(), None);
    };
    let settings = if statusline {
        &f.settings
    } else {
        &f.settings_hooks
    };
    let chosen = (
        "DIVIDER_CLAUDE_SETTINGS".to_owned(),
        settings.to_string_lossy().into_owned(),
    );
    if windows {
        let (mut env, exec) = windows_setup(f, settings, command);
        env.push(chosen);
        return (env, exec);
    }
    let env = vec![
        ("PATH".to_owned(), prepend_path(&f.bin_dir, &daemon_path())),
        // bash imports exported functions, which win over PATH even when
        // startup files put another `claude` first.
        (
            "BASH_FUNC_claude%%".to_owned(),
            format!(
                "() {{  {} \"$@\"; }}",
                sh_quote(&f.wrapper.to_string_lossy())
            ),
        ),
        chosen,
    ];
    // `…/claude ARGS` as the program bypasses PATH: add the settings here.
    let exec = command.split_first().and_then(|(prog, args)| {
        (prog.contains('/') && prog.rsplit('/').next() == Some("claude"))
            .then(|| with_settings(f, settings, prog, args))
    });
    (env, exec)
}

/// `prog --settings <file> --plugin-dir <dir> args…`.
fn with_settings(f: &HookFiles, settings: &Path, prog: &str, args: &[String]) -> Vec<String> {
    let mut argv = vec![
        prog.to_owned(),
        "--settings".to_owned(),
        settings.to_string_lossy().into_owned(),
        "--plugin-dir".to_owned(),
        f.plugin.to_string_lossy().into_owned(),
    ];
    argv.extend_from_slice(args);
    argv
}

/// Windows (specs/007 contracts/sessions.md): `claude[.exe]` as the program
/// gets the settings in argv; PowerShell started without arguments (or as
/// the default shell) gets a session-only `claude` function; Git Bash
/// imports an exported function. No wrapper on PATH.
fn windows_setup(
    f: &HookFiles,
    settings: &Path,
    command: &[String],
) -> (Vec<(String, String)>, Option<Vec<String>>) {
    let file_name = |p: &str| {
        p.rsplit(['/', '\\'])
            .next()
            .unwrap_or(p)
            .to_ascii_lowercase()
    };
    let settings = settings.to_string_lossy();
    let plugin = f.plugin.to_string_lossy();
    let slashed = |p: &str| sh_quote(&p.replace('\\', "/"));
    let env = vec![(
        "BASH_FUNC_claude%%".to_owned(),
        format!(
            "() {{ if [ -t 0 ] && [ -t 1 ]; then command claude --settings {} --plugin-dir {} \"$@\"; \
             else command claude \"$@\"; fi; }}",
            slashed(&settings),
            slashed(&plugin)
        ),
    )];
    let powershell = |shell: String| {
        let function = format!(
            "function global:claude {{ $c = Get-Command -Name claude -CommandType Application \
             -ErrorAction SilentlyContinue | Select-Object -First 1; if (-not $c) {{ Write-Error \
             'claude: command not found'; return }}; & $c.Source --settings {} --plugin-dir {} @args }}",
            ps_quote(&settings),
            ps_quote(&plugin)
        );
        vec![
            shell,
            "-NoLogo".to_owned(),
            "-NoExit".to_owned(),
            "-Command".to_owned(),
            function,
        ]
    };
    let exec = match command.split_first() {
        None => Some(powershell(
            crate::session::windows_shell(std::env::var_os("PATH").as_deref())
                .to_string_lossy()
                .into_owned(),
        )),
        Some((prog, args)) => match file_name(prog).as_str() {
            "claude" | "claude.exe" => Some(with_settings(f, Path::new(&*settings), prog, args)),
            "pwsh" | "pwsh.exe" | "powershell" | "powershell.exe" if args.is_empty() => {
                Some(powershell(prog.clone()))
            }
            _ => None,
        },
    };
    (env, exec)
}

/// What a Claude Code hook event means for the status, if anything.
pub fn map_event(v: &Value) -> Option<(ReportState, Option<BlockedKind>, Option<String>)> {
    let text = |s: Option<&str>| s.map(clean).filter(|s| !s.is_empty());
    let tool = v["tool_name"].as_str();
    Some(match v["hook_event_name"].as_str()? {
        "UserPromptSubmit" | "PostToolUse" => (ReportState::Working, None, None),
        "PreToolUse" if tool == Some("AskUserQuestion") => (
            ReportState::Blocked,
            Some(BlockedKind::Question),
            text(v["tool_input"]["questions"][0]["question"].as_str()),
        ),
        "PermissionRequest" => (
            ReportState::Blocked,
            Some(BlockedKind::Permission),
            tool.map(|t| clean(&format!("Permission to use {t}"))),
        ),
        "Notification" => {
            let message = v["message"].as_str();
            let kind = match v["notification_type"].as_str() {
                Some("permission_prompt") => BlockedKind::Permission,
                Some("elicitation_dialog") => BlockedKind::Question,
                None if message.is_some_and(|m| m.contains("permission")) => {
                    BlockedKind::Permission
                }
                _ => return None,
            };
            (ReportState::Blocked, Some(kind), text(message))
        }
        "Stop" => (ReportState::Done, None, None),
        _ => return None,
    })
}

/// One line without control characters, at most [`MAX_MESSAGE`] bytes.
pub fn clean(s: &str) -> String {
    let mut out: String = s.chars().filter(|c| !c.is_control()).collect();
    if out.len() > MAX_MESSAGE {
        let mut end = MAX_MESSAGE;
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
    }
    out
}

/// `divider hook <agent>`: reports one hook event; never fails the agent.
pub fn run_hook(agent: &str) -> u8 {
    if let Err(e) = hook(agent) {
        let line = format!(
            "{} [{}] hook {agent}: {e}; status falls back to the agent's own reports\n",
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
    0
}

fn hook(agent: &str) -> Result<(), String> {
    if agent != "claude" {
        return Err(format!("unknown agent {agent:?}"));
    }
    let mut input = Vec::new();
    std::io::stdin()
        .take(MAX_INPUT + 1)
        .read_to_end(&mut input)
        .map_err(|e| format!("stdin: {e}"))?;
    if input.len() as u64 > MAX_INPUT {
        return Err("hook input larger than 1 MiB".into());
    }
    let event: Value = serde_json::from_slice(&input).map_err(|e| format!("hook input: {e}"))?;
    let Some((state, kind, message)) = map_event(&event) else {
        return Ok(());
    };
    let session = std::env::var("DIVIDER_SESSION").map_err(|_| "DIVIDER_SESSION is not set")?;
    let socket = std::env::var("DIVIDER_SOCKET").map_err(|_| "DIVIDER_SOCKET is not set")?;
    let mut s = crate::ipc::connect_blocking(Path::new(&socket), Some(Duration::from_secs(3)))
        .map_err(|e| format!("connect {socket}: {e}"))?;
    let usage = hello_usage(&mut s)?;
    let report = ReportParams {
        session: session.clone(),
        state,
        kind,
        message,
        agent: Some(agent.to_owned()),
    };
    call(&mut s, 2, method::STATUS_REPORT, report)?;
    // Where the transcript is, so tokens count with the status line off
    // (spec 014 contracts/claude-statusline.md).
    if usage
        && matches!(
            event["hook_event_name"].as_str(),
            Some("UserPromptSubmit" | "Stop")
        )
        && let Some(claude) = transcript_report(&event)
    {
        call(
            &mut s,
            3,
            method::USAGE_REPORT,
            UsageReportParams { session, claude },
        )?;
    }
    Ok(())
}

/// `hello` offering `usage`; whether the daemon negotiated it.
pub(crate) fn hello_usage(s: &mut (impl Read + Write)) -> Result<bool, String> {
    let hello = HelloParams {
        protocol: PROTOCOL_VERSION,
        client_version: divider_proto::VERSION.into(),
        capabilities: vec![capability::USAGE.to_owned()],
    };
    let r = call(s, 1, method::HELLO, hello)?;
    Ok(serde_json::from_value::<HelloResult>(r).is_ok_and(|h| h.has(capability::USAGE)))
}

/// `{session_id, transcript_path}` of a hook or status line input.
fn transcript_report(v: &Value) -> Option<ClaudeReport> {
    Some(ClaudeReport {
        session_id: v["session_id"]
            .as_str()
            .filter(|s| s.len() <= 64)?
            .to_owned(),
        transcript_path: Some(
            v["transcript_path"]
                .as_str()
                .filter(|p| p.len() <= 4096)?
                .to_owned(),
        ),
        ..ClaudeReport::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_events_map_to_states() {
        let ev = |v: Value| map_event(&v);
        assert_eq!(
            ev(json!({"hook_event_name": "UserPromptSubmit", "prompt": "hi"})),
            Some((ReportState::Working, None, None))
        );
        assert_eq!(
            ev(json!({"hook_event_name": "Stop", "stop_hook_active": false})),
            Some((ReportState::Done, None, None))
        );
        assert_eq!(
            ev(json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash"})),
            Some((
                ReportState::Blocked,
                Some(BlockedKind::Permission),
                Some("Permission to use Bash".into())
            ))
        );
        assert_eq!(
            ev(
                json!({"hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion",
                "tool_input": {"questions": [{"question": "Which\nfile?"}]}})
            ),
            Some((
                ReportState::Blocked,
                Some(BlockedKind::Question),
                Some("Whichfile?".into())
            ))
        );
        assert_eq!(
            ev(json!({"hook_event_name": "PreToolUse", "tool_name": "Bash"})),
            None
        );
        assert_eq!(
            ev(
                json!({"hook_event_name": "Notification", "notification_type": "permission_prompt",
                "message": "Claude needs your permission to use Bash"})
            ),
            Some((
                ReportState::Blocked,
                Some(BlockedKind::Permission),
                Some("Claude needs your permission to use Bash".into())
            ))
        );
        assert_eq!(
            ev(
                json!({"hook_event_name": "Notification", "notification_type": "idle_prompt",
                "message": "Claude is waiting for your input"})
            ),
            None
        );
        assert_eq!(
            ev(json!({"hook_event_name": "Notification", "message": "Claude needs your permission to use Edit"}))
                .map(|e| e.1),
            Some(Some(BlockedKind::Permission))
        );
        assert_eq!(ev(json!({"hook_event_name": "SessionStart"})), None);
        assert_eq!(ev(json!({})), None);
    }

    #[test]
    fn messages_are_one_bounded_line() {
        assert_eq!(clean("a\tb\u{1b}[31mc"), "ab[31mc");
        let long = "é".repeat(2000);
        let c = clean(&long);
        assert!(c.len() <= MAX_MESSAGE && c.is_char_boundary(c.len()));
    }

    #[test]
    fn quoting_survives_single_quotes() {
        assert_eq!(sh_quote("/a b/it's"), r"'/a b/it'\''s'");
    }

    #[test]
    fn session_setup_only_when_enabled() {
        let f = HookFiles {
            bin_dir: "/h/.divider/run/i/agent-bin".into(),
            wrapper: "/h/.divider/run/i/agent-bin/claude".into(),
            settings: "/h/.divider/run/i/claude-settings.json".into(),
            settings_hooks: "/h/.divider/run/i/claude-settings-hooks.json".into(),
            plugin: "/h/.divider/run/i/claude-plugin".into(),
        };
        let cmd = |c: &[&str]| c.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            session_setup(Some(&f), false, true, &cmd(&["claude"])),
            (vec![], None)
        );
        assert_eq!(
            session_setup(None, true, true, &cmd(&["claude"])),
            (vec![], None)
        );
        let (env, exec) = session_setup(Some(&f), true, true, &cmd(&["claude", "-c"]));
        assert!(env[0].1.starts_with("/h/.divider/run/i/agent-bin:"));
        assert_eq!(env[1].0, "BASH_FUNC_claude%%");
        assert_eq!(
            env[2],
            (
                "DIVIDER_CLAUDE_SETTINGS".to_owned(),
                "/h/.divider/run/i/claude-settings.json".to_owned()
            )
        );
        assert_eq!(
            exec, None,
            "a bare claude resolves to the wrapper through PATH"
        );
        let (_, exec) = session_setup(Some(&f), true, true, &cmd(&["/opt/claude", "-c"]));
        assert_eq!(
            exec.unwrap(),
            cmd(&[
                "/opt/claude",
                "--settings",
                "/h/.divider/run/i/claude-settings.json",
                "--plugin-dir",
                "/h/.divider/run/i/claude-plugin",
                "-c"
            ])
        );
        let (_, exec) = session_setup(Some(&f), true, true, &cmd(&["/opt/claude-x"]));
        assert_eq!(exec, None);
        // The switch off: the hooks-only file everywhere.
        let (env, exec) = session_setup(Some(&f), true, false, &cmd(&["/opt/claude"]));
        let hooks_only = "/h/.divider/run/i/claude-settings-hooks.json";
        assert_eq!(exec.unwrap()[2], hooks_only);
        assert!(
            env.iter()
                .any(|(k, v)| k == "DIVIDER_CLAUDE_SETTINGS" && v == hooks_only)
        );
    }

    #[test]
    fn installed_settings_add_the_status_line_and_a_hooks_only_variant() {
        let root = std::env::temp_dir().join(format!("divider-hooks-sl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let paths = Paths::new(&root, "0.0.0-test");
        std::fs::create_dir_all(&paths.run).unwrap();
        let f = install(&paths, Path::new("/opt/it's/divider")).unwrap();
        let read =
            |p: &Path| -> Value { serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap() };
        let with = read(&f.settings);
        let without = read(&f.settings_hooks);
        assert_eq!(with["statusLine"]["type"], "command");
        assert_eq!(
            with["statusLine"]["command"],
            r"'/opt/it'\''s/divider' hook claude-statusline"
        );
        assert!(with["statusLine"].get("padding").is_none());
        assert!(without.get("statusLine").is_none());
        assert_eq!(with["hooks"], without["hooks"]);
        #[cfg(unix)]
        {
            let wrapper = std::fs::read_to_string(&f.wrapper).unwrap();
            assert!(wrapper.contains(r#"--settings "${DIVIDER_CLAUDE_SETTINGS:-$settings}""#));
        }
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            statusline_command("C:\\x\\divider.exe", true),
            "divider hook claude-statusline"
        );
    }

    #[test]
    fn hook_input_gives_the_transcript_report() {
        let r = transcript_report(&json!({"session_id": "abc-1", "transcript_path": "/t.jsonl"}))
            .unwrap();
        assert_eq!(
            (r.session_id.as_str(), r.transcript_path.as_deref()),
            ("abc-1", Some("/t.jsonl"))
        );
        assert!(r.rate_limits.is_none() && r.cost_usd.is_none());
        assert!(transcript_report(&json!({"session_id": "abc"})).is_none());
    }

    fn windows_files() -> HookFiles {
        HookFiles {
            bin_dir: r"C:\Users\Jan O'Żółw\.divider\run\i\agent-bin".into(),
            wrapper: r"C:\Users\Jan O'Żółw\.divider\run\i\agent-bin\claude".into(),
            settings: r"C:\Users\Jan O'Żółw\.divider\run\i\claude-settings.json".into(),
            settings_hooks: r"C:\Users\Jan O'Żółw\.divider\run\i\claude-settings-hooks.json".into(),
            plugin: r"C:\Users\Jan O'Żółw\.divider\run\i\claude-plugin".into(),
        }
    }

    #[test]
    fn windows_hook_command_is_the_bare_name() {
        assert_eq!(
            hook_command(r"C:\x y\divider.exe", true),
            "divider hook claude"
        );
        assert_eq!(
            hook_command("/a b/divider", false),
            "'/a b/divider' hook claude"
        );
    }

    #[test]
    fn windows_sessions_get_hooks_per_shell() {
        let f = windows_files();
        let cmd = |c: &[&str]| c.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let settings = r"C:\Users\Jan O'Żółw\.divider\run\i\claude-settings.json";
        let plugin = r"C:\Users\Jan O'Żółw\.divider\run\i\claude-plugin";
        assert_eq!(
            setup_for(Some(&f), false, true, &cmd(&["claude"]), true),
            (vec![], None)
        );
        // claude itself, by name or path, with or without .exe.
        for prog in ["claude", "claude.exe", r"C:\tools\Claude.EXE"] {
            let (env, exec) = setup_for(Some(&f), true, true, &cmd(&[prog, "-c"]), true);
            assert_eq!(
                exec.unwrap(),
                cmd(&[prog, "--settings", settings, "--plugin-dir", plugin, "-c"])
            );
            // No wrapper directory on PATH.
            assert!(env.iter().all(|(k, _)| k != "PATH"), "{env:?}");
        }
        // Git Bash: forward slashes, single quotes escaped for sh.
        let (env, _) = setup_for(Some(&f), true, true, &cmd(&["bash.exe", "-l"]), true);
        assert_eq!(env[0].0, "BASH_FUNC_claude%%");
        assert!(
            env[0].1.contains(
                r"--settings 'C:/Users/Jan O'\''Żółw/.divider/run/i/claude-settings.json'"
            ),
            "{}",
            env[0].1
        );
        assert!(env[0].1.contains("command claude"));
        // PowerShell without arguments, or the default shell: a function.
        for argv in [cmd(&["pwsh"]), cmd(&["powershell.exe"]), vec![]] {
            let (_, exec) = setup_for(Some(&f), true, true, &argv, true);
            let exec = exec.unwrap();
            if argv.is_empty() {
                assert_eq!(exec[0], "powershell.exe", "no pwsh on this PATH");
            } else {
                assert_eq!(exec[0], argv[0]);
            }
            assert_eq!(&exec[1..4], ["-NoLogo", "-NoExit", "-Command"]);
            assert!(
                exec[4].starts_with("function global:claude {"),
                "{}",
                exec[4]
            );
            assert!(
                exec[4].contains(
                    r"--settings 'C:\Users\Jan O''Żółw\.divider\run\i\claude-settings.json'"
                ),
                "{}",
                exec[4]
            );
        }
        // PowerShell with a script, cmd, anything else: left alone.
        for argv in [
            cmd(&["pwsh", "-File", "x.ps1"]),
            cmd(&["cmd"]),
            cmd(&["claude-x"]),
        ] {
            assert_eq!(
                setup_for(Some(&f), true, true, &argv, true).1,
                None,
                "{argv:?}"
            );
        }
    }

    #[test]
    fn path_prepending_uses_the_platform_separator() {
        let sep = if cfg!(windows) { ";" } else { ":" };
        assert_eq!(
            prepend_path(Path::new("/d"), &format!("/a{sep}/b")),
            format!("/d{sep}/a{sep}/b")
        );
    }
}
