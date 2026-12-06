//! Local listeners of forwards (spec 018 research R8): loopback only, both
//! families on one number, the host's port when free (no other program
//! listens on it on any address), else the next one; ports below 1024
//! start at port + 8000.

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use divider_proto::rpc::code;
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::TcpListener;

use crate::{Error, RpcError};

/// Candidates tried before any free port.
const CANDIDATES: usize = 100;

/// Which local port a forward uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalPort {
    /// The host's port when free, else the next free one.
    Same,
    /// Exactly this one, or `LOCAL_PORT_UNAVAILABLE`.
    Exact(u16),
}

/// A forward's listeners.
#[derive(Debug)]
pub struct LocalListeners {
    pub port: u16,
    pub v4: TcpListener,
    /// `None` when this computer has no IPv6 loopback.
    pub v6: Option<TcpListener>,
}

fn socket(addr: SocketAddr) -> io::Result<Socket> {
    let s = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    if addr.is_ipv6() {
        s.set_only_v6(true)?;
    }
    // Linux: tolerate TIME_WAIT left by our own previous forward (a
    // listener on the port still refuses the bind). Windows: nobody may
    // share or shadow the port. macOS: no option.
    #[cfg(target_os = "linux")]
    s.set_reuse_address(true)?;
    #[cfg(windows)]
    exclusive(&s)?;
    s.bind(&addr.into())?;
    Ok(s)
}

#[cfg(windows)]
fn exclusive(s: &Socket) -> io::Result<()> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{SO_EXCLUSIVEADDRUSE, SOL_SOCKET, setsockopt};
    let on: i32 = 1;
    // SAFETY: an open socket and a 4-byte option value.
    let r = unsafe {
        setsockopt(
            s.as_raw_socket() as _,
            SOL_SOCKET,
            SO_EXCLUSIVEADDRUSE,
            (&raw const on).cast(),
            4,
        )
    };
    if r != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// No IPv6 on this computer (or no `::1`).
fn no_v6(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::AddrNotAvailable | io::ErrorKind::Unsupported
    ) || e.raw_os_error().is_some_and(|c| {
        // EAFNOSUPPORT (Linux 97, macOS 47), WSAEAFNOSUPPORT (10047).
        c == 97 || c == 47 || c == 10047
    })
}

/// Nobody listens on `port` on any address: a wildcard bind succeeds.
fn probe(port: u16) -> io::Result<()> {
    drop(socket(SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)))?);
    match socket(SocketAddr::from((Ipv6Addr::UNSPECIFIED, port))) {
        Ok(s) => drop(s),
        Err(e) if no_v6(&e) => {}
        Err(e) => return Err(e),
    }
    Ok(())
}

fn listen(s: Socket) -> io::Result<TcpListener> {
    s.listen(128)?;
    s.set_nonblocking(true)?;
    TcpListener::from_std(s.into())
}

/// Both loopback listeners on `port` (0: any port free on both).
fn bind_on(port: u16) -> io::Result<LocalListeners> {
    for _ in 0..8 {
        if port != 0 {
            probe(port)?;
        }
        let v4 = socket(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        let chosen = v4.local_addr()?.as_socket().map_or(port, |a| a.port());
        let v6 = match socket(SocketAddr::from((Ipv6Addr::LOCALHOST, chosen))) {
            Ok(s) => Some(listen(s)?),
            Err(e) if no_v6(&e) => None,
            // Port 0 picked a number taken on ::1: pick again.
            Err(_) if port == 0 => continue,
            Err(e) => return Err(e),
        };
        return Ok(LocalListeners {
            port: chosen,
            v4: listen(v4)?,
            v6,
        });
    }
    Err(io::Error::new(
        io::ErrorKind::AddrInUse,
        "no port free on both loopback addresses",
    ))
}

/// The ports tried for host port `remote`.
pub fn candidates(remote: u16) -> impl Iterator<Item = u16> {
    let start = if remote < 1024 {
        remote as u32 + 8000
    } else {
        remote as u32 + 1
    };
    std::iter::once(remote)
        .chain((start..=65535).map(|p| p as u16))
        .take(CANDIDATES)
}

/// A short OS reason (`address in use`).
pub fn reason(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::AddrInUse => "address in use".into(),
        io::ErrorKind::PermissionDenied => "permission denied".into(),
        io::ErrorKind::AddrNotAvailable => "address not available".into(),
        _ => e.to_string(),
    }
}

/// Binds a forward's loopback listeners (research R8).
pub fn bind_local(remote: u16, want: LocalPort) -> Result<LocalListeners, Error> {
    match want {
        LocalPort::Exact(port) => bind_on(port).map_err(|e| {
            Error::Rpc(RpcError::new(
                code::LOCAL_PORT_UNAVAILABLE,
                format!("local port {port} is not available: {}", reason(&e)),
            ))
        }),
        LocalPort::Same => candidates(remote)
            .find_map(|p| bind_on(p).ok())
            .map_or_else(|| bind_on(0), Ok)
            .map_err(Error::Io),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn free_port() -> u16 {
        // A port free on both families right now.
        bind_on(0).unwrap().port
    }

    #[tokio::test]
    async fn bind_rules() {
        let p = free_port();
        // Free: the same number, on both loopback addresses.
        let l = bind_local(p, LocalPort::Same).unwrap();
        assert_eq!(l.port, p);
        assert!(l.v6.is_some());
        // Taken (by our own listener): the next one.
        let next = bind_local(p, LocalPort::Same).unwrap();
        assert_ne!(next.port, p);
        // Exact on a busy port: 81 with the reason.
        match bind_local(9, LocalPort::Exact(p)) {
            Err(Error::Rpc(e)) => {
                assert_eq!(e.code, code::LOCAL_PORT_UNAVAILABLE);
                assert_eq!(
                    e.message,
                    format!("local port {p} is not available: address in use")
                );
            }
            other => panic!("{other:?}"),
        }
        drop((l, next));
        // Taken on ::1 only by another program: skipped.
        let q = free_port();
        let other6 = std::net::TcpListener::bind((Ipv6Addr::LOCALHOST, q)).unwrap();
        assert_ne!(bind_local(q, LocalPort::Same).unwrap().port, q);
        drop(other6);
        // A wildcard listener elsewhere: skipped.
        let r = free_port();
        let wild = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, r)).unwrap();
        assert_ne!(bind_local(r, LocalPort::Same).unwrap().port, r);
        drop(wild);
    }

    #[tokio::test]
    async fn time_wait_of_our_own_listener_does_not_push_the_port() {
        let p = free_port();
        {
            let l = bind_local(p, LocalPort::Same).unwrap();
            let addr = l.v4.local_addr().unwrap();
            let client = tokio::net::TcpStream::connect(addr).await.unwrap();
            let (server, _) = l.v4.accept().await.unwrap();
            // The server side closes first: TIME_WAIT on our port.
            drop(server);
            drop(client);
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(bind_local(p, LocalPort::Same).unwrap().port, p);
    }

    #[test]
    fn candidate_order() {
        let c: Vec<u16> = candidates(80).take(3).collect();
        assert_eq!(c, [80, 8080, 8081]);
        let c: Vec<u16> = candidates(5173).take(2).collect();
        assert_eq!(c, [5173, 5174]);
        assert_eq!(candidates(65535).count(), 1);
        assert_eq!(candidates(3000).count(), CANDIDATES);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn privileged_start_on_linux() {
        // SAFETY: plain getter.
        if unsafe { libc::geteuid() } == 0 {
            return; // root may bind 80
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _g = rt.enter();
        let l = bind_local(80, LocalPort::Same).unwrap();
        assert!(l.port >= 8080);
    }
}
