//! Images and links inside Markdown and HTML previews (spec 022 FR-015,
//! FR-016, research R11, R18): relative paths resolve on the document's
//! host (lexically; the daemon validates every path), `data:` pictures
//! decode locally, web pictures load only where the caller allows them
//! (the Markdown preview), everything else is refused. Links act on click:
//! host files open in Divider, `http`/`https`/`mailto` go to the system.

use divider_client::HostPlatform;

/// `data:` pictures up to this size.
pub const DATA_MAX: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blocked {
    /// A web picture where web pictures do not load (the HTML page).
    Web,
    File,
    Unc,
    Other,
    TooLarge,
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageRef {
    /// An absolute path on the document's host.
    Host(String),
    Data(Vec<u8>),
    /// An `http`/`https` URL the PC fetches (Markdown only).
    Web(String),
    Blocked(Blocked),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    Host(String),
    External(String),
    None,
}

/// The URL scheme, lowercased, when `s` starts with one (`C:` counts).
fn scheme(s: &str) -> Option<String> {
    let (head, _) = s.split_once(':')?;
    let mut chars = head.chars();
    let first = chars.next()?;
    (first.is_ascii_alphabetic() && chars.all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)))
        .then(|| head.to_ascii_lowercase())
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Percent-decodes to bytes; `None` on a bad escape.
pub fn percent_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = hex(*b.get(i + 1)?)?;
            let l = hex(*b.get(i + 2)?)?;
            out.push(h << 4 | l);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    Some(out)
}

/// Standard or URL-safe base64, whitespace ignored.
pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        acc = acc << 6 | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// `rel` resolved against the folder `dir` on a host: query and fragment
/// stripped, percent-decoded, `.`/`..` applied. `None` when it is absolute,
/// names a drive, a share or a scheme, or climbs above the root.
pub fn normalise(dir: &str, rel: &str, platform: HostPlatform) -> Option<String> {
    let rel = rel.split(['?', '#']).next().unwrap_or("");
    let rel = String::from_utf8(percent_decode(rel)?).ok()?;
    if rel.is_empty()
        || rel.starts_with(['/', '\\'])
        || rel.contains('\0')
        || scheme(&rel).is_some()
        || rel.starts_with('~')
    {
        return None;
    }
    let windows = platform == HostPlatform::Windows && !dir.starts_with('~');
    let seps: &[char] = if windows { &['/', '\\'] } else { &['/'] };
    // The root that `..` never leaves: "/", "~", "C:\".
    let (root, rest) = if let Some(r) = dir.strip_prefix('~') {
        ("~".to_owned(), r)
    } else if windows && dir.len() >= 2 && dir.as_bytes()[1] == b':' {
        (format!("{}\\", &dir[..2]), &dir[2..])
    } else if let Some(r) = dir.strip_prefix('/') {
        ("/".to_owned(), r)
    } else {
        return None;
    };
    let mut parts: Vec<&str> = rest.split(seps).filter(|p| !p.is_empty()).collect();
    for seg in rel.split(seps) {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    let sep = if windows { "\\" } else { "/" };
    Some(match root.as_str() {
        "~" if parts.is_empty() => "~".to_owned(),
        "~" => format!("~/{}", parts.join("/")),
        r => format!("{r}{}", parts.join(sep)),
    })
}

/// Where a document picture comes from; `web` allows `http`/`https`.
pub fn resolve_image(src: &str, doc_dir: &str, platform: HostPlatform, web: bool) -> ImageRef {
    let src = src.trim();
    if src.starts_with("\\\\") || src.starts_with("//") {
        return ImageRef::Blocked(Blocked::Unc);
    }
    match scheme(src).as_deref() {
        Some("data") => data_url(src),
        Some("http" | "https") if web => ImageRef::Web(src.to_owned()),
        Some("http" | "https") => ImageRef::Blocked(Blocked::Web),
        Some("file") => ImageRef::Blocked(Blocked::File),
        Some(s) if s.len() == 1 => ImageRef::Blocked(Blocked::File),
        Some(_) => ImageRef::Blocked(Blocked::Other),
        None => match normalise(doc_dir, src, platform) {
            Some(p) => ImageRef::Host(p),
            None => ImageRef::Blocked(Blocked::File),
        },
    }
}

const PICTURES: [&str; 7] = [
    "image/png",
    "image/jpeg",
    "image/jpg",
    "image/gif",
    "image/webp",
    "image/svg+xml",
    "image/bmp",
];

fn data_url(src: &str) -> ImageRef {
    // Base64 grows by a third; refuse before decoding anything big.
    if src.len() > DATA_MAX / 3 * 4 + 256 {
        return ImageRef::Blocked(Blocked::TooLarge);
    }
    let Some((meta, payload)) = src[5..].split_once(',') else {
        return ImageRef::Blocked(Blocked::Invalid);
    };
    let mut parts = meta.split(';');
    let mime = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let base64 = parts.any(|p| p.trim().eq_ignore_ascii_case("base64"));
    if !PICTURES.contains(&mime.as_str()) {
        return ImageRef::Blocked(Blocked::Other);
    }
    let bytes = if base64 {
        percent_decode(payload)
            .and_then(|p| String::from_utf8(p).ok())
            .and_then(|p| base64_decode(&p))
    } else {
        percent_decode(payload)
    };
    match bytes {
        Some(b) if b.len() > DATA_MAX => ImageRef::Blocked(Blocked::TooLarge),
        Some(b) if !b.is_empty() => ImageRef::Data(b),
        _ => ImageRef::Blocked(Blocked::Invalid),
    }
}

/// What a click on a link does.
pub fn resolve_link(href: &str, doc_dir: &str, platform: HostPlatform) -> LinkTarget {
    let href = href.trim();
    if href.is_empty() || href.starts_with('#') || href.starts_with(['/', '\\']) {
        return LinkTarget::None;
    }
    match scheme(href).as_deref() {
        Some("http" | "https" | "mailto") => LinkTarget::External(href.to_owned()),
        Some(_) => LinkTarget::None,
        None => normalise(doc_dir, href, platform).map_or(LinkTarget::None, LinkTarget::Host),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use HostPlatform::{Unix, Windows};

    #[test]
    fn normalise_table() {
        let d = "/home/u/repo/docs";
        for (rel, want) in [
            ("img/a.png", Some("/home/u/repo/docs/img/a.png")),
            ("./a.png", Some("/home/u/repo/docs/a.png")),
            ("../a.png", Some("/home/u/repo/a.png")),
            ("../../../../a.png", Some("/a.png")),
            ("../../../../../a.png", None),
            ("a%20b.png", Some("/home/u/repo/docs/a b.png")),
            ("a.png?raw=1#frag", Some("/home/u/repo/docs/a.png")),
            ("a%2", None),
            ("/etc/passwd", None),
            ("\\\\host\\share\\a.png", None),
            ("C:\\x.png", None),
            ("c:x.png", None),
            ("~/x.png", None),
            ("", None),
            ("a\\b.png", Some("/home/u/repo/docs/a\\b.png")),
        ] {
            assert_eq!(normalise(d, rel, Unix).as_deref(), want, "{rel}");
        }
        let w = "C:\\Users\\u\\repo";
        for (rel, want) in [
            ("img/a.png", Some("C:\\Users\\u\\repo\\img\\a.png")),
            ("img\\a.png", Some("C:\\Users\\u\\repo\\img\\a.png")),
            ("..\\..\\..\\a.png", Some("C:\\a.png")),
            ("..\\..\\..\\..\\a.png", None),
            ("D:\\a.png", None),
        ] {
            assert_eq!(normalise(w, rel, Windows).as_deref(), want, "{rel}");
        }
        assert_eq!(
            normalise("~/repo", "../x.md", Unix).as_deref(),
            Some("~/x.md")
        );
        assert_eq!(normalise("~/repo", "../../x.md", Unix), None);
        assert_eq!(
            normalise("~", "a/b.md", Windows).as_deref(),
            Some("~/a/b.md")
        );
        assert_eq!(normalise("relative/dir", "a.png", Unix), None);
    }

    #[test]
    fn images_table() {
        let d = "/r";
        let img = |s| resolve_image(s, d, Unix, false);
        assert_eq!(img("a.png"), ImageRef::Host("/r/a.png".into()));
        assert_eq!(img("http://x/a.png"), ImageRef::Blocked(Blocked::Web));
        assert_eq!(
            resolve_image("https://x/a.png", d, Unix, true),
            ImageRef::Web("https://x/a.png".into())
        );
        assert_eq!(
            resolve_image("HTTPS://x/b.svg", d, Unix, true),
            ImageRef::Web("HTTPS://x/b.svg".into())
        );
        assert_eq!(img("file:///etc/x.png"), ImageRef::Blocked(Blocked::File));
        assert_eq!(
            img("\\\\host\\share\\a.png"),
            ImageRef::Blocked(Blocked::Unc)
        );
        assert_eq!(img("//host/a.png"), ImageRef::Blocked(Blocked::Unc));
        assert_eq!(img("C:\\a.png"), ImageRef::Blocked(Blocked::File));
        assert_eq!(
            img("javascript:alert(1)"),
            ImageRef::Blocked(Blocked::Other)
        );
        assert_eq!(img("/etc/a.png"), ImageRef::Blocked(Blocked::File));
        assert_eq!(img("../../a.png"), ImageRef::Blocked(Blocked::File));
        assert_eq!(
            img("data:image/png;base64,iVBORw0KGgo="),
            ImageRef::Data(b"\x89PNG\r\n\x1a\n".to_vec())
        );
        assert_eq!(
            img("data:image/svg+xml,%3Csvg%2F%3E"),
            ImageRef::Data(b"<svg/>".to_vec())
        );
        assert_eq!(img("data:text/html,<b>"), ImageRef::Blocked(Blocked::Other));
        assert_eq!(
            img("data:image/png;base64"),
            ImageRef::Blocked(Blocked::Invalid)
        );
        assert_eq!(
            img("data:image/png;base64,***"),
            ImageRef::Blocked(Blocked::Invalid)
        );
        let big = format!(
            "data:image/png;base64,{}",
            "A".repeat(DATA_MAX / 3 * 4 + 300)
        );
        assert_eq!(img(&big), ImageRef::Blocked(Blocked::TooLarge));
    }

    #[test]
    fn links_table() {
        let d = "/r/docs";
        let l = |s| resolve_link(s, d, Unix);
        assert_eq!(l("other.md"), LinkTarget::Host("/r/docs/other.md".into()));
        assert_eq!(
            l("../README.md#usage"),
            LinkTarget::Host("/r/README.md".into())
        );
        assert_eq!(
            l("https://x.dev"),
            LinkTarget::External("https://x.dev".into())
        );
        assert_eq!(
            l("mailto:a@b.c"),
            LinkTarget::External("mailto:a@b.c".into())
        );
        assert_eq!(l("javascript:alert(1)"), LinkTarget::None);
        assert_eq!(l("JavaScript:alert(1)"), LinkTarget::None);
        assert_eq!(l("file:///etc/passwd"), LinkTarget::None);
        assert_eq!(l("data:text/html,x"), LinkTarget::None);
        assert_eq!(l("#section"), LinkTarget::None);
        assert_eq!(l("/etc/passwd"), LinkTarget::None);
        assert_eq!(l("\\\\host\\share"), LinkTarget::None);
        assert_eq!(l("ftp://x"), LinkTarget::None);
        assert_eq!(l("../../../x"), LinkTarget::None);
    }

    /// Every `src`/`href` of a hostile HTML report (T022): only the data
    /// and relative pictures and the web link survive.
    #[test]
    fn hostile_html_attributes() {
        let d = "/r";
        let srcs = [
            ("http://evil/x.png", false),
            ("\\\\host\\share\\a.png", false),
            ("data:image/png;base64,iVBORw0KGgo=", true),
            ("../r/img/a.png", true),
            ("file:///C:/Windows/win.ini", false),
        ];
        for (src, ok) in srcs {
            let r = resolve_image(src, d, Windows, false);
            assert_eq!(!matches!(r, ImageRef::Blocked(_)), ok, "{src}");
        }
        for (href, ok) in [
            ("javascript:fetch('x')", false),
            ("vbscript:x", false),
            ("https://example.com", true),
            ("http://evil/style.css", true),
        ] {
            assert_eq!(
                resolve_link(href, d, Windows) != LinkTarget::None,
                ok,
                "{href}"
            );
        }
    }
}
