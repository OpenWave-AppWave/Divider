//! Linux: `/proc/net/tcp{,6}` (state `0A`, LISTEN) every second while
//! watched (research R1); owners of new sockets in `attribution`.

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use super::{Socket, Source};
use crate::ports::Listener;
use crate::ports::attribution::{self, Ctx};

pub struct Linux {
    ephemeral: (u16, u16),
}

impl Linux {
    pub fn detect() -> Linux {
        let ephemeral = std::fs::read_to_string("/proc/sys/net/ipv4/ip_local_port_range")
            .ok()
            .and_then(|s| parse_range(&s))
            .unwrap_or((32768, 60999));
        Linux { ephemeral }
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
    // A v4-mapped v6 address is the v4 address.
    let address = match address {
        IpAddr::V6(a) => a.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(IpAddr::V6(a)),
        a => a,
    };
    Some(Socket {
        address,
        port,
        uid: Some(uid),
        id: inode,
        pid: None,
        process: None,
    })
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
}
