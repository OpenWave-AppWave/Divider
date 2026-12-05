//! The public keys release lists must be signed with (contracts/feed.md
//! "Signature", "Key rotation"). `scripts/release.sh` reads the first one
//! to check its signature: keep one key per line in this form.

/// Primary (signs releases) and backup (offline; signs only a rotation release).
pub(crate) const TRUSTED_KEYS: [&str; 2] = [
    "RWQjQmKL5oMu+WCp0X3DjE1w3A1wxCxbFHFH2ZL2GweW6qCbE1oypywV",
    "RWQelUK2d0Joabq7scibGrBWiIoq07u49oKQJLWv7SJDte+x2RZBffGD",
];

/// Debug builds also trust the key in this variable (end-to-end tests).
#[cfg(debug_assertions)]
const TEST_KEY_ENV: &str = "DIVIDER_UPDATE_TEST_KEY";

/// The keys this build trusts.
pub(crate) fn trusted() -> Vec<String> {
    #[cfg_attr(not(debug_assertions), allow(unused_mut))]
    let mut keys: Vec<String> = TRUSTED_KEYS.iter().map(|k| (*k).to_owned()).collect();
    #[cfg(debug_assertions)]
    if let Ok(k) = std::env::var(TEST_KEY_ENV)
        && !k.trim().is_empty()
    {
        keys.push(k.trim().to_owned());
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_keys_decode() {
        for k in TRUSTED_KEYS {
            assert!(minisign_verify::PublicKey::from_base64(k).is_ok(), "{k}");
        }
        assert_ne!(TRUSTED_KEYS[0], TRUSTED_KEYS[1]);
    }

    #[test]
    fn test_keys_are_never_built_in() {
        for name in ["test-primary", "test-backup", "test-foreign"] {
            let k = super::super::testdata::key(name);
            assert!(!TRUSTED_KEYS.contains(&k.as_str()), "{name}");
        }
    }

    /// Release builds ignore the test key variable (`cargo test --release`).
    #[cfg(not(debug_assertions))]
    #[test]
    fn release_builds_ignore_the_test_key() {
        // SAFETY: single-threaded use of this variable in this test binary.
        unsafe { std::env::set_var("DIVIDER_UPDATE_TEST_KEY", "RWQx") };
        assert_eq!(trusted().len(), 2);
    }
}
