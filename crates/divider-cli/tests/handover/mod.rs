//! Spec 009 end to end through the throwaway sshd: a daemon of build 1
//! with sessions hands them to build 2 when a build-2 client connects
//! (contracts/handover.md). Build 2 is the same binary with bytes
//! appended, so it installs as another instance (`<version>-<sha16>`).

use std::time::{Duration, Instant};

use divider_client::{
    AgentState, Client, CreateOptions, CreateParams, SendParams, SessionState, StatusEvent,
};
use divider_core::testkit::{Workload, assert_same, state, visible, with_probes, workload};
use divider_core::vt::new_terminal;

use super::common::{self, COLS, ROWS, Screen, create, next_status};
use super::sshd::{Home, Sshd, no_prompts};

/// Client options for build `tag` (build 1 is the plain binary).
fn build_options(sshd: &Sshd, home: &Home, tag: &str) -> divider_client::ConnectOptions {
    let mut opts = sshd.options(home);
    if !tag.is_empty() {
        opts.host_binaries = Some(common::second_build(&sshd.dir, tag));
    }
    opts
}

async fn connect_build(sshd: &Sshd, home: &Home, tag: &str) -> Client {
    Client::connect(build_options(sshd, home, tag), no_prompts())
        .await
        .expect("connect")
}

/// Waits until `check` holds for the session list (20 s).
async fn list_until(
    client: &Client,
    what: &str,
    check: impl Fn(&[divider_client::SessionInfo]) -> bool,
) -> Vec<divider_client::SessionInfo> {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(list) = client.list_sessions().await
            && check(&list)
        {
            return list;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn handover_keeps_sessions_programs_and_streams() {
    let mut sshd = Sshd::start();
    let home = sshd.home("handover", &[], "", true);
    let old = connect_build(&sshd, &home, "").await;
    let old_install = old.connect_report().unwrap().install_id;
    let daemon = old.info().pid;
    let lineage = old.info().lineage.clone();
    assert!(!lineage.is_empty());

    // A workload streaming into an attached client, compared to a reference.
    let data = with_probes(&workload(Workload::ALL[1], 7, 400, COLS, ROWS), 7);
    let shown = visible(&data);
    let mut reference = new_terminal(COLS, ROWS).unwrap();
    reference.vt_write(&shown);
    let fifo = home.dir.join("w.fifo");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    let w = create(
        &old,
        "w",
        &[
            "sh",
            "-c",
            &format!("stty raw -echo; cat {}; exec sleep 600", fifo.display()),
        ],
    )
    .await;
    let mut att = old.attach("w", COLS, ROWS).await.unwrap();
    let mut screen = Screen::new();
    let writer_data = data.clone();
    let writer = std::thread::spawn(move || {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
        for c in writer_data.chunks(writer_data.len().div_ceil(40)) {
            f.write_all(c).unwrap();
            std::thread::sleep(Duration::from_millis(50));
        }
    });

    // A fake agent (cat echoes its OSC 7501 reports), a helper of it, a
    // program that records any signal, and a shell for the CLI.
    let agent = create(&old, "agent", &["sh", "-c", "stty raw -echo; exec cat"]).await;
    let agent_att = old.attach("agent", COLS, ROWS).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    agent_att.send_input(b"\x1b]7501;state=working:app=fake\x07");
    let mut opts = CreateOptions::default();
    opts.parent = Some(agent.id);
    let helper = old
        .create_session_with(
            CreateParams {
                name: Some("helper".into()),
                command: vec!["sleep".into(), "600".into()],
                cwd: None,
                cols: COLS,
                rows: ROWS,
            },
            opts,
        )
        .await
        .unwrap();
    let sigs = home.dir.join("signals");
    let trap = format!(
        "for s in HUP INT TERM QUIT USR1 USR2 PIPE CONT; do trap \"echo $s >> {}\" $s; done; \
         while :; do sleep 0.1; done",
        sigs.display()
    );
    create(&old, "trap", &["sh", "-c", &trap]).await;
    create(&old, "cli", &["sh"]).await;
    list_until(&old, "the agent working", |l| {
        l.iter()
            .any(|s| s.name == "agent" && s.status.state == AgentState::Working)
    })
    .await;
    let before = old.list_sessions().await.unwrap();
    let programs = common::children_of(daemon);
    assert_eq!(
        programs.len(),
        before.len(),
        "one program per session: {:?} vs {:?}",
        programs
            .iter()
            .map(|p| common::exe_of(*p))
            .collect::<Vec<_>>(),
        before.iter().map(|s| &s.name).collect::<Vec<_>>()
    );
    let screens_before: Vec<String> = {
        let mut v = Vec::new();
        for name in ["agent", "trap"] {
            v.push(old.read_session(name, None).await.unwrap().text);
        }
        v
    };

    // Some output reaches the client, then build 2 connects.
    let until = tokio::time::Instant::now() + Duration::from_millis(600);
    while let Ok(Some(ev)) = tokio::time::timeout_at(until, att.next()).await {
        screen.apply(&ev);
    }
    let started = Instant::now();
    let new = connect_build(&sshd, &home, "b2").await;
    println!(
        "build 2 connected (with handover) in {:?}",
        started.elapsed()
    );
    let new_install = new.connect_report().unwrap().install_id;
    assert_ne!(new_install, old_install);
    let info = new.info();
    assert_eq!(info.instance, new_install, "build 2's daemon answers");
    assert_eq!(info.pid, daemon, "the same process, now build 2");
    assert_eq!(info.lineage, lineage, "the same sessions");
    assert!(
        common::exe_of(daemon).contains(&new_install),
        "no process of build 1 remains"
    );
    assert!(info.other_daemons.is_empty(), "{:?}", info.other_daemons);
    assert!(
        !home
            .dir
            .join(format!(".divider/run/{old_install}/daemon.pid"))
            .exists()
    );

    // Same sessions, programs untouched.
    let after = new.list_sessions().await.unwrap();
    let key = |l: &[divider_client::SessionInfo]| {
        let mut v: Vec<_> = l
            .iter()
            .map(|s| {
                (
                    s.id,
                    s.name.clone(),
                    s.command.clone(),
                    s.created_ms,
                    s.parent,
                )
            })
            .collect();
        v.sort();
        v
    };
    assert_eq!(key(&after), key(&before));
    assert_eq!(
        common::children_of(daemon),
        programs,
        "program pids unchanged"
    );
    assert!(!sigs.exists(), "a program received a signal");
    let agent_now = after.iter().find(|s| s.name == "agent").unwrap();
    assert_eq!(agent_now.status.state, AgentState::Working);
    assert_eq!(agent_now.status.turn, 1);
    assert_eq!(
        after.iter().find(|s| s.name == "helper").unwrap().parent,
        Some(agent.id)
    );
    for (name, text) in ["agent", "trap"].iter().zip(&screens_before) {
        assert_eq!(&new.read_session(name, None).await.unwrap().text, text);
    }

    // The attached build-1 client resumed by itself: exact, no gap.
    common::serving(&old, &new_install).await;
    writer.join().unwrap();
    screen.follow_to(&mut att, shown.len() as u64).await;
    assert_same(
        &state(&screen.term),
        &state(&reference),
        "client attached across the handover vs reference",
    );
    assert_eq!(
        screen.snapshots, 1,
        "only the first attach; resumed by replay"
    );
    assert_eq!(old.info().instance, new_install);

    // Status keeps flowing; a new task is a new turn.
    let mut feed = new.subscribe_status().await.unwrap();
    let _ = next_status(&mut feed).await;
    let agent_att = old.attach("agent", COLS, ROWS).await.unwrap();
    agent_att.send_input(b"\x1b]7501;state=done:app=fake\x07");
    agent_att.send_input(b"\x1b]7501;state=working:app=fake\x07");
    loop {
        if let StatusEvent::Changed { session, status } = next_status(&mut feed).await
            && session == agent.id
            && status.state == AgentState::Working
        {
            assert_eq!(status.turn, 2);
            break;
        }
    }

    // `divider` of build 1 inside a session reaches the new daemon.
    let out = home.dir.join("ls.txt");
    new.send_text(SendParams {
        session: "cli".into(),
        text: format!("divider ls > {}", out.display()),
        force: false,
        timeout_ms: None,
    })
    .await
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !std::fs::read_to_string(&out).is_ok_and(|s| s.contains("helper")) {
        assert!(Instant::now() < deadline, "divider ls inside a session");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // New sessions continue the ids; helpers still end with their parent.
    let next = create(&new, "fresh", &["sleep", "600"]).await;
    assert!(next.id > before.iter().map(|s| s.id).max().unwrap());
    new.kill_session("agent").await.unwrap();
    list_until(&new, "the helper ended with its parent", |l| {
        !l.iter().any(|s| s.id == helper.id)
    })
    .await;
    assert!(
        new.list_sessions()
            .await
            .unwrap()
            .iter()
            .any(|s| s.id == w.id)
    );
    assert!(
        new.list_sessions()
            .await
            .unwrap()
            .iter()
            .all(|s| s.state == SessionState::Running)
    );
}

/// SC-002: ten busy sessions move within 3 s (asserted for optimised
/// builds; debug builds print the time).
#[tokio::test(flavor = "multi_thread")]
async fn handover_of_ten_busy_sessions_is_quick_and_complete() {
    let mut sshd = Sshd::start();
    let home = sshd.home("busy", &[], "", true);
    let old = connect_build(&sshd, &home, "").await;
    let daemon = old.info().pid;
    for i in 0..10 {
        create(
            &old,
            &format!("busy{i}"),
            &[
                "sh",
                "-c",
                "i=0; while :; do i=$((i+1)); echo line $i of a busy session; done",
            ],
        )
        .await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let programs = common::children_of(daemon);
    let new = connect_build(&sshd, &home, "b2").await;
    assert_eq!(new.info().pid, daemon);
    assert_eq!(new.list_sessions().await.unwrap().len(), 10);
    let now = common::children_of(daemon);
    assert_eq!(
        now,
        programs,
        "program pids unchanged: {:?}",
        now.iter().map(|p| common::exe_of(*p)).collect::<Vec<_>>()
    );
    let log = |id: &str| {
        std::fs::read_to_string(home.dir.join(format!(".divider/log/daemon-{id}.log")))
            .unwrap_or_default()
    };
    let start = common::log_number(&log(&old.connect_report().unwrap().install_id), "(start ");
    let serving = common::log_number(&log(&new.connect_report().unwrap().install_id), "(serving ");
    let took = serving - start;
    println!("SC-002: handover of 10 busy sessions took {took} ms (sessions paused)");
    if !cfg!(debug_assertions) {
        assert!(took < 3000, "{took} ms");
    }
    // Output continues in every session.
    let seq: Vec<u64> = new
        .list_sessions()
        .await
        .unwrap()
        .iter()
        .map(|s| s.seq)
        .collect();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let later = new.list_sessions().await.unwrap();
    assert!(later.iter().zip(&seq).all(|(s, before)| s.seq > *before));
}

/// FR-010: concurrent first connects of build 2 make one handover.
#[tokio::test(flavor = "multi_thread")]
async fn concurrent_build_two_connects_make_one_handover() {
    let mut sshd = Sshd::start();
    let home = sshd.home("conc", &[], "", true);
    let old = connect_build(&sshd, &home, "").await;
    let daemon = old.info().pid;
    create(&old, "s", &["sleep", "600"]).await;
    let opts = build_options(&sshd, &home, "b2");
    let mut tasks = Vec::new();
    for _ in 0..5 {
        let opts = opts.clone();
        tasks.push(tokio::spawn(async move {
            Client::connect(opts, no_prompts()).await.expect("connect")
        }));
    }
    for t in tasks {
        let c = t.await.unwrap();
        assert_eq!(c.info().pid, daemon);
        assert_eq!(c.list_sessions().await.unwrap().len(), 1);
    }
    assert_eq!(super::sshd::daemon_pids(&home.dir), vec![daemon as i32]);
}

/// SC-003: five handovers in a row; every old endpoint keeps working.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored"]
async fn chained_handovers_keep_everything() {
    let mut sshd = Sshd::start();
    let home = sshd.home("chain", &[], "", true);
    let first = connect_build(&sshd, &home, "").await;
    let daemon = first.info().pid;
    create(
        &first,
        "c",
        &["sh", "-c", "while :; do echo tick; sleep 0.1; done"],
    )
    .await;
    let programs = common::children_of(daemon);
    let mut installs = vec![first.connect_report().unwrap().install_id];
    let mut clients = vec![first];
    for n in 2..=6 {
        let c = connect_build(&sshd, &home, &format!("b{n}")).await;
        assert_eq!(c.info().pid, daemon);
        installs.push(c.connect_report().unwrap().install_id);
        clients.push(c);
    }
    assert_eq!(common::children_of(daemon), programs);
    for (c, install) in clients.iter().zip(&installs) {
        // Every build's client reconnected (through its own endpoint).
        let last = installs.last().unwrap();
        common::serving(c, last).await;
        let list = c.list_sessions().await.unwrap();
        assert_eq!(list.len(), 1, "client of {install}");
        let ep = common::endpoint_client(home.dir.join(format!(".divider/run/{install}/d.sock")))
            .await
            .unwrap();
        assert_eq!(ep.info().pid, daemon, "endpoint of {install}");
    }
}

/// Spec 019 T043 (SC-002): a session prints 1..200,000 while a handover runs; afterwards its
/// journal holds every number exactly once, in order.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored"]
async fn history_journal_survives_a_handover_flood() {
    use divider_client::history::SourceId;
    let mut sshd = Sshd::start();
    let home = sshd.home("hflood", &[], "", true);
    let old = connect_build(&sshd, &home, "").await;
    let lineage = old.lineage();
    let s = create(
        &old,
        "flood",
        &["sh", "-c", "sleep 1; seq 1 200000; exec sleep 600"],
    )
    .await;
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let new = connect_build(&sshd, &home, "b2").await;
    assert_eq!(new.info().lineage, lineage, "handed over");
    // The last number on screen, then the end writes the screen into the journal.
    let source = SourceId::session(&lineage, s.id);
    let deadline = Instant::now() + Duration::from_secs(120);
    while !new
        .read_session(&s.id.to_string(), None)
        .await
        .is_ok_and(|r| r.text.lines().any(|l| l.trim() == "200000"))
    {
        assert!(Instant::now() < deadline, "the flood never ended");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    new.kill_session(&s.id.to_string()).await.unwrap();
    let mut texts: Vec<String> = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        texts.clear();
        let mut from = 1;
        loop {
            let r = new.history_read(&source, from, 2000).await.unwrap();
            let Some(last) = r.lines.last() else { break };
            from = last.pos + 1;
            texts.extend(r.lines.into_iter().map(|l| l.text));
            if !r.more_after {
                break;
            }
        }
        if texts.last().is_some_and(|t| t == "200000") {
            break;
        }
        assert!(Instant::now() < deadline, "the journal never ended");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let expected: Vec<String> = (1..=200_000).map(|n: u32| n.to_string()).collect();
    assert_eq!(texts.len(), expected.len(), "every number exactly once");
    assert!(texts == expected, "in order, none twice");
}

/// Spec 012 T022 (SC-007): pasted files keep their paths and deadlines
/// across a handover; an upload cut by it ends with one file, one paste.
#[tokio::test(flavor = "multi_thread")]
async fn pastes_survive_a_handover() {
    use divider_client::PasteUpload;
    let mut sshd = Sshd::start();
    let home = sshd.home("hpaste", &[], "", true);
    let old = connect_build(&sshd, &home, "").await;
    let lineage = old.lineage();
    let typed = home.dir.join("typed");
    let rec = create(
        &old,
        "rec",
        &[
            "sh",
            "-c",
            r#"stty raw -echo; exec cat > "$1""#,
            "sh",
            typed.to_str().unwrap(),
        ],
    )
    .await;
    let folder = home
        .dir
        .join(format!(".divider/paste/{lineage}-{}", rec.id));
    let mut img = b"\x89PNG\r\n\x1a\n".to_vec();
    img.resize(50_000, 3);
    let upload = PasteUpload {
        session: "rec",
        mime: "image/png",
        name: None,
        bytes: &img,
    };
    let first = old.paste_upload(upload, |_, _| {}).await.unwrap();
    old.paste_text("rec", &first.text).await.unwrap();

    // A 30 MiB upload, slowed down until the handover cuts it.
    let (tx, started) = tokio::sync::oneshot::channel();
    let handed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let uploader = {
        let old = old.clone();
        let handed = handed.clone();
        tokio::spawn(async move {
            let big = vec![9u8; 30 << 20];
            let mut tx = Some(tx);
            let (mut last, mut restarted) = (0, false);
            let upload = PasteUpload {
                session: "rec",
                mime: "application/octet-stream",
                name: Some("big.bin"),
                bytes: &big,
            };
            let p = old
                .paste_upload(upload, |sent, _| {
                    restarted |= sent < last;
                    last = sent;
                    if !restarted && sent > 4 << 20 {
                        if let Some(tx) = tx.take() {
                            let _ = tx.send(());
                        }
                        if !handed.load(std::sync::atomic::Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(30));
                        }
                    }
                })
                .await?;
            old.paste_text("rec", &p.text).await?;
            Ok::<_, divider_client::Error>((p, restarted))
        })
    };
    started.await.unwrap();
    let new = connect_build(&sshd, &home, "b2").await;
    handed.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(new.info().lineage, lineage, "handed over");
    let (big, restarted) = uploader.await.unwrap().unwrap();
    assert!(restarted, "the upload was cut and restarted");
    let mut names: Vec<String> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names.len(), 2, "one image, one big file: {names:?}");
    assert!(
        std::path::Path::new(&first.path).exists(),
        "same path after the handover"
    );
    assert_eq!(std::fs::metadata(&big.path).unwrap().len(), 30 << 20);
    let tmp = home.dir.join(".divider/paste/.tmp");
    assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0, "no .part left");
    let want = format!("{}{}", first.text, big.text);
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::fs::read(&typed).unwrap_or_default() != want.as_bytes() {
        assert!(Instant::now() < deadline, "each path pasted exactly once");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let row = list_until(&new, "rec listed", |l| l.iter().any(|s| s.name == "rec")).await;
    assert!(row.iter().find(|s| s.name == "rec").unwrap().last_input_ms > 0);

    // Ended after the handover: the new build marks it; an hour later
    // (the marker aged by hand) the next sweep removes the folder.
    new.kill_session("rec").await.unwrap();
    let marker = folder.join(".ended");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !marker.exists() {
        assert!(Instant::now() < deadline, "end marker");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let f = std::fs::File::options().write(true).open(&marker).unwrap();
    f.set_modified(std::time::SystemTime::now() - Duration::from_secs(3601))
        .unwrap();
    drop(f);
    create(&new, "other", &["sleep", "600"]).await;
    let upload = PasteUpload {
        session: "other",
        mime: "image/png",
        name: None,
        bytes: &img,
    };
    new.paste_upload(upload, |_, _| {}).await.unwrap();
    assert!(!folder.exists(), "removed an hour after the end");
}

/// Spec 015 T035: across a handover, watches are re-sent (a file created
/// afterwards is notified), a running upload continues from the host's
/// bytes and a running search runs again once.
#[tokio::test(flavor = "multi_thread")]
async fn files_survive_a_handover() {
    use divider_client::{Conflict, SearchItem, SearchParams};
    let mut sshd = Sshd::start();
    let home = sshd.home("hfiles", &[], "", true);
    let old = connect_build(&sshd, &home, "").await;
    let lineage = old.lineage();
    let watched = home.dir.join("watched");
    std::fs::create_dir_all(&watched).unwrap();
    let w = watched.to_string_lossy().into_owned();
    let mut changes = old.fs_changes();
    old.fs_watch(std::slice::from_ref(&w)).await.unwrap();
    // A search whose results exceed the stream window, left unread.
    let tree = home.dir.join("tree");
    std::fs::create_dir_all(&tree).unwrap();
    let line = format!("needle {}\n", "x".repeat(400));
    for i in 0..300 {
        std::fs::write(tree.join(format!("f{i}.txt")), line.repeat(30)).unwrap();
    }
    let mut search = old
        .search(SearchParams {
            root: tree.to_string_lossy().into_owned(),
            query: "needle".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    // A 30 MiB upload, slowed down until the handover cuts it.
    let src = sshd.dir.join("up.bin");
    let body: Vec<u8> = (0..30u32 << 20).map(|i| (i % 253) as u8).collect();
    std::fs::write(&src, &body).unwrap();
    let (tx, started) = tokio::sync::oneshot::channel();
    let handed = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let uploader = {
        let (old, handed, src) = (old.clone(), handed.clone(), src.clone());
        tokio::spawn(async move {
            let mut tx = Some(tx);
            let (mut last, mut resumed_at) = (0, None);
            let up = old
                .upload(&src, "~", Conflict::Fail, |p| {
                    if p.done < last && resumed_at.is_none() {
                        resumed_at = Some(p.done);
                    }
                    last = p.done;
                    if resumed_at.is_none() && p.done > 4 << 20 {
                        if let Some(tx) = tx.take() {
                            let _ = tx.send(());
                        }
                        if !handed.load(std::sync::atomic::Ordering::SeqCst) {
                            std::thread::sleep(Duration::from_millis(30));
                        }
                    }
                })
                .await?;
            Ok::<_, divider_client::Error>((up, resumed_at))
        })
    };
    if started.await.is_err() {
        panic!("the upload ended early: {:?}", uploader.await);
    }
    let new = connect_build(&sshd, &home, "b2").await;
    handed.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(new.info().lineage, lineage, "handed over");
    let (up, resumed_at) = uploader.await.unwrap().unwrap();
    let resumed_at = resumed_at.expect("the upload was cut");
    assert!(
        resumed_at > 1 << 20,
        "continued from the host's bytes: {resumed_at}"
    );
    assert_eq!(std::fs::read(home.dir.join("up.bin")).unwrap(), body);
    assert_eq!(up.result.entry.size, body.len() as u64);
    // Watches came back: a rescan, then a new file is notified.
    tokio::time::timeout(Duration::from_secs(30), async {
        while !changes.recv().await.unwrap().rescan {}
    })
    .await
    .expect("a rescan after the reconnect");
    std::fs::write(watched.join("after"), "x").unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !changes.recv().await.unwrap().paths.contains(&w) {}
    })
    .await
    .expect("the watch was re-sent");
    // The search ran again once and finished.
    let mut restarted = false;
    let done = tokio::time::timeout(Duration::from_secs(60), async {
        while let Some(item) = search.next().await {
            match item.unwrap() {
                SearchItem::Restarted => restarted = true,
                SearchItem::Done(s) => return Some(s),
                SearchItem::File(_) => {}
            }
        }
        None
    })
    .await
    .unwrap()
    .expect("a summary");
    assert!(restarted, "re-run after the handover");
    assert_eq!((done.files, done.truncated), (300, false));
}

// ----- spec 018: forwards across a handover ----------------------------------------------------

/// A plain HTTP GET through `127.0.0.1:port`.
async fn http_get(port: u16) -> std::io::Result<String> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
    s.write_all(b"GET / HTTP/1.0\r\n\r\n").await?;
    let mut out = Vec::new();
    s.read_to_end(&mut out).await?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// T017 / SC-004: a forward keeps its local port across a real handover;
/// the connection open at that moment closes; a request succeeds within
/// 5 s; the port is not notified again.
#[tokio::test(flavor = "multi_thread")]
async fn forwards_survive_a_handover() {
    use divider_client::ports::forward::{ForwardEvent, Forwarder, HostKind};
    let mut sshd = Sshd::start();
    let home = sshd.home("hports", &[], "", true);
    let old = connect_build(&sshd, &home, "").await;
    let lineage = old.lineage();
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port() % 20000 + 10000
    };
    // The "host" is this machine: the server leaves 127.0.0.1 to the forward.
    create(
        &old,
        "web",
        &[
            "python3",
            "-m",
            "http.server",
            &port.to_string(),
            "--bind",
            "127.0.0.2",
        ],
    )
    .await;
    let fwd = Forwarder::new(old.clone(), HostKind::Remote, true);
    let mut events = fwd.subscribe();
    let deadline = Instant::now() + Duration::from_secs(10);
    let local = loop {
        if let Some(f) = fwd.forwards().into_iter().find(|f| f.remote == port) {
            break f.local_port();
        }
        assert!(
            Instant::now() < deadline,
            "not forwarded: {:?}",
            fwd.ports()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(http_get(local).await.unwrap().starts_with("HTTP/1.0 200"));
    let mut idle = tokio::net::TcpStream::connect(("127.0.0.1", local))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    while events.try_recv().is_ok() {}

    let new = connect_build(&sshd, &home, "b2").await;
    assert_eq!(new.lineage(), lineage, "handed over");
    let mut rest = Vec::new();
    let closed = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::io::AsyncReadExt::read_to_end(&mut idle, &mut rest),
    )
    .await;
    assert!(closed.is_ok(), "the open connection was closed");
    // The old client may already be back: wait for Connected, not a transition.
    tokio::time::timeout(
        Duration::from_secs(30),
        old.state()
            .wait_for(|s| *s == divider_client::ConnectionState::Connected),
    )
    .await
    .expect("reconnected")
    .unwrap();
    let back = Instant::now();
    let page = loop {
        match http_get(local).await {
            Ok(p) if p.starts_with("HTTP/1.0 200") => break p,
            other => {
                assert!(back.elapsed() < Duration::from_secs(5), "{other:?}");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    };
    assert!(page.contains("Directory listing"), "{page}");
    assert_eq!(
        fwd.forwards()
            .iter()
            .find(|f| f.remote == port)
            .map(|f| f.local_port()),
        Some(local),
        "same local port"
    );
    tokio::time::sleep(Duration::from_millis(1500)).await;
    while let Ok(e) = events.try_recv() {
        assert!(
            !matches!(e, ForwardEvent::Started { notify: true, .. }),
            "notified again: {e:?}"
        );
    }
    fwd.close().await;
}

// ----- spec 016: language servers through the sshd ---------------------------------------------

/// Put into every diagnostic and completion by the fake server (T041).
const MARKER: &str = "T041-SERVER-MARKER";
/// The opened document's text (T041).
const TEXT: &str = "fn main() { let t041_document_text = 1; }";

/// A home whose host settings run the fake server for Rust, and `n`
/// projects with its `script`.
fn lsp_home(
    sshd: &mut Sshd,
    alias: &str,
    n: usize,
    script: &serde_json::Value,
) -> (Home, Vec<String>) {
    let config = sshd.dir.join(alias).join(".config");
    let cfg = config.to_string_lossy().into_owned();
    let home = sshd.home(alias, &[("XDG_CONFIG_HOME", &cfg)], "", true);
    std::fs::create_dir_all(config.join("divider")).unwrap();
    std::fs::write(
        config.join("divider/settings.toml"),
        format!(
            "[lsp.servers.fake]\ncommand = [{:?}, {:?}]\nlanguages = [\"rust\"]\n",
            std::env::current_exe().unwrap().to_string_lossy(),
            divider_core::testkit::fake_lsp::ARG
        ),
    )
    .unwrap();
    let roots = (0..n)
        .map(|i| {
            let p = home.dir.join(format!("proj{i}"));
            std::fs::create_dir_all(p.join(".git")).unwrap();
            std::fs::write(
                p.join(divider_core::testkit::fake_lsp::SCRIPT),
                script.to_string(),
            )
            .unwrap();
            p.to_string_lossy().into_owned()
        })
        .collect();
    (home, roots)
}

fn file_uri(root: &str, name: &str) -> String {
    divider_client::lsp::path_to_uri(
        &format!("{root}/{name}"),
        divider_client::HostPlatform::Unix,
    )
}

async fn lsp_next(
    events: &mut tokio::sync::mpsc::Receiver<divider_client::LspEvent>,
    pred: impl Fn(&divider_client::LspEvent) -> bool,
) -> divider_client::LspEvent {
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(30), events.recv())
            .await
            .expect("an lsp event in time")
            .expect("events open");
        if pred(&ev) {
            return ev;
        }
    }
}

fn lsp_ready(ev: &divider_client::LspEvent) -> bool {
    matches!(ev, divider_client::LspEvent::Status(s) if s.state == divider_client::lsp::ServerState::Ready)
}

fn lsp_diagnostics(ev: &divider_client::LspEvent) -> bool {
    matches!(ev, divider_client::LspEvent::Diagnostics(_))
}

fn lsp_closed(ev: &divider_client::LspEvent) -> bool {
    matches!(ev, divider_client::LspEvent::Closed(_))
}

/// A stream to the fake server of `root`, once it is ready.
async fn lsp_open(
    c: &Client,
    root: &str,
) -> (
    divider_client::LspConn,
    tokio::sync::mpsc::Receiver<divider_client::LspEvent>,
) {
    let mut conn = c.open_lsp("fake", root).await.unwrap();
    let mut events = conn.events();
    lsp_next(&mut events, lsp_ready).await;
    (conn, events)
}

fn did_open(conn: &divider_client::LspConn, uri: &str, text: &str) {
    conn.notify(
        "textDocument/didOpen",
        serde_json::json!({"textDocument": {"uri": uri, "languageId": "rust", "version": 1, "text": text}}),
    )
    .unwrap();
}

/// Whether `pid` runs (a zombie does not).
fn alive(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| {
        s.rsplit(')')
            .next()
            .is_some_and(|r| !r.trim_start().starts_with('Z'))
    })
}

async fn gone(pid: u32, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while alive(pid) {
        assert!(Instant::now() < deadline, "{what} (pid {pid}) still runs");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// `divider <args>` with build `tag`'s host binaries; stdout (JSON: piped).
fn cli_build(sshd: &Sshd, tag: &str, args: &[&str]) -> serde_json::Value {
    let out = std::process::Command::new(super::sshd::divider_bin())
        .arg("-F")
        .arg(&sshd.ssh_config)
        .arg("--host-binaries")
        .arg(if tag.is_empty() {
            sshd.dir.join("hosts")
        } else {
            common::second_build(&sshd.dir, tag)
        })
        .args(args)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "divider {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("JSON when piped")
}

/// Spec 016 through the throwaway sshd (T035 with T033 and T041): host
/// settings with the fake server; `lsp ls` JSON; an SSH cut keeps the
/// process and the next stream gets the cached diagnostics (SC-005); a
/// handover stops the server and its child at the commit and the client's
/// re-opened document starts a new one; `lsp stop --all`. The daemon logs
/// carry method names but no document text or server output.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn language_servers_through_ssh_and_a_handover() {
    use divider_client::LspEvent;
    let mut sshd = Sshd::start();
    let script = serde_json::json!({"diagnostics": true, "spawn_child": true, "marker": MARKER});
    let (home, roots) = lsp_home(&mut sshd, "hlsp", 1, &script);
    let root = &roots[0];
    let main = file_uri(root, "main.rs");
    let old = connect_build(&sshd, &home, "").await;
    let lineage = old.lineage();
    let (conn, mut events) = lsp_open(&old, root).await;
    did_open(&conn, &main, TEXT);
    let LspEvent::Diagnostics(d) = lsp_next(&mut events, lsp_diagnostics).await else {
        unreachable!()
    };
    assert!(d.to_string().contains(MARKER));
    let r = conn
        .request(
            "textDocument/completion",
            serde_json::json!({"textDocument": {"uri": main}, "position": {"line": 0, "character": 0}}),
        )
        .await
        .unwrap();
    assert_eq!(r["marker"], MARKER);
    // `lsp ls`, JSON when piped.
    let ls = cli_build(&sshd, "", &["lsp", "ls", "--host", &home.alias]);
    assert_eq!(ls["servers"][0]["name"], "fake", "{ls}");
    assert_eq!(ls["servers"][0]["documents"], 1, "{ls}");
    let pid = ls["servers"][0]["pid"].as_u64().unwrap() as u32;
    // SSH cut: the stream ends, the server stays.
    sshd.kill_ssh(&home);
    lsp_next(&mut events, lsp_closed).await;
    common::reconnected(&old).await;
    let (conn, mut events) = lsp_open(&old, root).await;
    let LspEvent::Diagnostics(d) = lsp_next(&mut events, lsp_diagnostics).await else {
        unreachable!()
    };
    assert_eq!(d["uri"], main.as_str(), "cached diagnostics replayed");
    assert_eq!(
        old.lsp_list().await.unwrap()[0].pid,
        Some(pid),
        "same process"
    );
    did_open(&conn, &main, TEXT);
    // Handover (T033): the server and its child are gone after the commit.
    let child: u32 = std::fs::read_to_string(std::path::Path::new(root).join("child.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let new = connect_build(&sshd, &home, "b2").await;
    assert_eq!(new.info().lineage, lineage, "handed over");
    lsp_next(&mut events, lsp_closed).await;
    gone(pid, "the old server").await;
    gone(child, "the old server's child").await;
    // The client re-opens its document on a new stream: a new server.
    let (conn, mut events) = lsp_open(&new, root).await;
    did_open(&conn, &main, TEXT);
    lsp_next(&mut events, lsp_diagnostics).await;
    let servers = new.lsp_list().await.unwrap();
    assert_eq!(servers.len(), 1);
    let new_pid = servers[0].pid.unwrap();
    assert_ne!(new_pid, pid);
    // `lsp stop --all` (build 2's binaries: no handover back).
    let stopped = cli_build(
        &sshd,
        "b2",
        &["lsp", "stop", "--all", "--host", &home.alias],
    );
    assert_eq!(stopped["stopped"], 1, "{stopped}");
    gone(new_pid, "the stopped server").await;
    // T041: the logs say what happened, never what was in it.
    let mut logs = String::new();
    for e in std::fs::read_dir(home.dir.join(".divider/log"))
        .unwrap()
        .flatten()
    {
        if e.file_name().to_string_lossy().starts_with("daemon-") {
            logs += &std::fs::read_to_string(e.path()).unwrap();
        }
    }
    assert!(logs.contains("lsp: stream attached to fake"), "{logs}");
    assert!(
        !logs.contains(MARKER) && !logs.contains("t041_document_text"),
        "{logs}"
    );
}

/// T042 (SC-009): the daemon's memory with 4 fake servers and 100 open
/// documents of 10 KB grows by less than 20 MB.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "budget: run with --ignored"]
async fn language_server_memory_budget() {
    let mut sshd = Sshd::start();
    let script = serde_json::json!({"diagnostics": true});
    let (home, roots) = lsp_home(&mut sshd, "hlspmem", 4, &script);
    let c = connect_build(&sshd, &home, "").await;
    let daemon = super::sshd::daemon_pids(&home.dir)[0];
    let before = super::sshd::rss_kib(daemon);
    let text = "x".repeat(10 << 10);
    let mut keep = Vec::new();
    for root in &roots {
        let (conn, mut events) = lsp_open(&c, root).await;
        for i in 0..25 {
            did_open(&conn, &file_uri(root, &format!("f{i}.rs")), &text);
        }
        for _ in 0..25 {
            lsp_next(&mut events, lsp_diagnostics).await;
        }
        keep.push((conn, events));
    }
    let after = super::sshd::rss_kib(daemon);
    eprintln!("daemon RSS {before} KiB → {after} KiB with 4 servers and 100 documents");
    assert!(after.saturating_sub(before) < 20 << 10);
}

/// T042 (SC-004): a completion round trip during a 1 GiB `fs.write` on the
/// same connection takes at most twice as long as without (5 ms of
/// scheduling noise allowed). Needs 1 GiB of free disk.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "budget: run with --ignored; writes 1 GiB"]
async fn completion_during_a_large_write_budget() {
    let mut sshd = Sshd::start();
    let (home, roots) = lsp_home(&mut sshd, "hlspio", 1, &serde_json::json!({}));
    let c = connect_build(&sshd, &home, "").await;
    let (conn, _events) = lsp_open(&c, &roots[0]).await;
    let uri = file_uri(&roots[0], "main.rs");
    did_open(&conn, &uri, TEXT);
    let params =
        serde_json::json!({"textDocument": {"uri": uri}, "position": {"line": 0, "character": 0}});
    let median = async |conn: &divider_client::LspConn| {
        let mut times = Vec::new();
        for _ in 0..21 {
            let t = Instant::now();
            conn.request("textDocument/completion", params.clone())
                .await
                .unwrap();
            times.push(t.elapsed());
        }
        times.sort();
        times[times.len() / 2]
    };
    let quiet = median(&conn).await;
    let target = home.dir.join("big.bin").to_string_lossy().into_owned();
    let writer = {
        let c = c.clone();
        let target = target.clone();
        tokio::spawn(async move {
            let body = vec![7u8; 1 << 30];
            c.write_file(&target, &body, None).await
        })
    };
    tokio::time::sleep(Duration::from_secs(1)).await;
    let busy = median(&conn).await;
    assert!(
        !writer.is_finished(),
        "the write ended before the measurement"
    );
    writer.await.unwrap().unwrap();
    let _ = std::fs::remove_file(&target);
    eprintln!("completion round trip: {quiet:?} quiet, {busy:?} during a 1 GiB write");
    assert!(busy <= quiet * 2 + Duration::from_millis(5));
}

/// T042: a handover commit with 4 running servers takes at most 2 s more
/// than one without servers.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "budget: run with --ignored"]
async fn handover_with_language_servers_budget() {
    let mut sshd = Sshd::start();
    let (home, roots) = lsp_home(&mut sshd, "hlspho", 4, &serde_json::json!({}));
    let first = connect_build(&sshd, &home, "").await;
    let lineage = first.lineage();
    let t = Instant::now();
    let b2 = connect_build(&sshd, &home, "b2").await;
    let plain = t.elapsed();
    let mut keep = Vec::new();
    for root in &roots {
        keep.push(lsp_open(&b2, root).await);
    }
    let t = Instant::now();
    let b3 = connect_build(&sshd, &home, "b3").await;
    let with = t.elapsed();
    assert_eq!(b3.info().lineage, lineage, "handed over twice");
    assert!(b3.lsp_list().await.unwrap().is_empty(), "servers stopped");
    eprintln!("handover {plain:?} without servers, {with:?} with 4");
    assert!(with <= plain + Duration::from_secs(2));
}
