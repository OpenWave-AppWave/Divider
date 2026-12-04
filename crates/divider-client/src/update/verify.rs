//! Signature check of a release list (contracts/feed.md "Verification"
//! steps 3 and 5).

use minisign_verify::{Error as MsError, PublicKey, Signature};

use super::UntrustedReason;
use super::feed::Manifest;

/// Verifies `signature` (minisign text) over `manifest` with one of `keys`
/// (base64 public keys, picked by key id); returns the trusted comment.
pub fn signature(
    signature: &[u8],
    manifest: &[u8],
    keys: &[String],
) -> Result<String, UntrustedReason> {
    let text = std::str::from_utf8(signature).map_err(|_| UntrustedReason::BadSignature)?;
    let sig = Signature::decode(text).map_err(|_| UntrustedReason::BadSignature)?;
    for key in keys {
        let Ok(key) = PublicKey::from_base64(key.trim()) else {
            continue;
        };
        match key.verify(manifest, &sig, true) {
            Ok(()) => return Ok(sig.trusted_comment().to_owned()),
            Err(MsError::UnexpectedKeyId) => continue,
            Err(_) => return Err(UntrustedReason::BadSignature),
        }
    }
    Err(UntrustedReason::UnknownKey)
}

/// The trusted comment a release list's signature must carry.
pub fn expected_comment(m: &Manifest) -> String {
    format!(
        "divider {} {} {}",
        m.channel.as_str(),
        m.version,
        m.published
    )
}

#[cfg(test)]
mod tests {
    use super::super::testdata;
    use super::*;

    #[test]
    fn good_foreign_and_tampered() {
        let feed = testdata::feed();
        let m = std::fs::read(feed.join("stable/manifest.json")).unwrap();
        let s = std::fs::read(feed.join("stable/manifest.json.minisig")).unwrap();
        let primary = vec![testdata::key("test-primary")];
        let comment = signature(&s, &m, &primary).unwrap();
        assert!(comment.starts_with("divider stable 9.0.0 "), "{comment}");
        assert_eq!(
            signature(&s, &m, &[testdata::key("test-foreign")]),
            Err(UntrustedReason::UnknownKey)
        );
        let mut changed = m.clone();
        let i = changed.len() / 2;
        changed[i] ^= 1;
        assert_eq!(
            signature(&s, &changed, &primary),
            Err(UntrustedReason::BadSignature)
        );
        // A changed trusted comment breaks the global signature.
        let text = String::from_utf8(s.clone()).unwrap();
        let forged = text.replace("divider stable 9.0.0", "divider stable 9.9.9");
        assert_eq!(
            signature(forged.as_bytes(), &m, &primary),
            Err(UntrustedReason::BadSignature)
        );
        assert_eq!(
            signature(b"garbage", &m, &primary),
            Err(UntrustedReason::BadSignature)
        );
    }
}
