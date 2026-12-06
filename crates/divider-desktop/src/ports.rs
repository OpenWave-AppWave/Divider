//! Port forwarding in the desktop, the parts free of GPUI (spec 018 contracts/desktop.md): the
//! automatic-forwarding setting of this process, the manual forwards kept in each host's layout
//! store (`desktop-ports`), the "Forward a port…" parser, notification texts and their 1 s
//! grouping per host, the Ports view's rows, the pane header links and the status line count.
//! The forwarding itself is `divider_client::ports::forward::Forwarder`, one per watched host.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use divider_client::ports::forward::{Forward, ForwardEvent, HostKind, Origin};
use divider_client::ports::local::LocalPort;
use divider_client::ports::{PortInfo, PortState, reason};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The host layout key holding the manual forwards (research decision 3).
pub const LAYOUT_KEY: &str = "desktop-ports";
/// Started forwards of one host within this window share one notification.
pub const GROUP_MS: u64 = 1_000;
/// Pane header links shown before `+n`.
pub const PANE_LINKS: usize = 2;

/// "Forward new ports automatically" for this process (`desktop.json` `ports_auto_forward`),
/// read when a host's forwarder is created.
static AUTO_FORWARD: AtomicBool = AtomicBool::new(true);

pub fn auto_forward() -> bool {
    AUTO_FORWARD.load(Ordering::Relaxed)
}

pub fn set_auto_forward(on: bool) {
    AUTO_FORWARD.store(on, Ordering::Relaxed);
}

/// The palette entry, worded by the current state.
#[must_use]
pub fn toggle_label(on: bool) -> &'static str {
    if on {
        "Turn off automatic port forwarding"
    } else {
        "Turn on automatic port forwarding"
    }
}

// ----- manual forwards in the layout store ------------------------------------------------------

/// `{"forwards": [{"port": 3000, "local": 9000?}]}`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    #[serde(default)]
    pub forwards: Vec<SavedForward>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedForward {
    pub port: u16,
    /// The local port the owner asked for; absent: the same as `port` (or the next free).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local: Option<u16>,
}

impl Saved {
    /// The stored value; anything unreadable is no forwards.
    #[must_use]
    pub fn from_value(value: Option<Value>) -> Self {
        value
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    /// The manual forwards of `forwards` (mapped ones keep their local port).
    #[must_use]
    pub fn of(forwards: &[Forward]) -> Self {
        Self {
            forwards: forwards
                .iter()
                .filter(|f| f.origin == Origin::Manual)
                .map(|f| SavedForward {
                    port: f.remote,
                    local: f.mapped().then(|| f.local_port()),
                })
                .collect(),
        }
    }

    #[must_use]
    pub fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }

    /// What to ask the forwarder for, in the stored order.
    #[must_use]
    pub fn restore(&self) -> Vec<(u16, LocalPort)> {
        self.forwards
            .iter()
            .filter(|f| f.port != 0)
            .map(|f| (f.port, f.local.map_or(LocalPort::Same, LocalPort::Exact)))
            .collect()
    }
}

/// The words of a forwarding error: a daemon or forwarder message as is
/// (`local port 9000 is not available: address in use`).
#[must_use]
pub fn error_text(error: &divider_client::Error) -> String {
    match error {
        divider_client::Error::Rpc(e) => e.message.clone(),
        other => other.to_string(),
    }
}

/// "Could not restore port 3000 on vps: <reason>".
#[must_use]
pub fn restore_failed_text(port: u16, host_label: &str, reason: &str) -> String {
    format!("Could not restore port {port} on {host_label}: {reason}")
}

// ----- "Forward a port…" ------------------------------------------------------------------------

/// The invalid-port text of the footer.
pub const PORT_RANGE: &str = "enter a port from 1 to 65535";

/// `3000` (same local port) or `3000:9000` (host port 3000 on local 9000).
pub fn parse_forward(text: &str) -> Result<(u16, LocalPort), &'static str> {
    let port = |s: &str| s.trim().parse::<u16>().ok().filter(|p| *p != 0);
    match text.trim().split_once(':') {
        None => port(text).map(|p| (p, LocalPort::Same)).ok_or(PORT_RANGE),
        Some((remote, local)) => match (port(remote), port(local)) {
            (Some(r), Some(l)) => Ok((r, LocalPort::Exact(l))),
            _ => Err(PORT_RANGE),
        },
    }
}

// ----- words ------------------------------------------------------------------------------------

/// `<process> in <name>`, `<name>`, `from <name>'s output`, `<process>`, or empty;
/// `name` is the session's agent or session name.
#[must_use]
pub fn owner_text(port: &PortInfo, name: Option<&str>) -> String {
    match (port.process.as_deref(), name) {
        (Some(p), Some(n)) => format!("{p} in {n}"),
        (None, Some(n)) if port.state == PortState::Announced => format!("from {n}'s output"),
        (None, Some(n)) => n.to_owned(),
        (Some(p), None) => p.to_owned(),
        (None, None) => String::new(),
    }
}

/// `localhost:5173` or `localhost:5174 → 5173`.
#[must_use]
pub fn mapping_text(forward: &Forward) -> String {
    if forward.mapped() {
        format!("localhost:{} → {}", forward.local_port(), forward.remote)
    } else {
        format!("localhost:{}", forward.local_port())
    }
}

/// `connections` connection(s).
fn connections_text(n: u32) -> String {
    if n == 1 {
        "1 connection".into()
    } else {
        format!("{n} connections")
    }
}

/// Why an unattributed port is not forwarded (Other listeners).
#[must_use]
pub fn reason_text(port: &PortInfo) -> &'static str {
    match port.reason.as_deref() {
        Some(reason::FOREIGN) => "another user",
        Some(reason::EPHEMERAL) => "ephemeral port",
        Some(reason::NEW) => "starting",
        _ => "outside Divider sessions",
    }
}

/// `· 1 port` / `· 3 ports`; `None` for none.
#[must_use]
pub fn status_text(count: usize) -> Option<String> {
    match count {
        0 => None,
        1 => Some("· 1 port".into()),
        n => Some(format!("· {n} ports")),
    }
}

// ----- notifications ----------------------------------------------------------------------------

/// What a notification's button does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoteAction {
    /// "Open": the URL in the browser.
    Open(String),
    /// "Show ports": the Ports view.
    ShowPorts,
    None,
}

impl NoteAction {
    #[must_use]
    pub fn label(&self) -> Option<&'static str> {
        match self {
            NoteAction::Open(_) => Some("Open"),
            NoteAction::ShowPorts => Some("Show ports"),
            NoteAction::None => None,
        }
    }
}

/// One notification: texts, the button and the port it stands for (dismissed when the port
/// goes away).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub host: String,
    pub title: String,
    pub message: String,
    pub action: NoteAction,
    pub port: Option<u16>,
}

impl Note {
    /// The notification id: one per host and port (or per host and kind).
    #[must_use]
    pub fn key(&self) -> String {
        match self.port {
            Some(p) => format!("{}:{p}", self.host),
            None => format!("{}:{}", self.host, self.title),
        }
    }

    /// The button was clicked: "Open" hands the URL to `open` (exactly once per click; nothing
    /// opens a browser without a click). Returns whether the Ports view should open.
    pub fn activate(&self, open: &mut dyn FnMut(&str)) -> bool {
        match &self.action {
            NoteAction::Open(url) => {
                open(url);
                false
            }
            NoteAction::ShowPorts => true,
            NoteAction::None => false,
        }
    }
}

/// A started forward waiting in the grouping window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Started {
    pub forward: Forward,
    pub port: Option<PortInfo>,
    /// The session's agent or session name.
    pub name: Option<String>,
}

/// The note of one started forward (contracts/desktop.md table).
#[must_use]
pub fn started_note(host: &str, label: &str, kind: HostKind, s: &Started) -> Note {
    let remote = s.forward.remote;
    let here = kind == HostKind::Local;
    let title = if here || s.forward.direct {
        format!("Port {remote} opened")
    } else {
        format!("Port {remote} forwarded")
    };
    let owner = s
        .port
        .as_ref()
        .map(|p| owner_text(p, s.name.as_deref()))
        .unwrap_or_default();
    let place = if here { "this computer" } else { label };
    let at = if owner.is_empty() {
        format!("on {place}")
    } else {
        format!("{owner} on {place}")
    };
    Note {
        host: host.to_owned(),
        title,
        message: format!("{at} · {}", mapping_text(&s.forward)),
        action: NoteAction::Open(s.forward.url(s.port.as_ref())),
        port: Some(remote),
    }
}

/// `3 ports forwarded on vps` / `5173, 8000, 9229`.
#[must_use]
pub fn grouped_note(host: &str, label: &str, ports: &[u16]) -> Note {
    Note {
        host: host.to_owned(),
        title: format!("{} ports forwarded on {label}", ports.len()),
        message: ports
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(", "),
        action: NoteAction::ShowPorts,
        port: None,
    }
}

#[must_use]
pub fn paused_note(host: &str, label: &str, count: usize) -> Note {
    Note {
        host: host.to_owned(),
        title: format!("Automatic forwarding paused on {label}"),
        message: format!("{count} ports are forwarded; forward more from Ports"),
        action: NoteAction::ShowPorts,
        port: None,
    }
}

/// The host problem line of the Ports view and the unsupported notification.
#[must_use]
pub fn unsupported_text(label: &str) -> String {
    format!("{label} {}", divider_client::ports::UNSUPPORTED_TEXT)
}

#[must_use]
pub fn unsupported_note(host: &str, label: &str) -> Note {
    Note {
        host: host.to_owned(),
        title: format!("Ports unavailable on {label}"),
        message: unsupported_text(label),
        action: NoteAction::None,
        port: None,
    }
}

#[must_use]
pub fn scan_error_note(host: &str, label: &str, reason: &str) -> Note {
    Note {
        host: host.to_owned(),
        title: format!("Ports on {label} cannot be listed"),
        message: reason.to_owned(),
        action: NoteAction::None,
        port: None,
    }
}

/// Turns forwarder events into notes: started forwards wait [`GROUP_MS`] for others on the same
/// host; "unsupported" shows once per host and run, a scan error once per distinct reason.
#[derive(Default)]
pub struct Notes {
    /// Per host: when the window opened and what started in it.
    pending: HashMap<String, (u64, Vec<Started>)>,
    unsupported: std::collections::HashSet<String>,
    scan_errors: std::collections::HashSet<(String, String)>,
}

/// What [`Notes::event`] asks of the window.
#[derive(Debug, PartialEq, Eq)]
pub enum NoteStep {
    Nothing,
    /// Show this note now.
    Show(Note),
    /// A grouping window opened: call [`Notes::due`] after [`GROUP_MS`].
    Wait,
    /// The port went away: dismiss its note (and drop it from a waiting group).
    Dismiss(String),
}

impl Notes {
    /// One forwarder event of `host` at `now_ms`; `name` resolves a session id.
    pub fn event(
        &mut self,
        host: &str,
        label: &str,
        event: &ForwardEvent,
        name: &dyn Fn(u64) -> Option<String>,
        now_ms: u64,
    ) -> NoteStep {
        match event {
            ForwardEvent::Started {
                forward,
                port,
                notify: true,
            } => {
                let started = Started {
                    forward: forward.clone(),
                    port: port.clone(),
                    name: port.as_ref().and_then(|p| p.session).and_then(name),
                };
                let (_, list) = self
                    .pending
                    .entry(host.to_owned())
                    .or_insert_with(|| (now_ms, Vec::new()));
                list.retain(|s| s.forward.remote != forward.remote);
                list.push(started);
                if list.len() == 1 {
                    NoteStep::Wait
                } else {
                    NoteStep::Nothing
                }
            }
            ForwardEvent::Stopped { remote, .. } => {
                if let Some((_, list)) = self.pending.get_mut(host) {
                    list.retain(|s| s.forward.remote != *remote);
                }
                NoteStep::Dismiss(format!("{host}:{remote}"))
            }
            ForwardEvent::Paused { count } => NoteStep::Show(paused_note(host, label, *count)),
            ForwardEvent::Unsupported if self.unsupported.insert(host.to_owned()) => {
                NoteStep::Show(unsupported_note(host, label))
            }
            ForwardEvent::ScanError(reason)
                if self.scan_errors.insert((host.to_owned(), reason.clone())) =>
            {
                NoteStep::Show(scan_error_note(host, label, reason))
            }
            _ => NoteStep::Nothing,
        }
    }

    /// Notes whose grouping window ended by `now_ms`: one per host, grouped when several
    /// ports started. `kind` and `label` describe a host.
    pub fn due(&mut self, now_ms: u64, host: &dyn Fn(&str) -> (String, HostKind)) -> Vec<Note> {
        let ready: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, (since, _))| now_ms.saturating_sub(*since) >= GROUP_MS)
            .map(|(h, _)| h.clone())
            .collect();
        let mut notes = Vec::new();
        for h in ready {
            let Some((_, list)) = self.pending.remove(&h) else {
                continue;
            };
            let (label, kind) = host(&h);
            match list.as_slice() {
                [] => {}
                [one] => notes.push(started_note(&h, &label, kind, one)),
                many => {
                    let mut ports: Vec<u16> = many.iter().map(|s| s.forward.remote).collect();
                    ports.sort_unstable();
                    notes.push(grouped_note(&h, &label, &ports));
                }
            }
        }
        notes
    }
}

// ----- the Ports view ---------------------------------------------------------------------------

/// What the Ports view knows of one host.
#[derive(Clone, Debug)]
pub struct HostPorts {
    pub host: String,
    pub label: String,
    pub kind: HostKind,
    pub connected: bool,
    pub unsupported: bool,
    pub scan_error: Option<String>,
    pub ports: Vec<PortInfo>,
    pub forwards: Vec<Forward>,
    /// Ports the owner stopped (while the same process listens).
    pub stopped: Vec<u16>,
}

/// One row: two lines and what can be done with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortRow {
    pub host: String,
    pub port: u16,
    pub session: Option<u64>,
    /// `localhost:5173`.
    pub address: String,
    /// `→ 5173` when the local port differs.
    pub mapped: Option<String>,
    /// The session's agent or session name.
    pub name: Option<String>,
    /// `node 41233`.
    pub process: Option<String>,
    pub state: String,
    pub manual: bool,
    /// Open / Copy URL target.
    pub url: Option<String>,
    pub can_stop: bool,
    pub can_forward: bool,
}

/// One host's part of the view.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostSection {
    pub host: String,
    pub label: String,
    pub rows: Vec<PortRow>,
    pub other: Vec<PortRow>,
    /// "vps runs an older Divider…" / "Ports on vps cannot be listed: …".
    pub problem: Option<String>,
}

fn row(h: &HostPorts, port: Option<&PortInfo>, remote: u16, name: Option<String>) -> PortRow {
    let forward = h.forwards.iter().find(|f| f.remote == remote);
    let announced = port.is_some_and(|p| p.state == PortState::Announced);
    let here = h.kind == HostKind::Local;
    let state = match forward {
        _ if here => "on this computer".to_owned(),
        Some(f) if f.direct => "reachable directly".to_owned(),
        Some(_) if !h.connected => format!("waiting for {}", h.label),
        Some(_) | None if announced => "announced, not listening yet".to_owned(),
        Some(f) if f.connections > 0 => format!("forwarded · {}", connections_text(f.connections)),
        Some(_) => "forwarded".to_owned(),
        None if h.stopped.contains(&remote) => "stopped".to_owned(),
        None if port.is_some_and(|p| p.session.is_none()) => {
            port.map(reason_text).unwrap_or_default().to_owned()
        }
        None => "not forwarded".to_owned(),
    };
    let url = match forward {
        Some(f) => Some(f.url(port)),
        None if here => Some(
            Forward {
                remote,
                local: None,
                origin: Origin::Auto,
                direct: true,
                connections: 0,
                notified: true,
            }
            .url(port),
        ),
        None => None,
    };
    PortRow {
        host: h.host.clone(),
        port: remote,
        session: port.and_then(|p| p.session),
        address: format!("localhost:{}", forward.map_or(remote, Forward::local_port)),
        mapped: forward
            .filter(|f| f.mapped())
            .map(|f| format!("→ {}", f.remote)),
        name,
        process: port.and_then(|p| match (&p.process, p.pid) {
            (Some(n), Some(pid)) => Some(format!("{n} {pid}")),
            (Some(n), None) => Some(n.clone()),
            (None, Some(pid)) => Some(pid.to_string()),
            (None, None) => None,
        }),
        state,
        manual: forward.is_some_and(|f| f.origin == Origin::Manual),
        url,
        can_stop: forward.is_some() && !here,
        can_forward: forward.is_none() && !here && !h.unsupported,
    }
}

fn matches(row: &PortRow, filter: &str) -> bool {
    filter.is_empty()
        || row.port.to_string().contains(filter)
        || row
            .name
            .as_deref()
            .is_some_and(|n| n.to_lowercase().contains(filter))
        || row
            .process
            .as_deref()
            .is_some_and(|p| p.to_lowercase().contains(filter))
}

/// The view's sections in host order: rows with a session or a forward, then the other
/// listeners; `filter` matches port, session name or process (case-insensitive).
#[must_use]
pub fn sections(
    hosts: &[HostPorts],
    name: &dyn Fn(&str, u64) -> Option<String>,
    filter: &str,
) -> Vec<HostSection> {
    let filter = filter.trim().to_lowercase();
    hosts
        .iter()
        .map(|h| {
            let mut ports: Vec<u16> = h.ports.iter().map(|p| p.port).collect();
            ports.extend(h.forwards.iter().map(|f| f.remote));
            ports.sort_unstable();
            ports.dedup();
            let (mut rows, mut other) = (Vec::new(), Vec::new());
            for remote in ports {
                let port = h.ports.iter().find(|p| p.port == remote);
                let session = port.and_then(|p| p.session);
                let r = row(h, port, remote, session.and_then(|s| name(&h.host, s)));
                if !matches(&r, &filter) {
                    continue;
                }
                if session.is_some() || h.forwards.iter().any(|f| f.remote == remote) {
                    rows.push(r);
                } else {
                    other.push(r);
                }
            }
            let problem = if h.unsupported {
                Some(unsupported_text(&h.label))
            } else {
                h.scan_error
                    .as_ref()
                    .map(|e| format!("Ports on {} cannot be listed: {e}", h.label))
            };
            HostSection {
                host: h.host.clone(),
                label: h.label.clone(),
                rows,
                other,
                problem,
            }
        })
        .collect()
}

/// A pane header link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneLink {
    pub port: u16,
    /// `localhost:5173`.
    pub label: String,
    pub url: String,
    /// Full URL and `node 41233`.
    pub tooltip: String,
}

/// The pane session's forwarded/direct/Local ports by port: up to [`PANE_LINKS`] links and how
/// many more there are.
#[must_use]
pub fn pane_links(h: &HostPorts, session: u64) -> (Vec<PaneLink>, usize) {
    let mut links: Vec<PaneLink> = h
        .forwards
        .iter()
        .filter_map(|f| {
            let port = h
                .ports
                .iter()
                .find(|p| p.port == f.remote && p.session == Some(session))?;
            let url = f.url(Some(port));
            let process = match (&port.process, port.pid) {
                (Some(n), Some(pid)) => format!("\n{n} {pid}"),
                (Some(n), None) => format!("\n{n}"),
                _ => String::new(),
            };
            Some(PaneLink {
                port: f.remote,
                label: format!("localhost:{}", f.local_port()),
                tooltip: format!("{url}{process}"),
                url,
            })
        })
        .collect();
    links.sort_by_key(|l| l.port);
    let more = links.len().saturating_sub(PANE_LINKS);
    links.truncate(PANE_LINKS);
    (links, more)
}

#[cfg(test)]
mod tests {
    use super::*;
    use divider_client::ports::Attribution;
    use divider_client::ports::forward::StopReason;

    fn port(n: u16, session: Option<u64>, process: Option<&str>) -> PortInfo {
        PortInfo {
            port: n,
            addresses: vec!["127.0.0.1".into()],
            session,
            attribution: if session.is_some() {
                Attribution::Process
            } else {
                Attribution::None
            },
            pid: process.map(|_| 41233),
            process: process.map(str::to_owned),
            auto: session.is_some(),
            reason: session.is_none().then(|| reason::OUTSIDE.to_owned()),
            ..PortInfo::default()
        }
    }

    fn fwd(remote: u16, local: Option<u16>, origin: Origin) -> Forward {
        Forward {
            remote,
            local,
            origin,
            direct: false,
            connections: 0,
            notified: true,
        }
    }

    fn started(remote: u16, local: u16, notify: bool) -> ForwardEvent {
        ForwardEvent::Started {
            forward: fwd(remote, Some(local), Origin::Auto),
            port: Some(port(remote, Some(2), Some("vite"))),
            notify,
        }
    }

    fn name(id: u64) -> Option<String> {
        (id == 2).then(|| "claude-2".to_owned())
    }

    fn vps(_: &str) -> (String, HostKind) {
        ("vps".into(), HostKind::Remote)
    }

    #[test]
    fn notification_texts() {
        let s = |local, p: PortInfo| Started {
            forward: fwd(5173, Some(local), Origin::Auto),
            port: Some(p),
            name: Some("claude-2".into()),
        };
        let one = started_note(
            "vps",
            "vps",
            HostKind::Remote,
            &s(5173, port(5173, Some(2), Some("vite"))),
        );
        assert_eq!(one.title, "Port 5173 forwarded");
        assert_eq!(one.message, "vite in claude-2 on vps · localhost:5173");
        assert_eq!(
            one.action,
            NoteAction::Open("http://localhost:5173/".into())
        );
        let mapped = started_note(
            "vps",
            "vps",
            HostKind::Remote,
            &s(5174, port(5173, Some(2), Some("vite"))),
        );
        assert_eq!(
            mapped.message,
            "vite in claude-2 on vps · localhost:5174 → 5173"
        );
        assert_eq!(
            mapped.action,
            NoteAction::Open("http://localhost:5174/".into())
        );
        let mut local = s(5173, port(5173, Some(2), Some("vite")));
        local.forward.local = None;
        let here = started_note("local", "This computer", HostKind::Local, &local);
        assert_eq!(here.title, "Port 5173 opened");
        assert_eq!(
            here.message,
            "vite in claude-2 on this computer · localhost:5173"
        );
        let mut url_only = port(5173, Some(2), None);
        url_only.state = PortState::Announced;
        url_only.url = Some("http://localhost:5173/app".into());
        let url = started_note("vps", "vps", HostKind::Remote, &s(5173, url_only));
        assert_eq!(
            url.message,
            "from claude-2's output on vps · localhost:5173"
        );
        assert_eq!(
            url.action,
            NoteAction::Open("http://localhost:5173/app".into())
        );
        let group = grouped_note("vps", "vps", &[5173, 8000, 9229]);
        assert_eq!(
            (group.title.as_str(), group.message.as_str()),
            ("3 ports forwarded on vps", "5173, 8000, 9229")
        );
        assert_eq!(group.action.label(), Some("Show ports"));
        let paused = paused_note("vps", "vps", 20);
        assert_eq!(paused.title, "Automatic forwarding paused on vps");
        assert_eq!(
            paused.message,
            "20 ports are forwarded; forward more from Ports"
        );
        assert_eq!(
            unsupported_note("vps", "vps").message,
            "vps runs an older Divider that cannot list or forward ports"
        );
    }

    #[test]
    fn grouping_window_with_a_fake_clock() {
        let mut notes = Notes::default();
        // First of a host opens the window; more within it only join.
        assert_eq!(
            notes.event("vps", "vps", &started(5173, 5173, true), &name, 0),
            NoteStep::Wait
        );
        assert_eq!(
            notes.event("vps", "vps", &started(8000, 8000, true), &name, 300),
            NoteStep::Nothing
        );
        assert_eq!(
            notes.event("vps", "vps", &started(9229, 9229, true), &name, 900),
            NoteStep::Nothing
        );
        assert!(notes.due(999, &vps).is_empty());
        let shown = notes.due(1_000, &vps);
        assert_eq!(shown, vec![grouped_note("vps", "vps", &[5173, 8000, 9229])]);
        // Alone in its window: the single note with "Open".
        assert_eq!(
            notes.event("vps", "vps", &started(3000, 3000, true), &name, 5_000),
            NoteStep::Wait
        );
        let shown = notes.due(6_000, &vps);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].title, "Port 3000 forwarded");
        // Silent starts (first snapshot, switch, manual, restore) never notify.
        assert_eq!(
            notes.event("vps", "vps", &started(4000, 4000, false), &name, 7_000),
            NoteStep::Nothing
        );
        assert!(notes.due(9_000, &vps).is_empty());
        // A port gone inside the window leaves it, and its shown note is dismissed.
        notes.event("vps", "vps", &started(5000, 5000, true), &name, 10_000);
        let gone = ForwardEvent::Stopped {
            remote: 5000,
            why: StopReason::Gone,
        };
        assert_eq!(
            notes.event("vps", "vps", &gone, &name, 10_100),
            NoteStep::Dismiss("vps:5000".into())
        );
        assert!(notes.due(11_000, &vps).is_empty());
        // Unsupported once per host and run; scan errors once per reason.
        assert!(matches!(
            notes.event("vps", "vps", &ForwardEvent::Unsupported, &name, 0),
            NoteStep::Show(_)
        ));
        assert_eq!(
            notes.event("vps", "vps", &ForwardEvent::Unsupported, &name, 0),
            NoteStep::Nothing
        );
        let e = ForwardEvent::ScanError("permission denied".into());
        assert!(matches!(
            notes.event("vps", "vps", &e, &name, 0),
            NoteStep::Show(_)
        ));
        assert_eq!(notes.event("vps", "vps", &e, &name, 0), NoteStep::Nothing);
    }

    #[test]
    fn open_runs_only_on_a_click() {
        let mut opened: Vec<String> = Vec::new();
        let mut notes = Notes::default();
        let mut shown = Vec::new();
        // A scripted run of events without clicks opens nothing (SC-002).
        let events = [
            started(5173, 5173, false),
            started(5173, 5173, true),
            started(8000, 8001, true),
            ForwardEvent::Paused { count: 20 },
            ForwardEvent::Stopped {
                remote: 8000,
                why: StopReason::Gone,
            },
        ];
        for (i, e) in events.iter().enumerate() {
            if let NoteStep::Show(n) = notes.event("vps", "vps", e, &name, i as u64) {
                shown.push(n);
            }
        }
        shown.extend(notes.due(5_000, &vps));
        assert!(opened.is_empty());
        // One click, one open.
        let open = shown
            .iter()
            .find(|n| matches!(n.action, NoteAction::Open(_)))
            .unwrap();
        assert!(!open.activate(&mut |u| opened.push(u.to_owned())));
        assert_eq!(opened, vec!["http://localhost:5173/".to_owned()]);
        let show = shown
            .iter()
            .find(|n| n.action == NoteAction::ShowPorts)
            .unwrap();
        assert!(show.activate(&mut |u| opened.push(u.to_owned())));
        assert_eq!(opened.len(), 1);
    }

    #[test]
    fn parse_forward_inputs() {
        assert_eq!(parse_forward("3000"), Ok((3000, LocalPort::Same)));
        assert_eq!(
            parse_forward(" 3000:9000 "),
            Ok((3000, LocalPort::Exact(9000)))
        );
        for bad in ["", "0", "70000", "abc", "3000:", ":9000", "3000:0", "1:2:3"] {
            assert_eq!(parse_forward(bad), Err(PORT_RANGE), "{bad}");
        }
    }

    #[test]
    fn layout_value_round_trip_and_restore_order() {
        let forwards = [
            fwd(8000, Some(8000), Origin::Manual),
            fwd(3000, Some(9000), Origin::Manual),
            fwd(5173, Some(5173), Origin::Auto),
        ];
        let saved = Saved::of(&forwards);
        assert_eq!(
            saved.to_value(),
            serde_json::json!({"forwards": [{"port": 8000}, {"port": 3000, "local": 9000}]})
        );
        let back = Saved::from_value(Some(saved.to_value()));
        assert_eq!(back, saved);
        assert_eq!(
            back.restore(),
            vec![(8000, LocalPort::Same), (3000, LocalPort::Exact(9000))]
        );
        assert_eq!(Saved::from_value(None), Saved::default());
        assert_eq!(
            Saved::from_value(Some(serde_json::json!("junk"))),
            Saved::default()
        );
    }

    #[test]
    fn view_rows_from_a_fixed_list() {
        let mut busy = fwd(3000, Some(3000), Origin::Auto);
        busy.connections = 2;
        let mut announced = port(5173, Some(2), None);
        announced.state = PortState::Announced;
        let mut foreign = port(5432, None, None);
        foreign.reason = Some(reason::FOREIGN.into());
        let h = HostPorts {
            host: "vps".into(),
            label: "vps".into(),
            kind: HostKind::Remote,
            connected: true,
            unsupported: false,
            scan_error: None,
            ports: vec![
                port(3000, Some(2), Some("node")),
                announced,
                port(8000, Some(2), Some("python3")),
                foreign,
            ],
            forwards: vec![
                busy,
                fwd(5173, Some(5174), Origin::Auto),
                fwd(9000, Some(9000), Origin::Manual),
            ],
            stopped: vec![8000],
        };
        let names = |_: &str, id: u64| name(id);
        let s = &sections(std::slice::from_ref(&h), &names, "")[0];
        let states: Vec<(u16, &str)> = s.rows.iter().map(|r| (r.port, r.state.as_str())).collect();
        assert_eq!(
            states,
            vec![
                (3000, "forwarded · 2 connections"),
                (5173, "announced, not listening yet"),
                (8000, "stopped"),
                (9000, "forwarded"),
            ]
        );
        assert_eq!(s.rows[0].process.as_deref(), Some("node 41233"));
        assert_eq!(s.rows[0].name.as_deref(), Some("claude-2"));
        assert_eq!(s.rows[1].address, "localhost:5174");
        assert_eq!(s.rows[1].mapped.as_deref(), Some("→ 5173"));
        assert!(s.rows[2].can_forward && s.rows[2].url.is_none());
        assert!(s.rows[3].manual && s.rows[3].can_stop);
        assert_eq!(s.other.len(), 1);
        assert_eq!(s.other[0].state, "another user");
        // Filter by process, session name, port.
        assert_eq!(
            sections(std::slice::from_ref(&h), &names, "PYTH")[0]
                .rows
                .len(),
            1
        );
        assert_eq!(
            sections(std::slice::from_ref(&h), &names, "claude")[0]
                .rows
                .len(),
            3
        );
        assert_eq!(
            sections(std::slice::from_ref(&h), &names, "543")[0]
                .other
                .len(),
            1
        );
        // A disconnected host keeps its rows, waiting.
        let waiting = HostPorts {
            connected: false,
            ..h.clone()
        };
        assert_eq!(
            sections(&[waiting], &names, "")[0].rows[0].state,
            "waiting for vps"
        );
        // Pane links.
        let (links, more) = pane_links(&h, 2);
        assert_eq!(
            links.iter().map(|l| l.label.as_str()).collect::<Vec<_>>(),
            ["localhost:3000", "localhost:5174"]
        );
        assert_eq!(more, 0);
        assert_eq!(links[0].tooltip, "http://localhost:3000/\nnode 41233");
        assert_eq!(status_text(1).as_deref(), Some("· 1 port"));
        assert_eq!(status_text(3).as_deref(), Some("· 3 ports"));
        assert_eq!(status_text(0), None);
        let old = HostPorts {
            unsupported: true,
            ..h
        };
        assert_eq!(
            sections(&[old], &names, "")[0].problem.as_deref(),
            Some("vps runs an older Divider that cannot list or forward ports")
        );
    }
}
