//! macOS: the `listeners` crate (libproc) every 2 s while watched
//! (research R3); the ephemeral range from `sysctl`. Owners through
//! `attribution::macos` (leader, parent chain; no environment marker).

use std::io;
use std::time::Duration;

use super::{Socket, Source, identity};
use crate::ports::Listener;
use crate::ports::attribution::{self, Ctx, short};

pub struct Mac {
    ephemeral: (u16, u16),
}

impl Mac {
    pub fn detect() -> Mac {
        let first = sysctl_u16(c"net.inet.ip.portrange.first");
        let last = sysctl_u16(c"net.inet.ip.portrange.last");
        let ephemeral = match (first, last) {
            (Some(a), Some(b)) if a <= b => (a, b),
            _ => (49152, 65535),
        };
        Mac { ephemeral }
    }
}

fn sysctl_u16(name: &std::ffi::CStr) -> Option<u16> {
    let mut value: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    // SAFETY: a NUL-terminated name and a writable int of `size` bytes.
    let r = unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            (&mut value as *mut libc::c_int).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    (r == 0).then(|| u16::try_from(value).ok()).flatten()
}

impl Source for Mac {
    fn interval(&self) -> Duration {
        Duration::from_secs(2)
    }

    fn ephemeral(&self) -> (u16, u16) {
        self.ephemeral
    }

    fn scan(&mut self) -> io::Result<Vec<Socket>> {
        let all = listeners::get_all().map_err(|e| io::Error::other(e.to_string()))?;
        Ok(all
            .into_iter()
            .filter(|l| {
                l.protocol == listeners::Protocol::TCP && l.state == listeners::SocketState::Listen
            })
            .map(|l| Socket {
                address: l.socket.ip(),
                port: l.socket.port(),
                uid: None,
                id: identity(l.process.pid, l.socket.ip(), l.socket.port()),
                pid: Some(l.process.pid),
                process: Some(short(&l.process.name)),
            })
            .collect())
    }

    fn attribute(&mut self, new: &mut [Listener], ctx: &Ctx) {
        attribution::macos(new, ctx);
    }
}
