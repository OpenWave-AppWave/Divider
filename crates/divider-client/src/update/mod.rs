//! Automatic updates (spec 013 contracts/client-api.md): read a signed
//! release list from a folder, `file://` or `http(s)://` source, verify it,
//! download and verify a package. Blocking API: callers run it on a
//! background thread.

mod download;
pub mod feed;
mod fetch;
mod github;
mod keys;
mod verify;

#[cfg(test)]
mod testdata;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};

pub use download::{download, install_host};
pub use feed::{FileEntry, Location, Manifest, Package};
pub use github::GITHUB_REPO;

pub use divider_proto::version::Channel;

/// Which package of a release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Desktop,
    Host,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Desktop => "desktop",
            Kind::Host => "host",
        }
    }
}

/// Where releases come from (data-model.md "Source"; spec 023 adds GitHub).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateSource {
    /// The releases of [`GITHUB_REPO`] (the default).
    GitHub,
    Folder(PathBuf),
    FileUrl(PathBuf),
    /// Without a trailing `/`.
    Http(String),
}

pub const SOURCE_FORMS: &str =
    "use github, an absolute folder path, a file:/// address, or an http:// or https:// address";

/// The saved source text: absent or empty means GitHub.
pub fn source_or_github(saved: Option<&str>) -> Result<UpdateSource, UpdateError> {
    match saved.map(str::trim) {
        None | Some("") => Ok(UpdateSource::GitHub),
        Some(s) => s.parse(),
    }
}

impl std::str::FromStr for UpdateSource {
    type Err = UpdateError;
    fn from_str(s: &str) -> Result<Self, UpdateError> {
        let s = s.trim();
        let bad = || {
            UpdateError::BadSource(format!(
                "{:?} is not an update source: {SOURCE_FORMS}",
                s.chars().take(80).collect::<String>()
            ))
        };
        if s.eq_ignore_ascii_case("github") {
            return Ok(UpdateSource::GitHub);
        }
        if s.is_empty() || s.contains('\0') {
            return Err(bad());
        }
        let lower = s.get(..8).unwrap_or(s).to_ascii_lowercase();
        if lower.starts_with("http://") || lower.starts_with("https://") {
            let (origin, _) = s.split_at(s.find("://").map_or(0, |i| i + 3));
            let authority = s[origin.len()..]
                .split(['/', '?', '#'])
                .next()
                .unwrap_or("");
            if s.len() > 2048
                || authority.is_empty()
                || authority.contains('@')
                || s.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                return Err(bad());
            }
            return Ok(UpdateSource::Http(s.trim_end_matches('/').to_owned()));
        }
        if lower.starts_with("file://") {
            return feed::file_url_path(s)
                .map(UpdateSource::FileUrl)
                .ok_or_else(bad);
        }
        if let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
            let home = home().ok_or_else(bad)?;
            return Ok(UpdateSource::Folder(home.join(rest)));
        }
        let b = s.as_bytes();
        let drive = b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/');
        let unc = s.starts_with("\\\\") || s.starts_with("//");
        if drive || unc || s.starts_with('/') {
            return Ok(UpdateSource::Folder(PathBuf::from(s)));
        }
        Err(bad())
    }
}

impl std::fmt::Display for UpdateSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateSource::GitHub => write!(f, "github.com/{GITHUB_REPO}"),
            UpdateSource::Folder(p) | UpdateSource::FileUrl(p) => write!(f, "{}", p.display()),
            UpdateSource::Http(u) => f.write_str(u),
        }
    }
}

fn home() -> Option<PathBuf> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(name)
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

impl UpdateSource {
    /// Where the release list of `channel` is, plus the release tag for
    /// GitHub (contracts/client-github.md "Locate"; asks GitHub).
    fn locate(&self, channel: Channel) -> Result<(Location, Option<String>), UpdateError> {
        Ok(match self {
            UpdateSource::GitHub => {
                let tag = github::locate(channel)?;
                (github::manifest(&tag), Some(tag))
            }
            UpdateSource::Folder(p) | UpdateSource::FileUrl(p) => (
                Location::Path(p.join(channel.as_str()).join("manifest.json")),
                None,
            ),
            UpdateSource::Http(u) => (
                Location::Http(format!("{u}/{}/manifest.json", channel.as_str())),
                None,
            ),
        })
    }

    /// The first-install zip of `version` (shown to unmanaged copies).
    pub fn zip(&self, version: &str, platform: &str) -> String {
        let name = format!("Divider-{version}-{platform}.zip");
        match self {
            UpdateSource::GitHub => {
                format!("{}{name}", github::download_base(&format!("v{version}")))
            }
            UpdateSource::Folder(p) | UpdateSource::FileUrl(p) => {
                p.join(name).display().to_string()
            }
            UpdateSource::Http(u) => format!("{u}/{name}"),
        }
    }
}

pub struct CheckRequest<'a> {
    pub source: &'a UpdateSource,
    pub channel: Channel,
    pub kind: Kind,
    /// Bootstrap platform name of the machine the package is for.
    pub platform: &'a str,
    /// `version::running()`.
    pub running: &'a str,
    /// Install ids the launcher rolled back from (desktop); empty for hosts.
    pub skip: &'a [String],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    UpToDate { latest: String },
    Skipped { version: String },
    Available(Box<Release>),
}

/// A verified, newer release with this machine's package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub manifest: Manifest,
    pub package: Package,
    /// Desktop: `app-<version>-<sha16>`; non-Windows host: the bootstrap's
    /// install id. `None` for Windows host packages, whose id hashes the
    /// bundle's bytes (spec 007) and is known after the download.
    pub id: Option<String>,
    /// The manifest's location; file URLs resolve against it.
    pub base: Location,
    /// Files are fetched over `https://` only (GitHub sources).
    pub https_only: bool,
}

impl Release {
    pub fn version(&self) -> &str {
        &self.manifest.version
    }
}

/// Why a release list or file was refused (feed.md "Verification").
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UntrustedReason {
    BadSignature,
    UnknownKey,
    CommentMismatch,
    WrongChannel { got: String, want: Channel },
    WrongProduct,
    UnknownFormat(u64),
    BadPath(String),
    TooLarge,
    BadManifest(String),
    Checksum { path: String },
    Size { path: String },
}

impl std::fmt::Display for UntrustedReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UntrustedReason::BadSignature => {
                f.write_str("the release list is not signed by Divider (bad signature)")
            }
            UntrustedReason::UnknownKey => {
                f.write_str("the release list is not signed by Divider (unknown key)")
            }
            UntrustedReason::CommentMismatch => {
                f.write_str("the signature belongs to another release list")
            }
            UntrustedReason::WrongChannel { got, want } => {
                write!(f, "the release list is for channel {got:?}, not {want}")
            }
            UntrustedReason::WrongProduct => f.write_str("the release list is not for Divider"),
            UntrustedReason::UnknownFormat(n) => write!(
                f,
                "this release needs a newer Divider (list format {n}); install it from the zip"
            ),
            UntrustedReason::BadPath(p) => write!(f, "the release list names an unsafe path {p:?}"),
            UntrustedReason::TooLarge => {
                f.write_str("the release list or its signature is too large")
            }
            UntrustedReason::BadManifest(m) => write!(f, "the release list is malformed: {m}"),
            UntrustedReason::Checksum { path } => {
                write!(f, "{path} does not match its fingerprint")
            }
            UntrustedReason::Size { path } => {
                write!(f, "{path} is larger than the release list says")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    BadSource(String),
    Unreachable(String),
    Untrusted(UntrustedReason),
    NoPackage {
        platform: String,
        version: String,
    },
    /// The disk filled up during the download.
    DiskFull {
        needs_mb: u64,
    },
    Io(String),
    /// GitHub has no release of this channel yet.
    NoRelease {
        channel: Channel,
    },
    /// GitHub's anonymous request limit; `reset_epoch` (Unix seconds) when known.
    RateLimited {
        reset_epoch: Option<u64>,
    },
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::BadSource(m) => f.write_str(m),
            UpdateError::Unreachable(m) => write!(f, "cannot read the update source: {m}"),
            UpdateError::Untrusted(r) => r.fmt(f),
            UpdateError::NoPackage { platform, version } => {
                write!(f, "Divider {version} has no package for {platform}")
            }
            UpdateError::DiskFull { needs_mb } => write!(
                f,
                "Not enough disk space for the update (needs {needs_mb} MB)"
            ),
            UpdateError::Io(m) => f.write_str(m),
            UpdateError::NoRelease {
                channel: Channel::Stable,
            } => f.write_str("No stable release on GitHub yet"),
            UpdateError::NoRelease {
                channel: Channel::Preview,
            } => f.write_str("No release on GitHub yet"),
            UpdateError::RateLimited { reset_epoch } => {
                f.write_str(
                    "GitHub's limit for anonymous update checks from this network is reached; try again ",
                )?;
                match reset_epoch {
                    Some(t) => write!(f, "after {}", local_clock(*t)),
                    None => f.write_str("later"),
                }
            }
        }
    }
}

/// `HH:MM` of Unix time `secs` in this machine's time zone.
fn local_clock(secs: u64) -> String {
    let offset = i64::from(crate::usage::usage_fmt::local_offset_minutes());
    let minutes = (secs / 60) as i64 + offset;
    let m = minutes.rem_euclid(24 * 60);
    format!("{:02}:{:02}", m / 60, m % 60)
}

impl std::error::Error for UpdateError {}

impl UpdateError {
    /// A verification failure (CLI exit 50).
    pub fn untrusted(&self) -> bool {
        matches!(self, UpdateError::Untrusted(_))
    }
}

/// feed.md "Verification" steps 1–7 with this build's keys.
pub fn check(req: &CheckRequest) -> Result<CheckOutcome, UpdateError> {
    check_with(req, &keys::trusted())
}

/// The public keys this build trusts (two built in; debug builds also
/// `DIVIDER_UPDATE_TEST_KEY`).
pub fn trusted_keys() -> Vec<String> {
    keys::trusted()
}

/// [`check`] with the given trusted keys (base64 minisign public keys).
pub fn check_with(req: &CheckRequest, keys: &[String]) -> Result<CheckOutcome, UpdateError> {
    let (location, tag) = req.source.locate(req.channel)?;
    let https_only = tag.is_some();
    let sig = fetch::small(
        &location.with_suffix(".minisig"),
        feed::MAX_SIGNATURE,
        https_only,
    )?;
    let bytes = fetch::small(&location, feed::MAX_MANIFEST, https_only)?;
    let comment = verify::signature(&sig, &bytes, keys).map_err(UpdateError::Untrusted)?;
    let manifest = feed::parse(&bytes, req.channel).map_err(UpdateError::Untrusted)?;
    if comment != verify::expected_comment(&manifest) {
        return Err(UpdateError::Untrusted(UntrustedReason::CommentMismatch));
    }
    if let Some(tag) = &tag {
        github_rules(&manifest, tag, &location)?;
    }
    if !divider_proto::version::newer(&manifest.version, req.running) {
        return Ok(CheckOutcome::UpToDate {
            latest: manifest.version,
        });
    }
    let Some(package) = manifest.package(req.kind, req.platform).cloned() else {
        return Err(UpdateError::NoPackage {
            platform: req.platform.to_owned(),
            version: manifest.version,
        });
    };
    let id = release_id(&manifest.version, &package);
    if id.as_ref().is_some_and(|id| req.skip.contains(id)) {
        return Ok(CheckOutcome::Skipped {
            version: manifest.version,
        });
    }
    Ok(CheckOutcome::Available(Box::new(Release {
        manifest,
        package,
        id,
        base: location,
        https_only,
    })))
}

/// A GitHub list names its own tag's version, and every file is `https://`
/// (spec 023 "Verification additions" 5b and URLs).
fn github_rules(manifest: &Manifest, tag: &str, base: &Location) -> Result<(), UpdateError> {
    let bad = |m: String| UpdateError::Untrusted(UntrustedReason::BadManifest(m));
    if tag.strip_prefix('v') != Some(manifest.version.as_str()) {
        return Err(bad(format!(
            "release {tag} carries the list of {}",
            manifest.version
        )));
    }
    for f in manifest.packages.iter().flat_map(|p| &p.files) {
        match feed::resolve(base, &f.url).map_err(UpdateError::Untrusted)? {
            Location::Http(u)
                if u.get(..8)
                    .is_some_and(|s| s.eq_ignore_ascii_case("https://")) => {}
            _ => return Err(bad(format!("url {:?} is not https", f.url))),
        }
    }
    Ok(())
}

fn release_id(version: &str, package: &Package) -> Option<String> {
    let main = package.main_file()?;
    match package.kind {
        Kind::Desktop => Some(format!(
            "app-{}",
            crate::bootstrap::install_id(version, &main.sha256)
        )),
        Kind::Host if package.platform.starts_with("windows-") => None,
        Kind::Host => Some(crate::bootstrap::install_id(version, &main.sha256)),
    }
}

/// The desktop install `exe` belongs to (data-model.md "Managed install
/// test"): `<root>/app-<id>/<exe>` with `<root>/current` and the launcher
/// `<root>/Divider[.exe]`. Returns `(root, running folder)`.
pub fn managed_root(exe: &Path) -> Option<(PathBuf, String)> {
    let dir = exe.parent()?;
    let folder = dir.file_name()?.to_str()?;
    let root = dir.parent()?;
    let launcher = if cfg!(windows) {
        "Divider.exe"
    } else {
        "Divider"
    };
    (folder.starts_with("app-") && root.join("current").is_file() && root.join(launcher).is_file())
        .then(|| (root.to_path_buf(), folder.to_owned()))
}

/// Joins an install path (`a/b/c`) under `dir`.
fn join_path(dir: &Path, path: &str) -> PathBuf {
    path.split('/').fold(dir.to_path_buf(), |p, c| p.join(c))
}

#[cfg(test)]
mod source_tests {
    use super::*;

    #[test]
    fn sources_parse() {
        let ok = |s: &str| s.parse::<UpdateSource>().unwrap();
        assert_eq!(ok("/srv/feed"), UpdateSource::Folder("/srv/feed".into()));
        assert_eq!(
            ok("C:\\divider\\feed"),
            UpdateSource::Folder("C:\\divider\\feed".into())
        );
        assert_eq!(ok("d:/feed"), UpdateSource::Folder("d:/feed".into()));
        assert_eq!(
            ok("\\\\nas\\share\\feed"),
            UpdateSource::Folder("\\\\nas\\share\\feed".into())
        );
        assert_eq!(
            ok("file:///C:/feed"),
            UpdateSource::FileUrl("C:/feed".into())
        );
        assert_eq!(
            ok("file:///srv/my%20feed"),
            UpdateSource::FileUrl("/srv/my feed".into())
        );
        assert_eq!(
            ok("https://u.example/divider/"),
            UpdateSource::Http("https://u.example/divider".into())
        );
        assert_eq!(
            ok("HTTP://10.0.0.1:8080"),
            UpdateSource::Http("HTTP://10.0.0.1:8080".into())
        );
        if let Some(h) = home() {
            assert_eq!(ok("~/feed"), UpdateSource::Folder(h.join("feed")));
        }
        for bad in [
            "",
            "feed",
            "./feed",
            "C:feed",
            "ftp://x/y",
            "https://user:pw@x/y",
            "https://",
            "https://x/a b",
            "file://",
        ] {
            let e = bad.parse::<UpdateSource>().unwrap_err();
            assert!(matches!(e, UpdateError::BadSource(_)), "{bad}");
            assert!(e.to_string().contains("file:///"), "{e}");
        }
        let long = format!("https://x/{}", "a".repeat(2048));
        assert!(long.parse::<UpdateSource>().is_err());
    }

    #[test]
    fn managed_install_test() {
        let root = super::testdata::temp("managed");
        let app = root.join("app-1.0.0-0123456789abcdef");
        std::fs::create_dir_all(&app).unwrap();
        let exe = app.join("divider");
        assert_eq!(managed_root(&exe), None);
        std::fs::write(root.join("current"), "app-1.0.0-0123456789abcdef\n").unwrap();
        assert_eq!(managed_root(&exe), None, "no launcher");
        let launcher = if cfg!(windows) {
            "Divider.exe"
        } else {
            "Divider"
        };
        std::fs::write(root.join(launcher), "").unwrap();
        assert_eq!(
            managed_root(&exe),
            Some((root.clone(), "app-1.0.0-0123456789abcdef".to_string()))
        );
        assert_eq!(managed_root(&root.join("bin").join("divider")), None);
    }

    #[test]
    fn manifest_locations() {
        let f = UpdateSource::Folder("/srv/feed".into());
        assert_eq!(
            f.locate(Channel::Preview).unwrap(),
            (
                Location::Path("/srv/feed/preview/manifest.json".into()),
                None
            )
        );
        let h = UpdateSource::Http("https://u.example/d".into());
        assert_eq!(
            h.locate(Channel::Stable).unwrap(),
            (
                Location::Http("https://u.example/d/stable/manifest.json".into()),
                None
            )
        );
        assert_eq!(
            h.zip("1.0.0", "windows-x86_64"),
            "https://u.example/d/Divider-1.0.0-windows-x86_64.zip"
        );
        assert_eq!(
            UpdateSource::GitHub.zip("0.0.1-preview.301", "windows-x86_64"),
            "https://github.com/OpenWave-AppWave/Divider/releases/download/v0.0.1-preview.301/Divider-0.0.1-preview.301-windows-x86_64.zip"
        );
    }

    #[test]
    fn github_sources_parse() {
        for s in ["github", " GitHub ", "GITHUB"] {
            assert_eq!(s.parse::<UpdateSource>().unwrap(), UpdateSource::GitHub);
        }
        assert_eq!(source_or_github(None).unwrap(), UpdateSource::GitHub);
        assert_eq!(source_or_github(Some(" ")).unwrap(), UpdateSource::GitHub);
        assert_eq!(
            source_or_github(Some("/srv/feed")).unwrap(),
            UpdateSource::Folder("/srv/feed".into())
        );
        assert!(source_or_github(Some("feed")).is_err());
        assert_eq!(
            UpdateSource::GitHub.to_string(),
            "github.com/OpenWave-AppWave/Divider"
        );
    }

    #[test]
    fn github_error_texts() {
        assert_eq!(
            UpdateError::NoRelease {
                channel: Channel::Stable
            }
            .to_string(),
            "No stable release on GitHub yet"
        );
        assert_eq!(
            UpdateError::NoRelease {
                channel: Channel::Preview
            }
            .to_string(),
            "No release on GitHub yet"
        );
        let later = UpdateError::RateLimited { reset_epoch: None };
        assert!(later.to_string().ends_with("; try again later"), "{later}");
        assert!(!later.untrusted());
        let at = UpdateError::RateLimited {
            reset_epoch: Some(1_800_000_000),
        }
        .to_string();
        assert!(
            at.starts_with(
                "GitHub's limit for anonymous update checks from this network is reached; try again after "
            ),
            "{at}"
        );
        assert_eq!(at.rsplit(' ').next().unwrap(), local_clock(1_800_000_000));
    }
}
