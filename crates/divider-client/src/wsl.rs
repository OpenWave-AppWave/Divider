//! WSL distros as hosts (specs/006-local-host/contracts/transports.md,
//! keeper.md): the distro list, the `wsl.exe … --exec sh -s` transport and
//! the keeper that holds a distro awake while it has running sessions.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::process::{Child, Command};

use crate::Error;
use crate::ssh::StderrTail;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The WSL program: `$DIVIDER_WSL` when set (tests use a fake), else
/// `wsl.exe` on Windows, else none.
pub(crate) fn program() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("DIVIDER_WSL").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    cfg!(windows).then(|| PathBuf::from("wsl.exe"))
}

pub(crate) fn unavailable() -> Error {
    Error::Io(io::Error::new(
        io::ErrorKind::Unsupported,
        "WSL distros are only available on Windows",
    ))
}

/// The installed WSL distros, without helper distros (Docker, Rancher,
/// Podman). Empty when WSL is not available or has no distro.
pub fn wsl_distros() -> Result<Vec<String>, Error> {
    let Some(program) = program() else {
        return Ok(Vec::new());
    };
    let mut cmd = std::process::Command::new(program);
    cmd.args(["--list", "--quiet"])
        .env("WSL_UTF8", "1")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output()?;
    // No distro installed: wsl.exe says so and fails.
    if !out.status.success() {
        return Ok(Vec::new());
    }
    Ok(parse_list(&decode(&out.stdout)))
}

/// `wsl.exe` text: UTF-16LE (older WSL ignores `WSL_UTF8`) when it has a
/// UTF-16 byte-order mark or NUL bytes, else UTF-8.
pub(crate) fn decode(bytes: &[u8]) -> String {
    let utf16 = bytes.starts_with(&[0xFF, 0xFE]) || bytes.contains(&0);
    let text = if utf16 {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    text.replace(['\u{feff}', '\0'], "")
}

fn parse_list(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|name| !name.is_empty() && !is_helper(name))
        .map(str::to_owned)
        .collect()
}

fn is_helper(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["docker-desktop", "rancher-desktop", "podman-machine"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

/// `wsl.exe --distribution <distro> --cd ~ --exec sh -s`, stdio piped.
pub(crate) fn spawn(program: &Path, distro: &str) -> Result<(Child, StderrTail), Error> {
    let mut cmd = Command::new(program);
    cmd.args(["--distribution", distro, "--cd", "~", "--exec", "sh", "-s"])
        .env("WSL_UTF8", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().map_err(|e| {
        Error::Io(io::Error::new(
            e.kind(),
            format!("wsl: cannot run {}: {e}", program.display()),
        ))
    })?;
    let tail = StderrTail::capture(&mut child);
    Ok((child, tail))
}

/// Starts the keeper for `distro` (keeper.md): hidden, detached from this
/// process and, where the job allows, from its job, so it outlives the
/// client. A keeper already running makes the new one exit at once.
pub(crate) fn start_keeper(program: &Path, distro: &str, install_id: &str) {
    let script = format!("exec \"$HOME/.divider/bin/{install_id}/divider\" keep");
    let mut cmd = std::process::Command::new(program);
    cmd.args(["--distribution", distro, "--cd", "~", "--exec", "sh", "-c"])
        .arg(script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        let flags = CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP;
        cmd.creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB);
        if cmd.spawn().is_ok() {
            return;
        }
        // The parent's job forbids breakaway: the keeper lives as long as that job.
        cmd.creation_flags(flags);
    }
    // Not waited for: it runs until the distro has no running session.
    let _ = cmd.spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str, bom: bool) -> Vec<u8> {
        let mut bytes = if bom { vec![0xFF, 0xFE] } else { Vec::new() };
        bytes.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
        bytes
    }

    #[test]
    fn lists_decode_utf16_and_utf8() {
        let text = "Ubuntu\r\nZażółć-Gęślą\r\ndocker-desktop\r\ndocker-desktop-data\r\n\
                    Rancher-Desktop\r\npodman-machine-default\r\n\r\nDebian\r\n";
        let want = vec!["Ubuntu", "Zażółć-Gęślą", "Debian"];
        assert_eq!(parse_list(&decode(&utf16(text, false))), want);
        assert_eq!(parse_list(&decode(&utf16(text, true))), want);
        assert_eq!(parse_list(&decode(text.as_bytes())), want);
        let mut bom8 = vec![0xEF, 0xBB, 0xBF];
        bom8.extend_from_slice(text.as_bytes());
        assert_eq!(parse_list(&decode(&bom8)), want);
    }

    #[test]
    fn empty_and_odd_input() {
        assert!(parse_list(&decode(b"")).is_empty());
        assert!(parse_list(&decode(&utf16("\r\n", true))).is_empty());
        // A trailing odd byte is dropped, not a panic.
        let mut odd = utf16("Ubuntu\n", false);
        odd.push(b'x');
        assert_eq!(parse_list(&decode(&odd)), vec!["Ubuntu"]);
    }

    #[test]
    fn wsl_messages_decode() {
        let msg = "There is no distribution with the supplied name.\r\n";
        assert_eq!(decode(&utf16(msg, false)).trim(), msg.trim());
    }
}
