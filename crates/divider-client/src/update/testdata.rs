//! Test fixtures (`testdata/README`).

use std::path::{Path, PathBuf};

pub fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/update/testdata")
}

pub fn feed() -> PathBuf {
    dir().join("feed")
}

/// The base64 public key `keys/<name>.pub`.
pub fn key(name: &str) -> String {
    key_file(&dir().join("keys").join(format!("{name}.pub")))
}

pub fn key_file(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap();
    text.lines().nth(1).unwrap().trim().to_owned()
}

/// A fresh, empty directory for one test.
pub fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("divider-update-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn copy_dir(from: &Path, to: &Path) {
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

/// A copy of the good feed in a temp folder.
pub fn feed_copy(name: &str) -> PathBuf {
    let dir = temp(name).join("feed");
    copy_dir(&feed(), &dir);
    dir
}

/// Regular files under `dir` (recursively).
pub fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.file_type().unwrap().is_dir() {
                out.extend(files_in(&e.path()));
            } else {
                out.push(e.path());
            }
        }
    }
    out
}
