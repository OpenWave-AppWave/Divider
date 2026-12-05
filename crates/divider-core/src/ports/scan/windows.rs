//! Windows: `GetExtendedTcpTable(TCP_TABLE_OWNER_PID_LISTENER)` for IPv4
//! and IPv6 every second while watched (research R4); owners through the
//! sessions' job objects, then the Toolhelp parent chain with a creation
//! time check. The row decoders are plain byte parsing (tested anywhere).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use super::{Socket, identity};

/// Size of `MIB_TCPROW_OWNER_PID`.
const ROW4: usize = 24;
/// Size of `MIB_TCP6ROW_OWNER_PID`.
const ROW6: usize = 56;
/// `MIB_TCP_STATE_LISTEN`.
const LISTEN: u32 = 2;

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// A port stored in network byte order in the low 16 bits of a DWORD.
fn port_at(b: &[u8], at: usize) -> Option<u16> {
    let p = b.get(at..at + 2)?;
    Some(u16::from_be_bytes([p[0], p[1]]))
}

fn socket(address: IpAddr, port: u16, pid: u32) -> Socket {
    Socket {
        address,
        port,
        uid: None,
        id: identity(pid, address, port),
        pid: Some(pid),
        process: None,
    }
}

/// Rows of a `MIB_TCPTABLE_OWNER_PID` buffer.
pub fn decode_v4(buf: &[u8]) -> Vec<Socket> {
    let n = u32_at(buf, 0).unwrap_or(0) as usize;
    (0..n)
        .map_while(|i| {
            let r = buf.get(4 + i * ROW4..4 + (i + 1) * ROW4)?;
            Some((u32_at(r, 0)?, r, u32_at(r, 20)?))
        })
        .filter(|(state, _, _)| *state == LISTEN)
        .filter_map(|(_, r, pid)| {
            let a = Ipv4Addr::new(r[4], r[5], r[6], r[7]);
            Some(socket(IpAddr::V4(a), port_at(r, 8)?, pid))
        })
        .collect()
}

/// Rows of a `MIB_TCP6TABLE_OWNER_PID` buffer.
pub fn decode_v6(buf: &[u8]) -> Vec<Socket> {
    let n = u32_at(buf, 0).unwrap_or(0) as usize;
    (0..n)
        .map_while(|i| buf.get(4 + i * ROW6..4 + (i + 1) * ROW6))
        .filter_map(|r| {
            if u32_at(r, 48)? != LISTEN {
                return None;
            }
            let bytes: [u8; 16] = r[0..16].try_into().ok()?;
            let a = Ipv6Addr::from(bytes);
            let a = a.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(a));
            Some(socket(a, port_at(r, 20)?, u32_at(r, 52)?))
        })
        .collect()
}

#[cfg(windows)]
pub use imp::Win;

#[cfg(windows)]
mod imp {
    use std::collections::HashMap;
    use std::io;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{
        ERROR_INSUFFICIENT_BUFFER, FILETIME, INVALID_HANDLE_VALUE, NO_ERROR,
    };
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, TCP_TABLE_OWNER_PID_LISTENER,
    };
    use windows_sys::Win32::Networking::WinSock::{AF_INET, AF_INET6};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::JobObjects::IsProcessInJob;
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };

    use crate::ports::attribution::{Ctx, short};
    use crate::ports::scan::{Socket, Source};
    use crate::ports::{Listener, Owner};

    pub struct Win;

    impl Win {
        pub fn new() -> Win {
            Win
        }
    }

    fn table(family: u32) -> io::Result<Vec<u8>> {
        let mut size: u32 = 16 * 1024;
        for _ in 0..8 {
            let mut buf = vec![0u8; size as usize];
            // SAFETY: `buf` holds `size` writable bytes; the call writes at
            // most that and updates `size` when it needs more.
            let r = unsafe {
                GetExtendedTcpTable(
                    buf.as_mut_ptr().cast(),
                    &mut size,
                    0,
                    family,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                )
            };
            match r {
                NO_ERROR => {
                    buf.truncate(size as usize);
                    return Ok(buf);
                }
                ERROR_INSUFFICIENT_BUFFER => size = size.max(buf.len() as u32 * 2),
                e => return Err(io::Error::from_raw_os_error(e as i32)),
            }
        }
        Err(io::Error::other("the TCP table keeps growing"))
    }

    impl Source for Win {
        fn interval(&self) -> Duration {
            Duration::from_secs(1)
        }

        fn ephemeral(&self) -> (u16, u16) {
            (49152, 65535)
        }

        fn scan(&mut self) -> io::Result<Vec<Socket>> {
            let mut out = super::decode_v4(&table(AF_INET as u32)?);
            // No IPv6 stack: an error for that family only.
            if let Ok(t) = table(AF_INET6 as u32) {
                out.extend(super::decode_v6(&t));
            }
            Ok(out)
        }

        fn attribute(&mut self, new: &mut [Listener], ctx: &Ctx) {
            let own = std::process::id();
            let mut parents: Option<HashMap<u32, u32>> = None;
            for l in new.iter_mut() {
                let Some(pid) = l.pid.filter(|p| *p > 4) else {
                    l.owner = Owner::Foreign;
                    continue;
                };
                if pid == own {
                    l.owner = Owner::Daemon;
                    continue;
                }
                let Some(process) = open(pid) else {
                    l.owner = Owner::Foreign;
                    continue;
                };
                l.process = image_stem(&process);
                let in_job = ctx.jobs.iter().find(|(_, job)| {
                    let mut result = 0;
                    // SAFETY: both handles are open; `result` is writable.
                    unsafe {
                        IsProcessInJob(process.as_raw_handle().cast(), job.raw(), &mut result) != 0
                            && result != 0
                    }
                });
                if let Some((s, _)) = in_job {
                    l.owner = Owner::Session(*s);
                    continue;
                }
                let parents = parents.get_or_insert_with(process_parents);
                l.owner = chain(pid, parents, ctx).map_or(Owner::Outside, Owner::Session);
            }
        }
    }

    fn open(pid: u32) -> Option<OwnedHandle> {
        // SAFETY: OpenProcess returns a new handle or null.
        let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        // SAFETY: a fresh handle we own.
        (!raw.is_null()).then(|| unsafe { OwnedHandle::from_raw_handle(raw.cast()) })
    }

    fn created(pid: u32) -> Option<u64> {
        let p = open(pid)?;
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut c, mut e, mut k, mut u) = (zero, zero, zero, zero);
        // SAFETY: an open handle and four writable FILETIMEs.
        let ok =
            unsafe { GetProcessTimes(p.as_raw_handle().cast(), &mut c, &mut e, &mut k, &mut u) };
        (ok != 0).then(|| (c.dwHighDateTime as u64) << 32 | c.dwLowDateTime as u64)
    }

    /// Session by parent chain: an ancestor must have started before its
    /// child (reused pids do not match).
    fn chain(pid: u32, parents: &HashMap<u32, u32>, ctx: &Ctx) -> Option<u64> {
        let programs: HashMap<u32, u64> = ctx
            .sessions
            .iter()
            .filter_map(|(id, p)| Some(((*p)?, *id)))
            .collect();
        let mut cur = pid;
        let mut born = created(pid)?;
        for _ in 0..256 {
            let parent = *parents.get(&cur)?;
            if parent <= 4 || parent == cur {
                return None;
            }
            let parent_born = created(parent)?;
            if parent_born > born {
                return None;
            }
            if let Some(s) = programs.get(&parent) {
                return Some(*s);
            }
            cur = parent;
            born = parent_born;
        }
        None
    }

    fn process_parents() -> HashMap<u32, u32> {
        let mut out = HashMap::new();
        // SAFETY: a snapshot handle or INVALID_HANDLE_VALUE.
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        // SAFETY: a fresh handle we own.
        let snap = unsafe { OwnedHandle::from_raw_handle(snap.cast()) };
        // SAFETY: plain data; dwSize is set before use.
        let mut e: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        // SAFETY: an open snapshot and a sized entry.
        let mut ok = unsafe { Process32FirstW(snap.as_raw_handle().cast(), &mut e) };
        while ok != 0 {
            out.insert(e.th32ProcessID, e.th32ParentProcessID);
            // SAFETY: as above.
            ok = unsafe { Process32NextW(snap.as_raw_handle().cast(), &mut e) };
        }
        out
    }

    fn image_stem(process: &OwnedHandle) -> Option<String> {
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        // SAFETY: an open handle and a writable buffer of `len` units.
        let ok = unsafe {
            QueryFullProcessImageNameW(
                process.as_raw_handle().cast(),
                PROCESS_NAME_WIN32,
                buf.as_mut_ptr(),
                &mut len,
            )
        };
        if ok == 0 {
            return None;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        let stem = std::path::Path::new(&path)
            .file_stem()?
            .to_string_lossy()
            .into_owned();
        Some(short(&stem))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_decode_with_network_order_ports() {
        let mut v4 = 2u32.to_le_bytes().to_vec();
        // LISTEN 127.0.0.1:5173 pid 40
        v4.extend(LISTEN.to_le_bytes());
        v4.extend([127, 0, 0, 1]);
        v4.extend([0x14, 0x35, 0, 0]);
        v4.extend([0; 8]);
        v4.extend(40u32.to_le_bytes());
        // ESTABLISHED: skipped
        v4.extend(5u32.to_le_bytes());
        v4.extend([0; 16]);
        v4.extend(41u32.to_le_bytes());
        let got = decode_v4(&v4);
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].address.to_string(), got[0].port, got[0].pid),
            ("127.0.0.1".into(), 5173, Some(40))
        );
        assert_eq!(got[0].id, identity(40, got[0].address, 5173));
        // A truncated buffer yields what is whole.
        assert_eq!(decode_v4(&v4[..30]).len(), 1);
        assert_eq!(decode_v4(&v4[..20]).len(), 0);

        let mut v6 = 1u32.to_le_bytes().to_vec();
        let mut addr = [0u8; 16];
        addr[15] = 1;
        v6.extend(addr);
        v6.extend(0u32.to_le_bytes());
        v6.extend([0x0b, 0xb8, 0, 0]);
        v6.extend([0u8; 24]);
        v6.extend(LISTEN.to_le_bytes());
        v6.extend(7u32.to_le_bytes());
        let got = decode_v6(&v6);
        assert_eq!(
            (got[0].address.to_string(), got[0].port, got[0].pid),
            ("::1".into(), 3000, Some(7))
        );
    }
}
