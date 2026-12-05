//! One classification of connection failures for every view (spec 011
//! contracts/hosts.md "Failure classes", research R3): the class decides
//! the retry policy, the fix is one command the owner can paste.

use crate::{Error, HostAddress, Problem, ProblemClass, SignInKind};

const MAX_MESSAGE: usize = 300;
const MAX_FIX: usize = 200;

/// Rows evaluated top to bottom; the first match wins.
pub fn problem(host: &HostAddress, error: &Error) -> Problem {
    let alias = match host {
        HostAddress::Ssh(name) => name.clone(),
        other => other.to_string(),
    };
    let ssh_fix = || format!("ssh {}", quote(&alias));
    let stderr = match error {
        Error::Ssh(s) => s.as_str(),
        _ => "",
    };
    let has = |needles: &[&str]| needles.iter().any(|n| stderr.contains(n));
    let (class, kind, fatal, message, fix) = if let Error::SignIn(k) = error {
        (
            ProblemClass::SignIn,
            Some(*k),
            true,
            format!("sign-in needed ({})", k.label()),
            ssh_fix(),
        )
    } else if has(&["REMOTE HOST IDENTIFICATION HAS CHANGED"]) {
        let name = changed_host(stderr).unwrap_or_else(|| alias.clone());
        (
            ProblemClass::Error,
            None,
            true,
            "the host key changed — check it before removing the old one".into(),
            format!("ssh-keygen -R {}", quote(&name)),
        )
    } else if has(&["Host key verification failed"]) {
        (
            ProblemClass::SignIn,
            Some(SignInKind::HostKey),
            true,
            last_line(stderr),
            ssh_fix(),
        )
    } else if has(&["Permission denied ("]) {
        (
            ProblemClass::SignIn,
            Some(SignInKind::Key),
            true,
            last_line(stderr),
            format!("ssh-copy-id {}", quote(&alias)),
        )
    } else if has(&[
        "Bad configuration option",
        "bad configuration options",
        "garbage at end of line",
        "Unsupported option",
        "no argument after keyword",
        "Can't open user config file",
    ]) {
        (
            ProblemClass::Error,
            None,
            true,
            last_line(stderr),
            format!("ssh -G {}", quote(&alias)),
        )
    } else if has(&[
        "Could not resolve hostname",
        "Name or service not known",
        "nodename nor servname",
        "Temporary failure in name resolution",
        "No such host is known",
    ]) || has(&[
        "Connection timed out",
        "Operation timed out",
        "Connection refused",
        "No route to host",
        "Network is unreachable",
        "Connection reset",
        "kex_exchange_identification",
        "Connection closed by",
        "stdio forwarding failed",
        "channel 0: open failed",
        "timed out during banner exchange",
    ]) {
        (
            ProblemClass::Offline,
            None,
            false,
            last_line(stderr),
            ssh_fix(),
        )
    } else {
        match (error, host) {
            (Error::TooOld { .. }, _) => (
                ProblemClass::Error,
                None,
                false,
                error.to_string(),
                "divider update".to_owned(),
            ),
            (Error::UnsupportedPlatform { .. }, _) => (
                ProblemClass::Error,
                None,
                true,
                error.to_string(),
                format!("ssh {} uname -sm", quote(&alias)),
            ),
            (Error::NoHostBinary { platform, .. }, _) => (
                ProblemClass::Error,
                None,
                true,
                format!(
                    "no Divider build for {platform} here; connect once from the computer with \
                     the Divider app (it carries every platform's build)"
                ),
                format!("divider connect {}", quote(&alias)),
            ),
            (Error::Io(_), HostAddress::Wsl(name)) => (
                ProblemClass::Error,
                None,
                false,
                error.to_string(),
                format!("wsl.exe --distribution {}", quote(name)),
            ),
            _ => (
                ProblemClass::Error,
                None,
                false,
                if stderr.is_empty() {
                    error.to_string()
                } else {
                    last_line(stderr)
                },
                format!("divider connect {}", quote(&host.to_string())),
            ),
        }
    };
    Problem {
        class,
        kind,
        fatal,
        message: clean(&message, MAX_MESSAGE),
        fix: clean(&fix, MAX_FIX),
    }
}

/// `Host key for <name> has changed` (OpenSSH), else `None`.
fn changed_host(stderr: &str) -> Option<String> {
    let rest = stderr.split("Host key for ").nth(1)?;
    let name = rest.split(" has changed").next()?.trim();
    (!name.is_empty() && !name.contains(char::is_whitespace)).then(|| name.to_owned())
}

/// The last meaningful stderr line (warnings and banners skipped).
fn last_line(stderr: &str) -> String {
    stderr
        .lines()
        .map(str::trim)
        .rfind(|l| {
            !l.is_empty()
                && !l.starts_with("Warning: Permanently added")
                && !l.starts_with("debug")
                && !l.chars().all(|c| c == '@')
        })
        .unwrap_or(stderr.trim())
        .trim_start_matches("ssh: ")
        .to_owned()
}

/// One line without control characters, at most `max` characters.
fn clean(text: &str, max: usize) -> String {
    let one: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .collect();
    if one.chars().count() <= max {
        one
    } else {
        one.chars().take(max - 1).chain(['…']).collect()
    }
}

/// Quoted for a POSIX shell (and PowerShell) when needed.
fn quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._@:-/+=,".contains(c))
    {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/problem/fixtures");

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{FIXTURES}/{name}"))
            .unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    fn vps() -> HostAddress {
        HostAddress::Ssh("vps".into())
    }

    #[test]
    fn every_stderr_fixture_maps_to_its_row() {
        // (file prefix, class, kind, fatal, fix)
        let rows: [(&str, ProblemClass, Option<SignInKind>, bool, &str); 6] = [
            ("2-", ProblemClass::Error, None, true, "ssh-keygen -R"),
            (
                "3-",
                ProblemClass::SignIn,
                Some(SignInKind::HostKey),
                true,
                "ssh vps",
            ),
            (
                "4-",
                ProblemClass::SignIn,
                Some(SignInKind::Key),
                true,
                "ssh-copy-id vps",
            ),
            ("5-", ProblemClass::Error, None, true, "ssh -G vps"),
            ("6-", ProblemClass::Offline, None, false, "ssh vps"),
            ("7-", ProblemClass::Offline, None, false, "ssh vps"),
        ];
        let mut seen = 0;
        let mut names: Vec<String> = std::fs::read_dir(FIXTURES)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        for name in &names {
            let (_, class, kind, fatal, fix) = rows
                .iter()
                .find(|r| name.starts_with(r.0))
                .unwrap_or_else(|| panic!("fixture {name} has no row"));
            let p = problem(&vps(), &Error::Ssh(fixture(name)));
            assert_eq!(
                (p.class, p.kind, p.fatal),
                (*class, *kind, *fatal),
                "{name}: {p:?}"
            );
            assert!(p.fix.starts_with(fix), "{name}: {}", p.fix);
            assert!(!p.message.is_empty() && p.message.chars().count() <= MAX_MESSAGE);
            assert!(!p.message.contains(['\n', '\r', '\u{1b}']));
            seen += 1;
        }
        // Each stderr row has a Linux and a Windows capture.
        for r in rows {
            for platform in ["linux", "windows"] {
                assert!(
                    names
                        .iter()
                        .any(|n| n.starts_with(r.0) && n.contains(platform)),
                    "row {} has no {platform} fixture",
                    r.0
                );
            }
        }
        assert!(seen >= 12);
    }

    #[test]
    fn changed_key_fix_names_the_known_hosts_entry() {
        let p = problem(&vps(), &Error::Ssh(fixture("2-host-key-changed-linux.txt")));
        assert_eq!(p.fix, "ssh-keygen -R '[127.0.0.1]:2222'");
        assert_eq!(
            p.message,
            "the host key changed — check it before removing the old one"
        );
    }

    #[test]
    fn rows_without_stderr() {
        let p = problem(&vps(), &Error::SignIn(SignInKind::Code));
        assert_eq!(
            (p.class, p.kind, p.fatal, p.fix.as_str()),
            (
                ProblemClass::SignIn,
                Some(SignInKind::Code),
                true,
                "ssh vps"
            )
        );
        assert_eq!(p.message, "sign-in needed (code)");
        let p = problem(
            &vps(),
            &Error::UnsupportedPlatform {
                os: "SunOS".into(),
                arch: "sparc".into(),
            },
        );
        assert_eq!((p.class, p.fatal), (ProblemClass::Error, true));
        assert_eq!(p.fix, "ssh vps uname -sm");
        let p = problem(
            &vps(),
            &Error::NoHostBinary {
                platform: "macos-aarch64".into(),
                looked: "x".into(),
            },
        );
        assert!(p.fatal && p.fix == "divider connect vps", "{p:?}");
        assert!(p.message.contains("it carries every platform's build"));
        let wsl = HostAddress::Wsl("Ubuntu 24".into());
        let p = problem(
            &wsl,
            &Error::Io(std::io::Error::other("wsl: distro did not start")),
        );
        assert_eq!(
            (p.class, p.fatal, p.fix.as_str()),
            (
                ProblemClass::Error,
                false,
                "wsl.exe --distribution 'Ubuntu 24'"
            )
        );
        let p = problem(&vps(), &Error::Bootstrap("disk full".into()));
        assert_eq!(
            (p.class, p.fatal, p.fix.as_str()),
            (ProblemClass::Error, false, "divider connect vps")
        );
        let p = problem(&HostAddress::Ssh("my box".into()), &Error::Ssh("x".into()));
        assert_eq!(p.fix, "divider connect 'my box'");
        let p = problem(&HostAddress::Local, &Error::Protocol("bad".into()));
        assert_eq!(p.fix, "divider connect local");
    }

    #[test]
    fn messages_are_one_bounded_line() {
        let long = format!("\u{1b}[31mx\r\n{}", "y".repeat(500));
        let p = problem(&vps(), &Error::Ssh(long));
        assert_eq!(p.message.chars().count(), MAX_MESSAGE);
        assert!(!p.message.contains('\u{1b}'));
    }
}
