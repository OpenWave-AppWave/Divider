//! Host addresses — `local`, `wsl:<name>`, SSH names — and the list of
//! hosts this computer can reach (specs/006-local-host/contracts/hosts.md).

use std::fmt;
use std::io;

use crate::Error;

/// Where a host is: this computer, a WSL distro, or an SSH host.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HostAddress {
    /// `local`: this computer.
    Local,
    /// `wsl:<name>`: a WSL distro (Windows).
    Wsl(String),
    /// An SSH config alias or `user@host`; `ssh:<name>` forces this kind.
    Ssh(String),
}

impl HostAddress {
    pub fn parse(text: &str) -> Result<HostAddress, Error> {
        let text = text.trim();
        let named = |name: &str| {
            if name.is_empty() || name.starts_with('-') {
                Err(Error::Io(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("bad host address {text:?}"),
                )))
            } else {
                Ok(name.to_owned())
            }
        };
        if text == "local" {
            Ok(HostAddress::Local)
        } else if let Some(name) = text.strip_prefix("wsl:") {
            Ok(HostAddress::Wsl(named(name)?))
        } else if let Some(name) = text.strip_prefix("ssh:") {
            Ok(HostAddress::Ssh(named(name)?))
        } else {
            Ok(HostAddress::Ssh(named(text)?))
        }
    }

    /// What a person calls it: "This computer", "Ubuntu (WSL)", "vps".
    pub fn label(&self) -> String {
        match self {
            HostAddress::Local => "This computer".into(),
            HostAddress::Wsl(name) => format!("{name} (WSL)"),
            HostAddress::Ssh(name) => name.clone(),
        }
    }
}

impl fmt::Display for HostAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostAddress::Local => f.write_str("local"),
            HostAddress::Wsl(name) => write!(f, "wsl:{name}"),
            HostAddress::Ssh(name) if HostAddress::parse(name).ok().as_ref() != Some(self) => {
                write!(f, "ssh:{name}")
            }
            HostAddress::Ssh(name) => f.write_str(name),
        }
    }
}

/// One entry of [`hosts`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostEntry {
    pub address: HostAddress,
    pub label: String,
}

/// This computer, then the WSL distros (Windows), then the `~/.ssh/config`
/// aliases, without duplicates.
pub fn hosts() -> Vec<HostEntry> {
    let mut list = vec![HostAddress::Local];
    list.extend(
        crate::wsl::wsl_distros()
            .unwrap_or_default()
            .into_iter()
            .map(HostAddress::Wsl),
    );
    for name in user_ssh_hosts() {
        let address = HostAddress::Ssh(name);
        if !list.contains(&address) {
            list.push(address);
        }
    }
    list.into_iter()
        .map(|address| HostEntry {
            label: address.label(),
            address,
        })
        .collect()
}

/// `Host` names from an OpenSSH config, without patterns (`*`, `?`, `!`), in
/// file order (moved from the desktop).
fn ssh_config_hosts(config: &str) -> Vec<String> {
    let mut hosts = Vec::new();
    for line in config.lines() {
        let line = line.trim();
        let mut words = line.split_whitespace();
        let Some(keyword) = words.next() else {
            continue;
        };
        if !keyword.eq_ignore_ascii_case("host") {
            continue;
        }
        for name in words {
            if name.starts_with('#') {
                break;
            }
            if !name.contains(['*', '?', '!']) && !hosts.iter().any(|h| h == name) {
                hosts.push(name.to_owned());
            }
        }
    }
    hosts
}

/// The user's `~/.ssh/config` hosts (empty when there is no config).
fn user_ssh_hosts() -> Vec<String> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"));
    home.map(|h| std::path::PathBuf::from(h).join(".ssh").join("config"))
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|text| ssh_config_hosts(&text))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_parse_and_print_back() {
        let cases = [
            ("local", HostAddress::Local, "local"),
            (
                " wsl:Ubuntu ",
                HostAddress::Wsl("Ubuntu".into()),
                "wsl:Ubuntu",
            ),
            (
                "wsl:Zażółć",
                HostAddress::Wsl("Zażółć".into()),
                "wsl:Zażółć",
            ),
            ("vps", HostAddress::Ssh("vps".into()), "vps"),
            (
                "me@10.0.0.1",
                HostAddress::Ssh("me@10.0.0.1".into()),
                "me@10.0.0.1",
            ),
            ("ssh:vps", HostAddress::Ssh("vps".into()), "vps"),
            ("ssh:local", HostAddress::Ssh("local".into()), "ssh:local"),
            ("ssh:wsl:x", HostAddress::Ssh("wsl:x".into()), "ssh:wsl:x"),
        ];
        for (text, address, printed) in cases {
            let parsed = HostAddress::parse(text).unwrap();
            assert_eq!(parsed, address, "{text}");
            assert_eq!(parsed.to_string(), printed, "{text}");
            assert_eq!(HostAddress::parse(printed).unwrap(), address, "{printed}");
        }
        for bad in ["", "  ", "wsl:", "ssh:", "-oProxyCommand=x", "wsl:-d"] {
            assert!(
                matches!(HostAddress::parse(bad), Err(Error::Io(e)) if e.kind() == io::ErrorKind::InvalidInput),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn labels() {
        assert_eq!(HostAddress::Local.label(), "This computer");
        assert_eq!(HostAddress::Wsl("Ubuntu".into()).label(), "Ubuntu (WSL)");
        assert_eq!(HostAddress::Ssh("vps".into()).label(), "vps");
    }

    #[test]
    fn hosts_from_ssh_config_skip_patterns_and_duplicates() {
        let config = "\
# comment
Host vps prod-*
  HostName 1.2.3.4
host   dev vps   # trailing comment
Host *
Match all
Host !bad ok?
";
        assert_eq!(ssh_config_hosts(config), vec!["vps", "dev"]);
    }
}
