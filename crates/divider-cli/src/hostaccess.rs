//! How a daemon reaches other hosts (spec 011 R9, R10): `divider-client`'s
//! transports in `Unattended` mode, handed to `divider-core` as closures so
//! the daemon crate keeps no SSH code (constitution VII).

use std::sync::Arc;
use std::time::Duration;

use divider_client::{ConnectOptions, HostAddress, HostInfo, LinkInfo, PromptPolicy};
use divider_core::hostlink::{BoxRead, BoxWrite, Dial, HostAccess};

/// `host.list` waits this long for targets (contracts/rpc.md).
const RESOLVE_WAIT: Duration = Duration::from_secs(3);

pub fn access() -> HostAccess {
    let dial: Dial = Arc::new(|host: String| {
        Box::pin(async move {
            let address = HostAddress::parse(&host)
                .map_err(|e| divider_client::problem(&HostAddress::Ssh(host.clone()), &e))?;
            let mut opts = ConnectOptions::new(host);
            opts.prompts = PromptPolicy::Unattended;
            match divider_client::dial(opts).await {
                Ok((rd, wr, _)) => Ok((rd as BoxRead, wr as BoxWrite)),
                Err(e) => Err(divider_client::problem(&address, &e)),
            }
        })
    });
    HostAccess {
        dial,
        list: Arc::new(|| Box::pin(host_list())),
        parse: Arc::new(|text: &str| {
            HostAddress::parse(text)
                .map(|a| a.to_string())
                .map_err(|e| e.to_string())
        }),
        label: machine_name(),
    }
}

/// This machine's hosts with the targets resolved within 3 s.
async fn host_list() -> Vec<HostInfo> {
    let hosts = divider_client::hosts();
    let mut tasks = Vec::new();
    for h in &hosts {
        if let HostAddress::Ssh(alias) = &h.address {
            let alias = alias.clone();
            tasks.push((
                h.address.to_string(),
                tokio::spawn(async move {
                    divider_client::resolve(&alias, std::path::Path::new("ssh"), &[]).await
                }),
            ));
        }
    }
    let deadline = tokio::time::Instant::now() + RESOLVE_WAIT;
    let mut targets = std::collections::HashMap::new();
    for (host, task) in tasks {
        if let Ok(Ok(Some(t))) = tokio::time::timeout_at(deadline, task).await {
            targets.insert(host, t);
        }
    }
    hosts
        .into_iter()
        .map(|h| {
            let host = h.address.to_string();
            HostInfo {
                kind: h.kind(),
                label: h.label,
                target: targets.remove(&host),
                host,
                link: LinkInfo::default(),
            }
        })
        .collect()
}

/// The machine's host name (`SessionInfo.origin` on other hosts).
fn machine_name() -> String {
    if cfg!(windows)
        && let Ok(n) = std::env::var("COMPUTERNAME")
    {
        return n;
    }
    std::process::Command::new("hostname")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "host".into())
}
