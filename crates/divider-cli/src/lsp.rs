//! `divider lsp ls|stop` (spec 016 contracts/cli.md): the language servers
//! a host's daemon runs, and stopping them. Not in the agent manual.

use std::process::ExitCode;

use clap::Subcommand;
use divider_client::lsp::{ServerInfo, ServerState};
use divider_client::{Client, Error, StopTarget, code};
use serde_json::json;

use crate::agent::{self, HostArg, exit};

#[derive(Subcommand, Debug)]
pub enum Action {
    /// List the language servers running on HOST
    Ls {
        #[command(flatten)]
        host: HostArg,
    },
    /// Stop a language server (the editor starts it again when needed)
    Stop {
        #[command(flatten)]
        host: HostArg,
        /// Server id from `divider lsp ls`
        #[arg(
            value_name = "ID",
            required_unless_present = "all",
            conflicts_with = "all"
        )]
        id: Option<u32>,
        /// Stop every language server on HOST
        #[arg(long)]
        all: bool,
    },
}

pub async fn run(hosts: &crate::Connector, action: &Action) -> Result<ExitCode, Error> {
    let host_arg = match action {
        Action::Ls { host } | Action::Stop { host, .. } => host,
    };
    let client = hosts.connect(host_arg.host.clone()).await?;
    let host = host_arg.host.as_deref().unwrap_or("this host");
    if !client.has_lsp() {
        return Ok(agent::fail(
            exit::ERROR,
            &format!("{host} runs an older Divider without language features"),
        ));
    }
    match action {
        Action::Ls { .. } => ls(&client).await,
        Action::Stop { id, all, .. } => stop(&client, *id, *all).await,
    }
}

async fn ls(client: &Client) -> Result<ExitCode, Error> {
    let servers = client.lsp_list().await?;
    if agent::json_out() {
        println!("{}", json!({"servers": servers}));
    } else if servers.is_empty() {
        println!("no language servers running");
    } else {
        print!("{}", table(&servers, home().as_deref()));
    }
    Ok(ExitCode::SUCCESS)
}

async fn stop(client: &Client, id: Option<u32>, all: bool) -> Result<ExitCode, Error> {
    let target = match (id, all) {
        (_, true) => StopTarget::All,
        (Some(id), false) => StopTarget::Id(id),
        (None, false) => unreachable!("clap requires ID or --all"),
    };
    let before = match target {
        StopTarget::Id(id) => client.lsp_list().await?.into_iter().find(|s| s.id == id),
        StopTarget::All => None,
    };
    let stopped = match client.lsp_stop(target).await {
        Ok(n) => n,
        Err(Error::Rpc(e)) if e.code == code::LSP_NO_SERVER => {
            return Ok(agent::fail(exit::NOT_FOUND, &e.message));
        }
        Err(e) => return Err(e),
    };
    if agent::json_out() {
        println!("{}", json!({"stopped": stopped}));
    } else if let Some(s) = before {
        println!(
            "stopped {} (id {}) in {}",
            s.name,
            s.id,
            short_root(&s.root, home().as_deref())
        );
    } else {
        let noun = if stopped == 1 { "server" } else { "servers" };
        println!("stopped {stopped} language {noun}");
    }
    Ok(ExitCode::SUCCESS)
}

fn home() -> Option<String> {
    divider_core::paths::home_dir().map(|h| h.to_string_lossy().into_owned())
}

/// `root` with the home folder shown as `~` (the CLI runs on the host).
fn short_root(root: &str, home: Option<&str>) -> String {
    match home.and_then(|h| root.strip_prefix(h)) {
        Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => format!("~{rest}"),
        _ => root.to_owned(),
    }
}

fn memory(bytes: Option<u64>) -> String {
    match bytes {
        None => "-".into(),
        Some(b) if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        Some(b) => format!("{} MB", b >> 20),
    }
}

/// The human table; `failed` rows carry their message on the next line.
pub fn table(servers: &[ServerInfo], home: Option<&str>) -> String {
    let rows: Vec<[String; 8]> = servers
        .iter()
        .map(|s| {
            [
                s.id.to_string(),
                s.name.clone(),
                s.state.as_str().to_owned(),
                s.pid.map_or("-".into(), |p| p.to_string()),
                s.streams.to_string(),
                s.documents.to_string(),
                memory(s.rss),
                short_root(&s.root, home),
            ]
        })
        .collect();
    let head = [
        "ID", "SERVER", "STATE", "PID", "CLIENTS", "DOCS", "MEMORY", "ROOT",
    ];
    let mut widths = head.map(str::len);
    for r in &rows {
        for (w, c) in widths.iter_mut().zip(r) {
            *w = (*w).max(c.chars().count());
        }
    }
    let fmt = |cells: [&str; 8]| {
        let mut line = String::new();
        for (i, c) in cells.iter().enumerate() {
            if i == 7 {
                line.push_str(c);
            } else {
                line.push_str(&format!("{c:<w$}  ", w = widths[i]));
            }
        }
        line.trim_end().to_owned() + "\n"
    };
    let mut out = fmt(head);
    for (r, s) in rows.iter().zip(servers) {
        out.push_str(&fmt(std::array::from_fn(|i| r[i].as_str())));
        if s.state == ServerState::Failed
            && let Some(m) = &s.message
        {
            out.push_str(&format!("    {m}\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn human_table() {
        let servers = vec![
            ServerInfo {
                id: 1,
                name: "rust-analyzer".into(),
                root: "/home/kc/src/divider".into(),
                state: ServerState::Ready,
                pid: Some(41233),
                streams: 2,
                documents: 5,
                rss: Some(1_503_238_553),
                ..Default::default()
            },
            ServerInfo {
                id: 3,
                name: "typescript-language-server".into(),
                root: "/home/kc/src/site".into(),
                state: ServerState::Starting,
                pid: Some(41502),
                streams: 1,
                documents: 1,
                ..Default::default()
            },
            ServerInfo {
                id: 4,
                name: "pyright-langserver".into(),
                root: "/srv/py".into(),
                state: ServerState::Failed,
                message: Some(
                    "pyright-langserver failed to start: exited (exit status: 1).".into(),
                ),
                ..Default::default()
            },
        ];
        insta::assert_snapshot!(table(&servers, Some("/home/kc")));
        assert_eq!(short_root("/home/kcx", Some("/home/kc")), "/home/kcx");
        assert_eq!(short_root("/home/kc", Some("/home/kc")), "~");
    }
}
