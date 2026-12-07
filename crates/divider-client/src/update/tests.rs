//! Check, download and install over fixture feeds: outcomes, the tamper
//! matrix (SC-002), key rotation, resume, host installs.

use std::path::{Path, PathBuf};

use sha2::Digest;

use super::testdata::{self, copy_dir, feed_copy, files_in, key, temp};
use super::*;

fn primary() -> Vec<String> {
    vec![key("test-primary")]
}

fn check_at(
    source: &UpdateSource,
    channel: Channel,
    kind: Kind,
    platform: &str,
    running: &str,
    skip: &[String],
    keys: &[String],
) -> Result<CheckOutcome, UpdateError> {
    check_with(
        &CheckRequest {
            source,
            channel,
            kind,
            platform,
            running,
            skip,
        },
        keys,
    )
}

fn folder(p: &Path) -> UpdateSource {
    UpdateSource::Folder(p.to_path_buf())
}

fn available(r: Result<CheckOutcome, UpdateError>) -> Release {
    match r {
        Ok(CheckOutcome::Available(r)) => *r,
        other => panic!("not available: {other:?}"),
    }
}

#[test]
fn check_outcomes() {
    let src = folder(&testdata::feed());
    let host = |running: &str, skip: &[String]| {
        check_at(
            &src,
            Channel::Stable,
            Kind::Host,
            "linux-x86_64",
            running,
            skip,
            &primary(),
        )
    };
    assert_eq!(
        host("9.0.0", &[]),
        Ok(CheckOutcome::UpToDate {
            latest: "9.0.0".into()
        })
    );
    let r = available(host("1.0.0", &[]));
    assert_eq!(r.version(), "9.0.0");
    let sha = &r.package.main_file().unwrap().sha256;
    assert_eq!(
        r.id.as_deref(),
        Some(format!("9.0.0-{}", &sha[..16]).as_str())
    );
    // Desktop ids name the folder; a rolled-back one is skipped.
    let d = available(check_at(
        &src,
        Channel::Stable,
        Kind::Desktop,
        "windows-x86_64",
        "1.0.0",
        &[],
        &primary(),
    ));
    let id = d.id.clone().unwrap();
    assert!(id.starts_with("app-9.0.0-"), "{id}");
    assert_eq!(
        check_at(
            &src,
            Channel::Stable,
            Kind::Desktop,
            "windows-x86_64",
            "1.0.0",
            &[id],
            &primary()
        ),
        Ok(CheckOutcome::Skipped {
            version: "9.0.0".into()
        })
    );
    // Windows host ids hash the bundle: known after the download.
    let w = available(check_at(
        &src,
        Channel::Stable,
        Kind::Host,
        "windows-x86_64",
        "1.0.0",
        &[],
        &primary(),
    ));
    assert_eq!(w.id, None);
    assert_eq!(
        check_at(
            &src,
            Channel::Stable,
            Kind::Host,
            "macos-aarch64",
            "1.0.0",
            &[],
            &primary()
        ),
        Err(UpdateError::NoPackage {
            platform: "macos-aarch64".into(),
            version: "9.0.0".into()
        })
    );
    let preview = available(check_at(
        &src,
        Channel::Preview,
        Kind::Host,
        "linux-x86_64",
        "9.0.0",
        &[],
        &primary(),
    ));
    assert_eq!(preview.version(), "9.1.0-preview.3");
    let gone = folder(&temp("gone").join("nothing"));
    assert!(matches!(
        check_at(
            &gone,
            Channel::Stable,
            Kind::Host,
            "linux-x86_64",
            "1.0.0",
            &[],
            &primary()
        ),
        Err(UpdateError::Unreachable(_))
    ));
}

/// What a tampered feed must produce.
enum Expect {
    Untrusted(fn(&UntrustedReason) -> bool),
    Unreachable,
    UpToDate,
}

#[test]
fn tamper_matrix_rejects_everything_and_keeps_nothing() {
    type Change = Box<dyn Fn(&Path)>;
    let file = |feed: &Path| feed.join("files/9.0.0/host-linux-x86_64/divider");
    let variant = |name: &str| testdata::dir().join("variants").join(name);
    let mut cases: Vec<(&str, Option<PathBuf>, Change, &str, Expect)> = vec![
        (
            "manifest byte",
            None,
            Box::new(|f: &Path| {
                let p = f.join("stable/manifest.json");
                let mut b = std::fs::read(&p).unwrap();
                let i = b.iter().position(|&c| c == b'9').unwrap();
                b[i] = b'8';
                std::fs::write(p, b).unwrap();
            }),
            "1.0.0",
            Expect::Untrusted(|r| *r == UntrustedReason::BadSignature),
        ),
        (
            "foreign key",
            None,
            Box::new(|f: &Path| {
                std::fs::copy(
                    f.join("stable/manifest.json.minisig.test-foreign"),
                    f.join("stable/manifest.json.minisig"),
                )
                .unwrap();
            }),
            "1.0.0",
            Expect::Untrusted(|r| *r == UntrustedReason::UnknownKey),
        ),
        (
            "signature missing",
            None,
            Box::new(|f: &Path| {
                std::fs::remove_file(f.join("stable/manifest.json.minisig")).unwrap();
            }),
            "1.0.0",
            Expect::Unreachable,
        ),
        (
            "signature > 4 KiB",
            None,
            Box::new(|f: &Path| {
                let p = f.join("stable/manifest.json.minisig");
                let mut b = std::fs::read(&p).unwrap();
                b.resize(4097, b'\n');
                std::fs::write(p, b).unwrap();
            }),
            "1.0.0",
            Expect::Untrusted(|r| *r == UntrustedReason::TooLarge),
        ),
        (
            "manifest > 1 MiB",
            None,
            Box::new(|f: &Path| {
                let p = f.join("stable/manifest.json");
                let mut b = std::fs::read(&p).unwrap();
                b.resize(1024 * 1024 + 1, b' ');
                std::fs::write(p, b).unwrap();
            }),
            "1.0.0",
            Expect::Untrusted(|r| *r == UntrustedReason::TooLarge),
        ),
        (
            "file byte",
            None,
            Box::new(move |f: &Path| {
                let p = file(f);
                let mut b = std::fs::read(&p).unwrap();
                b[0] ^= 0x20;
                std::fs::write(p, b).unwrap();
            }),
            "1.0.0",
            Expect::Untrusted(
                |r| matches!(r, UntrustedReason::Checksum { path } if path == "divider"),
            ),
        ),
        (
            "file size",
            None,
            Box::new(move |f: &Path| {
                let p = file(f);
                let mut b = std::fs::read(&p).unwrap();
                b.extend_from_slice(b"more");
                std::fs::write(p, b).unwrap();
            }),
            "1.0.0",
            Expect::Untrusted(|r| matches!(r, UntrustedReason::Size { path } if path == "divider")),
        ),
        (
            "preview as stable",
            None,
            Box::new(|f: &Path| {
                std::fs::copy(
                    f.join("preview/manifest.json"),
                    f.join("stable/manifest.json"),
                )
                .unwrap();
                std::fs::copy(
                    f.join("preview/manifest.json.minisig"),
                    f.join("stable/manifest.json.minisig"),
                )
                .unwrap();
            }),
            "1.0.0",
            Expect::Untrusted(|r| matches!(r, UntrustedReason::WrongChannel { .. })),
        ),
        (
            "older version",
            None,
            Box::new(|_: &Path| {}),
            "10.0.0",
            Expect::UpToDate,
        ),
        (
            "format 2",
            Some(variant("format2")),
            Box::new(|_: &Path| {}),
            "1.0.0",
            Expect::Untrusted(|r| *r == UntrustedReason::UnknownFormat(2)),
        ),
        (
            "product",
            Some(variant("product")),
            Box::new(|_: &Path| {}),
            "1.0.0",
            Expect::Untrusted(|r| *r == UntrustedReason::WrongProduct),
        ),
        (
            "path ../x",
            Some(variant("dotdot")),
            Box::new(|_: &Path| {}),
            "1.0.0",
            Expect::Untrusted(|r| matches!(r, UntrustedReason::BadPath(_))),
        ),
        (
            "path with \\",
            Some(variant("backslash")),
            Box::new(|_: &Path| {}),
            "1.0.0",
            Expect::Untrusted(|r| matches!(r, UntrustedReason::BadPath(_))),
        ),
        (
            "comment of another version",
            Some(variant("comment")),
            Box::new(|_: &Path| {}),
            "1.0.0",
            Expect::Untrusted(|r| *r == UntrustedReason::CommentMismatch),
        ),
    ];
    assert!(cases.len() >= 10);
    for (i, (name, fixed, change, running, expect)) in cases.drain(..).enumerate() {
        let root = temp(&format!("tamper-{i}"));
        let feed = match fixed {
            Some(f) => f,
            None => {
                let f = root.join("feed");
                copy_dir(&testdata::feed(), &f);
                change(&f);
                f
            }
        };
        let staging = root.join("staging");
        let result = check_at(
            &folder(&feed),
            Channel::Stable,
            Kind::Host,
            "linux-x86_64",
            running,
            &[],
            &primary(),
        )
        .and_then(|o| match o {
            CheckOutcome::Available(r) => {
                download(&r, &staging, &mut |_, _| {}).map(|()| CheckOutcome::Available(r))
            }
            other => Ok(other),
        });
        match (&expect, &result) {
            (Expect::Untrusted(ok), Err(UpdateError::Untrusted(r))) => {
                assert!(ok(r), "{name}: {r:?}")
            }
            (Expect::Unreachable, Err(UpdateError::Unreachable(_))) => {}
            (Expect::UpToDate, Ok(CheckOutcome::UpToDate { .. })) => {}
            _ => panic!("{name}: {result:?}"),
        }
        assert_eq!(
            files_in(&staging),
            Vec::<PathBuf>::new(),
            "{name}: staging keeps files"
        );
    }
    // The untouched feed installs.
    let root = temp("tamper-good");
    let r = available(check_at(
        &folder(&testdata::feed()),
        Channel::Stable,
        Kind::Host,
        "linux-x86_64",
        "1.0.0",
        &[],
        &primary(),
    ));
    download(&r, &root.join("staging"), &mut |_, _| {}).unwrap();
    assert!(root.join("staging/divider").is_file());
    assert!(root.join("staging/.complete").is_file());
}

#[test]
fn key_rotation() {
    let feed = feed_copy("rotation");
    let src = folder(&feed);
    let stable = |keys: &[String]| {
        check_at(
            &src,
            Channel::Stable,
            Kind::Host,
            "linux-x86_64",
            "1.0.0",
            &[],
            keys,
        )
    };
    let sig = feed.join("stable/manifest.json.minisig");
    // A build trusting [primary, backup] installs a release signed by the backup.
    std::fs::copy(feed.join("stable/manifest.json.minisig.test-backup"), &sig).unwrap();
    available(stable(&[key("test-primary"), key("test-backup")]));
    // The rotation release trusts [backup, new]: the new key verifies, the old primary no longer.
    let rotated = [key("test-backup"), key("test-foreign")];
    std::fs::copy(feed.join("stable/manifest.json.minisig.test-foreign"), &sig).unwrap();
    available(stable(&rotated));
    std::fs::copy(testdata::feed().join("stable/manifest.json.minisig"), &sig).unwrap();
    assert_eq!(
        stable(&rotated),
        Err(UpdateError::Untrusted(UntrustedReason::UnknownKey))
    );
}

#[test]
fn desktop_download_dedupes_and_reuses_complete_files() {
    let staging = temp("desktop-dl").join("staging");
    let r = available(check_at(
        &folder(&testdata::feed()),
        Channel::Stable,
        Kind::Desktop,
        "windows-x86_64",
        "1.0.0",
        &[],
        &primary(),
    ));
    let mut calls = Vec::new();
    download(&r, &staging, &mut |d, t| calls.push((d, t))).unwrap();
    let total = r.package.size();
    assert_eq!(calls.last(), Some(&(total, total)));
    for f in &r.package.files {
        let p = join_path(&staging, &f.path);
        assert_eq!(std::fs::metadata(&p).unwrap().len(), f.size, "{}", f.path);
    }
    assert!(staging.join("divider-hosts/linux-x86_64/divider").is_file());
    // A second run finds every file complete and fetches nothing.
    let feed = feed_copy("desktop-dl-gone");
    let mut moved = r.clone();
    moved.base = Location::Path(feed.join("stable/manifest.json"));
    std::fs::remove_dir_all(feed.join("files")).unwrap();
    download(&moved, &staging, &mut |_, _| {}).unwrap();
}

#[test]
fn interrupted_folder_download_resumes_next_time() {
    let feed = feed_copy("resume-folder");
    let src = folder(&feed);
    let r = available(check_at(
        &src,
        Channel::Stable,
        Kind::Host,
        "linux-x86_64",
        "1.0.0",
        &[],
        &primary(),
    ));
    let file = feed.join("files/9.0.0/host-linux-x86_64/divider");
    let full = std::fs::read(&file).unwrap();
    std::fs::write(&file, &full[..5]).unwrap();
    let staging = feed.parent().unwrap().join("staging");
    assert!(matches!(
        download(&r, &staging, &mut |_, _| {}),
        Err(UpdateError::Unreachable(_))
    ));
    assert!(!staging.join(".complete").exists());
    std::fs::write(&file, &full).unwrap();
    download(&r, &staging, &mut |_, _| {}).unwrap();
    assert_eq!(std::fs::read(staging.join("divider")).unwrap(), full);
}

#[test]
fn host_install_uses_the_bootstrap_id_and_accepts_a_concurrent_winner() {
    let root = temp("install").join(".divider");
    let src = folder(&testdata::feed());
    let r = available(check_at(
        &src,
        Channel::Stable,
        Kind::Host,
        "linux-x86_64",
        "1.0.0",
        &[],
        &primary(),
    ));
    let bytes =
        std::fs::read(testdata::feed().join("files/9.0.0/host-linux-x86_64/divider")).unwrap();
    let sha = super::fetch::hex(&sha2::Sha256::digest(&bytes));
    let want = root
        .join("bin")
        .join(crate::bootstrap::install_id("9.0.0", &sha));
    let paths: Vec<_> = std::thread::scope(|s| {
        let a = s.spawn(|| install_host(&r, &root));
        let b = s.spawn(|| install_host(&r, &root));
        vec![a.join().unwrap(), b.join().unwrap()]
    });
    for p in paths {
        assert_eq!(p.unwrap(), want);
    }
    assert_eq!(std::fs::read(want.join("divider")).unwrap(), bytes);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(want.join("divider"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
    }
    let left: Vec<_> = std::fs::read_dir(root.join("bin"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(left.len(), 1, "{left:?}");
    // Again: the existing folder is kept.
    assert_eq!(install_host(&r, &root).unwrap(), want);
}

#[test]
fn windows_host_install_holds_the_bundle_under_its_bundle_id() {
    let root = temp("install-win").join(".divider");
    let r = available(check_at(
        &folder(&testdata::feed()),
        Channel::Stable,
        Kind::Host,
        "windows-x86_64",
        "1.0.0",
        &[],
        &primary(),
    ));
    let dir = install_host(&r, &root).unwrap();
    let mut bundle = Vec::new();
    for name in crate::bootstrap::WINDOWS_BUNDLE {
        bundle.extend(std::fs::read(dir.join(name)).unwrap());
    }
    let sha = super::fetch::hex(&sha2::Sha256::digest(&bundle));
    assert_eq!(
        dir.file_name().unwrap().to_str().unwrap(),
        crate::bootstrap::install_id("9.0.0", &sha)
    );
    assert!(!dir.join(".complete").exists());
}

#[test]
fn curl_arguments_follow_the_contract() {
    let out = Path::new("/s/x.part");
    let small: Vec<String> =
        super::fetch::curl_args("https://u/m", out, 4096, Some(60), false, false)
            .into_iter()
            .map(|a| a.into_string().unwrap())
            .collect();
    assert_eq!(
        small.join(" "),
        "--fail --silent --show-error --location --proto =http,https --proto-redir =http,https \
         --connect-timeout 15 --max-time 60 --max-filesize 4096 --output /s/x.part -- https://u/m"
    );
}

/// Over HTTP through a stub `curl` serving fixture files: resume with
/// `-C -`, size caps, failures.
#[cfg(unix)]
#[test]
fn http_through_stub_curl() {
    let root = temp("stub-curl");
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = root.join("argv.log");
    let feed = feed_copy("stub-curl-feed");
    let stub = format!(
        r#"#!/bin/sh
echo "$*" >> '{log}'
out=""; url=""; max=""; resume=0
while [ $# -gt 0 ]; do
  case "$1" in
    --output) out="$2"; shift ;;
    --max-filesize) max="$2"; shift ;;
    -C) resume=1; shift ;;
    --) url="$2"; shift ;;
  esac
  shift
done
rel="${{url#http://feed.test/}}"
src='{feed}'/"$rel"
[ -f "$src" ] || {{ echo "curl: (22) The requested URL returned error: 404" >&2; exit 22; }}
size=$(wc -c < "$src")
[ "$size" -gt "$max" ] && {{ echo "curl: (63) Maximum file size exceeded" >&2; exit 63; }}
if [ "$resume" = 1 ] && [ -f "$out" ]; then
  have=$(wc -c < "$out"); tail -c +$((have + 1)) "$src" >> "$out"; exit 0
fi
if [ -f '{root}/cut' ]; then rm '{root}/cut'; head -c 4 "$src" > "$out"; echo "curl: (18) partial" >&2; exit 18; fi
cat "$src" > "$out"
"#,
        log = log.display(),
        feed = feed.display(),
        root = root.display()
    );
    crate::write_script(&bin.join("curl"), &stub);
    super::fetch::TEST_CURL.with(|c| *c.borrow_mut() = Some(bin.join("curl")));

    let src = UpdateSource::Http("http://feed.test".into());
    let r = available(check_at(
        &src,
        Channel::Stable,
        Kind::Host,
        "linux-x86_64",
        "1.0.0",
        &[],
        &primary(),
    ));
    let staging = root.join("staging");
    // First attempt cut short: the part stays; the next run resumes it.
    std::fs::write(root.join("cut"), "").unwrap();
    assert!(matches!(
        download(&r, &staging, &mut |_, _| {}),
        Err(UpdateError::Unreachable(_))
    ));
    assert_eq!(
        std::fs::metadata(staging.join("divider.part"))
            .unwrap()
            .len(),
        4
    );
    download(&r, &staging, &mut |_, _| {}).unwrap();
    let want = std::fs::read(feed.join("files/9.0.0/host-linux-x86_64/divider")).unwrap();
    assert_eq!(std::fs::read(staging.join("divider")).unwrap(), want);
    let argv = std::fs::read_to_string(&log).unwrap();
    assert!(
        argv.lines()
            .any(|l| l.contains("-C -") && l.contains("--speed-limit 1024 --speed-time 60")),
        "{argv}"
    );
    assert!(
        argv.lines()
            .any(|l| l.contains("--max-time 60 --max-filesize 4096")),
        "{argv}"
    );
    // A file larger than listed stops at the cap and is deleted.
    let file = feed.join("files/9.0.0/host-linux-x86_64/divider");
    std::fs::write(&file, [want.as_slice(), b"extra"].concat()).unwrap();
    let staging2 = root.join("staging2");
    assert!(matches!(
        download(&r, &staging2, &mut |_, _| {}),
        Err(UpdateError::Untrusted(UntrustedReason::Size { .. }))
    ));
    assert_eq!(files_in(&staging2), Vec::<PathBuf>::new());
    // Same size, other bytes: checksum failure, file deleted.
    let mut other = want.clone();
    other[0] ^= 1;
    std::fs::write(&file, &other).unwrap();
    assert!(matches!(
        download(&r, &staging2, &mut |_, _| {}),
        Err(UpdateError::Untrusted(UntrustedReason::Checksum { .. }))
    ));
    assert_eq!(files_in(&staging2), Vec::<PathBuf>::new());
    // A missing manifest is unreachable (HTTP 404).
    let none = UpdateSource::Http("http://feed.test/none".into());
    assert!(matches!(
        check_at(&none, Channel::Stable, Kind::Host, "linux-x86_64", "1.0.0", &[], &primary()),
        Err(UpdateError::Unreachable(m)) if m.contains("404")
    ));
}

/// The feed `scripts/release-test.sh --fixtures` wrote with `release.sh
/// publish` verifies and downloads (contracts/release.md "Tests").
#[test]
fn release_script_feed_verifies() {
    let dir = testdata::dir().join("release-feed");
    let keys = vec![testdata::key_file(&dir.join("key.pub"))];
    let src = folder(&dir.join("feed"));
    for channel in [Channel::Stable, Channel::Preview] {
        let r = available(check_at(
            &src,
            channel,
            Kind::Desktop,
            "windows-x86_64",
            "0.0.0",
            &[],
            &keys,
        ));
        assert!(r.package.file("Divider.exe").is_some());
        assert!(
            r.package
                .file("divider-hosts/linux-aarch64/divider")
                .is_some()
        );
        let staging = temp(&format!("release-feed-{channel}"));
        download(&r, &staging, &mut |_, _| {}).unwrap();
        let h = available(check_at(
            &src,
            channel,
            Kind::Host,
            "linux-x86_64",
            "0.0.0",
            &[],
            &keys,
        ));
        assert!(h.id.is_some());
    }
}

// ----- GitHub (spec 023 contracts/client-github.md "Tests") --------------------------------------

#[cfg(unix)]
const RELEASES: &str = "https://github.com/OpenWave-AppWave/Divider/releases";

/// A stub `curl` playing github.com and api.github.com: `latest` holds the
/// `releases/latest` write-out, `api.{code,headers,body}` the release list,
/// `download/<tag>/<asset>` the release files.
#[cfg(unix)]
struct GitHubStub {
    root: PathBuf,
}

#[cfg(unix)]
impl GitHubStub {
    fn new(name: &str) -> GitHubStub {
        let root = temp(name);
        std::fs::create_dir_all(root.join("download")).unwrap();
        let stub = format!(
            r#"#!/bin/sh
echo "$*" >> '{root}/argv.log'
out=""; url=""; max=""; headers=""
while [ $# -gt 0 ]; do
  case "$1" in
    --output) out="$2"; shift ;;
    --max-filesize) max="$2"; shift ;;
    --dump-header) headers="$2"; shift ;;
    --) url="$2"; shift ;;
  esac
  shift
done
too_big() {{ [ "$(wc -c < "$1")" -gt "$max" ] && {{ echo "curl: (63) Maximum file size exceeded" >&2; exit 63; }}; return 0; }}
case "$url" in
  {releases}/latest) cat '{root}/latest'; exit 0 ;;
  https://api.github.com/*)
    cat '{root}/api.headers' > "$headers" 2>/dev/null || : > "$headers"
    too_big '{root}/api.body'
    cat '{root}/api.body' > "$out"; cat '{root}/api.code'; exit 0 ;;
  {releases}/download/*)
    src='{root}/download/'"${{url#{releases}/download/}}"
    [ -f "$src" ] || {{ echo "curl: (22) The requested URL returned error: 404" >&2; exit 22; }}
    too_big "$src"
    cat "$src" > "$out"; exit 0 ;;
esac
echo "curl: (6) Could not resolve host" >&2; exit 6
"#,
            root = root.display(),
            releases = RELEASES,
        );
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        crate::write_script(&bin.join("curl"), &stub);
        super::fetch::TEST_CURL.with(|c| *c.borrow_mut() = Some(bin.join("curl")));
        GitHubStub { root }
    }

    fn latest(&self, write_out: &str) {
        std::fs::write(self.root.join("latest"), write_out).unwrap();
    }

    fn api(&self, code: u16, headers: &str, body: &[u8]) {
        std::fs::write(self.root.join("api.code"), code.to_string()).unwrap();
        std::fs::write(self.root.join("api.headers"), headers).unwrap();
        std::fs::write(self.root.join("api.body"), body).unwrap();
    }

    /// Serves the fixture release `dir` (testdata/github/<dir>) as `tag`.
    fn release(&self, tag: &str, dir: &str) {
        copy_dir(
            &testdata::dir().join("github").join(dir),
            &self.root.join("download").join(tag),
        );
    }

    fn argv(&self) -> String {
        std::fs::read_to_string(self.root.join("argv.log")).unwrap_or_default()
    }
}

#[cfg(unix)]
fn github_key() -> Vec<String> {
    vec![testdata::key_file(
        &testdata::dir().join("github").join("key.pub"),
    )]
}

#[cfg(unix)]
fn listed(tag: &str, draft: bool, assets: &[&str]) -> serde_json::Value {
    let assets: Vec<_> = assets
        .iter()
        .map(|n| serde_json::json!({"name": n, "browser_download_url": "x"}))
        .collect();
    serde_json::json!({"tag_name": tag, "draft": draft, "prerelease": tag.contains('-'),
                       "assets": assets, "body": "ignored"})
}

#[cfg(unix)]
const SIGNED: &[&str] = &["manifest.json", "manifest.json.minisig"];

#[cfg(unix)]
#[test]
fn github_stable_tag_from_the_latest_redirect() {
    let gh = GitHubStub::new("gh-stable");
    gh.latest(&format!("302 {RELEASES}/tag/v1.2.3"));
    assert_eq!(super::github::locate(Channel::Stable).unwrap(), "v1.2.3");
    gh.latest(&format!("302 {RELEASES}/tag/v1.2.3%2Bbuild"));
    assert_eq!(
        super::github::locate(Channel::Stable).unwrap(),
        "v1.2.3+build"
    );
    gh.latest(&format!("302 {RELEASES}"));
    assert_eq!(
        super::github::locate(Channel::Stable),
        Err(UpdateError::NoRelease {
            channel: Channel::Stable
        })
    );
    gh.latest("302 https://evil.example/OpenWave-AppWave/Divider/releases/tag/v1.2.3");
    assert!(matches!(
        super::github::locate(Channel::Stable),
        Err(UpdateError::Unreachable(_))
    ));
    gh.latest(&format!("302 {RELEASES}/tag/latest-build"));
    assert!(matches!(
        super::github::locate(Channel::Stable),
        Err(UpdateError::Untrusted(UntrustedReason::BadManifest(m))) if m.contains("latest-build")
    ));
    gh.latest("429 ");
    assert_eq!(
        super::github::locate(Channel::Stable),
        Err(UpdateError::RateLimited { reset_epoch: None })
    );
    gh.latest("200 ");
    assert!(matches!(
        super::github::locate(Channel::Stable),
        Err(UpdateError::Unreachable(m)) if m.contains("200")
    ));
    let argv = gh.argv();
    let probe = argv.lines().next().unwrap();
    assert!(
        probe.contains("--proto =https")
            && probe.contains("--write-out %{http_code} %{redirect_url}")
            && !probe.contains("--location")
            && !probe.contains("--fail"),
        "{probe}"
    );
}

#[cfg(unix)]
#[test]
fn github_preview_takes_the_highest_signed_release() {
    let gh = GitHubStub::new("gh-preview");
    let list = serde_json::json!([
        listed("v9.0.0", true, SIGNED),
        listed("v1.5.0-preview.1", false, &["manifest.json"]),
        listed("nightly", false, SIGNED),
        listed("v1.3.0", false, SIGNED),
        listed("v1.3.0-preview.9", false, SIGNED),
        listed("v1.4.0-preview.2", false, SIGNED),
    ]);
    gh.api(200, "", list.to_string().as_bytes());
    assert_eq!(
        super::github::locate(Channel::Preview).unwrap(),
        "v1.4.0-preview.2"
    );
    let list = serde_json::json!([
        listed("v1.3.0-preview.9", false, SIGNED),
        listed("v1.3.0", false, SIGNED)
    ]);
    gh.api(200, "", list.to_string().as_bytes());
    assert_eq!(super::github::locate(Channel::Preview).unwrap(), "v1.3.0");
    gh.api(200, "", b"[]");
    assert_eq!(
        super::github::locate(Channel::Preview),
        Err(UpdateError::NoRelease {
            channel: Channel::Preview
        })
    );
    gh.api(
        403,
        "HTTP/2 403\r\nX-RateLimit-Remaining: 0\r\nx-ratelimit-reset: 1800000000\r\n\r\n",
        b"{}",
    );
    assert_eq!(
        super::github::locate(Channel::Preview),
        Err(UpdateError::RateLimited {
            reset_epoch: Some(1_800_000_000)
        })
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    gh.api(429, "HTTP/2 429\r\nretry-after: 30\r\n\r\n", b"{}");
    match super::github::locate(Channel::Preview) {
        Err(UpdateError::RateLimited {
            reset_epoch: Some(t),
        }) => {
            assert!((now + 30..now + 40).contains(&t), "{t} vs {now}")
        }
        other => panic!("{other:?}"),
    }
    gh.api(403, "HTTP/2 403\r\n\r\n", b"{}");
    assert_eq!(
        super::github::locate(Channel::Preview),
        Err(UpdateError::RateLimited { reset_epoch: None })
    );
    gh.api(200, "", &vec![b' '; 4 * 1024 * 1024 + 1]);
    assert_eq!(
        super::github::locate(Channel::Preview),
        Err(UpdateError::Untrusted(UntrustedReason::TooLarge))
    );
    gh.api(200, "", b"<html>busy</html>");
    assert!(matches!(
        super::github::locate(Channel::Preview),
        Err(UpdateError::Unreachable(m)) if m.contains("unexpected release list")
    ));
    gh.api(200, "", b"{\"message\": \"not a list\"}");
    assert!(matches!(
        super::github::locate(Channel::Preview),
        Err(UpdateError::Unreachable(_))
    ));
    gh.api(500, "", b"{}");
    assert!(matches!(
        super::github::locate(Channel::Preview),
        Err(UpdateError::Unreachable(m)) if m.contains("500")
    ));
    let argv = gh.argv();
    let api = argv.lines().next().unwrap();
    for part in [
        "--proto =https --proto-redir =https --location",
        "--max-filesize 4194304 --dump-header",
        "--write-out %{http_code}",
        "Accept: application/vnd.github+json",
        "X-GitHub-Api-Version: 2022-11-28",
        "releases?per_page=10",
    ] {
        assert!(api.contains(part), "{part}: {api}");
    }
    assert!(!api.contains("--fail"), "{api}");
}

#[cfg(unix)]
#[test]
fn github_checks_verify_the_list_of_the_tag() {
    let gh = GitHubStub::new("gh-check");
    gh.release("v0.0.1", "v0.0.1");
    gh.release("v0.0.1-preview.7", "v0.0.1-preview.7");
    let list = serde_json::json!([
        listed("v0.0.1-preview.7", false, SIGNED),
        listed("v0.0.1", false, SIGNED)
    ]);
    gh.api(200, "", list.to_string().as_bytes());
    let check = |channel, kind, platform: &str| {
        check_at(
            &UpdateSource::GitHub,
            channel,
            kind,
            platform,
            "0.0.0",
            &[],
            &github_key(),
        )
    };
    // Preview reads the newer stable release's list (comment `divider stable …`).
    let r = available(check(Channel::Preview, Kind::Host, "linux-x86_64"));
    assert_eq!(r.version(), "0.0.1");
    assert_eq!(r.manifest.channel, Channel::Stable);
    assert!(r.https_only);
    let staging = gh.root.join("staging");
    download(&r, &staging, &mut |_, _| {}).unwrap();
    assert_eq!(
        std::fs::read(staging.join("divider")).unwrap(),
        std::fs::read(testdata::dir().join("github/v0.0.1/host-linux-x86_64-divider")).unwrap()
    );
    let d = available(check(Channel::Preview, Kind::Desktop, "windows-x86_64"));
    assert!(
        d.package
            .file("divider-hosts/windows-aarch64/divider.exe")
            .is_some()
    );
    for line in gh
        .argv()
        .lines()
        .filter(|l| l.contains("/releases/download/"))
    {
        assert!(
            line.contains("--proto =https --proto-redir =https"),
            "{line}"
        );
    }
    // Stable never takes a preview list.
    gh.latest(&format!("302 {RELEASES}/tag/v0.0.1-preview.7"));
    assert!(matches!(
        check(Channel::Stable, Kind::Host, "linux-x86_64"),
        Err(UpdateError::Untrusted(UntrustedReason::WrongChannel { .. }))
    ));
    gh.latest(&format!("302 {RELEASES}/tag/v0.0.1"));
    assert_eq!(
        available(check(Channel::Stable, Kind::Host, "linux-x86_64")).version(),
        "0.0.1"
    );
    // A release whose signed list names another version.
    gh.release("v9.9.9", "v0.0.1");
    gh.latest(&format!("302 {RELEASES}/tag/v9.9.9"));
    assert!(matches!(
        check(Channel::Stable, Kind::Host, "linux-x86_64"),
        Err(UpdateError::Untrusted(UntrustedReason::BadManifest(m)))
            if m == "release v9.9.9 carries the list of 0.0.1"
    ));
    // An http:// file URL in a GitHub list.
    let http = GitHubStub::new("gh-http");
    http.release("v0.0.1", "http");
    http.latest(&format!("302 {RELEASES}/tag/v0.0.1"));
    assert!(matches!(
        check(Channel::Stable, Kind::Host, "linux-x86_64"),
        Err(UpdateError::Untrusted(UntrustedReason::BadManifest(m))) if m.contains("is not https")
    ));
}

#[test]
fn github_curl_arguments_are_https_only() {
    let args = |v: Vec<std::ffi::OsString>| {
        v.into_iter()
            .map(|a| a.into_string().unwrap())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let file = args(super::fetch::curl_args(
        "https://github.com/x",
        Path::new("/s/x.part"),
        10,
        None,
        true,
        true,
    ));
    assert!(
        file.contains("--proto =https --proto-redir =https"),
        "{file}"
    );
}
