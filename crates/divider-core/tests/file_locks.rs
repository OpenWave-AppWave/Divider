//! Tests that take file locks (`flock`), in their own process: the unit-test
//! binary spawns ptys, and a forked child keeps an inherited lock until it
//! execs, so a just-released lock can still read as held there.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use divider_core::daemon::try_lock;
use divider_core::paths::Paths;
use divider_core::prune::{PruneReport, prune, schedule};

#[test]
fn lock_is_exclusive_and_released_on_drop() {
    let dir = home("lk");
    let path = dir.join("daemon.lock");
    let first = try_lock(&path).unwrap().expect("first takes it");
    // flock is per open file description, so a second open conflicts.
    assert!(try_lock(&path).unwrap().is_none());
    drop(first);
    assert!(try_lock(&path).unwrap().is_some());
}

const IDS: [&str; 5] = [
    "0.1.0-1111111111111111",
    "0.2.0-2222222222222222",
    "0.3.0-3333333333333333",
    "0.4.0-4444444444444444",
    "0.5.0-5555555555555555",
];

/// A short home: the Unix socket path must fit `sun_path`.
fn home(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("{name}{}", std::process::id() % 100_000));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn age(path: &Path, secs: u64) {
    let f = std::fs::File::open(path).unwrap();
    f.set_modified(SystemTime::now() - Duration::from_secs(secs))
        .unwrap();
}

#[test]
fn keeps_builds_in_use_and_the_two_newest() {
    let home = home("pr");
    let root = home.join(".divider");
    let bin = root.join("bin");
    for id in IDS {
        std::fs::create_dir_all(bin.join(id)).unwrap();
        std::fs::write(bin.join(id).join("divider"), vec![b'x'; 1000]).unwrap();
        age(&bin.join(id), 3600);
    }
    std::fs::create_dir_all(bin.join("not-a-build")).unwrap();
    std::fs::create_dir_all(bin.join(".tmp.42")).unwrap();
    std::fs::create_dir_all(bin.join(".trash-old-1/x")).unwrap();
    let me = Paths::new(&root, IDS[4]);
    // 0.2.0 was handed over: no pid file, its endpoint still answers.
    let handed = Paths::new(&root, IDS[1]);
    handed.create().unwrap();
    let listener = std::os::unix::net::UnixListener::bind(&handed.socket).unwrap();
    std::fs::write(root.join("log").join(format!("daemon-{}.log", IDS[1])), "x").unwrap();
    // 0.3.0's daemon runs (this process).
    let running = Paths::new(&root, IDS[2]);
    running.create().unwrap();
    std::fs::write(&running.pid, std::process::id().to_string()).unwrap();
    // 0.1.0 was installed just now.
    age(&bin.join(IDS[0]), 0);
    let local = home.join(".local/bin");
    std::fs::create_dir_all(&local).unwrap();
    std::os::unix::fs::symlink(bin.join(IDS[1]).join("divider"), local.join("divider")).unwrap();
    std::fs::write(local.join("dv"), "a user's file").unwrap();

    let r = prune(&me, IDS[4]).unwrap();
    assert!(r.removed.is_empty(), "{r:?}");
    assert_eq!(r.kept.len(), 5);
    assert!(
        !bin.join(".trash-old-1").exists(),
        "leftover trash is retried"
    );

    age(&bin.join(IDS[0]), 11 * 60);
    drop(listener);
    let r = prune(&me, IDS[4]).unwrap();
    let mut removed = r.removed.clone();
    removed.sort();
    assert_eq!(removed, vec![IDS[0].to_string(), IDS[1].to_string()]);
    assert_eq!(r.bytes_freed, 2000);
    for id in &IDS[2..] {
        assert!(bin.join(id).is_dir(), "{id} kept");
    }
    assert!(!bin.join(IDS[1]).exists() && !bin.join(IDS[0]).exists());
    assert!(!root.join("run").join(IDS[1]).exists());
    assert!(
        !root
            .join("log")
            .join(format!("daemon-{}.log", IDS[1]))
            .exists()
    );
    assert!(
        root.join("run").join(IDS[2]).exists(),
        "a running daemon's run dir stays"
    );
    assert_eq!(
        std::fs::read_link(local.join("divider")).unwrap(),
        bin.join(IDS[4]).join("divider")
    );
    assert_eq!(
        std::fs::read_to_string(local.join("dv")).unwrap(),
        "a user's file"
    );
    assert!(bin.join("not-a-build").is_dir() && bin.join(".tmp.42").is_dir());

    // Another cleanup holds the lock: nothing happens.
    let held = try_lock(&bin.join(".prune.lock")).unwrap().unwrap();
    std::fs::create_dir_all(bin.join("0.0.1-0000000000000000")).unwrap();
    age(&bin.join("0.0.1-0000000000000000"), 3600);
    assert_eq!(prune(&me, IDS[4]).unwrap(), PruneReport::default());
    drop(held);
    assert_eq!(
        prune(&me, IDS[4]).unwrap().removed,
        vec!["0.0.1-0000000000000000".to_string()]
    );
}

#[test]
fn own_build_is_kept_even_when_old() {
    let home = home("po");
    let root = home.join(".divider");
    for id in IDS {
        std::fs::create_dir_all(root.join("bin").join(id)).unwrap();
        age(&root.join("bin").join(id), 3600);
    }
    let me = Paths::new(&root, IDS[0]);
    let r = prune(&me, IDS[0]).unwrap();
    let mut removed = r.removed;
    removed.sort();
    assert_eq!(removed, vec![IDS[1].to_string(), IDS[2].to_string()]);
}

#[test]
fn schedule_runs_after_the_first_delay() {
    let home = home("ps");
    let root = home.join(".divider");
    for id in IDS {
        std::fs::create_dir_all(root.join("bin").join(id)).unwrap();
        age(&root.join("bin").join(id), 3600);
    }
    let me = Paths::new(&root, IDS[4]);
    let _t = schedule(me, Duration::from_millis(50), Duration::from_secs(3600));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while root.join("bin").join(IDS[0]).exists() {
        assert!(std::time::Instant::now() < deadline, "prune never ran");
        std::thread::sleep(Duration::from_millis(20));
    }
}
