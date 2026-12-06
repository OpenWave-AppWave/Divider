//! Spec 004 verbs (contracts/cli.md): `run`, `send`, `keys`, `interrupt`,
//! `wait`, `read`. JSON on stdout when it is not a terminal; exit codes from
//! the contract's table.

use std::io::IsTerminal;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Args, ValueEnum};
use divider_client::{
    AgentState, AttachEvent, Client, CreateOptions, CreateParams, Error, Grant, SendParams,
    SessionState, WaitParams, WaitReason, WaitResult, WaitUntil,
};
use serde_json::json;

use crate::term;

/// `--host` of the agent verbs.
#[derive(Args, Debug, Clone)]
pub struct HostArg {
    /// Host to talk to (default inside a Divider session: its own host)
    #[arg(long, value_name = "HOST")]
    pub host: Option<String>,
}

#[derive(Args, Debug)]
pub struct RunArgs {
    /// Return the address at once; the program keeps running
    #[arg(long)]
    pub bg: bool,
    /// Session name (unique on the host)
    #[arg(long)]
    pub name: Option<String>,
    /// Working directory on the host
    #[arg(long)]
    pub cwd: Option<String>,
    /// Foreground: seconds before returning "still running" (exit 124); 0 = no limit
    #[arg(long, value_name = "SECS", default_value_t = 180)]
    pub timeout: u64,
    /// First message for an agent, typed once it is ready for input
    #[arg(long, value_name = "TEXT")]
    pub task: Option<String>,
    /// Keep running when the session it was started from ends
    #[arg(long)]
    pub outlive_parent: bool,
    /// Do not report state changes into the parent agent
    #[arg(long)]
    pub no_report: bool,
    /// Do not give Claude Code Divider's session-only hooks and skill
    #[arg(long)]
    pub no_hooks: bool,
    /// Give the session this vault key (repeatable; the password is asked on the terminal)
    #[arg(long = "key", value_name = "NAME")]
    pub keys: Vec<String>,
    /// Start it on this host, as seen by the serving daemon (spec 011)
    #[arg(long, value_name = "HOST")]
    pub on: Option<String>,
    /// Do not record this session's text into history (spec 019)
    #[arg(long)]
    pub no_record: bool,
    #[command(flatten)]
    pub host: HostArg,
    /// Program and arguments, or one shell string (default: your login shell)
    #[arg(
        trailing_var_arg = true,
        allow_hyphen_values = true,
        value_name = "COMMAND"
    )]
    pub command: Vec<String>,
}

#[derive(Args, Debug)]
pub struct SendArgs {
    /// Send even while the session is blocked
    #[arg(long)]
    pub force: bool,
    /// Seconds to wait for the program to be ready and the user's draft to clear
    #[arg(long, value_name = "SECS", default_value_t = 60, value_parser = clap::value_parser!(u64).range(1..=600))]
    pub wait: u64,
    #[command(flatten)]
    pub host: HostArg,
    pub session: String,
    pub text: String,
}

#[derive(Args, Debug)]
pub struct KeysArgs {
    #[command(flatten)]
    pub host: HostArg,
    pub session: String,
    /// enter, esc, tab, backspace, space, up, down, left, right, home, end,
    /// pageup, pagedown, delete, insert, f1-f12, one character; ctrl+/alt+/shift+ prefixes
    #[arg(required = true)]
    pub keys: Vec<String>,
}

#[derive(Args, Debug)]
pub struct InterruptArgs {
    #[command(flatten)]
    pub host: HostArg,
    pub session: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Children {
    All,
    Any,
}

#[derive(Args, Debug)]
pub struct WaitArgs {
    /// Seconds to wait before returning "still running" (exit 124)
    #[arg(long, value_name = "SECS", default_value_t = 180, value_parser = clap::value_parser!(u64).range(1..=86400))]
    pub timeout: u64,
    /// Wait until the program exits
    #[arg(long, conflicts_with = "output")]
    pub exit: bool,
    /// Wait until TEXT appears in output printed after the wait started
    #[arg(long, value_name = "TEXT")]
    pub output: Option<String>,
    /// Wait on your own helpers instead of one session
    #[arg(long, value_enum, conflicts_with_all = ["session", "exit", "output"])]
    pub children: Option<Children>,
    #[command(flatten)]
    pub host: HostArg,
    pub session: Option<String>,
}

#[derive(Args, Debug)]
pub struct ReadArgs {
    /// The last N lines including history (default: the visible screen)
    #[arg(long, value_name = "N")]
    pub lines: Option<u32>,
    /// JSON instead of text
    #[arg(long)]
    pub json: bool,
    #[command(flatten)]
    pub host: HostArg,
    pub session: String,
}

/// Exit codes and their names (contracts/cli.md).
pub mod exit {
    pub const ERROR: u8 = 1;
    pub const NOT_FOUND: u8 = 3;
    pub const NAME_TAKEN: u8 = 4;
    pub const NOT_READY: u8 = 5;
    pub const DRAFT: u8 = 6;
    pub const NEEDS_TARGET: u8 = 7;
    pub const BLOCKED: u8 = 9;
    pub const AGENT_ERROR: u8 = 10;
    pub const EXITED: u8 = 11;
    /// `--on`: the host cannot be reached (spec 011).
    pub const UNREACHABLE: u8 = 12;
    /// `divider update`: the release failed verification (spec 013, 50–59).
    pub const UNTRUSTED: u8 = 50;
    pub const TIMEOUT: u8 = 124;

    pub fn name(code: u8) -> &'static str {
        match code {
            NOT_FOUND => "not_found",
            NAME_TAKEN => "name_taken",
            NOT_READY => "not_ready",
            DRAFT => "draft",
            NEEDS_TARGET => "needs_target",
            BLOCKED => "blocked",
            AGENT_ERROR => "agent_error",
            EXITED => "exited",
            UNREACHABLE => "unreachable",
            UNTRUSTED => "untrusted",
            TIMEOUT => "timeout",
            _ => "error",
        }
    }
}

/// Results go out as JSON when stdout is not a terminal.
pub fn json_out() -> bool {
    !std::io::stdout().is_terminal()
}

/// The exit code for a failed call.
pub fn error_code(e: &Error) -> u8 {
    use divider_client::code;
    match e {
        Error::Rpc(r) => match r.code {
            code::NO_SUCH_SESSION => exit::NOT_FOUND,
            code::NAME_TAKEN => exit::NAME_TAKEN,
            code::NOT_READY => exit::NOT_READY,
            code::DRAFT_PENDING => exit::DRAFT,
            code::BLOCKED => exit::BLOCKED,
            code::EXITED => exit::EXITED,
            code::HOST_UNREACHABLE => exit::UNREACHABLE,
            _ => exit::ERROR,
        },
        _ => exit::ERROR,
    }
}

/// A readable message for a failed call.
pub fn error_message(e: &Error) -> String {
    match e {
        Error::Rpc(r) if r.code == divider_client::code::METHOD_NOT_FOUND => {
            "the host's daemon is older than this client (upgrade it with `divider connect`)".into()
        }
        Error::Rpc(r) if r.code == divider_client::code::HOST_UNREACHABLE => {
            unreachable_message(r, "the serving daemon's host")
        }
        Error::Rpc(r) => r.message.clone(),
        Error::TooOld { .. } => format!("{e} (divider update)"),
        other => other.to_string(),
    }
}

/// `cannot reach HOST: <state>: <message>` and the fix line (contracts/cli.md).
pub fn unreachable_message(r: &divider_client::RpcError, serving: &str) -> String {
    let data = r.data.clone().unwrap_or_default();
    let host = data["host"].as_str().unwrap_or("the host").to_owned();
    let link: divider_client::LinkInfo =
        serde_json::from_value(data["link"].clone()).unwrap_or_default();
    let state = match link.state {
        divider_client::LinkState::SignIn => link
            .problem
            .as_ref()
            .and_then(|p| p.kind)
            .map_or("sign in needed".to_owned(), |k| {
                format!("sign in needed ({})", k.label())
            }),
        divider_client::LinkState::Error => "error".into(),
        divider_client::LinkState::Offline => "offline".into(),
        divider_client::LinkState::Reconnecting => "reconnecting".into(),
        _ => "not connected".into(),
    };
    match &link.problem {
        Some(p) => format!(
            "cannot reach {host}: {state}: {}\nfix (run on {serving}): {}",
            p.message, p.fix
        ),
        None => format!("cannot reach {host}: {state}"),
    }
}

/// Reports a failure (stderr, and JSON on stdout when piped); its exit code.
pub fn fail(code: u8, message: &str) -> ExitCode {
    term::note(&format!("divider: {message}"));
    if json_out() {
        println!(
            "{}",
            json!({"error": {"code": exit::name(code), "message": message}})
        );
    }
    ExitCode::from(code)
}

/// One shell string with spaces or shell syntax runs through `sh -c`.
pub fn command_argv(args: &[String]) -> Vec<String> {
    const SHELL: &str = "|&;<>()$`\"'*?[]#~=%";
    match args {
        [one] if one.chars().any(|c| c.is_whitespace() || SHELL.contains(c)) => {
            vec!["sh".into(), "-c".into(), one.clone()]
        }
        _ => args.to_vec(),
    }
}

fn wait_code(reason: WaitReason) -> u8 {
    match reason {
        WaitReason::Done | WaitReason::Idle | WaitReason::Output => 0,
        WaitReason::Blocked => exit::BLOCKED,
        WaitReason::Error => exit::AGENT_ERROR,
        WaitReason::Exited => exit::EXITED,
        WaitReason::Timeout => exit::TIMEOUT,
    }
}

fn describe(r: &WaitResult) -> String {
    let who = format!("{} (id {})", r.name, r.session);
    let message = r
        .message
        .as_deref()
        .map_or(String::new(), |m| format!(": {m}"));
    match r.reason {
        WaitReason::Exited => match r.exit_code {
            Some(c) => format!("{who}: exited with code {c}"),
            None => format!("{who}: exited"),
        },
        WaitReason::Timeout => format!("{who}: still {} (timeout){message}", r.state.as_str()),
        WaitReason::Output => format!("{who}: the text appeared"),
        reason => format!("{who}: {} (turn {}){message}", reason.as_str(), r.turn),
    }
}

/// `keys`: the folder and grants of `--key` (contracts/cli.md).
pub async fn run(
    client: &Client,
    a: &RunArgs,
    parent: Option<u64>,
    keys: Option<(String, Vec<Grant>)>,
) -> Result<ExitCode, Error> {
    let tty = std::io::stdout().is_terminal();
    let (cols, rows) = if tty { term::size() } else { (120, 40) };
    let mut options = CreateOptions::default();
    options.hooks = !a.no_hooks;
    options.parent = parent;
    options.outlive = a.outlive_parent;
    options.report = !a.no_report;
    options.on = a.on.clone();
    if a.no_record {
        options.record = Some(false);
    }
    let mut cwd = a.cwd.clone();
    if let Some((dir, grants)) = keys {
        cwd = Some(dir);
        options.grants = grants;
    }
    let info = client
        .create_session_with(
            CreateParams {
                name: a.name.clone(),
                command: command_argv(&a.command),
                cwd,
                cols,
                rows,
            },
            options,
        )
        .await?;
    let id = info.id.to_string();
    let task = match &a.task {
        None => None,
        Some(text) => Some(
            client
                .send_text(SendParams {
                    session: id.clone(),
                    text: text.clone(),
                    force: false,
                    timeout_ms: None,
                })
                .await,
        ),
    };
    let task_failure = match &task {
        Some(Err(e)) => Some((error_code(e), error_message(e))),
        _ => None,
    };
    if a.bg {
        let on = info.remote.as_ref();
        if json_out() {
            let mut v = json!({"session": info.id, "name": info.name});
            if let Some(p) = info.parent {
                v["parent"] = json!(p);
            }
            if let Some(r) = on {
                v["remote"] = json!({"host": r.host, "id": r.id});
            }
            if task.is_some() {
                v["task"] = match &task_failure {
                    None => json!({"delivered": true}),
                    Some((code, message)) => {
                        json!({"delivered": false, "error": exit::name(*code), "message": message})
                    }
                };
            }
            println!("{v}");
        } else {
            match on {
                Some(r) => println!("{} (id {}) on {}", info.name, info.id, r.host),
                None => println!("{} (id {})", info.name, info.id),
            }
            match (&task, &task_failure) {
                (Some(_), None) => println!("task delivered"),
                (_, Some((_, message))) => println!("task not delivered: {message}"),
                _ => {}
            }
        }
        return Ok(task_failure.map_or(ExitCode::SUCCESS, |(code, _)| ExitCode::from(code)));
    }
    if let Some((_, message)) = &task_failure {
        term::note(&format!("divider: task not delivered: {message}"));
    }
    let limit = (a.timeout > 0).then(|| Duration::from_secs(a.timeout));
    let ended = if tty {
        stream(client, &id, cols, rows, limit).await?
    } else {
        finish_plain(client, &id, limit).await?
    };
    Ok(match ended {
        Some(code) => ExitCode::from(code.min(255) as u8),
        None => {
            term::note(&format!(
                "[divider] still running as {} (id {})",
                info.name, info.id
            ));
            ExitCode::from(exit::TIMEOUT)
        }
    })
}

/// Copies a session's output to this terminal until the program exits
/// (`Some(code)`) or the limit passes (`None`).
async fn stream(
    client: &Client,
    session: &str,
    cols: u16,
    rows: u16,
    limit: Option<Duration>,
) -> Result<Option<u32>, Error> {
    let mut attachment = client.attach(session, cols, rows).await?;
    let sleep = tokio::time::sleep(limit.unwrap_or(Duration::MAX / 4));
    tokio::pin!(sleep);
    let mut noted = false;
    let ended = loop {
        tokio::select! {
            event = attachment.next() => match event {
                Some(AttachEvent::Snapshot { bytes, .. } | AttachEvent::Output { bytes, .. }) => {
                    term::write_out(&bytes);
                }
                Some(AttachEvent::Resized { .. }) => {}
                Some(AttachEvent::Exited { exit_code }) => break Some(exit_code.unwrap_or(1)),
                Some(AttachEvent::Detached) | None => break Some(1),
                Some(AttachEvent::Unreachable) => {
                    // Spec 011: the helper runs on; resume exactly where the
                    // stream stopped, every 5 s, until it exits or the limit.
                    if !noted {
                        noted = true;
                        let host = attachment
                            .session()
                            .remote
                            .as_ref()
                            .map_or("the host".to_owned(), |r| r.host.clone());
                        term::note(&format!("[divider] {host} unreachable; still running there"));
                    }
                    let id = attachment.session().id.to_string();
                    let at = attachment.position();
                    let back = loop {
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                            _ = &mut sleep => break None,
                        }
                        match client.attach_at(&id, cols, rows, at).await {
                            Ok(a) => break Some(a),
                            Err(Error::Rpc(e)) if e.code == divider_client::code::NO_SUCH_SESSION => {
                                return Ok(Some(1));
                            }
                            Err(_) => {}
                        }
                    };
                    match back {
                        Some(a) => attachment = a,
                        None => break None,
                    }
                }
            },
            _ = &mut sleep => break None,
        }
    };
    let _ = attachment.detach().await;
    term::write_out(crate::attach::RESTORE);
    Ok(ended)
}

/// Waits for the program to exit, then prints what it printed as plain text.
async fn finish_plain(
    client: &Client,
    session: &str,
    limit: Option<Duration>,
) -> Result<Option<u32>, Error> {
    let timeout_ms = limit.map_or(86_400_000, |d| (d.as_millis() as u64).clamp(1, 86_400_000));
    let result = loop {
        let r = client
            .wait_session(WaitParams {
                session: session.into(),
                until: WaitUntil::Exit,
                output: None,
                timeout_ms: Some(timeout_ms),
            })
            .await?;
        if r.reason != WaitReason::Timeout || limit.is_some() {
            break r;
        }
    };
    let read = client.read_session(session, Some(10_000)).await?;
    if !read.text.is_empty() {
        println!("{}", read.text);
    }
    if read.incomplete {
        term::note("[divider] output incomplete: only the screen could be read");
    }
    Ok((result.reason == WaitReason::Exited).then(|| result.exit_code.unwrap_or(1)))
}

pub async fn send(client: &Client, a: &SendArgs) -> Result<ExitCode, Error> {
    let r = client
        .send_text(SendParams {
            session: a.session.clone(),
            text: a.text.clone(),
            force: a.force,
            timeout_ms: Some(a.wait * 1000),
        })
        .await?;
    if json_out() {
        println!("{}", json!(r));
    } else {
        println!("sent to session {}", r.session);
    }
    Ok(ExitCode::SUCCESS)
}

pub async fn keys(client: &Client, session: &str, keys: Vec<String>) -> Result<ExitCode, Error> {
    let r = client.press_keys(session, keys).await?;
    if json_out() {
        println!("{}", json!(r));
    } else {
        println!("pressed {} in session {}", r.keys.join(" "), r.session);
    }
    Ok(ExitCode::SUCCESS)
}

/// `session.wait`, retried every 5 s while the session's host is
/// unreachable, until the wait's own timeout (spec 011 contracts/cli.md).
async fn wait_retrying(client: &Client, mut p: WaitParams) -> Result<WaitResult, Error> {
    let limit = Duration::from_millis(p.timeout_ms.unwrap_or(180_000));
    let end = tokio::time::Instant::now() + limit;
    let mut noted = false;
    loop {
        match client.wait_session(p.clone()).await {
            Err(Error::Rpc(e)) if e.code == divider_client::code::HOST_UNREACHABLE => {
                if !noted {
                    noted = true;
                    let host = e
                        .data
                        .as_ref()
                        .and_then(|d| d["host"].as_str())
                        .unwrap_or("the host")
                        .to_owned();
                    term::note(&format!("[divider] {host} unreachable; still waiting"));
                }
                let left = end.saturating_duration_since(tokio::time::Instant::now());
                if left.is_zero() {
                    return Ok(WaitResult {
                        session: p.session.parse().unwrap_or(0),
                        name: p.session.clone(),
                        reason: WaitReason::Timeout,
                        state: AgentState::Unknown,
                        turn: 0,
                        message: Some("host unreachable".into()),
                        exit_code: None,
                    });
                }
                tokio::time::sleep(left.min(Duration::from_secs(5))).await;
                let left = end.saturating_duration_since(tokio::time::Instant::now());
                p.timeout_ms = Some((left.as_millis() as u64).max(1));
            }
            r => return r,
        }
    }
}

pub async fn wait(client: &Client, a: &WaitArgs, own: Option<u64>) -> Result<ExitCode, Error> {
    let params = |session: String| WaitParams {
        session,
        until: if a.output.is_some() {
            WaitUntil::Output
        } else if a.exit {
            WaitUntil::Exit
        } else {
            WaitUntil::Stop
        },
        output: a.output.clone(),
        timeout_ms: Some(a.timeout * 1000),
    };
    let Some(children) = a.children else {
        let Some(session) = &a.session else {
            return Ok(fail(
                exit::NEEDS_TARGET,
                "give a SESSION (or --children inside a session)",
            ));
        };
        let r = wait_retrying(client, params(session.clone())).await?;
        print_wait(&r);
        return Ok(ExitCode::from(wait_code(r.reason)));
    };
    let Some(own) = own else {
        return Ok(fail(
            exit::NEEDS_TARGET,
            "--children works inside a Divider session (without --host)",
        ));
    };
    let helpers: Vec<u64> = client
        .list_sessions()
        .await?
        .into_iter()
        .filter(|s| s.parent == Some(own) && s.state == SessionState::Running)
        .map(|s| s.id)
        .collect();
    if helpers.is_empty() {
        return Ok(fail(exit::NOT_FOUND, "no running helpers"));
    }
    let mut tasks = tokio::task::JoinSet::new();
    for id in helpers {
        let (client, p) = (client.clone(), params(id.to_string()));
        tasks.spawn(async move { wait_retrying(&client, p).await });
    }
    if children == Children::Any {
        let r = tasks
            .join_next()
            .await
            .expect("one task")
            .map_err(|e| Error::Protocol(format!("wait task: {e}")))?;
        tasks.abort_all();
        let r = r?;
        print_wait(&r);
        return Ok(ExitCode::from(wait_code(r.reason)));
    }
    let mut results = Vec::new();
    while let Some(r) = tasks.join_next().await {
        let Ok(r) = r else { continue };
        results.push(r?);
    }
    results.sort_by_key(|r| r.session);
    if json_out() {
        println!("{}", json!({"results": results}));
    } else {
        for r in &results {
            println!("{}", describe(r));
        }
    }
    let code = results
        .iter()
        .map(|r| match r.reason {
            WaitReason::Exited => 0,
            reason => wait_code(reason),
        })
        .find(|&c| c != 0)
        .unwrap_or(0);
    Ok(ExitCode::from(code))
}

fn print_wait(r: &WaitResult) {
    if json_out() {
        println!("{}", json!(r));
    } else {
        println!("{}", describe(r));
    }
}

pub async fn read(client: &Client, a: &ReadArgs) -> Result<ExitCode, Error> {
    let r = client.read_session(&a.session, a.lines).await?;
    if a.json {
        println!("{}", json!(r));
    } else if !r.text.is_empty() {
        println!("{}", r.text);
    }
    if r.incomplete && !a.json {
        term::note(
            "[divider] history incomplete: a full-screen program is showing, only its screen was read",
        );
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn one_shell_string_runs_through_sh() {
        assert_eq!(
            command_argv(&v(&["cargo test"])),
            v(&["sh", "-c", "cargo test"])
        );
        assert_eq!(command_argv(&v(&["ls|wc"])), v(&["sh", "-c", "ls|wc"]));
        assert_eq!(command_argv(&v(&["claude"])), v(&["claude"]));
        assert_eq!(
            command_argv(&v(&["codex", "review the diff"])),
            v(&["codex", "review the diff"])
        );
        assert!(command_argv(&[]).is_empty());
    }

    #[test]
    fn exit_codes_follow_the_contract() {
        use divider_client::code;
        for (c, want) in [
            (code::NO_SUCH_SESSION, 3),
            (code::NAME_TAKEN, 4),
            (code::NOT_READY, 5),
            (code::DRAFT_PENDING, 6),
            (code::BLOCKED, 9),
            (code::EXITED, 11),
            (code::INTERNAL, 1),
        ] {
            let e = Error::Rpc(divider_client::RpcError::new(c, "x"));
            assert_eq!(error_code(&e), want, "code {c}");
        }
        let reasons = [
            (WaitReason::Done, 0),
            (WaitReason::Idle, 0),
            (WaitReason::Output, 0),
            (WaitReason::Blocked, 9),
            (WaitReason::Error, 10),
            (WaitReason::Exited, 11),
            (WaitReason::Timeout, 124),
        ];
        for (r, want) in reasons {
            assert_eq!(wait_code(r), want);
        }
        assert_eq!(exit::name(exit::BLOCKED), "blocked");
    }
}
