//! Which session a listening process belongs to (spec 018
//! contracts/detection.md "Attribution"), computed once per new socket:
//! the session's program as session leader, the parent chain, and on Linux
//! the `DIVIDER_SESSION` + `DIVIDER_SOCKET` environment marker (research
//! R2); Windows asks the sessions' job objects (R4). Nothing read from
//! another process is kept beyond these facts (FR-028).

use std::collections::HashMap;
use std::path::PathBuf;

#[cfg(any(target_os = "linux", target_os = "macos"))]
use super::Listener;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use super::Owner;

/// What attribution needs to know about the daemon, taken per scan.
#[derive(Default, Clone)]
pub struct Ctx {
    /// Live sessions (own and relayed, by local id) → their program's pid.
    pub sessions: HashMap<u64, Option<u32>>,
    /// This daemon's endpoints (own and inherited at handovers).
    pub endpoints: Vec<PathBuf>,
    /// A relayed daemon's endpoint → its session ids (foreign → local).
    pub relays: Vec<(PathBuf, HashMap<u64, u64>)>,
    /// Sessions' job objects (Windows).
    #[cfg(windows)]
    pub jobs: Vec<(u64, std::sync::Arc<crate::session::terminator::job::Job>)>,
}

impl Ctx {
    /// The session whose program has pid `pid`.
    fn program(&self, pid: u32) -> Option<u64> {
        self.sessions
            .iter()
            .find(|(_, p)| **p == Some(pid))
            .map(|(id, _)| *id)
    }

    /// The session the marker names, when the socket path is one of ours
    /// or a relayed daemon's.
    pub fn marker(&self, session: &str, socket: &str) -> Option<u64> {
        let id: u64 = session.parse().ok()?;
        let socket = std::path::Path::new(socket);
        if self.endpoints.iter().any(|e| e == socket) {
            return self.sessions.contains_key(&id).then_some(id);
        }
        let (_, ids) = self.relays.iter().find(|(e, _)| e == socket)?;
        ids.get(&id)
            .copied()
            .filter(|l| self.sessions.contains_key(l))
    }

    /// Session of `pid` by leader, then parent chain (`parent` gives a
    /// process's parent).
    #[cfg_attr(windows, allow(dead_code))]
    fn by_tree(
        &self,
        pid: u32,
        sid: Option<u32>,
        parent: impl Fn(u32) -> Option<u32>,
    ) -> Option<u64> {
        if let Some(s) = sid.and_then(|s| self.program(s)) {
            return Some(s);
        }
        let mut cur = pid;
        for _ in 0..256 {
            if let Some(s) = self.program(cur) {
                return Some(s);
            }
            match parent(cur) {
                Some(p) if p > 1 && p != cur => cur = p,
                _ => return None,
            }
        }
        None
    }
}

/// Linux: owners of new sockets.
#[cfg(target_os = "linux")]
pub fn linux(new: &mut [Listener], ctx: &Ctx) {
    use std::collections::HashSet;
    // SAFETY: plain getters.
    let me = unsafe { libc::geteuid() };
    let mut wanted: HashSet<u64> = HashSet::new();
    for l in new.iter_mut() {
        if l.uid.is_some_and(|u| u != me) {
            l.owner = Owner::Foreign;
        } else {
            wanted.insert(l.id);
        }
    }
    if wanted.is_empty() {
        return;
    }
    // The daemon's own sockets first (spec 010 key proxies).
    let own = std::process::id();
    let mut found: HashMap<u64, u32> = HashMap::new();
    socket_inodes(own, &wanted, &mut found);
    if found.len() < wanted.len() {
        let mut pids: Vec<u32> = std::fs::read_dir("/proc")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.parse().ok())
            .filter(|p| *p != own)
            .collect();
        // Newest first: a new listener is most likely a new process.
        pids.sort_unstable_by(|a, b| b.cmp(a));
        for pid in pids {
            if found.len() >= wanted.len() {
                break;
            }
            socket_inodes(pid, &wanted, &mut found);
        }
    }
    for l in new.iter_mut().filter(|l| wanted.contains(&l.id)) {
        let Some(&pid) = found.get(&l.id) else {
            // Exited, or not ours to inspect.
            l.owner = Owner::Foreign;
            continue;
        };
        if pid == own {
            l.owner = Owner::Daemon;
            continue;
        }
        l.pid = Some(pid);
        l.process = std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .ok()
            .map(|s| short(s.trim_end()));
        // SAFETY: getsid on any pid is safe; -1 on error.
        let sid = unsafe { libc::getsid(pid as libc::pid_t) };
        let sid = u32::try_from(sid).ok();
        l.owner = match ctx.by_tree(pid, sid, parent_of) {
            Some(s) => Owner::Session(s),
            None => match marker_of(pid) {
                Some((session, socket)) => ctx
                    .marker(&session, &socket)
                    .map_or(Owner::Outside, Owner::Session),
                None => Owner::Outside,
            },
        };
    }
}

/// Inodes of `wanted` among `pid`'s descriptors.
#[cfg(target_os = "linux")]
fn socket_inodes(pid: u32, wanted: &std::collections::HashSet<u64>, found: &mut HashMap<u64, u32>) {
    let Ok(dir) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return;
    };
    for e in dir.flatten() {
        let Ok(link) = std::fs::read_link(e.path()) else {
            continue;
        };
        let Some(inode) = link
            .to_str()
            .and_then(|l| l.strip_prefix("socket:["))
            .and_then(|l| l.strip_suffix(']'))
            .and_then(|l| l.parse::<u64>().ok())
        else {
            continue;
        };
        if wanted.contains(&inode) {
            found.entry(inode).or_insert(pid);
        }
    }
}

#[cfg(target_os = "linux")]
fn parent_of(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_ppid(&stat)
}

/// Field 4 of `/proc/<pid>/stat`, after the last `)` (names may hold one).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_ppid(stat: &str) -> Option<u32> {
    let after = stat.get(stat.rfind(')')? + 2..)?;
    after.split(' ').nth(1)?.parse().ok()
}

/// `DIVIDER_SESSION` and `DIVIDER_SOCKET` from `pid`'s environment; the
/// buffer holding the rest is dropped (and zeroed) at once.
#[cfg(target_os = "linux")]
fn marker_of(pid: u32) -> Option<(String, String)> {
    let mut env = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    let found = parse_marker(&env);
    zeroize::Zeroize::zeroize(&mut env);
    found
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_marker(env: &[u8]) -> Option<(String, String)> {
    let mut session = None;
    let mut socket = None;
    for var in env.split(|b| *b == 0) {
        if let Some(v) = var.strip_prefix(b"DIVIDER_SESSION=") {
            session = std::str::from_utf8(v).ok().map(str::to_owned);
        } else if let Some(v) = var.strip_prefix(b"DIVIDER_SOCKET=") {
            socket = std::str::from_utf8(v).ok().map(str::to_owned);
        }
    }
    Some((session?, socket?))
}

/// A process name cut to 64 bytes.
pub fn short(name: &str) -> String {
    let mut n = name.to_owned();
    if n.len() > 64 {
        let mut cut = 64;
        while !n.is_char_boundary(cut) {
            cut -= 1;
        }
        n.truncate(cut);
    }
    n
}

/// macOS: owners of new sockets whose pid the scan reported.
#[cfg(target_os = "macos")]
pub fn macos(new: &mut [Listener], ctx: &Ctx) {
    // SAFETY: plain getter.
    let me = unsafe { libc::geteuid() };
    let own = std::process::id();
    for l in new.iter_mut() {
        let Some(pid) = l.pid else {
            l.owner = Owner::Foreign;
            continue;
        };
        if pid == own {
            l.owner = Owner::Daemon;
            continue;
        }
        let Some((uid, _)) = bsdinfo(pid) else {
            l.owner = Owner::Foreign;
            continue;
        };
        if uid != me {
            l.owner = Owner::Foreign;
            continue;
        }
        // SAFETY: getsid on any pid is safe; -1 on error.
        let sid = u32::try_from(unsafe { libc::getsid(pid as libc::pid_t) }).ok();
        l.owner = ctx
            .by_tree(pid, sid, |p| bsdinfo(p).map(|(_, ppid)| ppid))
            .map_or(Owner::Outside, Owner::Session);
    }
}

/// (uid, ppid) of a process.
#[cfg(target_os = "macos")]
fn bsdinfo(pid: u32) -> Option<(u32, u32)> {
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
    (n == size).then_some((info.pbi_uid, info.pbi_ppid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_and_environ_parsing() {
        assert_eq!(parse_ppid("41 (we) ird) S 7 41 41 0"), Some(7));
        assert_eq!(parse_ppid("garbage"), None);
        let env = b"PATH=/bin\0DIVIDER_SESSION=4\0SECRET=x\0DIVIDER_SOCKET=/run/d.sock\0";
        assert_eq!(parse_marker(env), Some(("4".into(), "/run/d.sock".into())));
        assert_eq!(parse_marker(b"DIVIDER_SESSION=4\0"), None);
    }

    #[test]
    fn marker_rules() {
        // Windows adds `jobs`, so the update is needed there.
        #[allow(clippy::needless_update)]
        let ctx = Ctx {
            sessions: HashMap::from([(1, Some(10)), (9, None)]),
            endpoints: vec!["/run/own.sock".into()],
            relays: vec![("/run/old.sock".into(), HashMap::from([(3, 9), (4, 77)]))],
            ..Ctx::default()
        };
        assert_eq!(ctx.marker("1", "/run/own.sock"), Some(1));
        assert_eq!(ctx.marker("2", "/run/own.sock"), None, "gone session");
        assert_eq!(ctx.marker("3", "/run/old.sock"), Some(9), "relayed");
        assert_eq!(
            ctx.marker("4", "/run/old.sock"),
            None,
            "relayed, not listed"
        );
        assert_eq!(ctx.marker("1", "/run/other.sock"), None);
        assert_eq!(ctx.marker("x", "/run/own.sock"), None);
        // Leader, then parent chain.
        let parents = HashMap::from([(30, 20), (20, 10), (50, 1)]);
        let parent = |p: u32| parents.get(&p).copied();
        assert_eq!(ctx.by_tree(30, Some(99), parent), Some(1));
        assert_eq!(ctx.by_tree(30, Some(10), |_| None), Some(1));
        assert_eq!(ctx.by_tree(50, None, parent), None);
    }
}
