//! `divider proxy --stdio`: what the bootstrap starts at the end (or the
//! local transport on Windows). Makes sure the daemon runs, prints the
//! `DIVIDER1 PROXY` marker, then copies bytes between its stdio and the
//! daemon's endpoint. The proxy keeps no state: when the transport dies
//! only the proxy exits.

use std::io::{self, Write};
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

/// Reports a start-up error to the client (`DIVIDER1 ERROR <message>`).
fn fail(out: &mut impl Write, e: &io::Error) -> ! {
    let msg = e.to_string().replace(['\n', '\r'], " ");
    let _ = writeln!(out, "DIVIDER1 ERROR {msg}");
    let _ = out.flush();
    std::process::exit(1);
}

/// Never returns: exits 0 when either side closes, 1 on a start-up error.
#[cfg(unix)]
pub fn run_stdio() -> ! {
    let mut stdout = raw_fd(1);
    let stream = match connect_or_start(|p| crate::ipc::connect_blocking(p, None)) {
        Ok(s) => s,
        Err(e) => fail(&mut *stdout, &e),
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
#[cfg(unix)]
fn pump(from: &mut impl io::Read, to: &mut impl Write) {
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
#[cfg(unix)]
fn raw_fd(fd: i32) -> std::mem::ManuallyDrop<std::fs::File> {
    use std::os::fd::FromRawFd;
    std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(fd) })
}

/// Never returns. A full-duplex bridge needs overlapped pipe I/O (a
/// synchronous pipe handle serialises a blocked read with every write), so
/// the Windows proxy runs on a small tokio runtime.
#[cfg(windows)]
pub fn run_stdio() -> ! {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stdout = io::stdout();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(r) => r,
        Err(e) => fail(&mut stdout, &e),
    };
    let stream = match connect_or_start(|p| runtime.block_on(crate::ipc::connect(p))) {
        Ok(s) => s,
        Err(e) => fail(&mut stdout, &e),
    };
    if stdout
        .write_all(b"DIVIDER1 PROXY\n")
        .and_then(|()| stdout.flush())
        .is_err()
    {
        std::process::exit(1);
    }
    runtime.block_on(async move {
        let (mut from_daemon, mut to_daemon) = tokio::io::split(stream);
        let up = async {
            let mut stdin = tokio::io::stdin();
            let mut buf = vec![0u8; 64 * 1024];
            while let Ok(n @ 1..) = stdin.read(&mut buf).await {
                if to_daemon.write_all(&buf[..n]).await.is_err() {
                    return;
                }
            }
        };
        let down = async {
            let mut stdout = tokio::io::stdout();
            let mut buf = vec![0u8; 64 * 1024];
            while let Ok(n @ 1..) = from_daemon.read(&mut buf).await {
                // Flushed per chunk: frames must not wait in a buffer.
                if stdout.write_all(&buf[..n]).await.is_err() || stdout.flush().await.is_err() {
                    return;
                }
            }
        };
        tokio::select! {
            () = up => {}
            () = down => {}
        }
    });
    std::process::exit(0);
}

fn connect_or_start<S>(mut connect: impl FnMut(&Path) -> io::Result<S>) -> io::Result<S> {
    let paths = Paths::from_env()?;
    paths.check_socket_len()?;
    paths.create()?;
    if let Ok(s) = connect(&paths.socket) {
        return Ok(s);
    }
    // One starter at a time per user: concurrent first connects and
    // handovers end on one daemon (spec 009 FR-010).
    let start_lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(paths.root.join("run").join("start.lock"))?;
    start_lock.lock()?;
    if let Ok(s) = connect(&paths.socket) {
        return Ok(s);
    }
    #[cfg(unix)]
    let handed = try_handover(&paths);
    #[cfg(not(unix))]
    let handed = false;
    if !handed {
        start_daemon()?;
    }
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match connect(&paths.socket) {
            Ok(s) => return Ok(s),
            Err(e) if Instant::now() >= deadline => {
                let hint = if cfg!(windows) {
                    "if Windows Security quarantined divider.exe, restore it and allow it"
                } else {
                    "a home directory on a network filesystem may not support flock"
                };
                return Err(io::Error::other(format!(
                    "the daemon did not start within {}s ({e}); see {} on the host ({hint})",
                    START_TIMEOUT.as_secs(),
                    paths.log.display()
                )));
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Asks a running daemon of another, not newer build to hand its sessions
/// to this build (spec 009 contracts/handover.md steps 3–4); `true` once
/// one agreed (it is executing this build now).
#[cfg(unix)]
fn try_handover(paths: &Paths) -> bool {
    use crate::handover::may_hand_over;
    use crate::paths::valid_instance;
    if !valid_instance(&paths.instance) {
        return false; // a development build is not installed
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    crate::daemon::other_daemons(paths)
        .iter()
        .filter(|name| !name.ends_with("-admin") && may_hand_over(name, &paths.instance))
        .any(|name| ask_handover(paths, name, &exe).is_ok())
}

#[cfg(unix)]
fn ask_handover(paths: &Paths, name: &str, exe: &Path) -> Result<(), String> {
    use divider_proto::rpc::{HandoverParams, HelloParams, HelloResult, capability, method};
    let endpoint = paths.endpoint_of(name);
    // The old daemon freezes, writes and checks its state before it answers.
    let mut s = crate::ipc::connect_blocking(&endpoint, Some(Duration::from_secs(30)))
        .map_err(|e| e.to_string())?;
    let hello = HelloParams {
        protocol: divider_proto::PROTOCOL_VERSION,
        client_version: divider_proto::VERSION.into(),
        capabilities: vec![capability::HANDOVER.into()],
    };
    let info: HelloResult =
        serde_json::from_value(crate::ipc::call(&mut s, 1, method::HELLO, hello)?)
            .map_err(|e| e.to_string())?;
    if !info.has(capability::HANDOVER) {
        return Err(format!("daemon {name} cannot hand over"));
    }
    let p = HandoverParams {
        exe: exe.to_string_lossy().into_owned(),
        instance: paths.instance.clone(),
        capabilities: crate::server::CAPABILITIES
            .iter()
            .map(|c| (*c).to_owned())
            .collect(),
    };
    crate::ipc::call(&mut s, 2, method::DAEMON_HANDOVER, p).map(drop)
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
    // `divider daemon` detaches the daemon and exits; wait for that.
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
