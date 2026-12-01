//! `divider`: the command-line client, and on hosts (Unix and Windows) the
//! daemon, the stdio proxy the bootstrap starts and the WSL keeper.

mod agent;
mod attach;
mod detach;
#[cfg(unix)]
mod keep;
#[cfg(unix)]
mod links;
mod skill;
mod status;
mod target;
mod term;
mod tui;
mod vault;

use std::ffi::OsString;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use divider_client::{
    Client, ConnectOptions, CreateOptions, CreateParams, Error, GrantMode, HostAddress, KeyBadge,
    SessionInfo, SessionState,
};

use crate::agent::HostArg;
use crate::attach::Ended;
use crate::target::Target;
use crate::term::{Band, Input};

#[derive(Parser)]
#[command(
    name = "divider",
    version,
    about = "Divider: terminal sessions that survive disconnects, on this computer, in WSL or over plain SSH",
    after_help = "HOST is `local` (this computer), `wsl:<distro>` (Windows), or an SSH host \
                  (`ssh:<name>` forces SSH). Inside a Divider session it may be omitted: \
                  commands then go to the host the session runs on. Agents: `divider --skill`.",
    arg_required_else_help = true
)]
struct Cli {
    /// ssh config file (passed to ssh as -F)
    #[arg(short = 'F', long, global = true, value_name = "FILE")]
    ssh_config: Option<PathBuf>,
    /// Directory with <platform>/divider host binaries to install
    #[arg(long, global = true, value_name = "DIR")]
    host_binaries: Option<PathBuf>,
    /// Print the manual for agents (run, wait, read, send, helpers) and exit
    #[arg(long)]
    skill: bool,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// List the hosts this computer can reach
    Hosts {
        /// JSON output on a terminal too
        #[arg(long)]
        json: bool,
    },
    /// Connect to a host (installing Divider there if needed) and show the daemon
    Connect {
        #[arg(id = "host_pos", value_name = "HOST")]
        host: Option<String>,
        #[command(flatten)]
        host_flag: HostArg,
    },
    /// List sessions (without a host outside a session: list the hosts)
    #[command(alias = "ls")]
    List {
        #[arg(id = "host_pos", value_name = "HOST")]
        host: Option<String>,
        #[command(flatten)]
        host_flag: HostArg,
    },
    /// Start a session and attach to it
    New {
        #[arg(id = "host_pos", value_name = "HOST")]
        host: Option<String>,
        #[command(flatten)]
        host_flag: HostArg,
        #[arg(long)]
        name: Option<String>,
        /// Working directory on the host
        #[arg(long)]
        cwd: Option<String>,
        /// Do not attach
        #[arg(short, long)]
        detached: bool,
        /// Do not give Claude Code Divider's session-only status hooks
        #[arg(long)]
        no_hooks: bool,
        /// Inside a session: keep running when that session ends
        #[arg(long)]
        outlive_parent: bool,
        /// Give the session this vault key (repeatable; the password is asked on the terminal)
        #[arg(long = "key", value_name = "NAME")]
        keys: Vec<String>,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Run a program in a new session (foreground: its output and exit code)
    Run(agent::RunArgs),
    /// Type text into a session as one message (paste, then Enter)
    Send(agent::SendArgs),
    /// Press keys in a session (enter, esc, up, ctrl+c, …)
    Keys(agent::KeysArgs),
    /// Stop what a session's program is doing (Esc for agents, Ctrl+C otherwise)
    Interrupt(agent::InterruptArgs),
    /// Wait until a session stops working, exits or prints something
    Wait(agent::WaitArgs),
    /// Print a session's screen, or its last lines, as plain text
    Read(agent::ReadArgs),
    /// Install the agent manual as a skill or an AGENTS.md section
    Skill {
        #[command(subcommand)]
        action: skill::Action,
    },
    /// The key vault: projects, keys, grants and audit (see --help)
    #[command(long_about = vault::long_about())]
    Vault {
        #[command(subcommand)]
        action: vault::Action,
    },
    /// Attach to a session (Ctrl+\ detaches; twice sends Ctrl+\)
    Attach {
        #[arg(value_name = "[HOST] SESSION", num_args = 1..=2, required = true)]
        args: Vec<String>,
        #[command(flatten)]
        host_flag: HostArg,
    },
    /// Detach every client from a session
    Detach {
        #[arg(value_name = "[HOST] SESSION", num_args = 1..=2, required = true)]
        args: Vec<String>,
        #[command(flatten)]
        host_flag: HostArg,
    },
    /// Rename a session
    Rename {
        #[arg(value_name = "[HOST] SESSION NAME", num_args = 2..=3, required = true)]
        args: Vec<String>,
        #[command(flatten)]
        host_flag: HostArg,
    },
    /// End a session's program and remove the session
    Kill {
        #[arg(value_name = "[HOST] SESSION", num_args = 1..=2, required = true)]
        args: Vec<String>,
        #[command(flatten)]
        host_flag: HostArg,
    },
    /// Show what the agents are doing (JSON when piped)
    Status {
        /// HOST, then optionally one session's summary and records
        #[arg(value_name = "HOST [SESSION]", num_args = 0..=2)]
        args: Vec<String>,
        #[command(flatten)]
        host_flag: HostArg,
        /// Keep printing every change
        #[arg(short, long)]
        follow: bool,
        /// JSON output on a terminal too
        #[arg(long)]
        json: bool,
    },
    /// Full-screen workspace: live panes in tabs and splits, sessions and their status
    Tui {
        #[command(flatten)]
        host_flag: HostArg,
        /// Prefix key for this run: ctrl+<letter>, ctrl+space, alt+<letter>, f1-f12
        /// (default ctrl+b, or `prefix` in tui.toml)
        #[arg(long, value_name = "KEY")]
        prefix: Option<String>,
    },
    /// Report a Claude Code hook event to the daemon (run by the hooks)
    #[command(hide = true)]
    Hook { agent: String },
    /// Run the daemon (started by the proxy)
    #[command(hide = true)]
    Daemon {
        #[arg(long)]
        foreground: bool,
        /// Continue the sessions handed over in this descriptor (spec 009)
        #[arg(long, value_name = "FD", conflicts_with = "check_handover")]
        resume: Option<i32>,
        /// Check a handover state without taking it over (spec 009)
        #[arg(long, value_name = "FD")]
        check_handover: Option<i32>,
    },
    /// Bridge stdio to the daemon (run by the bootstrap)
    #[command(hide = true)]
    Proxy {
        #[arg(long)]
        stdio: bool,
    },
    /// Keep this WSL distro awake while it has running sessions (run by the client)
    #[cfg(unix)]
    #[command(hide = true)]
    Keep {
        /// Seconds without a running session before exiting
        #[arg(long, default_value_t = 30)]
        grace: u64,
    },
}

fn main() -> ExitCode {
    if let Some(code) = divider_client::askpass_main() {
        return ExitCode::from(code as u8);
    }
    let cli = Cli::parse();
    if cli.skill {
        print!("{}", divider_client::skill::MANUAL);
        return ExitCode::SUCCESS;
    }
    let Some(command) = &cli.command else {
        use clap::CommandFactory;
        let _ = Cli::command().print_help();
        return ExitCode::from(2);
    };
    // Host-side commands run before any thread exists (the daemon forks).
    match command {
        Command::Daemon {
            foreground,
            resume,
            check_handover,
        } => {
            let result = match (resume, check_handover) {
                #[cfg(unix)]
                (Some(fd), _) => divider_core::daemon::resume(*fd),
                #[cfg(unix)]
                (_, Some(fd)) => divider_core::daemon::check_handover(*fd),
                #[cfg(not(unix))]
                (Some(_), _) | (_, Some(_)) => Err(std::io::Error::other(
                    "session handover is not available on this platform",
                )),
                (None, None) => divider_core::daemon::run(*foreground),
            };
            return match result {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    divider_core::log!("daemon failed: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        Command::Proxy { .. } => divider_core::proxy::run_stdio(),
        Command::Hook { agent } => {
            return ExitCode::from(divider_core::status::hooks::run_hook(agent));
        }
        _ => {}
    }
    if let Command::Skill { action } = command {
        return skill::run(action);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    #[cfg(unix)]
    if let Command::Keep { grace } = command {
        return runtime.block_on(keep::run(Duration::from_secs(*grace)));
    }
    let result = runtime.block_on(run(&cli));
    // The stdin reader thread may still block on a read.
    runtime.shutdown_background();
    match result {
        Ok(code) => code,
        Err(e) => agent::fail(agent::error_code(&e), &agent::error_message(&e)),
    }
}

/// How commands connect: options from the command line, prompts on the
/// terminal.
struct Connector {
    ssh_config: Option<PathBuf>,
    host_binaries: Option<PathBuf>,
    input: Input,
}

impl Connector {
    /// Connects to the host in `--host` or `args` (or the session's host,
    /// see [`target`]): `fixed` is the number of positionals besides the
    /// host, `own` the most the command takes with `--host`.
    async fn split(
        &self,
        flag: &HostArg,
        args: &[String],
        fixed: usize,
        own: usize,
    ) -> Result<Result<(Client, Vec<String>), ExitCode>, Error> {
        match target::pick(flag.host.clone(), args.to_vec(), fixed, own) {
            Ok((host, rest)) => Ok(Ok((self.connect(host).await?, rest))),
            Err(e) => Ok(Err(usage(&e))),
        }
    }

    async fn connect(&self, host: Option<String>) -> Result<Client, Error> {
        match target::resolve(host, target::session_socket()) {
            Some(Target::Host(host)) => self.connect_host(&host).await,
            Some(Target::Session(socket)) => target::session_client(socket).await,
            None => Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                target::NO_HOST,
            ))),
        }
    }

    async fn connect_host(&self, host: &str) -> Result<Client, Error> {
        let mut opts = ConnectOptions::new(host);
        if let Some(cfg) = &self.ssh_config {
            opts.ssh_args = vec![OsString::from("-F"), cfg.clone().into_os_string()];
        }
        opts.host_binaries = self.host_binaries.clone();
        let connecting = Client::connect(opts, term::prompter(self.input.clone()));
        let Ok(HostAddress::Wsl(distro)) = HostAddress::parse(host) else {
            return connecting.await;
        };
        // A stopped distro boots first (FR-009): say so when it takes a while.
        tokio::pin!(connecting);
        tokio::select! {
            done = &mut connecting => done,
            _ = tokio::time::sleep(Duration::from_secs(1)) => {
                term::note(&format!("divider: starting WSL distro {distro}…"));
                connecting.await
            }
        }
    }
}

/// A usage error: message on stderr, exit 2.
fn usage(message: &str) -> ExitCode {
    eprintln!("divider: {message}");
    ExitCode::from(2)
}

async fn run(cli: &Cli) -> Result<ExitCode, Error> {
    #[cfg(unix)]
    links::ensure();
    let command = cli.command.as_ref().expect("checked in main");
    // The TUI reads the terminal itself (one stdin reader, R12).
    if let Command::Tui { host_flag, prefix } = command {
        let target = target::resolve(host_flag.host.clone(), target::session_socket())
            .unwrap_or_else(|| Target::Host("local".into()));
        let host_label = match &target {
            Target::Host(h) => h.clone(),
            Target::Session(_) => "this host".into(),
        };
        return tui::run(tui::Options {
            target,
            host_label,
            prefix: prefix.clone(),
            ssh_config: cli.ssh_config.clone(),
            host_binaries: cli.host_binaries.clone(),
        })
        .await;
    }
    let input = Input::start();
    let hosts = Connector {
        ssh_config: cli.ssh_config.clone(),
        host_binaries: cli.host_binaries.clone(),
        input: input.clone(),
    };
    // `--host` or the positional of the older commands, not both.
    let one = |pos: &Option<String>, flag: &HostArg| target::one(flag.host.clone(), pos.clone());
    match command {
        Command::Hosts { json } => print_hosts(*json),
        Command::Connect { host, host_flag } => {
            let host = match one(host, host_flag) {
                Ok(h) => h,
                Err(e) => return Ok(usage(&e)),
            };
            let client = hosts.connect(host.clone()).await?;
            let info = client.info();
            if let Some(r) = client.connect_report() {
                let how = if r.transferred {
                    "installed"
                } else {
                    "already installed"
                };
                let name = host.as_deref().unwrap_or("this session's host");
                println!("{name}: {} {how} ({})", r.install_id, r.platform);
                if r.kills_at_logout && !r.linger_enabled {
                    println!(
                        "note: this host stops your programs at logout; sessions end when you log out"
                    );
                }
            }
            println!("daemon {} pid {}", info.instance, info.pid);
            report_daemon(&info);
            let n = client.list_sessions().await?.len();
            println!("{n} session(s)");
        }
        Command::List { host, host_flag } => {
            let host = match one(host, host_flag) {
                Ok(h) => h,
                Err(e) => return Ok(usage(&e)),
            };
            if host.is_none() && target::session_socket().is_none() {
                print_hosts(false);
                return Ok(ExitCode::SUCCESS);
            }
            let client = hosts.connect(host).await?;
            report_daemon(&client.info());
            print_sessions(&client.list_sessions().await?);
        }
        Command::New {
            host,
            host_flag,
            name,
            cwd,
            detached,
            no_hooks,
            outlive_parent,
            keys,
            command,
        } => {
            let host = match one(host, host_flag) {
                Ok(h) => h,
                Err(e) => return Ok(usage(&e)),
            };
            let client = hosts.connect(host.clone()).await?;
            let (cols, rows) = term::size();
            let mut options = CreateOptions::default();
            options.hooks = !no_hooks;
            options.parent = target::own_session(host.as_deref());
            options.outlive = *outlive_parent;
            let mut cwd = cwd.clone();
            if !keys.is_empty() {
                match vault::session_keys(&client, host.as_deref(), cwd.as_deref(), keys, &input)
                    .await
                {
                    Ok((dir, grants)) => {
                        cwd = Some(dir);
                        options.grants = grants;
                    }
                    Err(f) => return vault::exit(f),
                }
            }
            let info = client
                .create_session_with(
                    CreateParams {
                        name: name.clone(),
                        command: command.clone(),
                        cwd,
                        cols,
                        rows,
                    },
                    options,
                )
                .await?;
            if *detached {
                println!("{} (id {})", info.name, info.id);
            } else {
                return attach(&client, &info.id.to_string(), &input).await;
            }
        }
        Command::Run(a) => {
            let client = hosts.connect(a.host.host.clone()).await?;
            let parent = target::own_session(a.host.host.as_deref());
            let mut keys = None;
            if !a.keys.is_empty() {
                match vault::session_keys(
                    &client,
                    a.host.host.as_deref(),
                    a.cwd.as_deref(),
                    &a.keys,
                    &input,
                )
                .await
                {
                    Ok(k) => keys = Some(k),
                    Err(f) => return vault::exit(f),
                }
            }
            return agent::run(&client, a, parent, keys).await;
        }
        Command::Vault { action } => return vault::run(action, &hosts, &input).await,
        Command::Send(a) => {
            let client = hosts.connect(a.host.host.clone()).await?;
            return agent::send(&client, a).await;
        }
        Command::Keys(a) => {
            let client = hosts.connect(a.host.host.clone()).await?;
            return agent::keys(&client, &a.session, a.keys.clone()).await;
        }
        Command::Interrupt(a) => {
            let client = hosts.connect(a.host.host.clone()).await?;
            return agent::keys(&client, &a.session, vec!["interrupt".into()]).await;
        }
        Command::Wait(a) => {
            let client = hosts.connect(a.host.host.clone()).await?;
            let own = target::own_session(a.host.host.as_deref());
            return agent::wait(&client, a, own).await;
        }
        Command::Read(a) => {
            let client = hosts.connect(a.host.host.clone()).await?;
            return agent::read(&client, a).await;
        }
        Command::Skill { .. } => unreachable!("handled in main"),
        Command::Attach { args, host_flag } => {
            let (client, rest) = match hosts.split(host_flag, args, 1, 1).await? {
                Ok(v) => v,
                Err(code) => return Ok(code),
            };
            return attach(&client, &rest[0], &input).await;
        }
        Command::Detach { args, host_flag } => {
            let (client, rest) = match hosts.split(host_flag, args, 1, 1).await? {
                Ok(v) => v,
                Err(code) => return Ok(code),
            };
            client.detach_all(&rest[0]).await?;
        }
        Command::Rename { args, host_flag } => {
            let (client, rest) = match hosts.split(host_flag, args, 2, 2).await? {
                Ok(v) => v,
                Err(code) => return Ok(code),
            };
            let info = client.rename_session(&rest[0], &rest[1]).await?;
            println!("{} (id {})", info.name, info.id);
        }
        Command::Kill { args, host_flag } => {
            let (client, rest) = match hosts.split(host_flag, args, 1, 1).await? {
                Ok(v) => v,
                Err(code) => return Ok(code),
            };
            client.kill_session(&rest[0]).await?;
        }
        Command::Status {
            args,
            host_flag,
            follow,
            json,
        } => {
            let (client, rest) = match hosts.split(host_flag, args, 0, 1).await? {
                Ok(v) => v,
                Err(code) => return Ok(code),
            };
            status::run(&client, rest.first().map(String::as_str), *follow, *json).await?;
        }
        Command::Tui { .. } => unreachable!("handled above"),
        Command::Daemon { .. } | Command::Proxy { .. } | Command::Hook { .. } => {
            unreachable!("handled in main")
        }
        #[cfg(unix)]
        Command::Keep { .. } => {
            unreachable!("handled in main")
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// `divider hosts` (contracts/hosts.md): JSON when piped or asked.
fn print_hosts(json: bool) {
    let hosts = divider_client::hosts();
    let kind = |a: &HostAddress| match a {
        HostAddress::Local => "local",
        HostAddress::Wsl(_) => "wsl",
        HostAddress::Ssh(_) => "ssh",
    };
    if json || !std::io::stdout().is_terminal() {
        let list: Vec<_> = hosts
            .iter()
            .map(|h| serde_json::json!({"host": h.address.to_string(), "kind": kind(&h.address)}))
            .collect();
        println!("{}", serde_json::Value::Array(list));
        return;
    }
    println!("{:<20} KIND", "HOST");
    for h in &hosts {
        let kind = match &h.address {
            HostAddress::Local if divider_client::elevated() => "this computer (administrator)",
            HostAddress::Local => "this computer",
            HostAddress::Wsl(_) => "WSL distro",
            HostAddress::Ssh(_) => "ssh",
        };
        println!("{:<20} {kind}", h.address.to_string());
    }
}

async fn attach(client: &Client, session: &str, input: &Input) -> Result<ExitCode, Error> {
    match attach::run(client, session, input).await? {
        Ended::Detached => term::note("[detached]"),
        Ended::DetachedByOther => term::note("[detached by another client]"),
        Ended::Exited(code) => {
            let code = code.map_or("unknown".into(), |c| c.to_string());
            term::note(&format!("[program exited with code {code}]"));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn report_daemon(info: &divider_client::HelloResult) {
    // Notes stay off stdout when it carries JSON.
    let say = |text: String| {
        if agent::json_out() {
            term::note(&text);
        } else {
            println!("{text}");
        }
    };
    if info.elevated {
        say(
            "note: this daemon runs with administrator rights; only elevated clients reach it"
                .into(),
        );
    }
    if info.lost_sessions > 0 {
        say(format!(
            "note: the previous daemon ended unexpectedly (host reboot?); {} session(s) were lost",
            info.lost_sessions
        ));
    }
    for other in &info.other_daemons {
        say(format!(
            "note: another Divider daemon ({other}) is still running on this host; it was left alone"
        ));
    }
}

/// Sessions with each helper right under its parent: (depth, session).
fn tree(sessions: &[SessionInfo]) -> Vec<(usize, &SessionInfo)> {
    let known = |id: u64| sessions.iter().any(|s| s.id == id);
    let mut out = Vec::new();
    let mut stack: Vec<(usize, &SessionInfo)> = sessions
        .iter()
        .rev()
        .filter(|s| !s.parent.is_some_and(known))
        .map(|s| (0, s))
        .collect();
    while let Some((depth, s)) = stack.pop() {
        out.push((depth, s));
        stack.extend(
            sessions
                .iter()
                .rev()
                .filter(|c| c.parent == Some(s.id))
                .map(|c| (depth + 1, c)),
        );
    }
    out
}

fn print_sessions(sessions: &[SessionInfo]) {
    if agent::json_out() {
        println!("{}", serde_json::to_string(sessions).expect("json"));
        return;
    }
    if sessions.is_empty() {
        println!("no sessions");
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let keys: Vec<String> = sessions.iter().map(|s| keys_cell(&s.keys)).collect();
    let kw = keys.iter().map(|k| k.chars().count()).max().unwrap_or(0);
    let kw = if kw == 0 { 0 } else { kw.max(4) };
    let keys_head = if kw == 0 {
        String::new()
    } else {
        format!("{:<kw$}  ", "KEYS")
    };
    println!(
        "{:<4} {:<16} {:<12} {:<24} {:<12} {:<9} {:>4} {:>9}  {keys_head}COMMAND",
        "ID", "NAME", "STATE", "STATUS", "AGENT", "SIZE", "ATT", "ACTIVE"
    );
    for (depth, s) in tree(sessions) {
        let (word, band) = match (s.state, s.exit_code) {
            (SessionState::Running, _) => ("running".to_string(), Band::Blue),
            (SessionState::Exited, Some(0)) => ("exited 0".to_string(), Band::Green),
            (SessionState::Exited, Some(c)) => (format!("exited {c}"), Band::Red),
            (SessionState::Exited, None) => ("exited".to_string(), Band::Red),
        };
        // Pad before colouring so escape codes do not break the columns.
        let state = term::status_word(&format!("{word:<12}"), band);
        let command = if s.command.is_empty() {
            "(login shell)".to_string()
        } else {
            s.command.join(" ")
        };
        let name = match depth {
            0 => s.name.clone(),
            d => format!("{}└ {}", "  ".repeat(d - 1), s.name),
        };
        let keys = match kw {
            0 => String::new(),
            _ => {
                let k = keys_cell(&s.keys);
                let pad = kw - k.chars().count();
                format!("{k}{}  ", " ".repeat(pad))
            }
        };
        println!(
            "{:<4} {:<16} {state} {} {:<12} {:<9} {:>4} {:>9}  {keys}{command}",
            s.id,
            name,
            status::cell(&s.status, 24),
            status::agent(&s.status),
            format!("{}x{}", s.cols, s.rows),
            s.attached,
            ago(now.saturating_sub(s.last_activity_ms)),
        );
    }
}

/// A session's keys for `divider list`: names, env-mode ones marked
/// (FR-028).
fn keys_cell(keys: &[KeyBadge]) -> String {
    keys.iter()
        .map(|k| match k.mode {
            GrantMode::Hidden => k.name.clone(),
            GrantMode::Env => format!("{} (env — {})", k.name, vault::ENV_LABEL),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn ago(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..60 => format!("{s}s ago"),
        60..3600 => format!("{}m ago", s / 60),
        3600..86400 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shell command line split like `sh` would: quotes, backslashes
    /// outside single quotes, a `#` comment at a word start.
    fn words(line: &str) -> Vec<String> {
        let (mut out, mut word, mut quote, mut started) = (Vec::new(), String::new(), None, false);
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            match (quote, c) {
                (None, '#') if !started => break,
                (None, c) if c.is_whitespace() => {
                    if started {
                        out.push(std::mem::take(&mut word));
                        started = false;
                    }
                }
                (None, '\'' | '"') => (quote, started) = (Some(c), true),
                (Some(q), c) if c == q => quote = None,
                (Some('\''), c) => word.push(c),
                (_, '\\') => {
                    word.extend(chars.next());
                    started = true;
                }
                (_, c) => {
                    word.push(c);
                    started = true;
                }
            }
        }
        if started {
            out.push(word);
        }
        out
    }

    #[test]
    fn every_command_in_the_manual_parses() {
        let manual = divider_client::skill::MANUAL;
        assert!(manual.len() < 8192, "{} bytes", manual.len());
        let (mut in_block, mut checked) = (false, 0);
        for line in manual.lines() {
            if line.starts_with("```") {
                in_block = !in_block;
                continue;
            }
            let line = line.trim();
            if in_block && line.starts_with("divider ") {
                let argv = words(line);
                if let Err(e) = Cli::try_parse_from(&argv) {
                    panic!("{line}: {e}");
                }
                checked += 1;
            }
        }
        assert!(checked >= 20, "only {checked} commands found");
    }

    #[test]
    fn every_host_command_takes_host_flag_or_positional() {
        let lines = [
            "divider list --host vps",
            "divider list vps",
            "divider connect --host wsl:Ubuntu",
            "divider new --host vps -d --name x -- sleep 9",
            "divider attach --host vps api",
            "divider attach vps api",
            "divider detach --host vps api",
            "divider rename --host vps api web",
            "divider kill --host vps api",
            "divider status --host vps",
            "divider status --host vps 3 --json",
            "divider tui",
            "divider tui --host vps --prefix ctrl+a",
            "divider -F cfg tui --host local",
        ];
        for line in lines {
            if let Err(e) = Cli::try_parse_from(words(line)) {
                panic!("{line}: {e}");
            }
        }
        let Some(Command::Attach { args, host_flag }) =
            Cli::try_parse_from(words("divider attach --host vps api"))
                .unwrap()
                .command
        else {
            panic!()
        };
        assert_eq!(
            (args, host_flag.host),
            (vec!["api".to_string()], Some("vps".into()))
        );
    }

    #[test]
    fn words_split_like_sh() {
        assert_eq!(
            words(r#"divider send a "x y" 'z w' b\ c  # note"#),
            ["divider", "send", "a", "x y", "z w", "b c"]
        );
    }

    #[test]
    fn listing_puts_helpers_under_their_parent() {
        let s = |id: u64, parent: Option<u64>| {
            let mut v = serde_json::json!({"id": id, "name": id.to_string(), "command": [],
                "cwd": "/", "cols": 80, "rows": 24, "state": "running", "exit_code": null,
                "created_ms": 0, "last_activity_ms": 0, "attached": 0, "seq": 0});
            if let Some(p) = parent {
                v["parent"] = p.into();
            }
            serde_json::from_value::<SessionInfo>(v).unwrap()
        };
        // 1 ─ 3 ─ 4; 2; 5's parent is gone.
        let all = [
            s(1, None),
            s(2, None),
            s(3, Some(1)),
            s(4, Some(3)),
            s(5, Some(9)),
        ];
        let order: Vec<(usize, u64)> = tree(&all).into_iter().map(|(d, s)| (d, s.id)).collect();
        assert_eq!(order, [(0, 1), (1, 3), (2, 4), (0, 2), (0, 5)]);
    }
}
