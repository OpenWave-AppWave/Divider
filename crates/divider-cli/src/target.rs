//! Which host a command talks to (specs/006-local-host/contracts/hosts.md):
//! the host positional is optional; without it, a command run inside a
//! session talks to that session's daemon.

use std::ffi::OsString;
use std::path::PathBuf;

pub const NO_HOST: &str = "no host given (and not inside a Divider session)";

#[derive(Debug, PartialEq, Eq)]
pub enum Target {
    /// A host address: `local`, `wsl:<name>`, an SSH name.
    Host(String),
    /// The daemon socket of the session this command runs in.
    Session(PathBuf),
}

/// Splits positionals into the host (present when there are more than the
/// command's `fixed` other positionals) and the rest.
pub fn split(mut args: Vec<String>, fixed: usize) -> (Option<String>, Vec<String>) {
    if args.len() > fixed {
        let host = args.remove(0);
        (Some(host), args)
    } else {
        (None, args)
    }
}

/// The target for an optional host, given `DIVIDER_SOCKET`.
pub fn resolve(host: Option<String>, session_socket: Option<OsString>) -> Option<Target> {
    match (host, session_socket) {
        (Some(host), _) => Some(Target::Host(host)),
        (None, Some(socket)) if !socket.is_empty() => Some(Target::Session(socket.into())),
        _ => None,
    }
}

/// `DIVIDER_SOCKET` of the session this command runs in (Unix hosts only).
pub fn session_socket() -> Option<OsString> {
    if cfg!(unix) {
        std::env::var_os("DIVIDER_SOCKET")
    } else {
        None
    }
}

/// The id of the session this command runs in, when it talks to that
/// session's daemon (no host given): new sessions become its helpers.
pub fn own_session(host: Option<&str>) -> Option<u64> {
    host.is_none()
        .then(session_socket)
        .flatten()
        .filter(|s| !s.is_empty())?;
    std::env::var("DIVIDER_SESSION").ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn host_is_present_when_there_is_one_more_positional() {
        assert_eq!(split(v(&["vps", "a"]), 1), (Some("vps".into()), v(&["a"])));
        assert_eq!(split(v(&["a"]), 1), (None, v(&["a"])));
        assert_eq!(
            split(v(&["local", "a", "b"]), 2),
            (Some("local".into()), v(&["a", "b"]))
        );
        assert_eq!(split(v(&["a", "b"]), 2), (None, v(&["a", "b"])));
        assert_eq!(split(v(&[]), 0), (None, v(&[])));
        // `status`: one argument is a host (spec 003).
        assert_eq!(split(v(&["vps"]), 0), (Some("vps".into()), v(&[])));
        assert_eq!(split(v(&["vps", "3"]), 0), (Some("vps".into()), v(&["3"])));
    }

    #[test]
    fn missing_host_means_the_session_daemon_or_nothing() {
        let sock = Some(OsString::from("/h/.divider/run/x/d.sock"));
        assert_eq!(
            resolve(Some("wsl:U".into()), sock.clone()),
            Some(Target::Host("wsl:U".into()))
        );
        assert_eq!(
            resolve(None, sock),
            Some(Target::Session("/h/.divider/run/x/d.sock".into()))
        );
        assert_eq!(resolve(None, Some(OsString::new())), None);
        assert_eq!(resolve(None, None), None);
    }
}
