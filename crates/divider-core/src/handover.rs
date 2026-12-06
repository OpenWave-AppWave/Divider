//! Session handover between daemon builds (spec 009, Unix;
//! contracts/handover.md). The old daemon freezes its sessions, writes
//! their state into an anonymous memory file, lets the new build check it,
//! then re-executes itself as the new build: programs stay its children,
//! PTY masters, endpoints and locks pass by inheritance.

use std::ffi::CString;
use std::fs::File;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use divider_proto::rpc::{HandoverParams, RpcError, capability, code};
use serde::{Deserialize, Serialize};

use crate::paths::{valid_instance, version_of};
use crate::ring::RING_BYTES;
use crate::server::{Daemon, Phase, answer};
use crate::session::{Cmd, Frozen, Handed, Saved, pty};
use crate::{Outbox, log, vt};

const MAGIC: &[u8] = b"DIVIDER-HANDOVER\n";
/// State format this build writes and reads.
pub const FORMAT: u32 = 1;
/// Largest terminal snapshot accepted (10,000+ lines of wide history).
const MAX_SNAPSHOT: usize = 64 * 1024 * 1024;
/// Every session must freeze within this time.
const FREEZE_TIMEOUT: Duration = Duration::from_secs(5);
/// The new build's check must finish within this time.
const CHECK_TIMEOUT: Duration = Duration::from_secs(10);
/// Connections get this long to write what is queued.
const DRAIN_TIMEOUT: Duration = Duration::from_millis(1500);

/// The header of the state file (data-model.md "Handover state"). Later
/// specs add fields with `#[serde(default)]`.
#[derive(Debug, Serialize, Deserialize)]
pub struct Header {
    pub format: u32,
    pub from: String,
    pub lineage: String,
    pub next_session: u64,
    pub lost_sessions: u32,
    pub umask: Option<u32>,
    pub endpoints: Vec<Endpoint>,
    pub sessions: Vec<Handed>,
    /// Keys, CA, proxies and tunnels (spec 010 contracts/handover.md).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vault: Option<crate::vault::Handed>,
    /// Host link ids and cross-host helpers (spec 011 data-model.md).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosts: Option<crate::hostlink::Handed>,
    /// Listener table, URL hints, announcements (spec 018 data-model.md).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ports: Option<crate::ports::Handed>,
    /// Held write-back tokens (spec 020 contracts/handover.md).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tasks: Option<crate::task::handover::Handed>,
}

/// An endpoint and lock the new daemon keeps serving and holding.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Endpoint {
    pub instance: String,
    pub listener: Option<RawFd>,
    pub lock: Option<RawFd>,
}

impl Header {
    /// Every descriptor the new daemon inherits.
    pub fn fds(&self) -> Vec<RawFd> {
        let masters = self.sessions.iter().filter_map(|s| s.master_fd);
        let endpoints = self
            .endpoints
            .iter()
            .flat_map(|e| [e.listener, e.lock])
            .flatten();
        let vault = self
            .vault
            .iter()
            .flat_map(|v| v.fds())
            .map(|fd| fd as RawFd);
        masters.chain(endpoints).chain(vault).collect()
    }
}

/// The state file's bytes.
pub fn encode(header: &Header, saved: &[Saved]) -> Vec<u8> {
    let json = serde_json::to_vec(header).expect("header serializes");
    let size: usize = saved
        .iter()
        .map(|s| 16 + s.ring.len() + s.snapshot.len())
        .sum();
    let mut out = Vec::with_capacity(MAGIC.len() + 8 + json.len() + size);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT.to_be_bytes());
    out.extend_from_slice(&(json.len() as u32).to_be_bytes());
    out.extend_from_slice(&json);
    for s in saved {
        for part in [&s.ring, &s.snapshot] {
            out.extend_from_slice(&(part.len() as u64).to_be_bytes());
            out.extend_from_slice(part);
        }
    }
    out
}

/// Parses a state file; anything malformed is an error.
pub fn decode(bytes: &[u8]) -> io::Result<(Header, Vec<Saved>)> {
    let bad = |what: &str| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("handover state: {what}"),
        )
    };
    let mut rest = bytes
        .strip_prefix(MAGIC)
        .ok_or_else(|| bad("not a handover state"))?;
    let mut take = |n: usize| -> io::Result<&[u8]> {
        if rest.len() < n {
            return Err(bad("truncated"));
        }
        let (head, tail) = rest.split_at(n);
        rest = tail;
        Ok(head)
    };
    let format = u32::from_be_bytes(take(4)?.try_into().expect("4"));
    if format != FORMAT {
        return Err(bad(&format!("format {format}, this build reads {FORMAT}")));
    }
    let len = u32::from_be_bytes(take(4)?.try_into().expect("4")) as usize;
    let header: Header =
        serde_json::from_slice(take(len)?).map_err(|e| bad(&format!("header: {e}")))?;
    if header.format != FORMAT {
        return Err(bad("header format"));
    }
    let mut saved = Vec::with_capacity(header.sessions.len());
    for _ in &header.sessions {
        let mut part = |limit: usize| -> io::Result<Vec<u8>> {
            let n = u64::from_be_bytes(take(8)?.try_into().expect("8"));
            if n > limit as u64 {
                return Err(bad("section too large"));
            }
            Ok(take(n as usize)?.to_vec())
        };
        let ring = part(RING_BYTES)?;
        let snapshot = part(MAX_SNAPSHOT)?;
        saved.push(Saved { ring, snapshot });
    }
    if !rest.is_empty() {
        return Err(bad("trailing bytes"));
    }
    Ok((header, saved))
}

/// An anonymous memory file holding `bytes` (Linux `memfd_create`, macOS
/// `shm_open` unlinked at once): nothing reaches the disk.
pub fn write_memory(bytes: &[u8]) -> io::Result<OwnedFd> {
    #[cfg(target_os = "linux")]
    // SAFETY: a C string literal; returns a new descriptor or -1.
    let fd = unsafe { libc::memfd_create(c"divider-handover".as_ptr(), libc::MFD_CLOEXEC) };
    #[cfg(not(target_os = "linux"))]
    let fd = {
        let name = CString::new(format!(
            "/divider-ho-{}-{}",
            std::process::id(),
            crate::now_ms() % 1_000_000
        ))
        .expect("no NUL");
        // SAFETY: valid C string; the object is unlinked right away.
        unsafe {
            let fd = libc::shm_open(
                name.as_ptr(),
                libc::O_RDWR | libc::O_CREAT | libc::O_EXCL,
                0o600 as libc::c_uint,
            );
            if fd >= 0 {
                libc::shm_unlink(name.as_ptr());
                pty::set_cloexec(fd, true)?;
            }
            fd
        }
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a fresh descriptor we own.
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: ftruncate sizes the object; the mapping covers exactly it.
    unsafe {
        if libc::ftruncate(fd.as_raw_fd(), bytes.len() as libc::off_t) != 0 {
            return Err(io::Error::last_os_error());
        }
        let map = libc::mmap(
            std::ptr::null_mut(),
            bytes.len(),
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            fd.as_raw_fd(),
            0,
        );
        if map == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), map.cast::<u8>(), bytes.len());
        libc::munmap(map, bytes.len());
    }
    Ok(fd)
}

/// The contents of a memory file written by [`write_memory`].
pub fn read_memory(fd: RawFd) -> io::Result<Vec<u8>> {
    // SAFETY: fstat fills the struct; the mapping covers the object's size.
    unsafe {
        let mut st: libc::stat = std::mem::zeroed();
        if libc::fstat(fd, &raw mut st) != 0 {
            return Err(io::Error::last_os_error());
        }
        let len = st.st_size as usize;
        if len == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "empty handover state",
            ));
        }
        let map = libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ,
            libc::MAP_SHARED,
            fd,
            0,
        );
        if map == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let out = std::slice::from_raw_parts(map.cast::<u8>(), len).to_vec();
        libc::munmap(map, len);
        Ok(out)
    }
}

/// `divider daemon --check-handover <fd>`: everything the new build will
/// do with the state, except taking the descriptors.
pub fn check(fd: RawFd) -> io::Result<()> {
    let mut bytes = read_memory(fd)?;
    let decoded = decode(&bytes);
    zeroize::Zeroize::zeroize(&mut bytes);
    let (header, saved) = decoded?;
    if let Some(v) = &header.vault {
        v.check(&header.lineage).map_err(io::Error::other)?;
    }
    if let Some(t) = &header.tasks {
        t.check().map_err(io::Error::other)?;
    }
    for (s, bytes) in header.sessions.iter().zip(&saved) {
        let mut term = vt::new_terminal(s.info.cols, s.info.rows)
            .map_err(|e| io::Error::other(format!("session {}: {e}", s.info.id)))?;
        term.vt_write(&bytes.snapshot);
        if s.ring_start + bytes.ring.len() as u64 != s.info.seq {
            return Err(io::Error::other(format!(
                "session {}: ring does not end at its output position",
                s.info.id
            )));
        }
    }
    Ok(())
}

/// A daemon of build `from` may hand over to build `to`: `to`'s version is
/// not older (equal versions may: development and test builds).
pub fn may_hand_over(from: &str, to: &str) -> bool {
    let version = |i: &str| i.rsplit_once('-').and_then(|(v, _)| version_of(v));
    match (version(from), version(to)) {
        (Some(a), Some(b)) => b >= a,
        _ => false,
    }
}

/// Whether `pid` is this process or one of its descendants (a session's
/// program or something it started).
fn descends_from_self(pid: u32) -> bool {
    let me = std::process::id();
    let mut cur = pid;
    for _ in 0..256 {
        if cur == me {
            return true;
        }
        match parent_of(cur) {
            Some(p) if p > 1 && p != cur => cur = p,
            _ => return false,
        }
    }
    false
}

#[cfg(target_os = "linux")]
fn parent_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after = &stat[stat.rfind(')')? + 2..];
    after.split(' ').nth(1)?.parse().ok()
}

#[cfg(target_os = "macos")]
fn parent_of(pid: u32) -> Option<u32> {
    // SAFETY: an all-zero `proc_bsdinfo` is a valid value.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: `info` is a properly sized, writable `proc_bsdinfo`.
    let n = unsafe {
        libc::proc_pidinfo(
            pid as libc::c_int,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        )
    };
    (n == size).then_some(info.pbi_ppid)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn parent_of(_pid: u32) -> Option<u32> {
    None
}

impl Daemon {
    /// `daemon.handover`: validates, then hands over on a thread of its
    /// own; the answer comes from there.
    pub(crate) fn handover(
        self: &Arc<Self>,
        out: &Outbox,
        id: u64,
        p: HandoverParams,
        peer: Option<u32>,
    ) -> Result<(), RpcError> {
        let refuse = |m: String| Err(RpcError::new(code::HANDOVER_REFUSED, m));
        if p.instance == self.paths.instance || !valid_instance(&p.instance) {
            return refuse(format!("{:?} is not another installed build", p.instance));
        }
        if !may_hand_over(&self.paths.instance, &p.instance) {
            return refuse(format!(
                "{} is older than {}",
                p.instance, self.paths.instance
            ));
        }
        let exe = match target_exe(&self.paths.root, &p.instance, Path::new(&p.exe)) {
            Ok(exe) => exe,
            Err(e) => return refuse(e),
        };
        if self.vault.has_live() && !p.capabilities.iter().any(|c| c == capability::VAULT) {
            self.vault
                .audit_veto(format!("build {} cannot take keys", p.instance));
            return refuse(format!(
                "keys are in use and build {} cannot take them",
                p.instance
            ));
        }
        // A program in a session could plant a build and ask for the keys
        // to be handed to it: while keys are live, only a caller outside
        // this daemon's process tree may trigger a handover.
        if self.vault.has_live() && peer.is_none_or(descends_from_self) {
            self.vault
                .audit_veto("asked for from inside a session".into());
            return refuse(
                "keys are in use; a handover cannot be asked for from inside a session".into(),
            );
        }
        if self.handing_over.swap(true, Ordering::AcqRel) {
            return refuse("a handover is in progress".into());
        }
        let daemon = self.clone();
        let out = out.clone();
        let rt = tokio::runtime::Handle::current();
        std::thread::Builder::new()
            .name("handover".into())
            .spawn(move || {
                if let Err(e) = daemon.hand_over(&rt, &out, id, &exe, &p.instance) {
                    log!("handover to {} failed: {e}", p.instance);
                    answer(&out, id, Err(RpcError::new(code::HANDOVER_REFUSED, e)));
                }
                daemon.handing_over.store(false, Ordering::Release);
            })
            .map_err(|e| RpcError::new(code::INTERNAL, e.to_string()))?;
        Ok(())
    }

    /// Prepare (all-or-nothing), commit, exec. `Err` before the commit
    /// leaves everything as it was.
    #[allow(clippy::unnecessary_cast)] // `mode_t` is u16 on macOS
    fn hand_over(
        self: &Arc<Self>,
        rt: &tokio::runtime::Handle,
        out: &Outbox,
        id: u64,
        exe: &Path,
        target: &str,
    ) -> Result<(), String> {
        let started = Instant::now();
        log!("handing over to {target} (start {})", crate::now_ms());
        self.phase.send_replace(Phase::Paused);
        let resume = |d: &Arc<Daemon>| {
            d.vault.resume();
            d.changes.thaw();
            d.tasks.thaw();
            d.thaw_all();
            d.phase.send_replace(Phase::Running);
        };
        // Key proxies pause first: tunnels park, inspected requests get 2 s.
        if let Err(e) = rt.block_on(self.vault.drain()) {
            resume(self);
            return Err(e);
        }
        // Checkpoints and restores: running ones get 2 s, none starts
        // (spec 017 research R18; B captures missed edges late).
        rt.block_on(self.changes.quiesce());
        // Tasks (spec 020): the worker stops, creations finish.
        if let Err(e) = rt.block_on(self.tasks.prepare()) {
            resume(self);
            return Err(e);
        }
        let frozen = match self.freeze_all() {
            Ok(f) => f,
            Err(e) => {
                resume(self);
                return Err(e);
            }
        };
        // A prompt paste that completed during the freeze is recorded now.
        self.tasks.flush();
        let (handed, saved): (Vec<Handed>, Vec<Saved>) = frozen.into_iter().unzip();
        let header = Header {
            format: FORMAT,
            from: self.paths.instance.clone(),
            lineage: self.lineage.clone(),
            next_session: self.next_session.load(Ordering::Relaxed),
            lost_sessions: self.lost_sessions,
            umask: crate::session::SESSION_UMASK.get().map(|m| *m as u32),
            endpoints: self.endpoint_list(),
            sessions: handed,
            vault: self.vault.handed(),
            hosts: self.links.handed(),
            ports: Some(self.ports.handed()),
            tasks: self.tasks.handed(),
        };
        let fds = header.fds();
        let count = header.sessions.len();
        let mut bytes = encode(&header, &saved);
        drop(header);
        let memory = write_memory(&bytes);
        zeroize::Zeroize::zeroize(&mut bytes);
        let memory = match memory {
            Ok(m) => m,
            Err(e) => {
                resume(self);
                return Err(format!("state: {e}"));
            }
        };
        drop(saved);
        if let Err(e) = run_check(exe, memory.as_raw_fd()) {
            resume(self);
            return Err(e);
        }
        // Usage pointers for the new build (spec 014 research R11).
        self.usage.flush(std::time::Duration::from_secs(1));
        // Commit: the new build has read the state.
        answer(out, id, Ok(serde_json::json!({})));
        for s in self.sessions.lock().expect("sessions").values() {
            s.send(Cmd::Release);
        }
        self.status.unsubscribe_all();
        for (_, relay) in std::mem::take(&mut *self.relays.lock().expect("relays")) {
            relay.stop();
        }
        // Host links: their transports (`ssh`) end before the exec.
        self.links.stop_all();
        // Language servers stop at the point of no return (spec 016): B
        // inherits no server pipe and no unreaped child.
        rt.block_on(self.lsp.stop_all("handover"));
        // History (spec 019): the indexer commits, closes and releases
        // `index.lock`; B takes it again at resume (or another daemon does).
        self.history.release();
        self.phase.send_replace(Phase::Closing);
        rt.block_on(async {
            let deadline = tokio::time::Instant::now() + DRAIN_TIMEOUT;
            while self.live_conns.load(Ordering::Acquire) > 0 {
                let ended = self.conn_ended.notified();
                if tokio::time::timeout_at(deadline, ended).await.is_err() {
                    break;
                }
            }
        });
        let _ = std::fs::write(&self.paths.live, "0");
        let _ = std::fs::remove_file(&self.paths.pid);
        let inherit: Vec<RawFd> = fds.iter().copied().chain([memory.as_raw_fd()]).collect();
        for &fd in &inherit {
            let _ = pty::set_cloexec(fd, false);
        }
        log!(
            "{count} sessions frozen in {} ms; executing {}",
            started.elapsed().as_millis(),
            exe.display()
        );
        let e = exec(exe, memory.as_raw_fd());
        // Still here: the exec failed. Continue serving as before.
        log!("exec {} failed: {e}; continuing", exe.display());
        for &fd in &inherit {
            let _ = pty::set_cloexec(fd, true);
        }
        let _ = std::fs::write(&self.paths.pid, std::process::id().to_string());
        self.save_live(&self.sessions.lock().expect("sessions"));
        self.lsp.thaw();
        self.history.elect();
        resume(self);
        Ok(())
    }

    /// Freezes every session (and ends those being killed).
    fn freeze_all(&self) -> Result<Vec<(Handed, Saved)>, String> {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut waiting = 0;
        for s in self.sessions.lock().expect("sessions").values() {
            if s.try_send(Cmd::Freeze(tx.clone())) {
                waiting += 1;
            } else {
                return Err(format!("session {} has no owner", s.id));
            }
        }
        for s in self.dying.lock().expect("dying").drain(..) {
            if s.try_send(Cmd::Freeze(tx.clone())) {
                waiting += 1;
            }
        }
        let deadline = Instant::now() + FREEZE_TIMEOUT;
        let mut out = Vec::new();
        let mut failure = None;
        for _ in 0..waiting {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Ok(Frozen::Session(state, saved))) => out.push((*state, saved)),
                Ok(Ok(Frozen::Gone)) => {}
                Ok(Err(e)) => failure = Some(e),
                Err(_) => {
                    failure = Some("a session did not freeze in time".into());
                    break;
                }
            }
        }
        if let Some(e) = failure {
            return Err(e);
        }
        out.sort_by_key(|(s, _)| s.info.id);
        Ok(out)
    }

    fn thaw_all(&self) {
        for s in self.sessions.lock().expect("sessions").values() {
            s.send(Cmd::Thaw);
        }
    }

    /// Every endpoint served with the lock of its instance.
    fn endpoint_list(&self) -> Vec<Endpoint> {
        let listeners = self.endpoints.lock().expect("endpoints").clone();
        let locks: Vec<(String, RawFd)> = self
            .locks
            .lock()
            .expect("locks")
            .iter()
            .map(|(i, f)| (i.clone(), f.as_raw_fd()))
            .collect();
        let mut out: Vec<Endpoint> = listeners
            .iter()
            .map(|(instance, fd)| Endpoint {
                instance: instance.clone(),
                listener: Some(*fd),
                lock: locks.iter().find(|(i, _)| i == instance).map(|(_, f)| *f),
            })
            .collect();
        for (instance, fd) in locks {
            if !out.iter().any(|e| e.instance == instance) {
                out.push(Endpoint {
                    instance,
                    listener: None,
                    lock: Some(fd),
                });
            }
        }
        out
    }
}

/// The installed binary of `instance`, which `exe` must be.
fn target_exe(root: &Path, instance: &str, exe: &Path) -> Result<PathBuf, String> {
    let installed = root
        .join("bin")
        .join(instance)
        .join(format!("divider{}", std::env::consts::EXE_SUFFIX));
    let want = installed
        .canonicalize()
        .map_err(|e| format!("{}: {e}", installed.display()))?;
    let got = exe
        .canonicalize()
        .map_err(|e| format!("{}: {e}", exe.display()))?;
    if got != want {
        return Err(format!(
            "{} is not the installed build {instance}",
            exe.display()
        ));
    }
    let meta = std::fs::metadata(&want).map_err(|e| e.to_string())?;
    let executable = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0;
    if !meta.is_file() || !executable {
        return Err(format!("{} is not an executable file", want.display()));
    }
    Ok(want)
}

/// Runs `exe daemon --check-handover <fd>` and waits for it.
fn run_check(exe: &Path, fd: RawFd) -> Result<(), String> {
    pty::set_cloexec(fd, false).map_err(|e| e.to_string())?;
    let child = std::process::Command::new(exe)
        .args(["daemon", "--check-handover", &fd.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .spawn();
    let _ = pty::set_cloexec(fd, true);
    let mut child = child.map_err(|e| format!("cannot run {}: {e}", exe.display()))?;
    let deadline = Instant::now() + CHECK_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(s)) if s.success() => return Ok(()),
            Ok(Some(s)) => return Err(format!("the new build rejected the state ({s})")),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the new build did not check the state in time".into());
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// Replaces this process with `exe daemon --resume <fd>`; returns only on
/// failure.
fn exec(exe: &Path, fd: RawFd) -> io::Error {
    use std::os::unix::ffi::OsStrExt;
    let Ok(path) = CString::new(exe.as_os_str().as_bytes()) else {
        return io::Error::other("path has a NUL byte");
    };
    let args = [
        c"divider".to_owned(),
        c"daemon".to_owned(),
        c"--resume".to_owned(),
        CString::new(fd.to_string()).expect("digits"),
    ];
    let mut argv: Vec<*const libc::c_char> = args.iter().map(|a| a.as_ptr()).collect();
    argv.push(std::ptr::null());
    // SAFETY: NUL-terminated argv of valid C strings that outlive the call.
    unsafe { libc::execv(path.as_ptr(), argv.as_ptr()) };
    io::Error::last_os_error()
}

/// Opens descriptor `fd` inherited through a handover as a file.
pub fn inherited(fd: RawFd) -> File {
    // SAFETY: the handover passed this descriptor to this process alone.
    unsafe { File::from_raw_fd(fd) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn session_processes_descend_from_the_daemon() {
        assert!(descends_from_self(std::process::id()));
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .unwrap();
        assert!(descends_from_self(child.id()));
        let _ = child.kill();
        let _ = child.wait();
        assert!(!descends_from_self(std::os::unix::process::parent_id()));
        assert!(!descends_from_self(1));
    }

    #[test]
    fn instances_and_the_version_rule() {
        assert!(valid_instance("0.0.1-0123456789abcdef"));
        assert!(valid_instance("1.2.3-rc1-0123456789abcdef"));
        assert!(!valid_instance("0.0.1-dev"));
        assert!(!valid_instance("../x-0123456789abcdef"));
        assert!(!valid_instance("0.0.1-0123456789abcdeg"));
        let a = "0.0.1-0123456789abcdef";
        let b = "0.0.1-fedcba9876543210";
        assert!(may_hand_over(a, b) && may_hand_over(b, a), "equal versions");
        assert!(may_hand_over(
            "0.0.9-0123456789abcdef",
            "0.1.0-0123456789abcdef"
        ));
        assert!(!may_hand_over(
            "0.1.0-0123456789abcdef",
            "0.0.9-0123456789abcdef"
        ));
        assert!(may_hand_over(
            "0.9.0-0123456789abcdef",
            "0.10.0-0123456789abcdef"
        ));
        assert!(!may_hand_over("garbage", b));
    }

    #[test]
    fn memory_file_round_trip() {
        let bytes: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        let fd = write_memory(&bytes).unwrap();
        assert_eq!(read_memory(fd.as_raw_fd()).unwrap(), bytes);
    }

    #[test]
    fn malformed_states_are_rejected() {
        let header = Header {
            format: FORMAT,
            from: "0.0.1-0123456789abcdef".into(),
            lineage: "00".into(),
            next_session: 5,
            lost_sessions: 0,
            umask: Some(0o022),
            endpoints: vec![Endpoint {
                instance: "0.0.1-0123456789abcdef".into(),
                listener: Some(7),
                lock: Some(8),
            }],
            sessions: Vec::new(),
            vault: None,
            hosts: None,
            ports: None,
            tasks: None,
        };
        let good = encode(&header, &[]);
        let (back, saved) = decode(&good).unwrap();
        assert_eq!(back.next_session, 5);
        assert_eq!(back.fds(), vec![7, 8]);
        assert!(saved.is_empty());
        assert!(back.ports.is_none(), "an older build's header has no ports");
        // Spec 018: the ports table travels and comes back equal.
        let ports = crate::ports::Handed {
            listeners: Vec::new(),
            hints: vec![crate::ports::HandedHint {
                session: 3,
                hint: crate::ports::UrlHint {
                    port: 5173,
                    url: "http://localhost:5173/".into(),
                    at_ms: 9,
                },
            }],
            announced: Vec::new(),
        };
        let with = Header {
            ports: Some(ports.clone()),
            endpoints: Vec::new(),
            ..header
        };
        let (back, _) = decode(&encode(&with, &[])).unwrap();
        assert_eq!(back.ports, Some(ports));
        assert!(decode(&good[..good.len() - 1]).is_err(), "truncated");
        assert!(
            decode(&[good.as_slice(), b"x"].concat()).is_err(),
            "trailing"
        );
        assert!(decode(b"nonsense").is_err());
        let mut future = good.clone();
        future[MAGIC.len() + 3] = 9;
        assert!(decode(&future).is_err(), "unknown format");
    }
}
