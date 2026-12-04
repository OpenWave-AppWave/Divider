//! The environment language servers start with (contracts/servers.md
//! "Login environment"): on Unix the owner's login shell environment (the
//! daemon itself starts from `sh -s` over SSH, without what shell rc files
//! add to `PATH`), else the daemon's with the usual tool folders appended;
//! on Windows the daemon's with `PATH` re-read from the registry. Divider's
//! own variables and vault names never reach a server.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long the login shell may take.
pub const SHELL_TIMEOUT: Duration = Duration::from_secs(10);
const MARKER: &[u8] = b"\n__DIVIDER_ENV__\n";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginEnv {
    pub vars: Vec<(OsString, OsString)>,
    /// Not the login shell's (it failed or timed out).
    pub fallback: bool,
}

impl LoginEnv {
    pub fn path(&self) -> Option<&OsStr> {
        self.vars
            .iter()
            .find(|(k, _)| {
                if cfg!(windows) {
                    k.eq_ignore_ascii_case("PATH")
                } else {
                    k == "PATH"
                }
            })
            .map(|(_, v)| v.as_os_str())
    }
}

/// `env -0` output after the marker line: `KEY=VALUE` entries separated by
/// NUL (values may hold newlines and any byte).
pub fn parse_env_output(out: &[u8]) -> Option<Vec<(OsString, OsString)>> {
    let start = out.windows(MARKER.len()).position(|w| w == MARKER)? + MARKER.len();
    let vars = out[start..]
        .split(|b| *b == 0)
        .filter(|e| !e.is_empty())
        .filter_map(|e| {
            let eq = e.iter().position(|b| *b == b'=')?;
            (eq > 0).then(|| (bytes_to_os(&e[..eq]), bytes_to_os(&e[eq + 1..])))
        })
        .collect::<Vec<_>>();
    (!vars.is_empty()).then_some(vars)
}

#[cfg(unix)]
fn bytes_to_os(b: &[u8]) -> OsString {
    use std::os::unix::ffi::OsStringExt;
    OsString::from_vec(b.to_vec())
}

#[cfg(not(unix))]
fn bytes_to_os(b: &[u8]) -> OsString {
    OsString::from(String::from_utf8_lossy(b).into_owned())
}

/// Whether a variable never reaches a language server.
fn filtered(name: &OsStr, extra: &[String]) -> bool {
    let name = name.to_string_lossy();
    name.starts_with("DIVIDER_")
        || name.starts_with("SSH_ASKPASS")
        || extra.iter().any(|e| *e == name)
}

/// `vars` without Divider's variables and the names in `extra` (vault grants).
pub fn filter(vars: &[(OsString, OsString)], extra: &[String]) -> Vec<(OsString, OsString)> {
    vars.iter()
        .filter(|(k, _)| !filtered(k, extra))
        .cloned()
        .collect()
}

/// The daemon's environment with the usual tool folders that exist
/// appended to `PATH`.
pub fn fallback(home: &Path) -> LoginEnv {
    let mut vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    for extra in [
        home.join(".cargo/bin"),
        home.join(".local/bin"),
        home.join("go/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
    ] {
        if extra.is_dir() && !dirs.contains(&extra) {
            dirs.push(extra);
        }
    }
    let path = std::env::join_paths(dirs).unwrap_or_default();
    vars.retain(|(k, _)| k != "PATH");
    vars.push(("PATH".into(), path));
    LoginEnv {
        vars,
        fallback: true,
    }
}

/// The owner's login shell: `$SHELL`, else the passwd entry, else `/bin/sh`.
#[cfg(unix)]
pub fn login_shell() -> PathBuf {
    if let Some(s) = std::env::var_os("SHELL").filter(|s| !s.is_empty()) {
        return s.into();
    }
    // SAFETY: getpwuid returns a pointer into static storage or null; the
    // shell string is copied before any other call.
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() && !(*pw).pw_shell.is_null() {
            let s = std::ffi::CStr::from_ptr((*pw).pw_shell).to_bytes();
            if !s.is_empty() {
                return bytes_to_os(s).into();
            }
        }
    }
    PathBuf::from("/bin/sh")
}

/// Runs `shell -l -i -c 'printf marker; env -0'` (own process group, killed
/// after `timeout`) and parses its output; `fallback` when that fails.
#[cfg(unix)]
pub async fn resolve(shell: &Path, home: &Path, timeout: Duration) -> LoginEnv {
    use std::process::Stdio;
    use tokio::io::AsyncReadExt;

    let mut cmd = tokio::process::Command::new(shell);
    cmd.args(["-l", "-i", "-c", r#"printf "\n__DIVIDER_ENV__\n"; env -0"#])
        .env("TERM", "dumb")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .process_group(0)
        .kill_on_drop(true);
    let failed = |why: String| {
        crate::log!(
            "lsp: login environment from {} unavailable ({why}); using the daemon's",
            shell.display()
        );
        fallback(home)
    };
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return failed(e.to_string()),
    };
    let pid = child.id();
    let mut out = Vec::new();
    let mut stdout = child.stdout.take().expect("piped");
    let read = async {
        let _ = stdout.read_to_end(&mut out).await;
        child.wait().await
    };
    let status = tokio::time::timeout(timeout, read).await;
    if let Some(pid) = pid {
        // SAFETY: a signal to the group the shell leads.
        unsafe { libc::killpg(pid as libc::pid_t, libc::SIGKILL) };
    }
    match status {
        Err(_) => failed(format!("no answer in {} s", timeout.as_secs())),
        Ok(_) => match parse_env_output(&out) {
            Some(vars) => LoginEnv {
                vars,
                fallback: false,
            },
            None => failed("no environment in its output".into()),
        },
    }
}

/// `%NAME%` references expanded with `lookup` (unknown ones kept as they are).
pub fn expand_vars(s: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) if j > 0 => {
                let name = &after[..j];
                match lookup(name) {
                    Some(v) => out.push_str(&v),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[j + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The daemon's environment with `PATH` = user `Path` + system `Path` from
/// the registry, `%VAR%` expanded.
#[cfg(windows)]
pub fn resolve_windows() -> LoginEnv {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    let lookup = |n: &str| std::env::var(n).ok();
    let parts: Vec<String> = [
        (HKEY_CURRENT_USER, "Environment"),
        (
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ),
    ]
    .into_iter()
    .filter_map(|(key, sub)| registry::read_string(key, sub, "Path"))
    .map(|p| expand_vars(&p, lookup))
    .collect();
    let mut vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    if !parts.is_empty() {
        vars.retain(|(k, _)| !k.eq_ignore_ascii_case("PATH"));
        vars.push(("PATH".into(), parts.join(";").into()));
    }
    LoginEnv {
        vars,
        fallback: parts.is_empty(),
    }
}

#[cfg(windows)]
mod registry {
    use windows_sys::Win32::System::Registry::{
        HKEY, RRF_NOEXPAND, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    /// A string value (unexpanded), if present.
    pub fn read_string(key: HKEY, sub: &str, name: &str) -> Option<String> {
        let (sub, name) = (wide(sub), wide(name));
        let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
        let mut size: u32 = 0;
        // SAFETY: a size query with null data.
        let r = unsafe {
            RegGetValueW(
                key,
                sub.as_ptr(),
                name.as_ptr(),
                flags,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut size,
            )
        };
        if r != 0 || size == 0 {
            return None;
        }
        let mut buf = vec![0u16; size as usize / 2 + 1];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: `buf` holds `size` bytes.
        let r = unsafe {
            RegGetValueW(
                key,
                sub.as_ptr(),
                name.as_ptr(),
                flags,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if r != 0 {
            return None;
        }
        let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_after_rc_noise() {
        let mut out = b"Welcome!\n__DIVIDER_ENV__ fake\nmotd\n".to_vec();
        out.extend(MARKER);
        out.extend(b"PATH=/a:/b\0MULTI=line1\nline2\0EMPTY=\0EQ=a=b\0=bad\0");
        out.extend(b"BIN=\xff\xfe\0");
        let vars = parse_env_output(&out).unwrap();
        let get = |k: &str| vars.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        assert_eq!(get("PATH").unwrap(), "/a:/b");
        assert_eq!(get("MULTI").unwrap(), "line1\nline2");
        assert_eq!(get("EMPTY").unwrap(), "");
        assert_eq!(get("EQ").unwrap(), "a=b");
        assert_eq!(vars.len(), 5, "an entry without a name is skipped");
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            assert_eq!(get("BIN").unwrap().as_bytes(), b"\xff\xfe");
        }
        assert_eq!(parse_env_output(b"no marker\0A=b"), None);
        let env = LoginEnv {
            vars,
            fallback: false,
        };
        assert_eq!(env.path().unwrap(), "/a:/b");
    }

    #[test]
    fn filtering() {
        let vars: Vec<(OsString, OsString)> = [
            "PATH",
            "DIVIDER_SOCKET",
            "DIVIDER_SESSION",
            "SSH_ASKPASS",
            "SSH_ASKPASS_REQUIRE",
            "OPENAI_API_KEY",
            "HOME",
            "XDIVIDER_",
        ]
        .iter()
        .map(|k| (OsString::from(k), OsString::from("v")))
        .collect();
        let kept: Vec<String> = filter(&vars, &["OPENAI_API_KEY".into()])
            .into_iter()
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        assert_eq!(kept, ["PATH", "HOME", "XDIVIDER_"]);
    }

    #[test]
    fn expands_percent_vars() {
        let lookup = |n: &str| (n == "USERPROFILE").then(|| "C:\\Users\\kc".to_owned());
        assert_eq!(
            expand_vars("%USERPROFILE%\\bin;%MISSING%\\x;100%;a%%b", lookup),
            "C:\\Users\\kc\\bin;%MISSING%\\x;100%;a%%b"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn login_shell_and_timeout() {
        let dir = crate::fs::test_dir("lsp-env");
        let home = dir.join("home");
        std::fs::create_dir_all(home.join(".cargo/bin")).unwrap();
        // A shell whose rc prints, then the environment.
        let ok = dir.join("ok.sh");
        std::fs::write(
            &ok,
            "#!/bin/sh\necho 'rc noise'\nprintf '\\n__DIVIDER_ENV__\\n'\nprintf 'PATH=/from/login\\0X=1\\0'\n",
        )
        .unwrap();
        let slow = dir.join("slow.sh");
        std::fs::write(&slow, "#!/bin/sh\nsleep 30\n").unwrap();
        for f in [&ok, &slow] {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let env = resolve(&ok, &home, SHELL_TIMEOUT).await;
        assert!(!env.fallback);
        assert_eq!(env.path().unwrap(), "/from/login");
        let started = std::time::Instant::now();
        let env = resolve(&slow, &home, Duration::from_millis(300)).await;
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(env.fallback);
        let path = env.path().unwrap().to_string_lossy().into_owned();
        assert!(
            path.contains(&*home.join(".cargo/bin").to_string_lossy()),
            "{path}"
        );
        assert!(
            !path.contains(&*home.join("go/bin").to_string_lossy()),
            "missing folders are not added"
        );
        let env = resolve(&dir.join("missing"), &home, SHELL_TIMEOUT).await;
        assert!(env.fallback);
    }
}
