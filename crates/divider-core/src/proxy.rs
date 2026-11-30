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

/// Launches `divider daemon`. With user lingering on, inside a
/// `systemd-run --user --scope`, so the daemon lives in the user manager's
/// cgroup and survives logout even where logind kills session processes.
fn start_daemon() -> io::Result<()> {
    let exe = std::env::current_exe()?;
    if lingering() {
        let scoped = Command::new("systemd-run")
            .args(["--user", "--scope", "--quiet", "--"])
            .arg(&exe)
            .arg("daemon")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if matches!(scoped, Ok(s) if s.success()) {
            return Ok(());
        }
    }
    // `divider daemon` forks the daemon and exits; wait for that.
    let status = Command::new(&exe)
        .arg("daemon")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()?;
    if !status.status.success() {
        return Err(io::Error::other(format!(
            "divider daemon failed: {}",
            String::from_utf8_lossy(&status.stderr).trim()
        )));
    }
    Ok(())
}

/// Linger is on and the user manager is reachable.
fn lingering() -> bool {
    let user = std::env::var("USER").or_else(|_| std::env::var("LOGNAME"));
    cfg!(target_os = "linux")
        && std::env::var_os("XDG_RUNTIME_DIR").is_some()
        && user.is_ok_and(|u| Path::new("/var/lib/systemd/linger").join(u).exists())
}
