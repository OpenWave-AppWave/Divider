//! Spec 018 against in-process daemons: real detection of sessions'
//! servers (attribution, URL hints, noise), forwarding through local
//! listeners, `port.connect` refusals and half-close, the forwarding
//! policy on fixture listeners, and continuity across a cut connection.
//! The daemon runs in this process, so a listener the test opens itself is
//! "the daemon's own" (spec 010 key proxies): test servers are children.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use divider_client::Error;
use divider_client::ports::forward::{ForwardEvent, Forwarder, HostKind, Origin, StopReason};
use divider_client::ports::local::LocalPort;
use divider_client::ports::{Attribution, PortInfo, PortState, reason};
use divider_core::ports::Owner;
use divider_core::ports::scan::{Fixture, Socket};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::broadcast;

use super::{daemon, root};
use crate::common::{create, endpoint_client};

/// A port free on both loopback families (outside the ephemeral range).
fn free_port() -> u16 {
    loop {
        let l = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let p = l.local_addr().unwrap().port();
        drop(l);
        let p = p % 20000 + 10000;
        if std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, p)).is_ok()
            && std::net::TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, p)).is_ok()
        {
            return p;
        }
    }
}

const ECHO: &str = r#"
import socket, sys, threading
fam = socket.AF_INET6 if ':' in sys.argv[1] else socket.AF_INET
s = socket.socket(fam)
s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
s.bind((sys.argv[1], int(sys.argv[2])))
s.listen(64)
def h(c):
    while True:
        d = c.recv(65536)
        if not d:
            c.shutdown(socket.SHUT_WR)
            return
        c.sendall(d)
while True:
    c, _ = s.accept()
    threading.Thread(target=h, args=(c,), daemon=True).start()
"#;

/// An echo server in a child process (outside any session).
struct Echo(Child);

impl Echo {
    fn start(addr: &str, port: u16) -> Echo {
        let child = Command::new("python3")
            .args(["-c", ECHO, addr, &port.to_string()])
            .stdin(Stdio::null())
            .env_remove("DIVIDER_SESSION")
            .env_remove("DIVIDER_SOCKET")
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let ip: IpAddr = addr.parse().unwrap();
        while std::net::TcpStream::connect((ip, port)).is_err() {
            assert!(Instant::now() < deadline, "echo server on {port}");
            std::thread::sleep(Duration::from_millis(20));
        }
        Echo(child)
    }
}

impl Drop for Echo {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Sends `data` through `addr`, half-closes, reads everything back.
async fn echo_through(addr: SocketAddr, data: &[u8]) -> Vec<u8> {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let (mut r, mut w) = s.split();
    let send = async {
        w.write_all(data).await.unwrap();
        w.shutdown().await.unwrap();
    };
    let mut got = Vec::new();
    let recv = r.read_to_end(&mut got);
    let (_, n) = tokio::join!(send, recv);
    n.unwrap();
    got
}

/// A plain HTTP GET through `localhost:port`: the status line and body.
async fn http_get(port: u16, path: &str) -> std::io::Result<String> {
    let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await?;
    s.write_all(format!("GET {path} HTTP/1.0\r\nHost: localhost:{port}\r\n\r\n").as_bytes())
        .await?;
    let mut out = Vec::new();
    s.read_to_end(&mut out).await?;
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// Collects forwarder events in the background.
#[derive(Clone, Default)]
struct Events(Arc<Mutex<Vec<ForwardEvent>>>);

impl Events {
    fn follow(fwd: &Forwarder) -> Events {
        let e = Events::default();
        let sink = e.0.clone();
        let mut rx = fwd.subscribe();
        tokio::spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(ev) => sink.lock().unwrap().push(ev),
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                    Err(_) => return,
                }
            }
        });
        e
    }

    fn all(&self) -> Vec<ForwardEvent> {
        self.0.lock().unwrap().clone()
    }

    fn started(&self, port: u16) -> Vec<bool> {
        self.all()
            .into_iter()
            .filter_map(|e| match e {
                ForwardEvent::Started {
                    forward, notify, ..
                } if forward.remote == port => Some(notify),
                _ => None,
            })
            .collect()
    }

    async fn until(&self, what: &str, secs: u64, ok: impl Fn(&[ForwardEvent]) -> bool) {
        let end = Instant::now() + Duration::from_secs(secs);
        while !ok(&self.all()) {
            assert!(
                Instant::now() < end,
                "timed out waiting for {what}: {:?}",
                self.all()
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

async fn until_port(
    fwd: &Forwarder,
    what: &str,
    secs: u64,
    ok: impl Fn(&PortInfo) -> bool,
    port: u16,
) -> PortInfo {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(p) = fwd.ports().into_iter().find(|p| p.port == port)
            && ok(&p)
        {
            return p;
        }
        assert!(
            Instant::now() < end,
            "timed out waiting for {what}: {:?}",
            fwd.ports()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn local_of(fwd: &Forwarder, remote: u16) -> u16 {
    fwd.forwards()
        .into_iter()
        .find(|f| f.remote == remote)
        .map(|f| f.local_port())
        .unwrap_or_else(|| panic!("no forward of {remote}: {:?}", fwd.forwards()))
}

/// T015/T021 on the real Linux source: dev servers in sessions are
/// forwarded and notified; a URL forwards before listening and notifies
/// once it listens; a `setsid` daemon keeps its session; noise is listed,
/// not forwarded.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn sessions_servers_are_detected_attributed_and_forwarded() {
    let r = root("ports");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let c = endpoint_client(socket).await.unwrap();
    assert!(c.has_ports());
    let fwd = Forwarder::new(c.clone(), HostKind::Remote, true);
    let ev = Events::follow(&fwd);
    // An outside listener, already open: listed with a reason, never forwarded.
    let outside = free_port();
    let _outside = Echo::start("127.0.0.1", outside);

    let (a, b, url_port, d6, eph, short) = (
        free_port(),
        free_port(),
        free_port(),
        free_port(),
        40123,
        free_port(),
    );
    let web = create(
        &c,
        "web",
        &[
            "python3",
            "-m",
            "http.server",
            &a.to_string(),
            "--bind",
            "127.0.0.1",
        ],
    )
    .await;
    let v6 = create(
        &c,
        "v6",
        &[
            "python3",
            "-m",
            "http.server",
            &b.to_string(),
            "--bind",
            "::1",
        ],
    )
    .await;
    let started = Instant::now();
    ev.until("web forwarded and notified", 5, |_| {
        ev.started(a).contains(&true)
    })
    .await;
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
    let p = fwd.ports().into_iter().find(|p| p.port == a).unwrap();
    assert_eq!(
        (p.session, p.attribution, p.process.as_deref()),
        (Some(web.id), Attribution::Process, Some("python3"))
    );
    // The server runs on this computer too: the local port is the next one.
    let la = local_of(&fwd, a);
    assert_ne!(la, a, "the host's port is taken here");
    let page = http_get(la, "/").await.unwrap();
    assert!(page.starts_with("HTTP/1.0 200"), "{page}");
    // ::1 only: the daemon dials it.
    ev.until("v6 forwarded", 5, |_| ev.started(b).contains(&true))
        .await;
    assert_eq!(
        fwd.ports().iter().find(|p| p.port == b).unwrap().session,
        Some(v6.id)
    );
    let page = http_get(local_of(&fwd, b), "/").await.unwrap();
    assert!(page.starts_with("HTTP/1.0 200"), "{page}");

    // A URL printed in bold before anything listens.
    let script = format!(
        "printf 'Local: http://localhost:\\033[1m{url_port}\\033[22m/app\\n'; sleep 2; exec python3 -m http.server {url_port} --bind 127.0.0.2"
    );
    let printed = Instant::now();
    let vite = create(&c, "vite", &["sh", "-c", &script]).await;
    ev.until("announced forward", 3, |_| !ev.started(url_port).is_empty())
        .await;
    assert!(
        printed.elapsed() < Duration::from_millis(1500),
        "{:?}",
        printed.elapsed()
    );
    assert_eq!(ev.started(url_port), [false], "silent while announced");
    let p = fwd
        .ports()
        .into_iter()
        .find(|p| p.port == url_port)
        .unwrap();
    assert_eq!(p.state, PortState::Announced);
    assert_eq!(p.session, Some(vite.id));
    assert_eq!(p.url, Some(format!("http://localhost:{url_port}/app")));
    ev.until("notified once listening", 8, |_| {
        ev.started(url_port) == [false, true]
    })
    .await;

    // A server that leaves the session's tree (setsid, parent exits).
    let daemonized = format!(
        "setsid sh -c 'python3 -m http.server {d6} --bind 127.0.0.1 >/dev/null 2>&1 &'; sleep 30"
    );
    let bg = create(&c, "bg", &["sh", "-c", &daemonized]).await;
    let p = until_port(
        &fwd,
        "setsid server attributed",
        8,
        |p| p.session.is_some(),
        d6,
    )
    .await;
    assert_eq!(
        (p.session, p.attribution),
        (Some(bg.id), Attribution::Process)
    );
    let bg_pid = p.pid.unwrap();

    // Noise: an ephemeral-range server and a listener under 2 s in sessions.
    create(
        &c,
        "tests",
        &[
            "python3",
            "-m",
            "http.server",
            &eph.to_string(),
            "--bind",
            "127.0.0.1",
        ],
    )
    .await;
    // A silent server alive for one second (test servers print nothing).
    create(
        &c,
        "brief",
        &[
            "timeout",
            "1",
            "python3",
            "-c",
            ECHO,
            "127.0.0.1",
            &short.to_string(),
        ],
    )
    .await;
    let p = until_port(&fwd, "ephemeral listed", 5, |_| true, eph).await;
    assert_eq!(p.reason.as_deref(), Some(reason::EPHEMERAL));
    let p = until_port(&fwd, "outside listed", 5, |_| true, outside).await;
    assert_eq!(
        (p.session, p.reason.as_deref()),
        (None, Some(reason::OUTSIDE))
    );
    tokio::time::sleep(Duration::from_secs(3)).await;
    for port in [eph, short, outside] {
        assert!(ev.started(port).is_empty(), "{port} was forwarded");
    }
    // Stopping a server removes its automatic forward and local port.
    c.kill_session(&web.id.to_string()).await.unwrap();
    ev.until("web forward gone", 5, |all| {
        all.iter().any(|e| matches!(e, ForwardEvent::Stopped { remote, why: StopReason::Gone } if *remote == a))
    })
    .await;
    assert!(
        TcpStream::connect((Ipv4Addr::LOCALHOST, la)).await.is_err(),
        "local port closed"
    );
    // SAFETY: ends the setsid server this test started.
    unsafe { libc::kill(bg_pid as i32, libc::SIGKILL) };
    fwd.close().await;
}

/// T008: `port.connect` echoes with half-close both ways, refuses what it
/// must, and carries a large transfer both ways at once (streaming).
#[tokio::test(flavor = "multi_thread")]
async fn port_connect_echoes_and_refuses() {
    let r = root("portc");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let c = endpoint_client(socket).await.unwrap();
    let p = free_port();
    let _echo = Echo::start("::1", p);
    let fwd = Forwarder::new(c.clone(), HostKind::Remote, false);
    let f = fwd.forward(p, LocalPort::Same).await.unwrap();
    assert_eq!(f.origin, Origin::Manual);
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, f.local_port()));
    assert_eq!(echo_through(addr, b"hello").await, b"hello");
    let big: Vec<u8> = (0..8u32 << 20).map(|i| (i % 251) as u8).collect();
    assert!(echo_through(addr, &big).await == big, "8 MiB both ways");
    // 100 parallel connections.
    let mut tasks = Vec::new();
    for i in 0..100u32 {
        tasks.push(tokio::spawn(async move {
            let data = format!("conn {i}").repeat(100);
            assert_eq!(echo_through(addr, data.as_bytes()).await, data.as_bytes());
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }

    // Refusals.
    let refused = |port: u16, address: Option<IpAddr>| {
        let c = c.clone();
        async move {
            let mut st = c.connect_port(port, address).await.unwrap();
            match st.recv().await {
                Some(Err(Error::Stream { message, .. })) => message,
                other => panic!("not refused: {other:?}"),
            }
        }
    };
    let nothing = free_port();
    assert_eq!(
        refused(nothing, None).await,
        format!("nothing accepts connections on port {nothing} (tried 127.0.0.1, ::1)")
    );
    assert!(
        refused(p, Some("10.1.2.3".parse().unwrap()))
            .await
            .contains("is not a loopback address")
    );
    // A port only the daemon (this process) listens on.
    let own = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let own_port = own.local_addr().unwrap().port();
    assert_eq!(
        refused(own_port, None).await,
        format!("port {own_port} belongs to Divider itself")
    );
    let mut bad = c
        .open_stream("port.connect", serde_json::json!({"port": 0}))
        .await
        .unwrap();
    assert!(
        matches!(bad.recv().await, Some(Err(Error::Stream { message, .. })) if message.starts_with("bad port request"))
    );
    fwd.close().await;
    assert!(TcpStream::connect(addr).await.is_err(), "closed listeners");
}

type Fixed = Arc<Mutex<std::io::Result<Vec<(Socket, Owner)>>>>;

fn fixture(d: &divider_core::server::Daemon) -> Fixed {
    let sockets: Fixed = Arc::new(Mutex::new(Ok(Vec::new())));
    d.set_port_source(Box::new(Fixture {
        sockets: sockets.clone(),
        delay: Duration::ZERO,
        scans: Arc::new(AtomicUsize::new(0)),
    }));
    sockets
}

fn sock(port: u16, pid: u32, session: Option<u64>) -> (Socket, Owner) {
    (
        Socket {
            address: "127.0.0.1".parse().unwrap(),
            port,
            uid: Some(1000),
            id: port as u64 * 1_000_000 + pid as u64,
            pid: Some(pid),
            process: Some("node".into()),
        },
        session.map_or(Owner::Outside, Owner::Session),
    )
}

/// T011/T022: the policy on fixture listeners: the first snapshot is
/// silent, later ports notify, removal stops automatic forwards only, stop
/// marks follow the process, the cap pauses and resumes, the switch.
#[tokio::test(flavor = "multi_thread")]
async fn forwarding_policy() {
    let r = root("portp");
    let (d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let c = endpoint_client(socket).await.unwrap();
    let s1 = create(&c, "one", &["sleep", "300"]).await.id;
    let fixed = fixture(&d);
    let base = free_port().min(40000);
    let set = |v: Vec<(Socket, Owner)>| *fixed.lock().unwrap() = Ok(v);
    // Five ports open before the client watches, old enough to be eligible.
    set((0..5)
        .map(|i| sock(base + i, 100 + i as u32, Some(s1)))
        .collect());
    tokio::time::sleep(Duration::from_millis(100)).await;
    let _ = c.list_ports(true).await.unwrap();
    tokio::time::sleep(Duration::from_millis(2100)).await;
    let fwd = Forwarder::new(c.clone(), HostKind::Remote, true);
    let ev = Events::follow(&fwd);
    ev.until("five forwarded", 5, |_| {
        (0..5).all(|i| !ev.started(base + i).is_empty())
    })
    .await;
    assert!(
        (0..5).all(|i| ev.started(base + i) == [false]),
        "first snapshot silent: {:?}",
        ev.all()
    );

    // A new port notifies (after its 2 s).
    let mut now: Vec<_> = (0..5)
        .map(|i| sock(base + i, 100 + i as u32, Some(s1)))
        .collect();
    now.push(sock(base + 5, 200, Some(s1)));
    set(now.clone());
    ev.until("new port notified", 6, |_| ev.started(base + 5) == [true])
        .await;

    // A manual forward survives its port's removal; an automatic one does not.
    let manual = fwd.forward(base + 4, LocalPort::Same).await.unwrap();
    assert_eq!(manual.origin, Origin::Manual);
    now.retain(|(s, _)| s.port != base + 4 && s.port != base + 3);
    set(now.clone());
    ev.until("auto stopped", 5, |all| {
        all.iter().any(|e| matches!(e, ForwardEvent::Stopped { remote, why: StopReason::Gone } if *remote == base + 3))
    })
    .await;
    assert!(
        fwd.forwards().iter().any(|f| f.remote == base + 4),
        "manual kept"
    );

    // Stop marks: kept while the same process listens, cleared for a new one.
    fwd.stop(base);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        !fwd.forwards().iter().any(|f| f.remote == base),
        "stopped stays stopped"
    );
    let p = fwd.ports().into_iter().find(|p| p.port == base).unwrap();
    assert!(fwd.stopped(&p));
    now.retain(|(s, _)| s.port != base);
    now.push(sock(base, 999, Some(s1)));
    set(now.clone());
    ev.until("new process forwarded again", 6, |_| {
        ev.started(base).len() == 2
    })
    .await;

    // Cap: 20 automatic forwards; the 21st is listed, not forwarded.
    for i in 10..40u16 {
        now.push(sock(base + i, 300 + i as u32, Some(s1)));
    }
    set(now.clone());
    ev.until("paused", 8, |all| {
        all.iter().any(|e| matches!(e, ForwardEvent::Paused { .. }))
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let autos = fwd
        .forwards()
        .iter()
        .filter(|f| f.origin == Origin::Auto)
        .count();
    assert_eq!(autos, 20);
    assert!(fwd.paused());
    now.retain(|(s, _)| s.port < base + 10 || s.port >= base + 30);
    set(now.clone());
    ev.until("resumed", 8, |all| {
        all.iter().any(|e| *e == ForwardEvent::Resumed)
    })
    .await;

    // The switch: off forwards nothing new; on forwards silently.
    fwd.set_auto(false).await;
    now.push(sock(base + 50, 500, Some(s1)));
    set(now.clone());
    until_port(&fwd, "listed", 6, |p| p.auto, base + 50).await;
    assert!(ev.started(base + 50).is_empty());
    fwd.set_auto(true).await;
    ev.until("forwarded by the switch", 3, |_| {
        !ev.started(base + 50).is_empty()
    })
    .await;
    assert_eq!(
        ev.started(base + 50),
        [false],
        "the owner's own action is silent"
    );
    fwd.close().await;
}

/// T017 (in-process half): a cut connection keeps the forward and its
/// local port; open connections close; one made during the outage goes
/// through once the client is back.
#[tokio::test(flavor = "multi_thread")]
async fn forwards_survive_a_cut_connection() {
    let r = root("portr");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let net = super::files::Cuttable::new(socket);
    let c = super::files::cuttable_client(net.clone()).await;
    let p = free_port();
    let _echo = Echo::start("127.0.0.1", p);
    let fwd = Forwarder::new(c.clone(), HostKind::Remote, false);
    let f = fwd.forward(p, LocalPort::Same).await.unwrap();
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, f.local_port()));
    // An idle open connection.
    let mut open = TcpStream::connect(addr).await.unwrap();
    open.write_all(b"x").await.unwrap();
    let mut one = [0u8; 1];
    open.read_exact(&mut one).await.unwrap();
    let mut state = c.state();
    net.cut();
    state
        .wait_for(|s| *s != divider_client::ConnectionState::Connected)
        .await
        .unwrap();
    // The open connection is closed.
    let mut rest = Vec::new();
    let closed = tokio::time::timeout(Duration::from_secs(5), open.read_to_end(&mut rest)).await;
    assert!(closed.is_ok(), "open connection closed");
    // A connection made now waits for the reconnect, then goes through.
    let during = tokio::spawn(echo_through(addr, b"during the outage"));
    let got = tokio::time::timeout(Duration::from_secs(15), during)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got, b"during the outage");
    assert_eq!(
        fwd.forwards()[0].local_port(),
        f.local_port(),
        "same local port"
    );
    fwd.close().await;
}
