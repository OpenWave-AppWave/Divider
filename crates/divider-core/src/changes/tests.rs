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
    drained_within(svc, Duration::from_secs(20)).await;
}

async fn drained_within(svc: &ChangesService, limit: Duration) {
    let end = Instant::now() + limit;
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

// ---- long runs (T035) ---------------------------------------------------

/// A packed repository of `n` committed files (`d<k>/f<i>.txt`) and a
/// 2,000-line `big.txt`.
fn big_repo(name: &str, n: usize) -> Repo {
    let repo = Repo::unborn(name);
    for i in 0..n {
        repo.write(&format!("d{}/f{i}.txt", i / 1000), format!("file {i}\n"));
    }
    repo.write("big.txt", lines("line"));
    repo.commit("fixture");
    repo.git(&["repack", "-adq"]);
    repo
}

fn lines(word: &str) -> String {
    (0..2000).map(|i| format!("{word} {i}\n")).collect()
}

fn rss_kib() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("VmRSS:"))
        .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
        .unwrap_or(0)
}

/// Removes this process's scratch folders named `divider-ch-long-*`.
fn remove_long_scratch() {
    let suffix = format!("-{}", std::process::id());
    for e in std::fs::read_dir(std::env::temp_dir()).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with("divider-ch-long-") && name.ends_with(&suffix) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// SC-001, SC-003, SC-009: a warm end capture at 10,000 and 100,000
/// files, the "since last commit" list and a 2,000-line diff at 100,000
/// files, and the memory of three watched 10,000-file trees. About 1 GB
/// under the temp dir while it runs.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored; a 100,000-file fixture"]
async fn large_repositories_meet_the_budgets() {
    let long = Duration::from_secs(600);
    for n in [10_000usize, 100_000] {
        let t = Instant::now();
        let repo = big_repo(&format!("long-{n}"), n);
        eprintln!("{n} files: fixture in {:?}", t.elapsed());
        let svc = service(&format!("long-{n}"));
        add_session(&svc, 1, "claude-1", &repo.root);
        // Turn 1 seeds the scratch index; turn 2's captures are warm.
        let t = Instant::now();
        svc.on_status(1, st(AgentState::Working, 1)).await;
        drained_within(&svc, long).await;
        eprintln!("{n} files: first (cold) capture {:?}", t.elapsed());
        svc.on_status(1, st(AgentState::Done, 1)).await;
        svc.on_status(1, st(AgentState::Working, 2)).await;
        drained_within(&svc, long).await;
        repo.write("big.txt", lines("LINE"));
        for i in 0..10 {
            repo.write(&format!("d0/f{i}.txt"), "changed\n");
        }
        let t = Instant::now();
        svc.on_status(1, st(AgentState::Done, 2)).await;
        drained_within(&svc, long).await;
        let capture = t.elapsed();
        let tree = tree_of(&svc, &repo).await;
        svc.list(&tree, &Scope::Head).unwrap();
        let t = Instant::now();
        let l = svc.list(&tree, &Scope::Head).unwrap();
        let list = t.elapsed();
        assert_eq!(l.entries.len(), 11);
        let t = Instant::now();
        let (_, patch) = svc
            .file_diff(
                &tree,
                &DiffParams {
                    root: tree.root.shown(),
                    scope: Scope::Head,
                    path: "big.txt".into(),
                    old_path: None,
                },
            )
            .unwrap();
        let diff = t.elapsed();
        assert!(String::from_utf8(patch).unwrap().contains("+LINE 1999\n"));
        eprintln!(
            "{n} files: warm end capture {capture:?}, head list {list:?}, 2,000-line diff {diff:?}"
        );
        if n == 10_000 {
            assert!(capture <= Duration::from_millis(300), "SC-003: {capture:?}");
        } else {
            assert!(capture <= Duration::from_secs(2), "SC-003: {capture:?}");
            assert!(list <= Duration::from_secs(1), "SC-001 list: {list:?}");
            assert!(diff <= Duration::from_millis(500), "SC-001 diff: {diff:?}");
        }
        remove_long_scratch();
    }
    // SC-009: three watched 10,000-file trees.
    let svc = service("long-watch");
    let mut trees = Vec::new();
    let mut repos = Vec::new();
    for i in 0..3 {
        let repo = big_repo(&format!("long-w{i}"), 10_000);
        trees.push(tree_of(&svc, &repo).await);
        repos.push(repo);
    }
    let out: Outbox = tokio::sync::mpsc::unbounded_channel().0;
    tokio::time::sleep(Duration::from_secs(1)).await;
    let before = rss_kib();
    for t in &trees {
        svc.watch(1, &out, t).unwrap();
    }
    tokio::time::sleep(Duration::from_secs(10)).await;
    let watched = rss_kib();
    svc.release_conn(1);
    tokio::time::sleep(Duration::from_secs(5)).await;
    let after = rss_kib();
    eprintln!(
        "SC-009: RSS {before} KiB, {watched} KiB with three watched trees, {after} KiB after unwatch"
    );
    assert!(watched.saturating_sub(before) < 20 << 10, "SC-009");
    remove_long_scratch();
}

/// SC-004, SC-005, SC-007: 250 turns of interleaved captures, lists and
/// restores while the owner commits in a loop; 50 hook-path turns with a
/// write right after each acknowledgement; 20 handovers at random points
/// of a turn. Every turn shows exactly its own change.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored"]
async fn interleaving_hooks_and_handovers_keep_every_turn() {
    // SC-004.
    let repo = Repo::new("long-mix");
    let svc = service("long-mix");
    add_session(&svc, 1, "claude-1", &repo.root);
    let tree = tree_of(&svc, &repo).await;
    let owner = testkit::OwnerLoop::start(&repo.root);
    let t = Instant::now();
    for turn in 1..=250u64 {
        svc.on_status(1, st(AgentState::Working, turn)).await;
        drained(&svc).await;
        repo.write("agent.txt", format!("{turn}\n"));
        svc.on_status(1, st(AgentState::Done, turn)).await;
        drained(&svc).await;
        let scope = Scope::Turn { ns: ns(1), turn };
        let l = svc.list(&tree, &scope).unwrap();
        assert!(
            l.entries.iter().any(|e| e.path == "agent.txt"),
            "turn {turn}: {:?}",
            l.entries
        );
        svc.list(&tree, &Scope::Head).unwrap();
        let expect = repo.git(&["hash-object", "agent.txt"]).trim().to_owned();
        svc.restore_blocking(
            &tree,
            &RestoreParams {
                root: tree.root.shown(),
                scope,
                path: "agent.txt".into(),
                expect: Some(expect),
                hunk: None,
                hunk_header: None,
            },
        )
        .unwrap();
        assert!(!repo.exists("agent.txt"), "turn {turn} restored");
    }
    let commits = owner.stop();
    eprintln!(
        "SC-004: 500 captures, 500 lists, 250 restores in {:?}; {commits} owner commits, no lock hit",
        t.elapsed()
    );

    // SC-005.
    let repo = Repo::new("long-hook");
    let svc = service("long-hook");
    add_session(&svc, 1, "claude-1", &repo.root);
    let tree = tree_of(&svc, &repo).await;
    let mut slowest = Duration::ZERO;
    for turn in 1..=50u64 {
        let (s2, started) = (svc.clone(), Instant::now());
        let wait = tokio::spawn(async move { s2.wait_start(1, turn).await });
        svc.on_status(1, st(AgentState::Working, turn)).await;
        wait.await.unwrap();
        slowest = slowest.max(started.elapsed());
        repo.write(&format!("hook{turn}.txt"), "x\n");
        svc.on_status(1, st(AgentState::Done, turn)).await;
    }
    drained(&svc).await;
    for turn in 1..=50u64 {
        let l = svc.list(&tree, &Scope::Turn { ns: ns(1), turn }).unwrap();
        let paths: Vec<&str> = l.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, [format!("hook{turn}.txt").as_str()], "turn {turn}");
    }
    eprintln!("SC-005: 50 hook turns, slowest acknowledgement {slowest:?}");
    assert!(slowest < HOOK_WAIT, "{slowest:?}");

    // SC-007.
    let repo = Repo::new("long-ho");
    let mut cur = service("long-ho-0");
    add_session(&cur, 1, "claude-1", &repo.root);
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut points = [0; 3];
    for k in 1..=20u64 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        // 0: before the start is captured, 1: mid-turn, 2: at the end.
        let point = (seed % 3) as usize;
        points[point] += 1;
        let file = format!("ho{k}.txt");
        cur.on_status(1, st(AgentState::Working, k)).await;
        let mut now = st(AgentState::Working, k);
        if point >= 1 {
            drained(&cur).await;
            repo.write(&file, "x\n");
        }
        if point == 2 {
            cur.on_status(1, st(AgentState::Done, k)).await;
            now = st(AgentState::Done, k);
        }
        cur.quiesce().await;
        let next = service(&format!("long-ho-{k}"));
        add_session(&next, 1, "claude-1", &repo.root);
        next.adopted([1]);
        next.on_status(1, now).await;
        drained(&next).await;
        if point == 0 {
            repo.write(&file, "x\n");
        }
        if point < 2 {
            next.on_status(1, st(AgentState::Done, k)).await;
            drained(&next).await;
        }
        cur = next;
    }
    let tree = tree_of(&cur, &repo).await;
    for k in 1..=20u64 {
        let l = cur
            .list(&tree, &Scope::Turn { ns: ns(1), turn: k })
            .unwrap();
        let paths: Vec<&str> = l.entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, [format!("ho{k}.txt").as_str()], "turn {k}");
        assert!(cur.turn_refs(&tree, &ns(1), k).unwrap().end.is_some());
    }
    let refs = repo.git(&[
        "for-each-ref",
        "--format=%(refname)",
        "refs/divider/checkpoints/",
    ]);
    assert_eq!(refs.lines().count(), 40, "{refs}");
    eprintln!("SC-007: 20 handovers (points {points:?}), every turn complete, no duplicate ref");
    remove_long_scratch();
}

/// SC-008: the timeline of 50 namespaces × 200 turns answers within 1 s
/// (asserted in release builds);
/// one sweep removes the ended namespaces older than 7 days and keeps the
/// live ones.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored"]
async fn the_timeline_of_fifty_namespaces_and_the_sweep() {
    use std::io::Write as _;
    let repo = Repo::new("long-tl");
    let svc = service("long-tl");
    let tree = tree_of(&svc, &repo).await;
    let head = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    let tree_id = repo.git(&["rev-parse", "HEAD^{tree}"]).trim().to_owned();
    let objects = testkit::scratch("long-tl-objects");
    let now = crate::now_ms();
    let (mut paths, mut refs) = (String::new(), Vec::new());
    for j in 0..50u64 {
        // 25 live sessions of this daemon, 25 ended ones of another.
        let live = j < 25;
        let (lineage, sid) = if live {
            (LINEAGE, j + 1)
        } else {
            ("fedcba9876543210", j + 1)
        };
        if live {
            add_session(&svc, sid, &format!("agent-{j}"), &repo.root);
        }
        let time = if live { now } else { now - 8 * sweep::DAY_MS };
        for turn in 1..=200u64 {
            for edge in [Edge::Start, Edge::End] {
                let meta = Meta {
                    ns: format!("{lineage}-{sid}"),
                    name: format!("agent-{j}"),
                    agent: Some("claude".into()),
                    turn,
                    edge: Some(edge),
                    time_ms: time + turn,
                    worktree: tree.root.shown(),
                    head: Some(head.clone()),
                    stats: Some((1, 1, 0)),
                    ..Meta::default()
                };
                let p = objects.join(refs.len().to_string());
                std::fs::write(
                    &p,
                    format!(
                        "tree {tree_id}\nauthor Divider <d@localhost> 0 +0000\n\
                         committer Divider <d@localhost> 0 +0000\n\n{}",
                        meta.message()
                    ),
                )
                .unwrap();
                paths.push_str(&format!("{}\n", p.display()));
                refs.push(meta.refname());
            }
        }
    }
    let piped = |args: &[&str], input: String| {
        let mut c = testkit::owner_cmd(&repo.root, args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = c.stdin.take().unwrap();
        let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()).unwrap());
        let out = c.wait_with_output().unwrap();
        writer.join().unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    let ids = piped(
        &["hash-object", "-t", "commit", "-w", "--stdin-paths"],
        paths,
    );
    let updates: String = refs
        .iter()
        .zip(ids.lines())
        .map(|(r, id)| format!("create {r} {id}\n"))
        .collect();
    piped(&["update-ref", "--stdin"], updates);
    svc.turns(&tree).unwrap();
    let t = Instant::now();
    let timeline = svc.turns(&tree).unwrap();
    let took = t.elapsed();
    assert_eq!(timeline.namespaces.len(), 50);
    assert!(timeline.namespaces.iter().all(|n| n.turns.len() == 200));
    let t = Instant::now();
    svc.sweep_tree(&tree);
    let swept = t.elapsed();
    let left = repo.git(&[
        "for-each-ref",
        "--format=%(refname)",
        "refs/divider/checkpoints/",
    ]);
    assert_eq!(left.lines().count(), 25 * 400);
    assert!(left.lines().all(|r| r.contains(LINEAGE)));
    eprintln!("SC-008: timeline of 50 × 200 turns in {took:?}; sweep of 10,000 refs in {swept:?}");
    if !cfg!(debug_assertions) {
        assert!(took <= Duration::from_secs(1), "SC-008: {took:?}");
    }
    remove_long_scratch();
}
