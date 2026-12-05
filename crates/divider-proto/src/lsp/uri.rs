//! Canonical `file:` URIs of host paths (research R5, contracts/lsp-stream.md
//! "URIs"): every byte outside `A–Z a–z 0–9 - . _ ~ /` percent-encoded with
//! upper-case hex; Windows drive letters upper-case with a literal `:`, UNC
//! paths as `file://server/share/…`. Decoding accepts what servers produce
//! (`%3a`, lower-case drives, `localhost`, unencoded characters). Windows
//! rules are a `HostPlatform` value so every OS tests them.

use crate::fs::HostPlatform;

fn unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/')
}

fn encode_into(out: &mut String, s: &str) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for &b in s.as_bytes() {
        if unreserved(b) {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 15) as usize] as char);
        }
    }
}

fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The URI of absolute host path `path`.
pub fn path_to_uri(path: &str, platform: HostPlatform) -> String {
    let mut out = String::with_capacity(path.len() + 16);
    out.push_str("file://");
    match platform {
        HostPlatform::Unix => encode_into(&mut out, path),
        HostPlatform::Windows => {
            let p = path.replace('\\', "/");
            if let Some(unc) = p.strip_prefix("//") {
                encode_into(&mut out, unc);
                return out;
            }
            let b = p.as_bytes();
            if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
                out.push('/');
                out.push(b[0].to_ascii_uppercase() as char);
                out.push(':');
                encode_into(&mut out, &p[2..]);
            } else {
                encode_into(&mut out, &p);
            }
        }
    }
    out
}

/// The host path of a `file:` URI; `None` for other schemes, relative or
/// undecodable URIs.
pub fn uri_to_path(uri: &str, platform: HostPlatform) -> Option<String> {
    let scheme = uri.get(..5)?;
    if !scheme.eq_ignore_ascii_case("file:") {
        return None;
    }
    let rest = &uri[5..];
    let (authority, path) = match rest.strip_prefix("//") {
        Some(r) => match r.find('/') {
            Some(i) => (&r[..i], &r[i..]),
            None => (r, ""),
        },
        None => ("", rest),
    };
    let authority = decode(authority)?;
    let path = decode(path)?;
    let local = authority.is_empty() || authority.eq_ignore_ascii_case("localhost");
    match platform {
        HostPlatform::Unix => (local && path.starts_with('/')).then_some(path),
        HostPlatform::Windows => {
            if !local {
                let tail = path.strip_prefix('/')?;
                if tail.is_empty() {
                    return None;
                }
                return Some(format!("\\\\{authority}\\{}", tail.replace('/', "\\")));
            }
            let p = path.strip_prefix('/')?;
            let b = p.as_bytes();
            if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
                let rest = &p[2..];
                if !(rest.is_empty() || rest.starts_with('/')) {
                    return None;
                }
                let rest = if rest.is_empty() { "/" } else { rest };
                Some(format!(
                    "{}:{}",
                    b[0].to_ascii_uppercase() as char,
                    rest.replace('/', "\\")
                ))
            } else {
                None
            }
        }
    }
}

/// `uri` decoded and encoded again (the canonical spelling).
pub fn canonical_uri(uri: &str, platform: HostPlatform) -> Option<String> {
    uri_to_path(uri, platform).map(|p| path_to_uri(&p, platform))
}

#[cfg(test)]
mod tests {
    use super::*;
    use HostPlatform::{Unix, Windows};

    #[test]
    fn unix_encode_decode() {
        let cases = [
            ("/home/kc/a b.rs", "file:///home/kc/a%20b.rs"),
            ("/x/100%.rs", "file:///x/100%25.rs"),
            ("/x/a#b?c.rs", "file:///x/a%23b%3Fc.rs"),
            ("/x/zażółć.rs", "file:///x/za%C5%BC%C3%B3%C5%82%C4%87.rs"),
            ("/x/~tmp/a-b_c.d", "file:///x/~tmp/a-b_c.d"),
            ("/x/a:b", "file:///x/a%3Ab"),
        ];
        for (path, uri) in cases {
            assert_eq!(path_to_uri(path, Unix), uri);
            assert_eq!(uri_to_path(uri, Unix).as_deref(), Some(path));
        }
        assert_eq!(
            uri_to_path("file://localhost/a/b", Unix).as_deref(),
            Some("/a/b")
        );
        assert_eq!(uri_to_path("FILE:///a%3ab", Unix).as_deref(), Some("/a:b"));
        assert_eq!(uri_to_path("file:///a b", Unix).as_deref(), Some("/a b"));
        assert_eq!(uri_to_path("file:/a", Unix).as_deref(), Some("/a"));
        for bad in [
            "http://x/a",
            "file://server/share",
            "file:relative",
            "file:///a%zz",
            "file:///%FF",
            "",
            "file",
        ] {
            assert_eq!(uri_to_path(bad, Unix), None, "{bad}");
        }
        assert_eq!(
            canonical_uri("file://localhost/a%3ab%20c", Unix).as_deref(),
            Some("file:///a%3Ab%20c")
        );
    }

    #[test]
    fn windows_encode_decode() {
        let cases = [
            ("C:\\Users\\kc\\a.rs", "file:///C:/Users/kc/a.rs"),
            ("C:\\a b\\ż.rs", "file:///C:/a%20b/%C5%BC.rs"),
            ("\\\\server\\share\\x.rs", "file://server/share/x.rs"),
            ("D:\\", "file:///D:/"),
        ];
        for (path, uri) in cases {
            assert_eq!(path_to_uri(path, Windows), uri);
            assert_eq!(uri_to_path(uri, Windows).as_deref(), Some(path));
        }
        assert_eq!(path_to_uri("c:/x/y", Windows), "file:///C:/x/y");
        for spelling in [
            "file:///c:/Users/kc/a.rs",
            "file:///c%3A/Users/kc/a.rs",
            "file:///C%3a/Users/kc/a.rs",
            "file://localhost/C:/Users/kc/a.rs",
        ] {
            assert_eq!(
                canonical_uri(spelling, Windows).as_deref(),
                Some("file:///C:/Users/kc/a.rs"),
                "{spelling}"
            );
        }
        for bad in [
            "file:///Users/kc",
            "file:///C:x",
            "file://server/",
            "ftp://x",
        ] {
            assert_eq!(uri_to_path(bad, Windows), None, "{bad}");
        }
    }
}
