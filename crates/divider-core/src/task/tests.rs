//! The write-back worker against the fake tracker over local HTTPS, with a
//! real git repository (data-model.md "State transitions", research R10).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use divider_proto::task::{
    Credential, EntryKind, EntryState, IssueRef, JiraApi, Outcome, PromptState, Secret,
    SessionState, Tracker, TrackerAuth, VaultKey, WriteBackSettings, WriteBackState,
};
use serde_json::json;

use super::git::tests::{git, repo, sh, temp};
use super::record::{FORMAT, Record};
use super::*;
use crate::testkit::tracker::{FakeTracker, Fault, JIRA_SITE};

/// Random per run: no file outside this run (a transcript, a binary) can
/// hold it, so a byte search for it finds only real leaks.
pub(crate) static JIRA_TOKEN: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    let mut b = [0u8; 12];
    getrandom::getrandom(&mut b).unwrap();
    format!(
        "ATATT3x{}",
        b.iter().map(|x| format!("{x:02x}")).collect::<String>()
    )
});

pub(crate) fn jira_basic() -> String {
    use base64::Engine;
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("kc@example.com:{}", *JIRA_TOKEN))
    )
}

pub(crate) fn jira_auth(hosts: &[&str]) -> TrackerAuth {
    TrackerAuth::Vault {
        tracker: Tracker::Jira,
        account: format!("jira:{JIRA_SITE}"),
        site: Some(JIRA_SITE.into()),
        email: Some("kc@example.com".into()),
        api: Some(JiraApi::Site),
        cloud_id: None,
        token: Secret::new(JIRA_TOKEN.clone()),
        hosts: hosts.iter().map(|h| (*h).to_owned()).collect(),
        key: VaultKey {
            item: "item-1".into(),
            name: "Jira".into(),
        },
    }
}

struct Env {
    root: PathBuf,
    repo: PathBuf,
    wt: PathBuf,
    base: String,
    tasks: Arc<Tasks>,
    fake: FakeTracker,
}

async fn env(name: &str) -> Env {
    let root = temp(&format!("svc-{name}"));
    let r = repo(&root);
    let g = git();
    let info = git::inspect(&g, &r).unwrap();
    let c = git::create(&g, &info, "PROJ-1-fix", &info.head_sha).unwrap();
    let paths = crate::paths::Paths::new(&root.join(".divider"), "0.0.1-0123456789abcdef");
    let vault = Vault::new(&paths, "lin");
    let fake = FakeTracker::start(&[jira_basic(), "Bearer gho_GHTOKEN".into()]).await;
    vault.set_test_network(fake.roots(), fake.resolve());
    fake.add_issue(
        "PROJ-1",
        "Fix login",
        json!({"type": "doc", "version": 1, "content": []}),
    );
    fake.state.lock().unwrap().transitions = vec![
        ("21".into(), "Start".into(), "In Progress".into()),
        ("31".into(), "Review it".into(), "In Review".into()),
    ];
    let tasks = Tasks::new(&paths, g, vault);
    Env {
        root,
        repo: info.main,
        wt: c.path,
        base: info.head_sha,
        tasks,
        fake,
    }
}

fn record(e: &Env, id: &str) -> Record {
    Record {
        format: FORMAT,
        id: id.into(),
        issue: IssueRef {
            tracker: Tracker::Jira,
            account: format!("jira:{JIRA_SITE}"),
            key: "PROJ-1".into(),
            url: format!("https://{JIRA_SITE}/browse/PROJ-1"),
        },
        title: "Fix login".into(),
        repo: e.repo.to_string_lossy().into_owned(),
        base: Some("main".into()),
        base_sha: e.base.clone(),
        branch: Some("PROJ-1-fix".into()),
        worktree: Some(e.wt.to_string_lossy().into_owned()),
        agent: vec!["claude".into()],
        created_branch: true,
        created_worktree: true,
        instance: e.tasks.instance.clone(),
        session: Some(1),
        session_state: SessionState::Running,
        exit_code: None,
        prompt: "p".into(),
        prompt_state: PromptState::Delivered,
        prompt_error: None,
        delivered_turn: Some(1),
        write_back: WriteBackSettings {
            finish_status: Some("In Review".into()),
            ..WriteBackSettings::default()
        },
        last_written_head: None,
        written: false,
        finish_transition_done: false,
        entries: Vec::new(),
        next_seq: 1,
        credential: Credential::Held,
        created_ms: 1,
        updated_ms: 1,
        extra: Default::default(),
    }
}

fn insert(e: &Env, r: Record, auth: Option<TrackerAuth>) {
    let mut st = e.tasks.state.lock().unwrap();
    if let Some(a) = auth {
        st.tokens.insert(r.id.clone(), a);
    }
    record::save(&e.tasks.dir, &r).unwrap();
    st.records.insert(r.id.clone(), r);
}

fn commit(dir: &Path, file: &str, msg: &str) {
    std::fs::write(dir.join(file), msg).unwrap();
    sh(dir, &["add", "."]);
    sh(dir, &["commit", "-qm", msg]);
}

/// Runs every due entry once (the worker loop without sleeping).
async fn run_due(e: &Env, id: &str) {
    let due: Vec<u32> = e
        .tasks
        .record(id)
        .unwrap()
        .entries
        .iter()
        .filter(|x| x.state == EntryState::Pending)
        .map(|x| x.seq)
        .collect();
    for seq in due {
        e.tasks.attempt(id, seq).await;
    }
}

fn entry(e: &Env, id: &str, kind: EntryKind) -> divider_proto::task::WriteBackEntry {
    e.tasks
        .record(id)
        .unwrap()
        .entries
        .into_iter()
        .rev()
        .find(|x| x.kind == kind)
        .unwrap()
}

fn make_due(e: &Env, id: &str) {
    e.tasks.update(id, |r| {
        for x in &mut r.entries {
            x.next_ms = 0;
        }
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn settle_posts_one_comment_and_the_finish_transition_and_not_again_without_commits() {
    let e = env("settle").await;
    commit(&e.wt, "b.txt", "Fix redirect after login");
    insert(&e, record(&e, "0000000a"), Some(jira_auth(&[JIRA_SITE])));
    e.tasks.settle_task("0000000a", Outcome::Done).await;
    let r = e.tasks.record("0000000a").unwrap();
    assert_eq!(r.entries.len(), 2);
    assert!(r.finish_transition_done && r.written);
    let c = &r.entries[0];
    assert_eq!(c.marker, "divider-task 0000000a#1");
    let facts = c.facts.as_ref().unwrap();
    assert_eq!(
        (facts.commits, facts.subjects.clone()),
        (1, vec!["Fix redirect after login".to_owned()])
    );
    run_due(&e, "0000000a").await;
    let comments = e.fake.comments("PROJ-1");
    assert_eq!(comments.len(), 1);
    let text = divider_tracker::adf::plain_text(&comments[0].body);
    assert!(
        text.contains("divider-task 0000000a#1") && text.contains("PROJ-1-fix"),
        "{text}"
    );
    assert_eq!(e.fake.status("PROJ-1"), "In Review");
    let info = e.tasks.info_of("0000000a").unwrap();
    assert_eq!(info.write_back.state, WriteBackState::Posted);
    assert!(
        info.write_back
            .last_link
            .unwrap()
            .contains("focusedCommentId=")
    );
    // Settling again without new commits posts nothing.
    e.tasks.settle_task("0000000a", Outcome::Done).await;
    assert_eq!(e.tasks.record("0000000a").unwrap().entries.len(), 2);
    // New commits: one more comment, no second transition.
    commit(&e.wt, "c.txt", "Add test");
    e.tasks.settle_task("0000000a", Outcome::Done).await;
    run_due(&e, "0000000a").await;
    assert_eq!(e.fake.comments("PROJ-1").len(), 2);
    assert_eq!(e.tasks.record("0000000a").unwrap().entries.len(), 3);
    // Every request carried the token only to the site, and was audited.
    assert!(e.fake.seen().iter().all(|s| s.host == JIRA_SITE));
    let audit = e.tasks.vault.audit_log().read(None, None);
    assert!(
        audit
            .iter()
            .any(|a| a.event == divider_proto::rpc::AuditEvent::TrackerUse
                && a.domain.as_deref() == Some(JIRA_SITE)
                && a.status == Some(201))
    );
    let log = std::fs::read(e.tasks.vault.audit_log().path()).unwrap();
    assert!(!String::from_utf8_lossy(&log).contains(JIRA_TOKEN.as_str()));
    let rec = std::fs::read(record::path(&e.tasks.dir, "0000000a")).unwrap();
    assert!(!String::from_utf8_lossy(&rec).contains(JIRA_TOKEN.as_str()));
    let _ = std::fs::remove_dir_all(&e.root);
}

#[tokio::test(flavor = "multi_thread")]
async fn server_error_then_success_and_a_cut_answer_post_once() {
    let e = env("retry").await;
    let mut r = record(&e, "0000000b");
    r.write_back.finish_status = None;
    insert(&e, r, Some(jira_auth(&[JIRA_SITE])));
    e.tasks.settle_task("0000000b", Outcome::Done).await;
    e.fake.fault(Fault::Status(503));
    run_due(&e, "0000000b").await;
    let c = entry(&e, "0000000b", EntryKind::Comment);
    assert_eq!((c.state, c.attempts), (EntryState::Pending, 1));
    assert!(c.next_ms >= now_ms() + 50_000, "about a minute later");
    assert_eq!(
        e.tasks.info_of("0000000b").unwrap().write_back.state,
        WriteBackState::Pending
    );
    // The tracker stores the comment but the answer is lost.
    e.fake.fault(Fault::CutAfterWrite);
    make_due(&e, "0000000b");
    run_due(&e, "0000000b").await;
    let c = entry(&e, "0000000b", EntryKind::Comment);
    assert_eq!(c.state, EntryState::Pending);
    assert!(c.in_flight, "outcome unknown");
    assert_eq!(e.fake.comments("PROJ-1").len(), 1);
    make_due(&e, "0000000b");
    run_due(&e, "0000000b").await;
    let c = entry(&e, "0000000b", EntryKind::Comment);
    assert_eq!(c.state, EntryState::Posted);
    assert_eq!(
        e.fake.comments("PROJ-1").len(),
        1,
        "the marker was found; no duplicate"
    );
    let _ = std::fs::remove_dir_all(&e.root);
}

#[tokio::test(flavor = "multi_thread")]
async fn rejected_token_waits_for_sign_in_until_armed() {
    let e = env("auth").await;
    let mut r = record(&e, "0000000c");
    r.write_back.finish_status = None;
    let mut bad = jira_auth(&[JIRA_SITE]);
    if let TrackerAuth::Vault { token, .. } = &mut bad {
        *token = Secret::new("wrong".into());
    }
    insert(&e, r, Some(bad));
    e.tasks.settle_task("0000000c", Outcome::Exited(0)).await;
    run_due(&e, "0000000c").await;
    let c = entry(&e, "0000000c", EntryKind::Comment);
    assert_eq!(c.state, EntryState::NeedsCredential);
    assert!(
        !e.tasks.holds_token("0000000c"),
        "a rejected token is forgotten"
    );
    let info = e.tasks.info_of("0000000c").unwrap();
    assert_eq!(
        (info.write_back.state, info.write_back.credential),
        (WriteBackState::NeedsCredential, Credential::Needs)
    );
    let armed = e
        .tasks
        .arm(divider_proto::task::TaskArmParams {
            auth: jira_auth(&[JIRA_SITE]),
            task: None,
        })
        .await
        .unwrap();
    assert_eq!(armed["armed"], json!(["0000000c"]));
    run_due(&e, "0000000c").await;
    assert_eq!(
        entry(&e, "0000000c", EntryKind::Comment).state,
        EntryState::Posted
    );
    let body = divider_tracker::adf::plain_text(&e.fake.comments("PROJ-1")[0].body);
    assert!(body.contains("exited with code 0"), "{body}");
    let _ = std::fs::remove_dir_all(&e.root);
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_transition_keeps_the_comment_and_lists_what_was_offered() {
    let e = env("transition").await;
    let mut r = record(&e, "0000000d");
    r.write_back.finish_status = Some("Shipped".into());
    insert(&e, r, Some(jira_auth(&[JIRA_SITE])));
    e.tasks.settle_task("0000000d", Outcome::FinishNow).await;
    run_due(&e, "0000000d").await;
    assert_eq!(
        entry(&e, "0000000d", EntryKind::Comment).state,
        EntryState::Posted
    );
    let t = entry(&e, "0000000d", EntryKind::FinishTransition);
    assert_eq!(t.state, EntryState::Failed);
    assert_eq!(t.last_error.as_deref(), Some("no transition to 'Shipped'"));
    assert_eq!(
        t.transitions_available,
        Some(vec!["Start".into(), "Review it".into()])
    );
    let info = e.tasks.info_of("0000000d").unwrap();
    assert_eq!(info.write_back.state, WriteBackState::Failed);
    assert_eq!(e.fake.comments("PROJ-1").len(), 1);
    let _ = std::fs::remove_dir_all(&e.root);
}

#[tokio::test(flavor = "multi_thread")]
async fn not_found_fails_at_once_and_72_hours_end_retries() {
    let e = env("fail").await;
    let mut r = record(&e, "0000000e");
    r.write_back.finish_status = None;
    r.issue.key = "PROJ-404".into();
    insert(&e, r, Some(jira_auth(&[JIRA_SITE])));
    e.tasks.settle_task("0000000e", Outcome::Done).await;
    run_due(&e, "0000000e").await;
    let c = entry(&e, "0000000e", EntryKind::Comment);
    assert_eq!(c.state, EntryState::Failed);
    assert!(c.last_error.unwrap().contains("not found"));
    // A temporary failure after 72 h fails too.
    let mut r = record(&e, "0000000f");
    r.write_back.finish_status = None;
    insert(&e, r, Some(jira_auth(&[JIRA_SITE])));
    e.tasks.settle_task("0000000f", Outcome::Done).await;
    e.tasks.update("0000000f", |r| r.entries[0].first_ms = 1);
    e.fake.fault(Fault::RateLimit(30));
    run_due(&e, "0000000f").await;
    assert_eq!(
        entry(&e, "0000000f", EntryKind::Comment).state,
        EntryState::Failed
    );
    // `task.retry` makes it pending again with a fresh window.
    e.tasks.retry("0000000f").unwrap();
    let c = entry(&e, "0000000f", EntryKind::Comment);
    assert_eq!(c.state, EntryState::Pending);
    assert!(c.first_ms > 1);
    let _ = std::fs::remove_dir_all(&e.root);
}

#[tokio::test(flavor = "multi_thread")]
async fn domain_gate_refuses_before_connecting() {
    let e = env("domain").await;
    let mut r = record(&e, "00000010");
    r.write_back.finish_status = None;
    insert(&e, r, Some(jira_auth(&["api.atlassian.com"])));
    e.tasks.settle_task("00000010", Outcome::Done).await;
    run_due(&e, "00000010").await;
    let c = entry(&e, "00000010", EntryKind::Comment);
    assert_eq!(c.state, EntryState::Failed);
    assert!(
        c.last_error
            .unwrap()
            .contains("may not be sent to acme.atlassian.net")
    );
    assert!(e.fake.seen().is_empty(), "no connection was made");
    let _ = std::fs::remove_dir_all(&e.root);
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn github_through_gh_posts_with_a_hidden_marker() {
    use std::os::unix::fs::PermissionsExt;
    let e = env("gh").await;
    e.fake.add_issue("o/r#12", "Crash", json!("Body"));
    let gh = e.root.join("fake-gh");
    std::fs::write(&gh, "#!/bin/sh\necho gho_GHTOKEN\n").unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    e.tasks.set_gh(gh::GhCommand::Program(vec![
        gh.to_string_lossy().into_owned(),
    ]));
    let mut r = record(&e, "00000011");
    r.issue = IssueRef {
        tracker: Tracker::Github,
        account: "github.com".into(),
        key: "o/r#12".into(),
        url: "https://github.com/o/r/issues/12".into(),
    };
    r.write_back.finish_status = None;
    r.credential = Credential::Gh;
    insert(&e, r, None);
    e.tasks.settle_task("00000011", Outcome::Done).await;
    run_due(&e, "00000011").await;
    let c = entry(&e, "00000011", EntryKind::Comment);
    assert_eq!(c.state, EntryState::Posted, "{:?}", c.last_error);
    let body = e.fake.comments("o/r#12")[0]
        .body
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        body.ends_with("<!-- divider-task 00000011#1 -->\n"),
        "{body}"
    );
    assert!(c.link.unwrap().contains("#issuecomment-"));
    let _ = std::fs::remove_dir_all(&e.root);
}

#[test]
fn write_back_state_precedence() {
    let root = temp("prec");
    let paths = crate::paths::Paths::new(&root, "x");
    let _ = paths;
    let mut r = super::record::tests::sample("0a1b2c3d", "me");
    let i = |r: &Record| info(r, None, true, None).write_back.state;
    assert_eq!(i(&r), WriteBackState::Idle);
    let s = Settle {
        since_ms: Some(1),
        error: false,
    };
    assert_eq!(
        info(&r, Some(&s), true, None).write_back.state,
        WriteBackState::Settling
    );
    push_entry(
        &mut r,
        EntryKind::Comment,
        None,
        None,
        EntryState::Posted,
        1,
    );
    r.entries[0].posted_ms = Some(5);
    assert_eq!(i(&r), WriteBackState::Posted);
    push_entry(
        &mut r,
        EntryKind::Comment,
        None,
        None,
        EntryState::Pending,
        1,
    );
    assert_eq!(i(&r), WriteBackState::Pending);
    push_entry(
        &mut r,
        EntryKind::FinishTransition,
        None,
        None,
        EntryState::NeedsCredential,
        1,
    );
    assert_eq!(i(&r), WriteBackState::NeedsCredential);
    push_entry(
        &mut r,
        EntryKind::StartTransition,
        None,
        None,
        EntryState::Failed,
        1,
    );
    assert_eq!(i(&r), WriteBackState::Failed);
    // A later posted entry of the same kind supersedes a failure.
    push_entry(
        &mut r,
        EntryKind::StartTransition,
        None,
        None,
        EntryState::Posted,
        1,
    );
    assert_eq!(i(&r), WriteBackState::NeedsCredential);
    r.write_back.enabled = false;
    assert_eq!(i(&r), WriteBackState::Off);
    assert_eq!(
        info(&r, None, false, None).write_back.credential,
        Credential::Needs
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn addressing_by_id_key_or_branch() {
    let mut a = super::record::tests::sample("0000000a", "me");
    let mut b = super::record::tests::sample("0000000b", "me");
    b.issue.key = "PROJ-2".into();
    b.branch = Some("PROJ-2-x".into());
    assert_eq!(
        find_in([&a, &b].into_iter(), "0000000b").unwrap(),
        "0000000b"
    );
    assert_eq!(find_in([&a, &b].into_iter(), "PROJ-2").unwrap(), "0000000b");
    assert_eq!(
        find_in([&a, &b].into_iter(), "PROJ-2-x").unwrap(),
        "0000000b"
    );
    a.issue.key = "PROJ-2".into();
    let e = find_in([&a, &b].into_iter(), "PROJ-2").unwrap_err();
    assert!(e.message.contains("0000000a") && e.message.contains("0000000b"));
    assert_eq!(
        find_in([&a].into_iter(), "nope").unwrap_err().code,
        code::TASK_NOT_FOUND
    );
}
