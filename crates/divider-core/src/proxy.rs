//! `divider proxy --stdio`: what the bootstrap script `exec`s at the end.
//! Makes sure the daemon runs, prints the `DIVIDER1 PROXY` marker, then
//! copies bytes between the SSH session's stdio and the daemon socket.
//! The proxy keeps no state: when SSH dies only the proxy exits.

use std::fs::File;
use std::io::{self, Read, Write};
use std::mem::ManuallyDrop;
use std::os::fd::FromRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::paths::Paths;

const START_TIMEOUT: Duration = Duration::from_secs(10);

/// Set by the local transport: this daemon serves the computer's own clients.
const LOCAL_ENV: &str = "DIVIDER_LOCAL_HOST";

/// Variables that describe the terminal or session the first client ran in,
/// not the daemon's sessions (specs/006 contracts/transports.md).
const STARTER_ENV: &[&str] = &[
    "DIVIDER_SESSION",
    "DIVIDER_SOCKET",
    LOCAL_ENV,
    "TMUX",
    "TMUX_PANE",
    "STY",
    "WINDOWID",
    "VTE_VERSION",
    "WT_SESSION",
    "TERM_SESSION_ID",
    "ITERM_SESSION_ID",
    "KITTY_WINDOW_ID",
    "WEZTERM_PANE",
    "ALACRITTY_WINDOW_ID",
    "TERMINFO",
];

/// Never returns: exits 0 when either side closes, 1 on a start-up error
/// (reported to the client as `DIVIDER1 ERROR <message>`).
pub fn run_stdio() -> ! {
    let mut stdout = raw_fd(1);
    let stream = match connect_or_start() {
        Ok(s) => s,
        Err(e) => {
            let msg = e.to_string().replace('\n', " ");
            let _ = writeln!(stdout, "DIVIDER1 ERROR {msg}");
            std::process::exit(1);
        }
    };
    if stdout.write_all(b"DIVIDER1 PROXY\n").is_err() {
        std::process::exit(1);
    }
    let mut from_daemon = stream.try_clone().unwrap_or_else(|_| std::process::exit(1));
    std::thread::spawn(move || {
        pump(&mut from_daemon, &mut *stdout);
        std::process::exit(0);
    });
    let mut to_daemon = stream;
    pump(&mut *raw_fd(0), &mut to_daemon);
    std::process::exit(0);
}

/// Copies until EOF or an error. Plain read/write: `io::copy` may pick a
/// zero-copy path (splice) that holds data back on these fds.
fn pump(from: &mut impl Read, to: &mut impl Write) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match from.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                if to.write_all(&buf[..n]).is_err() {
                    return;
                }
            }
        }
    }
}

/// Unbuffered stdin/stdout: `std::io::Stdout` is line-buffered, which would
/// hold binary frames back until the next newline byte.
fn raw_fd(fd: i32) -> ManuallyDrop<File> {
    ManuallyDrop::new(unsafe { File::from_raw_fd(fd) })
}

fn connect_or_start() -> io::Result<UnixStream> {
    let paths = Paths::from_env()?;
    paths.check_socket_len()?;
    paths.create()?;
    if let Ok(s) = UnixStream::connect(&paths.socket) {
        return Ok(s);
    }
    start_daemon()?;
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match UnixStream::connect(&paths.socket) {
            Ok(s) => return Ok(s),
            Err(e) if Instant::now() >= deadline => {
                return Err(io::Error::other(format!(
                    "the daemon did not start within {}s ({e}); see {} on the host \
                     (a home directory on a network filesystem may not support flock)",
                    START_TIMEOUT.as_secs(),
                    paths.log.display()
                )));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Launches `divider daemon`, inside a `systemd-run --user --scope` when
/// [`wants_scope`]: the daemon then lives in the user manager's cgroup, not
/// in the scope of the SSH session, app or terminal tab that started it.
fn start_daemon() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let daemon = |program: &Path| {
        let mut cmd = Command::new(program);
        for name in STARTER_ENV {
            cmd.env_remove(name);
        }
        cmd.stdin(Stdio::null()).stdout(Stdio::null());
        cmd
    };
    let local = std::env::var_os(LOCAL_ENV).is_some_and(|v| v == "1");
    let runtime_dir = std::env::var_os("XDG_RUNTIME_DIR").is_some();
    if wants_scope(cfg!(target_os = "linux"), runtime_dir, local, lingering()) {
        let scoped = daemon(Path::new("systemd-run"))
            .args(["--user", "--scope", "--quiet", "--"])
            .arg(&exe)
            .arg("daemon")
            .stderr(Stdio::null())
            .status();
        if matches!(scoped, Ok(s) if s.success()) {
            return Ok(());
        }
    }
    // `divider daemon` forks the daemon and exits; wait for that.
    let status = daemon(&exe).arg("daemon").stderr(Stdio::piped()).output()?;
    if !status.status.success() {
        return Err(io::Error::other(format!(
            "divider daemon failed: {}",
            String::from_utf8_lossy(&status.stderr).trim()
        )));
    }
    Ok(())
}

/// The daemon gets its own user scope on Linux when the user manager is
/// reachable and either it serves local clients (a desktop may stop the
/// app's or tab's scope; at logout the user manager ends it anyway) or
/// lingering is on (the scope then outlives the SSH session's logout).
/// Without linger, an SSH-started daemon stays out of the user manager,
/// which stops when the last SSH session ends.
fn wants_scope(linux: bool, runtime_dir: bool, local: bool, linger: bool) -> bool {
    linux && runtime_dir && (local || linger)
}

/// Linger is on for this user.
fn lingering() -> bool {
    let user = std::env::var("USER").or_else(|_| std::env::var("LOGNAME"));
    user.is_ok_and(|u| Path::new("/var/lib/systemd/linger").join(u).exists())
}

#[cfg(test)]
mod tests {
    use super::wants_scope;

    #[test]
    fn scope_for_local_daemons_and_lingering_users_only() {
        assert!(wants_scope(true, true, true, false));
        assert!(wants_scope(true, true, false, true));
        assert!(!wants_scope(true, true, false, false), "ssh without linger");
        assert!(!wants_scope(true, false, true, true), "no user manager");
        assert!(!wants_scope(false, true, true, true), "macOS");
    }
}
