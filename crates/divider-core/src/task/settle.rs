//! "Finished" for write-back (spec 020 research R9): a finish candidate
//! starts when the agent reports done or error (or a viewed done) for a
//! turn after the prompt's, is cancelled by working or blocked, and settles
//! after the task's settle time. Exits, losses and "Finish now" settle at
//! once (the caller). Times are injected (Unix ms).

use divider_proto::rpc::{AgentState, SessionStatus};
use divider_proto::task::Outcome;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Settle {
    /// When the current candidate started.
    pub since_ms: Option<u64>,
    /// Done or error, for the comment.
    pub error: bool,
}

impl Settle {
    /// A status change; `delivered_turn` = the turn when the prompt was
    /// typed (`None`: not delivered, nothing settles by status).
    pub fn on_status(&mut self, s: &SessionStatus, delivered_turn: Option<u64>, now_ms: u64) {
        let Some(turn) = delivered_turn else {
            self.since_ms = None;
            return;
        };
        match s.state {
            AgentState::Working | AgentState::Blocked => self.since_ms = None,
            AgentState::Done | AgentState::Error if s.turn > turn => {
                self.error = s.state == AgentState::Error;
                if self.since_ms.is_none() {
                    self.since_ms = Some(if s.changed_ms > 0 {
                        s.changed_ms
                    } else {
                        now_ms
                    });
                }
            }
            AgentState::Idle if s.seen && s.turn > turn => {
                if self.since_ms.is_none() {
                    self.since_ms = Some(if s.changed_ms > 0 {
                        s.changed_ms
                    } else {
                        now_ms
                    });
                }
            }
            _ => {}
        }
    }

    /// When the candidate settles.
    pub fn due_ms(&self, settle_secs: u32) -> Option<u64> {
        self.since_ms.map(|t| t + u64::from(settle_secs) * 1000)
    }

    /// The outcome when the candidate settles now.
    pub fn outcome(&self) -> Outcome {
        if self.error {
            Outcome::Error
        } else {
            Outcome::Done
        }
    }

    /// Settled: the candidate is used up.
    pub fn take(&mut self) -> Option<Outcome> {
        self.since_ms.take().map(|_| self.outcome())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(state: AgentState, turn: u64, changed_ms: u64) -> SessionStatus {
        SessionStatus {
            state,
            turn,
            changed_ms,
            ..SessionStatus::default()
        }
    }

    #[test]
    fn done_after_the_prompt_turn_settles_after_the_quiet_time() {
        let mut s = Settle::default();
        // Before delivery nothing counts.
        s.on_status(&st(AgentState::Done, 3, 100), None, 100);
        assert_eq!(s.due_ms(300), None);
        // The prompt's own turn (3) does not count; the next does.
        s.on_status(&st(AgentState::Done, 3, 200), Some(3), 200);
        assert_eq!(s.due_ms(300), None);
        s.on_status(&st(AgentState::Working, 4, 300), Some(3), 300);
        s.on_status(&st(AgentState::Done, 4, 1_000), Some(3), 1_000);
        assert_eq!(s.due_ms(300), Some(301_000));
        // A repeat of done keeps the first time.
        s.on_status(&st(AgentState::Done, 4, 5_000), Some(3), 5_000);
        assert_eq!(s.due_ms(300), Some(301_000));
        assert_eq!(s.take(), Some(Outcome::Done));
        assert_eq!(s.take(), None);
    }

    #[test]
    fn a_quick_follow_up_resets_and_errors_are_reported() {
        let mut s = Settle::default();
        s.on_status(&st(AgentState::Done, 2, 1_000), Some(1), 1_000);
        s.on_status(&st(AgentState::Working, 3, 2_000), Some(1), 2_000);
        assert_eq!(s.due_ms(300), None);
        s.on_status(&st(AgentState::Blocked, 3, 2_500), Some(1), 2_500);
        assert_eq!(s.due_ms(300), None);
        s.on_status(&st(AgentState::Error, 3, 9_000), Some(1), 9_000);
        assert_eq!(s.due_ms(0), Some(9_000));
        assert_eq!(s.outcome(), Outcome::Error);
    }

    #[test]
    fn viewed_done_counts_and_unknown_never_does() {
        let mut s = Settle::default();
        let mut idle = st(AgentState::Idle, 2, 4_000);
        s.on_status(&idle, Some(1), 4_000);
        assert_eq!(s.due_ms(1), None, "idle without seen");
        idle.seen = true;
        s.on_status(&idle, Some(1), 4_000);
        assert_eq!(s.due_ms(1), Some(5_000));
        let mut u = Settle::default();
        for t in 0..10 {
            u.on_status(&st(AgentState::Unknown, 0, t), Some(0), t);
        }
        assert_eq!(
            u.due_ms(0),
            None,
            "agents without status settle only on exit"
        );
    }
}
