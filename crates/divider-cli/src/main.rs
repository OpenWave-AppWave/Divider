//! `divider`: the command-line client, and on hosts the daemon and the
//! stdio proxy the bootstrap starts.

mod attach;
mod detach;
mod status;
mod term;

use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use divider_client::{
    Client, ConnectOptions, CreateOptions, CreateParams, Error, SessionInfo, SessionState,
};

use crate::attach::Ended;
use crate::term::{Band, Input};

#[derive(Parser)]
#[command(
    name = "divider",
    version,
    about = "Divider: terminal sessions that survive disconnects, over plain SSH"
)]
struct Cli {
    /// ssh config file (passed to ssh as -F)
    #[arg(short = 'F', long, global = true, value_name = "FILE")]
    ssh_config: Option<PathBuf>,
    /// Directory with <platform>/divider host binaries to install
    #[arg(long, global = true, value_name = "DIR")]
    host_binaries: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Connect to a host (installing Divider there if needed) and show the daemon
    Connect { host: String },
    /// List sessions
    #[command(alias = "ls")]
    List { host: String },
    /// Start a session and attach to it
    New {
        host: String,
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
        /// Program and arguments (default: your login shell)
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Attach to a session (Ctrl+\ detaches; twice sends Ctrl+\)
    Attach { host: String, session: String },
    /// Detach every client from a session
    Detach { host: String, session: String },
    /// Rename a session
    Rename {
        host: String,
        session: String,
        name: String,
    },
    /// End a session's program and remove the session
    Kill { host: String, session: String },
    /// Show what the agents are doing (JSON when piped)
    Status {
        host: String,
        /// One session's summary and records (default: every session)
        session: Option<String>,
        /// Keep printing every change
        #[arg(short, long)]
        follow: bool,
        /// JSON output on a terminal too
        #[arg(long)]
        json: bool,
    },
    /// Report a Claude Code hook event to the daemon (run by the hooks)
    #[cfg(unix)]
    #[command(hide = true)]
    Hook { agent: String },
    /// Run the daemon (started by the proxy)
    #[cfg(unix)]
    #[command(hide = true)]
    Daemon {
        #[arg(long)]
        foreground: bool,
    },
    /// Bridge stdio to the daemon (run by the bootstrap)
    #[cfg(unix)]
    #[command(hide = true)]
    Proxy {
        #[arg(long)]
        stdio: bool,
    },
}

fn main() -> ExitCode {
    if let Some(code) = divider_client::askpass_main() {
        return ExitCode::from(code as u8);
    }
    let cli = Cli::parse();
    // Host-side commands run before any thread exists (the daemon forks).
    #[cfg(unix)]
    match &cli.command {
        Command::Daemon { foreground } => {
            return match divider_core::daemon::run(*foreground) {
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
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let result = runtime.block_on(run(cli));
    // The stdin reader thread may still block on a read.
    runtime.shutdown_background();
    match result {
        Ok(code) => code,
        Err(e) => {
            term::note(&format!("divider: {e}"));
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<ExitCode, Error> {
    let input = Input::start();
    let connect = |host: &str| {
        let mut opts = ConnectOptions::new(host);
        if let Some(cfg) = &cli.ssh_config {
            opts.ssh_args = vec![OsString::from("-F"), cfg.clone().into_os_string()];
        }
        opts.host_binaries = cli.host_binaries.clone();
        Client::connect(opts, term::prompter(input.clone()))
    };
    match &cli.command {
        Command::Connect { host } => {
            let client = connect(host).await?;
            let info = client.info();
            if let Some(r) = client.connect_report() {
                let how = if r.transferred {
                    "installed"
                } else {
                    "already installed"
                };
                println!("{host}: {} {how} ({})", r.install_id, r.platform);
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
        Command::List { host } => {
            let client = connect(host).await?;
            report_daemon(&client.info());
            print_sessions(&client.list_sessions().await?);
        }
        Command::New {
            host,
            name,
            cwd,
            detached,
            no_hooks,
            command,
        } => {
            let client = connect(host).await?;
            let (cols, rows) = term::size();
            let mut options = CreateOptions::default();
            options.hooks = !no_hooks;
            let info = client
                .create_session_with(
                    CreateParams {
                        name: name.clone(),
                        command: command.clone(),
                        cwd: cwd.clone(),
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
        Command::Attach { host, session } => {
            let client = connect(host).await?;
            return attach(&client, session, &input).await;
        }
        Command::Detach { host, session } => connect(host).await?.detach_all(session).await?,
        Command::Rename {
            host,
            session,
            name,
        } => {
            let info = connect(host).await?.rename_session(session, name).await?;
            println!("{} (id {})", info.name, info.id);
        }
        Command::Kill { host, session } => connect(host).await?.kill_session(session).await?,
        Command::Status {
            host,
            session,
            follow,
            json,
        } => {
            let client = connect(host).await?;
            status::run(&client, session.as_deref(), *follow, *json).await?;
        }
        #[cfg(unix)]
        Command::Daemon { .. } | Command::Proxy { .. } | Command::Hook { .. } => {
            unreachable!("handled in main")
        }
    }
    Ok(ExitCode::SUCCESS)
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
    if info.lost_sessions > 0 {
        println!(
            "note: the previous daemon ended unexpectedly (host reboot?); {} session(s) were lost",
            info.lost_sessions
        );
    }
    for other in &info.other_daemons {
        println!(
            "note: another Divider daemon ({other}) is still running on this host; it was left alone"
        );
    }
}

fn print_sessions(sessions: &[SessionInfo]) {
    if sessions.is_empty() {
        println!("no sessions");
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    println!(
        "{:<4} {:<16} {:<12} {:<24} {:<12} {:<9} {:>4} {:>9}  COMMAND",
        "ID", "NAME", "STATE", "STATUS", "AGENT", "SIZE", "ATT", "ACTIVE"
    );
    for s in sessions {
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
        println!(
            "{:<4} {:<16} {state} {} {:<12} {:<9} {:>4} {:>9}  {command}",
            s.id,
            s.name,
            status::cell(&s.status, 24),
            status::agent(&s.status),
            format!("{}x{}", s.cols, s.rows),
            s.attached,
            ago(now.saturating_sub(s.last_activity_ms)),
        );
    }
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
