//! Updater logic on temp install folders with the client's signed fixture feed.

use std::path::{Path, PathBuf};

use divider_client::update::{Channel, UpdateSource};
use divider_client::{SessionInfo, SessionState};

use super::*;

const PLATFORM: &str = "linux-x86_64";
const A: &str = "app-1.0.0-aaaaaaaaaaaaaaaa";

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../divider-client/src/update/testdata")
}

fn test_key() -> String {
    let text = std::fs::read_to_string(fixtures().join("keys/test-primary.pub")).unwrap();
    text.lines().nth(1).unwrap().trim().to_owned()
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("divider-updater-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A managed install running `A`, with launcher bytes `launcher`.
fn install(name: &str) -> Install {
    let root = temp(name);
    std::fs::create_dir_all(root.join(A)).unwrap();
    std::fs::write(root.join(A).join(".complete"), "").unwrap();
    std::fs::write(root.join(A).join("divider-desktop"), "old app").unwrap();
    std::fs::write(root.join("current"), format!("{A}\n")).unwrap();
    std::fs::write(root.join(LAUNCHER), "old launcher").unwrap();
    Install {
        root,
        running: A.into(),
    }
}

fn job(install: Option<Install>, channel: Channel, ready: Option<String>) -> Job {
    Job {
        source: UpdateSource::Folder(fixtures().join("feed")),
        channel,
        platform: PLATFORM.into(),
        running: "1.0.0".into(),
        install,
        ready,
        keys: vec![test_key()],
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

fn session(id: u64, name: &str, created_ms: u64, instance: Option<&str>) -> SessionInfo {
    serde_json::from_value(serde_json::json!({
        "id": id, "name": name, "command": [], "cwd": "/", "cols": 80, "rows": 24,
        "state": "running", "exit_code": null, "created_ms": created_ms,
        "last_activity_ms": 0, "attached": 0, "seq": 0, "instance": instance,
    }))
    .unwrap()
}

#[test]
fn managed_install_test() {
    let i = install("managed");
    let exe = i.root.join(A).join("divider-desktop");
    assert_eq!(Install::of(&exe), Some(i.clone()));
    assert_eq!(Install::of(&temp("loose").join("divider-desktop")), None);
}

#[test]
fn state_lines_follow_the_contract() {
    let clock = |_: u64| "14:02".to_owned();
    let line = |s: State| s.line(&clock);
    assert_eq!(
        line(Outcome::NoRelease(Channel::Stable).state(1)),
        "No stable release on GitHub yet · checked 14:02"
    );
    assert_eq!(
        line(Outcome::NoRelease(Channel::Preview).state(1)),
        "No release on GitHub yet · checked 14:02"
    );
    assert_eq!(
        line(Outcome::UpToDate.state(1)),
        "Up to date · checked 14:02"
    );
    assert_eq!(
        line(Outcome::Failed("divider-desktop.exe does not match its fingerprint".into()).state(1)),
        "Update check failed · 14:02 · divider-desktop.exe does not match its fingerprint"
    );
    assert_eq!(line(State::Checking), "Checking…");
    assert_eq!(
        line(State::Downloading {
            version: "0.3.0".into(),
            done: 37_000_000,
            total: 88_000_000
        }),
        "Downloading 0.3.0 · 42 % · 37 of 88 MB"
    );
    let ready = State::Ready {
        version: "0.3.0".into(),
        notes: (1..=10)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n"),
        id: "app-0.3.0-x".into(),
        min_protocol: 1,
    };
    assert_eq!(line(ready.clone()), "0.3.0 is ready · Restart to update");
    let (title, body) = ready.notes().unwrap();
    assert_eq!(title, "What's new in 0.3.0");
    assert_eq!(body.lines().count(), 8);
    assert!(
        line(State::Unmanaged {
            latest: "0.3.0".into(),
            notes: String::new(),
            zip: "C:\\feed\\Divider-0.3.0-windows-x86_64.zip".into()
        })
        .ends_with("install from C:\\feed\\Divider-0.3.0-windows-x86_64.zip")
    );
    let zip = UpdateSource::GitHub.zip("0.3.0", "windows-x86_64");
    assert_eq!(
        line(State::Unmanaged {
            latest: "0.3.0".into(),
            notes: String::new(),
            zip,
        }),
        "0.3.0 is available. This copy isn't installed with the Divider launcher; install it with \
         the command in the README or from \
         https://github.com/OpenWave-AppWave/Divider/releases/download/v0.3.0/Divider-0.3.0-windows-x86_64.zip"
    );
    assert!(State::Checking.busy() && !State::Idle { last: None }.busy());
    assert_eq!(
        ready_notification("0.3.0"),
        "Divider 0.3.0 is ready. Agents keep running while Divider restarts."
    );
    assert_eq!(
        rolled_back_notification("0.3.0", "0.2.1"),
        "Divider 0.3.0 did not start, so 0.2.1 was restored. 0.3.0 won't be offered again."
    );
}

#[test]
fn schedule_first_check_then_every_six_hours() {
    let mut s = Schedule::default();
    assert!(!s.due(1_000_000, true), "before the first frame");
    s.first_frame(1_000_000);
    assert!(!s.due(1_009_999, true));
    assert!(s.due(1_010_000, true));
    assert!(!s.due(1_010_000, false), "auto check off");
    s.started(1_010_000);
    let six = CHECK_EVERY.as_millis() as u64;
    assert!(!s.due(1_010_000 + six - 1, true));
    assert!(s.due(1_010_000 + six, true));
    // Check now restarts the interval.
    s.started(2_000_000);
    assert!(!s.due(1_010_000 + six, true));
    assert_eq!(s.wait_ms(2_000_000), six);
}

#[test]
fn source_choice_follows_the_saved_text() {
    assert_eq!(kind_of(None), SourceKind::GitHub);
    assert_eq!(kind_of(Some("")), SourceKind::GitHub);
    assert_eq!(kind_of(Some(" github ")), SourceKind::GitHub);
    assert_eq!(kind_of(Some("C:\\divider-feed")), SourceKind::Folder);
    assert_eq!(kind_of(Some("https://u.example/feed")), SourceKind::Folder);
    assert_eq!(kind_of(Some("not a source")), SourceKind::Folder);
    assert_eq!(
        github_source_line(),
        "Releases from github.com/OpenWave-AppWave/Divider"
    );
}

#[test]
fn unmanaged_copies_only_report() {
    let out = run(&job(None, Channel::Stable, None), &mut |_, _, _| {});
    let Outcome::Unmanaged { latest, zip, .. } = out else {
        panic!("{out:?}");
    };
    assert_eq!(latest, "9.0.0");
    assert!(zip.ends_with("Divider-9.0.0-linux-x86_64.zip"), "{zip}");
}

#[test]
fn download_apply_and_supersede() {
    let i = install("apply");
    let mut calls = 0;
    let out = run(
        &job(Some(i.clone()), Channel::Stable, None),
        &mut |v, done, total| {
            assert_eq!(v, "9.0.0");
            assert!(done <= total);
            calls += 1;
        },
    );
    let Outcome::Ready { version, id, .. } = out.clone() else {
        panic!("{out:?}");
    };
    assert!(calls >= 1);
    assert_eq!(version, "9.0.0");
    let root = &i.root;
    assert!(launcher::complete(root, &id));
    assert_eq!(
        read(&root.join(&id).join("divider-desktop")),
        "fake divider-desktop desktop-linux-x86_64 9.0.0\n"
    );
    assert_eq!(read(&root.join("current")), format!("{id}\n"));
    assert_eq!(read(&root.join("previous")), format!("{A}\n"));
    assert_eq!(read(&root.join("trial")), format!("{id}\n"));
    // The changed launcher replaced the old one; the old one waits as `.old`.
    assert_eq!(
        read(&root.join(LAUNCHER)),
        "fake Divider desktop-linux-x86_64 9.0.0\n"
    );
    assert_eq!(read(&root.join(format!("{LAUNCHER}.old"))), "old launcher");
    assert!(!root.join("staging").join(format!("{id}.partial")).exists());
    // A check of the same ready release is a no-op.
    let again = run(
        &job(Some(i.clone()), Channel::Stable, Some(id.clone())),
        &mut |_, _, _| panic!("nothing downloads"),
    );
    assert_eq!(again, out);
    // A newer release while ready: applied, previous stays the running folder, the
    // superseded folder goes.
    let newer = run(
        &job(Some(i.clone()), Channel::Preview, Some(id.clone())),
        &mut |_, _, _| {},
    );
    let Outcome::Ready {
        id: id2, version, ..
    } = newer
    else {
        panic!("{newer:?}");
    };
    assert_eq!(version, "9.1.0-preview.3");
    assert_eq!(read(&root.join("current")), format!("{id2}\n"));
    assert_eq!(read(&root.join("previous")), format!("{A}\n"));
    assert!(!root.join(&id).exists(), "superseded ready folder removed");
    assert!(root.join(A).exists(), "the running folder is never touched");
}

#[test]
fn failed_versions_are_skipped_and_errors_keep_the_install() {
    let i = install("skip");
    let first = run(
        &job(Some(i.clone()), Channel::Stable, None),
        &mut |_, _, _| {},
    );
    let Outcome::Ready { id, .. } = first else {
        panic!()
    };
    launcher::add_failed(&i.root, &id).unwrap();
    assert_eq!(
        run(
            &job(Some(i.clone()), Channel::Stable, None),
            &mut |_, _, _| {}
        ),
        Outcome::UpToDate
    );
    let mut bad = job(Some(install("broken")), Channel::Stable, None);
    bad.source = UpdateSource::Folder(temp("nothing").join("feed"));
    let out = run(&bad, &mut |_, _, _| {});
    assert!(
        matches!(&out, Outcome::Failed(m) if m.contains("cannot read the update source")),
        "{out:?}"
    );
    assert_eq!(
        read(&bad.install.unwrap().root.join("current")),
        format!("{A}\n")
    );
}

#[test]
fn launcher_replacement_failure_keeps_the_old_one() {
    let i = install("launcher");
    let dir = i.root.join("app-new");
    std::fs::create_dir_all(&dir).unwrap();
    // Same bytes: nothing to do.
    std::fs::write(dir.join(LAUNCHER), "old launcher").unwrap();
    assert!(!replace_launcher(&i.root, &dir));
    // `.new` cannot be written (a directory is in the way): the old launcher stays.
    std::fs::write(dir.join(LAUNCHER), "new launcher").unwrap();
    std::fs::create_dir_all(i.root.join(format!("{LAUNCHER}.new"))).unwrap();
    assert!(!replace_launcher(&i.root, &dir));
    assert_eq!(read(&i.root.join(LAUNCHER)), "old launcher");
    std::fs::remove_dir_all(i.root.join(format!("{LAUNCHER}.new"))).unwrap();
    assert!(replace_launcher(&i.root, &dir));
    assert_eq!(read(&i.root.join(LAUNCHER)), "new launcher");
}

#[test]
fn confirmation_and_cleanup() {
    let i = install("cleanup");
    let root = &i.root;
    for f in [
        "app-0.9.0-9999999999999999",
        "app-2.0.0-bbbbbbbbbbbbbbbb",
        "app-0.5.0-5555555555555555",
    ] {
        std::fs::create_dir_all(root.join(f)).unwrap();
        std::fs::write(root.join(f).join(".complete"), "").unwrap();
    }
    std::fs::write(root.join("previous"), "app-0.9.0-9999999999999999\n").unwrap();
    std::fs::write(root.join("trial"), format!("{A}\nstarted\n")).unwrap();
    std::fs::create_dir_all(root.join("staging/app-3.0.0-cccccccccccccccc.partial")).unwrap();
    std::fs::create_dir_all(root.join("staging/junk")).unwrap();
    std::fs::write(root.join(format!("{LAUNCHER}.old")), "x").unwrap();
    assert!(confirm(&i));
    assert!(!root.join("trial").exists());
    assert!(!confirm(&i), "nothing to confirm twice");
    cleanup(&i);
    assert!(root.join(A).exists() && root.join("app-0.9.0-9999999999999999").exists());
    assert!(!root.join("app-2.0.0-bbbbbbbbbbbbbbbb").exists());
    assert!(!root.join("app-0.5.0-5555555555555555").exists());
    assert!(
        root.join("staging/app-3.0.0-cccccccccccccccc.partial")
            .exists(),
        "resumable"
    );
    assert!(!root.join("staging/junk").exists());
    assert!(!root.join(format!("{LAUNCHER}.old")).exists());
    // A trial naming another folder is not ours to confirm.
    std::fs::write(root.join("trial"), "app-0.9.0-9999999999999999\n").unwrap();
    assert!(!confirm(&i));
    assert!(root.join("trial").exists());
}

#[test]
fn use_previous_swaps_and_marks_failed() {
    let i = install("previous");
    assert!(use_previous(&i).is_err());
    let p = "app-0.9.0-9999999999999999";
    std::fs::create_dir_all(i.root.join(p)).unwrap();
    std::fs::write(i.root.join(p).join(".complete"), "").unwrap();
    std::fs::write(i.root.join("previous"), format!("{p}\n")).unwrap();
    std::fs::write(i.root.join("trial"), format!("{A}\n")).unwrap();
    assert_eq!(i.previous().as_deref(), Some(p));
    assert_eq!(use_previous(&i).unwrap(), p);
    assert_eq!(read(&i.root.join("current")), format!("{p}\n"));
    assert_eq!(read(&i.root.join("previous")), format!("{A}\n"));
    assert_eq!(launcher::read_failed(&i.root), vec![A.to_string()]);
    assert!(!i.root.join("trial").exists());
    assert_eq!(
        use_previous_question("0.9.0"),
        "Go back to 0.9.0? Divider restarts; agents keep running."
    );
}

/// SC-009: power loss after each single write of "Download and apply" 4–5 and "Use previous
/// version" leaves an install the launcher starts: a complete `current`, `trial` absent, on
/// probation or stale.
#[test]
fn crash_after_every_write_still_starts() {
    let i = install("crash");
    let root = i.root.clone();
    let b = "app-2.0.0-bbbbbbbbbbbbbbbb";
    std::fs::create_dir_all(root.join(b)).unwrap();
    std::fs::write(root.join(b).join(".complete"), "").unwrap();
    std::fs::write(root.join(b).join(LAUNCHER), "new launcher").unwrap();
    type Step = Box<dyn Fn(&Path)>;
    let steps: Vec<(&str, Step)> = vec![
        (
            "trial",
            Box::new(move |r: &Path| write_atomic(&r.join("trial"), &format!("{b}\n")).unwrap()),
        ),
        (
            "previous",
            Box::new(|r: &Path| write_atomic(&r.join("previous"), &format!("{A}\n")).unwrap()),
        ),
        (
            "current",
            Box::new(move |r: &Path| write_atomic(&r.join("current"), &format!("{b}\n")).unwrap()),
        ),
        (
            "launcher.new",
            Box::new(|r: &Path| {
                std::fs::write(r.join(format!("{LAUNCHER}.new")), "new launcher").unwrap();
            }),
        ),
        (
            "launcher.old",
            Box::new(|r: &Path| {
                std::fs::rename(r.join(LAUNCHER), r.join(format!("{LAUNCHER}.old"))).unwrap();
            }),
        ),
        (
            "launcher",
            Box::new(|r: &Path| {
                std::fs::rename(r.join(format!("{LAUNCHER}.new")), r.join(LAUNCHER)).unwrap();
            }),
        ),
        // Use previous version (from B back to A).
        (
            "failed",
            Box::new(move |r: &Path| launcher::add_failed(r, b).unwrap()),
        ),
        (
            "current back",
            Box::new(|r: &Path| write_atomic(&r.join("current"), &format!("{A}\n")).unwrap()),
        ),
        (
            "previous swap",
            Box::new(move |r: &Path| write_atomic(&r.join("previous"), &format!("{b}\n")).unwrap()),
        ),
        (
            "trial removed",
            Box::new(|r: &Path| {
                let _ = std::fs::remove_file(r.join("trial"));
            }),
        ),
    ];
    for k in 0..=steps.len() {
        let copy = temp(&format!("crash-{k}"));
        copy_dir(&root, &copy);
        for (_, step) in &steps[..k] {
            step(&copy);
        }
        let current = read(&copy.join("current")).trim().to_owned();
        assert!(
            launcher::complete(&copy, &current),
            "after {k} writes: current {current}"
        );
        let trial = launcher::read_trial(&copy);
        let start =
            launcher::plan(&copy, false).unwrap_or_else(|e| panic!("after {k} writes: {e}"));
        assert!(launcher::complete(&copy, &start.folder), "after {k} writes");
        match trial {
            Some(t) if t.folder == current => assert!(start.probation, "after {k} writes"),
            _ => assert!(
                !start.probation && !copy.join("trial").exists(),
                "after {k} writes"
            ),
        }
        assert!(copy.join(LAUNCHER).exists() || copy.join(format!("{LAUNCHER}.old")).exists());
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &target);
        } else {
            std::fs::copy(e.path(), target).unwrap();
        }
    }
}

#[test]
fn restart_record_round_trip_and_age_limit() {
    let dir = temp("restart");
    let path = dir.join("restart.json");
    let record = RestartRecord {
        written_ms: 1_000_000,
        from_version: "0.2.1".into(),
        panes: vec![PaneRef {
            host: "vps".into(),
            lineage: "L1".into(),
            id: 7,
            instance: Some("0.2.1-aaaaaaaaaaaaaaaa".into()),
            name: "claude".into(),
            created_ms: 5,
            focused: true,
        }],
    };
    // A file left by a build before spec 021 (nothing writes it any more).
    let legacy = serde_json::to_string(&record).unwrap();
    std::fs::write(&path, &legacy).unwrap();
    assert_eq!(
        take_restart(&path, 1_000_000 + RESTART_MAX_AGE_MS),
        Some(record.clone())
    );
    assert!(!path.exists(), "read once, then deleted");
    std::fs::write(&path, &legacy).unwrap();
    assert_eq!(take_restart(&path, 1_000_001 + RESTART_MAX_AGE_MS), None);
    assert!(!path.exists());
    std::fs::write(&path, "not json").unwrap();
    assert_eq!(take_restart(&path, 0), None);
}

#[test]
fn panes_match_by_lineage_or_by_owner_name_and_creation() {
    let before = HostView {
        lineage: "LA".into(),
        instance: "0.2.1-aaaaaaaaaaaaaaaa".into(),
        daemon_version: "0.2.1".into(),
        handover: true,
        sessions: vec![
            session(3, "agent", 100, None),
            session(4, "shell", 200, None),
        ],
    };
    let agent = pane_ref("local", &before, 3, true).unwrap();
    let shell = pane_ref("local", &before, 4, false).unwrap();
    assert_eq!(agent.instance.as_deref(), Some("0.2.1-aaaaaaaaaaaaaaaa"));
    assert!(pane_ref("local", &before, 99, false).is_none());
    // Unix: handed over, same lineage and ids.
    let handed = HostView {
        instance: "0.3.0-bbbbbbbbbbbbbbbb".into(),
        ..before.clone()
    };
    assert_eq!(match_pane(&agent, &handed), Some(3));
    // Windows: the new daemon relays the old one; new ids, owner = the old instance.
    let relayed = HostView {
        lineage: "LB".into(),
        instance: "0.3.0-bbbbbbbbbbbbbbbb".into(),
        daemon_version: "0.3.0".into(),
        handover: false,
        sessions: vec![
            session(1, "agent", 100, Some("0.2.1-aaaaaaaaaaaaaaaa")),
            session(2, "other", 200, Some("0.2.1-aaaaaaaaaaaaaaaa")),
        ],
    };
    assert_eq!(match_pane(&agent, &relayed), Some(1));
    assert_eq!(match_pane(&shell, &relayed), None, "the shell ended");

    let mut restore = Restore::new(RestartRecord {
        written_ms: 0,
        from_version: "0.2.1".into(),
        panes: vec![
            agent.clone(),
            PaneRef {
                host: "vps".into(),
                ..shell.clone()
            },
            shell,
        ],
    });
    assert_eq!(
        restore.hosts(),
        vec!["local".to_string(), "vps".to_string()]
    );
    assert_eq!(
        restore.listed("local", &relayed),
        vec![(0, "local".to_string(), 1, true)]
    );
    assert!(!restore.done());
    assert_eq!(restore.notice(&|h| h.to_owned()), None, "vps still pending");
    restore.give_up();
    assert!(restore.done());
    assert_eq!(
        restore.notice(&|h| h.to_owned()).as_deref(),
        Some("2 panes were not reopened: sessions ended or vps is not reachable")
    );
    let mut ended = Restore::new(RestartRecord {
        written_ms: 0,
        from_version: String::new(),
        panes: vec![pane_ref("local", &before, 4, false).unwrap()],
    });
    ended.listed("local", &relayed);
    assert_eq!(
        ended.notice(&|h| h.to_owned()).as_deref(),
        Some("1 pane was not reopened: their sessions ended")
    );
    // A window's editor card whose host never connected counts in the same notice.
    ended.missed("vps");
    assert_eq!(
        ended.notice(&|h| h.to_owned()).as_deref(),
        Some("2 panes were not reopened: sessions ended or vps is not reachable")
    );
    let _ = SessionState::Running;
}

#[test]
fn restart_confirm_only_when_needed() {
    let hosts = [
        HostRisk {
            label: "This computer".into(),
            handover: false,
            own: 3,
            relayed: 0,
        },
        HostRisk {
            label: "vps".into(),
            handover: true,
            own: 5,
            relayed: 0,
        },
        HostRisk {
            label: "win-box".into(),
            handover: true,
            own: 0,
            relayed: 1,
        },
        HostRisk {
            label: "empty".into(),
            handover: false,
            own: 0,
            relayed: 0,
        },
    ];
    let v = divider_client::PROTOCOL_VERSION;
    assert_eq!(restart_confirm("0.3.0", "0.2.1", false, v, &hosts), None);
    let (title, lines) = restart_confirm("0.3.0", "0.2.1", true, v, &hosts).unwrap();
    assert_eq!(title, "Restart to update to 0.3.0?");
    assert_eq!(
        lines,
        vec!["Your key vault will lock; you'll need your master password again."]
    );
    let (_, lines) = restart_confirm("0.3.0", "0.2.1", false, v + 1, &hosts).unwrap();
    assert_eq!(
        lines,
        vec![
            "0.3.0 can't show sessions that keep running on today's daemons on: This computer (3 sessions), win-box (1 session). They keep running and stay reachable from 0.2.1."
        ]
    );
}

#[test]
fn hosts_view_build_suffix() {
    assert_eq!(build_suffix("", &[]), "");
    assert_eq!(
        build_suffix("0.3.0", &[session(1, "a", 0, None)]),
        " · 0.3.0"
    );
    let s = [
        session(1, "a", 0, Some("0.2.1-aaaaaaaaaaaaaaaa")),
        session(2, "b", 0, Some("0.2.1-aaaaaaaaaaaaaaaa")),
        session(3, "c", 0, None),
    ];
    assert_eq!(build_suffix("0.3.0", &s), " · 0.3.0 · 2 on 0.2.1");
    let many = [
        session(1, "a", 0, Some("0.2.1-aaaaaaaaaaaaaaaa")),
        session(2, "b", 0, Some("0.1.0-bbbbbbbbbbbbbbbb")),
        session(3, "c", 0, Some("0.2.0-cccccccccccccccc")),
    ];
    assert_eq!(
        build_suffix("0.3.0", &many),
        " · 0.3.0 · 1 on 0.1.0 · 1 on 0.2.0 · …"
    );
}

#[test]
fn clock_is_hours_and_minutes() {
    let c = clock(13 * 3_600_000 + 5 * 60_000);
    assert_eq!(c.len(), 5);
    assert_eq!(&c[2..3], ":");
    if cfg!(not(windows)) {
        assert_eq!(c, "13:05");
    }
}
