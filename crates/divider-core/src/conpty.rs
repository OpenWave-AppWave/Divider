//! The ConPTY build Divider ships with its Windows binary (spec 007 FR-003,
//! research R9): `conpty.dll` and `OpenConsole.exe` from
//! Microsoft.Windows.Console.ConPTY, next to `divider.exe`, pinned by
//! SHA-256. `portable-pty` loads `conpty.dll` from the executable's
//! directory first, and that DLL starts the `OpenConsole.exe` next to
//! itself; with either file missing Windows silently falls back to its own
//! console host, so sessions refuse to start instead.

use std::path::Path;

use sha2::{Digest, Sha256};

/// The shipped ConPTY package version (`scripts/conpty.sh` fetches it).
pub const VERSION: &str = "1.25.261109001";

/// A shipped file and its SHA-256 (lowercase hex).
#[derive(Debug, Clone, Copy)]
pub struct Pinned<'a> {
    pub name: &'a str,
    pub sha256: &'a str,
}

/// The files for this binary's architecture.
#[cfg(target_arch = "aarch64")]
pub const FILES: [Pinned<'static>; 2] = [
    Pinned {
        name: "conpty.dll",
        sha256: "3608cef830a1c4fbbf3981594ad3f64ebe2df6db98fe43a48a4ca7d2875d8959",
    },
    Pinned {
        name: "OpenConsole.exe",
        sha256: "c04334f450b5731930b63a28ac4da8a058367242dbcf2fb9b323ea25e5a23252",
    },
];
/// The files for this binary's architecture.
#[cfg(not(target_arch = "aarch64"))]
pub const FILES: [Pinned<'static>; 2] = [
    Pinned {
        name: "conpty.dll",
        sha256: "e971856f89748dc3b458125e9afdd79b5e9574a7c937676116d3cbbd3b71f492",
    },
    Pinned {
        name: "OpenConsole.exe",
        sha256: "b17e48b07ef153b420f0a6e178bacd31fb4c3390e21ae746586213fc0719a775",
    },
];

/// Checks `files` in `dir` (the directory of `exe`); the error is the
/// message `session.create` returns (contracts/sessions.md).
pub fn verify(dir: &Path, exe: &Path, files: &[Pinned<'_>]) -> Result<(), String> {
    for file in files {
        let path = dir.join(file.name);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(format!(
                    "ConPTY is incomplete: {} is missing next to {} (Divider ships conpty.dll and \
                     OpenConsole.exe with divider.exe); reinstall Divider",
                    file.name,
                    exe.display()
                ));
            }
            Err(e) => return Err(format!("ConPTY: cannot read {}: {e}", path.display())),
        };
        let sum: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if sum != file.sha256 {
            return Err(format!(
                "ConPTY is damaged: {} next to {} does not match the shipped build {VERSION}; \
                 reinstall Divider",
                file.name,
                exe.display()
            ));
        }
    }
    Ok(())
}

/// The shipped pair next to this executable, checked once per daemon.
#[cfg(windows)]
pub fn ensure() -> Result<(), String> {
    static CHECKED: std::sync::LazyLock<Result<(), String>> = std::sync::LazyLock::new(|| {
        let exe = std::env::current_exe().map_err(|e| format!("ConPTY: own path: {e}"))?;
        let dir = exe
            .parent()
            .ok_or("ConPTY: the executable has no directory")?;
        verify(dir, &exe, &FILES)
    });
    CHECKED.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(content: &[u8]) -> String {
        Sha256::digest(content)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    #[test]
    fn pinned_hashes_are_sha256_hex() {
        for f in FILES {
            assert_eq!(f.sha256.len(), 64, "{}", f.name);
            assert!(
                f.sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
        }
        assert_eq!(FILES.map(|f| f.name), ["conpty.dll", "OpenConsole.exe"]);
    }

    #[test]
    fn verifies_present_missing_and_damaged_files() {
        let dir = crate::daemon::tests::test_dir("conpty");
        let exe = dir.join("divider.exe");
        let (dll, host) = (sha(b"dll"), sha(b"host"));
        let files = [
            Pinned {
                name: "conpty.dll",
                sha256: &dll,
            },
            Pinned {
                name: "OpenConsole.exe",
                sha256: &host,
            },
        ];
        std::fs::write(dir.join("conpty.dll"), b"dll").unwrap();
        let err = verify(&dir, &exe, &files).unwrap_err();
        assert!(
            err.starts_with("ConPTY is incomplete: OpenConsole.exe is missing next to"),
            "{err}"
        );
        assert!(err.contains("divider.exe"), "{err}");
        std::fs::write(dir.join("OpenConsole.exe"), b"other").unwrap();
        let err = verify(&dir, &exe, &files).unwrap_err();
        assert!(
            err.starts_with("ConPTY is damaged: OpenConsole.exe") && err.contains("1.25.261109001"),
            "{err}"
        );
        std::fs::write(dir.join("OpenConsole.exe"), b"host").unwrap();
        verify(&dir, &exe, &files).unwrap();
    }
}
