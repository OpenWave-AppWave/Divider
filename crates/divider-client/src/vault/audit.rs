//! The client's vault audit log `<config>/vault-audit.jsonl` (spec 010
//! research R14): JSONL of `AuditEntry` (no field can hold a value), mode
//! 0600, rotated at 10 MB to `.1`.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use divider_proto::rpc::{AuditEntry, AuditEvent};

const ROTATE_BYTES: u64 = 10 * 1024 * 1024;

/// The log next to the vault file `vault`.
pub fn log_path(vault: &Path) -> PathBuf {
    vault.with_file_name("vault-audit.jsonl")
}

/// An entry of `event` for host `host` (`local` for this machine).
pub fn entry(event: AuditEvent, host: &str) -> AuditEntry {
    AuditEntry::new(event, host)
}

/// Appends `e` to the log of `vault`; failures are reported, never fatal.
pub fn record(vault: &Path, e: &AuditEntry) {
    if let Err(err) = append(&log_path(vault), e, ROTATE_BYTES) {
        eprintln!("divider: cannot write the vault audit log: {err}");
    }
}

pub(crate) fn append(path: &Path, e: &AuditEntry, rotate_at: u64) -> io::Result<()> {
    let mut line = serde_json::to_vec(e).map_err(io::Error::other)?;
    line.push(b'\n');
    if let Some(dir) = path.parent() {
        super::path::create_dir(dir)?;
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() >= rotate_at) {
        let mut rotated = path.as_os_str().to_owned();
        rotated.push(".1");
        std::fs::rename(path, rotated)?;
    }
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(path)?.write_all(&line)
}

/// Newest first, at most `limit` (log and `.1`).
pub fn read(vault: &Path, limit: usize) -> Vec<AuditEntry> {
    let path = log_path(vault);
    let mut rotated = path.as_os_str().to_owned();
    rotated.push(".1");
    let mut out = Vec::new();
    for file in [path, PathBuf::from(rotated)] {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        for line in text.lines().rev() {
            if let Ok(e) = serde_json::from_str::<AuditEntry>(line) {
                out.push(e);
                if out.len() >= limit {
                    return out;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_and_reads_newest_first() {
        let dir = crate::vault::tests::temp("audit");
        let vault = dir.join("vault.json");
        let log = log_path(&vault);
        for i in 0..30 {
            let mut e = entry(AuditEvent::Add, "local");
            e.t = i;
            e.key = Some(format!("key{i}"));
            append(&log, &e, 500).unwrap();
        }
        assert!(dir.join("vault-audit.jsonl.1").exists());
        let got = read(&vault, 3);
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].t, 29);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&log).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // The entry type has names, ids, domains, methods, codes: a value
        // cannot be put anywhere but a name field, which callers fill with
        // item names only.
        let v = serde_json::to_value(entry(AuditEvent::Reveal, "local")).unwrap();
        let fields: Vec<&String> = v.as_object().unwrap().keys().collect();
        assert_eq!(fields, ["event", "host", "t"]);
    }
}
