//! The release list (spec 013 contracts/feed.md, data-model.md "Feed"):
//! parsing, every field rule, and URL resolution.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use super::{Channel, Kind, UntrustedReason};

pub const MAX_MANIFEST: u64 = 1024 * 1024;
pub const MAX_SIGNATURE: u64 = 4096;
pub const MAX_FILE: u64 = 512 * 1024 * 1024;
const MAX_NOTES: usize = 2000;

/// The platforms a package may name (bootstrap `KNOWN`).
pub const PLATFORMS: [&str; 6] = [
    "windows-x86_64",
    "windows-aarch64",
    "linux-x86_64",
    "linux-aarch64",
    "macos-x86_64",
    "macos-aarch64",
];

/// A verified release list (format 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub channel: Channel,
    pub version: String,
    pub commit: String,
    pub published: String,
    pub protocol: u32,
    pub min_protocol: u32,
    pub notes: String,
    /// Packages of known kinds and platforms (others are ignored).
    pub packages: Vec<Package>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    pub kind: Kind,
    pub platform: String,
    pub files: Vec<FileEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FileEntry {
    /// Install name relative to the package folder (`a/b/c`).
    pub path: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Deserialize)]
struct RawManifest {
    version: String,
    commit: String,
    published: String,
    protocol: u32,
    min_protocol: u32,
    #[serde(default)]
    notes: String,
    packages: Vec<Value>,
}

#[derive(Deserialize)]
struct RawPackage {
    files: Vec<FileEntry>,
}

/// `name` with `.exe` on Windows platforms.
pub fn exe(platform: &str, name: &str) -> String {
    if platform.starts_with("windows-") {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

impl Package {
    /// The file the install id hashes: the desktop program or the host
    /// binary.
    pub fn main_file(&self) -> Option<&FileEntry> {
        let name = match self.kind {
            Kind::Desktop => exe(&self.platform, "divider-desktop"),
            Kind::Host => exe(&self.platform, "divider"),
        };
        self.file(&name)
    }

    pub fn file(&self, path: &str) -> Option<&FileEntry> {
        self.files.iter().find(|f| f.path == path)
    }

    /// Total bytes of the package.
    pub fn size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}

impl Manifest {
    pub fn package(&self, kind: Kind, platform: &str) -> Option<&Package> {
        self.packages
            .iter()
            .find(|p| p.kind == kind && p.platform == platform)
    }

    /// `notes` for display: control characters other than `\n` removed.
    pub fn notes_shown(&self) -> String {
        self.notes
            .chars()
            .filter(|c| *c == '\n' || !c.is_control())
            .collect()
    }
}

/// Parses and validates the manifest bytes (feed.md "Verification" step 4)
/// for `channel`.
pub fn parse(bytes: &[u8], channel: Channel) -> Result<Manifest, UntrustedReason> {
    let bad = |m: String| UntrustedReason::BadManifest(m);
    let value: Value = serde_json::from_slice(bytes).map_err(|e| bad(e.to_string()))?;
    let Some(obj) = value.as_object() else {
        return Err(bad("not a JSON object".into()));
    };
    match obj.get("format").and_then(Value::as_u64) {
        Some(1) => {}
        Some(n) => return Err(UntrustedReason::UnknownFormat(n)),
        None => return Err(bad("format is missing".into())),
    }
    if obj.get("product").and_then(Value::as_str) != Some("divider") {
        return Err(UntrustedReason::WrongProduct);
    }
    // Preview carries every newer stable (spec 023 "Verification additions" step 4).
    let got = obj.get("channel").and_then(Value::as_str).unwrap_or("");
    let list_channel = match (got, channel) {
        ("stable", _) => Channel::Stable,
        ("preview", Channel::Preview) => Channel::Preview,
        _ => {
            return Err(UntrustedReason::WrongChannel {
                got: got.chars().take(32).collect(),
                want: channel,
            });
        }
    };
    let raw: RawManifest = serde_json::from_value(value).map_err(|e| bad(e.to_string()))?;
    if semver_ok(&raw.version).is_none() {
        return Err(bad(format!(
            "version {:?} is not a semantic version",
            raw.version
        )));
    }
    if !(raw.commit.len() == 40 && raw.commit.bytes().all(is_lower_hex)) {
        return Err(bad("commit is not 40 lowercase hex digits".into()));
    }
    if !rfc3339_utc(&raw.published) {
        return Err(bad("published is not YYYY-MM-DDTHH:MM:SSZ".into()));
    }
    if raw.min_protocol > raw.protocol {
        return Err(bad("min_protocol is above protocol".into()));
    }
    if raw.notes.chars().count() > MAX_NOTES {
        return Err(bad("notes are longer than 2,000 characters".into()));
    }
    if raw.packages.is_empty() || raw.packages.len() > 32 {
        return Err(bad("a release lists 1 to 32 packages".into()));
    }
    let mut seen = HashSet::new();
    let mut packages = Vec::new();
    for value in raw.packages {
        let field = |name: &str| value.get(name).and_then(Value::as_str).map(str::to_owned);
        let (Some(kind), Some(platform)) = (field("kind"), field("platform")) else {
            return Err(bad("a package needs a kind and a platform".into()));
        };
        if !seen.insert((kind.clone(), platform.clone())) {
            return Err(bad(format!("package {kind} {platform} is listed twice")));
        }
        let kind = match kind.as_str() {
            "desktop" => Kind::Desktop,
            "host" => Kind::Host,
            _ => continue, // a later kind within format 1
        };
        if !PLATFORMS.contains(&platform.as_str()) {
            continue;
        }
        let p: RawPackage = serde_json::from_value(value).map_err(|e| bad(e.to_string()))?;
        let package = Package {
            kind,
            platform,
            files: p.files,
        };
        check_package(&package)?;
        packages.push(package);
    }
    Ok(Manifest {
        channel: list_channel,
        version: raw.version,
        commit: raw.commit,
        published: raw.published,
        protocol: raw.protocol,
        min_protocol: raw.min_protocol,
        notes: raw.notes,
        packages,
    })
}

fn check_package(p: &Package) -> Result<(), UntrustedReason> {
    let bad = |m: String| UntrustedReason::BadManifest(m);
    let what = format!("package {} {}", p.kind.as_str(), p.platform);
    if p.files.is_empty() || p.files.len() > 64 {
        return Err(bad(format!("{what}: a package lists 1 to 64 files")));
    }
    let mut paths = HashSet::new();
    for f in &p.files {
        if !valid_path(&f.path) {
            return Err(UntrustedReason::BadPath(f.path.chars().take(200).collect()));
        }
        if !paths.insert(f.path.as_str()) {
            return Err(bad(format!("{what}: {} is listed twice", f.path)));
        }
        if f.size == 0 || f.size > MAX_FILE {
            return Err(bad(format!("{what}: {} has size {}", f.path, f.size)));
        }
        if !(f.sha256.len() == 64 && f.sha256.bytes().all(is_lower_hex)) {
            return Err(bad(format!("{what}: {} has a bad sha256", f.path)));
        }
        if f.url.is_empty() || f.url.len() > 2048 {
            return Err(bad(format!("{what}: {} has a bad url", f.path)));
        }
    }
    // A file must not also be a folder of another file.
    for f in &p.files {
        let dir = format!("{}/", f.path);
        if p.files.iter().any(|g| g.path.starts_with(&dir)) {
            return Err(UntrustedReason::BadPath(f.path.clone()));
        }
    }
    let required: Vec<String> = match p.kind {
        Kind::Desktop => vec![
            exe(&p.platform, "divider-desktop"),
            exe(&p.platform, "Divider"),
        ],
        Kind::Host if p.platform.starts_with("windows-") => vec![
            "divider.exe".into(),
            "conpty.dll".into(),
            "OpenConsole.exe".into(),
        ],
        Kind::Host => vec!["divider".into()],
    };
    for name in required {
        if p.file(&name).is_none() {
            return Err(bad(format!("{what}: {name} is missing")));
        }
    }
    Ok(())
}

/// 1–8 components joined by `/`, each `[A-Za-z0-9][A-Za-z0-9._-]{0,99}`.
pub fn valid_path(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    (1..=8).contains(&parts.len())
        && parts.iter().all(|c| {
            let b = c.as_bytes();
            !b.is_empty()
                && b.len() <= 100
                && b[0].is_ascii_alphanumeric()
                && b.iter()
                    .all(|&x| x.is_ascii_alphanumeric() || matches!(x, b'.' | b'_' | b'-'))
                && *c != "."
                && *c != ".."
        })
}

fn is_lower_hex(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
}

fn semver_ok(v: &str) -> Option<()> {
    divider_proto::version::cmp(v, v).map(drop)
}

fn rfc3339_utc(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 20
        && b.iter().enumerate().all(|(i, &c)| match i {
            4 | 7 => c == b'-',
            10 => c == b'T',
            13 | 16 => c == b':',
            19 => c == b'Z',
            _ => c.is_ascii_digit(),
        })
}

/// Where something of the feed is read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Location {
    Path(PathBuf),
    Http(String),
}

impl std::fmt::Display for Location {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Location::Path(p) => write!(f, "{}", p.display()),
            Location::Http(u) => f.write_str(u),
        }
    }
}

impl Location {
    /// This location with `suffix` appended to its last segment.
    pub fn with_suffix(&self, suffix: &str) -> Location {
        match self {
            Location::Path(p) => {
                let mut s = p.clone().into_os_string();
                s.push(suffix);
                Location::Path(s.into())
            }
            Location::Http(u) => Location::Http(format!("{u}{suffix}")),
        }
    }
}

/// Resolves a file's `url` against the manifest's location (RFC 3986
/// §5.2). Folder manifests take relative references as paths relative to
/// the manifest's folder; absolute `file:`/`http(s):` URLs are taken as they
/// are.
pub fn resolve(base: &Location, reference: &str) -> Result<Location, UntrustedReason> {
    let bad = || UntrustedReason::BadManifest(format!("url {reference:?} cannot be used"));
    if reference
        .chars()
        .any(|c| c.is_control() || c == '\\' || c == ' ')
    {
        return Err(bad());
    }
    if let Some(scheme) = scheme_of(reference) {
        return match scheme.to_ascii_lowercase().as_str() {
            "http" | "https" => Ok(Location::Http(reference.to_owned())),
            "file" => file_url_path(reference).map(Location::Path).ok_or_else(bad),
            _ => Err(bad()),
        };
    }
    match base {
        Location::Http(base) => resolve_http(base, reference)
            .map(Location::Http)
            .ok_or_else(bad),
        Location::Path(manifest) => {
            if reference.starts_with('/') || reference.contains(['?', '#']) {
                return Err(bad());
            }
            let decoded = percent_decode(reference).ok_or_else(bad)?;
            let mut dir = manifest.parent().map(Path::to_path_buf).unwrap_or_default();
            let parts: Vec<&str> = decoded.split('/').collect();
            for (i, part) in parts.iter().enumerate() {
                match *part {
                    "" | "." if i + 1 < parts.len() => {}
                    "" | "." => return Err(bad()),
                    ".." => {
                        dir.pop();
                    }
                    p if p.contains(['\\', ':']) => return Err(bad()),
                    p => dir.push(p),
                }
            }
            Ok(Location::Path(dir))
        }
    }
}

fn scheme_of(s: &str) -> Option<&str> {
    let (scheme, _) = s.split_once(':')?;
    let mut b = scheme.bytes();
    (b.next()?.is_ascii_alphabetic()
        && b.all(|c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.')))
    .then_some(scheme)
}

/// `scheme://authority` and the rest of an http URL.
fn split_http(url: &str) -> Option<(&str, &str)> {
    let after = url.find("://")? + 3;
    let end = url[after..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| after + i);
    Some((&url[..end], &url[end..]))
}

fn resolve_http(base: &str, reference: &str) -> Option<String> {
    let (origin, rest) = split_http(base)?;
    let scheme = &origin[..origin.find(':')?];
    let base_path = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
    let base_query = rest.find('?').map(|i| {
        let q = &rest[i..];
        &q[..q.find('#').unwrap_or(q.len())]
    });
    let (ref_main, frag) = match reference.split_once('#') {
        Some((a, f)) => (a, Some(f)),
        None => (reference, None),
    };
    let (ref_path, ref_query) = match ref_main.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (ref_main, None),
    };
    let mut out = if let Some(net) = ref_path.strip_prefix("//") {
        let (auth, path) = net.split_at(net.find('/').unwrap_or(net.len()));
        format!("{scheme}://{auth}{}", remove_dot_segments(path))
    } else if ref_path.is_empty() {
        let mut s = format!("{origin}{base_path}");
        if ref_query.is_none()
            && let Some(q) = base_query
        {
            s.push_str(q);
        }
        s
    } else if ref_path.starts_with('/') {
        format!("{origin}{}", remove_dot_segments(ref_path))
    } else {
        let merged = match base_path.rfind('/') {
            Some(i) => format!("{}{ref_path}", &base_path[..=i]),
            None => format!("/{ref_path}"),
        };
        format!("{origin}{}", remove_dot_segments(&merged))
    };
    if let Some(q) = ref_query {
        out.push('?');
        out.push_str(q);
    }
    if let Some(f) = frag {
        out.push('#');
        out.push_str(f);
    }
    Some(out)
}

/// RFC 3986 §5.2.4.
fn remove_dot_segments(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let segs: Vec<&str> = path.split('/').collect();
    let n = segs.len();
    for (i, seg) in segs.iter().enumerate() {
        let last = i + 1 == n;
        match *seg {
            "." => {
                if last {
                    out.push("");
                }
            }
            ".." => {
                if out.len() > 1 {
                    out.pop();
                }
                if last {
                    out.push("");
                }
            }
            s => out.push(s),
        }
    }
    let joined = out.join("/");
    if path.starts_with('/') && !joined.starts_with('/') {
        format!("/{joined}")
    } else {
        joined
    }
}

/// `%XX` decoding; `None` for broken escapes or non-UTF-8 results.
pub fn percent_decode(s: &str) -> Option<String> {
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

/// `file:///C:/x` → `C:/x`; `file:///home/x` → `/home/x`;
/// `file://server/share/x` → `//server/share/x` (UNC). `None` when broken.
pub fn file_url_path(url: &str) -> Option<PathBuf> {
    let rest = url
        .get(..7)?
        .eq_ignore_ascii_case("file://")
        .then(|| &url[7..])?;
    let rest = rest.split(['?', '#']).next()?;
    let decoded = percent_decode(rest)?;
    let path = if let Some(local) = decoded.strip_prefix('/') {
        let b = local.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            local.to_owned()
        } else {
            format!("/{local}")
        }
    } else if decoded.to_ascii_lowercase().starts_with("localhost/") {
        decoded[9..].to_owned()
    } else if decoded.is_empty() {
        return None;
    } else {
        format!("//{decoded}")
    };
    (!path.contains('\0')).then(|| PathBuf::from(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sha(c: char) -> String {
        std::iter::repeat_n(c, 64).collect()
    }

    fn manifest(packages: Value) -> Value {
        serde_json::json!({
            "format": 1, "product": "divider", "channel": "stable", "version": "1.2.3",
            "commit": "0123456789abcdef0123456789abcdef01234567",
            "published": "2026-12-01T12:00:00Z", "protocol": 2, "min_protocol": 1,
            "notes": "fix: a\nfeat: b", "packages": packages, "future_field": {"x": 1}
        })
    }

    fn host(platform: &str, files: &[&str]) -> Value {
        let files: Vec<Value> = files
            .iter()
            .map(|p| serde_json::json!({"path": p, "url": format!("../f/{p}"), "size": 3, "sha256": sha('a')}))
            .collect();
        serde_json::json!({"kind": "host", "platform": platform, "files": files})
    }

    fn parse_v(v: &Value) -> Result<Manifest, UntrustedReason> {
        parse(&serde_json::to_vec(v).unwrap(), Channel::Stable)
    }

    #[test]
    fn valid_manifest_parses_and_ignores_unknowns() {
        let v = manifest(serde_json::json!([
            host("linux-x86_64", &["divider"]),
            host("windows-x86_64", &["divider.exe", "conpty.dll", "OpenConsole.exe"]),
            host("plan9-mips", &["divider"]),
            {"kind": "plugin", "platform": "linux-x86_64", "files": "whatever"},
        ]));
        let m = parse_v(&v).unwrap();
        assert_eq!(m.version, "1.2.3");
        assert_eq!(m.packages.len(), 2);
        assert!(m.package(Kind::Host, "linux-x86_64").is_some());
        assert_eq!(
            m.package(Kind::Host, "linux-x86_64")
                .unwrap()
                .main_file()
                .unwrap()
                .path,
            "divider"
        );
    }

    #[test]
    fn preview_accepts_stable_lists_and_keeps_their_channel() {
        let stable = manifest(serde_json::json!([host("linux-x86_64", &["divider"])]));
        let bytes = serde_json::to_vec(&stable).unwrap();
        assert_eq!(
            parse(&bytes, Channel::Preview).unwrap().channel,
            Channel::Stable
        );
        let mut preview = stable.clone();
        preview["channel"] = "preview".into();
        let bytes = serde_json::to_vec(&preview).unwrap();
        assert_eq!(
            parse(&bytes, Channel::Preview).unwrap().channel,
            Channel::Preview
        );
        assert!(matches!(
            parse(&bytes, Channel::Stable),
            Err(UntrustedReason::WrongChannel { .. })
        ));
    }

    #[test]
    fn every_rule_rejects_once() {
        let ok = || manifest(serde_json::json!([host("linux-x86_64", &["divider"])]));
        type Case = (
            &'static str,
            Box<dyn Fn(&mut Value)>,
            fn(&UntrustedReason) -> bool,
        );
        let cases: Vec<Case> = vec![
            ("format", Box::new(|v| v["format"] = 2.into()), |r| {
                matches!(r, UntrustedReason::UnknownFormat(2))
            }),
            (
                "product",
                Box::new(|v| v["product"] = "other".into()),
                |r| matches!(r, UntrustedReason::WrongProduct),
            ),
            (
                "channel",
                Box::new(|v| v["channel"] = "preview".into()),
                |r| matches!(r, UntrustedReason::WrongChannel { .. }),
            ),
            ("version", Box::new(|v| v["version"] = "1.2".into()), |r| {
                matches!(r, UntrustedReason::BadManifest(_))
            }),
            ("commit", Box::new(|v| v["commit"] = "ABC".into()), |r| {
                matches!(r, UntrustedReason::BadManifest(_))
            }),
            (
                "published",
                Box::new(|v| v["published"] = "2026-12-01 12:00".into()),
                |r| matches!(r, UntrustedReason::BadManifest(_)),
            ),
            (
                "min_protocol",
                Box::new(|v| v["min_protocol"] = 3.into()),
                |r| matches!(r, UntrustedReason::BadManifest(_)),
            ),
            (
                "notes",
                Box::new(|v| v["notes"] = "x".repeat(2001).into()),
                |r| matches!(r, UntrustedReason::BadManifest(_)),
            ),
            (
                "no packages",
                Box::new(|v| v["packages"] = serde_json::json!([])),
                |r| matches!(r, UntrustedReason::BadManifest(_)),
            ),
            (
                "dup package",
                Box::new(|v| {
                    v["packages"] = serde_json::json!([
                        host("linux-x86_64", &["divider"]),
                        host("linux-x86_64", &["divider"])
                    ])
                }),
                |r| matches!(r, UntrustedReason::BadManifest(_)),
            ),
            (
                "dotdot",
                Box::new(|v| v["packages"][0]["files"][0]["path"] = "../x".into()),
                |r| matches!(r, UntrustedReason::BadPath(_)),
            ),
            (
                "backslash",
                Box::new(|v| v["packages"][0]["files"][0]["path"] = "a\\divider".into()),
                |r| matches!(r, UntrustedReason::BadPath(_)),
            ),
            (
                "absolute",
                Box::new(|v| v["packages"][0]["files"][0]["path"] = "/divider".into()),
                |r| matches!(r, UntrustedReason::BadPath(_)),
            ),
            (
                "size 0",
                Box::new(|v| v["packages"][0]["files"][0]["size"] = 0.into()),
                |r| matches!(r, UntrustedReason::BadManifest(_)),
            ),
            (
                "size big",
                Box::new(|v| v["packages"][0]["files"][0]["size"] = (MAX_FILE + 1).into()),
                |r| matches!(r, UntrustedReason::BadManifest(_)),
            ),
            (
                "sha",
                Box::new(|v| v["packages"][0]["files"][0]["sha256"] = sha('A').into()),
                |r| matches!(r, UntrustedReason::BadManifest(_)),
            ),
            (
                "missing divider",
                Box::new(|v| v["packages"][0]["files"][0]["path"] = "other".into()),
                |r| matches!(r, UntrustedReason::BadManifest(_)),
            ),
            (
                "windows bundle",
                Box::new(|v| {
                    v["packages"] = serde_json::json!([host("windows-x86_64", &["divider.exe"])])
                }),
                |r| matches!(r, UntrustedReason::BadManifest(_)),
            ),
            (
                "file is a folder",
                Box::new(|v| {
                    v["packages"] =
                        serde_json::json!([host("linux-x86_64", &["divider", "divider/x"])])
                }),
                |r| matches!(r, UntrustedReason::BadPath(_)),
            ),
            (
                "not json",
                Box::new(|v| *v = Value::String("x".into())),
                |r| matches!(r, UntrustedReason::BadManifest(_)),
            ),
        ];
        assert!(parse_v(&ok()).is_ok());
        for (name, change, expect) in cases {
            let mut v = ok();
            change(&mut v);
            let got = parse_v(&v).expect_err(name);
            assert!(expect(&got), "{name}: {got:?}");
        }
    }

    #[test]
    fn path_rules() {
        for good in [
            "divider",
            "divider-hosts/linux-x86_64/divider",
            "a.b_c-d",
            "CONPTY-LICENSE.txt",
        ] {
            assert!(valid_path(good), "{good}");
        }
        let long = "a/".repeat(8) + "a";
        for bad in [
            "", ".", "..", "a/../b", "a//b", ".hidden", "a b", "a\\b", "C:x", &long, "-x",
        ] {
            assert!(!valid_path(bad), "{bad}");
        }
    }

    #[test]
    fn urls_resolve_against_folders_and_http() {
        let folder = Location::Path(PathBuf::from("/feed/preview/manifest.json"));
        assert_eq!(
            resolve(&folder, "../files/1.0.0/host-linux-x86_64/divider").unwrap(),
            Location::Path(PathBuf::from("/feed/files/1.0.0/host-linux-x86_64/divider"))
        );
        assert_eq!(
            resolve(&folder, "x%20y").unwrap(),
            Location::Path(PathBuf::from("/feed/preview/x y"))
        );
        assert!(resolve(&folder, "/etc/passwd").is_err());
        assert!(resolve(&folder, "ftp://x/y").is_err());
        assert!(resolve(&folder, "a\\b").is_err());
        let http = Location::Http("https://u.example/divider/preview/manifest.json".into());
        assert_eq!(
            resolve(&http, "../files/1.0.0/a").unwrap(),
            Location::Http("https://u.example/divider/files/1.0.0/a".into())
        );
        assert_eq!(
            resolve(&http, "../../../../x").unwrap(),
            Location::Http("https://u.example/x".into())
        );
        assert_eq!(
            resolve(&http, "/abs/b?q=1").unwrap(),
            Location::Http("https://u.example/abs/b?q=1".into())
        );
        assert_eq!(
            resolve(&http, "//cdn.example/f").unwrap(),
            Location::Http("https://cdn.example/f".into())
        );
        assert_eq!(
            resolve(&http, "https://gh.example/r/a").unwrap(),
            Location::Http("https://gh.example/r/a".into())
        );
        // Windows folders keep their form.
        let win = Location::Path(PathBuf::from("C:/feed/stable/manifest.json"));
        assert_eq!(
            resolve(&win, "../files/a").unwrap(),
            Location::Path(PathBuf::from("C:/feed/files/a"))
        );
    }

    #[test]
    fn file_urls() {
        assert_eq!(
            file_url_path("file:///home/k/feed"),
            Some("/home/k/feed".into())
        );
        assert_eq!(
            file_url_path("file:///C:/feed%20x"),
            Some("C:/feed x".into())
        );
        assert_eq!(
            file_url_path("FILE://server/share/f"),
            Some("//server/share/f".into())
        );
        assert_eq!(
            file_url_path("file://localhost/srv/f"),
            Some("/srv/f".into())
        );
        assert_eq!(file_url_path("file://"), None);
        assert_eq!(file_url_path("file:///a%zz"), None);
    }

    #[test]
    fn notes_lose_control_characters() {
        let mut v = manifest(serde_json::json!([host("linux-x86_64", &["divider"])]));
        v["notes"] = "a\u{1b}[31mb\nc\r".into();
        assert_eq!(parse_v(&v).unwrap().notes_shown(), "a[31mb\nc");
    }
}
