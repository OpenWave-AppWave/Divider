use divider_proto::rpc::{AgentState as S, BlockedKind, ReportState as R, StatusSource};

use super::Tracker;
use super::osc7501::b64_encode;

fn t() -> Tracker {
    Tracker::new(&[])
}

fn rep(t: &mut Tracker, body: &str) {
    t.report(body.as_bytes(), 1);
}

fn hook(t: &mut Tracker, state: R) {
    let kind = (state == R::Blocked).then_some(BlockedKind::Permission);
    t.hook(state, kind, None, Some("claude".into()), 1);
}

fn state(t: &mut Tracker) -> (S, Option<StatusSource>, u64) {
    t.changed(1);
    let s = t.status();
    (s.state, s.source, s.turn)
}

#[test]
fn nothing_known_is_unknown_without_source() {
    let mut t = t();
    assert_eq!(state(&mut t), (S::Unknown, None, 0));
    assert!(t.changed(5).is_none(), "no change, no news");
}

#[test]
fn program_reports_drive_the_summary_and_the_turn() {
    let mut t = t();
    rep(&mut t, "state=idle:app=claude-code");
    assert_eq!(state(&mut t), (S::Idle, Some(StatusSource::Program), 0));
    rep(&mut t, "state=working:app=claude-code");
    assert_eq!(state(&mut t).2, 1);
    let msg = b64_encode("Run cargo test?");
    rep(
        &mut t,
        &format!("state=blocked:kind=permission:app=claude-code:msg={msg}"),
    );
    t.changed(2);
    let s = t.status().clone();
    assert_eq!(s.state, S::Blocked);
    assert_eq!(s.kind, Some(BlockedKind::Permission));
    assert_eq!(s.message.as_deref(), Some("Run cargo test?"));
    assert_eq!(s.agent.as_deref(), Some("claude-code"));
    assert_eq!(s.changed_ms, 2);
    // Approving continues the same turn.
    rep(&mut t, "state=working:app=claude-code");
    assert_eq!(state(&mut t), (S::Working, Some(StatusSource::Program), 1));
    rep(&mut t, "state=done:app=claude-code");
    assert_eq!(state(&mut t).0, S::Done);
    rep(&mut t, "state=working:app=claude-code");
    assert_eq!(state(&mut t).2, 2, "a new task is a new turn");
}

#[test]
fn working_and_done_in_one_batch_still_count_a_turn() {
    let mut t = t();
    rep(&mut t, "state=working");
    rep(&mut t, "state=done");
    assert_eq!(state(&mut t), (S::Done, Some(StatusSource::Program), 1));
}

#[test]
fn the_freshest_source_wins() {
    let mut t = t();
    rep(&mut t, "state=working");
    hook(&mut t, R::Blocked);
    assert_eq!(
        state(&mut t).1,
        Some(StatusSource::Hook),
        "newer hook beats older report"
    );
    assert_eq!(state(&mut t).0, S::Blocked);
    rep(&mut t, "state=working");
    assert_eq!(state(&mut t), (S::Working, Some(StatusSource::Program), 1));
    hook(&mut t, R::Clear);
    assert_eq!(state(&mut t).1, Some(StatusSource::Program));
}

#[test]
fn inference_never_beats_reports_and_stops_once_the_agent_reports() {
    let mut t = Tracker::new(&["/usr/bin/gemini".into()]);
    assert_eq!(t.inference_agent(), Some("gemini"));
    t.infer("gemini", (S::Working, None), 1);
    assert_eq!(state(&mut t), (S::Working, Some(StatusSource::Screen), 1));
    // Re-evaluating the same screen is not news.
    t.infer("gemini", (S::Working, None), 2);
    assert!(t.changed(2).is_none());
    t.infer("gemini", (S::Blocked, Some(BlockedKind::Permission)), 3);
    assert_eq!(state(&mut t).0, S::Blocked);
    hook(&mut t, R::Working);
    assert_eq!(state(&mut t).1, Some(StatusSource::Hook));
    // Re-inferring the unchanged screen does not override the newer hook.
    t.infer("gemini", (S::Blocked, Some(BlockedKind::Permission)), 4);
    assert_eq!(state(&mut t).1, Some(StatusSource::Hook));
    rep(&mut t, "state=idle");
    assert_eq!(t.inference_agent(), None);
    t.infer("gemini", (S::Blocked, None), 5);
    assert_eq!(state(&mut t), (S::Idle, Some(StatusSource::Program), 1));
    assert!(t.records().iter().all(|r| r.source != StatusSource::Screen));
}

#[test]
fn exit_and_prompt_drop_live_states_but_keep_done_and_error() {
    for done in ["done", "error"] {
        let mut t = t();
        rep(&mut t, &format!("state={done}:id=a"));
        rep(&mut t, "state=working:id=b");
        hook(&mut t, R::Blocked);
        t.drop_live();
        let want = if done == "done" { S::Done } else { S::Error };
        assert_eq!(state(&mut t).0, want);
        assert_eq!(t.records().len(), 1);
    }
    let mut t = t();
    rep(&mut t, "state=working");
    t.drop_live();
    assert_eq!(state(&mut t), (S::Unknown, None, 1));
}

#[test]
fn reset_forgets_everything_and_reenables_inference() {
    let mut t = Tracker::new(&["gemini".into()]);
    rep(&mut t, "state=done");
    hook(&mut t, R::Done);
    t.reset();
    assert_eq!(state(&mut t).0, S::Unknown);
    assert!(t.records().is_empty());
    assert_eq!(t.inference_agent(), Some("gemini"));
}

#[test]
fn the_agent_process_ending_clears_working() {
    let mut t = t();
    t.set_process_agent(Some("claude".into()));
    assert_eq!(state(&mut t), (S::Unknown, None, 0));
    assert_eq!(t.status().agent.as_deref(), Some("claude"));
    rep(&mut t, "state=working");
    hook(&mut t, R::Working);
    t.set_process_agent(None);
    assert_eq!(state(&mut t).0, S::Unknown);
    assert_eq!(t.status().agent, None);
}

#[test]
fn a_done_agent_whose_process_left_cannot_read_reports() {
    let mut t = t();
    t.set_process_agent(Some("claude".into()));
    hook(&mut t, R::Working);
    hook(&mut t, R::Done);
    assert!(!t.agent_gone());
    t.set_process_agent(None);
    assert_eq!(state(&mut t).0, S::Done, "done outlives the process");
    assert!(t.agent_gone(), "but nobody is left to read input");
    rep(&mut t, "state=idle");
    assert!(
        !t.agent_gone(),
        "a new report means an agent is there again"
    );
    t.set_process_agent(Some("claude".into()));
    assert!(!t.agent_gone());
}

#[test]
fn done_becomes_idle_once_seen() {
    let mut t = t();
    rep(&mut t, "state=working");
    rep(&mut t, "state=done");
    assert_eq!(state(&mut t).0, S::Done);
    t.set_focused(true);
    t.changed(1);
    assert_eq!((t.status().state, t.status().seen), (S::Idle, true));
    t.set_focused(false);
    assert_eq!(state(&mut t).0, S::Idle, "seen stays after looking away");
    // A new turn resets seen; done while focused is seen at once.
    rep(&mut t, "state=working");
    assert_eq!(state(&mut t).0, S::Working);
    t.set_focused(true);
    rep(&mut t, "state=done");
    t.changed(1);
    assert_eq!((t.status().state, t.status().seen), (S::Idle, true));
    // The record itself still says done.
    assert_eq!(t.records()[0].state, S::Done);
}

#[test]
fn records_list_all_sources() {
    let mut t = Tracker::new(&["gemini".into()]);
    t.infer("gemini", (S::Working, None), 7);
    hook(&mut t, R::Blocked);
    let r = t.records();
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].source, StatusSource::Hook);
    assert_eq!(r[0].app.as_deref(), Some("claude"));
    assert_eq!(r[1].source, StatusSource::Screen);
    rep(&mut t, "state=working:id=x:app=omp");
    let r = t.records();
    assert_eq!(
        (r[0].id.as_str(), r[0].source),
        ("x", StatusSource::Program)
    );
    assert_eq!(r.len(), 2, "inferred state is gone once the agent reports");
}
