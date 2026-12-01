//! Host addresses — `local`, `wsl:<name>`, SSH names — and the list of
//! hosts this computer can reach (specs/006-local-host/contracts/hosts.md).

use std::collections::HashMap;
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::Path;
use std::process::Stdio;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::Semaphore;

use crate::{Error, HostKind, SshTarget};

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

    /// What a person calls it: "This computer" ("This computer
    /// (administrator)" in an elevated Windows process, whose local host is
    /// the elevated daemon), "Ubuntu (WSL)", "vps".
    pub fn label(&self) -> String {
        match self {
            HostAddress::Local if elevated() => "This computer (administrator)".into(),
            HostAddress::Local => "This computer".into(),
            HostAddress::Wsl(name) => format!("{name} (WSL)"),
            HostAddress::Ssh(name) => name.clone(),
        }
    }
}

/// This process runs elevated (Windows administrator); always `false` off
/// Windows.
pub fn elevated() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
        use windows_sys::Win32::Security::{
            GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
        };
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
        static ELEVATED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
            let mut token: HANDLE = std::ptr::null_mut();
            // SAFETY: the process pseudo handle and out pointers; the token
            // is closed below.
            unsafe {
                if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) == 0 {
                    return false;
                }
                let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
                let mut len = 0u32;
                let ok = GetTokenInformation(
                    token,
                    TokenElevation,
                    (&raw mut e).cast(),
                    size_of::<TOKEN_ELEVATION>() as u32,
                    &raw mut len,
                ) != 0;
                CloseHandle(token);
                ok && e.TokenIsElevated != 0
            }
        });
        *ELEVATED
    }
    #[cfg(not(windows))]
    false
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

/// This computer, then the WSL distros (Windows), then the ssh config
/// aliases (with `Include`, spec 011 contracts/ssh-config.md), without
/// duplicates; an alias equal to `local` or starting with `wsl:` is listed
/// in its `ssh:` form. Never runs `ssh`.
pub fn hosts() -> Vec<HostEntry> {
    hosts_with(crate::sshconfig::scan_user().aliases)
}

fn hosts_with(aliases: Vec<String>) -> Vec<HostEntry> {
    let mut list = vec![HostAddress::Local];
    list.extend(
        crate::wsl::wsl_distros()
            .unwrap_or_default()
            .into_iter()
            .map(HostAddress::Wsl),
    );
    for name in aliases {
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

impl HostEntry {
    /// `local`, `wsl` or `ssh`.
    pub fn kind(&self) -> HostKind {
        match self.address {
            HostAddress::Local => HostKind::Local,
            HostAddress::Wsl(_) => HostKind::Wsl,
            HostAddress::Ssh(_) => HostKind::Ssh,
        }
    }
}

/// The user's ssh config uses `Match exec`: targets are not resolved.
pub fn ssh_config_uses_match_exec() -> bool {
    crate::sshconfig::scan_user().match_exec
}

/// At most this many `ssh -G` at once per process.
const RESOLVE_CONCURRENCY: usize = 4;
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(3);
/// A config scan is reused this long between `resolve` calls.
const SCAN_REUSE: Duration = Duration::from_secs(1);

type FilesKey = Vec<(std::path::PathBuf, u64, std::time::SystemTime)>;

#[derive(Default)]
struct TargetCache {
    scanned: Option<(Instant, FilesKey, bool)>,
    key: FilesKey,
    targets: HashMap<String, Option<SshTarget>>,
}

fn cache() -> &'static Mutex<TargetCache> {
    static CACHE: LazyLock<Mutex<TargetCache>> = LazyLock::new(Default::default);
    &CACHE
}

fn permits() -> &'static Semaphore {
    static PERMITS: Semaphore = Semaphore::const_new(RESOLVE_CONCURRENCY);
    &PERMITS
}

/// `ssh -G` of one alias (3 s, ≤ 4 concurrent, cached until a config file
/// changes); `None` when unresolvable or when the config uses `Match exec`.
pub async fn resolve(alias: &str, ssh_program: &Path, ssh_args: &[OsString]) -> Option<SshTarget> {
    resolve_in(alias, ssh_program, ssh_args, crate::sshconfig::scan_user).await
}

async fn resolve_in(
    alias: &str,
    ssh_program: &Path,
    ssh_args: &[OsString],
    scan: impl FnOnce() -> crate::sshconfig::SshConfigScan,
) -> Option<SshTarget> {
    let match_exec = {
        let mut c = cache().lock().expect("targets");
        let fresh = c
            .scanned
            .as_ref()
            .is_some_and(|(at, _, _)| at.elapsed() < SCAN_REUSE);
        if !fresh {
            let s = scan();
            c.scanned = Some((Instant::now(), s.files, s.match_exec));
        }
        let (_, files, match_exec) = c.scanned.clone().expect("scanned");
        if c.key != files {
            c.key = files;
            c.targets.clear();
        }
        if let Some(t) = c.targets.get(alias) {
            return t.clone();
        }
        match_exec
    };
    if match_exec {
        return None;
    }
    let target = {
        let _permit = permits().acquire().await.ok()?;
        run_ssh_g(alias, ssh_program, ssh_args).await
    };
    cache()
        .lock()
        .expect("targets")
        .targets
        .insert(alias.to_owned(), target.clone());
    target
}

async fn run_ssh_g(alias: &str, ssh_program: &Path, ssh_args: &[OsString]) -> Option<SshTarget> {
    let mut cmd = tokio::process::Command::new(ssh_program);
    cmd.arg("-G")
        .args(ssh_args)
        .arg("--")
        .arg(alias)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let out = tokio::time::timeout(RESOLVE_TIMEOUT, cmd.output())
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_ssh_g(&String::from_utf8_lossy(&out.stdout))
}

/// `key value` lines of `ssh -G` (first occurrence wins, `none` = absent).
fn parse_ssh_g(text: &str) -> Option<SshTarget> {
    let mut values: HashMap<&str, &str> = HashMap::new();
    for line in text.lines() {
        if let Some((k, v)) = line.trim().split_once(' ') {
            values.entry(k).or_insert(v.trim());
        }
    }
    let get = |k: &str| {
        values
            .get(k)
            .copied()
            .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("none"))
    };
    Some(SshTarget {
        user: get("user").map(str::to_owned),
        hostname: get("hostname")?.to_owned(),
        port: get("port").and_then(|p| p.parse().ok()).unwrap_or(22),
        proxy_jump: get("proxyjump").map(str::to_owned),
        proxy_command: get("proxycommand").is_some(),
    })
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
    fn aliases_named_like_other_kinds_keep_the_ssh_form() {
        let list = hosts_with(vec!["vps".into(), "local".into(), "wsl:x".into()]);
        let printed: Vec<String> = list.iter().map(|h| h.address.to_string()).collect();
        assert_eq!(printed[0], "local");
        assert!(printed.ends_with(&["vps".into(), "ssh:local".into(), "ssh:wsl:x".into()]));
        assert_eq!(list[0].kind(), HostKind::Local);
        assert_eq!(list.last().unwrap().kind(), HostKind::Ssh);
    }

    #[test]
    fn ssh_g_output_parses_to_a_target() {
        let out = "user kc\nhostname 203.0.113.7\nport 2222\nproxyjump bastion\n\
                   proxycommand none\nhostname ignored\n";
        let t = parse_ssh_g(out).unwrap();
        assert_eq!(t.to_string(), "kc@203.0.113.7:2222 via bastion");
        let t = parse_ssh_g("hostname h\nproxyjump none\nproxycommand nc %h %p\n").unwrap();
        assert_eq!(
            (t.port, t.user.as_deref(), t.proxy_command),
            (22, None, true)
        );
        assert_eq!(parse_ssh_g("user kc\n"), None);
    }

    #[cfg(unix)]
    fn fake_ssh(name: &str, body: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("divider-sshg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn ssh_g_runs_with_dashes_and_fails_closed() {
        let ok = fake_ssh(
            "ok",
            r#"[ "$1" = -G ] && [ "$2" = -F ] && [ "$4" = -- ] || exit 9
printf 'user u\nhostname %s.lan\nport 22\n' "$5""#,
        );
        let args = [OsString::from("-F"), OsString::from("cfg")];
        let t = run_ssh_g("box", &ok, &args).await.unwrap();
        assert_eq!(t.to_string(), "u@box.lan");
        let fail = fake_ssh("fail", "echo 'hostname x'; exit 255");
        assert_eq!(run_ssh_g("box", &fail, &[]).await, None);
        let slow = fake_ssh("slow", "exec sleep 10");
        let t = Instant::now();
        assert_eq!(run_ssh_g("box", &slow, &[]).await, None);
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn match_exec_configs_are_never_resolved() {
        let ok = fake_ssh("never", "printf 'hostname x\\n'");
        let scan = || crate::sshconfig::SshConfigScan {
            match_exec: true,
            ..Default::default()
        };
        assert_eq!(resolve_in("mx-alias", &ok, &[], scan).await, None);
    }
}
