//! The TUI's ports list (spec 018 contracts/tui.md): the host's ports from
//! `ports.subscribe`, kept live, and the list overlay's rows. The TUI lists;
//! it never forwards.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use divider_client::ports::{PortEvent, PortInfo, PortState, reason};

/// `copied` stays in the hint bar this long.
pub const COPIED_FOR: Duration = Duration::from_secs(2);

/// The host's ports as the feed reports them.
#[derive(Default)]
pub struct PortsBoard {
    pub ports: BTreeMap<u16, PortInfo>,
    /// The host's Divider cannot list ports.
    pub unsupported: bool,
}

impl PortsBoard {
    pub fn apply(&mut self, event: PortEvent) {
        match event {
            PortEvent::Snapshot { ports, .. } => {
                self.ports = ports.into_iter().map(|p| (p.port, p)).collect();
                self.unsupported = false;
            }
            PortEvent::Changed(p) => {
                self.ports.insert(p.port, p);
            }
            PortEvent::Removed(port) => {
                self.ports.remove(&port);
            }
            PortEvent::Unsupported => {
                self.ports.clear();
                self.unsupported = true;
            }
        }
    }

    /// The chip's count: listening ports with a session.
    pub fn chip_count(&self) -> usize {
        self.ports
            .values()
            .filter(|p| p.session.is_some() && p.state == PortState::Listening)
            .count()
    }

    /// The rows shown: session ports by port, then (when `others`) the
    /// unattributed listeners.
    pub fn rows(&self, others: bool) -> (Vec<&PortInfo>, Vec<&PortInfo>) {
        let (own, other): (Vec<&PortInfo>, Vec<&PortInfo>) =
            self.ports.values().partition(|p| p.session.is_some());
        (own, if others { other } else { Vec::new() })
    }
}

/// The overlay's state: the selected port (kept across live updates).
#[derive(Default)]
pub struct PortsList {
    pub others: bool,
    pub selected: Option<u16>,
    pub copied: Option<Instant>,
}

impl PortsList {
    /// The selected row's index among `ports` (the first when it went away).
    pub fn cursor(&self, ports: &[&PortInfo]) -> usize {
        self.selected
            .and_then(|s| ports.iter().position(|p| p.port == s))
            .unwrap_or(0)
    }

    /// `↑` / `↓`.
    pub fn step(&mut self, ports: &[&PortInfo], down: bool) {
        if ports.is_empty() {
            return;
        }
        let i = self.cursor(ports);
        let i = if down {
            (i + 1).min(ports.len() - 1)
        } else {
            i.saturating_sub(1)
        };
        self.selected = Some(ports[i].port);
    }

    pub fn copied_shown(&self, now: Instant) -> bool {
        self.copied.is_some_and(|t| now < t + COPIED_FOR)
    }
}

/// The state or reason in muted text (cli.md NOTE words, shortened).
pub fn note(p: &PortInfo) -> Option<&'static str> {
    if p.state == PortState::Announced {
        return Some("announced");
    }
    match p.reason.as_deref() {
        Some(reason::NEW) => Some("starting"),
        Some(reason::EPHEMERAL) => Some("ephemeral"),
        Some(reason::OUTSIDE) => Some("outside"),
        Some(reason::FOREIGN) => Some("another user"),
        _ => None,
    }
}

/// `node 41233`, else `—`.
pub fn process(p: &PortInfo) -> String {
    match (&p.process, p.pid) {
        (Some(n), Some(pid)) => format!("{n} {pid}"),
        (Some(n), None) => n.clone(),
        (None, Some(pid)) => pid.to_string(),
        (None, None) => "—".into(),
    }
}

/// The printed URL, else the bound address, else `—`.
pub fn place(p: &PortInfo) -> String {
    p.url
        .clone()
        .or_else(|| p.addresses.first().cloned())
        .unwrap_or_else(|| "—".into())
}

/// What `y` copies: the printed URL or `http://localhost:<port>/`.
pub fn copy_url(p: &PortInfo) -> String {
    p.url
        .clone()
        .unwrap_or_else(|| format!("http://localhost:{}/", p.port))
}

/// The host name in the forwarding hint: the `--host` value, or this
/// machine's name for a TUI started on the host itself.
pub fn hint_host(host: &str) -> String {
    if host == "local" || host == "this host" {
        divider_core::vault::hostname()
    } else {
        host.to_owned()
    }
}
