//! Spec 016 against an in-process daemon through the client library: the
//! `lsp.*` calls, `LspConn` requests, cancel on drop, events, `ApplyEdit` →
//! `respond`, the reconnect rule (same server, cached diagnostics), and the
//! protocol-1 / no-`lsp` boundary. The language server is the testkit's
//! fake, run by re-executing this test binary.

use std::path::{Path, PathBuf};
use std::time::Duration;

use divider_client::lsp::{ServerState, path_to_uri};
use divider_client::{Client, Error, LspEvent, StopTarget, code};
use divider_core::lsp::TestOptions;
use divider_core::lsp::env::LoginEnv;
use divider_core::testkit::fake_lsp;
use divider_proto::fs::HostPlatform;
use serde_json::{Value, json};

use super::{daemon, root};
use crate::common::endpoint_client;

const WAIT: Duration = Duration::from_secs(15);

/// A daemon whose language servers are the fake one, and a project.
async fn setup(
    name: &str,
    script: Value,
) -> (
    Client,
    std::sync::Arc<divider_core::server::Daemon>,
    PathBuf,
) {
    let r = root(name);
    let (d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let settings = r.join("settings.toml");
    std::fs::write(
        &settings,
        format!(
            "[lsp.servers.fake]\ncommand = [{:?}, {:?}]\nlanguages = [\"rust\"]\n",
            std::env::current_exe().unwrap().to_string_lossy(),
            fake_lsp::ARG
        ),
    )
    .unwrap();
    d.lsp().set_test_options(
        Some(settings),
        TestOptions {
            env: Some(LoginEnv {
                vars: std::env::vars_os().collect(),
                fallback: false,
            }),
            ..Default::default()
        },
    );
    let proj = r.join("proj");
    std::fs::create_dir_all(proj.join(".git")).unwrap();
    std::fs::write(proj.join(fake_lsp::SCRIPT), script.to_string()).unwrap();
    let c = endpoint_client(&socket).await.unwrap();
    (c, d, proj)
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

async fn next(
    events: &mut tokio::sync::mpsc::Receiver<LspEvent>,
    pred: impl Fn(&LspEvent) -> bool,
) -> LspEvent {
    loop {
        let ev = tokio::time::timeout(WAIT, events.recv())
            .await
            .expect("an event in time")
            .expect("events open");
        if pred(&ev) {
            return ev;
        }
    }
}

fn ready(ev: &LspEvent) -> bool {
    matches!(ev, LspEvent::Status(s) if s.state == ServerState::Ready)
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn conn_requests_events_and_apply_edit() {
    let (c, _d, proj) = setup(
        "lspc",
        json!({"diagnostics": true, "apply_edit_on_command": true, "record": "rec.jsonl",
            "hold": ["textDocument/completion"]}),
    )
    .await;
    assert!(c.has_lsp());
    let main = proj.join("main.rs");
    std::fs::write(&main, "fn main() {}\nsecond\n").unwrap();
    let r = c.lsp_resolve(&[s(&main)]).await.unwrap();
    assert_eq!(r[0].server.as_deref(), Some("fake"));
    assert_eq!(r[0].root.as_deref(), Some(s(&proj).as_str()));
    assert_eq!(
        c.lsp_lines(&[(s(&main), 1)]).await.unwrap(),
        [Some("second".to_owned())]
    );
    let mut conn = c.open_lsp("fake", &s(&proj)).await.unwrap();
    let mut events = conn.events();
    next(&mut events, ready).await;
    let uri = path_to_uri(&s(&main), HostPlatform::Unix);
    conn.notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": uri, "languageId": "rust", "version": 1, "text": "fn main() {}"}}),
    )
    .unwrap();
    let d = next(&mut events, |e| matches!(e, LspEvent::Diagnostics(_))).await;
    let LspEvent::Diagnostics(d) = d else {
        unreachable!()
    };
    assert_eq!(d["uri"], uri.as_str());
    let hover = conn
        .request("textDocument/hover", json!({"textDocument": {"uri": uri}}))
        .await
        .unwrap();
    assert_eq!(hover["method"], "textDocument/hover");
    // A method outside the allowlist: the daemon's error.
    let e = conn
        .request("textDocument/semanticTokens/full", json!({}))
        .await
        .unwrap_err();
    assert!(matches!(
        e,
        divider_client::LspError::Rpc { code: -32601, .. }
    ));
    // A dropped request sends $/cancelRequest (the fake never answers
    // completion, so the daemon still has it pending and forwards the cancel).
    {
        let f = conn.request("textDocument/completion", json!({}));
        let _ = tokio::time::timeout(Duration::from_millis(1), f).await;
    }
    // applyEdit: forwarded to this stream after its command; the answer reaches the server.
    let cmd = conn.request("workspace/executeCommand", json!({"command": "x"}));
    let (r, ev) = tokio::join!(
        cmd,
        next(&mut events, |e| matches!(e, LspEvent::ApplyEdit { .. }))
    );
    r.unwrap();
    let LspEvent::ApplyEdit { id, .. } = ev else {
        unreachable!()
    };
    conn.respond(id, Ok(json!({"applied": true}))).unwrap();
    let rec = proj.join("rec.jsonl");
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let text = std::fs::read_to_string(&rec).unwrap_or_default();
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let applied = lines
            .iter()
            .any(|m| m["id"] == "edit-1" && m["result"]["applied"] == true);
        let cancelled = lines.iter().any(|m| m["method"] == "$/cancelRequest");
        if applied && cancelled {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{text}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // list / stop: status stopped, then the stream ends (Closed(None)).
    let servers = c.lsp_list().await.unwrap();
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].streams, 1);
    assert_eq!(c.lsp_stop(StopTarget::All).await.unwrap(), 1);
    next(
        &mut events,
        |e| matches!(e, LspEvent::Status(s) if s.state == ServerState::Stopped),
    )
    .await;
    assert!(matches!(
        next(&mut events, |e| matches!(e, LspEvent::Closed(_))).await,
        LspEvent::Closed(None)
    ));
    let e = c.lsp_stop(StopTarget::Id(42)).await.unwrap_err();
    assert!(matches!(e, Error::Rpc(r) if r.code == code::LSP_NO_SERVER));
    // Refusals come back as RPC errors.
    let e = c.open_lsp("nope", &s(&proj)).await.err().unwrap();
    assert!(matches!(e, Error::Rpc(r) if r.code == code::INVALID_PARAMS));
    let e = c
        .open_lsp("fake", &s(&proj.join("missing")))
        .await
        .err()
        .unwrap();
    assert!(matches!(e, Error::Rpc(r) if r.code == code::FS_NOT_FOUND));
}

/// SC-005 on one connection: a stream that ends (as at a cut connection)
/// leaves the server running; the next stream gets the same process and
/// the cached diagnostics at once.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn reattach_gets_the_warm_server_and_cached_diagnostics() {
    let (c, _d, proj) = setup("lspr", json!({"diagnostics": true})).await;
    let uri = path_to_uri(&s(&proj.join("a.rs")), HostPlatform::Unix);
    let mut conn = c.open_lsp("fake", &s(&proj)).await.unwrap();
    let mut events = conn.events();
    next(&mut events, ready).await;
    conn.notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": uri, "languageId": "rust", "version": 1, "text": "x"}}),
    )
    .unwrap();
    next(&mut events, |e| matches!(e, LspEvent::Diagnostics(_))).await;
    let pid = c.lsp_list().await.unwrap()[0].pid;
    drop(conn);
    let mut conn = c.open_lsp("fake", &s(&proj)).await.unwrap();
    let mut events = conn.events();
    next(&mut events, ready).await;
    let d = next(&mut events, |e| matches!(e, LspEvent::Diagnostics(_))).await;
    let LspEvent::Diagnostics(d) = d else {
        unreachable!()
    };
    assert_eq!(d["uri"], uri.as_str(), "cached diagnostics replayed");
    assert_eq!(c.lsp_list().await.unwrap()[0].pid, pid, "same process");
    conn.close();
    assert!(matches!(
        next(&mut events, |e| matches!(e, LspEvent::Closed(_))).await,
        LspEvent::Closed(None)
    ));
}

/// T040: a relay between two daemons carries sessions, never language
/// servers: with the relay up, `lsp.*` through B neither lists nor stops
/// A's server, and B starts its own process for the same root.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn language_servers_never_cross_a_relay() {
    let (a, _da, proj) = setup("lspx", json!({})).await;
    let r = proj.parent().unwrap().to_path_buf();
    let mut conn = a.open_lsp("fake", &s(&proj)).await.unwrap();
    let mut events = conn.events();
    next(&mut events, ready).await;
    crate::common::create(&a, "old", &["sleep", "600"]).await;
    let (db, b_socket) = daemon(&r, "0.0.1-bbbbbbbbbbbbbbbb").await;
    db.lsp().set_test_options(
        Some(r.join("settings.toml")),
        TestOptions {
            env: Some(LoginEnv {
                vars: std::env::vars_os().collect(),
                fallback: false,
            }),
            ..Default::default()
        },
    );
    let b = endpoint_client(&b_socket).await.unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    while !b
        .list_sessions()
        .await
        .unwrap()
        .iter()
        .any(|s| s.name == "old")
    {
        assert!(std::time::Instant::now() < deadline, "the relay is not up");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        b.lsp_list().await.unwrap().is_empty(),
        "A's server not shown"
    );
    assert_eq!(b.lsp_stop(StopTarget::All).await.unwrap(), 0);
    let a_pid = a.lsp_list().await.unwrap()[0].pid;
    assert!(a_pid.is_some(), "A's server untouched");
    let mut conn_b = b.open_lsp("fake", &s(&proj)).await.unwrap();
    let mut events_b = conn_b.events();
    next(&mut events_b, ready).await;
    assert_ne!(b.lsp_list().await.unwrap()[0].pid, a_pid, "B's own process");
    a.kill_session("old").await.unwrap();
    b.lsp_stop(StopTarget::All).await.unwrap();
    a.lsp_stop(StopTarget::All).await.unwrap();
}

/// Protocol-1 connections and connections without `lsp` get no `lsp.*`.
#[tokio::test(flavor = "multi_thread")]
async fn no_lsp_without_the_capability() {
    let r = root("lspp");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    tokio::task::spawn_blocking(move || {
        for (protocol, caps) in [
            (1u32, vec![]),
            (2, vec!["streams".to_owned(), "files".to_owned()]),
        ] {
            let mut st =
                divider_core::ipc::connect_blocking(&socket, Some(Duration::from_secs(10)))
                    .unwrap();
            let hello = divider_proto::rpc::HelloParams {
                protocol,
                client_version: "0.0.1".into(),
                capabilities: caps,
            };
            divider_core::ipc::call(&mut st, 1, "hello", hello).unwrap();
            let e = divider_core::ipc::call(&mut st, 2, "lsp.list", json!({})).unwrap_err();
            assert!(e.contains("unknown method"), "{e}");
        }
    })
    .await
    .unwrap();
}
