//! The client side of the bootstrap conversation (contracts/bootstrap.md).

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::{BoxFuture, Error};

/// The POSIX shell script piped into `ssh host sh -s`.
pub const SCRIPT: &str = include_str!("bootstrap.sh");
const PREFIX: &str = "DIVIDER1 ";
/// Longest line accepted from the host before the binary protocol.
const MAX_LINE: u64 = 4096;

/// What the bootstrap found and did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectReport {
    /// `linux-x86_64`, `linux-aarch64`, `macos-aarch64` or `macos-x86_64`.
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

/// The platform name for `uname -s` / `uname -m`.
pub fn platform(os: &str, arch: &str) -> Option<&'static str> {
    Some(match (os, arch) {
        ("Linux", "x86_64" | "amd64") => "linux-x86_64",
        ("Linux", "aarch64" | "arm64") => "linux-aarch64",
        ("Darwin", "arm64" | "aarch64") => "macos-aarch64",
        ("Darwin", "x86_64") => "macos-x86_64",
        _ => return None,
    })
}

/// This process's platform, if it can be a host.
fn local_platform() -> Option<&'static str> {
    let os = match std::env::consts::OS {
        "linux" => "Linux",
        "macos" => "Darwin",
        _ => return None,
    };
    platform(os, std::env::consts::ARCH)
}

/// A binary to install, with its install id.
pub(crate) struct HostBinary {
    pub id: String,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

impl HostBinary {
    fn new(bytes: Vec<u8>) -> HostBinary {
        let sha256: String = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        HostBinary {
            id: format!("{}-{}", env!("CARGO_PKG_VERSION"), &sha256[..16]),
            sha256,
            bytes,
        }
    }
}

/// Finds the host binary for `platform`: `<dir>/<platform>/divider`, then
/// `divider-hosts/<platform>/divider` next to this executable, then this
/// executable itself when it is a `divider` built for that platform.
pub(crate) fn find_host_binary(dir: Option<&Path>, platform: &str) -> Result<HostBinary, Error> {
    let exe = std::env::current_exe().ok();
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = dir {
        candidates.push(dir.join(platform).join("divider"));
    } else if let Some(exe_dir) = exe.as_deref().and_then(Path::parent) {
        candidates.push(exe_dir.join("divider-hosts").join(platform).join("divider"));
    }
    if let Some(exe) = &exe
        && local_platform() == Some(platform)
        && exe.file_stem().is_some_and(|s| s == "divider")
    {
        candidates.push(exe.clone());
    }
    for path in &candidates {
        if let Ok(bytes) = std::fs::read(path) {
            return Ok(HostBinary::new(bytes));
        }
    }
    Err(Error::NoHostBinary {
        platform: platform.to_owned(),
        looked: candidates
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", "),
    })
}

/// Runs the conversation up to the `DIVIDER1 PROXY` marker; afterwards the
/// streams carry the binary protocol. `Error::Disconnected` means the
/// stream ended (the caller explains with ssh's stderr).
pub(crate) async fn converse<'a, R, W>(
    rd: &mut R,
    wr: &mut W,
    find: impl FnOnce(&str) -> Result<HostBinary, Error>,
    ask_linger: impl FnOnce() -> BoxFuture<'a, bool>,
) -> Result<ConnectReport, Error>
where
    R: AsyncBufRead + Unpin,
    W: AsyncWrite + Unpin,
{
    wr.write_all(SCRIPT.as_bytes()).await?;
    wr.flush().await?;
    let hello = expect(rd, &["HELLO"]).await?.1;
    let fields: Vec<&str> = hello.split_whitespace().collect();
    let [os, arch, kup, linger] = fields[..] else {
        return Err(Error::Protocol(format!("bad HELLO: {hello}")));
    };
    let platform = platform(os, arch).ok_or_else(|| Error::UnsupportedPlatform {
        os: os.to_owned(),
        arch: arch.to_owned(),
    })?;
    let bin = find(platform)?;
    let mut report = ConnectReport {
        platform: platform.to_owned(),
        install_id: bin.id.clone(),
        transferred: false,
        kills_at_logout: kup == "yes" && linger == "no",
        linger_enabled: false,
    };
    let request = format!("{} {} {}\n", bin.id, bin.bytes.len(), bin.sha256);
    wr.write_all(request.as_bytes()).await?;
    wr.flush().await?;
    if expect(rd, &["PRESENT", "SEND"]).await?.0 == "SEND" {
        wr.write_all(&bin.bytes).await?;
        wr.flush().await?;
        expect(rd, &["INSTALLED"]).await?;
        report.transferred = true;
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

/// Reads marker lines until one of `words` (other output is ignored);
/// `DIVIDER1 ERROR <msg>` becomes `Error::Bootstrap`.
async fn expect<R: AsyncBufRead + Unpin>(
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
        assert_eq!(platform("FreeBSD", "amd64"), None);
        assert_eq!(platform("Linux", "riscv64"), None);
    }

    #[test]
    fn install_id_is_version_and_short_sha() {
        let b = HostBinary::new(b"abc".to_vec());
        assert_eq!(
            b.sha256,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            b.id,
            format!("{}-ba7816bf8f01cfea", env!("CARGO_PKG_VERSION"))
        );
    }

    /// Plays the host side of the conversation from a script of replies.
    async fn run_against(
        host_lines: &'static str,
        linger_answer: bool,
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
            |_| Ok(HostBinary::new(b"BIN".to_vec())),
            move || Box::pin(async move { linger_answer }),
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
        assert_eq!(r.platform, "linux-aarch64");
        let sent = String::from_utf8_lossy(&sent);
        assert!(sent.starts_with(SCRIPT));
        let tail = &sent[SCRIPT.len()..];
        let sha = HostBinary::new(b"BIN".to_vec()).sha256;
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
}
