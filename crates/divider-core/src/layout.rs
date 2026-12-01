//! Layouts clients save on this host (spec 005, `layout.get`/`layout.set`):
//! one opaque JSON file per key in `~/.divider/state/`, shared by every
//! daemon instance of the user, so a layout outlives a daemon upgrade.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

use crate::log;

/// Largest serialized layout accepted.
pub const MAX_BYTES: usize = 256 * 1024;

/// A key is `[a-z0-9_-]{1,32}`: it becomes part of a file name.
pub fn valid_key(key: &str) -> bool {
    (1..=32).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn file(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("layout-{key}.json"))
}

/// The layout saved under `key`, `Null` when there is none or it cannot be
/// read (logged: a corrupt file must not stop the client from starting).
pub fn load(dir: &Path, key: &str) -> Value {
    let path = file(dir, key);
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            log!("ignoring corrupt layout {}: {e}", path.display());
            Value::Null
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Null,
        Err(e) => {
            log!("cannot read layout {}: {e}", path.display());
            Value::Null
        }
    }
}

/// Replaces the layout under `key` with `bytes` (serialized JSON): written to
/// a private temporary file, then renamed over the old one.
pub fn save(dir: &Path, key: &str, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)?;
    let tmp = dir.join(format!(
        ".layout-{key}.{}.{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(bytes)?;
            f.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, file(dir, key)));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keys_are_file_name_safe() {
        for ok in ["tui", "desktop-2", "a_b", &"x".repeat(32)] {
            assert!(valid_key(ok), "{ok}");
        }
        for bad in ["", "TUI", "../x", "a/b", "a.b", " ", &"x".repeat(33)] {
            assert!(!valid_key(bad), "{bad}");
        }
    }

    #[test]
    fn saves_privately_and_loads_back() {
        let dir = std::env::temp_dir().join(format!("divider-layout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load(&dir, "tui"), Value::Null);
        let v = json!({"version": 1, "spaces": [{"project": "/src/a"}]});
        save(&dir, "tui", &serde_json::to_vec(&v).unwrap()).unwrap();
        assert_eq!(load(&dir, "tui"), v);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir), 0o700);
            assert_eq!(mode(&file(&dir, "tui")), 0o600);
        }
        save(&dir, "tui", b"[1]").unwrap();
        assert_eq!(load(&dir, "tui"), json!([1]));
        // No temporary files left behind.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::write(file(&dir, "tui"), b"{not json").unwrap();
        assert_eq!(load(&dir, "tui"), Value::Null);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
