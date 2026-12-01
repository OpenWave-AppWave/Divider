//! The roster: every session on every watched host (plus local panes), grouped by who needs
//! the owner (data-model "Session row", research R7–R9).
//!
//! One model feeds the sidebar, the title-bar tabs, the command palette, the status line and the
//! window-title badge. Platform-independent and tested on the build host.

use std::collections::BTreeMap;

use divider_client::{
    AgentState, BlockedKind, HostAddress, KeyBadge, SessionInfo, SessionState, SessionStatus,
    StatusEvent,
};

use crate::palette::lerp_oklab;
use crate::terminal::frame::Rgb;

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
    /// What a person calls the host ("This computer", "Ubuntu (WSL)", "vps").
    pub host_label: String,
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
    /// A row for a daemon session on `host`.
    #[must_use]
    pub fn from_session(host: &str, host_label: &str, session: &SessionInfo) -> Self {
        let mut row = Self {
            key: RowKey::Session {
                host: host.to_owned(),
                id: session.id,
            },
            host: host.to_owned(),
            host_label: host_label.to_owned(),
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
        };
        row.apply_status(&session.status);
        row
    }

    /// A row for a pane that is not a daemon session.
    #[must_use]
    pub fn for_pane(id: u64, label: &str, note: &'static str, opened_ms: u64) -> Self {
        Self {
            key: RowKey::Pane(id),
            host: "local".into(),
            host_label: HostAddress::Local.label(),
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
            note: Some(note),
            keys: Vec::new(),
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

    #[must_use]
    pub fn group(&self) -> Group {
        if self.exited.is_some() {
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
        if self.exited.is_some() && self.state != AgentState::Error {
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

    /// What the row is doing, without the host: the question, the task, "exited".
    #[must_use]
    pub fn detail(&self) -> Option<String> {
        if let Some(code) = self.exited
            && self.state != AgentState::Error
        {
            return Some(match code {
                Some(code) if code != 0 => format!("exit {code}"),
                _ => "exited".into(),
            });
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

    /// Second line: host label, then the detail.
    #[must_use]
    pub fn second_line(&self) -> String {
        match self.detail() {
            Some(detail) => format!("{} · {detail}", self.host_label),
            None => self.host_label.clone(),
        }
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

    /// Right-aligned age: "now", "4m", "2h", "1d".
    #[must_use]
    pub fn age(&self, now_ms: u64) -> String {
        format_age(now_ms.saturating_sub(self.changed_ms))
    }

    /// Recency weight in 0..=1 (1 = fresh); needs-you and done rows never dim.
    #[must_use]
    pub fn recency(&self, now_ms: u64) -> f64 {
        if self.exited.is_some() && self.state != AgentState::Error {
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

/// Connection state of a watched host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostLink {
    Connecting,
    Connected,
    Reconnecting,
    Disconnected(String),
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

/// All rows, by key, plus the watched hosts' connection states.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Roster {
    rows: BTreeMap<RowKey, Row>,
    hosts: BTreeMap<String, (String, HostLink)>,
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
                .or_insert_with(|| (row.host_label.clone(), HostLink::Connected));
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
            .or_insert_with(|| (label.to_owned(), HostLink::Connecting));
    }

    #[must_use]
    pub fn watches(&self, host: &str) -> bool {
        self.hosts.contains_key(host)
    }

    pub fn set_link(&mut self, host: &str, link: HostLink) {
        if let Some(entry) = self.hosts.get_mut(host) {
            entry.1 = link;
        }
    }

    /// Replaces `host`'s session rows with `sessions`, keeping fresher status already held.
    pub fn apply_sessions(&mut self, host: &str, sessions: &[SessionInfo]) {
        let label = self
            .hosts
            .get(host)
            .map_or_else(|| crate::remote::host_label(host), |(l, _)| l.clone());
        let mut fresh: BTreeMap<RowKey, Row> = sessions
            .iter()
            .map(|s| {
                let row = Row::from_session(host, &label, s);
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
            }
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

    fn sorted(&self) -> Vec<&Row> {
        let mut rows: Vec<&Row> = self.rows.values().collect();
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

    #[must_use]
    pub fn counts(&self) -> Counts {
        let mut counts = Counts {
            sessions: self.rows.len(),
            hosts: self.hosts.len(),
            ..Counts::default()
        };
        for row in self.rows.values() {
            match row.group() {
                Group::NeedsYou => counts.needs_you += 1,
                Group::Working => counts.working += 1,
                Group::Done => counts.done += 1,
                Group::Idle => counts.idle += 1,
            }
        }
        counts
    }

    /// Window title (the taskbar badge, research R12).
    #[must_use]
    pub fn window_title(&self) -> String {
        match self.counts().needs_you {
            0 => "Divider".into(),
            n => format!("({n}) Divider — {n} need you"),
        }
    }

    /// Left side of the status line: "4 hosts · 30 sessions · vps connected".
    #[must_use]
    pub fn status_summary(&self) -> String {
        let counts = self.counts();
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut parts = vec![
            plural(counts.hosts, "host", "hosts"),
            plural(counts.sessions, "session", "sessions"),
        ];
        let trouble = self.hosts.values().find_map(|(label, link)| match link {
            HostLink::Connecting => Some(format!("{label} connecting")),
            HostLink::Reconnecting => Some(format!("{label} reconnecting")),
            HostLink::Disconnected(_) => Some(format!("{label} disconnected")),
            HostLink::Connected => None,
        });
        if let Some(trouble) = trouble {
            parts.push(trouble);
        } else {
            let remote: Vec<&String> = self
                .hosts
                .iter()
                .filter(|(host, _)| host.as_str() != "local")
                .map(|(_, (label, _))| label)
                .collect();
            match remote.as_slice() {
                [] => {}
                [one] => parts.push(format!("{one} connected")),
                _ => parts.push("all hosts connected".into()),
            }
        }
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests {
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
        }
    }

    fn status(state: AgentState, changed_ms: u64) -> SessionStatus {
        SessionStatus {
            state,
            changed_ms,
            ..SessionStatus::default()
        }
    }

    #[test]
    fn groups_follow_state_and_order_by_recency() {
        let mut roster = Roster::default();
        roster.watch("vps", "vps");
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
        assert_eq!(
            roster.status_summary(),
            "2 hosts · 0 sessions · This computer connecting"
        );
        roster.set_link("local", HostLink::Connected);
        roster.set_link("vps", HostLink::Connected);
        roster.apply_sessions(
            "vps",
            &[
                session(1, "/a", AgentState::Blocked, 1),
                session(2, "/b", AgentState::Blocked, 2),
                session(3, "/c", AgentState::Done, 3),
            ],
        );
        assert_eq!(roster.window_title(), "(2) Divider — 2 need you");
        assert_eq!(
            roster.status_summary(),
            "2 hosts · 3 sessions · vps connected"
        );
        roster.set_link("vps", HostLink::Reconnecting);
        assert!(roster.status_summary().ends_with("vps reconnecting"));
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
}
