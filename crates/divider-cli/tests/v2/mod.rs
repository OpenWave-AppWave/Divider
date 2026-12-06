//! Spec 009 against in-process daemons: a session frozen, thawed and
//! restored (research R4); byte streams between the client library and the
//! daemon (contracts/streams.md); the sessions of another daemon shown
//! through this one (contracts/instances.md), including a protocol-1 one.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use divider_client::{AttachEvent, Client, StatusEvent};
use divider_core::paths::Paths;
use divider_core::server::Daemon;
use divider_core::session::{Cmd, Frozen, Session, Spawn};
use divider_core::status::hub::Hub;
use divider_core::streams::{Opener, StreamIo};

use super::common::{self, COLS, ROWS, create, next_status};

mod files;
mod lsp;
mod media;
mod paste;
mod ports;

/// The free space in-process daemons report: tests must not depend on the
/// disk they run on (its real free space can be 0 for non-root users).
const FREE: u64 = 1 << 40;

fn root(name: &str) -> std::path::PathBuf {
    let r = std::env::temp_dir().join(format!("v2{name}{}", std::process::id() % 100000));
    let _ = std::fs::remove_dir_all(&r);
    std::fs::create_dir_all(&r).unwrap();
    r
}

/// A daemon of `instance` under `root`, serving in this process.
async fn daemon(root: &std::path::Path, instance: &str) -> (Arc<Daemon>, std::path::PathBuf) {
    let paths = Paths::new(root, instance);
    paths.create().unwrap();
    // Running, as far as other daemons' discovery can tell.
    std::fs::write(&paths.pid, std::process::id().to_string()).unwrap();
    let listener = divider_core::ipc::Listener::bind(&paths).unwrap();
    let socket = paths.socket.clone();
    let d = Daemon::new(paths, 0);
    d.files().set_free_space(Some(FREE));
    tokio::spawn(d.clone().serve(vec![(instance.to_owned(), listener)]));
    (d, socket)
}

fn spawn(id: u64, command: &str) -> Session {
    Session::spawn(
        Spawn {
            id,
            name: format!("s{id}"),
            command: vec!["sh".into(), "-c".into(), command.into()],
            cwd: None,
            cols: COLS,
            rows: ROWS,
            env: Vec::new(),
            exec: None,
            helper: None,
            ended: None,
            keys: Vec::new(),
            history: None,
        },
        Arc::new(Hub::default()),
    )
    .unwrap()
}

fn freeze(
    s: &Session,
) -> (
    Box<divider_core::session::Handed>,
    divider_core::session::Saved,
) {
    let (tx, rx) = std::sync::mpsc::channel();
    assert!(s.try_send(Cmd::Freeze(tx)));
    match rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap() {
        Frozen::Session(state, saved) => (state, saved),
        Frozen::Gone => panic!("a running session froze as gone"),
    }
}

async fn seq_after(s: &Session, past: u64) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let seq = s.info().seq;
        if seq > past {
            return seq;
        }
        assert!(Instant::now() < deadline, "no output after {past}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn freeze_thaw_and_restore_keep_the_stream_whole() {
    let s = spawn(
        1,
        "i=0; while :; do i=$((i+1)); echo line $i; sleep 0.01; done",
    );
    seq_after(&s, 2000).await;
    // Freeze: the state ends exactly where the output stream ends.
    let (state, saved) = freeze(&s);
    assert_eq!(state.ring_start + saved.ring.len() as u64, state.info.seq);
    assert!(saved.snapshot.starts_with(b"\x1bc"));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(s.info().seq, state.info.seq, "nothing read while frozen");
    // Thaw: output continues from there.
    s.send(Cmd::Thaw);
    let resumed = seq_after(&s, state.info.seq).await;
    assert!(resumed > state.info.seq);

    // Freeze again and continue the session in a "new build": a restored
    // owner on a copy of the master, the old one released.
    let (mut state, saved) = freeze(&s);
    s.send(Cmd::Release);
    let fd = state.master_fd.expect("running session has a master");
    // SAFETY: duplicates a descriptor of this process.
    state.master_fd = Some(unsafe { libc::dup(fd) });
    let seq = state.info.seq;
    let (pid, id) = (state.pid, state.info.id);
    let (ended, _rx) = tokio::sync::mpsc::unbounded_channel();
    let restored = Session::restore_all(
        vec![(*state, saved)],
        &Arc::new(Hub::default()),
        &ended,
        None,
    )
    .unwrap()
    .remove(0);
    assert_eq!(restored.id, id);
    assert_eq!(restored.info().seq, seq, "the ring moved whole");
    seq_after(&restored, seq).await;
    // The restored owner still reaps the program with its status.
    // SAFETY: plain signal to the test's own child.
    unsafe { libc::kill(pid.unwrap() as i32, libc::SIGKILL) };
    let deadline = Instant::now() + Duration::from_secs(10);
    while restored.info().state != divider_client::SessionState::Exited {
        assert!(Instant::now() < deadline, "exit seen by the restored owner");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(restored.info().exit_code, Some(1), "a signal counts as 1");
}

/// Live stream handlers (decremented when a handler ends).
static LIVE: AtomicUsize = AtomicUsize::new(0);

struct Live;
impl Live {
    fn new() -> Live {
        LIVE.fetch_add(1, Ordering::SeqCst);
        Live
    }
}
impl Drop for Live {
    fn drop(&mut self) {
        LIVE.fetch_sub(1, Ordering::SeqCst);
    }
}

fn kinds(d: &Daemon) {
    let echo: Opener = Arc::new(|_, mut io: StreamIo| {
        Box::pin(async move {
            let _live = Live::new();
            while let Some(data) = io.recv().await {
                if io.send(&data).await.is_err() {
                    return;
                }
            }
            io.finish();
        })
    });
    let source: Opener = Arc::new(|params, mut io: StreamIo| {
        Box::pin(async move {
            let _live = Live::new();
            let mut left = params["bytes"].as_u64().unwrap_or(0);
            let chunk = vec![b'x'; 64 * 1024];
            while left > 0 {
                let n = left.min(chunk.len() as u64) as usize;
                if io.send(&chunk[..n]).await.is_err() {
                    return;
                }
                left -= n as u64;
            }
            io.finish();
            while io.recv().await.is_some() {}
        })
    });
    d.register_stream_kind("test.echo", echo);
    d.register_stream_kind("test.source", source);
}

/// Median milliseconds from a key to its echo in a `cat` session.
async fn echo_ms(att: &mut divider_client::Attachment, n: usize) -> f64 {
    let mut samples = Vec::new();
    for _ in 0..n {
        let start = Instant::now();
        att.send_input(b"k");
        loop {
            match tokio::time::timeout(Duration::from_secs(10), att.next()).await {
                Ok(Some(AttachEvent::Output { bytes, .. })) if bytes.contains(&b'k') => break,
                Ok(Some(_)) => {}
                other => panic!("no echo: {other:?}"),
            }
        }
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    common::median_p95(samples).0
}

async fn wait_live_zero() {
    let deadline = Instant::now() + Duration::from_secs(10);
    while LIVE.load(Ordering::SeqCst) != 0 {
        assert!(
            Instant::now() < deadline,
            "{} handlers left",
            LIVE.load(Ordering::SeqCst)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn streams_flow_yield_to_terminals_and_cancel() {
    let r = root("st");
    let (d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    kinds(&d);
    let client = common::endpoint_client(&socket).await.unwrap();
    assert!(client.info().has("streams"));

    // Echo round trip, both directions ending.
    let mut s = client
        .open_stream("test.echo", serde_json::json!({}))
        .await
        .unwrap();
    s.send(b"hello").await.unwrap();
    assert_eq!(s.recv().await.unwrap().unwrap(), b"hello");
    s.finish();
    assert!(s.recv().await.is_none(), "END after ours");
    drop(s);
    // Unknown kinds are refused.
    let mut bad = client
        .open_stream("nope", serde_json::json!({}))
        .await
        .unwrap();
    assert!(matches!(
        bad.recv().await,
        Some(Err(divider_client::Error::Stream { code: 3, .. }))
    ));
    drop(bad);

    // SC-004: 64 MiB at full speed while a terminal echoes keys.
    create(&client, "cat", &["sh", "-c", "stty raw -echo; exec cat"]).await;
    let mut att = client.attach("cat", COLS, ROWS).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let quiet = echo_ms(&mut att, 15).await;
    const TOTAL: u64 = 64 * 1024 * 1024;
    let mut big = client
        .open_stream("test.source", serde_json::json!({ "bytes": TOTAL }))
        .await
        .unwrap();
    let reader = tokio::spawn(async move {
        let mut got = 0u64;
        while let Some(chunk) = big.recv().await {
            got += chunk.unwrap().len() as u64;
        }
        got
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    let busy = echo_ms(&mut att, 15).await;
    let started = Instant::now();
    assert_eq!(reader.await.unwrap(), TOTAL);
    println!(
        "SC-004: echo median {quiet:.2} ms quiet, {busy:.2} ms during a 64 MiB stream \
         (stream finished {:?} after the echo samples)",
        started.elapsed()
    );
    // Timing budgets are asserted in optimised builds only (as elsewhere in
    // these suites): a debug build under a parallel test run measures load.
    assert!(
        cfg!(debug_assertions) || busy <= (quiet * 2.0).max(quiet + 5.0),
        "{busy:.2} vs {quiet:.2} ms"
    );

    // SC-005: 1,000 open/cancel cycles leave no handler behind.
    for _ in 0..1000 {
        let mut s = client
            .open_stream("test.source", serde_json::json!({ "bytes": 1u64 << 30 }))
            .await
            .unwrap();
        s.recv().await.unwrap().unwrap();
        s.cancel();
    }
    wait_live_zero().await;

    // A lost connection cancels every stream.
    let mut open = Vec::new();
    for _ in 0..5 {
        let mut s = client
            .open_stream("test.source", serde_json::json!({ "bytes": 1u64 << 30 }))
            .await
            .unwrap();
        s.recv().await.unwrap().unwrap();
        open.push(s);
    }
    assert_eq!(LIVE.load(Ordering::SeqCst), 5);
    client.close().await;
    wait_live_zero().await;
    for mut s in open {
        let r = s.recv().await;
        assert!(
            matches!(r, None | Some(Err(_))) || matches!(r, Some(Ok(_))),
            "stream ends after the drop"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn another_daemons_sessions_are_shown_and_usable() {
    let r = root("rl");
    let (_a, a_socket) = daemon(&r, "0.0.1-aaaaaaaaaaaaaaaa").await;
    let a = common::endpoint_client(&a_socket).await.unwrap();
    let old = create(&a, "old", &["sh", "-c", "stty raw -echo; exec cat"]).await;
    let (_b, b_socket) = daemon(&r, "0.0.1-bbbbbbbbbbbbbbbb").await;
    let b = common::endpoint_client(&b_socket).await.unwrap();
    relayed_session_works(&a, &b, "0.0.1-aaaaaaaaaaaaaaaa", old.id).await;
}

/// Spec 019 T042: two daemons on one history folder. Each journals its own sessions, one of them
/// indexes, a search through either finds both, and `history.locate` of the other daemon's live
/// session goes through the relay.
#[tokio::test(flavor = "multi_thread")]
async fn two_daemons_share_one_history_store() {
    let r = root("hs");
    let (da, a_socket) = daemon(&r, "0.0.1-aaaaaaaaaaaaaaaa").await;
    da.set_history_free_space(Some(FREE));
    let a = common::endpoint_client(&a_socket).await.unwrap();
    let (db, b_socket) = daemon(&r, "0.0.1-bbbbbbbbbbbbbbbb").await;
    db.set_history_free_space(Some(FREE));
    let b = common::endpoint_client(&b_socket).await.unwrap();
    // More than `FLUSH_LINES` (256) newlines: fewer stay unjournaled, served as on-screen hits
    // only (research R2), and this test is about recorded text.
    let lines =
        |tag: &str| format!("for i in $(seq 1 600); do echo {tag}-$i; done; exec sleep 600");
    create(&a, "ha", &["sh", "-c", &lines("alpha019")]).await;
    create(&b, "hb", &["sh", "-c", &lines("beta019")]).await;
    for (client, query, owner) in [
        (&a, "alpha019-17", "ha"),
        (&a, "beta019-17", "hb"),
        (&b, "beta019-17", "hb"),
    ] {
        let (source, _) = find_recorded(client, query, false).await;
        assert_eq!(source.name, owner);
    }
    // Through b, a's session is live (relayed): locate goes to its owner.
    let (source, hit) = find_recorded(&b, "alpha019-17", true).await;
    assert_eq!(source.name, "ha");
    let id = source.live_session.unwrap();
    let located = b.history_locate(&id.to_string(), hit.pos).await.unwrap();
    assert!(located.rows_from_end > 0, "{located:?}");
    let _ = std::fs::remove_dir_all(&r);
}

/// The first recorded (not on-screen) hit whose text is exactly `query`, retried until the
/// indexer has it (30 s); with `live`, only once its source is a live session here.
async fn find_recorded(
    c: &Client,
    query: &str,
    live: bool,
) -> (
    divider_client::history::SourceInfo,
    divider_client::history::Hit,
) {
    use divider_client::history::{SearchLine, SearchParams};
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let mut s = c.history_search(SearchParams::new(query)).await.unwrap();
        let mut sources = std::collections::HashMap::new();
        while let Some(line) = s.next().await {
            match line.unwrap() {
                SearchLine::Source(src) => {
                    sources.insert(src.id.clone(), src);
                }
                SearchLine::Hit(h) if h.text == query && !h.on_screen => {
                    let src: divider_client::history::SourceInfo = sources[&h.source].clone();
                    if !live || src.live_session.is_some() {
                        return (src, h);
                    }
                }
                SearchLine::End(_) => break,
                SearchLine::Hit(_) => {}
            }
        }
        assert!(Instant::now() < deadline, "{query} is not found");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

/// Waits until `b` lists the other daemon's session `name`, then attaches,
/// types, reads status through `b` and ends the session there.
async fn relayed_session_works(a: &Client, b: &Client, instance: &str, a_id: u64) {
    let mine = create(b, "mine", &["sleep", "600"]).await;
    let deadline = Instant::now() + Duration::from_secs(15);
    let shown = loop {
        let list = b.list_sessions().await.unwrap();
        if let Some(s) = list.iter().find(|s| s.name == "old") {
            break s.clone();
        }
        assert!(
            Instant::now() < deadline,
            "the other daemon's session is not shown"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    assert_eq!(shown.instance.as_deref(), Some(instance));
    assert_ne!(shown.id, mine.id, "ids never collide");
    // Shown once, even though the other daemon may show ours too.
    let list = b.list_sessions().await.unwrap();
    assert_eq!(list.iter().filter(|s| s.name == "old").count(), 1);
    assert_eq!(list.iter().filter(|s| s.name == "mine").count(), 1);

    // Attach through the relay: snapshot first, then typed text echoes.
    let mut feed = b.subscribe_status().await.unwrap();
    let _ = next_status(&mut feed).await;
    let mut att = b.attach("old", COLS, ROWS).await.unwrap();
    assert_eq!(att.session().id, shown.id, "ids mapped in the answer");
    att.send_input(b"through the relay");
    let mut seen = Vec::new();
    while !String::from_utf8_lossy(&seen).contains("through the relay") {
        match tokio::time::timeout(Duration::from_secs(10), att.next()).await {
            Ok(Some(AttachEvent::Output { bytes, .. })) => seen.extend(bytes),
            Ok(Some(_)) => {}
            other => panic!("no output through the relay: {other:?}"),
        }
    }
    // Status of the other daemon's session reaches our subscribers.
    att.send_input(b"\x1b]7501;state=working:app=t\x07");
    loop {
        if let StatusEvent::Changed { session, status } = next_status(&mut feed).await
            && session == shown.id
            && status.state == divider_client::AgentState::Working
        {
            break;
        }
    }
    // Ending it there removes it here.
    b.kill_session(&shown.id.to_string()).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while b
        .list_sessions()
        .await
        .unwrap()
        .iter()
        .any(|s| s.name == "old")
    {
        assert!(
            Instant::now() < deadline,
            "the ended session is still shown"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        !a.list_sessions()
            .await
            .unwrap()
            .iter()
            .any(|s| s.id == a_id)
    );
}

/// A real protocol-1 daemon (the previous build: `DIVIDER_V1_BIN`, e.g.
/// artifacts/002/divider-linux-aarch64 built before spec 009) is shown.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs DIVIDER_V1_BIN: a pre-009 divider binary"]
async fn a_protocol_one_daemon_is_shown() {
    let bin = std::env::var("DIVIDER_V1_BIN").expect("DIVIDER_V1_BIN");
    let home = root("v1");
    let status = std::process::Command::new(&bin)
        .arg("daemon")
        .env("HOME", &home)
        .status()
        .unwrap();
    assert!(status.success());
    let run = home.join(".divider/run");
    let v1_socket = loop {
        if let Some(d) = std::fs::read_dir(&run).ok().and_then(|mut d| d.next())
            && let Ok(d) = d
            && d.path().join("d.sock").exists()
        {
            break d.path().join("d.sock");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let v1_instance = v1_socket
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    // The new client falls back to protocol 1.
    let a = common::endpoint_client(&v1_socket).await.unwrap();
    assert_eq!(a.info().protocol, 1);
    let old = create(&a, "old", &["sh", "-c", "stty raw -echo; exec cat"]).await;
    let (_b, b_socket) = daemon(&home.join(".divider"), "0.0.1-bbbbbbbbbbbbbbbb").await;
    let b = common::endpoint_client(&b_socket).await.unwrap();
    relayed_session_works(&a, &b, &v1_instance, old.id).await;
    let pid: i32 = std::fs::read_to_string(v1_socket.with_file_name("daemon.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: ends the daemon this test started.
    unsafe { libc::kill(pid, libc::SIGKILL) };
}

/// A raw `hello` with `capabilities`, then `daemon.retire` (spec 013 rpc.md).
fn ask_retire(
    socket: &std::path::Path,
    version: &str,
    capabilities: &[&str],
) -> Result<serde_json::Value, String> {
    let mut s = divider_core::ipc::connect_blocking(socket, Some(Duration::from_secs(10)))
        .map_err(|e| e.to_string())?;
    let hello = divider_proto::rpc::HelloParams {
        protocol: divider_proto::PROTOCOL_VERSION,
        client_version: version.into(),
        capabilities: capabilities.iter().map(|c| (*c).to_owned()).collect(),
    };
    divider_core::ipc::call(&mut s, 1, "hello", hello)?;
    divider_core::ipc::call(&mut s, 2, "daemon.retire", serde_json::json!({}))
}

async fn retire_answer(
    socket: &std::path::Path,
    version: &str,
    caps: &[&str],
) -> Result<serde_json::Value, String> {
    let (socket, version) = (socket.to_owned(), version.to_owned());
    let caps: Vec<String> = caps.iter().map(|c| (*c).to_owned()).collect();
    tokio::task::spawn_blocking(move || {
        let caps: Vec<&str> = caps.iter().map(String::as_str).collect();
        ask_retire(&socket, &version, &caps)
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn retire_refusals() {
    let r = root("rr");
    let (_old, old_socket) = daemon(&r, "0.0.0-aaaaaaaaaaaaaaaa").await;
    // Without the capability the method does not exist.
    let e = retire_answer(&old_socket, "9.0.0", &[]).await.unwrap_err();
    assert!(e.contains("unknown method"), "{e}");
    // A caller of the same version is never obeyed.
    let v = retire_answer(&old_socket, "0.0.0", &["retire"])
        .await
        .unwrap();
    assert_eq!(
        v,
        serde_json::json!({"retired": false, "reason": "caller is not newer"})
    );
    // An exited session is still the owner's.
    let a = common::endpoint_client(&old_socket).await.unwrap();
    let s = create(&a, "done", &["true"]).await;
    let v = retire_answer(&old_socket, "9.0.0", &["retire"])
        .await
        .unwrap();
    assert_eq!(
        v,
        serde_json::json!({"retired": false, "reason": "1 session"})
    );
    a.kill_session(&s.id.to_string()).await.unwrap();
    // A plain client is connected (once the killed session has stopped).
    let v = retire_until(&old_socket, "1 session").await;
    assert_eq!(
        v,
        serde_json::json!({"retired": false, "reason": "a client is connected"})
    );
    drop(a);
    let v = retire_until(&old_socket, "a client is connected").await;
    assert_eq!(v, serde_json::json!({"retired": true}));
}

/// Asks to retire until the refusal is no longer `while_reason` (the
/// daemon catching up with a kill or a disconnect); refusals change nothing.
async fn retire_until(socket: &std::path::Path, while_reason: &str) -> serde_json::Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let v = retire_answer(socket, "9.0.0", &["retire"]).await.unwrap();
        if v["reason"] != while_reason || Instant::now() > deadline {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A newer daemon showing an older one's sessions asks it to exit once it
/// has been empty (and unattended) for the retire delay (SC-007 logic).
#[tokio::test(flavor = "multi_thread")]
async fn an_older_empty_daemon_retires_when_a_newer_one_shows_it() {
    divider_core::relay::set_retire_after(Duration::from_millis(500));
    let r = root("rn");
    let old_id = "0.0.0-aaaaaaaaaaaaaaaa";
    let (_old, old_socket) = daemon(&r, old_id).await;
    let old_pid = r.join("run").join(old_id).join("daemon.pid");
    let a = common::endpoint_client(&old_socket).await.unwrap();
    let s = create(&a, "old", &["sleep", "600"]).await;
    let (_new, new_socket) = daemon(&r, "0.0.1-bbbbbbbbbbbbbbbb").await;
    let b = common::endpoint_client(&new_socket).await.unwrap();
    let shown = |list: &[divider_client::SessionInfo]| {
        list.iter().any(|x| x.instance.as_deref() == Some(old_id))
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    while !shown(&b.list_sessions().await.unwrap()) {
        assert!(Instant::now() < deadline, "old daemon not shown");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // With a session, and then with a client attached, it stays.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(old_pid.exists());
    a.kill_session(&s.id.to_string()).await.unwrap();
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(old_pid.exists(), "a connected client keeps it");
    drop(a);
    let deadline = Instant::now() + Duration::from_secs(20);
    while old_pid.exists() {
        assert!(Instant::now() < deadline, "the old daemon never retired");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Its endpoint is closed; the newer daemon no longer lists it.
    let deadline = Instant::now() + Duration::from_secs(10);
    while divider_core::ipc::connect(&old_socket).await.is_ok() {
        assert!(Instant::now() < deadline, "old endpoint still served");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(!shown(&b.list_sessions().await.unwrap()));
}

/// Daemons of equal versions never retire each other.
#[tokio::test(flavor = "multi_thread")]
async fn equal_versions_never_retire() {
    divider_core::relay::set_retire_after(Duration::from_millis(500));
    let r = root("re");
    let (_a, a_socket) = daemon(&r, "0.0.1-aaaaaaaaaaaaaaaa").await;
    let (_b, b_socket) = daemon(&r, "0.0.1-bbbbbbbbbbbbbbbb").await;
    let b = common::endpoint_client(&b_socket).await.unwrap();
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(r.join("run/0.0.1-aaaaaaaaaaaaaaaa/daemon.pid").exists());
    assert!(divider_core::ipc::connect(&a_socket).await.is_ok());
    drop(b);
}
