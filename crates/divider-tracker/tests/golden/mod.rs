//! Golden files: compared byte for byte; `DIVIDER_BLESS=1` rewrites them.

use std::path::PathBuf;

pub fn check(dir: &str, name: &str, got: &str) {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(dir)
        .join(name);
    if std::env::var_os("DIVIDER_BLESS").is_some() {
        std::fs::write(&path, got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e} (DIVIDER_BLESS=1 writes it)", path.display()));
    assert_eq!(got, want, "golden {}", path.display());
}
