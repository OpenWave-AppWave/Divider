//! Running the system `ssh` (one long-lived process per host connection),
//! and the stderr tail every transport keeps for its error messages.

use std::collections::VecDeque;
use std::process::Stdio;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

use crate::askpass::{ADDR_ENV, Askpass, TOKEN_ENV};
use crate::{ConnectOptions, Error};

const STDERR_LINES: usize = 20;

/// The last lines `ssh` wrote to stderr, for error messages.
#[derive(Clone, Default)]
pub(crate) struct StderrTail(Arc<Mutex<VecDeque<String>>>);

impl StderrTail {
    pub fn text(&self) -> String {
        let lines = self.0.lock().expect("stderr");
        lines.iter().cloned().collect::<Vec<_>>().join("\n")
    }

    /// Keeps the last lines of `child`'s piped stderr. Bytes are decoded
    /// leniently (NULs of UTF-16 text dropped), so no line stops the reader.
    pub fn capture(child: &mut Child) -> StderrTail {
        let tail = StderrTail::default();
        let Some(stderr) = child.stderr.take() else {
            return tail;
        };
        let lines = tail.clone();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stderr);
            let mut line = Vec::new();
            while matches!(reader.read_until(b'\n', &mut line).await, Ok(n) if n > 0) {
                let text = String::from_utf8_lossy(&line).replace('\0', "");
                line.clear();
                let text = text.trim_end();
                if text.is_empty() {
                    continue;
                }
                let mut q = lines.0.lock().expect("stderr");
                if q.len() == STDERR_LINES {
                    q.pop_front();
                }
                q.push_back(text.to_owned());
            }
        });
        tail
    }
}

/// Runs `ssh … -- <host> <remote…>`: `sh -s` for the POSIX bootstrap, or
/// the Windows bootstrap's PowerShell command line.
pub(crate) fn spawn(
    opts: &ConnectOptions,
    askpass: &Askpass,
    remote: &[String],
) -> Result<(Child, StderrTail), Error> {
    let askpass_program = match &opts.askpass_program {
        Some(p) => p.clone(),
        None => std::env::current_exe()?,
    };
    let mut cmd = Command::new(&opts.ssh_program);
    cmd.arg("-T")
        .args([
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=3",
        ])
        .args(["-o", "ConnectTimeout=20"])
        .args(&opts.ssh_args)
        .arg("--")
        .arg(&opts.host)
        .args(remote)
        .env("SSH_ASKPASS", askpass_program)
        .env("SSH_ASKPASS_REQUIRE", "force")
        .env(ADDR_ENV, askpass.addr.to_string())
        .env(TOKEN_ENV, &askpass.token)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: no console flashes from the GUI
    let mut child = cmd
        .spawn()
        .map_err(|e| Error::Ssh(format!("cannot run {}: {e}", opts.ssh_program.display())))?;
    let tail = StderrTail::capture(&mut child);
    Ok((child, tail))
}
