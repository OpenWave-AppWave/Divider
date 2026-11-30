//! Claude Code session-only hooks (contracts/claude-hooks.md): the files the
//! daemon writes, what a session's environment gets, and the
//! `divider hook claude` command that reports hook events back.

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use divider_proto::rpc::{
    self, BlockedKind, HelloParams, Message, ReportParams, ReportState, method,
};
use divider_proto::{Frame, PROTOCOL_VERSION};
use serde_json::{Value, json};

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
    pub settings: PathBuf,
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
        plugin: paths.run.join("claude-plugin"),
        bin_dir,
    };
    let bin = divider.to_string_lossy();
    let command = format!("{} hook claude", sh_quote(&bin));
    let hook = json!([{"hooks": [{"type": "command", "command": command, "timeout": 5}]}]);
    let settings = json!({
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
    let wrapper = WRAPPER
        .replace("@DIR@", &sh_quote(&files.bin_dir.to_string_lossy()))
        .replace("@BIN@", &sh_quote(&bin))
        .replace("@SETTINGS@", &sh_quote(&files.settings.to_string_lossy()))
        .replace("@PLUGIN@", &sh_quote(&files.plugin.to_string_lossy()))
        .replace("@LOG@", &sh_quote(&paths.log.to_string_lossy()));
    write_atomic(&files.wrapper, wrapper.as_bytes(), 0o755)?;
    Ok(files)
}

const WRAPPER: &str = r#"#!/bin/sh
# Written by Divider (dividerd) for its sessions: runs the real Claude Code with
# session-only status hooks (--settings) and the Divider skill (--plugin-dir).
# Your own settings files are never changed.
dir=@DIR@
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
  if [ -x @BIN@ ]; then exec "$real" --settings @SETTINGS@ --plugin-dir @PLUGIN@ "$@"; fi
  echo "$(date +%s)000 [wrapper] "@BIN@" is missing; Claude Code runs without Divider status hooks" >> @LOG@
fi
exec "$real" "$@"
"#;

fn write_atomic(path: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
    std::fs::rename(&tmp, path)
}

/// `'…'` for POSIX sh.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The daemon's `PATH`, which sessions inherit.
pub fn daemon_path() -> String {
    std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".into())
}

/// Environment and argv changes that give Claude Code the hooks in a
/// session: (extra variables, replacement argv). Nothing when disabled.
pub fn session_setup(
    files: Option<&HookFiles>,
    enabled: bool,
    command: &[String],
) -> (Vec<(String, String)>, Option<Vec<String>>) {
    let Some(f) = files.filter(|_| enabled) else {
        return (Vec::new(), None);
    };
    let path = daemon_path();
    let env = vec![
        (
            "PATH".to_owned(),
            format!("{}:{path}", f.bin_dir.to_string_lossy()),
        ),
        // bash imports exported functions, which win over PATH even when
        // startup files put another `claude` first.
        (
            "BASH_FUNC_claude%%".to_owned(),
            format!(
                "() {{  {} \"$@\"; }}",
                sh_quote(&f.wrapper.to_string_lossy())
            ),
        ),
    ];
    // `…/claude ARGS` as the program bypasses PATH: add the settings here.
    let exec = command.split_first().and_then(|(prog, args)| {
        (prog.contains('/') && prog.rsplit('/').next() == Some("claude")).then(|| {
            let mut argv = vec![
                prog.clone(),
                "--settings".to_owned(),
                f.settings.to_string_lossy().into_owned(),
                "--plugin-dir".to_owned(),
                f.plugin.to_string_lossy().into_owned(),
            ];
            argv.extend_from_slice(args);
            argv
        })
    });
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
    let mut s = UnixStream::connect(&socket).map_err(|e| format!("connect {socket}: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(3)))
        .and_then(|()| s.set_write_timeout(Some(Duration::from_secs(3))))
        .map_err(|e| e.to_string())?;
    let hello = HelloParams {
        protocol: PROTOCOL_VERSION,
        client_version: env!("CARGO_PKG_VERSION").into(),
    };
    call(&mut s, 1, method::HELLO, hello)?;
    let report = ReportParams {
        session,
        state,
        kind,
        message,
        agent: Some(agent.to_owned()),
    };
    call(&mut s, 2, method::STATUS_REPORT, report)?;
    Ok(())
}

/// A blocking request/response on the daemon socket.
fn call(
    s: &mut UnixStream,
    id: u64,
    name: &str,
    params: impl serde::Serialize,
) -> Result<Value, String> {
    let frame =
        rpc::control_frame(&Message::request(id, name, params)).map_err(|e| e.to_string())?;
    s.write_all(&frame).map_err(|e| format!("{name}: {e}"))?;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        while let Some((frame, used)) = Frame::decode(&buf).map_err(|e| e.to_string())? {
            buf.drain(..used);
            if let Frame::Control(json) = frame
                && let Ok(Message::Response { id: got, result }) = Message::decode(&json)
                && got == id
            {
                return result.map_err(|e| format!("{name}: {e}"));
            }
        }
        let n = s.read(&mut chunk).map_err(|e| format!("{name}: {e}"))?;
        if n == 0 {
            return Err(format!("{name}: connection closed"));
        }
        buf.extend_from_slice(&chunk[..n]);
    }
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
            plugin: "/h/.divider/run/i/claude-plugin".into(),
        };
        let cmd = |c: &[&str]| c.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            session_setup(Some(&f), false, &cmd(&["claude"])),
            (vec![], None)
        );
        assert_eq!(session_setup(None, true, &cmd(&["claude"])), (vec![], None));
        let (env, exec) = session_setup(Some(&f), true, &cmd(&["claude", "-c"]));
        assert!(env[0].1.starts_with("/h/.divider/run/i/agent-bin:"));
        assert_eq!(env[1].0, "BASH_FUNC_claude%%");
        assert_eq!(
            exec, None,
            "a bare claude resolves to the wrapper through PATH"
        );
        let (_, exec) = session_setup(Some(&f), true, &cmd(&["/opt/claude", "-c"]));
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
        let (_, exec) = session_setup(Some(&f), true, &cmd(&["/opt/claude-x"]));
        assert_eq!(exec, None);
    }
}
