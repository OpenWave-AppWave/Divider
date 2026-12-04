//! The launcher binary against fake apps that confirm, exit and hang
//! (spec 013 SC-003 logic; Unix build of the launcher).
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const OLD: &str = "app-0.1.0-aaaaaaaaaaaaaaaa";
const NEW: &str = "app-0.2.0-bbbbbbbbbbbbbbbb";

fn setup(name: &str, new_app: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "divider-launcher-e2e-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_divider-launcher"), root.join("Divider")).unwrap();
    // The old version always confirms; it records its arguments.
    app(&root, OLD, "echo \"$@\" > args; rm -f ../trial");
    app(&root, NEW, new_app);
    std::fs::write(root.join("current"), format!("{NEW}\n")).unwrap();
    std::fs::write(root.join("previous"), format!("{OLD}\n")).unwrap();
    std::fs::write(root.join("trial"), format!("{NEW}\n")).unwrap();
    root
}

fn app(root: &Path, folder: &str, body: &str) {
    let dir = root.join(folder);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(".complete"), "").unwrap();
    let exe = dir.join("divider-desktop");
    std::fs::write(&exe, format!("#!/bin/sh\necho $$ > pid\n{body}\n")).unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn launch(root: &Path) -> std::process::ExitStatus {
    Command::new(root.join("Divider"))
        .arg("--flag")
        .env("DIVIDER_LAUNCHER_WAIT_MS", "1500")
        .status()
        .unwrap()
}

fn read(root: &Path, name: &str) -> String {
    std::fs::read_to_string(root.join(name)).unwrap_or_default()
}

/// Waits for a file the started app writes.
fn wait_for(path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Ok(s) = std::fs::read_to_string(path)
            && !s.is_empty()
        {
            return s;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("{} never written", path.display());
}

#[test]
fn confirming_version_stays() {
    let root = setup(
        "confirm",
        "echo \"$@\" > args; sleep 0.3; rm -f ../trial; sleep 2",
    );
    let started = Instant::now();
    assert!(launch(&root).success());
    assert!(
        started.elapsed() < Duration::from_millis(1400),
        "returned on confirmation"
    );
    assert_eq!(read(&root, "current"), format!("{NEW}\n"));
    assert!(!root.join("trial").exists());
    assert_eq!(read(&root, "failed"), "");
    assert_eq!(wait_for(&root.join(NEW).join("args")).trim(), "--flag");
}

#[test]
fn exiting_version_rolls_back() {
    let root = setup("exit", "exit 1");
    assert!(launch(&root).success());
    assert_eq!(read(&root, "current"), format!("{OLD}\n"));
    assert_eq!(read(&root, "failed"), format!("{NEW}\n"));
    assert!(!root.join("trial").exists());
    assert_eq!(
        wait_for(&root.join(OLD).join("args")).trim(),
        "--flag --rolled-back 0.2.0"
    );
}

#[test]
fn hanging_version_is_killed_and_rolled_back() {
    let root = setup("hang", "exec sleep 30");
    let started = Instant::now();
    assert!(launch(&root).success());
    assert!(started.elapsed() >= Duration::from_millis(1500));
    assert_eq!(read(&root, "current"), format!("{OLD}\n"));
    assert_eq!(read(&root, "failed"), format!("{NEW}\n"));
    let pid: i32 = wait_for(&root.join(NEW).join("pid"))
        .trim()
        .parse()
        .unwrap();
    // The hung app is gone (killed; reaped by the launcher).
    let alive = Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .status()
        .unwrap();
    assert!(!alive.success(), "pid {pid} still runs");
    assert_eq!(
        wait_for(&root.join(OLD).join("args")).trim(),
        "--flag --rolled-back 0.2.0"
    );
}

#[test]
fn not_installed_fails_with_exit_1() {
    let root =
        std::env::temp_dir().join(format!("divider-launcher-e2e-empty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_divider-launcher"), root.join("Divider")).unwrap();
    let out = Command::new(root.join("Divider")).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("no complete version folder"));
}
