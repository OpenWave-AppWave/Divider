//! Turn tracking (spec 017 research R6, R18): spec 003's turn counter and
//! state become checkpoint edges. Pure state: the service feeds it status
//! changes and turns its answers into captures.

use std::collections::{BTreeSet, HashMap};

use divider_proto::rpc::{AgentState, SessionStatus};

use super::capture::Edge;

/// Working or blocked: inside a turn.
pub fn active(state: AgentState) -> bool {
    matches!(state, AgentState::Working | AgentState::Blocked)
}

/// One own session's tracking.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnTrack {
    /// The last seen turn counter.
    pub turn: u64,
    /// A start was recorded (or queued) without an end.
    pub open: bool,
}

/// An edge to capture; `late` = recorded after a handover/restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Want {
    pub edge: Edge,
    pub turn: u64,
    pub late: bool,
}

fn want(edge: Edge, turn: u64) -> Want {
    Want {
        edge,
        turn,
        late: false,
    }
}

impl TurnTrack {
    /// A status change: counter N → M (M > N) ends N if open and starts M;
    /// leaving working/blocked ends the open turn. A counter that rose
    /// while the session is already idle again (publications coalesced)
    /// gives both edges at once.
    pub fn step(&mut self, s: &SessionStatus) -> Vec<Want> {
        let mut out = Vec::new();
        if s.turn > self.turn {
            if self.open {
                out.push(want(Edge::End, self.turn));
            }
            self.turn = s.turn;
            out.push(want(Edge::Start, s.turn));
            self.open = true;
        }
        if self.open && !active(s.state) {
            out.push(want(Edge::End, self.turn));
            self.open = false;
        }
        out
    }

    /// The session exited or was removed.
    pub fn exit(&mut self) -> Vec<Want> {
        if !self.open {
            return Vec::new();
        }
        self.open = false;
        vec![want(Edge::End, self.turn)]
    }

    /// Rebuilt after a handover from the restored status and the refs of
    /// the session's namespace: a start without an end is open while the
    /// session works, else its end is captured late; a working session
    /// without a start ref gets a late start.
    pub fn rebuild(s: &SessionStatus, start_ref: bool, end_ref: bool) -> (TurnTrack, Vec<Want>) {
        let mut t = TurnTrack {
            turn: s.turn,
            open: false,
        };
        let mut out = Vec::new();
        if s.turn == 0 {
            return (t, out);
        }
        let late = |edge| Want {
            edge,
            turn: s.turn,
            late: true,
        };
        match (start_ref, end_ref, active(s.state)) {
            (true, false, true) => t.open = true,
            (true, false, false) => out.push(late(Edge::End)),
            (false, _, true) => {
                out.push(late(Edge::Start));
                t.open = true;
            }
            _ => {}
        }
        (t, out)
    }
}

/// An open turn: (ns, name, sessions met during it).
type OpenTurn = (String, String, BTreeSet<(String, String)>);

/// Sessions in a turn per working tree, for `Divider-Overlap`.
#[derive(Debug, Default)]
pub struct Overlaps {
    /// session id → its open turn
    open: HashMap<u64, OpenTurn>,
}

impl Overlaps {
    /// `sid` started a turn: it meets every session open now, and they
    /// meet it.
    pub fn start(&mut self, sid: u64, ns: &str, name: &str) {
        let me = (ns.to_owned(), name.to_owned());
        let mut met = BTreeSet::new();
        for (other, (ons, oname, theirs)) in self.open.iter_mut() {
            if *other != sid {
                theirs.insert(me.clone());
                met.insert((ons.clone(), oname.clone()));
            }
        }
        self.open.insert(sid, (me.0, me.1, met));
    }

    /// `sid` ended its turn: the sessions it met.
    pub fn end(&mut self, sid: u64) -> Vec<(String, String)> {
        self.open
            .remove(&sid)
            .map(|(_, _, met)| met.into_iter().collect())
            .unwrap_or_default()
    }

    /// Whether any session of this tree is in a turn (poll gate).
    pub fn any(&self) -> bool {
        !self.open.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(state: AgentState, turn: u64) -> SessionStatus {
        SessionStatus {
            state,
            turn,
            ..SessionStatus::default()
        }
    }

    use AgentState::*;

    fn edges(w: &[Want]) -> Vec<(Edge, u64)> {
        w.iter().map(|w| (w.edge, w.turn)).collect()
    }

    #[test]
    fn a_turn_starts_with_the_counter_and_ends_when_work_stops() {
        let mut t = TurnTrack::default();
        assert!(t.step(&st(Unknown, 0)).is_empty());
        assert_eq!(edges(&t.step(&st(Working, 1))), [(Edge::Start, 1)]);
        assert!(t.step(&st(Working, 1)).is_empty());
        // Blocked mid-turn stays one turn.
        assert!(t.step(&st(Blocked, 1)).is_empty());
        assert!(t.step(&st(Working, 1)).is_empty());
        assert_eq!(edges(&t.step(&st(Done, 1))), [(Edge::End, 1)]);
        assert!(t.step(&st(Idle, 1)).is_empty());
        assert_eq!(edges(&t.step(&st(Working, 2))), [(Edge::Start, 2)]);
        assert_eq!(edges(&t.step(&st(Error, 2))), [(Edge::End, 2)]);
        assert_eq!(edges(&t.step(&st(Working, 3))), [(Edge::Start, 3)]);
        // `unknown` after working (RIS, clear) ends the turn too.
        assert_eq!(edges(&t.step(&st(Unknown, 3))), [(Edge::End, 3)]);
    }

    #[test]
    fn a_counter_jump_without_a_seen_end_ends_and_starts() {
        let mut t = TurnTrack::default();
        t.step(&st(Working, 1));
        assert_eq!(
            edges(&t.step(&st(Working, 3))),
            [(Edge::End, 1), (Edge::Start, 3)]
        );
        // Rose and settled between publications: both edges at once.
        assert_eq!(
            edges(&t.step(&st(Done, 4))),
            [(Edge::End, 3), (Edge::Start, 4), (Edge::End, 4)]
        );
    }

    #[test]
    fn exit_while_working_ends_the_turn_once() {
        let mut t = TurnTrack::default();
        t.step(&st(Working, 1));
        assert_eq!(edges(&t.exit()), [(Edge::End, 1)]);
        assert!(t.exit().is_empty());
    }

    #[test]
    fn rebuild_after_a_handover() {
        let (t, w) = TurnTrack::rebuild(&st(Working, 5), true, false);
        assert!(t.open && w.is_empty());
        let (t, w) = TurnTrack::rebuild(&st(Done, 5), true, false);
        assert!(!t.open);
        assert_eq!(
            w,
            [Want {
                edge: Edge::End,
                turn: 5,
                late: true
            }]
        );
        let (t, w) = TurnTrack::rebuild(&st(Working, 5), false, false);
        assert!(t.open);
        assert_eq!(
            w,
            [Want {
                edge: Edge::Start,
                turn: 5,
                late: true
            }]
        );
        let (_, w) = TurnTrack::rebuild(&st(Idle, 5), true, true);
        assert!(w.is_empty());
        let (_, w) = TurnTrack::rebuild(&st(Unknown, 0), false, false);
        assert!(w.is_empty());
        // The rebuilt track goes on normally.
        let (mut t, _) = TurnTrack::rebuild(&st(Working, 5), true, false);
        assert_eq!(edges(&t.step(&st(Done, 5))), [(Edge::End, 5)]);
    }

    #[test]
    fn two_sessions_overlapping_meet_each_other() {
        let mut o = Overlaps::default();
        o.start(1, "a-1", "claude-1");
        o.start(2, "a-2", "reviewer");
        assert!(o.any());
        assert_eq!(o.end(1), [("a-2".to_string(), "reviewer".to_string())]);
        // 2 met 1 even though 1 ended first.
        o.start(3, "a-3", "late");
        let met = o.end(2);
        assert!(met.contains(&("a-1".into(), "claude-1".into())));
        assert!(met.contains(&("a-3".into(), "late".into())));
        assert_eq!(o.end(3), [("a-2".to_string(), "reviewer".to_string())]);
        assert!(!o.any());
    }
}
