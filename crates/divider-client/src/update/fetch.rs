//! Reading the feed: `std::fs` for folders and `file://`, the system `curl`
//! for `http(s)://` (contracts/feed.md "Fetch and download", research R4).

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use super::feed::Location;
use super::{UntrustedReason, UpdateError};

const CURL_MISSING: &str = "curl not found; use a folder source or install curl";
/// curl's exit code for `--max-filesize` exceeded.
const CURL_TOO_LARGE: i32 = 63;
const POLL: Duration = Duration::from_millis(250);

/// Reads a small feed file (manifest, signature) of at most `limit` bytes;
/// `https_only` for GitHub sources (no `http://`, also after redirects).
pub fn small(loc: &Location, limit: u64, https_only: bool) -> Result<Vec<u8>, UpdateError> {
    match loc {
        Location::Path(p) => {
            let unreachable =
                |e: io::Error| UpdateError::Unreachable(format!("{}: {e}", p.display()));
            let file = std::fs::File::open(p).map_err(unreachable)?;
            let len = file.metadata().map_err(unreachable)?.len();
            if len > limit {
                return Err(UpdateError::Untrusted(UntrustedReason::TooLarge));
            }
            let mut bytes = Vec::with_capacity(len as usize);
            file.take(limit + 1)
                .read_to_end(&mut bytes)
                .map_err(unreachable)?;
            if bytes.len() as u64 > limit {
                return Err(UpdateError::Untrusted(UntrustedReason::TooLarge));
            }
            Ok(bytes)
        }
        Location::Http(url) => {
            let tmp = temp_name();
            let result = curl_to(url, &tmp, limit, Some(60), false, https_only, &mut |_| {});
            let bytes = std::fs::read(&tmp);
            let _ = std::fs::remove_file(&tmp);
            match result {
                Err(CurlError::TooLarge) => Err(UpdateError::Untrusted(UntrustedReason::TooLarge)),
                Err(CurlError::Failed(m)) => Err(UpdateError::Unreachable(format!("{url}: {m}"))),
                Ok(()) => {
                    let bytes =
                        bytes.map_err(|e| UpdateError::Unreachable(format!("{url}: {e}")))?;
                    if bytes.len() as u64 > limit {
                        return Err(UpdateError::Untrusted(UntrustedReason::TooLarge));
                    }
                    Ok(bytes)
                }
            }
        }
    }
}

fn temp_name() -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    std::env::temp_dir().join(format!(
        "divider-update-{}-{}.tmp",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

/// How a file download ended.
#[derive(Debug)]
pub enum Fetched {
    /// `part` holds exactly `size` bytes with this SHA-256 (hex).
    Done(String),
    /// More bytes than the list says.
    TooLarge,
    /// Fewer bytes (the source ended or the transfer failed; resumable).
    Short(String),
}

/// Fetches `from` into `part` (resuming an HTTP `part`), reporting the
/// bytes of this file so far through `progress`.
pub fn file(
    from: &Location,
    part: &Path,
    size: u64,
    https_only: bool,
    progress: &mut dyn FnMut(u64),
) -> io::Result<Fetched> {
    match from {
        Location::Path(src) => copy_hashing(src, part, size, progress),
        Location::Http(url) => {
            match curl_to(url, part, size, None, true, https_only, &mut |n| {
                progress(n)
            }) {
                Ok(()) => {}
                Err(CurlError::TooLarge) => return Ok(Fetched::TooLarge),
                Err(CurlError::Failed(m)) => {
                    // A resumable failure, unless the file already overran.
                    if std::fs::metadata(part).is_ok_and(|m| m.len() > size) {
                        return Ok(Fetched::TooLarge);
                    }
                    return Ok(Fetched::Short(format!("{url}: {m}")));
                }
            }
            let len = std::fs::metadata(part)?.len();
            if len > size {
                return Ok(Fetched::TooLarge);
            }
            if len < size {
                return Ok(Fetched::Short(format!(
                    "{url}: ended after {len} of {size} bytes"
                )));
            }
            Ok(Fetched::Done(hash_file(part)?))
        }
    }
}

/// Copies in 64 KiB chunks while hashing; stops at `size + 1` bytes.
fn copy_hashing(
    src: &Path,
    part: &Path,
    size: u64,
    progress: &mut dyn FnMut(u64),
) -> io::Result<Fetched> {
    let mut input = match std::fs::File::open(src) {
        Ok(f) => f,
        Err(e) => return Ok(Fetched::Short(format!("{}: {e}", src.display()))),
    };
    let mut out = std::fs::File::create(part)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    loop {
        let n = match input.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Ok(Fetched::Short(format!("{}: {e}", src.display()))),
        };
        done += n as u64;
        if done > size {
            return Ok(Fetched::TooLarge);
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        progress(done);
    }
    out.sync_all()?;
    if done < size {
        return Ok(Fetched::Short(format!(
            "{}: has {done} of {size} bytes",
            src.display()
        )));
    }
    Ok(Fetched::Done(hex(&hasher.finalize())))
}

pub fn hash_file(path: &Path) -> io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

enum CurlError {
    TooLarge,
    Failed(String),
}

/// The curl arguments (contracts/feed.md): `max_time` for small files,
/// stall detection and resume for downloads; `https_only` refuses `http://`
/// (also on redirects) for GitHub sources.
pub(crate) fn curl_args(
    url: &str,
    out: &Path,
    limit: u64,
    max_time: Option<u64>,
    resume: bool,
    https_only: bool,
) -> Vec<OsString> {
    let proto = if https_only { "=https" } else { "=http,https" };
    let mut args: Vec<OsString> = [
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--proto",
        proto,
        "--proto-redir",
        proto,
        "--connect-timeout",
        "15",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    match max_time {
        Some(t) => args.extend(["--max-time".into(), t.to_string().into()]),
        None => args.extend([
            "--speed-limit".into(),
            "1024".into(),
            "--speed-time".into(),
            "60".into(),
        ]),
    }
    args.extend(["--max-filesize".into(), limit.to_string().into()]);
    if resume && out.exists() {
        args.extend(["-C".into(), "-".into()]);
    }
    args.extend(["--output".into(), out.as_os_str().to_owned()]);
    args.extend(["--".into(), url.into()]);
    args
}

fn null_device() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

/// The `redirect_probe` arguments: no `--location`, no `--fail`; curl prints
/// the status and the redirect target.
pub(crate) fn probe_args(url: &str) -> Vec<OsString> {
    [
        "--silent",
        "--show-error",
        "--proto",
        "=https",
        "--connect-timeout",
        "15",
        "--max-time",
        "60",
        "--max-filesize",
        "1048576",
        "--output",
        null_device(),
        "--write-out",
        "%{http_code} %{redirect_url}",
        "--",
        url,
    ]
    .iter()
    .map(OsString::from)
    .collect()
}

/// Asks `url` (https only) without following a redirect: `(status, redirect
/// target or "")`.
pub fn redirect_probe(url: &str) -> Result<(u16, String), UpdateError> {
    let out =
        run_curl(probe_args(url)).map_err(|m| UpdateError::Unreachable(format!("{url}: {m}")))?;
    let (code, redirect) = out.trim().split_once(' ').unwrap_or((out.trim(), ""));
    let code = code
        .parse()
        .map_err(|_| UpdateError::Unreachable(format!("{url}: curl printed {code:?}")))?;
    Ok((code, redirect.trim().to_owned()))
}

/// The `api_get` arguments (GitHub REST v2022-11-28).
pub(crate) fn api_args(url: &str, headers: &Path, out: &Path, limit: u64) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "--silent",
        "--show-error",
        "--proto",
        "=https",
        "--proto-redir",
        "=https",
        "--location",
        "--connect-timeout",
        "15",
        "--max-time",
        "60",
        "--max-filesize",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    args.push(limit.to_string().into());
    args.extend(["--dump-header".into(), headers.as_os_str().to_owned()]);
    args.extend(["--output".into(), out.as_os_str().to_owned()]);
    args.extend(
        [
            "--write-out",
            "%{http_code}",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "X-GitHub-Api-Version: 2022-11-28",
            "--",
            url,
        ]
        .iter()
        .map(OsString::from),
    );
    args
}

/// A GET of at most `limit` bytes without `--fail`: `(status, response
/// headers, body)`. The temp files are always removed.
pub fn api_get(url: &str, limit: u64) -> Result<(u16, String, Vec<u8>), UpdateError> {
    let (headers, body) = (temp_name(), temp_name());
    let result = run_curl(api_args(url, &headers, &body, limit));
    let header_text = std::fs::read(&headers);
    let bytes = std::fs::read(&body);
    let _ = std::fs::remove_file(&headers);
    let _ = std::fs::remove_file(&body);
    let unreachable = |m: String| UpdateError::Unreachable(format!("{url}: {m}"));
    let code = match result {
        Err(m) if m == TOO_LARGE => return Err(UpdateError::Untrusted(UntrustedReason::TooLarge)),
        Err(m) => return Err(unreachable(m)),
        Ok(out) => out
            .trim()
            .parse::<u16>()
            .map_err(|_| unreachable(format!("curl printed {:?}", out.trim())))?,
    };
    let bytes = bytes.unwrap_or_default();
    if bytes.len() as u64 > limit {
        return Err(UpdateError::Untrusted(UntrustedReason::TooLarge));
    }
    let headers = String::from_utf8_lossy(&header_text.unwrap_or_default()).into_owned();
    Ok((code, headers, bytes))
}

const TOO_LARGE: &str = "too large";

/// Runs curl to the end: its stdout, or the reason it failed
/// ([`TOO_LARGE`] for `--max-filesize`).
fn run_curl(args: Vec<OsString>) -> Result<String, String> {
    let out = curl_command()
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                CURL_MISSING.to_owned()
            } else {
                format!("curl: {e}")
            }
        })?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    if out.status.code() == Some(CURL_TOO_LARGE) {
        return Err(TOO_LARGE.to_owned());
    }
    let message = String::from_utf8_lossy(&out.stderr);
    let message = message.trim();
    Err(if message.is_empty() {
        format!("curl exited with {}", out.status)
    } else {
        message.lines().last().unwrap_or(message).to_owned()
    })
}

#[cfg(test)]
thread_local! {
    /// A stub `curl` for this thread's downloads (tests).
    pub(crate) static TEST_CURL: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

fn curl_command() -> Command {
    #[cfg(test)]
    if let Some(stub) = TEST_CURL.with(|c| c.borrow().clone()) {
        return Command::new(stub);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let mut cmd = Command::new(PathBuf::from(root).join("System32").join("curl.exe"));
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    Command::new("curl")
}

fn curl_to(
    url: &str,
    out: &Path,
    limit: u64,
    max_time: Option<u64>,
    resume: bool,
    https_only: bool,
    progress: &mut dyn FnMut(u64),
) -> Result<(), CurlError> {
    let mut child = curl_command()
        .args(curl_args(url, out, limit, max_time, resume, https_only))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            CurlError::Failed(if e.kind() == io::ErrorKind::NotFound {
                CURL_MISSING.into()
            } else {
                format!("curl: {e}")
            })
        })?;
    let mut stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = stderr.as_mut() {
            let _ = e.take(8192).read_to_string(&mut s);
        }
        s
    });
    let mut last = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(e) => return Err(CurlError::Failed(format!("curl: {e}"))),
        }
        std::thread::sleep(Duration::from_millis(50));
        if last.elapsed() >= POLL {
            last = Instant::now();
            if let Ok(m) = std::fs::metadata(out) {
                if m.len() > limit {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(CurlError::TooLarge);
                }
                progress(m.len());
            }
        }
    };
    let message = reader.join().unwrap_or_default();
    if status.success() {
        return Ok(());
    }
    if status.code() == Some(CURL_TOO_LARGE) {
        return Err(CurlError::TooLarge);
    }
    let message = message.trim();
    Err(CurlError::Failed(if message.is_empty() {
        format!("curl exited with {status}")
    } else {
        message.lines().last().unwrap_or(message).to_owned()
    }))
}
