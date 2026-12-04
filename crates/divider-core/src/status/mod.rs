//! Agent status of a session (spec 003): OSC 7501 records first, Claude
//! Code hook events second, screen rules last, rolled up into one summary.
//! Lives in the session owner thread; see data-model.md for the rules.

pub mod fg;
pub mod hooks;
pub mod hub;
pub mod osc7501;
pub mod records;
pub mod rules;
pub mod scan;
pub mod statusline;

use divider_proto::rpc::{
    AgentState, BlockedKind, ReportState, SessionStatus, StatusRecord, StatusSource,
};

use records::Records;

/// Agents recognised by process name (rule sets add their own names).
pub const KNOWN_AGENTS: [&str; 13] = [
    "claude",
    "codex",
    "omp",
    "pi",
    "opencode",
    "gemini",
    "cursor-agent",
    "copilot",
    "crush",
    "qwen",
    "goose",
    "droid",
    "amp",
];

/// The known agent among a process's candidate names: a rule set's id, or
/// a name from [`KNOWN_AGENTS`].
pub fn agent_of<'a>(names: impl IntoIterator<Item = &'a str>) -> Option<String> {
    names.into_iter().find_map(|n| {
        rules::lookup(n)
            .map(|set| set.agent.clone())
            .or_else(|| KNOWN_AGENTS.contains(&n).then(|| n.to_owned()))
    })
}

/// The hook or inferred state.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Simple {
    state: AgentState,
    kind: Option<BlockedKind>,
    message: Option<String>,
    agent: Option<String>,
    tick: u64,
    updated_ms: u64,
}

impl Simple {
    fn live(&self) -> bool {
        matches!(self.state, AgentState::Working | AgentState::Blocked)
    }
}

/// The source speaking for the session right now.
struct Pick {
    state: AgentState,
    kind: Option<BlockedKind>,
    message: Option<String>,
    progress: Option<u8>,
    source: StatusSource,
}

/// Serializable for a handover (spec 009).
#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct Tracker {
    records: Records,
    /// Tick of the last OSC 7501 report.
    program_tick: u64,
    /// The current agent has sent an OSC 7501 report: no screen inference.
    reported: bool,
    hook: Option<Simple>,
    screen: Option<Simple>,
    tick: u64,
    turn: u64,
    /// The summary state before `seen` (for the turn counter).
    underlying: AgentState,
    seen: bool,
    focused: bool,
    /// Known agent of the foreground process.
    process_agent: Option<String>,
    /// The foreground agent process ended and nothing reported since: done/error records stay
    /// visible, but nobody is left to read input (no helper reports may be typed).
    agent_left: bool,
    /// Known agent of the session's command (fallback).
    command_agent: Option<String>,
    pending: SessionStatus,
    current: SessionStatus,
}

impl Tracker {
    pub fn new(command: &[String]) -> Tracker {
        let command_agent = command
            .first()
            .and_then(|p| agent_of([p.rsplit('/').next().unwrap_or(p)]));
        let mut t = Tracker {
            command_agent,
            ..Tracker::default()
        };
        t.recompute();
        t.current = t.pending.clone();
        t
    }

    fn next_tick(&mut self) -> u64 {
        self.tick += 1;
        self.tick
    }

    /// An OSC 7501 report body (after `7501;`).
    pub fn report(&mut self, body: &[u8], now_ms: u64) {
        let Some(report) = osc7501::parse(body) else {
            return;
        };
        let tick = self.next_tick();
        self.records.apply(report, tick, now_ms);
        self.program_tick = tick;
        self.reported = true;
        self.agent_left = false;
        self.screen = None;
        self.recompute();
    }

    /// A hook event (`status.report`).
    pub fn hook(
        &mut self,
        state: ReportState,
        kind: Option<BlockedKind>,
        message: Option<String>,
        agent: Option<String>,
        now_ms: u64,
    ) {
        let state = match state {
            ReportState::Clear => {
                self.hook = None;
                return self.recompute();
            }
            ReportState::Idle => AgentState::Idle,
            ReportState::Working => AgentState::Working,
            ReportState::Blocked => AgentState::Blocked,
            ReportState::Done => AgentState::Done,
            ReportState::Error => AgentState::Error,
        };
        let tick = self.next_tick();
        self.agent_left = false;
        self.hook = Some(Simple {
            state,
            kind: kind.filter(|_| state == AgentState::Blocked),
            message,
            agent,
            tick,
            updated_ms: now_ms,
        });
        self.recompute();
    }

    /// What the screen rules of `agent` say; only a change counts as news.
    pub fn infer(
        &mut self,
        agent: &str,
        (state, kind): (AgentState, Option<BlockedKind>),
        now_ms: u64,
    ) {
        if self.reported
            || self
                .screen
                .as_ref()
                .is_some_and(|s| s.state == state && s.kind == kind)
        {
            return;
        }
        let tick = self.next_tick();
        self.screen = Some(Simple {
            state,
            kind,
            message: None,
            agent: Some(agent.to_owned()),
            tick,
            updated_ms: now_ms,
        });
        self.recompute();
    }

    /// Program exit, a shell prompt (OSC 133 A) or the agent's process
    /// ended: working and blocked are over, done and error stay.
    pub fn drop_live(&mut self) {
        self.records.drop_live();
        self.hook.take_if(|h| h.live());
        self.screen.take_if(|s| s.live());
        self.recompute();
    }

    /// RIS: everything is forgotten.
    pub fn reset(&mut self) {
        self.records.clear_all();
        self.hook = None;
        self.screen = None;
        self.reported = false;
        self.recompute();
    }

    /// The known agent of the foreground process (None: not an agent).
    pub fn set_process_agent(&mut self, agent: Option<String>) {
        if agent == self.process_agent {
            return;
        }
        if self.process_agent.is_some() {
            // The agent's process ended (or another took over).
            self.records.drop_live();
            self.hook.take_if(|h| h.live());
            self.reported = false;
            self.screen = None;
        }
        self.agent_left = self.process_agent.is_some() && agent.is_none();
        self.process_agent = agent;
        self.recompute();
    }

    /// Whether a focused attachment views the session.
    pub fn set_focused(&mut self, focused: bool) {
        if focused != self.focused {
            self.focused = focused;
            self.recompute();
        }
    }

    /// Whether the agent's process has left the foreground (and nothing reported since).
    pub fn agent_gone(&self) -> bool {
        self.agent_left
    }

    /// The agent whose screen rules apply now, if inference may run.
    pub fn inference_agent(&self) -> Option<&str> {
        if self.reported {
            return None;
        }
        self.process_agent
            .as_deref()
            .or(self.command_agent.as_deref())
    }

    fn pick(&self) -> Option<Pick> {
        let program = self.records.top().map(|(_, r)| {
            (
                self.program_tick,
                Pick {
                    state: r.fields.state,
                    kind: r.fields.kind,
                    message: r.fields.message.clone(),
                    progress: r.fields.progress,
                    source: StatusSource::Program,
                },
            )
        });
        let simple = |s: &Simple, source| {
            (
                s.tick,
                Pick {
                    state: s.state,
                    kind: s.kind,
                    message: s.message.clone(),
                    progress: None,
                    source,
                },
            )
        };
        let hook = self.hook.as_ref().map(|h| simple(h, StatusSource::Hook));
        let screen = self
            .screen
            .as_ref()
            .filter(|_| !self.reported)
            .map(|s| simple(s, StatusSource::Screen));
        // The freshest source wins; on a tie the more authoritative one.
        [program, hook, screen]
            .into_iter()
            .flatten()
            .max_by_key(|(tick, p)| (*tick, std::cmp::Reverse(p.source)))
            .map(|(_, p)| p)
    }

    fn recompute(&mut self) {
        let pick = self.pick();
        let underlying = pick.as_ref().map_or(AgentState::Unknown, |p| p.state);
        if underlying == AgentState::Working
            && matches!(
                self.underlying,
                AgentState::Unknown | AgentState::Idle | AgentState::Done | AgentState::Error
            )
        {
            self.turn += 1;
        }
        if underlying != self.underlying {
            self.seen = false;
        }
        self.underlying = underlying;
        if underlying == AgentState::Done && self.focused {
            self.seen = true;
        }
        let agent = self
            .records
            .latest_app()
            .map(str::to_owned)
            .or_else(|| self.hook.as_ref().and_then(|h| h.agent.clone()))
            .or_else(|| self.process_agent.clone())
            .or_else(|| self.command_agent.clone());
        let source = pick.as_ref().map(|p| p.source);
        let (state, kind, message, progress) = match pick {
            Some(_) if self.seen => (AgentState::Idle, None, None, None),
            Some(p) => (p.state, p.kind, p.message, p.progress),
            None => (AgentState::Unknown, None, None, None),
        };
        self.pending = SessionStatus {
            state,
            kind,
            message,
            progress,
            source,
            agent,
            turn: self.turn,
            seen: self.seen,
            changed_ms: self.current.changed_ms,
        };
    }

    /// Takes the summary if it changed since the last call.
    pub fn changed(&mut self, now_ms: u64) -> Option<&SessionStatus> {
        let same = SessionStatus {
            changed_ms: self.current.changed_ms,
            ..self.pending.clone()
        } == self.current;
        if same {
            return None;
        }
        self.current = SessionStatus {
            changed_ms: now_ms,
            ..self.pending.clone()
        };
        Some(&self.current)
    }

    pub fn status(&self) -> &SessionStatus {
        &self.current
    }

    /// Every record: OSC 7501 ones, then the hook and inferred states.
    pub fn records(&self) -> Vec<StatusRecord> {
        let mut out: Vec<StatusRecord> = self
            .records
            .iter()
            .map(|(id, r)| StatusRecord {
                id: id.to_owned(),
                state: r.fields.state,
                kind: r.fields.kind,
                message: r.fields.message.clone(),
                progress: r.fields.progress,
                app: self.records.app(id).map(str::to_owned),
                title: r.fields.title.clone(),
                source: StatusSource::Program,
                updated_ms: r.updated_ms,
            })
            .collect();
        let simple = |s: &Simple, source| StatusRecord {
            id: String::new(),
            state: s.state,
            kind: s.kind,
            message: s.message.clone(),
            progress: None,
            app: s.agent.clone(),
            title: None,
            source,
            updated_ms: s.updated_ms,
        };
        out.extend(self.hook.as_ref().map(|h| simple(h, StatusSource::Hook)));
        out.extend(
            self.screen
                .as_ref()
                .filter(|_| !self.reported)
                .map(|s| simple(s, StatusSource::Screen)),
        );
        out
    }
}

#[cfg(test)]
mod tests;
