//! Test-only helpers: fixture repositories made by the real `git`, the
//! owner's git state as bytes (`OwnerState`), and an owner loop committing
//! in parallel that fails on any `index.lock` collision.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::git::Git;

/// A fresh, empty folder under the temp dir (`.dev/tmp` with dev-env).
pub fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("divider-ch-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A git runner with an empty hooks folder.
pub fn git(name: &str) -> Arc<Git> {
    let hooks = scratch(&format!("{name}-hooks"));
    Git::new("git", hooks)
}

/// The owner's git command (no Divider flags), panicking on failure.
pub fn run(dir: &Path, args: &[&str]) -> String {
    let out = owner_cmd(dir, args).output().unwrap();
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

pub fn owner_cmd(dir: &Path, args: &[&str]) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).args(args);
    for k in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_PREFIX"] {
        c.env_remove(k);
    }
    c.env("GIT_AUTHOR_NAME", "Owner")
        .env("GIT_AUTHOR_EMAIL", "owner@example.com")
        .env("GIT_COMMITTER_NAME", "Owner")
        .env("GIT_COMMITTER_EMAIL", "owner@example.com");
    c
}

/// A fixture repository.
pub struct Repo {
    pub root: PathBuf,
}

impl Repo {
    /// `git init` with one committed file `a.txt`, unless `empty`.
    pub fn new(name: &str) -> Repo {
        let r = Repo::unborn(name);
        r.write("a.txt", "one\ntwo\nthree\n");
        r.commit("first");
        r
    }

    pub fn unborn(name: &str) -> Repo {
        let root = scratch(name).join("repo");
        std::fs::create_dir_all(&root).unwrap();
        run(&root, &["init", "-q", "-b", "main"]);
        run(&root, &["config", "commit.gpgSign", "false"]);
        // Canonical, as `rev-parse --show-toplevel` prints it.
        let root = std::fs::canonicalize(&root).unwrap();
        Repo { root }
    }

    pub fn write(&self, rel: &str, content: impl AsRef<[u8]>) {
        let p = self.root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, content).unwrap();
    }

    pub fn read(&self, rel: &str) -> Vec<u8> {
        std::fs::read(self.root.join(rel)).unwrap()
    }

    pub fn exists(&self, rel: &str) -> bool {
        std::fs::symlink_metadata(self.root.join(rel)).is_ok()
    }

    pub fn remove(&self, rel: &str) {
        std::fs::remove_file(self.root.join(rel)).unwrap();
    }

    pub fn git(&self, args: &[&str]) -> String {
        run(&self.root, args)
    }

    pub fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", msg]);
    }

    pub fn git_dir(&self) -> PathBuf {
        self.root.join(".git")
    }

    pub fn snapshot(&self) -> OwnerState {
        OwnerState::snapshot(&self.git_dir())
    }
}

/// The owner's git state as bytes: index, HEAD, config, branch/tag/stash
/// refs, packed refs without Divider's lines.
#[derive(Debug, PartialEq, Eq)]
pub struct OwnerState(Vec<(String, Vec<u8>)>);

impl OwnerState {
    pub fn snapshot(git_dir: &Path) -> OwnerState {
        let mut items = Vec::new();
        for f in ["index", "HEAD", "config", "ORIG_HEAD", "FETCH_HEAD"] {
            if let Ok(b) = std::fs::read(git_dir.join(f)) {
                items.push((f.to_owned(), b));
            }
        }
        if let Ok(b) = std::fs::read(git_dir.join("packed-refs")) {
            let kept: Vec<u8> = String::from_utf8_lossy(&b)
                .lines()
                .filter(|l| !l.contains("refs/divider/"))
                .flat_map(|l| format!("{l}\n").into_bytes())
                .collect();
            items.push(("packed-refs".into(), kept));
        }
        for sub in ["refs/heads", "refs/tags", "refs/stash"] {
            walk(&git_dir.join(sub), sub, &mut items);
        }
        if git_dir.join("index.lock").exists() {
            items.push(("index.lock".into(), Vec::new()));
        }
        items.sort();
        OwnerState(items)
    }
}

fn walk(p: &Path, name: &str, items: &mut Vec<(String, Vec<u8>)>) {
    match std::fs::metadata(p) {
        Ok(m) if m.is_dir() => {
            for e in std::fs::read_dir(p).unwrap().flatten() {
                let n = format!("{name}/{}", e.file_name().to_string_lossy());
                walk(&e.path(), &n, items);
            }
        }
        Ok(_) => items.push((name.to_owned(), std::fs::read(p).unwrap_or_default())),
        Err(_) => {}
    }
}

/// The owner committing in a loop in the same repository; fails the test
/// (at `stop`) when any of its commands hit a lock held by Divider.
pub struct OwnerLoop {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<Result<u32, String>>>,
}

impl OwnerLoop {
    pub fn start(root: &Path) -> OwnerLoop {
        let stop = Arc::new(AtomicBool::new(false));
        let (s, root) = (stop.clone(), root.to_path_buf());
        let handle = std::thread::spawn(move || {
            let mut n = 0u32;
            while !s.load(Ordering::Relaxed) {
                std::fs::write(root.join("owner.txt"), format!("{n}\n")).unwrap();
                for args in [&["add", "-A"][..], &["commit", "-q", "-m", "owner"][..]] {
                    let out = owner_cmd(&root, args).output().unwrap();
                    if !out.status.success() {
                        let err = String::from_utf8_lossy(&out.stderr).into_owned();
                        if err.contains("index.lock") || err.contains(".lock") {
                            return Err(err);
                        }
                    }
                }
                n += 1;
            }
            Ok(n)
        });
        OwnerLoop {
            stop,
            handle: Some(handle),
        }
    }

    /// Stops the loop; the number of owner commits made.
    pub fn stop(mut self) -> u32 {
        self.stop.store(true, Ordering::Relaxed);
        match self.handle.take().unwrap().join().unwrap() {
            Ok(n) => n,
            Err(e) => panic!("the owner's git hit a lock: {e}"),
        }
    }
}
