//! Linux: LISTEN sockets every second while watched (research R1), from
//! `sock_diag` netlink (the kernel walks only its listening table), else
//! from `/proc/net/tcp{,6}` (state `0A`); owners of new sockets in
//! `attribution`.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use super::{Socket, Source};
use crate::log;
use crate::ports::Listener;
use crate::ports::attribution::{self, Ctx};

pub struct Linux {
    ephemeral: (u16, u16),
    /// `sock_diag` works here (cleared at its first failure).
    netlink: bool,
}

impl Linux {
    pub fn detect() -> Linux {
        let ephemeral = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
            .ok()
            .and_then(|s| parse_range(&s))
            .unwrap_or((32768, 60999));
        Linux {
            ephemeral,
            netlink: true,
        }
    }
}

impl Source for Linux {
    fn interval(&self) -> Duration {
        Duration::from_secs(1)
    }

    fn ephemeral(&self) -> (u16, u16) {
        self.ephemeral
    }

    fn scan(&mut self) -> io::Result<Vec<Socket>> {
        if self.netlink {
            match diag::listeners() {
                Ok(v) => return Ok(v),
                Err(e) => {
                    log!("ports: sock_diag unavailable ({e}); reading /proc/net/tcp");
                    self.netlink = false;
                }
            }
        }
        let mut out = parse_table(&std::fs::read_to_string("/proc/net/tcp")?, false);
        // No IPv6 in the kernel: the file is absent.
        match std::fs::read_to_string("/proc/net/tcp6") {
            Ok(text) => out.extend(parse_table(&text, true)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        Ok(out)
    }

    fn attribute(&mut self, new: &mut [Listener], ctx: &Ctx) {
        attribution::linux(new, ctx);
    }
}

/// `ip_local_port_range`: two numbers.
pub fn parse_range(s: &str) -> Option<(u16, u16)> {
    let mut it = s.split_whitespace().map(str::parse::<u16>);
    let (a, b) = (it.next()?.ok()?, it.next()?.ok()?);
    (a <= b).then_some((a, b))
}

/// LISTEN sockets of one `/proc/net/tcp` or `tcp6` text; malformed lines
/// are skipped.
pub fn parse_table(text: &str, v6: bool) -> Vec<Socket> {
    text.lines()
        .skip(1)
        .filter_map(|line| parse_line(line, v6))
        .collect()
}

fn parse_line(line: &str, v6: bool) -> Option<Socket> {
    // sl local rem st tx:rx tr:when retrnsmt uid timeout inode
    let mut f = line.split_whitespace();
    let _sl = f.next()?;
    let local = f.next()?;
    let _rem = f.next()?;
    if f.next()? != "0A" {
        return None;
    }
    let uid = f.nth(3)?.parse().ok()?;
    let inode: u64 = f.nth(1)?.parse().ok()?;
    let (addr, port) = local.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    let address = if v6 { parse_v6(addr)? } else { parse_v4(addr)? };
    Some(Socket {
        address: unmapped(address),
        port,
        uid: Some(uid),
        id: inode,
        pid: None,
        process: None,
    })
}

/// A v4-mapped v6 address is the v4 address.
fn unmapped(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(a) => a.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(a)),
        a => a,
    }
}

/// `NETLINK_SOCK_DIAG` dumps of TCP sockets in state LISTEN, IPv4 and IPv6.
mod diag {
    use std::io;
    use std::mem::size_of;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    use super::{Socket, unmapped};

    const SOCK_DIAG_BY_FAMILY: u16 = 20;
    const TCP_LISTEN: u32 = 10;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NlMsgHdr {
        len: u32,
        kind: u16,
        flags: u16,
        seq: u32,
        pid: u32,
    }

    /// `inet_diag_sockid`: ports and addresses in network byte order.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SockId {
        sport: [u8; 2],
        dport: [u8; 2],
        src: [u8; 16],
        dst: [u8; 16],
        interface: u32,
        cookie: [u32; 2],
    }

    /// `inet_diag_req_v2`.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Request {
        family: u8,
        protocol: u8,
        ext: u8,
        pad: u8,
        states: u32,
        id: SockId,
    }

    /// `inet_diag_msg`.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Msg {
        family: u8,
        state: u8,
        timer: u8,
        retrans: u8,
        id: SockId,
        expires: u32,
        rqueue: u32,
        wqueue: u32,
        uid: u32,
        inode: u32,
    }

    #[repr(C)]
    struct Packet {
        hdr: NlMsgHdr,
        req: Request,
    }

    pub fn listeners() -> io::Result<Vec<Socket>> {
        // SAFETY: a plain socket(2) call; the descriptor is owned below.
        let fd = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_DGRAM | libc::SOCK_CLOEXEC,
                libc::NETLINK_SOCK_DIAG,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just opened and is owned by nothing else.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut out = Vec::new();
        for family in [libc::AF_INET, libc::AF_INET6] {
            dump(&fd, family as u8, &mut out)?;
        }
        Ok(out)
    }

    fn dump(fd: &OwnedFd, family: u8, out: &mut Vec<Socket>) -> io::Result<()> {
        // SAFETY: all-zero is a valid value of these plain C structs.
        let mut packet: Packet = unsafe { std::mem::zeroed() };
        packet.hdr = NlMsgHdr {
            len: size_of::<Packet>() as u32,
            kind: SOCK_DIAG_BY_FAMILY,
            flags: (libc::NLM_F_REQUEST | libc::NLM_F_DUMP) as u16,
            seq: 1,
            pid: 0,
        };
        packet.req.family = family;
        packet.req.protocol = libc::IPPROTO_TCP as u8;
        packet.req.states = 1 << TCP_LISTEN;
        // SAFETY: all-zero is a valid `sockaddr_nl` (the kernel, pid 0).
        let mut kernel: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        kernel.nl_family = libc::AF_NETLINK as u16;
        // SAFETY: the pointers and lengths describe live values.
        let sent = unsafe {
            libc::sendto(
                fd.as_raw_fd(),
                (&raw const packet).cast(),
                size_of::<Packet>(),
                0,
                (&raw const kernel).cast(),
                size_of::<libc::sockaddr_nl>() as u32,
            )
        };
        if sent < 0 {
            return Err(io::Error::last_os_error());
        }
        // u64s: 8-byte aligned, as the netlink headers need at most 4.
        let mut buf = vec![0u64; 8192];
        let hdr_len = size_of::<NlMsgHdr>();
        loop {
            // SAFETY: `buf` is writable for its whole length in bytes.
            let n =
                unsafe { libc::recv(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len() * 8, 0) };
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            let n = n as usize;
            let base: *const u8 = buf.as_ptr().cast();
            let mut off = 0;
            while off + hdr_len <= n {
                // SAFETY: `off + hdr_len <= n` bytes were received.
                let hdr: NlMsgHdr = unsafe { base.add(off).cast::<NlMsgHdr>().read_unaligned() };
                let len = hdr.len as usize;
                if len < hdr_len || off + len > n {
                    return Err(io::Error::other("sock_diag: truncated message"));
                }
                match i32::from(hdr.kind) {
                    libc::NLMSG_DONE => return Ok(()),
                    libc::NLMSG_ERROR if len >= hdr_len + 4 => {
                        // SAFETY: the error code follows the header.
                        let code =
                            unsafe { base.add(off + hdr_len).cast::<i32>().read_unaligned() };
                        return Err(io::Error::from_raw_os_error(-code));
                    }
                    _ if hdr.kind == SOCK_DIAG_BY_FAMILY && len >= hdr_len + size_of::<Msg>() => {
                        // SAFETY: a whole `inet_diag_msg` follows the header.
                        let m: Msg =
                            unsafe { base.add(off + hdr_len).cast::<Msg>().read_unaligned() };
                        let address = if m.family == libc::AF_INET6 as u8 {
                            IpAddr::V6(Ipv6Addr::from(m.id.src))
                        } else {
                            let [a, b, c, d, ..] = m.id.src;
                            IpAddr::V4(Ipv4Addr::new(a, b, c, d))
                        };
                        out.push(Socket {
                            address: unmapped(address),
                            port: u16::from_be_bytes(m.id.sport),
                            uid: Some(m.uid),
                            id: u64::from(m.inode),
                            pid: None,
                            process: None,
                        });
                    }
                    _ => {}
                }
                off += len.next_multiple_of(4);
            }
        }
    }
}

/// One little-endian 32-bit hex word per four address bytes.
fn word(hex: &str) -> Option<[u8; 4]> {
    (hex.len() == 8)
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
        .map(u32::to_le_bytes)
}

fn parse_v4(hex: &str) -> Option<IpAddr> {
    word(hex).map(|b| IpAddr::V4(Ipv4Addr::from(b)))
}

fn parse_v6(hex: &str) -> Option<IpAddr> {
    if hex.len() != 32 {
        return None;
    }
    let mut bytes = [0u8; 16];
    for i in 0..4 {
        bytes[i * 4..i * 4 + 4].copy_from_slice(&word(&hex[i * 8..i * 8 + 8])?);
    }
    Some(IpAddr::V6(Ipv6Addr::from(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TCP: &str = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1F40 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 41234 1 0000000000000000 100 0 0 10 0
   1: 00000000:0016 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1111 1 0000000000000000 100 0 0 10 0
   2: 0100007F:1F40 0100007F:A2B4 01 00000000:00000000 00:00000000 00000000  1000        0 0 1 0000000000000000 20 4 30 10 -1
   3: garbage
   4: 0111A8C0:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000  0 0 2222
";

    const TCP6: &str = "  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 00000000000000000000000001000000:0FA0 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 5555 1 0000000000000000 100 0 0 10 0
   1: 00000000000000000000000000000000:0BB8 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 6666 1 0000000000000000 100 0 0 10 0
   2: 0000000000000000FFFF00000100007F:1F41 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 7777 1 0000000000000000 100 0 0 10 0
";

    #[test]
    fn listen_lines_only_with_addresses_and_owners() {
        let v4 = parse_table(TCP, false);
        let got: Vec<_> = v4
            .iter()
            .map(|s| (s.address.to_string(), s.port, s.uid, s.id))
            .collect();
        assert_eq!(
            got,
            [
                ("127.0.0.1".to_owned(), 8000, Some(1000), 41234),
                ("0.0.0.0".to_owned(), 22, Some(0), 1111),
                ("192.168.17.1".to_owned(), 80, Some(0), 2222),
            ]
        );
        let v6 = parse_table(TCP6, true);
        let got: Vec<_> = v6.iter().map(|s| (s.address.to_string(), s.port)).collect();
        assert_eq!(
            got,
            [
                ("::1".to_owned(), 4000),
                ("::".to_owned(), 3000),
                ("127.0.0.1".to_owned(), 8001),
            ]
        );
    }

    #[test]
    fn many_connections_are_skipped_quickly() {
        let mut text = TCP.lines().next().unwrap().to_owned();
        for i in 0..1000 {
            text.push_str(&format!(
                "\n {i}: 0100007F:1F40 0100007F:{:04X} 01 00000000:00000000 00:00000000 00000000  1000 0 {} 1",
                i + 1,
                90000 + i
            ));
        }
        text.push_str("\n 9: 0100007F:1F42 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000 0 3 1");
        let t = std::time::Instant::now();
        let got = parse_table(&text, false);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].port, 8002);
        assert!(t.elapsed() < Duration::from_millis(50));
    }

    #[test]
    fn ranges() {
        assert_eq!(parse_range("32768\t60999\n"), Some((32768, 60999)));
        assert_eq!(parse_range("9 3"), None);
        assert_eq!(parse_range("x"), None);
        let real = Linux::detect().ephemeral();
        assert!(real.0 <= real.1);
    }

    #[test]
    fn sock_diag_lists_what_proc_lists() {
        let v4 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let v6 = std::net::TcpListener::bind("[::1]:0").ok();
        let client = std::net::TcpStream::connect(v4.local_addr().unwrap()).unwrap();
        let mut from_proc = parse_table(&std::fs::read_to_string("/proc/net/tcp").unwrap(), false);
        if let Ok(t) = std::fs::read_to_string("/proc/net/tcp6") {
            from_proc.extend(parse_table(&t, true));
        }
        let from_diag = diag::listeners().unwrap();
        // Other processes open and close listeners meanwhile: only this
        // test's own are compared.
        let of = |v: &[Socket], l: &std::net::TcpListener| -> Vec<Socket> {
            let addr = l.local_addr().unwrap();
            v.iter()
                .filter(|s| s.address == addr.ip() && s.port == addr.port())
                .cloned()
                .collect()
        };
        let got = of(&from_diag, &v4);
        assert_eq!(got.len(), 1, "{from_diag:?}");
        assert_eq!(got, of(&from_proc, &v4), "same address, uid and inode");
        // SAFETY: getuid cannot fail.
        assert_eq!(got[0].uid, Some(unsafe { libc::getuid() }));
        if let Some(l) = &v6 {
            assert_eq!(of(&from_diag, l), of(&from_proc, l));
            assert_eq!(of(&from_diag, l).len(), 1);
        }
        let port = client.local_addr().unwrap().port();
        assert!(
            !from_diag.iter().any(|s| s.port == port),
            "a connection is not a listener"
        );
    }
}
