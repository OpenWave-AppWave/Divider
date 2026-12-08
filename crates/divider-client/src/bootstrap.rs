//! The client side of the bootstrap conversation (specs/002
//! contracts/bootstrap.md; Windows hosts: specs/007
//! contracts/bootstrap-windows.md).

use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::{BoxFuture, Error};

/// The POSIX shell script piped into `ssh host sh -s`.
pub const SCRIPT: &str = include_str!("bootstrap.sh");
// A CRLF checkout (Windows, no `.gitattributes`) would make the remote `sh` read `set -u\r`
// and stop with "set: Illegal option": fail the build instead.
const _: () = {
    let b = SCRIPT.as_bytes();
    let mut i = 0;
    while i < b.len() {
        assert!(b[i] != b'\r', "bootstrap.sh must have LF line endings");
        i += 1;
    }
};
/// The Windows bootstrap, passed to `powershell -EncodedCommand`.
const WINDOWS_SCRIPT: &str = include_str!("bootstrap.ps1");
/// A Windows host binary's files, in payload order: the binary and the
/// ConPTY build that must sit next to it.
pub(crate) const WINDOWS_BUNDLE: [&str; 3] = ["divider.exe", "conpty.dll", "OpenConsole.exe"];
const PREFIX: &str = "DIVIDER1 ";
/// Longest line accepted from the host before the binary protocol.
const MAX_LINE: u64 = 4096;

/// What the bootstrap found and did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectReport {
    /// `linux-x86_64`, `linux-aarch64`, `macos-aarch64`, `macos-x86_64`,
    /// `windows-x86_64` or `windows-aarch64`.
    pub platform: String,
    /// `<version>-<sha16>` of the installed binary.
    pub install_id: String,
    /// The binary was sent in this connection.
    pub transferred: bool,
    /// The host kills user processes at logout and lingering is off.
    pub kills_at_logout: bool,
    /// Lingering was enabled during this connection.
    pub linger_enabled: bool,
}

/// The platform name for `uname -s` / `uname -m` (Windows: the bootstrap's
/// `Windows` and `PROCESSOR_ARCHITECTURE`).
pub fn platform(os: &str, arch: &str) -> Option<&'static str> {
    Some(match (os, arch) {
        ("Linux", "x86_64" | "amd64") => "linux-x86_64",
        ("Linux", "aarch64" | "arm64") => "linux-aarch64",
        ("Darwin", "arm64" | "aarch64") => "macos-aarch64",
        ("Darwin", "x86_64") => "macos-x86_64",
        ("Windows", "AMD64" | "x86_64") => "windows-x86_64",
        ("Windows", "ARM64" | "aarch64") => "windows-aarch64",
        _ => return None,
    })
}

/// `uname -s` of a POSIX layer on Windows (Git Bash, MSYS2, Cygwin): the
/// host is Windows, reached through a shell that cannot install it.
pub(crate) fn windows_posix(os: &str) -> bool {
    ["MINGW", "MSYS", "CYGWIN"]
        .iter()
        .any(|layer| os.starts_with(layer))
}

fn is_windows(platform: &str) -> bool {
    platform.starts_with("windows-")
}

/// This process's platform, if it can be a host.
pub fn local_platform() -> Option<&'static str> {
    let os = match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "Darwin",
        "windows" => "Windows",
        _ => return None,
    };
    platform(os, std::env::consts::ARCH)
}

/// The install id of a build: `<version>-<first 16 hex of its SHA-256>`
/// (spec 002; the Windows bundle's hash, spec 007). Shared with the updater
/// so `divider update` installs where the bootstrap looks.
pub fn install_id(version: &str, sha256_hex: &str) -> String {
    format!("{version}-{}", &sha256_hex[..16.min(sha256_hex.len())])
}

/// A binary (on Windows: the bundle) to install, with its install id.
pub(crate) struct HostBinary {
    pub id: String,
    pub sha256: String,
    /// The payload: the binary, or the Windows bundle's files concatenated.
    pub bytes: Vec<u8>,
    /// Where the binary was read from (the WSL copy step sends this path).
    pub path: PathBuf,
    /// The payload's files `(name, size)` in order; empty for one binary.
    pub parts: Vec<(String, u64)>,
    /// The platform the binary is for.
    pub platform: &'static str,
}

impl HostBinary {
    fn new(
        bytes: Vec<u8>,
        path: PathBuf,
        parts: Vec<(String, u64)>,
        platform: &'static str,
    ) -> HostBinary {
        let sha256: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        HostBinary {
            id: install_id(divider_proto::VERSION, &sha256),
            sha256,
            bytes,
            path,
            parts,
            platform,
        }
    }

    /// The parts of the payload: `(name, bytes)`.
    #[cfg(any(windows, test))]
    pub fn files(&self) -> impl Iterator<Item = (&str, &[u8])> {
        let mut at = 0usize;
        self.parts.iter().map(move |(name, size)| {
            let end = at + *size as usize;
            let part = &self.bytes[at..end];
            at = end;
            (name.as_str(), part)
        })
    }

    /// Step 2 of the conversation.
    fn request(&self) -> String {
        let mut line = format!("{} {} {}", self.id, self.bytes.len(), self.sha256);
        if !self.parts.is_empty() {
            let files: Vec<String> = self
                .parts
                .iter()
                .map(|(name, size)| format!("{name}:{size}"))
                .collect();
            line.push_str(" files ");
            line.push_str(&files.join(","));
        }
        line
    }
}

/// Reads the Windows bundle whose `divider.exe` is `exe`.
fn read_bundle(exe: &Path, platform: &'static str) -> std::io::Result<HostBinary> {
    let dir = exe.parent().unwrap_or(Path::new("."));
    let mut bytes = Vec::new();
    let mut parts = Vec::new();
    for name in WINDOWS_BUNDLE {
        let path = if name == "divider.exe" {
            exe.to_path_buf()
        } else {
            dir.join(name)
        };
        let part = std::fs::read(&path)?;
        parts.push((name.to_owned(), part.len() as u64));
        bytes.extend(part);
    }
    Ok(HostBinary::new(bytes, exe.to_path_buf(), parts, platform))
}

/// Finds the host binary for `platform`: `<dir>/<platform>/divider`, then
/// `divider-hosts/<platform>/divider` next to this executable; for this
/// machine's own platform also a `divider` next to this executable, or this
/// executable itself when it is `divider`. On Windows the binary is
/// `divider.exe` and counts only with `conpty.dll` and `OpenConsole.exe`
/// next to it; an arm64 host without its own bundle gets the x64 one.
pub(crate) fn find_host_binary(dir: Option<&Path>, platform: &str) -> Result<HostBinary, Error> {
    let exe = std::env::current_exe().ok();
    find_in(dir, platform, exe.as_deref(), local_platform())
}

fn find_in(
    dir: Option<&Path>,
    platform: &str,
    exe: Option<&Path>,
    local: Option<&'static str>,
) -> Result<HostBinary, Error> {
    let Some(platform) = KNOWN.iter().copied().find(|p| *p == platform) else {
        return Err(Error::NoHostBinary {
            platform: platform.to_owned(),
            looked: "nothing (unknown platform)".into(),
        });
    };
    let windows = is_windows(platform);
    let name = if windows { "divider.exe" } else { "divider" };
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = dir {
        candidates.push(dir.join(platform).join(name));
    } else if let Some(exe_dir) = exe.and_then(Path::parent) {
        candidates.push(exe_dir.join("divider-hosts").join(platform).join(name));
    }
    if let Some(exe) = exe
        && local == Some(platform)
    {
        if exe.file_stem().is_some_and(|s| s == "divider") {
            candidates.push(exe.to_path_buf());
        } else if let Some(dir) = exe.parent() {
            candidates.push(dir.join(name));
        }
    }
    for path in &candidates {
        let found = if windows {
            read_bundle(path, platform)
        } else {
            std::fs::read(path)
                .map(|bytes| HostBinary::new(bytes, path.clone(), Vec::new(), platform))
        };
        if let Ok(bin) = found {
            return Ok(bin);
        }
    }
    let mut looked = candidates
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    if windows {
        looked.push_str(" (each with conpty.dll and OpenConsole.exe next to it)");
    }
    if platform == "windows-aarch64" {
        // Windows on ARM runs the x64 bundle emulated, OpenConsole included.
        return find_in(dir, "windows-x86_64", exe, local).map_err(|e| match e {
            Error::NoHostBinary { looked: x64, .. } => Error::NoHostBinary {
                platform: platform.to_owned(),
                looked: format!("{looked}; {x64}"),
            },
            e => e,
        });
    }
    Err(Error::NoHostBinary {
        platform: platform.to_owned(),
        looked,
    })
}

/// Every platform [`platform`] can name.
const KNOWN: [&str; 6] = [
    "linux-x86_64",
    "linux-aarch64",
    "macos-aarch64",
    "macos-x86_64",
    "windows-x86_64",
    "windows-aarch64",
];

/// The remote command of the Windows bootstrap. It runs the same whether
/// the SSH server's default shell is cmd or PowerShell: nothing in it is
/// special to either (base64 is `[A-Za-z0-9+/=]`), and it stays under
/// cmd's 8191-character command line.
pub(crate) fn windows_command() -> Vec<String> {
    let script = WINDOWS_SCRIPT
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    [
        "powershell",
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-InputFormat",
        "None",
        "-ExecutionPolicy",
        "Bypass",
        "-EncodedCommand",
    ]
    .into_iter()
    .map(str::to_owned)
    .chain([base64(&utf16)])
    .collect()
}

/// Standard base64 with padding (RFC 4648 §4).
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Step 1: the host's `DIVIDER1 HELLO`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Hello {
    pub os: String,
    pub arch: String,
    kup: bool,
    linger: bool,
}

/// Writes `script` (empty: none, it is in the command line) and waits for
/// the HELLO. `Error::Disconnected`: the stream ended first (the remote
/// shell could not run the script). No HELLO within `timeout` gives an
/// `ErrorKind::TimedOut` I/O error.
pub(crate) async fn hello<R, W>(
    rd: &mut R,
    wr: &mut W,
    script: &str,
    timeout: Option<Duration>,
) -> Result<Hello, Error>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    if !script.is_empty() {
        wr.write_all(script.as_bytes()).await?;
        wr.flush().await?;
    }
    let hello = match timeout {
        Some(limit) => tokio::time::timeout(limit, expect(rd, &["HELLO"]))
            .await
            .map_err(|_| std::io::Error::from(std::io::ErrorKind::TimedOut))??,
        None => expect(rd, &["HELLO"]).await?,
    }
    .1;
    let fields: Vec<&str> = hello.split_whitespace().collect();
    let [os, arch, kup, linger] = fields[..] else {
        return Err(Error::Protocol(format!("bad HELLO: {hello}")));
    };
    Ok(Hello {
        os: os.to_owned(),
        arch: arch.to_owned(),
        kup: kup == "yes",
        linger: linger == "yes",
    })
}

/// Steps 2–5, up to the `DIVIDER1 PROXY` marker; afterwards the streams
/// carry the binary protocol. `Error::Disconnected` means the stream ended
/// (the caller explains with the transport's stderr). With `copy`, the host
/// may install by copying the binary's path through `wslpath` (WSL).
pub(crate) async fn install<'a, R, W>(
    rd: &mut R,
    wr: &mut W,
    hello: &Hello,
    find: impl FnOnce(&str) -> Result<HostBinary, Error>,
    ask_linger: impl FnOnce() -> BoxFuture<'a, bool>,
    copy: bool,
) -> Result<ConnectReport, Error>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let platform = platform(&hello.os, &hello.arch).ok_or_else(|| Error::UnsupportedPlatform {
        os: hello.os.clone(),
        arch: hello.arch.clone(),
    })?;
    let bin = find(platform)?;
    let mut report = ConnectReport {
        platform: bin.platform.to_owned(),
        install_id: bin.id.clone(),
        transferred: false,
        kills_at_logout: hello.kup && !hello.linger,
        linger_enabled: false,
    };
    let path = bin.path.to_string_lossy();
    let copy = copy && bin.parts.is_empty() && !path.contains(['\n', '\r']);
    let request = if copy {
        format!("{} copy\n{path}\n", bin.request())
    } else {
        format!("{}\n", bin.request())
    };
    wr.write_all(request.as_bytes()).await?;
    wr.flush().await?;
    let answers: &[&str] = if copy {
        &["PRESENT", "SEND", "INSTALLED"]
    } else {
        &["PRESENT", "SEND"]
    };
    match expect(rd, answers).await?.0.as_str() {
        "SEND" => {
            wr.write_all(&bin.bytes).await?;
            wr.flush().await?;
            expect(rd, &["INSTALLED"]).await?;
            report.transferred = true;
        }
        // Copied through the shared filesystem.
        "INSTALLED" => report.transferred = true,
        _ => {}
    }
    let mut ask_linger = Some(ask_linger);
    loop {
        match expect(rd, &["ASK-LINGER", "LINGER", "PROXY"]).await? {
            (word, _) if word == "ASK-LINGER" => {
                let ask = ask_linger
                    .take()
                    .ok_or_else(|| Error::Protocol("asked twice".into()))?;
                let yes = ask().await;
                wr.write_all(if yes { b"yes\n" } else { b"no\n" }).await?;
                wr.flush().await?;
            }
            (word, rest) if word == "LINGER" => report.linger_enabled = rest == "on",
            _ => return Ok(report),
        }
    }
}

/// [`hello`] then [`install`].
#[cfg(test)]
async fn converse<'a, R, W>(
    rd: &mut R,
    wr: &mut W,
    script: &str,
    find: impl FnOnce(&str) -> Result<HostBinary, Error>,
    ask_linger: impl FnOnce() -> BoxFuture<'a, bool>,
    copy: bool,
    hello_timeout: Option<Duration>,
) -> Result<ConnectReport, Error>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let h = hello(rd, wr, script, hello_timeout).await?;
    install(rd, wr, &h, find, ask_linger, copy).await
}

/// Reads marker lines until one of `words` (other output is ignored);
/// `DIVIDER1 ERROR <msg>` becomes `Error::Bootstrap`.
pub(crate) async fn expect<R: AsyncBufRead + Unpin>(
    rd: &mut R,
    words: &[&str],
) -> Result<(String, String), Error> {
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = (&mut *rd)
            .take(MAX_LINE)
            .read_until(b'\n', &mut line)
            .await?;
        if n == 0 {
            return Err(Error::Disconnected);
        }
        let text = String::from_utf8_lossy(&line);
        let Some(marker) = text.trim_end().strip_prefix(PREFIX) else {
            continue;
        };
        let (word, rest) = marker.split_once(' ').unwrap_or((marker, ""));
        if word == "ERROR" {
            return Err(Error::Bootstrap(rest.to_owned()));
        }
        if words.contains(&word) {
            return Ok((word.to_owned(), rest.to_owned()));
        }
        return Err(Error::Protocol(format!(
            "unexpected {marker:?}, wanted {words:?}"
        )));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{BufReader, duplex};

    #[test]
    fn platforms() {
        assert_eq!(platform("Linux", "x86_64"), Some("linux-x86_64"));
        assert_eq!(platform("Linux", "arm64"), Some("linux-aarch64"));
        assert_eq!(platform("Darwin", "arm64"), Some("macos-aarch64"));
        assert_eq!(platform("Windows", "AMD64"), Some("windows-x86_64"));
        assert_eq!(platform("Windows", "ARM64"), Some("windows-aarch64"));
        assert_eq!(platform("Windows", "x86"), None);
        assert_eq!(platform("FreeBSD", "amd64"), None);
        assert_eq!(platform("Linux", "riscv64"), None);
        for p in KNOWN {
            assert!(
                [
                    ("Linux", "x86_64"),
                    ("Linux", "aarch64"),
                    ("Darwin", "arm64"),
                    ("Darwin", "x86_64"),
                    ("Windows", "AMD64"),
                    ("Windows", "ARM64")
                ]
                .iter()
                .any(|(o, a)| platform(o, a) == Some(p)),
                "{p}"
            );
        }
    }

    #[test]
    fn posix_layers_on_windows_are_recognised() {
        for os in ["MINGW64_NT-10.0-26100", "MSYS_NT-10.0", "CYGWIN_NT-10.0"] {
            assert!(windows_posix(os), "{os}");
        }
        for os in ["Linux", "Darwin", "Windows"] {
            assert!(!windows_posix(os), "{os}");
        }
    }

    #[test]
    fn install_id_is_version_and_short_sha() {
        let b = HostBinary::new(b"abc".to_vec(), PathBuf::new(), Vec::new(), "linux-x86_64");
        assert_eq!(
            b.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(b.id, format!("{}-ba7816bf8f01cfea", divider_proto::VERSION));
    }

    #[test]
    fn base64_matches_rfc4648() {
        for (plain, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), encoded, "{plain:?}");
        }
        assert_eq!(base64(&[0xff, 0xfe, 0xfd]), "//79");
    }

    #[test]
    fn windows_command_fits_cmd_and_carries_the_script() {
        let argv = windows_command();
        assert_eq!(argv[0], "powershell");
        assert_eq!(argv[argv.len() - 2], "-EncodedCommand");
        let line = argv.join(" ");
        assert!(line.len() <= 8000, "{} characters", line.len());
        // Nothing cmd or PowerShell would interpret.
        assert!(
            line.chars()
                .all(|c| c.is_ascii_alphanumeric() || " -+/=".contains(c)),
            "{line}"
        );
        // Decodes back to the stripped script (UTF-16LE).
        let b64 = argv.last().unwrap();
        let decoded = decode_base64(b64);
        let units: Vec<u16> = decoded
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let script = String::from_utf16(&units).unwrap();
        assert!(script.contains("HELLO Windows"), "{script}");
        assert!(script.contains("proxy --stdio"));
        assert!(!script.lines().any(|l| l.starts_with('#')));
    }

    fn decode_base64(s: &str) -> Vec<u8> {
        let value = |c: u8| match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            _ => 63,
        };
        let mut out = Vec::new();
        for chunk in s.as_bytes().chunks(4) {
            let n = chunk
                .iter()
                .take_while(|&&c| c != b'=')
                .enumerate()
                .fold(0u32, |n, (i, &c)| n | u32::from(value(c)) << (18 - 6 * i));
            let len = chunk.iter().filter(|&&c| c != b'=').count() - 1;
            out.extend(n.to_be_bytes()[1..=len].iter());
        }
        out
    }

    fn test_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("divider-client-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_bundle(dir: &Path, with_conpty: bool) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("divider.exe"), b"EXE").unwrap();
        if with_conpty {
            std::fs::write(dir.join("conpty.dll"), b"DLLL").unwrap();
            std::fs::write(dir.join("OpenConsole.exe"), b"HOST5").unwrap();
        }
    }

    #[test]
    fn windows_bundles_need_all_three_files() {
        let root = test_dir("bundle");
        let hosts = root.join("divider-hosts");
        write_bundle(&hosts.join("windows-x86_64"), false);
        let err = find_in(Some(&hosts), "windows-x86_64", None, None)
            .err()
            .unwrap();
        assert!(
            err.to_string()
                .contains("each with conpty.dll and OpenConsole.exe"),
            "{err}"
        );
        write_bundle(&hosts.join("windows-x86_64"), true);
        let bin = find_in(Some(&hosts), "windows-x86_64", None, None).unwrap();
        assert_eq!(bin.bytes, b"EXEDLLLHOST5");
        assert_eq!(
            bin.parts,
            [
                ("divider.exe".to_owned(), 3),
                ("conpty.dll".to_owned(), 4),
                ("OpenConsole.exe".to_owned(), 5)
            ]
        );
        assert_eq!(
            bin.files().collect::<Vec<_>>(),
            [
                ("divider.exe", &b"EXE"[..]),
                ("conpty.dll", &b"DLLL"[..]),
                ("OpenConsole.exe", &b"HOST5"[..])
            ]
        );
        assert_eq!(
            bin.request(),
            format!(
                "{} 12 {} files divider.exe:3,conpty.dll:4,OpenConsole.exe:5",
                bin.id, bin.sha256
            )
        );
        // arm64 without its own bundle: the x64 one, named as such.
        let arm = find_in(Some(&hosts), "windows-aarch64", None, None).unwrap();
        assert_eq!(
            (arm.platform, arm.id.as_str()),
            ("windows-x86_64", bin.id.as_str())
        );
        write_bundle(&hosts.join("windows-aarch64"), true);
        let arm = find_in(Some(&hosts), "windows-aarch64", None, None).unwrap();
        assert_eq!(arm.platform, "windows-aarch64");
    }

    #[test]
    fn the_local_windows_bundle_is_the_client_itself_or_its_sibling() {
        let root = test_dir("bundle-local");
        write_bundle(&root, true);
        let exe = root.join("divider.exe");
        let bin = find_in(None, "windows-x86_64", Some(&exe), Some("windows-x86_64")).unwrap();
        assert_eq!(bin.path, exe);
        // The desktop finds the sibling divider.exe.
        let desktop = root.join("divider-desktop.exe");
        let bin = find_in(
            None,
            "windows-x86_64",
            Some(&desktop),
            Some("windows-x86_64"),
        )
        .unwrap();
        assert_eq!(bin.path, exe);
        // Not for another platform.
        assert!(find_in(None, "windows-x86_64", Some(&desktop), Some("linux-x86_64")).is_err());
    }

    #[test]
    fn a_server_without_a_bundle_installs_its_own_build_on_the_same_platform() {
        // Spec 011 R11: a daemon's `divider` dials B; no divider-hosts next to it.
        let root = test_dir("bundle-self");
        let exe = root.join("divider");
        std::fs::write(&exe, b"SELF").unwrap();
        let bin = find_in(None, "linux-aarch64", Some(&exe), Some("linux-aarch64")).unwrap();
        assert_eq!((bin.path, bin.bytes), (exe.clone(), b"SELF".to_vec()));
        let other = find_in(None, "macos-aarch64", Some(&exe), Some("linux-aarch64"));
        assert!(matches!(other, Err(Error::NoHostBinary { .. })));
    }

    const BIN_PATH: &str = "C:\\Users\\Jan Kowalski\\divider-hosts\\linux-x86_64\\divider";

    fn bin() -> HostBinary {
        HostBinary::new(
            b"BIN".to_vec(),
            PathBuf::from(BIN_PATH),
            Vec::new(),
            "linux-x86_64",
        )
    }

    async fn run_against(
        host_lines: &'static str,
        linger_answer: bool,
    ) -> (Result<ConnectReport, Error>, Vec<u8>) {
        run_against_with(host_lines, linger_answer, false).await
    }

    /// Plays the host side of the conversation from a script of replies.
    async fn run_against_with(
        host_lines: &'static str,
        linger_answer: bool,
        copy: bool,
    ) -> (Result<ConnectReport, Error>, Vec<u8>) {
        let (client_end, mut host_end) = duplex(1 << 20);
        let (host_rd, mut host_wr) = tokio::io::split(client_end);
        let mut rd = BufReader::new(host_rd);
        let host = tokio::spawn(async move {
            host_end.write_all(host_lines.as_bytes()).await.unwrap();
            // The host says nothing more (EOF), as when ssh exits.
            host_end.shutdown().await.unwrap();
            let mut got = Vec::new();
            let _ = host_end.read_to_end(&mut got).await;
            got
        });
        let result = converse(
            &mut rd,
            &mut host_wr,
            SCRIPT,
            |_| Ok(bin()),
            move || Box::pin(async move { linger_answer }),
            copy,
            None,
        )
        .await;
        drop(host_wr);
        drop(rd);
        (result, host.await.unwrap())
    }

    #[tokio::test]
    async fn fresh_install_with_linger_question() {
        let (r, sent) = run_against(
            "motd noise\nDIVIDER1 HELLO Linux aarch64 yes no\nDIVIDER1 SEND\nDIVIDER1 INSTALLED\n\
             DIVIDER1 ASK-LINGER\nDIVIDER1 LINGER on\nDIVIDER1 PROXY\n",
            true,
        )
        .await;
        let r = r.unwrap();
        assert!(r.transferred && r.kills_at_logout && r.linger_enabled);
        assert_eq!(r.platform, "linux-x86_64", "the binary's platform");
        let sent = String::from_utf8_lossy(&sent);
        assert!(sent.starts_with(SCRIPT));
        let tail = &sent[SCRIPT.len()..];
        let sha = bin().sha256;
        assert_eq!(tail, format!("{} 3 {sha}\nBINyes\n", r.install_id));
    }

    #[tokio::test]
    async fn already_installed_sends_no_binary() {
        let (r, sent) = run_against(
            "DIVIDER1 HELLO Darwin arm64 no no\nDIVIDER1 PRESENT\nDIVIDER1 PROXY\n",
            false,
        )
        .await;
        let r = r.unwrap();
        assert!(!r.transferred && !r.kills_at_logout);
        assert!(!String::from_utf8_lossy(&sent).contains("BIN"));
    }

    #[tokio::test]
    async fn errors_are_reported() {
        let (r, _) = run_against("DIVIDER1 HELLO SunOS sparc no no\n", false).await;
        assert!(matches!(r, Err(Error::UnsupportedPlatform { .. })), "{r:?}");
        let (r, _) = run_against(
            "DIVIDER1 HELLO Linux x86_64 no no\nDIVIDER1 SEND\nDIVIDER1 ERROR checksum mismatch\n",
            false,
        )
        .await;
        assert!(
            matches!(&r, Err(Error::Bootstrap(m)) if m == "checksum mismatch"),
            "{r:?}"
        );
        let (r, _) = run_against("DIVIDER1 HELLO Linux x86_64 no no\n", false).await;
        assert!(matches!(r, Err(Error::Disconnected)), "{r:?}");
        let (r, _) = run_against("DIVIDER1 HELLO Linux\n", false).await;
        assert!(matches!(r, Err(Error::Protocol(_))), "{r:?}");
    }

    #[tokio::test]
    async fn copy_step_installs_without_streaming() {
        let (r, sent) = run_against_with(
            "DIVIDER1 HELLO Linux x86_64 no no\nDIVIDER1 INSTALLED\nDIVIDER1 PROXY\n",
            false,
            true,
        )
        .await;
        let r = r.unwrap();
        assert!(r.transferred);
        let sent = String::from_utf8_lossy(&sent);
        let tail = &sent[SCRIPT.len()..];
        let sha = bin().sha256;
        assert_eq!(tail, format!("{} 3 {sha} copy\n{BIN_PATH}\n", r.install_id));
    }

    #[tokio::test]
    async fn copy_step_falls_back_to_the_stream() {
        let (r, sent) = run_against_with(
            "DIVIDER1 HELLO Linux x86_64 no no\nDIVIDER1 SEND\nDIVIDER1 INSTALLED\nDIVIDER1 PROXY\n",
            false,
            true,
        )
        .await;
        assert!(r.unwrap().transferred);
        assert!(String::from_utf8_lossy(&sent).ends_with(&format!("copy\n{BIN_PATH}\nBIN")));
    }

    #[tokio::test]
    async fn installed_without_a_copy_request_is_refused() {
        let (r, _) = run_against(
            "DIVIDER1 HELLO Linux x86_64 no no\nDIVIDER1 INSTALLED\nDIVIDER1 PROXY\n",
            false,
        )
        .await;
        assert!(matches!(r, Err(Error::Protocol(_))), "{r:?}");
    }

    #[tokio::test]
    async fn windows_conversation_sends_the_bundle_without_a_script() {
        let root = test_dir("windows-talk");
        let hosts = root.join("divider-hosts");
        write_bundle(&hosts.join("windows-x86_64"), true);
        let (client_end, mut host_end) = duplex(1 << 20);
        let (host_rd, mut host_wr) = tokio::io::split(client_end);
        let mut rd = BufReader::new(host_rd);
        let host = tokio::spawn(async move {
            host_end
                .write_all(b"DIVIDER1 HELLO Windows AMD64 no no\nDIVIDER1 SEND\nDIVIDER1 INSTALLED\nDIVIDER1 PROXY\n")
                .await
                .unwrap();
            host_end.shutdown().await.unwrap();
            let mut got = Vec::new();
            let _ = host_end.read_to_end(&mut got).await;
            got
        });
        let r = converse(
            &mut rd,
            &mut host_wr,
            "",
            |p| find_in(Some(&hosts), p, None, None),
            || Box::pin(async { false }),
            false,
            None,
        )
        .await
        .unwrap();
        drop(host_wr);
        drop(rd);
        let sent = String::from_utf8_lossy(&host.await.unwrap()).into_owned();
        assert_eq!(r.platform, "windows-x86_64");
        assert!(r.transferred && !r.kills_at_logout);
        let (request, payload) = sent.split_once('\n').unwrap();
        assert!(
            request.ends_with(" files divider.exe:3,conpty.dll:4,OpenConsole.exe:5"),
            "{request}"
        );
        assert!(request.starts_with(&r.install_id), "{request}");
        assert_eq!(payload, "EXEDLLLHOST5");
    }

    #[tokio::test]
    async fn no_hello_within_the_timeout() {
        let (client_end, _host_end) = duplex(1 << 20);
        let (host_rd, mut host_wr) = tokio::io::split(client_end);
        let mut rd = BufReader::new(host_rd);
        let r = converse(
            &mut rd,
            &mut host_wr,
            SCRIPT,
            |_| Ok(bin()),
            || Box::pin(async { false }),
            false,
            Some(Duration::from_millis(50)),
        )
        .await;
        assert!(
            matches!(&r, Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::TimedOut),
            "{r:?}"
        );
    }
}
