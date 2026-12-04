//! Wire types of capability `hosts` (spec 011 contracts/rpc.md, data-model.md
//! "Protocol"): host lists, daemon host links, problems and cross-host
//! references. Re-exported by [`crate::rpc`].

use std::fmt;

use serde::{Deserialize, Serialize};

/// `SessionInfo.origin` and `CreateOptions.origin`: at most this many
/// characters after removing control characters.
pub const MAX_ORIGIN: usize = 128;
/// `CreateOptions.on`: at most this many bytes.
pub const MAX_ON: usize = 255;

/// An origin label as a daemon stores it: control characters removed,
/// at most [`MAX_ORIGIN`] characters.
pub fn clean_origin(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(MAX_ORIGIN)
        .collect()
}

/// Where a connection failure belongs (contracts/hosts.md "Failure classes").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProblemClass {
    Offline,
    SignIn,
    Error,
}

/// What kind of sign-in a host needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInKind {
    Password,
    Code,
    /// The server refused every key (no prompt was involved).
    Key,
    HostKey,
}

impl SignInKind {
    /// "password", "code", "key", "host key".
    pub fn label(self) -> &'static str {
        match self {
            Self::Password => "password",
            Self::Code => "code",
            Self::Key => "key",
            Self::HostKey => "host key",
        }
    }
}

/// A classified connection failure (data-model.md `Problem`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Problem {
    pub class: ProblemClass,
    /// Set iff `class == SignIn`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<SignInKind>,
    /// Automatic retries stop.
    pub fatal: bool,
    /// One line, no control characters, ≤ 300 characters.
    pub message: String,
    /// One shell command that shows or fixes the problem; never empty.
    pub fix: String,
}

/// The effective destination of an SSH alias (`ssh -G`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    pub hostname: String,
    pub port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy_jump: Option<String>,
    /// A `ProxyCommand` is configured (the command itself is never kept).
    #[serde(default)]
    pub proxy_command: bool,
}

impl fmt::Display for SshTarget {
    /// `user@hostname[:port] [via jump | via command]`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(u) = &self.user {
            write!(f, "{u}@")?;
        }
        f.write_str(&self.hostname)?;
        if self.port != 22 {
            write!(f, ":{}", self.port)?;
        }
        if let Some(j) = &self.proxy_jump {
            write!(f, " via {j}")?;
        } else if self.proxy_command {
            f.write_str(" via command")?;
        }
        Ok(())
    }
}

/// `HostInfo.kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostKind {
    Local,
    Wsl,
    Ssh,
}

/// The state of a daemon's link to a host.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkState {
    /// No link.
    #[default]
    Idle,
    Connecting,
    Connected,
    Reconnecting,
    Offline,
    SignIn,
    Error,
}

/// A daemon's link to one host (data-model.md `LinkInfo`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinkInfo {
    pub state: LinkState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
    /// Time to the next attempt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_in_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<Problem>,
}

impl LinkInfo {
    pub fn connected() -> LinkInfo {
        LinkInfo {
            state: LinkState::Connected,
            ..LinkInfo::default()
        }
    }

    /// The TUI / CLI text of contracts/hosts.md "States shown".
    pub fn text(&self) -> String {
        let fix = || {
            self.problem
                .as_ref()
                .map(|p| format!(" — {}", p.fix))
                .unwrap_or_default()
        };
        let next = || self.next_in_ms.map(short_duration);
        match self.state {
            LinkState::Idle => "not connected".into(),
            LinkState::Connecting => "connecting…".into(),
            LinkState::Connected => "connected".into(),
            LinkState::Reconnecting => {
                let mut s = format!("reconnecting ({})", self.attempt.unwrap_or(1));
                if let Some(n) = next() {
                    s.push_str(&format!(" · {n}"));
                }
                s
            }
            LinkState::Offline => match next() {
                Some(n) => format!("offline · {n}"),
                None => "offline".into(),
            },
            LinkState::SignIn => {
                let kind = self
                    .problem
                    .as_ref()
                    .and_then(|p| p.kind)
                    .map(|k| format!(" ({})", k.label()))
                    .unwrap_or_default();
                format!("sign in needed{kind}{}", fix())
            }
            LinkState::Error => {
                let message = self
                    .problem
                    .as_ref()
                    .map(|p| p.message.as_str())
                    .unwrap_or("failed");
                format!("error: {message}{}", fix())
            }
        }
    }
}

/// `40s`, `1m20s`, `2m` (rounded up to whole seconds).
pub fn short_duration(ms: u64) -> String {
    let s = ms.div_ceil(1000);
    match (s / 60, s % 60) {
        (0, s) => format!("{s}s"),
        (m, 0) => format!("{m}m"),
        (m, s) => format!("{m}m{s}s"),
    }
}

/// One `host.list` item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostInfo {
    /// Address text: `local`, `wsl:<name>`, an alias.
    pub host: String,
    pub label: String,
    pub kind: HostKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<SshTarget>,
    pub link: LinkInfo,
}

/// Params of `host.connect`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostConnectParams {
    pub host: String,
}

/// Params of `session.list` (all optional).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListParams {
    /// That host's own sessions through the daemon's link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

/// Where a session reached through a host link really runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteRef {
    /// Host address as the serving daemon knows it.
    pub host: String,
    /// The session's id on that host.
    pub id: u64,
    /// That host daemon's lineage; empty for a protocol-1 daemon.
    #[serde(default)]
    pub lineage: String,
    /// `false` while the link is down (the last known info is shown).
    #[serde(default = "yes")]
    pub reachable: bool,
}

fn yes() -> bool {
    true
}

/// Why an attachment ended (`session.detached` `reason`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DetachReason {
    /// The host link dropped; the session may still run (reattach by id).
    Link,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn targets_display_like_the_contract() {
        let mut t = SshTarget {
            user: Some("kc".into()),
            hostname: "203.0.113.7".into(),
            port: 22,
            proxy_jump: None,
            proxy_command: false,
        };
        assert_eq!(t.to_string(), "kc@203.0.113.7");
        t.port = 2222;
        t.proxy_jump = Some("bastion".into());
        assert_eq!(t.to_string(), "kc@203.0.113.7:2222 via bastion");
        t.proxy_jump = None;
        t.proxy_command = true;
        t.user = None;
        assert_eq!(t.to_string(), "203.0.113.7:2222 via command");
        assert_eq!(
            serde_json::to_value(&t).unwrap(),
            json!({"hostname": "203.0.113.7", "port": 2222, "proxy_command": true})
        );
    }

    #[test]
    fn link_texts() {
        let problem = |class, kind, message: &str, fix: &str| Problem {
            class,
            kind,
            fatal: true,
            message: message.into(),
            fix: fix.into(),
        };
        let cases = [
            (LinkInfo::default(), "not connected"),
            (
                LinkInfo {
                    state: LinkState::Reconnecting,
                    attempt: Some(3),
                    next_in_ms: Some(40_000),
                    problem: None,
                },
                "reconnecting (3) · 40s",
            ),
            (
                LinkInfo {
                    state: LinkState::Offline,
                    attempt: Some(5),
                    next_in_ms: Some(79_400),
                    problem: None,
                },
                "offline · 1m20s",
            ),
            (
                LinkInfo {
                    state: LinkState::SignIn,
                    problem: Some(problem(
                        ProblemClass::SignIn,
                        Some(SignInKind::Password),
                        "x",
                        "ssh vps",
                    )),
                    ..LinkInfo::default()
                },
                "sign in needed (password) — ssh vps",
            ),
            (
                LinkInfo {
                    state: LinkState::Error,
                    problem: Some(problem(
                        ProblemClass::Error,
                        None,
                        "the host key changed",
                        "ssh-keygen -R h",
                    )),
                    ..LinkInfo::default()
                },
                "error: the host key changed — ssh-keygen -R h",
            ),
        ];
        for (info, text) in cases {
            assert_eq!(info.text(), text);
        }
        assert_eq!(short_duration(120_000), "2m");
        assert_eq!(short_duration(250), "1s");
    }

    #[test]
    fn wire_names_are_snake_case_and_optional_fields_omitted() {
        let info = LinkInfo {
            state: LinkState::SignIn,
            attempt: None,
            next_in_ms: None,
            problem: Some(Problem {
                class: ProblemClass::SignIn,
                kind: Some(SignInKind::HostKey),
                fatal: true,
                message: "m".into(),
                fix: "ssh b".into(),
            }),
        };
        assert_eq!(
            serde_json::to_value(&info).unwrap(),
            json!({"state": "sign_in", "problem": {"class": "sign_in", "kind": "host_key",
                "fatal": true, "message": "m", "fix": "ssh b"}})
        );
        let r: RemoteRef = serde_json::from_value(json!({"host": "b", "id": 4})).unwrap();
        assert!(r.reachable && r.lineage.is_empty());
        assert_eq!(
            serde_json::to_value(ListParams::default()).unwrap(),
            json!({})
        );
        assert_eq!(
            clean_origin(&format!("a\u{1b}b{}", "x".repeat(200))).len(),
            128
        );
    }
}
