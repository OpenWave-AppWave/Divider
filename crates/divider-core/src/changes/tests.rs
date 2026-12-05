//! The service on real repositories: turn tracking end to end, the hook
//! wait, overlaps, handover rebuild, worktrees and the vanished-worktree
//! sweep.

use std::sync::Arc;
use std::time::{Duration, Instant};

use divider_proto::changes::{ChangeKind, RestoreParams, Scope, ToKind, TurnState};
use divider_proto::rpc::{AgentState, SessionStatus, code};

use super::testkit::{self, Repo};
use super::*;

const LINEAGE: &str = "0123456789abcdef";

fn service(name: &str) -> Arc<ChangesService> {
    let state = testkit::scratch(&format!("{name}-state")).join("changes");
    ChangesService::new(
        state,
        testkit::scratch(&format!("{name}-home")),
        LINEAGE.into(),
        None,
    )
}

fn add_session(svc: &ChangesService, sid: u64, name: &str, project: &Path) {
    svc.test_sessions
        .lock()
        .unwrap()
        .insert(sid, (name.into(), project.display().to_string()));
}

fn st(state: AgentState, turn: u64) -> SessionStatus {
    SessionStatus {
        state,
        turn,
        agent: Some("claude".into()),
        ..SessionStatus::default()
    }
}

/// Waits until every tree's capture queue is empty and idle.
async fn drained(svc: &ChangesService) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let busy = svc
            .trees
            .lock()
            .unwrap()
            .values()
            .any(|t| t.worker.load(Ordering::Acquire) || !t.queue.lock().unwrap().is_empty());
        if !busy {
            return;
        }
        assert!(Instant::now() < end, "captures did not finish");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn ns(sid: u64) -> String {
    format!("{LINEAGE}-{sid}")
}

async fn tree_of(svc: &Arc<ChangesService>, repo: &Repo) -> Arc<Tree> {
    svc.resolve(&repo.root.display().to_string()).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn three_turns_are_recorded_listed_and_diffed() {
    let repo = Repo::new("svc-turns");
    let svc = service("svc-turns");
    add_session(&svc, 1, "claude-1", &repo.root);
    let before = repo.snapshot();
    svc.on_status(1, st(AgentState::Unknown, 0)).await;
    // Turn 1 edits, turn 2 creates, turn 3 deletes.
    svc.on_status(1, st(AgentState::Working, 1)).await;
    drained(&svc).await;
    repo.write("a.txt", "one\nTWO\nthree\n");
    svc.on_status(1, st(AgentState::Done, 1)).await;
    svc.on_status(1, st(AgentState::Working, 2)).await;
    drained(&svc).await;
    repo.write("new.rs", "fn main() {}\n");
    // Blocked mid-turn stays one turn.
    svc.on_status(1, st(AgentState::Blocked, 2)).await;
    svc.on_status(1, st(AgentState::Working, 2)).await;
    svc.on_status(1, st(AgentState::Done, 2)).await;
    svc.on_status(1, st(AgentState::Working, 3)).await;
    drained(&svc).await;
    repo.remove("a.txt");
    drained(&svc).await;
    assert_eq!(repo.snapshot(), before, "owner state untouched");

    let tree = tree_of(&svc, &repo).await;
    let t = svc.turns(&tree).unwrap();
    assert_eq!(t.namespaces.len(), 1);
    let n = &t.namespaces[0];
    assert_eq!(
        (n.ns.as_str(), n.session, n.ended),
        (ns(1).as_str(), Some(1), false)
    );
    assert_eq!(n.agent.as_deref(), Some("claude"));
    let states: Vec<(u64, TurnState)> = n.turns.iter().map(|t| (t.turn, t.state)).collect();
    assert_eq!(
        states,
        [
            (3, TurnState::Running),
            (2, TurnState::Ended),
            (1, TurnState::Ended)
        ]
    );
    assert_eq!(
        (n.turns[2].files, n.turns[2].adds, n.turns[2].dels),
        (Some(1), Some(1), Some(1))
    );

    let turn = |n: u64| Scope::Turn { ns: ns(1), turn: n };
    let l1 = svc.list(&tree, &turn(1)).unwrap();
    assert_eq!(l1.entries.len(), 1);
    assert_eq!(
        (l1.entries[0].path.as_str(), l1.entries[0].kind),
        ("a.txt", ChangeKind::Modified)
    );
    assert_eq!(l1.to.kind, ToKind::End);
    let l2 = svc.list(&tree, &turn(2)).unwrap();
    assert_eq!(l2.entries.len(), 1);
    assert_eq!(
        (l2.entries[0].path.as_str(), l2.entries[0].kind),
        ("new.rs", ChangeKind::Added)
    );
    let l3 = svc.list(&tree, &turn(3)).unwrap();
    assert_eq!(l3.to.kind, ToKind::Live);
    assert_eq!(l3.entries[0].kind, ChangeKind::Deleted);

    let (h, patch) = svc
        .file_diff(
            &tree,
            &DiffParams {
                root: tree.root.shown(),
                scope: turn(1),
                path: "a.txt".into(),
                old_path: None,
            },
        )
        .unwrap();
    let text = String::from_utf8(patch).unwrap();
    assert!(text.contains("-two\n+TWO\n"), "{text}");
    // a.txt is gone now: the file can be restored, hunks cannot.
    assert!(h.restore.file && !h.restore.hunks);

    // Exit while working ends turn 3; the namespace stays listed.
    svc.session_ended(1, true);
    svc.test_sessions.lock().unwrap().clear();
    drained(&svc).await;
    let t = svc.turns(&tree).unwrap();
    assert!(t.namespaces[0].ended);
    assert_eq!(t.namespaces[0].turns[0].state, TurnState::Ended);
    assert_eq!(t.namespaces[0].name, "claude-1");
    // Unknown turns are 114.
    let e = svc.list(&tree, &turn(9)).unwrap_err();
    assert_eq!(e.code, code::CHANGES_NO_SUCH_TURN);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hook_wait_returns_after_the_start_checkpoint() {
    let repo = Repo::new("svc-hook");
    let svc = service("svc-hook");
    add_session(&svc, 1, "claude-1", &repo.root);
    svc.on_status(1, st(AgentState::Idle, 0)).await;
    // The waiter registers before the status is processed (the hook's
    // acknowledgement races the observer).
    let s2 = svc.clone();
    let started = Instant::now();
    let wait = tokio::spawn(async move { s2.wait_start(1, 1).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    svc.on_status(1, st(AgentState::Working, 1)).await;
    wait.await.unwrap();
    assert!(started.elapsed() < HOOK_WAIT);
    // The start checkpoint exists by the time the wait returned.
    let tree = tree_of(&svc, &repo).await;
    assert!(svc.turn_refs(&tree, &ns(1), 1).is_ok());
    // An already settled start returns at once; a session without a
    // working tree never waits.
    let t = Instant::now();
    svc.wait_start(1, 1).await;
    assert!(t.elapsed() < Duration::from_millis(100));
    let plain = testkit::scratch("svc-hook-plain");
    add_session(&svc, 2, "shell", Path::new("/"));
    svc.on_status(2, st(AgentState::Working, 1)).await;
    let t = Instant::now();
    svc.wait_start(2, 1).await;
    assert!(t.elapsed() < Duration::from_millis(100));
    let _ = plain;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_hook_wait_gives_up_after_two_seconds_and_the_capture_goes_on() {
    let repo = Repo::new("svc-hook-slow");
    let svc = service("svc-hook-slow");
    add_session(&svc, 1, "claude-1", &repo.root);
    svc.on_status(1, st(AgentState::Idle, 0)).await;
    let tree = tree_of(&svc, &repo).await;
    // Hold the tree's job lock: the capture waits behind it.
    let t2 = tree.clone();
    let holder = std::thread::spawn(move || {
        let _g = t2.job.lock().unwrap();
        std::thread::sleep(Duration::from_millis(2600));
    });
    std::thread::sleep(Duration::from_millis(50));
    let started = Instant::now();
    let s2 = svc.clone();
    let wait = tokio::spawn(async move { s2.wait_start(1, 1).await });
    svc.on_status(1, st(AgentState::Working, 1)).await;
    wait.await.unwrap();
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(1900) && took < Duration::from_millis(2500),
        "{took:?}"
    );
    holder.join().unwrap();
    drained(&svc).await;
    let start = svc.turn_refs(&tree, &ns(1), 1).unwrap().start;
    assert!(!start.meta.late, "a slow start is not late");
}

#[tokio::test(flavor = "multi_thread")]
async fn overlapping_sessions_in_one_tree_are_marked() {
    let repo = Repo::new("svc-overlap");
    let svc = service("svc-overlap");
    add_session(&svc, 1, "claude-1", &repo.root);
    add_session(&svc, 2, "reviewer", &repo.root);
    svc.on_status(1, st(AgentState::Working, 1)).await;
    svc.on_status(2, st(AgentState::Working, 1)).await;
    drained(&svc).await;
    repo.write("a.txt", "both\n");
    svc.on_status(1, st(AgentState::Done, 1)).await;
    svc.on_status(2, st(AgentState::Done, 1)).await;
    drained(&svc).await;
    let tree = tree_of(&svc, &repo).await;
    let t = svc.turns(&tree).unwrap();
    for n in &t.namespaces {
        let other = if n.ns == ns(1) {
            "reviewer"
        } else {
            "claude-1"
        };
        assert_eq!(n.turns[0].overlap, [other.to_string()], "{}", n.ns);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_handover_rebuild_records_missed_edges_late() {
    let repo = Repo::new("svc-rebuild");
    let a = service("svc-rebuild");
    add_session(&a, 1, "claude-1", &repo.root);
    add_session(&a, 2, "codex-2", &repo.root);
    a.on_status(1, st(AgentState::Working, 4)).await;
    a.on_status(2, st(AgentState::Working, 7)).await;
    drained(&a).await;
    // A freezes; turn 4 ended and turn 8 of session 2 started meanwhile.
    a.quiesce().await;
    a.on_status(1, st(AgentState::Done, 4)).await;
    assert!(
        !a.trees
            .lock()
            .unwrap()
            .values()
            .any(|t| t.queue.lock().unwrap().is_empty())
    );
    let b = service("svc-rebuild-b");
    add_session(&b, 1, "claude-1", &repo.root);
    add_session(&b, 2, "codex-2", &repo.root);
    b.adopted([1, 2]);
    b.on_status(1, st(AgentState::Done, 4)).await;
    b.on_status(2, st(AgentState::Working, 8)).await;
    drained(&b).await;
    let tree = tree_of(&b, &repo).await;
    let t1 = b.turn_refs(&tree, &ns(1), 4).unwrap();
    assert!(!t1.start.meta.late);
    assert!(t1.end.as_ref().unwrap().meta.late);
    let t2 = b.turn_refs(&tree, &ns(2), 8).unwrap();
    assert!(t2.start.meta.late);
    // Turn 7's start is kept, its end never seen: interrupted, listed
    // against turn 8's start.
    let t7 = b.turn_refs(&tree, &ns(2), 7).unwrap();
    assert_eq!(t7.to.kind, ToKind::Next);
    // No duplicate refs.
    let refs = repo.git(&[
        "for-each-ref",
        "--format=%(refname)",
        "refs/divider/checkpoints/",
    ]);
    assert_eq!(refs.lines().count(), 4, "{refs}");
}

#[tokio::test(flavor = "multi_thread")]
async fn worktrees_keep_their_own_turns_and_the_sweep_removes_a_vanished_one() {
    let repo = Repo::new("svc-wt");
    let other = repo.root.parent().unwrap().join("other");
    repo.git(&["worktree", "add", "-q", other.to_str().unwrap()]);
    let other = std::fs::canonicalize(&other).unwrap();
    let svc = service("svc-wt");
    add_session(&svc, 1, "main-agent", &repo.root);
    add_session(&svc, 2, "wt-agent", &other);
    for sid in [1, 2] {
        svc.on_status(sid, st(AgentState::Working, 1)).await;
    }
    drained(&svc).await;
    std::fs::write(other.join("a.txt"), "in the worktree\n").unwrap();
    for sid in [1, 2] {
        svc.on_status(sid, st(AgentState::Done, 1)).await;
    }
    drained(&svc).await;
    let main_tree = tree_of(&svc, &repo).await;
    let wt_tree = svc.resolve(&other.display().to_string()).await.unwrap();
    let names = |tree: &Tree| -> Vec<String> {
        svc.turns(tree)
            .unwrap()
            .namespaces
            .iter()
            .map(|n| n.ns.clone())
            .collect()
    };
    assert_eq!(names(&main_tree), [ns(1)]);
    assert_eq!(names(&wt_tree), [ns(2)]);
    // The other worktree's turn is unknown here, for every operation.
    let scope = Scope::Turn { ns: ns(2), turn: 1 };
    assert_eq!(
        svc.list(&main_tree, &scope).unwrap_err().code,
        code::CHANGES_NO_SUCH_TURN
    );
    let e = svc
        .restore_blocking(
            &main_tree,
            &RestoreParams {
                root: main_tree.root.shown(),
                scope: scope.clone(),
                path: "a.txt".into(),
                expect: None,
                hunk: None,
                hunk_header: None,
            },
        )
        .unwrap_err();
    assert_eq!(e.code, code::CHANGES_NO_SUCH_TURN);
    assert_eq!(svc.list(&wt_tree, &scope).unwrap().entries.len(), 1);
    // Separate scratch indexes.
    let reg = sweep::registry(&svc.state);
    assert_eq!(reg.len(), 2);
    // The worktree goes away: its refs and state folder are swept.
    repo.git(&["worktree", "remove", "--force", other.to_str().unwrap()]);
    svc.sweep_all();
    assert_eq!(sweep::registry(&svc.state).len(), 1);
    let refs = repo.git(&[
        "for-each-ref",
        "--format=%(refname)",
        "refs/divider/checkpoints/",
    ]);
    assert!(refs.lines().all(|r| r.contains(&ns(1))), "{refs}");
    assert_eq!(refs.lines().count(), 2);
}
