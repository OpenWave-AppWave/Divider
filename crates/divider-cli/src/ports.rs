//! `divider ports` and `divider forward` (spec 018 contracts/cli.md): a
//! host's listening ports with the session that opened each, and
//! forwarding them to this computer until Ctrl+C. Not in the agent manual.

use std::collections::HashMap;
use std::io::Write;
use std::process::ExitCode;

use clap::Args;
use divider_client::ports::forward::{ForwardEvent, Forwarder, HostKind, StopReason};
use divider_client::ports::local::LocalPort;
use divider_client::ports::{PortInfo, PortState, UNSUPPORTED_TEXT, is_unsupported, reason};
use divider_client::{Client, ConnectionState, Error, code};
use serde_json::json;

use crate::agent::{self, HostArg, exit};

#[derive(Args, Debug)]
pub struct PortsArgs {
    #[command(flatten)]
    pub host: HostArg,
    /// Every listener, not only ports Divider sessions opened
    #[arg(long)]
    pub all: bool,
}

pub const FORWARD_ABOUT: &str =
    "Forward ports from HOST to this computer (localhost only) until Ctrl+C.
PORT uses the same local port when free, else the next one; PORT:LOCAL picks it.
--auto forwards ports Divider sessions open, as the desktop app does.";

#[derive(Args, Debug)]
pub struct ForwardArgs {
    #[command(flatten)]
    pub host: HostArg,
    /// Also forward ports Divider sessions open, as they appear
    #[arg(long)]
    pub auto: bool,
    /// Host ports to forward: PORT or PORT:LOCAL
    #[arg(value_name = "PORT[:LOCAL]")]
    pub ports: Vec<String>,
}

/// The host's name in messages.
fn label(host: &HostArg) -> String {
    host.host.clone().unwrap_or_else(|| "this host".into())
}

fn unsupported(host: &str) -> ExitCode {
    let message = format!("{host} {UNSUPPORTED_TEXT}");
    term_fail("ports_unsupported", &message)
}

/// Like `agent::fail`, with a code name of this command.
fn term_fail(name: &str, message: &str) -> ExitCode {
    crate::term::note(&format!("divider: {message}"));
    if agent::json_out() {
        println!("{}", json!({"error": {"code": name, "message": message}}));
    }
    ExitCode::from(exit::ERROR)
}

/// `name (id N)` of a session.
fn session_name(sessions: &Names, id: u64) -> String {
    match sessions.get(&id) {
        Some(name) => format!("{name} (id {id})"),
        None => format!("id {id}"),
    }
}

/// The NOTE of a port (contracts/cli.md).
pub fn note(p: &PortInfo) -> Option<&'static str> {
    if p.state == PortState::Announced {
        return Some("announced, not listening yet");
    }
    match p.reason.as_deref() {
        Some(reason::NEW) => Some("starting (not automatic for 2 s)"),
        Some(reason::EPHEMERAL) => Some("ephemeral port · not automatic"),
        Some(reason::OUTSIDE) => Some("outside Divider sessions"),
        Some(reason::FOREIGN) => Some("another user · not automatic"),
        _ => None,
    }
}

/// The table of `divider ports`.
pub fn table(ports: &[PortInfo], sessions: &Names) -> String {
    let dash = || "—".to_owned();
    let mut rows = vec![[
        "PORT".to_owned(),
        "SESSION".to_owned(),
        "PROCESS".to_owned(),
        "ADDRESS".to_owned(),
        "URL / NOTE".to_owned(),
    ]];
    for p in ports {
        let process = match (&p.process, p.pid) {
            (Some(n), Some(pid)) => format!("{n} {pid}"),
            (Some(n), None) => n.clone(),
            (None, Some(pid)) => pid.to_string(),
            (None, None) => dash(),
        };
        let last = match (&p.url, note(p)) {
            (Some(u), Some(n)) => format!("{u} · {n}"),
            (Some(u), None) => u.clone(),
            (None, Some(n)) => n.to_owned(),
            (None, None) => dash(),
        };
        rows.push([
            p.port.to_string(),
            p.session.map_or_else(dash, |s| session_name(sessions, s)),
            process,
            if p.addresses.is_empty() {
                dash()
            } else {
                p.addresses.join(", ")
            },
            last,
        ]);
    }
    let widths: Vec<usize> = (0..5)
        .map(|i| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0))
        .collect();
    let mut out = String::new();
    for r in &rows {
        let mut line = String::new();
        for (i, cell) in r.iter().enumerate() {
            if i == 4 {
                line.push_str(cell);
            } else {
                line.push_str(cell);
                line.push_str(&" ".repeat(widths[i] - cell.chars().count() + 3));
            }
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

/// Session names by id.
type Names = HashMap<u64, String>;

async fn sessions(client: &Client) -> Names {
    client
        .list_sessions()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|s| (s.id, s.name))
        .collect()
}

/// `divider ports`.
pub async fn ports(client: &Client, args: &PortsArgs) -> Result<ExitCode, Error> {
    let host = label(&args.host);
    let mut list = match client.list_ports(args.all).await {
        Ok(l) => l,
        Err(e) if is_unsupported(&e) => return Ok(unsupported(&host)),
        Err(Error::Rpc(e)) if e.code == code::PORT_SCAN_FAILED => {
            return Ok(agent::fail(
                exit::ERROR,
                &format!("ports on {host} cannot be listed: {}", e.message),
            ));
        }
        Err(e) => return Err(e),
    };
    list.sort_by_key(|p| p.port);
    if agent::json_out() {
        println!("{}", serde_json::to_string(&list).expect("ports serialize"));
    } else if list.is_empty() {
        if args.all {
            println!("no ports on {host}");
        } else {
            println!("no session ports on {host}; --all shows every listener");
        }
    } else {
        print!("{}", table(&list, &sessions(client).await));
    }
    Ok(ExitCode::SUCCESS)
}

/// `PORT` or `PORT:LOCAL`.
pub fn parse_spec(s: &str) -> Result<(u16, LocalPort), String> {
    let port = |p: &str| {
        p.parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or_else(|| format!("{s:?} is not a port from 1 to 65535 (PORT or PORT:LOCAL)"))
    };
    match s.split_once(':') {
        Some((remote, local)) => Ok((port(remote)?, LocalPort::Exact(port(local)?))),
        None => Ok((port(s)?, LocalPort::Same)),
    }
}

fn line(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{text}");
    let _ = out.flush();
}

/// `divider forward`.
pub async fn forward(hosts: &crate::Connector, args: &ForwardArgs) -> Result<ExitCode, Error> {
    if args.ports.is_empty() && !args.auto {
        return Ok(crate::usage("give ports to forward or --auto"));
    }
    let specs: Vec<(u16, LocalPort)> = match args.ports.iter().map(|s| parse_spec(s)).collect() {
        Ok(v) => v,
        Err(e) => return Ok(crate::usage(&e)),
    };
    let local_session = args.host.host.is_none() && crate::target::session_socket().is_some();
    if args.host.host.as_deref() == Some("local") || local_session {
        return Ok(crate::usage("ports on this computer need no forwarding"));
    }
    let host = label(&args.host);
    let client = hosts.connect(args.host.host.clone()).await?;
    if !client.has_ports() {
        return Ok(unsupported(&host));
    }
    let kind = HostKind::of(&host);
    let fwd = Forwarder::new(client.clone(), kind, false);
    let mut events = fwd.subscribe();
    for (remote, local) in specs {
        match fwd.forward(remote, local).await {
            Ok(f) if f.direct => line(&format!(
                "port {remote} on {host}: reachable directly (WSL)"
            )),
            Ok(f) if f.mapped() => line(&format!(
                "forwarding localhost:{} → {host}:{remote} ({remote} is in use on this computer)",
                f.local_port()
            )),
            Ok(f) => line(&format!(
                "forwarding localhost:{} → {host}:{remote}",
                f.local_port()
            )),
            Err(Error::Rpc(e)) if e.code == code::LOCAL_PORT_UNAVAILABLE => {
                fwd.close().await;
                return Ok(term_fail("local_port_unavailable", &e.message));
            }
            Err(e) if is_unsupported(&e) => return Ok(unsupported(&host)),
            Err(e) => {
                fwd.close().await;
                return Ok(agent::fail(exit::ERROR, &agent::error_message(&e)));
            }
        }
    }
    if args.auto {
        fwd.set_auto(true).await;
        line(&format!(
            "forwarding new ports from {host} automatically (Ctrl+C to stop)"
        ));
    }
    let mut state = client.state();
    let mut names = sessions(&client).await;
    let mut was_connected = true;
    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            changed = state.changed() => {
                if changed.is_err() {
                    break;
                }
                let connected = *state.borrow() == ConnectionState::Connected;
                if connected != was_connected {
                    if connected {
                        crate::term::note("[divider] reconnected");
                        names = sessions(&client).await;
                    } else {
                        crate::term::note(&format!("[divider] reconnecting to {host}…"));
                    }
                    was_connected = connected;
                }
            }
            e = events.recv() => match e {
                Ok(ForwardEvent::Started { forward, port, .. }) => {
                    if forward.origin != divider_client::ports::forward::Origin::Auto {
                        continue;
                    }
                    if port.as_ref().is_some_and(|p| p.session.is_some_and(|s| !names.contains_key(&s))) {
                        names = sessions(&client).await;
                    }
                    let who = port.as_ref().map(|p| owner(p, &names)).unwrap_or_default();
                    if forward.direct {
                        line(&format!("port {} on {host}: reachable directly (WSL)", forward.remote));
                    } else {
                        line(&format!(
                            "+ localhost:{} → {host}:{}  {who}",
                            forward.local_port(),
                            forward.remote
                        ).trim_end().to_owned());
                    }
                }
                Ok(ForwardEvent::Stopped { remote, why: StopReason::Gone }) => {
                    line(&format!("- {host}:{remote} closed"));
                }
                Ok(ForwardEvent::Stopped { remote, why: StopReason::Error(e) }) => {
                    crate::term::note(&format!("divider: port {remote}: {e}"));
                }
                Ok(ForwardEvent::Paused { count }) => {
                    line(&format!("paused: {count} ports are forwarded automatically"));
                }
                Ok(ForwardEvent::Unsupported) => {
                    crate::term::note(&format!("divider: {host} {UNSUPPORTED_TEXT}"));
                }
                Ok(_) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            },
        }
    }
    fwd.close().await;
    client.close().await;
    Ok(ExitCode::SUCCESS)
}

/// `node in web (id 4)`, `web (id 4)`, or the process alone.
fn owner(p: &PortInfo, sessions: &Names) -> String {
    match (&p.process, p.session) {
        (Some(n), Some(s)) => format!("{n} in {}", session_name(sessions, s)),
        (None, Some(s)) => session_name(sessions, s),
        (Some(n), None) => n.clone(),
        (None, None) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use divider_client::ports::Attribution;

    #[test]
    fn specs_parse() {
        assert_eq!(parse_spec("5173"), Ok((5173, LocalPort::Same)));
        assert_eq!(parse_spec("5173:9000"), Ok((5173, LocalPort::Exact(9000))));
        assert!(parse_spec("0").is_err());
        assert!(parse_spec("70000").is_err());
        assert!(parse_spec("1:x").is_err());
    }

    #[test]
    fn table_columns_and_notes() {
        let sessions = HashMap::from([(4, "web".to_owned())]);
        let ports = vec![
            PortInfo {
                port: 3000,
                addresses: vec!["::1".into()],
                session: Some(4),
                attribution: Attribution::Process,
                pid: Some(41233),
                process: Some("node".into()),
                url: Some("http://localhost:3000/".into()),
                auto: true,
                ..PortInfo::default()
            },
            PortInfo {
                port: 5173,
                state: PortState::Announced,
                session: Some(4),
                url: Some("http://localhost:5173/".into()),
                auto: true,
                ..PortInfo::default()
            },
            PortInfo {
                port: 5432,
                addresses: vec!["127.0.0.1".into()],
                reason: Some(reason::FOREIGN.into()),
                ..PortInfo::default()
            },
        ];
        let t = table(&ports, &sessions);
        let lines: Vec<&str> = t.lines().collect();
        assert!(lines[0].starts_with("PORT   SESSION"), "{t}");
        assert!(
            lines[1].contains("web (id 4)") && lines[1].contains("node 41233"),
            "{t}"
        );
        assert!(
            lines[2].ends_with("http://localhost:5173/ · announced, not listening yet"),
            "{t}"
        );
        assert!(
            lines[3].contains("—") && lines[3].ends_with("another user · not automatic"),
            "{t}"
        );
        assert_eq!(owner(&ports[0], &sessions), "node in web (id 4)");
    }
}
