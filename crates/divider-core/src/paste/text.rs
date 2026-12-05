//! The text pasted into a session for a stored file (spec 012
//! contracts/paste-text.md): the host path, quoted only when the host's
//! shell needs it, `@` before it for omp, one space after it.

/// The host's quoting rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    Unix,
    Windows,
}

impl Host {
    /// The platform this daemon runs on.
    pub fn this() -> Host {
        if cfg!(windows) {
            Host::Windows
        } else {
            Host::Unix
        }
    }
}

/// `path` as the host's shell reads it as one word.
pub fn quote(path: &str, host: Host) -> String {
    match host {
        Host::Unix => {
            let bare = !path.is_empty()
                && path
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_./@%+=:,-".contains(&b));
            if bare {
                path.to_owned()
            } else {
                format!("'{}'", path.replace('\'', r"'\''"))
            }
        }
        Host::Windows => {
            let bare = !path.is_empty()
                && !path
                    .chars()
                    .any(|c| c == ' ' || "&()[]{}^=;!'+,`~".contains(c));
            if bare {
                path.to_owned()
            } else {
                // Windows names cannot contain `"`.
                format!("\"{path}\"")
            }
        }
    }
}

/// What a session whose identified agent is `agent` receives for `path`.
pub fn paste_text(path: &str, host: Host, agent: Option<&str>) -> String {
    let quoted = quote(path, host);
    match agent {
        Some("omp") => format!("@{quoted} "),
        _ => format!("{quoted} "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: &str = "/home/kc/.divider/paste/0f3a9c21d4e5b6a7-7/20261201T101502Z-ab12cd34.png";

    #[test]
    fn contract_examples() {
        assert_eq!(paste_text(P, Host::Unix, Some("claude")), format!("{P} "));
        assert_eq!(paste_text(P, Host::Unix, Some("omp")), format!("@{P} "));
        assert_eq!(paste_text(P, Host::Unix, None), format!("{P} "));
        assert_eq!(paste_text(P, Host::Unix, Some("codex")), format!("{P} "));
        let w = r"C:\Users\Jan Kowalski\.divider\paste\0f3a9c21d4e5b6a7-3\20261201T101502Z-ab12cd34.png";
        assert_eq!(
            paste_text(w, Host::Windows, Some("codex")),
            format!("\"{w}\" ")
        );
        assert_eq!(
            paste_text(
                "/home/o'neil/.divider/paste/a/b.png",
                Host::Unix,
                Some("bash")
            ),
            r"'/home/o'\''neil/.divider/paste/a/b.png' "
        );
    }

    #[test]
    fn bare_and_quoted_boundaries() {
        // Unix: every allowed byte stays bare; anything else quotes.
        let allowed = "/aZ09_./@%+=:,-";
        assert_eq!(quote(allowed, Host::Unix), allowed);
        for c in [
            ' ', '$', '`', '"', '\\', '*', '?', '~', '&', ';', '(', 'ą', '\t',
        ] {
            let p = format!("/a{c}b");
            assert!(quote(&p, Host::Unix).starts_with('\''), "{p:?}");
        }
        assert_eq!(quote("", Host::Unix), "''");
        // Windows: backslashes and drive colons stay bare.
        assert_eq!(quote(r"C:\a\b.png", Host::Windows), r"C:\a\b.png");
        for c in [
            ' ', '&', '(', ')', '[', ']', '{', '}', '^', '=', ';', '!', '\'', '+', ',', '`', '~',
        ] {
            let p = format!(r"C:\a{c}b");
            assert_eq!(quote(&p, Host::Windows), format!("\"{p}\""), "{p:?}");
        }
        assert_eq!(
            paste_text(r"C:\a b", Host::Windows, Some("omp")),
            "@\"C:\\a b\" "
        );
    }
}
