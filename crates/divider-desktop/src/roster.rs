//! The roster: every session on every watched host (plus local panes), grouped by who needs
//! the owner (data-model "Session row", research R7–R9), and each watched host's state (spec 011
//! data-model `HostState`, research R16–R17).
//!
//! One model feeds the sidebar, the title-bar tabs, the command palette, the status line and the
//! window-title badge. Platform-independent and tested on the build host.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use divider_client::{
    AgentState, Billing, BlockedKind, ConnectionState, CostSource, Error, HostAddress, KeyBadge,
    MergedAccount, MergedWindow, Problem, ProblemClass, RemoteRef, SessionInfo, SessionState,
    SessionStatus, SessionUsage, SignInKind, StatusEvent, UsageBoard, UsageSource, usage_fmt,
};

use crate::hostprefs::CachedSession;
use crate::palette::lerp_oklab;
use crate::terminal::frame::Rgb;

/// Epoch milliseconds now.
#[must_use]
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Identity of a row: a daemon session, or a pane that is not one (replay, demo).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RowKey {
    Session { host: String, id: u64 },
    Pane(u64),
}

/// The sidebar groups, in display order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Group {
    NeedsYou,
    Working,
    Done,
    Idle,
}

impl Group {
    pub const ALL: [Group; 4] = [Group::NeedsYou, Group::Working, Group::Done, Group::Idle];

    /// Header text (shown uppercase).
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Group::NeedsYou => "NEEDS YOU",
            Group::Working => "WORKING",
            Group::Done => "DONE",
            Group::Idle => "IDLE",
        }
    }
}

/// Status mark shapes (research R7).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mark {
    /// Blocked: filled diamond, red-light.
    Diamond,
    /// Working: faint ring with a tracking arc.
    Arc,
    /// Done, not yet seen: check on a done-coloured disc.
    Check,
    /// Error: ×.
    Cross,
    /// Idle: hollow ring.
    Ring,
    /// Exited: dashed ring.
    DashedRing,
}

/// One row of the roster.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: RowKey,
    /// Host address (`local`, `wsl:Ubuntu`, `vps`).
    pub host: String,
    /// What a person calls the host ("This computer", "Ubuntu (WSL)", "vps", "gpu via vps").
    pub host_label: String,
    /// The session's name (empty for panes).
    pub name: String,
    pub agent: String,
    pub project: String,
    pub cwd: String,
    pub state: AgentState,
    pub seen: bool,
    pub kind: Option<BlockedKind>,
    pub message: Option<String>,
    pub progress: Option<u8>,
    /// `Some(exit code)` once the session's program exited.
    pub exited: Option<Option<u32>>,
    /// Epoch ms of the last change (status or output).
    pub changed_ms: u64,
    /// Status `changed_ms`, to drop status that is older than what the row holds.
    status_ms: u64,
    /// For panes that are not sessions: "replay", "demo".
    pub note: Option<&'static str>,
    /// Keys the session holds (`SessionInfo.keys`: names and modes, never values).
    pub keys: Vec<KeyBadge>,
    /// Whether the session is recorded into history (`SessionInfo.record`, spec 019).
    pub record: bool,
    /// Clients attached to the session (other windows, the TUI, this window's panes).
    pub attached: u32,
    /// From the `hosts.json` cache of a host that is not connected (data-model `Row.cached`).
    pub cached: bool,
    /// A cross-host helper: where it really runs (data-model `Row.remote`).
    pub remote: Option<RemoteRef>,
    /// "<host label>/<id> <name>" of the session that started this one on another host.
    pub origin: Option<String>,
    /// The task the session works on (`SessionInfo.task`, spec 020).
    pub task: Option<divider_client::task::TaskLink>,
    /// The host's state while it is not connected ("offline", "reconnecting", …): the row is
    /// drawn stale (dashed ring, recency floor, group Idle), never with its last mark.
    link_note: Option<&'static str>,
}

/// The last path component of `cwd`, `~` for a home directory.
#[must_use]
pub fn project_of(cwd: &str) -> String {
    let trimmed = cwd.trim_end_matches(['/', '\\']);
    let parts: Vec<&str> = trimmed
        .split(['/', '\\'])
        .filter(|p| !p.is_empty())
        .collect();
    let home = matches!(
        parts.as_slice(),
        [] | ["~"] | ["root"] | ["home", _] | ["Users", _] | [_, "Users", _]
    );
    if home {
        "~".into()
    } else {
        parts.last().map_or_else(|| "~".into(), |p| (*p).to_owned())
    }
}

fn agent_of(session: &SessionInfo) -> String {
    if let Some(agent) = session.status.agent.as_deref().filter(|a| !a.is_empty()) {
        return agent.to_owned();
    }
    if !session.name.is_empty() && session.name.parse::<u64>().is_err() {
        return session.name.clone();
    }
    session
        .command
        .first()
        .and_then(|c| c.rsplit(['/', '\\']).next())
        .filter(|c| !c.is_empty())
        .map_or_else(|| "shell".into(), str::to_owned)
}

impl Row {
    /// A row for a daemon session on `host`; a cross-host helper's host reads "B via A".
    #[must_use]
    pub fn from_session(host: &str, host_label: &str, session: &SessionInfo) -> Self {
        let label = match &session.remote {
            Some(remote) => format!(
                "{} via {host_label}",
                crate::remote::host_label(&remote.host)
            ),
            None => host_label.to_owned(),
        };
        let mut row = Self {
            key: RowKey::Session {
                host: host.to_owned(),
                id: session.id,
            },
            host: host.to_owned(),
            host_label: label,
            name: session.name.clone(),
            agent: agent_of(session),
            project: project_of(&session.cwd),
            cwd: session.cwd.clone(),
            state: AgentState::Unknown,
            seen: false,
            kind: None,
            message: None,
            progress: None,
            exited: (session.state == SessionState::Exited).then_some(session.exit_code),
            changed_ms: session.last_activity_ms,
            status_ms: 0,
            note: None,
            keys: session.keys.clone(),
            record: session.record,
            attached: session.attached,
            cached: false,
            remote: session.remote.clone(),
            origin: session.origin.clone().filter(|o| !o.is_empty()),
            task: session.task.clone(),
            link_note: None,
        };
        row.apply_status(&session.status);
        row
    }

    /// A row for a session remembered in `hosts.json` (no status, no message).
    #[must_use]
    pub fn from_cached(host: &str, host_label: &str, session: &CachedSession) -> Self {
        let agent = session
            .agent
            .clone()
            .filter(|a| !a.is_empty())
            .or_else(|| {
                (!session.name.is_empty() && session.name.parse::<u64>().is_err())
                    .then(|| session.name.clone())
            })
            .unwrap_or_else(|| "shell".into());
        Self {
            name: session.name.clone(),
            agent,
            project: session.project.clone(),
            cwd: session.cwd.clone(),
            changed_ms: session.last_activity_ms,
            cached: true,
            key: RowKey::Session {
                host: host.to_owned(),
                id: session.id,
            },
            host: host.to_owned(),
            host_label: host_label.to_owned(),
            ..Self::for_pane(0, "", "", 0)
        }
    }

    /// A row for a pane that is not a daemon session.
    #[must_use]
    pub fn for_pane(id: u64, label: &str, note: &'static str, opened_ms: u64) -> Self {
        Self {
            key: RowKey::Pane(id),
            host: "local".into(),
            host_label: HostAddress::Local.label(),
            name: String::new(),
            agent: label.to_owned(),
            project: String::new(),
            cwd: String::new(),
            state: AgentState::Unknown,
            seen: false,
            kind: None,
            message: None,
            progress: None,
            exited: None,
            changed_ms: opened_ms,
            status_ms: 0,
            note: Some(note).filter(|n| !n.is_empty()),
            keys: Vec::new(),
            record: true,
            attached: 0,
            cached: false,
            remote: None,
            origin: None,
            task: None,
            link_note: None,
        }
    }

    /// Takes `status` unless the row already holds a newer one.
    pub fn apply_status(&mut self, status: &SessionStatus) {
        if status.changed_ms < self.status_ms {
            return;
        }
        self.status_ms = status.changed_ms;
        self.state = status.state;
        self.seen = status.seen;
        self.kind = status.kind;
        self.message = status.message.clone().filter(|m| !m.trim().is_empty());
        self.progress = status.progress;
        if let Some(agent) = status.agent.as_deref().filter(|a| !a.is_empty()) {
            self.agent = agent.to_owned();
        }
        self.changed_ms = self.changed_ms.max(status.changed_ms);
    }

    /// Drawn stale: a cached row, or a row of a host that is not connected.
    #[must_use]
    pub fn stale(&self) -> bool {
        self.cached || self.link_note.is_some()
    }

    #[must_use]
    pub fn group(&self) -> Group {
        if self.exited.is_some() || self.stale() {
            return Group::Idle;
        }
        match self.state {
            AgentState::Blocked => Group::NeedsYou,
            AgentState::Working => Group::Working,
            AgentState::Done if !self.seen => Group::Done,
            _ => Group::Idle,
        }
    }

    #[must_use]
    pub fn mark(&self) -> Mark {
        if self.stale() || (self.exited.is_some() && self.state != AgentState::Error) {
            return Mark::DashedRing;
        }
        match self.state {
            AgentState::Blocked => Mark::Diamond,
            AgentState::Working => Mark::Arc,
            AgentState::Done if !self.seen => Mark::Check,
            AgentState::Error => Mark::Cross,
            _ => Mark::Ring,
        }
    }

    /// What the row is doing, without the host: the question, the task, "exited"; for a stale
    /// row the host's state ("offline").
    #[must_use]
    pub fn detail(&self) -> Option<String> {
        if self.stale() {
            return Some(self.link_note.unwrap_or("not connected").into());
        }
        if let Some(code) = self.exited
            && self.state != AgentState::Error
        {
            return Some(match code {
                Some(code) if code != 0 => format!("exit {code}"),
                _ => "exited".into(),
            });
        }
        // Spec 020: a task session without a status message shows its issue.
        if let Some(t) = &self.task
            && self.message.is_none()
            && !matches!(self.state, AgentState::Blocked | AgentState::Error)
        {
            return Some(format!("{} {}", t.key, t.title));
        }
        let message = self.message.clone();
        match self.state {
            AgentState::Blocked => message.or_else(|| {
                Some(
                    match self.kind {
                        Some(BlockedKind::Permission) => "Waiting for permission",
                        Some(BlockedKind::Auth) => "Needs sign-in",
                        _ => "Has a question",
                    }
                    .into(),
                )
            }),
            AgentState::Working => match (message, self.progress) {
                (Some(m), Some(p)) => Some(format!("{m} · {p}%")),
                (Some(m), None) => Some(m),
                (None, Some(p)) => Some(format!("Working · {p}%")),
                (None, None) => None,
            },
            AgentState::Done => message.or_else(|| Some("Finished".into())),
            AgentState::Error => {
                let code = self.exited.flatten().map(|c| format!("exit {c}"));
                match (code, message) {
                    (Some(c), Some(m)) => Some(format!("{c} · {m}")),
                    (c, m) => m.or(c).or_else(|| Some("Error".into())),
                }
            }
            AgentState::Idle | AgentState::Unknown => message.or(self.note.map(str::to_owned)),
        }
    }

    /// "from ORIGIN" for a session started from another host.
    #[must_use]
    pub fn from_origin(&self) -> Option<String> {
        self.origin.as_ref().map(|o| format!("from {o}"))
    }

    /// Second line: host label, then the detail, then "from ORIGIN".
    #[must_use]
    pub fn second_line(&self) -> String {
        let mut parts = vec![self.host_label.clone()];
        parts.extend(self.detail());
        parts.extend(self.from_origin());
        parts.join(" · ")
    }

    /// "agent · project" (palette, tabs), or the agent alone.
    #[must_use]
    pub fn title(&self) -> String {
        if self.project.is_empty() {
            self.agent.clone()
        } else {
            format!("{} · {}", self.agent, self.project)
        }
    }

    /// The session's name, else its title (notifications).
    #[must_use]
    pub fn display_name(&self) -> String {
        if self.name.is_empty() || self.name.parse::<u64>().is_ok() {
            self.title()
        } else {
            self.name.clone()
        }
    }

    /// Right-aligned age: "now", "4m", "2h", "1d".
    #[must_use]
    pub fn age(&self, now_ms: u64) -> String {
        format_age(now_ms.saturating_sub(self.changed_ms))
    }

    /// Recency weight in 0..=1 (1 = fresh); needs-you and done rows never dim, stale and exited
    /// rows sit on the floor.
    #[must_use]
    pub fn recency(&self, now_ms: u64) -> f64 {
        if self.stale() || (self.exited.is_some() && self.state != AgentState::Error) {
            return 0.0;
        }
        if matches!(self.group(), Group::NeedsYou | Group::Done) {
            return 1.0;
        }
        recency(now_ms.saturating_sub(self.changed_ms))
    }
}

/// "now" under a minute, then minutes, hours, days.
#[must_use]
pub fn format_age(age_ms: u64) -> String {
    let minutes = age_ms / 60_000;
    match minutes {
        0 => "now".into(),
        1..=59 => format!("{minutes}m"),
        60..=1439 => format!("{}h", minutes / 60),
        _ => format!("{}d", minutes / 1440),
    }
}

const FRESH_MS: f64 = 5.0 * 60_000.0;
const FADED_MS: f64 = 24.0 * 3_600_000.0;

/// Brightness is recency (research R8): 1 up to 5 minutes, falling logarithmically to 0 at 24 h.
#[must_use]
pub fn recency(age_ms: u64) -> f64 {
    // Ages are far below 2^52 ms.
    #[allow(clippy::cast_precision_loss)]
    let age = age_ms as f64;
    if age <= FRESH_MS {
        return 1.0;
    }
    (1.0 - (age / FRESH_MS).ln() / (FADED_MS / FRESH_MS).ln()).clamp(0.0, 1.0)
}

/// The name colour for a recency weight: between `floor` (0) and `text` (1).
#[must_use]
pub fn recency_color(text: Rgb, floor: Rgb, weight: f64) -> Rgb {
    lerp_oklab(floor, text, weight.clamp(0.0, 1.0))
}

/// The state of a host as the desktop shows it (data-model `HostState`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum HostState {
    /// Listed, not watched.
    #[default]
    Idle,
    /// First attempt of a watch, or after "Sign in"/"Retry now".
    Connecting,
    Connected,
    /// The connection dropped after it existed this run; next attempt at `next_at_ms`.
    Reconnecting {
        attempt: u32,
        next_at_ms: u64,
    },
    /// Unreachable and never connected this run.
    Offline {
        attempt: u32,
        next_at_ms: u64,
    },
    /// Stopped until the owner signs in ("Sign in").
    SignIn {
        kind: SignInKind,
        fix: String,
    },
    /// `next_at_ms: None` = fatal, waits for the owner.
    Error {
        message: String,
        fix: String,
        next_at_ms: Option<u64>,
    },
}

/// The host mark (research R17); connected and idle hosts have none.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HostMark {
    /// Connecting / reconnecting: the tracking arc.
    Arc,
    /// Offline: the faint dashed ring.
    DashedRing,
    /// Sign-in needed: hollow ring and the key icon.
    SignIn,
    /// Error: × in the error colour.
    Cross,
}

/// The host problems the status line counts, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum HostProblem {
    Offline,
    Reconnecting,
    SignIn,
    Error,
}

impl HostProblem {
    pub const ALL: [HostProblem; 4] = [
        HostProblem::Offline,
        HostProblem::Reconnecting,
        HostProblem::SignIn,
        HostProblem::Error,
    ];

    /// "1 offline", "2 sign-in needed", "2 errors".
    #[must_use]
    pub fn count_text(self, n: usize) -> String {
        let label = match self {
            HostProblem::Offline => "offline",
            HostProblem::Reconnecting => "reconnecting",
            HostProblem::SignIn => "sign-in needed",
            HostProblem::Error if n == 1 => "error",
            HostProblem::Error => "errors",
        };
        format!("{n} {label}")
    }
}

/// "40 s" under a minute, else "1:20" (contracts/hosts.md "States shown").
#[must_use]
pub fn next_try(remaining_ms: u64) -> String {
    let s = remaining_ms.div_ceil(1000);
    if s < 60 {
        format!("{s} s")
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl HostState {
    /// The state a client connection is in. `Reconnecting` only exists after a connection, so
    /// it is never `Offline`; a stopped supervisor is a fatal error waiting for the owner.
    #[must_use]
    pub fn from_connection(state: &ConnectionState, host: &HostAddress, now_ms: u64) -> Self {
        match state {
            ConnectionState::Connecting => Self::Connecting,
            ConnectionState::Connected => Self::Connected,
            ConnectionState::Reconnecting {
                attempt, next_in, ..
            } => Self::Reconnecting {
                attempt: *attempt,
                next_at_ms: now_ms.saturating_add(duration_ms(*next_in)),
            },
            ConnectionState::SignIn { kind, problem } => Self::SignIn {
                kind: *kind,
                fix: problem.fix.clone(),
            },
            ConnectionState::Disconnected { error } => {
                let problem = divider_client::problem(host, &Error::Ssh(error.clone()));
                Self::Error {
                    message: problem.message,
                    fix: problem.fix,
                    next_at_ms: None,
                }
            }
        }
    }

    /// The state after a failed attempt classified as `problem`; `next_at_ms` is the next
    /// automatic attempt (`None` when the problem is fatal).
    #[must_use]
    pub fn from_problem(
        problem: &Problem,
        connected_before: bool,
        attempt: u32,
        next_at_ms: Option<u64>,
    ) -> Self {
        match problem.class {
            ProblemClass::SignIn => Self::SignIn {
                kind: problem.kind.unwrap_or(SignInKind::Password),
                fix: problem.fix.clone(),
            },
            ProblemClass::Offline => {
                let next_at_ms = next_at_ms.unwrap_or_default();
                if connected_before {
                    Self::Reconnecting {
                        attempt,
                        next_at_ms,
                    }
                } else {
                    Self::Offline {
                        attempt,
                        next_at_ms,
                    }
                }
            }
            ProblemClass::Error => Self::Error {
                message: problem.message.clone(),
                fix: problem.fix.clone(),
                next_at_ms,
            },
        }
    }

    #[must_use]
    pub fn is_connected(&self) -> bool {
        *self == Self::Connected
    }

    /// The desktop label (contracts/hosts.md "States shown"); `None` for idle and connected.
    #[must_use]
    pub fn label(&self, now_ms: u64) -> Option<String> {
        let wait = |at: u64| next_try(at.saturating_sub(now_ms));
        match self {
            Self::Idle | Self::Connected => None,
            Self::Connecting => Some("Connecting…".into()),
            Self::Reconnecting { next_at_ms, .. } if *next_at_ms > now_ms => {
                Some(format!("Reconnecting · next try in {}", wait(*next_at_ms)))
            }
            Self::Reconnecting { .. } => Some("Reconnecting…".into()),
            Self::Offline { next_at_ms, .. } if *next_at_ms > now_ms => {
                Some(format!("Offline · next try in {}", wait(*next_at_ms)))
            }
            Self::Offline { .. } => Some("Offline · trying now".into()),
            Self::SignIn { kind, .. } => Some(format!("Sign in needed ({})", kind.label())),
            Self::Error { message, .. } => Some(message.clone()),
        }
    }

    /// The label is drawn in the text colour (sign-in needed asks for the owner); every other
    /// label is muted.
    #[must_use]
    pub fn label_is_text(&self) -> bool {
        matches!(self, Self::SignIn { .. })
    }

    /// The name is drawn at the recency floor (a host that is not connected).
    #[must_use]
    pub fn name_dimmed(&self) -> bool {
        matches!(self, Self::Idle | Self::Offline { .. })
    }

    #[must_use]
    pub fn mark(&self) -> Option<HostMark> {
        match self {
            Self::Idle | Self::Connected => None,
            Self::Connecting | Self::Reconnecting { .. } => Some(HostMark::Arc),
            Self::Offline { .. } => Some(HostMark::DashedRing),
            Self::SignIn { .. } => Some(HostMark::SignIn),
            Self::Error { .. } => Some(HostMark::Cross),
        }
    }

    #[must_use]
    pub fn problem(&self) -> Option<HostProblem> {
        match self {
            Self::Offline { .. } => Some(HostProblem::Offline),
            Self::Reconnecting { .. } => Some(HostProblem::Reconnecting),
            Self::SignIn { .. } => Some(HostProblem::SignIn),
            Self::Error { .. } => Some(HostProblem::Error),
            Self::Idle | Self::Connecting | Self::Connected => None,
        }
    }

    /// The command that shows or fixes the problem ("Copy fix").
    #[must_use]
    pub fn fix(&self) -> Option<&str> {
        match self {
            Self::SignIn { fix, .. } | Self::Error { fix, .. } => Some(fix),
            _ => None,
        }
    }

    /// The next automatic attempt, while one is scheduled.
    #[must_use]
    pub fn next_at_ms(&self) -> Option<u64> {
        match self {
            Self::Reconnecting { next_at_ms, .. } | Self::Offline { next_at_ms, .. } => {
                Some(*next_at_ms)
            }
            Self::Error { next_at_ms, .. } => *next_at_ms,
            _ => None,
        }
    }

    /// Line 2 of a stale row of this host; `None` while connected.
    fn row_note(&self) -> Option<&'static str> {
        match self {
            Self::Connected => None,
            Self::Idle => Some("not connected"),
            Self::Connecting => Some("connecting"),
            Self::Reconnecting { .. } => Some("reconnecting"),
            Self::Offline { .. } => Some("offline"),
            Self::SignIn { .. } => Some("sign in needed"),
            Self::Error { .. } => Some("error"),
        }
    }
}

fn duration_ms(d: std::time::Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Counts for the status line and the badge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub needs_you: usize,
    pub working: usize,
    pub done: usize,
    pub idle: usize,
    pub sessions: usize,
    pub hosts: usize,
}

/// What the roster knows of a watched host.
#[derive(Clone, Debug, PartialEq)]
struct Watched {
    label: String,
    state: HostState,
    /// The host daemon's lineage (spec 009) once connected; empty before or from protocol 1.
    lineage: String,
    /// A session list arrived since the watch started.
    listed: bool,
}

/// All rows, by key, plus the watched hosts' states.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Roster {
    rows: BTreeMap<RowKey, Row>,
    hosts: BTreeMap<String, Watched>,
    /// Usage of every watched host, merged across hosts (spec 014).
    pub usage: UsageBoard,
}

/// Agents whose sessions carry usage (spec 014).
const USAGE_AGENTS: [&str; 4] = ["claude", "codex", "omp", "gemini"];

/// One account line of the Limits block (data-model.md AccountChip).
#[derive(Clone, Debug, PartialEq)]
pub struct AccountChip {
    /// The label without the masked account name ("Claude Max 20x").
    pub label: String,
    /// Shortest unscoped window, then the weekly unscoped one (≤ 2).
    pub windows: Vec<ChipWindow>,
    /// `12m ago` when the shown readings are stale.
    pub stale_text: Option<String>,
    pub tooltip: Vec<String>,
    /// What a screen reader says.
    pub spoken: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChipWindow {
    /// `5h`, `wk`.
    pub label: String,
    /// `62%`; `None` after the window's reset.
    pub percent: Option<String>,
    /// Used share 0–1 for the meter; `None` after the reset.
    pub meter: Option<f32>,
    /// `↻ 1h14`, `↻ Thu`, `↻ Dec 12`.
    pub reset_text: Option<String>,
}

/// A session row's usage text and its tooltip (data-model.md Row.usage).
#[derive(Clone, Debug, PartialEq)]
pub struct RowUsage {
    /// `41k · ≈$1.20*`, `41k · ≈$1.20`, `41k · no price`.
    pub text: String,
    pub tooltip: Vec<String>,
}

fn source_text(s: UsageSource) -> &'static str {
    match s {
        UsageSource::ClaudeStatusline => "Claude Code status line",
        UsageSource::CodexRollout => "Codex session",
        UsageSource::CodexAppServer => "Codex app-server",
        UsageSource::Omp => "omp",
        UsageSource::OmpHistory => "omp's recorded reading",
    }
}

/// `↻ 1h14` under 24 h, `↻ Thu` under 7 days, else `↻ Dec 12`.
fn reset_text(now_ms: u64, resets_ms: u64) -> String {
    let left = resets_ms.saturating_sub(now_ms);
    if left < 24 * 3_600_000 {
        let c = usage_fmt::countdown(left);
        let c = match c.strip_suffix('m') {
            Some(h) if h.contains('h') => h.to_owned(),
            _ => c,
        };
        return format!("↻ {c}");
    }
    let day = usage_fmt::reset_in(now_ms, resets_ms);
    let short = if left < 7 * 86_400_000 {
        day.split(' ').next().unwrap_or(&day).to_owned()
    } else {
        day
    };
    format!("↻ {short}")
}

/// The chip of one merged account.
#[must_use]
pub fn account_chip(a: &MergedAccount) -> AccountChip {
    let unscoped = || a.windows.iter().filter(|w| w.window.scope.is_none());
    let mut shown: Vec<&MergedWindow> = unscoped()
        .min_by_key(|w| w.window.minutes)
        .into_iter()
        .collect();
    if let Some(wk) = unscoped().find(|w| w.window.minutes == 10080)
        && shown.first().is_none_or(|f| f.window.minutes != 10080)
    {
        shown.push(wk);
    }
    let now_of = |m: &MergedWindow| m.window.observed_ms + m.age_ms;
    let windows: Vec<ChipWindow> = shown
        .iter()
        .map(|m| ChipWindow {
            label: usage_fmt::window_label(m.window.minutes, None),
            percent: (!m.is_reset).then(|| format!("{}%", m.window.used_pct.round() as u32)),
            meter: (!m.is_reset).then(|| (m.window.used_pct / 100.0).clamp(0.0, 1.0)),
            reset_text: m
                .window
                .resets_ms
                .filter(|_| !m.is_reset)
                .map(|r| reset_text(now_of(m), r)),
        })
        .collect();
    let stale_text = shown
        .iter()
        .filter(|m| m.is_stale)
        .map(|m| m.age_ms)
        .min()
        .map(|age| format!("{} ago", usage_fmt::duration(age)));
    let tooltip = std::iter::once(a.label.clone())
        .chain(window_lines(a))
        .chain(std::iter::once(READINGS_NOTE.to_owned()))
        .collect();
    let label = a.label.split(" · ").next().unwrap_or(&a.label).to_owned();
    let spoken = std::iter::once(label.clone())
        .chain(windows.iter().map(|w| {
            let name = match w.label.as_str() {
                "5h" => "5 hours".to_owned(),
                "wk" => "week".to_owned(),
                l => l.to_owned(),
            };
            match (&w.percent, &w.reset_text) {
                (Some(p), Some(r)) => format!("{name} {p}, resets {}", r.trim_start_matches("↻ ")),
                (Some(p), None) => format!("{name} {p}"),
                _ => format!("{name} reset"),
            }
        }))
        .collect::<Vec<_>>()
        .join(", ");
    AccountChip {
        label,
        windows,
        stale_text,
        tooltip,
        spoken,
    }
}

/// The footer of the account tooltip and the usage overlay.
pub const READINGS_NOTE: &str = "Readings come from the agents; usage elsewhere (claude.ai, \
     other computers) appears after the next request.";

/// One line per window of `a`, scoped ones included, with the source and host of the reading.
fn window_lines(a: &MergedAccount) -> impl Iterator<Item = String> + '_ {
    a.windows.iter().map(|m| {
        let w = &m.window;
        let now = w.observed_ms + m.age_ms;
        let label = usage_fmt::window_label(w.minutes, w.scope.as_deref());
        let used = if m.is_reset {
            "reset since the reading".to_owned()
        } else {
            format!("{} % used", w.used_pct.round() as u32)
        };
        let resets = match w.resets_ms {
            Some(r) if !m.is_reset => format!(
                " · resets {} (in {})",
                crate::updater::clock(r),
                usage_fmt::reset_in(now, r)
            ),
            _ => String::new(),
        };
        format!(
            "{label} · {used}{resets} · from {} on {} · {} ago",
            source_text(w.source),
            crate::remote::host_label(&m.host),
            usage_fmt::duration(m.age_ms)
        )
    })
}

/// The "Show usage" overlay (contracts/ui.md "Palette"): what `divider usage` prints, for every
/// watched host.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UsageOverview {
    pub accounts: Vec<OverviewAccount>,
    pub sessions: Vec<OverviewSession>,
    /// Some session amount is an API-price estimate (`*`).
    pub legend: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OverviewAccount {
    /// The full label with plan and masked account name.
    pub label: String,
    /// One line per window with the host of the reading.
    pub windows: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OverviewSession {
    /// `name · host`.
    pub title: String,
    /// `claude · claude-opus-5-5`.
    pub detail: String,
    /// `41k · ≈$1.20*`.
    pub usage: String,
}

/// What one Limits line shows at `width_px` (contracts/ui.md truncation order: the resets go
/// first, then the second window; the label is ellipsised last).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChipLayout {
    pub resets: bool,
    pub second: bool,
}

/// Width of 12 px UI text per character, px (a conservative Geist estimate).
const CHAR_PX: f32 = 6.6;
const METER_PX: f32 = 24.0;
const GAP_PX: f32 = 6.0;
/// The label keeps at least this many characters before windows are dropped.
const LABEL_MIN_CHARS: usize = 8;

#[must_use]
pub fn chip_layout(chip: &AccountChip, width_px: f32) -> ChipLayout {
    let text = |s: &str| s.chars().count() as f32 * CHAR_PX + GAP_PX;
    let window = |w: &ChipWindow, reset: bool| {
        let mut px = text(&w.label);
        match &w.percent {
            Some(p) => px += text(p) + METER_PX + GAP_PX,
            None => px += text("reset"),
        }
        if reset && let Some(r) = &w.reset_text {
            px += text(r);
        }
        px
    };
    let label = text(&chip.label.chars().take(LABEL_MIN_CHARS).collect::<String>())
        + chip
            .stale_text
            .as_deref()
            .map_or(0.0, |s| text(s) + text("·"));
    let total = |resets: bool, second: bool| {
        label
            + chip
                .windows
                .iter()
                .take(if second { 2 } else { 1 })
                .map(|w| window(w, resets))
                .sum::<f32>()
    };
    for (resets, second) in [(true, true), (false, true), (false, false)] {
        if total(resets, second) <= width_px {
            return ChipLayout { resets, second };
        }
    }
    ChipLayout {
        resets: false,
        second: false,
    }
}

/// The usage text of a session row and its tooltip.
#[must_use]
pub fn row_usage(u: &SessionUsage) -> RowUsage {
    let t = &u.tokens;
    let mut tooltip = vec![format!(
        "Input {} · Output {} · Cache write {} · Cache read {}",
        usage_fmt::tokens(t.input),
        usage_fmt::tokens(t.output),
        usage_fmt::tokens(t.cache_write),
        usage_fmt::tokens(t.cache_read)
    )];
    if let Some(m) = &u.model {
        tooltip.push(format!("Model {m}"));
    }
    let api_price = u.billing != Billing::Api;
    tooltip.push(match (u.cost_usd, u.cost_source) {
        (Some(c), CostSource::Agent) if api_price => format!(
            "{} — the agent's own estimate at API list price; not a bill on a subscription",
            usage_fmt::dollars(c)
        ),
        (Some(c), CostSource::Table) if api_price => format!(
            "{} — estimated from the price table at API list price",
            usage_fmt::dollars(c)
        ),
        (Some(c), _) => format!("{} — estimate", usage_fmt::dollars(c)),
        (None, _) => format!(
            "No price known for model {}",
            u.no_price_model.as_deref().unwrap_or("unknown")
        ),
    });
    RowUsage {
        text: usage_fmt::session(u),
        tooltip,
    }
}

impl Roster {
    /// A roster holding `rows` (the demo).
    #[must_use]
    pub fn from_rows(rows: impl IntoIterator<Item = Row>) -> Self {
        let mut roster = Self::default();
        for row in rows {
            roster
                .hosts
                .entry(row.host.clone())
                .or_insert_with(|| Watched {
                    label: row.host_label.clone(),
                    state: HostState::Connected,
                    lineage: String::new(),
                    listed: true,
                });
            roster.rows.insert(row.key.clone(), row);
        }
        roster
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    #[must_use]
    pub fn get(&self, key: &RowKey) -> Option<&Row> {
        self.rows.get(key)
    }

    /// Starts tracking `host` (shown in the status line before its first list arrives).
    pub fn watch(&mut self, host: &str, label: &str) {
        self.hosts
            .entry(host.to_owned())
            .or_insert_with(|| Watched {
                label: label.to_owned(),
                state: HostState::Connecting,
                lineage: String::new(),
                listed: false,
            });
    }

    #[must_use]
    pub fn watches(&self, host: &str) -> bool {
        self.hosts.contains_key(host)
    }

    /// `host`'s state; `Idle` when it is not watched.
    #[must_use]
    pub fn host_state(&self, host: &str) -> HostState {
        self.hosts
            .get(host)
            .map_or(HostState::Idle, |w| w.state.clone())
    }

    /// Watched hosts: (address, label, state).
    #[must_use]
    pub fn hosts(&self) -> Vec<(String, String, HostState)> {
        self.hosts
            .iter()
            .map(|(host, w)| (host.clone(), w.label.clone(), w.state.clone()))
            .collect()
    }

    /// A session list of `host` arrived since it was watched.
    #[must_use]
    pub fn listed(&self, host: &str) -> bool {
        self.hosts.get(host).is_some_and(|w| w.listed)
    }

    /// Sets `host`'s state; its rows go stale or live with it.
    pub fn set_state(&mut self, host: &str, state: HostState) {
        let Some(entry) = self.hosts.get_mut(host) else {
            return;
        };
        let note = state.row_note();
        entry.state = state;
        for row in self.rows.values_mut().filter(|r| r.host == host) {
            row.link_note = if row.cached {
                note.or(Some("connecting"))
            } else {
                note
            };
        }
    }

    pub fn set_lineage(&mut self, host: &str, lineage: &str) {
        if let Some(entry) = self.hosts.get_mut(host) {
            lineage.clone_into(&mut entry.lineage);
        }
    }

    /// Shows `sessions` from `hosts.json` for a watched `host` that has no rows yet.
    pub fn apply_cached(&mut self, host: &str, sessions: &[CachedSession]) {
        let Some(entry) = self.hosts.get(host) else {
            return;
        };
        if self.rows.values().any(|r| r.host == host) {
            return;
        }
        let note = entry.state.row_note().or(Some("connecting"));
        for session in sessions {
            let mut row = Row::from_cached(host, &entry.label, session);
            row.link_note = note;
            self.rows.insert(row.key.clone(), row);
        }
    }

    /// Replaces `host`'s rows (cached ones included) with `sessions`, keeping fresher status
    /// already held.
    pub fn apply_sessions(&mut self, host: &str, sessions: &[SessionInfo]) {
        let (label, note) = match self.hosts.get_mut(host) {
            Some(entry) => {
                entry.listed = true;
                (entry.label.clone(), entry.state.row_note())
            }
            None => (crate::remote::host_label(host), None),
        };
        let mut fresh: BTreeMap<RowKey, Row> = sessions
            .iter()
            .map(|s| {
                let mut row = Row::from_session(host, &label, s);
                row.link_note = note;
                (row.key.clone(), row)
            })
            .collect();
        for (key, row) in &mut fresh {
            if let Some(old) = self.rows.get(key)
                && old.status_ms > row.status_ms
            {
                row.state = old.state;
                row.seen = old.seen;
                row.kind = old.kind;
                row.message.clone_from(&old.message);
                row.progress = old.progress;
                row.status_ms = old.status_ms;
                row.changed_ms = row.changed_ms.max(old.changed_ms);
            }
        }
        self.rows
            .retain(|key, _| !matches!(key, RowKey::Session { host: h, .. } if h == host));
        self.rows.append(&mut fresh);
    }

    /// Applies a status feed event from `host`.
    pub fn apply_status(&mut self, host: &str, event: &StatusEvent) {
        let mut apply = |id: u64, status: &SessionStatus| {
            let key = RowKey::Session {
                host: host.to_owned(),
                id,
            };
            if let Some(row) = self.rows.get_mut(&key) {
                row.apply_status(status);
            }
        };
        match event {
            StatusEvent::Snapshot(entries) => {
                for (id, status) in entries {
                    apply(*id, status);
                }
            }
            StatusEvent::Changed { session, status } => apply(*session, status),
            StatusEvent::Removed { session } => {
                self.rows.remove(&RowKey::Session {
                    host: host.to_owned(),
                    id: *session,
                });
                self.usage.remove_session(host, *session);
            }
            StatusEvent::Usage(u) => self.usage.apply(host, u),
        }
    }

    /// The owner forgot `host`: its usage goes too (offline hosts keep theirs).
    pub fn forget_usage(&mut self, host: &str) {
        self.usage.forget(host);
    }

    /// The Limits block: one chip per merged account with a window.
    #[must_use]
    pub fn account_chips(&self) -> Vec<AccountChip> {
        self.usage.accounts().iter().map(account_chip).collect()
    }

    /// A session row's usage text; `None` for rows that need the owner, panes and shells.
    #[must_use]
    pub fn row_usage(&self, row: &Row) -> Option<RowUsage> {
        let RowKey::Session { host, id } = &row.key else {
            return None;
        };
        if row.group() == Group::NeedsYou || !USAGE_AGENTS.contains(&row.agent.as_str()) {
            return None;
        }
        self.usage.session(host, *id).map(row_usage)
    }

    /// Some visible row shows an API-price estimate (`*`): the Limits block shows its legend.
    #[must_use]
    pub fn usage_legend(&self) -> bool {
        self.rows
            .values()
            .any(|r| self.row_usage(r).is_some_and(|u| u.text.ends_with('*')))
    }

    /// The "Show usage" overlay: every merged account and every session with usage.
    #[must_use]
    pub fn usage_overview(&self) -> UsageOverview {
        let accounts = self
            .usage
            .accounts()
            .iter()
            .map(|a| OverviewAccount {
                label: a.label.clone(),
                windows: window_lines(a).collect(),
            })
            .collect();
        let mut legend = false;
        let sessions = self
            .usage
            .sessions()
            .map(|(host, u)| {
                legend |= usage_fmt::api_price_mark(u);
                let key = RowKey::Session {
                    host: host.to_owned(),
                    id: u.session,
                };
                let name = self
                    .rows
                    .get(&key)
                    .map_or_else(|| format!("session {}", u.session), |r| r.name.clone());
                OverviewSession {
                    title: format!("{name} · {}", crate::remote::host_label(host)),
                    detail: match &u.model {
                        Some(m) => format!("{} · {m}", u.agent),
                        None => u.agent.clone(),
                    },
                    usage: usage_fmt::session(u),
                }
            })
            .collect();
        UsageOverview {
            accounts,
            sessions,
            legend,
        }
    }

    /// Replaces the local-pane rows.
    pub fn set_panes(&mut self, panes: impl IntoIterator<Item = Row>) {
        self.rows.retain(|key, _| !matches!(key, RowKey::Pane(_)));
        for row in panes {
            self.rows.insert(row.key.clone(), row);
        }
    }

    /// The owner looked at `key`: a done row becomes seen (the demo; live rows learn it from
    /// the daemon).
    pub fn mark_seen(&mut self, key: &RowKey) {
        if let Some(row) = self.rows.get_mut(key)
            && row.state == AgentState::Done
        {
            row.seen = true;
        }
    }

    /// The session's recording state after `session.record` (the next list confirms it).
    pub fn set_record(&mut self, key: &RowKey, record: bool) {
        if let Some(row) = self.rows.get_mut(key) {
            row.record = record;
        }
    }

    /// A cross-host helper row is hidden when a watched host has the far daemon's lineage and
    /// lists the same id itself (research R16).
    fn shown_directly(&self, row: &Row) -> bool {
        let Some(remote) = &row.remote else {
            return false;
        };
        !remote.lineage.is_empty()
            && self.hosts.iter().any(|(host, w)| {
                w.lineage == remote.lineage
                    && self.rows.contains_key(&RowKey::Session {
                        host: host.clone(),
                        id: remote.id,
                    })
            })
    }

    /// Every row the owner sees (cross-host duplicates left out).
    fn visible(&self) -> impl Iterator<Item = &Row> {
        self.rows.values().filter(|r| !self.shown_directly(r))
    }

    fn sorted(&self) -> Vec<&Row> {
        let mut rows: Vec<&Row> = self.visible().collect();
        rows.sort_by(|a, b| {
            (a.group(), a.exited.is_some())
                .cmp(&(b.group(), b.exited.is_some()))
                .then(b.changed_ms.cmp(&a.changed_ms))
                .then(a.key.cmp(&b.key))
        });
        rows
    }

    /// Non-empty groups in display order, rows inside each most recent first.
    #[must_use]
    pub fn groups(&self) -> Vec<(Group, Vec<&Row>)> {
        let mut out: Vec<(Group, Vec<&Row>)> = Vec::new();
        for row in self.sorted() {
            match out.last_mut() {
                Some((group, rows)) if *group == row.group() => rows.push(row),
                _ => out.push((row.group(), vec![row])),
            }
        }
        out
    }

    /// Agents for the palette: needs you, working, done, idle.
    #[must_use]
    pub fn palette_order(&self) -> Vec<&Row> {
        self.sorted()
    }

    /// `host`'s rows in palette order (the attach picker).
    #[must_use]
    pub fn rows_on(&self, host: &str) -> Vec<&Row> {
        self.sorted()
            .into_iter()
            .filter(|r| r.host == host && matches!(r.key, RowKey::Session { .. }))
            .collect()
    }

    #[must_use]
    pub fn counts(&self) -> Counts {
        let mut counts = Counts {
            hosts: self.hosts.len(),
            ..Counts::default()
        };
        for row in self.visible() {
            counts.sessions += 1;
            match row.group() {
                Group::NeedsYou => counts.needs_you += 1,
                Group::Working => counts.working += 1,
                Group::Done => counts.done += 1,
                Group::Idle => counts.idle += 1,
            }
        }
        counts
    }

    /// Watched hosts per problem, non-zero only, in status-line order.
    #[must_use]
    pub fn host_problems(&self) -> Vec<(HostProblem, usize)> {
        HostProblem::ALL
            .into_iter()
            .map(|p| {
                let n = self
                    .hosts
                    .values()
                    .filter(|w| w.state.problem() == Some(p))
                    .count();
                (p, n)
            })
            .filter(|(_, n)| *n > 0)
            .collect()
    }

    /// Window title (the taskbar badge, research R12).
    #[must_use]
    pub fn window_title(&self) -> String {
        match self.counts().needs_you {
            0 => "Divider".into(),
            n => format!("({n}) Divider — {n} need you"),
        }
    }

    /// The host part of the status line: "5 hosts · 1 offline · 1 sign-in needed".
    #[must_use]
    pub fn host_summary(&self) -> String {
        let mut parts = vec![plural(self.hosts.len(), "host", "hosts")];
        parts.extend(
            self.host_problems()
                .into_iter()
                .map(|(p, n)| p.count_text(n)),
        );
        parts.join(" · ")
    }

    /// The session part of the status line: "30 sessions".
    #[must_use]
    pub fn session_summary(&self) -> String {
        plural(self.counts().sessions, "session", "sessions")
    }

    /// Left side of the status line: hosts, their problems, sessions.
    #[must_use]
    pub fn status_summary(&self) -> String {
        format!("{} · {}", self.host_summary(), self.session_summary())
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use divider_client::SessionStatus;

    use super::*;

    fn session(id: u64, cwd: &str, state: AgentState, changed_ms: u64) -> SessionInfo {
        SessionInfo {
            id,
            name: String::new(),
            command: vec!["/usr/bin/claude".into()],
            cwd: cwd.into(),
            cols: 80,
            rows: 24,
            state: SessionState::Running,
            exit_code: None,
            created_ms: 0,
            last_activity_ms: changed_ms,
            attached: 0,
            seq: 0,
            status: SessionStatus {
                state,
                changed_ms,
                ..SessionStatus::default()
            },
            parent: None,
            outlive: false,
            project: String::new(),
            instance: None,
            keys: Vec::new(),
            remote: None,
            origin: None,
            last_input_ms: 0,
            record: true,
            task: None,
        }
    }

    fn status(state: AgentState, changed_ms: u64) -> SessionStatus {
        SessionStatus {
            state,
            changed_ms,
            ..SessionStatus::default()
        }
    }

    fn cached(id: u64, name: &str, at: u64) -> CachedSession {
        CachedSession {
            id,
            name: name.into(),
            agent: Some("claude".into()),
            project: "api".into(),
            cwd: "/srv/api".into(),
            last_activity_ms: at,
        }
    }

    #[test]
    fn groups_follow_state_and_order_by_recency() {
        let mut roster = Roster::default();
        roster.watch("vps", "vps");
        roster.set_state("vps", HostState::Connected);
        roster.apply_sessions(
            "vps",
            &[
                session(1, "/srv/api", AgentState::Working, 100),
                session(2, "/srv/docs", AgentState::Blocked, 50),
                session(3, "/srv/web", AgentState::Blocked, 90),
                session(4, "/srv/rel", AgentState::Done, 10),
                session(5, "/srv/old", AgentState::Idle, 70),
                session(6, "/srv/err", AgentState::Error, 60),
            ],
        );
        let groups = roster.groups();
        let names: Vec<(Group, Vec<String>)> = groups
            .iter()
            .map(|(g, rows)| (*g, rows.iter().map(|r| r.project.clone()).collect()))
            .collect();
        assert_eq!(
            names,
            vec![
                (Group::NeedsYou, vec!["web".into(), "docs".into()]),
                (Group::Working, vec!["api".into()]),
                (Group::Done, vec!["rel".into()]),
                (Group::Idle, vec!["old".into(), "err".into()]),
            ]
        );
        let counts = roster.counts();
        assert_eq!((counts.needs_you, counts.working, counts.done), (2, 1, 1));
        assert_eq!((counts.idle, counts.sessions, counts.hosts), (2, 6, 1));
    }

    #[test]
    fn exited_rows_go_last_with_a_dashed_ring() {
        let mut exited = session(7, "/x/spike", AgentState::Idle, 999);
        exited.state = SessionState::Exited;
        let row = Row::from_session("b", "b", &exited);
        assert_eq!(row.mark(), Mark::DashedRing);
        assert_eq!(row.second_line(), "b · exited");
        assert_eq!(row.recency(1_000), 0.0);
        let mut roster = Roster::default();
        roster.apply_sessions("b", &[exited, session(8, "/x/a", AgentState::Idle, 1)]);
        let idle = &roster.groups()[0].1;
        assert_eq!(idle.last().unwrap().project, "spike");
    }

    #[test]
    fn marks_differ_by_shape_for_every_state() {
        let mark = |state, seen| {
            let mut row = Row::from_session("h", "h", &session(1, "/p", state, 1));
            row.seen = seen;
            row.mark()
        };
        assert_eq!(mark(AgentState::Blocked, false), Mark::Diamond);
        assert_eq!(mark(AgentState::Working, false), Mark::Arc);
        assert_eq!(mark(AgentState::Done, false), Mark::Check);
        assert_eq!(mark(AgentState::Done, true), Mark::Ring);
        assert_eq!(mark(AgentState::Error, false), Mark::Cross);
        assert_eq!(mark(AgentState::Idle, false), Mark::Ring);
        assert_eq!(mark(AgentState::Unknown, false), Mark::Ring);
    }

    #[test]
    fn status_events_update_rows_and_stale_status_is_ignored() {
        let mut roster = Roster::default();
        roster.apply_sessions("vps", &[session(1, "/srv/api", AgentState::Working, 100)]);
        let key = RowKey::Session {
            host: "vps".into(),
            id: 1,
        };
        roster.apply_status(
            "vps",
            &StatusEvent::Changed {
                session: 1,
                status: SessionStatus {
                    message: Some("Allow cargo test?".into()),
                    ..status(AgentState::Blocked, 200)
                },
            },
        );
        assert_eq!(roster.get(&key).unwrap().group(), Group::NeedsYou);
        // A list fetched before the change must not undo it.
        roster.apply_sessions("vps", &[session(1, "/srv/api", AgentState::Working, 100)]);
        let row = roster.get(&key).unwrap();
        assert_eq!(row.group(), Group::NeedsYou);
        assert_eq!(row.second_line(), "vps · Allow cargo test?");
        roster.apply_status(
            "vps",
            &StatusEvent::Snapshot(vec![(1, status(AgentState::Idle, 300))]),
        );
        assert_eq!(roster.get(&key).unwrap().group(), Group::Idle);
        roster.apply_status("vps", &StatusEvent::Removed { session: 1 });
        assert!(roster.is_empty());
    }

    #[test]
    fn row_text_names_agent_project_and_detail() {
        let mut s = session(1, "/home/me/code/api-server", AgentState::Working, 0);
        s.status.message = Some("Running cargo test".into());
        s.status.progress = Some(46);
        let row = Row::from_session("local", "This computer", &s);
        assert_eq!(row.agent, "claude");
        assert_eq!(row.title(), "claude · api-server");
        assert_eq!(
            row.second_line(),
            "This computer · Running cargo test · 46%"
        );
        s.status.agent = Some("omp".into());
        assert_eq!(Row::from_session("l", "l", &s).agent, "omp");
        s.command.clear();
        s.status.agent = None;
        assert_eq!(Row::from_session("l", "l", &s).agent, "shell");
        s.name = "deploy".into();
        assert_eq!(Row::from_session("l", "l", &s).agent, "deploy");

        let mut blocked = session(2, "/p", AgentState::Blocked, 0);
        blocked.status.kind = Some(BlockedKind::Permission);
        assert_eq!(
            Row::from_session("v", "v", &blocked).second_line(),
            "v · Waiting for permission"
        );
        let mut error = session(3, "/p", AgentState::Error, 0);
        error.state = SessionState::Exited;
        error.exit_code = Some(1);
        error.status.message = Some("deploy.sh failed".into());
        let row = Row::from_session("vps", "vps", &error);
        assert_eq!(row.mark(), Mark::Cross);
        assert_eq!(row.second_line(), "vps · exit 1 · deploy.sh failed");
        let done = Row::from_session("v", "v", &session(4, "/p", AgentState::Done, 0));
        assert_eq!(done.second_line(), "v · Finished");
        let pane = Row::for_pane(9, "trace.log", "replay", 0);
        assert_eq!(pane.second_line(), "This computer · replay");
        assert_eq!(pane.group(), Group::Idle);
    }

    #[test]
    fn projects_are_basenames_and_home_is_a_tilde() {
        assert_eq!(project_of("/home/me/code/api/"), "api");
        assert_eq!(project_of("/home/me"), "~");
        assert_eq!(project_of("/root"), "~");
        assert_eq!(project_of("/Users/me"), "~");
        assert_eq!(project_of(r"C:\Users\me"), "~");
        assert_eq!(project_of(r"C:\Users\me\src\web"), "web");
        assert_eq!(project_of(""), "~");
    }

    #[test]
    fn ages_are_short_and_right_alignable() {
        assert_eq!(format_age(0), "now");
        assert_eq!(format_age(59_999), "now");
        assert_eq!(format_age(4 * 60_000), "4m");
        assert_eq!(format_age(2 * 3_600_000 + 5), "2h");
        assert_eq!(format_age(26 * 3_600_000), "1d");
    }

    #[test]
    fn recency_dims_monotonically_and_spares_attention_rows() {
        assert_eq!(recency(0), 1.0);
        assert_eq!(recency(5 * 60_000), 1.0);
        assert_eq!(recency(48 * 3_600_000), 0.0);
        let mut last = 1.0;
        for minutes in [6, 10, 30, 60, 120, 600, 1439] {
            let w = recency(minutes * 60_000);
            assert!(w <= last && (0.0..=1.0).contains(&w), "{minutes}m");
            last = w;
        }
        let day = 25 * 3_600_000;
        let blocked = Row::from_session("h", "h", &session(1, "/p", AgentState::Blocked, 0));
        assert_eq!(blocked.recency(day), 1.0);
        let idle = Row::from_session("h", "h", &session(1, "/p", AgentState::Idle, 0));
        assert_eq!(idle.recency(day), 0.0);
        let text = Rgb(0xe8, 0xec, 0xf5);
        let floor = Rgb(0x80, 0x88, 0xa0);
        assert_eq!(recency_color(text, floor, 1.0), text);
        assert_eq!(recency_color(text, floor, 0.0), floor);
    }

    #[test]
    fn badge_summary_and_seen() {
        let mut roster = Roster::default();
        roster.watch("local", "This computer");
        roster.watch("vps", "vps");
        assert_eq!(roster.status_summary(), "2 hosts · 0 sessions");
        roster.set_state("local", HostState::Connected);
        roster.set_state("vps", HostState::Connected);
        roster.apply_sessions(
            "vps",
            &[
                session(1, "/a", AgentState::Blocked, 1),
                session(2, "/b", AgentState::Blocked, 2),
                session(3, "/c", AgentState::Done, 3),
            ],
        );
        assert_eq!(roster.window_title(), "(2) Divider — 2 need you");
        assert_eq!(roster.status_summary(), "2 hosts · 3 sessions");
        let done = RowKey::Session {
            host: "vps".into(),
            id: 3,
        };
        roster.mark_seen(&done);
        assert_eq!(roster.get(&done).unwrap().group(), Group::Idle);
        roster.set_panes([Row::for_pane(5, "trace.log", "replay", 0)]);
        assert_eq!(roster.counts().sessions, 4);
        roster.set_panes([]);
        assert_eq!(roster.counts().sessions, 3);
        assert_eq!(Roster::default().window_title(), "Divider");
    }

    #[test]
    fn host_problems_are_counted_for_the_status_line() {
        let mut roster = Roster::default();
        for host in ["local", "a", "b", "c", "d", "e"] {
            roster.watch(host, host);
        }
        roster.set_state("local", HostState::Connected);
        roster.set_state(
            "a",
            HostState::Offline {
                attempt: 1,
                next_at_ms: 9,
            },
        );
        roster.set_state(
            "b",
            HostState::SignIn {
                kind: SignInKind::Password,
                fix: "ssh b".into(),
            },
        );
        roster.set_state(
            "c",
            HostState::Reconnecting {
                attempt: 3,
                next_at_ms: 9,
            },
        );
        roster.set_state(
            "d",
            HostState::Error {
                message: "boom".into(),
                fix: "divider connect d".into(),
                next_at_ms: None,
            },
        );
        roster.set_state(
            "e",
            HostState::Error {
                message: "boom".into(),
                fix: "divider connect e".into(),
                next_at_ms: Some(5),
            },
        );
        assert_eq!(
            roster.host_summary(),
            "6 hosts · 1 offline · 1 reconnecting · 1 sign-in needed · 2 errors"
        );
        assert_eq!(roster.host_state("zzz"), HostState::Idle);
    }

    #[test]
    fn host_state_labels_marks_and_problems_follow_the_contract() {
        let now = 1_000_000;
        let reconnecting = HostState::Reconnecting {
            attempt: 3,
            next_at_ms: now + 40_000,
        };
        assert_eq!(
            reconnecting.label(now).unwrap(),
            "Reconnecting · next try in 40 s"
        );
        let offline = HostState::Offline {
            attempt: 7,
            next_at_ms: now + 80_000,
        };
        assert_eq!(offline.label(now).unwrap(), "Offline · next try in 1:20");
        assert_eq!(offline.label(now + 80_000).unwrap(), "Offline · trying now");
        let sign_in = HostState::SignIn {
            kind: SignInKind::Password,
            fix: "ssh vps".into(),
        };
        assert_eq!(sign_in.label(now).unwrap(), "Sign in needed (password)");
        assert!(sign_in.label_is_text());
        assert_eq!(sign_in.fix(), Some("ssh vps"));
        assert_eq!(HostState::Connecting.label(now).unwrap(), "Connecting…");
        assert_eq!(HostState::Connected.label(now), None);
        assert_eq!(HostState::Idle.label(now), None);
        assert!(HostState::Idle.name_dimmed());
        assert!(!HostState::Connected.name_dimmed());
        assert_eq!(HostState::Connected.mark(), None);
        assert_eq!(HostState::Connecting.mark(), Some(HostMark::Arc));
        assert_eq!(reconnecting.mark(), Some(HostMark::Arc));
        assert_eq!(offline.mark(), Some(HostMark::DashedRing));
        assert_eq!(sign_in.mark(), Some(HostMark::SignIn));
        let error = HostState::Error {
            message: "unsupported host platform".into(),
            fix: "ssh vps uname -sm".into(),
            next_at_ms: None,
        };
        assert_eq!(error.mark(), Some(HostMark::Cross));
        assert_eq!(error.label(now).unwrap(), "unsupported host platform");
        assert_eq!(error.next_at_ms(), None);
        assert_eq!(next_try(500), "1 s");
        assert_eq!(next_try(120_000), "2:00");
    }

    #[test]
    fn connection_states_and_problems_map_to_host_states() {
        let vps = HostAddress::Ssh("vps".into());
        let now = 10_000;
        assert_eq!(
            HostState::from_connection(&ConnectionState::Connected, &vps, now),
            HostState::Connected
        );
        let reconnecting = ConnectionState::Reconnecting {
            attempt: 2,
            error: "eof".into(),
            next_in: Duration::from_secs(1),
        };
        assert_eq!(
            HostState::from_connection(&reconnecting, &vps, now),
            HostState::Reconnecting {
                attempt: 2,
                next_at_ms: 11_000
            }
        );
        let problem = divider_client::problem(&vps, &Error::SignIn(SignInKind::Code));
        assert_eq!(
            HostState::from_connection(
                &ConnectionState::SignIn {
                    kind: SignInKind::Code,
                    problem: problem.clone()
                },
                &vps,
                now
            ),
            HostState::SignIn {
                kind: SignInKind::Code,
                fix: "ssh vps".into()
            }
        );
        let gone = HostState::from_connection(
            &ConnectionState::Disconnected {
                error: "ssh: REMOTE HOST IDENTIFICATION HAS CHANGED".into(),
            },
            &vps,
            now,
        );
        assert!(
            matches!(&gone, HostState::Error { fix, next_at_ms: None, .. } if fix.starts_with("ssh-keygen -R"))
        );
        // The same offline failure reads "offline" before any connection this run and
        // "reconnecting" after one.
        let timeout = divider_client::problem(
            &vps,
            &Error::Ssh("ssh: connect to host vps port 22: Connection timed out".into()),
        );
        assert_eq!(
            HostState::from_problem(&timeout, false, 1, Some(5)),
            HostState::Offline {
                attempt: 1,
                next_at_ms: 5
            }
        );
        assert_eq!(
            HostState::from_problem(&timeout, true, 1, Some(5)),
            HostState::Reconnecting {
                attempt: 1,
                next_at_ms: 5
            }
        );
        assert_eq!(
            HostState::from_problem(&problem, false, 1, None),
            HostState::SignIn {
                kind: SignInKind::Code,
                fix: "ssh vps".into()
            }
        );
    }

    #[test]
    fn cached_rows_show_while_the_host_is_not_connected_and_live_rows_replace_them() {
        let mut roster = Roster::default();
        roster.watch("vps", "vps");
        roster.apply_cached("vps", &[cached(4, "deploy", 50), cached(5, "", 90)]);
        roster.set_state(
            "vps",
            HostState::Offline {
                attempt: 1,
                next_at_ms: 0,
            },
        );
        let key = RowKey::Session {
            host: "vps".into(),
            id: 4,
        };
        let row = roster.get(&key).unwrap();
        assert!(row.cached && row.stale());
        assert_eq!(row.mark(), Mark::DashedRing);
        assert_eq!(row.group(), Group::Idle);
        assert_eq!(row.recency(60), 0.0);
        assert_eq!(row.second_line(), "vps · offline");
        assert_eq!(row.display_name(), "deploy");
        assert_eq!(roster.groups()[0].1.len(), 2);
        // A host with rows keeps them; cached rows never overwrite live ones.
        roster.apply_cached("vps", &[cached(9, "x", 1)]);
        assert_eq!(roster.counts().sessions, 2);
        roster.set_state("vps", HostState::Connected);
        assert_eq!(roster.get(&key).unwrap().second_line(), "vps · connecting");
        assert!(!roster.listed("vps"));
        roster.apply_sessions("vps", &[session(4, "/srv/api", AgentState::Blocked, 100)]);
        assert!(roster.listed("vps"));
        let live = roster.get(&key).unwrap();
        assert!(!live.stale());
        assert_eq!(live.group(), Group::NeedsYou);
        assert_eq!(roster.counts().sessions, 1);
    }

    #[test]
    fn rows_of_a_disconnected_host_go_stale_and_never_keep_their_last_mark() {
        let mut roster = Roster::default();
        roster.watch("vps", "vps");
        roster.set_state("vps", HostState::Connected);
        roster.apply_sessions("vps", &[session(1, "/srv/api", AgentState::Blocked, 10)]);
        assert_eq!(roster.window_title(), "(1) Divider — 1 need you");
        roster.set_state(
            "vps",
            HostState::Reconnecting {
                attempt: 1,
                next_at_ms: 0,
            },
        );
        let key = RowKey::Session {
            host: "vps".into(),
            id: 1,
        };
        let row = roster.get(&key).unwrap();
        assert_eq!(row.mark(), Mark::DashedRing);
        assert_eq!(row.group(), Group::Idle);
        assert_eq!(row.second_line(), "vps · reconnecting");
        assert_eq!(roster.window_title(), "Divider");
        roster.set_state(
            "vps",
            HostState::SignIn {
                kind: SignInKind::Key,
                fix: "ssh-copy-id vps".into(),
            },
        );
        assert_eq!(
            roster.get(&key).unwrap().second_line(),
            "vps · sign in needed"
        );
        roster.set_state("vps", HostState::Connected);
        assert_eq!(roster.get(&key).unwrap().mark(), Mark::Diamond);
    }

    #[test]
    fn cross_host_helpers_read_b_via_a_and_hide_behind_a_direct_row() {
        let mut helper = session(17, "/srv/train", AgentState::Working, 5);
        helper.remote = Some(RemoteRef {
            host: "gpu".into(),
            id: 3,
            lineage: "L-gpu".into(),
            reachable: true,
        });
        helper.origin = None;
        let mut roster = Roster::default();
        roster.watch("vps", "vps");
        roster.set_state("vps", HostState::Connected);
        roster.apply_sessions("vps", std::slice::from_ref(&helper));
        let via = RowKey::Session {
            host: "vps".into(),
            id: 17,
        };
        assert_eq!(roster.get(&via).unwrap().host_label, "gpu via vps");
        assert_eq!(roster.counts().sessions, 1);
        // The desktop watches gpu too, but it has another lineage: both rows stay.
        roster.watch("gpu", "gpu");
        roster.set_state("gpu", HostState::Connected);
        roster.set_lineage("gpu", "L-other");
        roster.apply_sessions("gpu", &[session(3, "/srv/train", AgentState::Working, 5)]);
        assert_eq!(roster.counts().sessions, 2);
        // Same lineage and the id is listed directly: one row.
        roster.set_lineage("gpu", "L-gpu");
        assert_eq!(roster.counts().sessions, 1);
        assert!(
            roster
                .palette_order()
                .iter()
                .all(|r| r.key != via && r.host == "gpu")
        );
        // gpu drops the session: the helper row through vps shows again.
        roster.apply_sessions("gpu", &[]);
        assert_eq!(roster.counts().sessions, 1);
        assert_eq!(roster.palette_order()[0].key, via);
    }

    #[test]
    fn sessions_started_from_another_host_say_so() {
        let mut s = session(2, "/srv/api", AgentState::Idle, 0);
        s.origin = Some("vps/7 claude".into());
        let row = Row::from_session("gpu", "gpu", &s);
        assert_eq!(row.second_line(), "gpu · from vps/7 claude");
        assert_eq!(row.from_origin().unwrap(), "from vps/7 claude");
    }

    const NOW: u64 = 1_796_111_251_023;

    fn window(
        minutes: u32,
        scope: Option<&str>,
        pct: f32,
        resets: u64,
        age_min: u64,
    ) -> divider_client::LimitWindow {
        divider_client::LimitWindow {
            minutes,
            scope: scope.map(str::to_owned),
            used_pct: pct,
            resets_ms: Some(resets),
            observed_ms: NOW - age_min * 60_000,
            source: UsageSource::ClaudeStatusline,
        }
    }

    fn usage(session: u64, cost: Option<f64>, billing: Billing) -> SessionUsage {
        SessionUsage {
            session,
            agent: "claude".into(),
            account: None,
            model: Some("claude-opus-5-5".into()),
            tokens: divider_client::Tokens {
                output: 41_000,
                ..Default::default()
            },
            cost_usd: cost,
            cost_source: CostSource::Agent,
            no_price_model: None,
            billing,
            observed_ms: NOW,
        }
    }

    fn usage_snapshot(
        windows: Vec<divider_client::LimitWindow>,
        sessions: Vec<SessionUsage>,
    ) -> StatusEvent {
        StatusEvent::Usage(divider_client::UsageEvent::Snapshot(
            divider_client::UsageSnapshot {
                now_ms: NOW,
                accounts: vec![divider_client::AccountUsage {
                    key: "ak_3f9c0a1b2c3d4e5f".into(),
                    provider: "anthropic".into(),
                    label: "Claude Max 20x · m…@d…".into(),
                    plan: Some("max_20x".into()),
                    billing: Billing::Subscription,
                    merge: divider_client::Merge::Global,
                    windows,
                    observed_ms: NOW,
                }],
                sessions,
            },
        ))
    }

    #[test]
    fn usage_reaches_the_limits_block_rows_and_overview() {
        let mut roster = Roster::default();
        let mut working = session(7, "/srv/api", AgentState::Working, NOW);
        working.name = "api".into();
        working.status.agent = Some("claude".into());
        let mut blocked = session(8, "/srv/web", AgentState::Blocked, NOW);
        blocked.status.agent = Some("claude".into());
        roster.apply_sessions("vps", &[working, blocked]);
        roster.apply_status(
            "vps",
            &usage_snapshot(
                vec![
                    window(300, None, 62.4, NOW + 74 * 60_000, 2),
                    window(10080, None, 40.0, NOW + 3 * 86_400_000, 2),
                    window(10080, Some("fable"), 10.0, NOW + 3 * 86_400_000, 2),
                ],
                vec![
                    usage(7, Some(1.2), Billing::Subscription),
                    usage(8, None, Billing::Api),
                ],
            ),
        );

        let chips = roster.account_chips();
        assert_eq!(chips.len(), 1);
        let chip = &chips[0];
        assert_eq!(chip.label, "Claude Max 20x");
        let labels: Vec<&str> = chip.windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, ["5h", "wk"], "scoped windows stay out of the line");
        assert_eq!(chip.windows[0].percent.as_deref(), Some("62%"));
        assert_eq!(chip.windows[0].reset_text.as_deref(), Some("↻ 1h14"));
        assert_eq!(chip.stale_text, None);
        assert_eq!(chip.tooltip.len(), 5, "label, three windows, footer");
        assert!(chip.tooltip[1].contains("from Claude Code status line on vps"));
        assert!(
            chip.spoken
                .starts_with("Claude Max 20x, 5 hours 62%, resets 1h14")
        );

        let row7 = roster
            .get(&RowKey::Session {
                host: "vps".into(),
                id: 7,
            })
            .unwrap();
        assert_eq!(roster.row_usage(row7).unwrap().text, "41k · ≈$1.20*");
        let row8 = roster
            .get(&RowKey::Session {
                host: "vps".into(),
                id: 8,
            })
            .unwrap();
        assert_eq!(
            roster.row_usage(row8),
            None,
            "needs-you rows carry no usage text"
        );
        assert!(roster.usage_legend());

        let overview = roster.usage_overview();
        assert_eq!(overview.accounts.len(), 1);
        assert_eq!(overview.accounts[0].label, "Claude Max 20x · m…@d…");
        assert_eq!(overview.accounts[0].windows.len(), 3);
        assert!(overview.accounts[0].windows[2].starts_with("wk fable · 10 % used"));
        assert!(overview.legend);
        let api = overview
            .sessions
            .iter()
            .find(|s| s.title == "api · vps")
            .unwrap();
        assert_eq!(api.detail, "claude · claude-opus-5-5");
        assert_eq!(api.usage, "41k · ≈$1.20*");
        assert_eq!(
            overview.sessions.len(),
            2,
            "the overlay lists needs-you sessions too"
        );

        roster.apply_status("vps", &StatusEvent::Removed { session: 7 });
        let overview = roster.usage_overview();
        assert_eq!(overview.sessions.len(), 1);
        assert!(
            !overview.legend,
            "the remaining session is billed by API key"
        );
        roster.forget_usage("vps");
        assert!(roster.account_chips().is_empty());
        assert_eq!(roster.usage_overview(), UsageOverview::default());
    }

    #[test]
    fn stale_and_reset_windows_say_so_and_narrow_lines_drop_resets_first() {
        let mut roster = Roster::default();
        roster.apply_status(
            "vps",
            &usage_snapshot(
                vec![
                    window(300, None, 80.0, NOW - 60_000, 12),
                    window(10080, None, 40.0, NOW + 3 * 86_400_000, 12),
                ],
                Vec::new(),
            ),
        );
        let chip = &roster.account_chips()[0];
        assert_eq!(
            chip.windows[0].percent, None,
            "a window past its reset shows no stale percent"
        );
        assert_eq!(chip.windows[0].meter, None);
        assert_eq!(chip.stale_text.as_deref(), Some("12m ago"));
        assert!(chip.tooltip[1].contains("reset since the reading"));

        let wide = chip_layout(chip, 400.0);
        assert_eq!(
            wide,
            ChipLayout {
                resets: true,
                second: true
            }
        );
        let narrower = chip_layout(chip, 150.0);
        assert!(!narrower.resets, "resets go before the second window");
        assert_eq!(
            chip_layout(chip, 40.0),
            ChipLayout {
                resets: false,
                second: false
            }
        );
    }

    #[test]
    fn task_sessions_show_their_issue_without_a_message() {
        let mut s = session(7, "/src/shop.worktrees/PROJ-12-fix", AgentState::Working, 5);
        s.task = Some(divider_client::task::TaskLink {
            id: "t1".into(),
            key: "PROJ-12".into(),
            title: "Fix login".into(),
            url: "https://acme.atlassian.net/browse/PROJ-12".into(),
        });
        let row = Row::from_session("vps", "vps", &s);
        assert_eq!(row.second_line(), "vps · PROJ-12 Fix login");
        // A status message wins.
        s.status.message = Some("Running tests".into());
        let row = Row::from_session("vps", "vps", &s);
        assert_eq!(row.second_line(), "vps · Running tests");
    }
}
