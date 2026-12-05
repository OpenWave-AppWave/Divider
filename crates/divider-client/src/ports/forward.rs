//! The forwarding policy of one host (spec 018 contracts/client-api.md),
//! shared by the desktop and `divider forward`: automatic forwards of
//! eligible ports (switch, cap, stopped marks, silent first snapshot),
//! manual forwards, loopback listeners that outlive reconnects and
//! handovers, and one `port.connect` stream per accepted connection.

use std::collections::{BTreeMap, HashSet};
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use divider_proto::ports::{MAX_AUTO_FORWARDS, PortInfo, PortState};
use divider_proto::stream::MAX_DATA;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tokio::task::{JoinHandle, JoinSet};

use super::local::{LocalListeners, LocalPort, bind_local};
use super::{PortEvent, is_unsupported};
use crate::{Client, ConnectionState, Error};

/// A connection accepted while disconnected waits this long for the host.
const RECONNECT_WAIT: Duration = Duration::from_secs(10);
/// Connections waiting per forward; more are closed at once.
const MAX_WAITING: u32 = 64;
/// WSL's own localhost forwarding is looked for this long.
const DIRECT_PROBE: Duration = Duration::from_millis(300);

/// Where the host runs, relative to this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKind {
    /// Over SSH: forwards get loopback listeners.
    Remote,
    /// This computer: ports are opened directly.
    Local,
    /// A WSL distro: directly when WSL already forwards the port.
    Wsl,
}

impl HostKind {
    /// From a host address (spec 006): `local`, `wsl:<distro>`, else SSH.
    pub fn of(address: &str) -> HostKind {
        if address == "local" {
            HostKind::Local
        } else if address.starts_with("wsl:") {
            HostKind::Wsl
        } else {
            HostKind::Remote
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Auto,
    Manual,
}

/// One forward as the UI shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forward {
    pub remote: u16,
    /// The local port; `None` when the port is opened at `remote` directly
    /// (this computer, or WSL's own forwarding).
    pub local: Option<u16>,
    pub origin: Origin,
    /// WSL already makes the port reachable here.
    pub direct: bool,
    /// Open TCP connections.
    pub connections: u32,
    /// A notification was shown (or deliberately skipped) for it.
    pub notified: bool,
}

impl Forward {
    /// The port the browser opens.
    pub fn local_port(&self) -> u16 {
        self.local.unwrap_or(self.remote)
    }

    /// The local port differs from the host's.
    pub fn mapped(&self) -> bool {
        self.local_port() != self.remote
    }

    /// `http(s)://localhost:<local><path of the printed URL>`.
    pub fn url(&self, port: Option<&PortInfo>) -> String {
        let (scheme, path) = port.map_or(("http", "/"), |p| (p.scheme(), p.url_path()));
        format!("{scheme}://localhost:{}{path}", self.local_port())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    /// The port went away on the host.
    Gone,
    /// The owner stopped it.
    Owner,
    Error(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForwardEvent {
    /// A forward started (or an announced one began listening: `notify`).
    Started {
        forward: Forward,
        port: Option<PortInfo>,
        notify: bool,
    },
    Stopped {
        remote: u16,
        why: StopReason,
    },
    /// The automatic cap was reached.
    Paused {
        count: usize,
    },
    Resumed,
    /// The daemon cannot list or forward ports.
    Unsupported,
    /// The host's listener table cannot be read.
    ScanError(String),
    /// The port list changed (re-read `ports()`).
    ListChanged,
}

/// Owner's stop of a port, while the same process listens.
type Mark = (u16, Option<u32>, Option<u64>);

fn mark(p: &PortInfo) -> Mark {
    (p.port, p.pid, p.session)
}

struct Fwd {
    info: Forward,
    conns: Arc<AtomicU32>,
    task: Option<JoinHandle<()>>,
}

impl Drop for Fwd {
    fn drop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
        }
    }
}

#[derive(Default)]
struct State {
    auto_on: bool,
    forwards: BTreeMap<u16, Fwd>,
    stopped: HashSet<Mark>,
    known: BTreeMap<u16, PortInfo>,
    first_snapshot: bool,
    paused: bool,
    unsupported: bool,
    scan_error: Option<String>,
    closed: bool,
}

struct Inner {
    client: Client,
    kind: HostKind,
    state: Mutex<State>,
    events: broadcast::Sender<ForwardEvent>,
    feed: Mutex<Option<JoinHandle<()>>>,
}

/// One host's forwards (cheap to clone).
#[derive(Clone)]
pub struct Forwarder {
    inner: Arc<Inner>,
}

impl Forwarder {
    /// Starts the port feed; automatic forwarding when `auto`.
    pub fn new(client: Client, kind: HostKind, auto: bool) -> Forwarder {
        let inner = Arc::new(Inner {
            client,
            kind,
            state: Mutex::new(State {
                auto_on: auto,
                first_snapshot: true,
                ..State::default()
            }),
            events: broadcast::channel(256).0,
            feed: Mutex::new(None),
        });
        let task = tokio::spawn(run_feed(Arc::downgrade(&inner)));
        *inner.feed.lock().expect("feed") = Some(task);
        Forwarder { inner }
    }

    pub fn kind(&self) -> HostKind {
        self.inner.kind
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ForwardEvent> {
        self.inner.events.subscribe()
    }

    pub fn auto(&self) -> bool {
        self.inner.state.lock().expect("ports").auto_on
    }

    /// The daemon cannot list or forward ports.
    pub fn unsupported(&self) -> bool {
        self.inner.state.lock().expect("ports").unsupported
    }

    /// Why the host's ports cannot be listed, while that lasts.
    pub fn scan_error(&self) -> Option<String> {
        self.inner.state.lock().expect("ports").scan_error.clone()
    }

    /// The cap of automatic forwards was reached.
    pub fn paused(&self) -> bool {
        self.inner.state.lock().expect("ports").paused
    }

    /// The last known port list.
    pub fn ports(&self) -> Vec<PortInfo> {
        self.inner
            .state
            .lock()
            .expect("ports")
            .known
            .values()
            .cloned()
            .collect()
    }

    /// Current forwards, by host port.
    pub fn forwards(&self) -> Vec<Forward> {
        let g = self.inner.state.lock().expect("ports");
        g.forwards
            .values()
            .map(|f| Forward {
                connections: f.conns.load(Ordering::Relaxed),
                ..f.info.clone()
            })
            .collect()
    }

    /// Whether the owner stopped `port` (while the same process listens).
    pub fn stopped(&self, port: &PortInfo) -> bool {
        self.inner
            .state
            .lock()
            .expect("ports")
            .stopped
            .contains(&mark(port))
    }

    /// Turns automatic forwarding on or off; on: eligible ports at once,
    /// without notifications (the owner's own action).
    pub async fn set_auto(&self, on: bool) {
        let ports = {
            let mut g = self.inner.state.lock().expect("ports");
            g.auto_on = on;
            if !on {
                return;
            }
            g.known.values().cloned().collect::<Vec<_>>()
        };
        for p in ports {
            self.inner.consider(&p, false).await;
        }
    }

    /// A manual forward (kept while nothing listens).
    pub async fn forward(&self, remote: u16, local: LocalPort) -> Result<Forward, Error> {
        if !self.inner.client.has_ports() {
            return Err(super::unsupported());
        }
        if remote == 0 {
            return Err(Error::Rpc(crate::RpcError::new(
                divider_proto::rpc::code::INVALID_PARAMS,
                "enter a port from 1 to 65535",
            )));
        }
        {
            let mut g = self.inner.state.lock().expect("ports");
            if let Some(p) = g.known.get(&remote).cloned() {
                g.stopped.remove(&mark(&p));
            }
            if let Some(f) = g.forwards.get_mut(&remote)
                && (local == LocalPort::Same || f.info.local == Some(local_of(local)))
            {
                f.info.origin = Origin::Manual;
                return Ok(f.info.clone());
            }
            // A different local port asked for: the old forward goes.
            g.forwards.remove(&remote);
        }
        let fwd = self.inner.open(remote, local, Origin::Manual, true).await?;
        let info = fwd.info.clone();
        let port = self.inner.insert(fwd);
        let _ = self.inner.events.send(ForwardEvent::Started {
            forward: info.clone(),
            port,
            notify: false,
        });
        Ok(info)
    }

    /// Stops forwarding `remote`; an eligible port is not forwarded again
    /// automatically while the same process listens.
    pub fn stop(&self, remote: u16) {
        let resumed = {
            let mut g = self.inner.state.lock().expect("ports");
            if g.forwards.remove(&remote).is_none() {
                return;
            }
            if let Some(p) = g.known.get(&remote).cloned() {
                g.stopped.insert(mark(&p));
            }
            g.resume()
        };
        self.inner.stopped(remote, StopReason::Owner, resumed);
    }

    /// Ends the feed, every listener and connection.
    pub async fn close(&self) {
        if let Some(t) = self.inner.feed.lock().expect("feed").take() {
            t.abort();
        }
        let mut g = self.inner.state.lock().expect("ports");
        g.closed = true;
        g.forwards.clear();
    }
}

fn local_of(l: LocalPort) -> u16 {
    match l {
        LocalPort::Exact(p) => p,
        LocalPort::Same => 0,
    }
}

impl State {
    fn autos(&self) -> usize {
        self.forwards
            .values()
            .filter(|f| f.info.origin == Origin::Auto)
            .count()
    }

    /// Clears `paused` when below the cap; whether it was.
    fn resume(&mut self) -> bool {
        if self.paused && self.autos() < MAX_AUTO_FORWARDS {
            self.paused = false;
            return true;
        }
        false
    }
}

impl Inner {
    fn emit(&self, e: ForwardEvent) {
        let _ = self.events.send(e);
    }

    fn stopped(self: &Arc<Self>, remote: u16, why: StopReason, resumed: bool) {
        self.emit(ForwardEvent::Stopped { remote, why });
        if resumed {
            self.emit(ForwardEvent::Resumed);
            let me = self.clone();
            tokio::spawn(async move {
                let ports: Vec<PortInfo> = me
                    .state
                    .lock()
                    .expect("ports")
                    .known
                    .values()
                    .cloned()
                    .collect();
                for p in ports {
                    me.consider(&p, false).await;
                }
                me.emit(ForwardEvent::ListChanged);
            });
        }
    }

    /// Applies one feed event.
    async fn apply(self: &Arc<Self>, e: PortEvent) {
        match e {
            PortEvent::Snapshot { ports, error } => {
                let (first, gone, resumed) = {
                    let mut g = self.state.lock().expect("ports");
                    g.unsupported = false;
                    if error != g.scan_error {
                        g.scan_error = error.clone();
                        if let Some(e) = error {
                            self.emit(ForwardEvent::ScanError(e));
                        }
                    }
                    g.known = ports.iter().map(|p| (p.port, p.clone())).collect();
                    let listed: HashSet<Mark> = ports.iter().map(mark).collect();
                    g.stopped.retain(|m| listed.contains(m));
                    let gone: Vec<u16> = g
                        .forwards
                        .iter()
                        .filter(|(p, f)| f.info.origin == Origin::Auto && !g.known.contains_key(p))
                        .map(|(p, _)| *p)
                        .collect();
                    for p in &gone {
                        g.forwards.remove(p);
                    }
                    let resumed = g.resume();
                    (
                        std::mem::replace(&mut g.first_snapshot, false),
                        gone,
                        resumed,
                    )
                };
                for p in gone {
                    self.stopped(p, StopReason::Gone, false);
                }
                if resumed {
                    self.emit(ForwardEvent::Resumed);
                }
                for p in &ports {
                    self.consider(p, !first).await;
                }
            }
            PortEvent::Changed(p) => {
                let became_listening = {
                    let mut g = self.state.lock().expect("ports");
                    g.stopped.retain(|m| m.0 != p.port || *m == mark(&p));
                    g.known.insert(p.port, p.clone());
                    match g.forwards.get_mut(&p.port) {
                        Some(f) if !f.info.notified && p.state == PortState::Listening => {
                            f.info.notified = true;
                            Some(Forward {
                                connections: f.conns.load(Ordering::Relaxed),
                                ..f.info.clone()
                            })
                        }
                        _ => None,
                    }
                };
                match became_listening {
                    Some(forward) => self.emit(ForwardEvent::Started {
                        forward,
                        port: Some(p),
                        notify: true,
                    }),
                    None => self.consider(&p, true).await,
                }
            }
            PortEvent::Removed(port) => {
                let (auto, resumed) = {
                    let mut g = self.state.lock().expect("ports");
                    g.known.remove(&port);
                    g.stopped.retain(|m| m.0 != port);
                    let auto = g
                        .forwards
                        .get(&port)
                        .is_some_and(|f| f.info.origin == Origin::Auto);
                    if auto {
                        g.forwards.remove(&port);
                    }
                    (auto, g.resume())
                };
                if auto {
                    self.stopped(port, StopReason::Gone, resumed);
                }
            }
            PortEvent::Unsupported => {
                self.state.lock().expect("ports").unsupported = true;
                self.emit(ForwardEvent::Unsupported);
            }
        }
        self.emit(ForwardEvent::ListChanged);
    }

    /// Starts an automatic forward for `p` when the policy allows.
    async fn consider(self: &Arc<Self>, p: &PortInfo, notify: bool) {
        {
            let mut g = self.state.lock().expect("ports");
            if g.closed
                || !g.auto_on
                || !p.auto
                || g.forwards.contains_key(&p.port)
                || g.stopped.contains(&mark(p))
            {
                return;
            }
            if g.autos() >= MAX_AUTO_FORWARDS {
                if !std::mem::replace(&mut g.paused, true) {
                    let count = g.autos();
                    drop(g);
                    self.emit(ForwardEvent::Paused { count });
                }
                return;
            }
        }
        let listening = p.state == PortState::Listening;
        // Announced ports are forwarded silently and notified once they listen.
        let notified = !notify || listening;
        match self
            .open(p.port, LocalPort::Same, Origin::Auto, notified)
            .await
        {
            Ok(fwd) => {
                let info = fwd.info.clone();
                {
                    let g = self.state.lock().expect("ports");
                    if g.forwards.contains_key(&p.port) || g.closed {
                        return;
                    }
                }
                let port = self.insert(fwd);
                self.emit(ForwardEvent::Started {
                    forward: info,
                    port,
                    notify: notify && listening,
                });
            }
            Err(e) => self.emit(ForwardEvent::Stopped {
                remote: p.port,
                why: StopReason::Error(e.to_string()),
            }),
        }
    }

    fn insert(&self, fwd: Fwd) -> Option<PortInfo> {
        let mut g = self.state.lock().expect("ports");
        let port = g.known.get(&fwd.info.remote).cloned();
        g.forwards.insert(fwd.info.remote, fwd);
        port
    }

    /// Listeners (or none, for direct ports) and the accept loop.
    async fn open(
        self: &Arc<Self>,
        remote: u16,
        local: LocalPort,
        origin: Origin,
        notified: bool,
    ) -> Result<Fwd, Error> {
        let mut info = Forward {
            remote,
            local: None,
            origin,
            direct: false,
            connections: 0,
            notified,
        };
        let conns = Arc::new(AtomicU32::new(0));
        let direct = match self.kind {
            HostKind::Local => true,
            HostKind::Wsl if local == LocalPort::Same => reachable(remote).await,
            _ => false,
        };
        if direct {
            info.direct = self.kind == HostKind::Wsl;
            return Ok(Fwd {
                info,
                conns,
                task: None,
            });
        }
        let listeners = bind_local(remote, local)?;
        info.local = Some(listeners.port);
        let task = tokio::spawn(accept_loop(
            self.client.clone(),
            remote,
            listeners,
            conns.clone(),
        ));
        Ok(Fwd {
            info,
            conns,
            task: Some(task),
        })
    }
}

/// Something on this computer accepts connections on `port` (WSL's own
/// localhost forwarding).
async fn reachable(port: u16) -> bool {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    matches!(
        tokio::time::timeout(DIRECT_PROBE, TcpStream::connect(addr)).await,
        Ok(Ok(_))
    )
}

/// Feeds the policy until the forwarder closes; re-subscribes when the
/// subscription fails (a reconnect re-subscribes by itself).
async fn run_feed(inner: std::sync::Weak<Inner>) {
    loop {
        let Some(me) = inner.upgrade() else { return };
        let client = me.client.clone();
        drop(me);
        match client.subscribe_ports().await {
            Ok(mut feed) => {
                while let Some(e) = feed.next().await {
                    let Some(me) = inner.upgrade() else { return };
                    me.apply(e).await;
                }
                return;
            }
            Err(e) if is_unsupported(&e) => {
                let Some(me) = inner.upgrade() else { return };
                me.state.lock().expect("ports").unsupported = true;
                me.emit(ForwardEvent::Unsupported);
                me.emit(ForwardEvent::ListChanged);
                drop(me);
                // A later build on the host may offer it after a reconnect.
                wait_reconnect(&client).await;
            }
            Err(_) => wait_reconnect(&client).await,
        }
    }
}

/// Until the client is connected again after not being connected.
async fn wait_reconnect(client: &Client) {
    let mut st = client.state();
    let _ = st.wait_for(|s| *s != ConnectionState::Connected).await;
    let _ = st.wait_for(|s| *s == ConnectionState::Connected).await;
}

/// Accepts on the IPv6 listener, if any.
async fn accept6(v6: Option<&TcpListener>) -> std::io::Result<(TcpStream, SocketAddr)> {
    match v6 {
        Some(l) => l.accept().await,
        None => std::future::pending().await,
    }
}

/// Accepts on both loopback listeners; each connection gets a stream.
/// Aborting the task closes the listeners and every connection.
async fn accept_loop(client: Client, remote: u16, l: LocalListeners, conns: Arc<AtomicU32>) {
    let waiting = Arc::new(AtomicU32::new(0));
    let mut set = JoinSet::new();
    loop {
        let accepted = tokio::select! {
            a = l.v4.accept() => a,
            a = accept6(l.v6.as_ref()) => a,
            Some(_) = set.join_next() => continue,
        };
        let Ok((socket, _)) = accepted else {
            continue;
        };
        set.spawn(connection(
            client.clone(),
            remote,
            socket,
            conns.clone(),
            waiting.clone(),
        ));
    }
}

/// Counts an open connection.
struct Count(Arc<AtomicU32>);

impl Drop for Count {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

async fn connection(
    client: Client,
    remote: u16,
    socket: TcpStream,
    conns: Arc<AtomicU32>,
    waiting: Arc<AtomicU32>,
) {
    let mut state = client.state();
    if *state.borrow() != ConnectionState::Connected {
        if waiting.fetch_add(1, Ordering::AcqRel) >= MAX_WAITING {
            waiting.fetch_sub(1, Ordering::AcqRel);
            return;
        }
        let back = tokio::time::timeout(
            RECONNECT_WAIT,
            state.wait_for(|s| *s == ConnectionState::Connected),
        )
        .await;
        waiting.fetch_sub(1, Ordering::AcqRel);
        if !matches!(back, Ok(Ok(_))) {
            return;
        }
    }
    let Ok(stream) = client.connect_port(remote, None).await else {
        return;
    };
    conns.fetch_add(1, Ordering::Relaxed);
    let _count = Count(conns);
    let _ = socket.set_nodelay(true);
    pump(socket, stream).await;
}

/// Chunks queued for the socket writer (bounded with the stream's window).
const WRITE_QUEUE: usize = 16;

/// Writes queued chunks; shuts the write side when the queue closes.
async fn writer(
    mut wr: tokio::net::tcp::OwnedWriteHalf,
    mut rx: tokio::sync::mpsc::Receiver<Vec<u8>>,
) -> std::io::Result<()> {
    while let Some(d) = rx.recv().await {
        wr.write_all(&d).await?;
    }
    wr.shutdown().await
}

/// Copies both ways; a failed stream closes the socket. Full duplex: the
/// socket is written by its own task and read only within credit, so a
/// slow reader on either side never stalls the other direction.
async fn pump(socket: TcpStream, mut stream: crate::stream::Stream) {
    let (mut rd, wr) = socket.into_split();
    let (tx, rx) = tokio::sync::mpsc::channel(WRITE_QUEUE);
    let mut tx = Some(tx);
    let mut written = tokio::spawn(writer(wr, rx));
    let mut buf = vec![0u8; MAX_DATA];
    let mut pending: Option<Vec<u8>> = None;
    let (mut reading, mut receiving, mut writer_done) = (true, true, false);
    loop {
        if !receiving && pending.is_none() {
            tx = None;
        }
        if !reading && writer_done {
            return;
        }
        let credit = stream.credit();
        tokio::select! {
            // Ready without credit: the stream or the link ended.
            () = stream.credit_ready(), if reading && credit == 0 => {
                if stream.credit() == 0 {
                    return written.abort();
                }
            }
            r = rd.read(&mut buf[..credit.min(MAX_DATA)]), if reading && credit > 0 => match r {
                Ok(0) => {
                    stream.finish();
                    reading = false;
                }
                // Within credit: `send` does not wait.
                Ok(n) => {
                    if stream.send(&buf[..n]).await.is_err() {
                        return written.abort();
                    }
                }
                Err(_) => return written.abort(),
            },
            d = stream.recv(), if receiving && pending.is_none() => match d {
                Some(Ok(d)) => pending = Some(d),
                None => receiving = false,
                Some(Err(_)) => return written.abort(),
            },
            p = async { tx.as_ref().expect("open").reserve().await }, if pending.is_some() && tx.is_some() => {
                if let Ok(p) = p {
                    p.send(pending.take().expect("pending"));
                }
            },
            r = &mut written, if !writer_done => {
                writer_done = true;
                if !matches!(r, Ok(Ok(()))) || tx.is_some() {
                    return;
                }
            },
        }
    }
}
