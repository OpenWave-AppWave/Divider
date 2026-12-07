//! Stream kind `port.connect` (spec 018 contracts/protocol.md): one
//! forwarded TCP connection. The daemon dials only loopback or a current
//! listener's own address, never a port only Divider itself listens on.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use divider_proto::ports::{MAX_PORT_STREAMS, PortConnectParams};
use divider_proto::stream::{MAX_DATA, close};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::mpsc;

use super::Ports;
use crate::streams::{Opener, StreamIo};

/// Every target tried within this.
const CONNECT_BUDGET: Duration = Duration::from_secs(3);
/// The table is rescanned before a connection when older than this.
const FRESH: Duration = Duration::from_secs(1);

/// The loopback address of a wildcard's family, else the address.
fn dialable(a: IpAddr) -> IpAddr {
    match a {
        IpAddr::V4(v) if v.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(v) if v.is_unspecified() => IpAddr::V6(Ipv6Addr::LOCALHOST),
        a => a,
    }
}

/// Whether a daemon socket bound on `own` takes connections to `target`.
fn shadows(own: IpAddr, target: IpAddr) -> bool {
    own == target || (own.is_unspecified() && own.is_ipv4() == target.is_ipv4())
}

/// Targets in order, or the refusal message.
pub(crate) fn targets(
    port: u16,
    address: Option<IpAddr>,
    others: &[IpAddr],
    own: &[IpAddr],
) -> Result<Vec<IpAddr>, String> {
    if others.is_empty() && !own.is_empty() {
        return Err(format!("port {port} belongs to Divider itself"));
    }
    let mut out = Vec::new();
    if let Some(a) = address {
        if !a.is_loopback() && !others.contains(&a) {
            return Err(format!(
                "address {a} is not a loopback address or a listener of port {port}"
            ));
        }
        out.push(a);
    } else {
        let mut sorted = others.to_vec();
        sorted.sort();
        out.extend(sorted.into_iter().map(dialable));
        out.push(IpAddr::V4(Ipv4Addr::LOCALHOST));
        out.push(IpAddr::V6(Ipv6Addr::LOCALHOST));
    }
    let mut seen = Vec::new();
    out.retain(|t| {
        let keep = !seen.contains(t) && !own.iter().any(|o| shadows(*o, *t));
        seen.push(*t);
        keep
    });
    if out.is_empty() {
        return Err(format!("port {port} belongs to Divider itself"));
    }
    Ok(out)
}

/// Releases a connection's stream slot.
struct Slot {
    ports: Arc<Ports>,
    conn: u64,
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut m = self.ports.streams.lock().expect("streams");
        if let Some(n) = m.get_mut(&self.conn) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.conn);
            }
        }
    }
}

impl Ports {
    /// The `port.connect` opener.
    pub fn opener(self: &Arc<Self>) -> Opener {
        let ports = self.clone();
        Arc::new(move |params, io| Box::pin(ports.clone().serve(params, io)))
    }

    async fn serve(self: Arc<Self>, params: serde_json::Value, io: StreamIo) {
        let p: PortConnectParams = match serde_json::from_value(params) {
            Ok(p) => p,
            Err(e) => return io.refuse(&format!("bad port request: {e}")),
        };
        if p.port == 0 {
            return io.refuse("bad port request: port is 1 to 65535");
        }
        let address = match p.address.as_deref().map(str::parse::<IpAddr>) {
            None => None,
            Some(Ok(a)) => Some(a),
            Some(Err(_)) => return io.refuse("bad port request: address is not an IP literal"),
        };
        let conn = io.conn();
        {
            let mut m = self.streams.lock().expect("streams");
            let n = m.entry(conn).or_default();
            if *n >= MAX_PORT_STREAMS {
                return io.refuse("too many forwarded connections");
            }
            *n += 1;
        }
        let _slot = Slot {
            ports: self.clone(),
            conn,
        };
        let targets = if self.is_served(p.port) {
            // A static server of this daemon (spec 022): loopback only.
            vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]
        } else {
            self.refresh(FRESH).await;
            let (mut others, mut own) = self.listeners_of(p.port);
            if others.is_empty() && own.is_empty() {
                // Unknown to the table: it may be new (or Divider's own).
                self.refresh(Duration::ZERO).await;
                (others, own) = self.listeners_of(p.port);
            }
            match targets(p.port, address, &others, &own) {
                Ok(t) => t,
                Err(m) => return io.refuse(&m),
            }
        };
        let deadline = Instant::now() + CONNECT_BUDGET;
        let mut socket = None;
        for t in &targets {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let dial = TcpStream::connect(SocketAddr::new(*t, p.port));
            if let Ok(Ok(s)) = tokio::time::timeout(left, dial).await {
                socket = Some(s);
                break;
            }
        }
        let Some(socket) = socket else {
            let tried: Vec<String> = targets.iter().map(IpAddr::to_string).collect();
            return io.refuse(&format!(
                "nothing accepts connections on port {} (tried {})",
                p.port,
                tried.join(", ")
            ));
        };
        let _ = socket.set_nodelay(true);
        pump(socket, io).await;
    }
}

/// Chunks queued for the socket writer (bounded with the stream's window).
const WRITE_QUEUE: usize = 16;

/// Writes queued chunks; shuts the write side when the queue closes.
async fn writer(mut wr: OwnedWriteHalf, mut rx: mpsc::Receiver<Vec<u8>>) -> std::io::Result<()> {
    while let Some(d) = rx.recv().await {
        wr.write_all(&d).await?;
    }
    wr.shutdown().await
}

/// Copies both ways until both directions ended or the stream is aborted.
/// Full duplex: the socket is written by its own task, and the socket is
/// read only within credit, so neither side ever blocks the other.
async fn pump(socket: TcpStream, mut io: StreamIo) {
    io.accept();
    let aborted = io.aborted();
    tokio::pin!(aborted);
    let (mut rd, wr) = socket.into_split();
    let (tx, rx) = mpsc::channel(WRITE_QUEUE);
    let mut tx = Some(tx);
    let mut written = tokio::spawn(writer(wr, rx));
    let mut buf = vec![0u8; MAX_DATA];
    let mut pending: Option<Vec<u8>> = None;
    let (mut reading, mut receiving, mut writer_done) = (true, true, false);
    loop {
        if !receiving && pending.is_none() {
            // Peer END: the writer flushes, then half-closes.
            tx = None;
        }
        if !reading && writer_done {
            return;
        }
        let credit = io.credit();
        tokio::select! {
            // Ready without credit: the stream was aborted.
            () = io.credit_ready(), if reading && credit == 0 => {
                if io.credit() == 0 {
                    return written.abort();
                }
            }
            r = rd.read(&mut buf[..credit.min(MAX_DATA)]), if reading && credit > 0 => match r {
                Ok(0) => {
                    io.finish();
                    reading = false;
                }
                // Within credit: `send` does not wait.
                Ok(n) => {
                    if io.send(&buf[..n]).await.is_err() {
                        return written.abort();
                    }
                }
                Err(e) => {
                    written.abort();
                    return io.abort(close::ERROR, &e.to_string());
                }
            },
            d = io.recv(), if receiving && pending.is_none() => match d {
                Some(d) => pending = Some(d),
                None if io.is_aborted() => return written.abort(),
                None => receiving = false,
            },
            p = async { tx.as_ref().expect("open").reserve().await }, if pending.is_some() && tx.is_some() => {
                if let Ok(p) = p {
                    p.send(pending.take().expect("pending"));
                }
            },
            r = &mut written, if !writer_done => {
                writer_done = true;
                match r {
                    Ok(Ok(())) if tx.is_none() => {}
                    Ok(Err(e)) => return io.abort(close::ERROR, &e.to_string()),
                    _ => return io.abort(close::ERROR, "the connection's writer ended"),
                }
            },
            () = &mut aborted => return written.abort(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn target_rules() {
        assert_eq!(
            targets(80, None, &[ip("0.0.0.0"), ip("::1")], &[]).unwrap(),
            [ip("127.0.0.1"), ip("::1")]
        );
        assert_eq!(
            targets(80, None, &[ip("172.17.0.1")], &[]).unwrap(),
            [ip("172.17.0.1"), ip("127.0.0.1"), ip("::1")]
        );
        assert_eq!(
            targets(80, None, &[], &[]).unwrap(),
            [ip("127.0.0.1"), ip("::1")],
            "unknown port: loopback"
        );
        assert_eq!(targets(80, Some(ip("::1")), &[], &[]).unwrap(), [ip("::1")]);
        assert!(
            targets(80, Some(ip("10.0.0.5")), &[ip("127.0.0.1")], &[])
                .unwrap_err()
                .contains("not a loopback address or a listener")
        );
        assert_eq!(
            targets(80, Some(ip("10.0.0.5")), &[ip("10.0.0.5")], &[]).unwrap(),
            [ip("10.0.0.5")]
        );
        assert_eq!(
            targets(9, None, &[], &[ip("127.0.0.1")]).unwrap_err(),
            "port 9 belongs to Divider itself"
        );
        // Another process on ::1 beside the daemon's 127.0.0.1: never the daemon's.
        assert_eq!(
            targets(9, None, &[ip("::1")], &[ip("127.0.0.1")]).unwrap(),
            [ip("::1")]
        );
    }
}
