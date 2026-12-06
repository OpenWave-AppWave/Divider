//! The GitHub CLI's token on the host (spec 020 research R2): Unix through
//! the owner's login shell (`$SHELL -lc`, fallback `/bin/sh`) so the
//! profile's `PATH` applies; Windows `gh.exe` from `PATH`. 10 s, read at
//! each use, never cached.

use std::time::Duration;

use divider_proto::task::Secret;
use divider_tracker::TrackerError;

pub const TIMEOUT: Duration = Duration::from_secs(10);
const ARGS: [&str; 4] = ["auth", "token", "--hostname", "github.com"];

/// How `gh` is run.
#[derive(Debug, Clone, Default)]
pub enum GhCommand {
    #[default]
    Platform,
    /// Tests: this argv (the token arguments are appended).
    Program(Vec<String>),
}

fn command(how: &GhCommand) -> tokio::process::Command {
    match how {
        GhCommand::Program(argv) => {
            let mut c = tokio::process::Command::new(&argv[0]);
            c.args(&argv[1..]).args(ARGS);
            c
        }
        #[cfg(unix)]
        GhCommand::Platform => {
            let shell = std::env::var("SHELL")
                .ok()
                .filter(|s| s.starts_with('/'))
                .unwrap_or_else(|| "/bin/sh".into());
            let mut c = tokio::process::Command::new(shell);
            c.arg("-lc").arg(format!("gh {}", ARGS.join(" ")));
            c
        }
        #[cfg(windows)]
        GhCommand::Platform => {
            let mut c = tokio::process::Command::new("gh.exe");
            c.args(ARGS);
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            c.creation_flags(CREATE_NO_WINDOW);
            c
        }
    }
}

/// `gh auth token` now; errors name the fix on `host`.
pub async fn token(how: &GhCommand, host: &str) -> Result<Secret, TrackerError> {
    let mut c = command(how);
    c.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let missing = || {
        TrackerError::Auth(format!(
            "gh is not installed on {host}: install the GitHub CLI there and run gh auth login"
        ))
    };
    let child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(missing()),
        Err(e) => return Err(TrackerError::Auth(format!("cannot run gh on {host}: {e}"))),
    };
    let out = match tokio::time::timeout(TIMEOUT, child.wait_with_output()).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return Err(TrackerError::Auth(format!("cannot run gh on {host}: {e}"))),
        Err(_) => {
            return Err(TrackerError::Temporary {
                retry_after_secs: None,
                message: format!("gh on {host} did not answer within {} s", TIMEOUT.as_secs()),
            });
        }
    };
    let mut stdout = out.stdout;
    let token = String::from_utf8_lossy(&stdout).trim().to_owned();
    zeroize::Zeroize::zeroize(&mut stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    if out.status.code() == Some(127)
        || stderr.contains("command not found")
        || stderr.contains("not found: gh")
    {
        return Err(missing());
    }
    if !out.status.success() || token.is_empty() || token.contains(char::is_whitespace) {
        return Err(TrackerError::Auth(format!(
            "gh is not signed in on {host}: run gh auth login"
        )));
    }
    Ok(Secret::new(token))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn script(name: &str, body: &str) -> GhCommand {
        let dir = std::env::temp_dir().join(format!("taskgh-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        GhCommand::Program(vec![p.to_string_lossy().into_owned()])
    }

    #[tokio::test]
    async fn signed_in_signed_out_missing_hanging() {
        let ok = script(
            "ok",
            "[ \"$*\" = 'auth token --hostname github.com' ] && echo gho_TOKEN123",
        );
        assert_eq!(token(&ok, "vps").await.unwrap().expose(), "gho_TOKEN123");
        let out = script(
            "out",
            "echo 'You are not logged into any GitHub hosts.' >&2; exit 1",
        );
        assert_eq!(
            token(&out, "vps").await.unwrap_err(),
            TrackerError::Auth("gh is not signed in on vps: run gh auth login".into())
        );
        let gone = GhCommand::Program(vec!["/nonexistent/gh".into()]);
        assert!(
            token(&gone, "vps")
                .await
                .unwrap_err()
                .message()
                .starts_with("gh is not installed on vps")
        );
        let shell_missing = script("sh127", "echo 'sh: 1: gh: not found' >&2; exit 127");
        assert!(
            token(&shell_missing, "vps")
                .await
                .unwrap_err()
                .message()
                .contains("not installed")
        );
        let hang = script("hang", "exec sleep 30");
        let t = std::time::Instant::now();
        assert!(token(&hang, "vps").await.unwrap_err().is_retryable());
        assert!(t.elapsed() < Duration::from_secs(15));
    }
}
