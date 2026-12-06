//! The ports table on a fixture source: eligibility, announcements,
//! publication, polling and back-off (spec 018 T006, T021).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use divider_proto::Frame;
use divider_proto::ports::{Attribution, PortState, reason};
use divider_proto::rpc::{Message, method};

use super::attribution::Ctx;
use super::scan::{Fixture, Socket};
use super::*;

type Sockets = Arc<Mutex<std::io::Result<Vec<(Socket, Owner)>>>>;

fn sock(id: u64, addr: &str, port: u16, pid: Option<u32>) -> Socket {
    Socket {
        address: addr.parse().unwrap(),
        port,
        uid: Some(1000),
        id,
        pid,
        process: pid.map(|_| "node".into()),
    }
}

struct Setup {
    ports: Arc<Ports>,
    sockets: Sockets,
    scans: Arc<AtomicUsize>,
}

fn setup(sessions: &[u64], delay: Duration) -> Setup {
    let sockets: Sockets = Arc::new(Mutex::new(Ok(Vec::new())));
    let scans = Arc::new(AtomicUsize::new(0));
    let source = Fixture {
        sockets: sockets.clone(),
        delay,
        scans: scans.clone(),
    };
    let ctx = Ctx {
        sessions: sessions
            .iter()
            .map(|s| (*s, None))
            .collect::<HashMap<_, _>>(),
        ..Ctx::default()
    };
    let ports = Ports::new(Box::new(source), Box::new(move || ctx.clone()), "vps-1");
    Setup {
        ports,
        sockets,
        scans,
    }
}

fn set(s: &Sockets, v: Vec<(Socket, Owner)>) {
    *s.lock().unwrap() = Ok(v);
}

#[test]
fn eligibility_table() {
    let t = setup(&[1, 2], Duration::ZERO);
    set(
        &t.sockets,
        vec![
            (sock(1, "127.0.0.1", 3000, Some(10)), Owner::Session(1)),
            (sock(2, "127.0.0.1", 40000, Some(11)), Owner::Session(1)),
            (sock(3, "0.0.0.0", 5432, None), Owner::Foreign),
            (sock(4, "127.0.0.1", 6006, Some(12)), Owner::Outside),
            (sock(5, "127.0.0.1", 8080, None), Owner::Foreign),
            (sock(6, "127.0.0.1", 9000, Some(13)), Owner::Session(99)),
            (sock(7, "127.0.0.1", 9001, Some(14)), Owner::Daemon),
        ],
    );
    // A URL claim on the foreign 8080.
    t.ports.hint(2, 8080, "http://localhost:8080/x".into());
    t.ports.tick(1_000);
    let at = |now| t.ports.infos(now);
    let young = at(1_500);
    assert_eq!(young[&3000].reason.as_deref(), Some(reason::NEW));
    assert!(!young[&3000].auto);
    let p = at(3_000);
    let get = |port: u16| p[&port].clone();
    assert!(get(3000).auto && get(3000).reason.is_none());
    assert_eq!(get(3000).session, Some(1));
    assert_eq!(get(3000).attribution, Attribution::Process);
    assert_eq!(get(3000).process.as_deref(), Some("node"));
    assert_eq!(get(40000).reason.as_deref(), Some(reason::EPHEMERAL));
    assert_eq!(get(5432).reason.as_deref(), Some(reason::FOREIGN));
    assert_eq!(get(6006).reason.as_deref(), Some(reason::OUTSIDE));
    // The claim attributes the foreign listener and makes it eligible.
    assert_eq!(get(8080).session, Some(2));
    assert_eq!(get(8080).attribution, Attribution::Url);
    assert!(get(8080).auto);
    assert_eq!(get(8080).url.as_deref(), Some("http://localhost:8080/x"));
    assert_eq!(get(8080).state, PortState::Listening, "no announced phase");
    // A session that ended: the port loses its session.
    assert_eq!(get(9000).session, None);
    assert_eq!(get(9000).reason.as_deref(), Some(reason::OUTSIDE));
    // The daemon's own socket is never listed.
    assert!(!p.contains_key(&9001));
}

#[test]
fn announced_listening_removed_and_two_listeners() {
    let t = setup(&[1], Duration::ZERO);
    t.ports.hint(1, 5173, "http://localhost:5173/".into());
    let now = crate::now_ms();
    let p = t.ports.infos(now);
    assert_eq!(p[&5173].state, PortState::Announced);
    assert!(p[&5173].auto && p[&5173].addresses.is_empty());
    assert_eq!(p[&5173].attribution, Attribution::Url);
    // Two listeners on one port: one entry, every address, the session's
    // process preferred.
    set(
        &t.sockets,
        vec![
            (sock(1, "172.17.0.1", 5173, None), Owner::Foreign),
            (sock(2, "::1", 5173, Some(20)), Owner::Session(1)),
        ],
    );
    t.ports.tick(now);
    let p = t.ports.infos(now);
    assert_eq!(p[&5173].state, PortState::Listening);
    assert_eq!(p[&5173].addresses, ["172.17.0.1", "::1"]);
    assert_eq!(p[&5173].pid, Some(20));
    assert_eq!(p[&5173].attribution, Attribution::Process);
    set(&t.sockets, Vec::new());
    t.ports.tick(now);
    assert!(t.ports.infos(now).is_empty(), "no re-announcement");
    // A hint for a port that never listens expires after 60 s.
    t.ports.hint(1, 7000, "http://localhost:7000/".into());
    let now = crate::now_ms();
    assert!(t.ports.infos(now + 59_000).contains_key(&7000));
    t.ports.tick(now + 61_000);
    assert!(!t.ports.infos(now + 61_000).contains_key(&7000));
    // Hints go with their session.
    t.ports.hint(1, 7001, "http://localhost:7001/".into());
    t.ports.session_removed(1);
    let p = t.ports.infos(crate::now_ms());
    assert_eq!(p[&7001].session, None, "announced, no session");
}

fn notifications(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<(divider_proto::Priority, Vec<u8>)>,
) -> Vec<(String, serde_json::Value)> {
    let mut out = Vec::new();
    while let Ok((_, bytes)) = rx.try_recv() {
        let (frame, _) = Frame::decode(&bytes).unwrap().unwrap();
        let Frame::Control(json) = frame else {
            continue;
        };
        if let Ok(Message::Notification { method, params }) = Message::decode(&json) {
            out.push((method, params));
        }
    }
    out
}

#[tokio::test]
async fn snapshot_then_changes_and_polling_only_while_watched() {
    let t = setup(&[1], Duration::ZERO);
    set(
        &t.sockets,
        vec![(sock(1, "127.0.0.1", 3000, Some(1)), Owner::Session(1))],
    );
    let (out, mut rx) = tokio::sync::mpsc::unbounded_channel();
    t.ports.subscribe(7, &out).await;
    let got = notifications(&mut rx);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].0, method::PORTS_SNAPSHOT);
    assert_eq!(got[0].1["ports"][0]["port"], 3000);
    assert!(t.ports.polling());
    // A new listener → `changed`; the first one becomes eligible after 2 s.
    set(
        &t.sockets,
        vec![
            (sock(1, "127.0.0.1", 3000, Some(1)), Owner::Session(1)),
            (sock(2, "127.0.0.1", 3001, Some(1)), Owner::Session(1)),
        ],
    );
    tokio::time::sleep(Duration::from_millis(400)).await;
    let got = notifications(&mut rx);
    assert!(
        got.iter()
            .any(|(m, p)| m == method::PORTS_CHANGED && p["port"]["port"] == 3001),
        "{got:?}"
    );
    tokio::time::sleep(Duration::from_millis(2_100)).await;
    let got = notifications(&mut rx);
    assert!(
        got.iter().any(|(m, p)| m == method::PORTS_CHANGED
            && p["port"]["port"] == 3000
            && p["port"]["auto"] == true),
        "{got:?}"
    );
    // Unchanged ports are not repeated.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(notifications(&mut rx).is_empty());
    set(&t.sockets, Vec::new());
    tokio::time::sleep(Duration::from_millis(300)).await;
    let got = notifications(&mut rx);
    assert_eq!(
        got.iter()
            .filter(|(m, _)| m == method::PORTS_REMOVED)
            .count(),
        2
    );
    // Errors: a fresh snapshot with the reason; `list` with an empty table fails.
    *t.sockets.lock().unwrap() = Err(std::io::Error::other("hidepid"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let got = notifications(&mut rx);
    assert!(
        got.iter()
            .any(|(m, p)| m == method::PORTS_SNAPSHOT && p["error"] == "hidepid")
    );
    let e = t.ports.list(true).await.unwrap_err();
    assert_eq!(e.code, divider_proto::rpc::code::PORT_SCAN_FAILED);
    // No subscriber: the poller stops; nothing scans.
    t.ports.unsubscribe(7);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!t.ports.polling());
    let n = t.scans.load(Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(t.scans.load(Ordering::Relaxed), n);
}

#[tokio::test]
async fn list_filters_and_scans_on_demand() {
    let t = setup(&[1], Duration::ZERO);
    set(
        &t.sockets,
        vec![
            (sock(1, "127.0.0.1", 3000, Some(1)), Owner::Session(1)),
            (sock(2, "127.0.0.1", 5432, None), Owner::Foreign),
        ],
    );
    let session_only = t.ports.list(false).await.unwrap();
    assert_eq!(session_only.len(), 1);
    assert_eq!(t.ports.list(true).await.unwrap().len(), 2);
    assert!(!t.ports.polling());
}

#[test]
fn slow_scans_back_off_and_recover() {
    let t = setup(&[], Duration::from_millis(60));
    t.ports.tick(0);
    assert_eq!(
        t.ports.inner.lock().unwrap().interval,
        Duration::from_millis(200)
    );
    t.ports.tick(0);
    t.ports.tick(0);
    t.ports.tick(0);
    t.ports.tick(0);
    t.ports.tick(0);
    assert_eq!(
        t.ports.inner.lock().unwrap().interval,
        Duration::from_secs(5),
        "capped"
    );
}

#[test]
fn handover_state_round_trip_keeps_identity() {
    let t = setup(&[1], Duration::ZERO);
    set(
        &t.sockets,
        vec![(sock(1, "127.0.0.1", 3000, Some(1)), Owner::Session(1))],
    );
    t.ports.tick(1_000);
    t.ports.hint(1, 3000, "http://localhost:3000/app".into());
    t.ports.hint(1, 4000, "http://localhost:4000/".into());
    let handed = t.ports.handed();
    let json = serde_json::to_string(&handed).unwrap();
    let back: Handed = serde_json::from_str(&json).unwrap();
    assert_eq!(back, handed);
    let b = setup(&[1], Duration::ZERO);
    *b.sockets.lock().unwrap() = Ok(vec![(
        sock(1, "127.0.0.1", 3000, Some(1)),
        // B's attribution would differ: the handed owner is kept.
        Owner::Outside,
    )]);
    b.ports.restore(back);
    b.ports.tick(5_000);
    let now = crate::now_ms();
    assert_eq!(b.ports.infos(now), t.ports.infos(now));
    assert_eq!(b.ports.infos(now)[&3000].since_ms, 1_000);
}

/// T031 (SC-003): watched ports on a host with 200 listeners and 1,000
/// connections cost under 1 % of one core over 60 s (asserted in release
/// builds) and under 2 MB.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored; 60 s"]
async fn scan_cost_with_two_hundred_listeners_and_a_thousand_connections() {
    fn cpu_secs() -> f64 {
        // SAFETY: getrusage fills the struct it is given.
        let mut u: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) };
        let s = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
        s(u.ru_utime) + s(u.ru_stime)
    }
    fn rss_kib() -> u64 {
        std::fs::read_to_string("/proc/self/status")
            .unwrap_or_default()
            .lines()
            .find_map(|l| l.strip_prefix("VmRSS:"))
            .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
            .unwrap_or(0)
    }
    let listeners: Vec<std::net::TcpListener> = (0..200)
        .map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    let conns: Vec<std::net::TcpStream> = (0..1000)
        .map(|i| std::net::TcpStream::connect(listeners[i % 200].local_addr().unwrap()).unwrap())
        .collect();
    let ports = Ports::new(scan::platform(), Box::new(Ctx::default), "vps-1");
    let (out, mut rx) = tokio::sync::mpsc::unbounded_channel();
    ports.subscribe(1, &out).await;
    let (cpu, rss) = (cpu_secs(), rss_kib());
    tokio::time::sleep(Duration::from_secs(60)).await;
    let (cpu, grown) = (cpu_secs() - cpu, rss_kib().saturating_sub(rss));
    let listed = ports.inner.lock().unwrap().listeners.len();
    eprintln!(
        "SC-003: {listed} listeners in the table; {:.2} % of a core over 60 s, RSS +{grown} KiB",
        cpu / 60.0 * 100.0
    );
    assert!(listed >= 200);
    if !cfg!(debug_assertions) {
        assert!(cpu / 60.0 < 0.01, "{cpu:.3} s of CPU");
    }
    assert!(grown < 2 << 10, "{grown} KiB");
    while rx.try_recv().is_ok() {}
    drop((conns, listeners));
}
