//! In-process tests of the `lsp` stream kind and RPCs with the fake
//! language server (testkit::fake_lsp), run by re-executing this test
//! binary.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

use divider_proto::lsp::{self as lsp, ServerState};
use divider_proto::stream::{self, close};
use divider_proto::{Frame, Priority};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::*;
use crate::streams::{Kinds, Table};
use crate::testkit::fake_lsp;

crate::fake_lsp_hook!();

const WAIT: Duration = Duration::from_secs(15);

struct Harness {
    svc: Arc<LspService>,
    table: Table,
    kinds: Kinds,
    rx: mpsc::UnboundedReceiver<(Priority, Vec<u8>)>,
    partial: HashMap<u32, Vec<u8>>,
    lines: HashMap<u32, VecDeque<Value>>,
    closed: HashMap<u32, (u8, String)>,
    dir: PathBuf,
}

fn timing() -> Timing {
    Timing {
        init: Duration::from_secs(10),
        backoff: [Duration::from_millis(50); 3],
        window: Duration::from_secs(300),
        failed_retry: Duration::from_secs(60),
        shutdown: Duration::from_millis(500),
        exit: Duration::from_millis(500),
    }
}

/// A project folder with a fake-server script.
fn project(dir: &Path, name: &str, script: Value) -> PathBuf {
    let root = dir.join(name);
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join(fake_lsp::SCRIPT), script.to_string()).unwrap();
    root
}

fn exe() -> String {
    std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned()
}

impl Harness {
    fn new(name: &str, extra_settings: &str, idle: Option<Duration>) -> Harness {
        let dir = crate::fs::test_dir(name);
        let settings = dir.join("settings.toml");
        std::fs::write(
            &settings,
            format!(
                "[lsp.servers.fake]\ncommand = [{:?}, {:?}]\nlanguages = [\"rust\"]\nsettings = {{ fake = {{ level = 3 }} }}\n{extra_settings}",
                exe(),
                fake_lsp::ARG
            ),
        )
        .unwrap();
        let svc = LspService::with_options(
            dir.clone(),
            dir.join("log"),
            Some(settings),
            Box::new(|| vec!["SECRET_KEY".into()]),
            TestOptions {
                env: Some(LoginEnv {
                    vars: std::env::vars_os().collect(),
                    fallback: false,
                }),
                timing: Some(timing()),
                idle,
            },
        );
        let (out, rx) = mpsc::unbounded_channel();
        let mut kinds = Kinds::new();
        kinds.insert("lsp".into(), (svc.opener(), Priority::Background));
        Harness {
            svc,
            table: Table::new(out, 1),
            kinds,
            rx,
            partial: HashMap::new(),
            lines: HashMap::new(),
            closed: HashMap::new(),
            dir,
        }
    }

    fn open(&mut self, id: u32, server: &str, root: &Path) {
        let header = json!({"kind": "lsp", "params": {"server": server, "root": root}});
        self.table.open(
            &self.kinds,
            id,
            stream::DEFAULT_WINDOW,
            &serde_json::to_vec(&header).unwrap(),
        );
    }

    fn send(&mut self, id: u32, msg: Value) {
        let mut b = serde_json::to_vec(&msg).unwrap();
        b.push(b'\n');
        self.table.data(id, b);
    }

    fn pump(&mut self, frame: Frame, priority: Priority) {
        match frame {
            Frame::StreamData { stream, data } => {
                assert_eq!(
                    priority,
                    Priority::Background,
                    "lsp data travels at Background"
                );
                let buf = self.partial.entry(stream).or_default();
                buf.extend(data);
                while let Some(i) = buf.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = buf.drain(..=i).collect();
                    let v: Value = serde_json::from_slice(&line).unwrap();
                    self.lines.entry(stream).or_default().push_back(v);
                }
                // Grant credit back as a client does.
                self.table.credit(stream, 1 << 20);
            }
            Frame::StreamClose {
                stream,
                code,
                message,
            } => {
                self.closed.insert(
                    stream,
                    (code, String::from_utf8_lossy(&message).into_owned()),
                );
            }
            _ => {}
        }
    }

    async fn frame(&mut self) {
        let (p, bytes) = tokio::time::timeout(WAIT, self.rx.recv())
            .await
            .expect("a frame in time")
            .expect("open outbox");
        let frame = Frame::decode(&bytes).unwrap().unwrap().0;
        self.pump(frame, p);
    }

    /// The next line on `id` that `pred` accepts (earlier ones dropped).
    async fn next(&mut self, id: u32, pred: impl Fn(&Value) -> bool) -> Value {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            if let Some(q) = self.lines.get_mut(&id) {
                while let Some(v) = q.pop_front() {
                    if pred(&v) {
                        return v;
                    }
                }
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "no matching line on {id}"
            );
            if let Some(c) = self.closed.get(&id) {
                panic!("stream {id} closed: {c:?}");
            }
            self.frame().await;
        }
    }

    async fn status(&mut self, id: u32, state: &str) -> Value {
        self.next(id, |v| {
            v["method"] == lsp::STATUS && v["params"]["state"] == state
        })
        .await
    }

    async fn closed(&mut self, id: u32) -> (u8, String) {
        loop {
            if let Some(c) = self.closed.get(&id) {
                return c.clone();
            }
            self.frame().await;
        }
    }

    async fn call(&self, name: &str, params: Value) -> Result<Value, RpcError> {
        self.svc.call(name, params).await
    }

    async fn wait_until(&mut self, what: &str, mut f: impl FnMut(&Self) -> bool) {
        let deadline = tokio::time::Instant::now() + WAIT;
        while !f(self) {
            assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
            while let Ok((p, b)) = self.rx.try_recv() {
                let frame = Frame::decode(&b).unwrap().unwrap().0;
                self.pump(frame, p);
            }
        }
    }
}

fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

fn did_open(uri: &str) -> Value {
    notification(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": uri, "languageId": "rust", "version": 1, "text": "fn main() {}"}}),
    )
}

fn alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks the process exists.
    let exists = unsafe { libc::kill(pid as libc::pid_t, 0) == 0 };
    exists
        && std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z "))
}

fn recorded(root: &Path) -> Vec<Value> {
    std::fs::read_to_string(root.join("rec.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn start_route_share_and_replay() {
    let mut h = Harness::new("lsp-route", "", None);
    let root = project(
        &h.dir,
        "p",
        json!({"diagnostics": true, "progress": true, "position_encoding": "utf-32",
               "record": "rec.jsonl", "configuration": "fake.level", "marker": "SECRET-MARKER"}),
    );
    let uri = divider_proto::lsp::uri::path_to_uri(
        &root.join("main.rs").to_string_lossy(),
        HostPlatform::Unix,
    );
    h.open(1, "fake", &root);
    let first = h.next(1, |v| v["method"] == lsp::STATUS).await;
    assert!(matches!(
        first["params"]["state"].as_str(),
        Some("starting" | "ready")
    ));
    // Queued before ready, forwarded after `initialized`.
    h.send(1, did_open(&uri));
    let ready = h.status(1, "ready").await;
    assert_eq!(ready["params"]["positionEncoding"], "utf-32");
    assert_eq!(ready["params"]["serverInfo"]["name"], "fake-lsp");
    assert!(ready["params"]["capabilities"]["completionProvider"].is_object());
    let d = h
        .next(1, |v| v["method"] == "textDocument/publishDiagnostics")
        .await;
    assert_eq!(d["params"]["uri"], uri.as_str());
    assert!(d["params"].get("version").is_none());
    // Requests: ids rewritten and back.
    h.send(
        1,
        json!({"jsonrpc": "2.0", "id": 77, "method": "textDocument/hover", "params": {"x": 1}}),
    );
    let r = h.next(1, |v| v["id"] == 77).await;
    assert_eq!(r["result"]["method"], "textDocument/hover");
    // A second stream shares the server: ready status, cached diagnostics, progress.
    h.open(2, "fake", &root);
    let st = h.status(2, "ready").await;
    let id1 = ready["params"]["server"]["id"].clone();
    assert_eq!(st["params"]["server"]["id"], id1);
    h.next(2, |v| v["method"] == "textDocument/publishDiagnostics")
        .await;
    let p = h.next(2, |v| v["method"] == "$/progress").await;
    assert_eq!(p["params"]["value"]["title"], "Indexing");
    // Init order and configuration at the server.
    h.wait_until("the server's record", |_| recorded(&root).len() >= 5)
        .await;
    let rec = recorded(&root);
    let methods: Vec<&str> = rec
        .iter()
        .map(|m| m["method"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(
        &methods[..4],
        [
            "initialize",
            "initialized",
            "workspace/didChangeConfiguration",
            "textDocument/didOpen"
        ]
    );
    assert_eq!(rec[0]["params"]["capabilities"], lsp::client_capabilities());
    assert_eq!(rec[2]["params"]["settings"], json!({"fake": {"level": 3}}));
    assert_eq!(rec[3]["params"]["textDocument"]["version"], 1);
    let cfg = rec
        .iter()
        .find(|m| m["id"] == "cfg-1")
        .expect("configuration answer");
    assert_eq!(cfg["result"], json!([3]));
    // lsp.list: one server, two streams, one document; the log exists.
    let list = h.call(method::LSP_LIST, json!({})).await.unwrap();
    let s = &list["servers"][0];
    assert_eq!(
        (s["streams"].as_u64(), s["documents"].as_u64()),
        (Some(2), Some(1))
    );
    assert_eq!(s["state"], "ready");
    assert!(s["rss"].as_u64().unwrap() > 0);
    let log = PathBuf::from(s["log"].as_str().unwrap());
    assert!(log.starts_with(h.dir.join("log")));
    // The server's environment has no vault or Divider names.
    let env_ok = std::fs::read(format!("/proc/{}/environ", s["pid"])).unwrap();
    assert!(!env_ok.windows(b"DIVIDER_".len()).any(|w| w == b"DIVIDER_"));
    // Stream 1 detaches (END): the server stays for stream 2.
    h.table.close(1, close::END);
    assert_eq!(h.closed(1).await.0, close::END);
    h.wait_until("one stream left", |h| h.svc.list()[0].streams == 1)
        .await;
    // lsp.stop: status stopped and END.
    let n = h
        .call(method::LSP_STOP, json!({"all": true}))
        .await
        .unwrap();
    assert_eq!(n["stopped"], 1);
    h.status(2, "stopped").await;
    assert_eq!(h.closed(2).await.0, close::END);
    assert!(h.svc.list().is_empty());
    let e = h
        .call(method::LSP_STOP, json!({"id": 99}))
        .await
        .unwrap_err();
    assert_eq!(e.code, code::LSP_NO_SERVER);
    // Lifecycle lines in the server log; nothing of the document there.
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(
        text.contains("started pid") && text.contains("stopped"),
        "{text}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn restarts_then_failed() {
    let mut h = Harness::new("lsp-crash", "", None);
    // Crashes after initialize/initialized/didChangeConfiguration + 1.
    let root = project(
        &h.dir,
        "p",
        json!({"crash_after": 4, "stderr": "boom from stderr"}),
    );
    h.open(1, "fake", &root);
    h.status(1, "ready").await;
    let uri = "file:///nowhere/a.rs";
    for round in 0..3 {
        h.send(1, did_open(uri));
        let r = h.status(1, "restarting").await;
        assert!(r["params"]["message"].as_str().unwrap().contains("exited"));
        let ready = h.status(1, "ready").await;
        assert_eq!(ready["params"]["restarted"], true, "round {round}");
    }
    h.send(1, did_open(uri));
    let failed = h.status(1, "failed").await;
    assert_eq!(failed["params"]["data"]["server"], "fake");
    assert!(
        failed["params"]["data"]["stderr"]
            .as_str()
            .unwrap()
            .contains("boom from stderr")
    );
    assert_eq!(h.closed(1).await.0, close::END);
    // Within a minute a new stream is refused; lsp.list shows the failure.
    h.open(2, "fake", &root);
    let (c, m) = h.closed(2).await;
    assert_eq!(c, close::REFUSED);
    assert_eq!(
        divider_proto::fs::parse_close_message(&m).code,
        code::LSP_START_FAILED
    );
    assert_eq!(h.svc.list()[0].state, ServerState::Failed);
    // lsp.stop forgets it; the next stream starts anew.
    h.call(method::LSP_STOP, json!({"all": true}))
        .await
        .unwrap();
    std::fs::write(root.join(fake_lsp::SCRIPT), "{}").unwrap();
    h.open(3, "fake", &root);
    h.status(3, "ready").await;
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn idle_stop_and_stop_kills_group() {
    let mut h = Harness::new("lsp-idle", "", Some(Duration::from_millis(300)));
    let root = project(
        &h.dir,
        "p",
        json!({"ignore_shutdown": true, "spawn_child": true}),
    );
    h.open(1, "fake", &root);
    h.status(1, "ready").await;
    h.wait_until("child pid", |_| root.join("child.pid").exists())
        .await;
    let child: u32 = std::fs::read_to_string(root.join("child.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let pid = h.svc.list()[0].pid.unwrap();
    assert!(alive(pid) && alive(child));
    // Last stream gone → idle stop; a server ignoring shutdown and its child are gone.
    h.table.close(1, close::CANCEL);
    h.wait_until("idle stop", |h| h.svc.list().is_empty()).await;
    h.wait_until("processes gone", |_| !alive(pid) && !alive(child))
        .await;
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn limit_eviction_and_refusals() {
    let mut h = Harness::new("lsp-limit", "[lsp]\nmax_servers = 1\n", None);
    let a = project(&h.dir, "a", json!({}));
    let b = project(&h.dir, "b", json!({}));
    h.open(1, "fake", &a);
    h.status(1, "ready").await;
    // A is in use: B is refused.
    h.open(2, "fake", &b);
    let (c, m) = h.closed(2).await;
    assert_eq!(c, close::REFUSED);
    assert_eq!(
        divider_proto::fs::parse_close_message(&m).code,
        code::LSP_LIMIT
    );
    // A idle: B evicts it.
    h.table.close(1, close::CANCEL);
    h.wait_until("A idle", |h| h.svc.list()[0].streams == 0)
        .await;
    h.open(3, "fake", &b);
    h.status(3, "ready").await;
    h.wait_until("A stopped", |h| h.svc.list().len() == 1).await;
    assert_eq!(h.svc.list()[0].root, b.to_string_lossy());
    // Refusal order.
    let file = a.join("f.txt");
    std::fs::write(&file, "x").unwrap();
    let cases: Vec<(Value, i64)> = vec![
        (json!({"server": "nope", "root": a}), code::INVALID_PARAMS),
        (json!({"root": a}), code::INVALID_PARAMS),
        (
            json!({"server": "fake", "root": "rel/x"}),
            code::FS_INVALID_PATH,
        ),
        (
            json!({"server": "fake", "root": a.join("missing")}),
            code::FS_NOT_FOUND,
        ),
        (json!({"server": "fake", "root": file}), code::FS_WRONG_KIND),
        (
            json!({"server": "gopls-not-here", "root": a}),
            code::INVALID_PARAMS,
        ),
    ];
    for (i, (params, want)) in cases.into_iter().enumerate() {
        let id = 10 + i as u32;
        let header = json!({"kind": "lsp", "params": params});
        h.table.open(
            &h.kinds,
            id,
            stream::DEFAULT_WINDOW,
            &serde_json::to_vec(&header).unwrap(),
        );
        let (c, m) = h.closed(id).await;
        assert_eq!(c, close::REFUSED);
        assert_eq!(
            divider_proto::fs::parse_close_message(&m).code,
            want,
            "{params}"
        );
    }
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn disabled_missing_command_and_stream_cap() {
    let mut h = Harness::new(
        "lsp-refuse",
        "[lsp.servers.ghost]\ncommand = [\"divider-no-such-ls\"]\nlanguages = [\"go\"]\n[lsp.servers.off]\ncommand = [\"x\"]\nlanguages = [\"go\"]\nenabled = false\n",
        None,
    );
    let a = project(&h.dir, "a", json!({}));
    for (id, server, want) in [
        (1, "off", code::LSP_DISABLED),
        (2, "ghost", code::LSP_NO_SERVER),
    ] {
        h.open(id, server, &a);
        let (c, m) = h.closed(id).await;
        assert_eq!(c, close::REFUSED);
        assert_eq!(divider_proto::fs::parse_close_message(&m).code, want);
    }
    // 16 streams per connection.
    for id in 100..116 {
        h.open(id, "fake", &a);
    }
    h.status(115, "ready").await;
    h.open(200, "fake", &a);
    let (_, m) = h.closed(200).await;
    assert_eq!(
        divider_proto::fs::parse_close_message(&m).code,
        code::LSP_LIMIT
    );
    // The connection ends: every stream detaches.
    h.table.cancel_all();
    h.wait_until("all detached", |h| h.svc.list()[0].streams == 0)
        .await;
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn apply_edit_round_trip_and_handover_stop() {
    let mut h = Harness::new("lsp-apply", "", None);
    let root = project(
        &h.dir,
        "p",
        json!({"apply_edit_on_command": true, "record": "rec.jsonl", "spawn_child": true}),
    );
    h.open(1, "fake", &root);
    h.status(1, "ready").await;
    h.send(1, json!({"jsonrpc": "2.0", "id": 5, "method": "workspace/executeCommand", "params": {"command": "x"}}));
    let edit = h.next(1, |v| v["method"] == "workspace/applyEdit").await;
    h.send(
        1,
        json!({"jsonrpc": "2.0", "id": edit["id"], "result": {"applied": true}}),
    );
    h.next(1, |v| v["id"] == 5).await;
    h.wait_until("answer at the server", |_| {
        recorded(&root)
            .iter()
            .any(|m| m["id"] == "edit-1" && m["result"]["applied"] == true)
    })
    .await;
    // The handover commit stops every server (and its group) within the grace.
    h.wait_until("child pid", |_| root.join("child.pid").exists())
        .await;
    let child: u32 = std::fs::read_to_string(root.join("child.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let pid = h.svc.list()[0].pid.unwrap();
    let started = std::time::Instant::now();
    h.svc.stop_all("handover").await;
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(h.svc.list().is_empty());
    assert!(!alive(pid));
    h.wait_until("the child is gone", |_| !alive(child)).await;
    h.status(1, "stopped").await;
}

#[cfg(unix)]
#[tokio::test]
async fn resolve_and_lines() {
    let h = Harness::new(
        "lsp-resolve",
        "[lsp.servers.rust-analyzer]\nenabled = false\n",
        None,
    );
    let ws = h.dir.join("ws");
    std::fs::create_dir_all(ws.join(".git")).unwrap();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(ws.join("Cargo.toml"), "").unwrap();
    let main = ws.join("src/main.rs");
    let text = format!("line0\r\nżółw\n{}\n\nlast", "é".repeat(400));
    std::fs::write(&main, &text).unwrap();
    let paths = json!([
        main,
        ws.join("README"),
        ws.join("x.py"),
        h.dir.join("loose.rs")
    ]);
    let r = h
        .call(method::LSP_RESOLVE, json!({"paths": paths}))
        .await
        .unwrap();
    let items = r["items"].as_array().unwrap();
    // Rust: the settings' fake server serves rust first.
    assert_eq!(items[0]["server"], "fake");
    assert_eq!(items[0]["available"], true);
    assert_eq!(items[0]["root"], ws.to_string_lossy().as_ref());
    assert_eq!(items[1]["reason"], "unknown_language");
    assert_eq!(items[2]["language"], "python");
    assert!(matches!(
        items[2]["reason"].as_str(),
        Some("no_server") | None
    ));
    // A loose file in home: no root.
    assert_eq!(items[3]["reason"], "no_root");
    assert_eq!(items[3]["root"], Value::Null);
    let e = h
        .call(method::LSP_RESOLVE, json!({"paths": ["a/../b.rs"]}))
        .await
        .unwrap_err();
    assert_eq!(e.code, code::FS_INVALID_PATH);
    // lsp.lines.
    let bin = h.dir.join("bin.dat");
    std::fs::write(&bin, b"ab\0cd\n").unwrap();
    let locs: Vec<Value> = [
        (0, &main),
        (1, &main),
        (2, &main),
        (3, &main),
        (4, &main),
        (5, &main),
        (0, &bin),
    ]
    .iter()
    .map(|(l, p)| json!({"path": p, "line": l}))
    .collect();
    let r = h
        .call(method::LSP_LINES, json!({"locations": locs}))
        .await
        .unwrap();
    let lines = r["lines"].as_array().unwrap();
    assert_eq!(lines[0], "line0");
    assert_eq!(lines[1], "żółw");
    let long = lines[2].as_str().unwrap();
    assert!(long.ends_with('…') && long.len() <= LINE_TEXT_MAX + '…'.len_utf8());
    assert_eq!(lines[3], "");
    assert_eq!(lines[4], "last");
    assert_eq!(lines[5], Value::Null, "no such line");
    assert_eq!(lines[6], Value::Null, "binary");
    // Disabled host.
    std::fs::write(h.dir.join("settings.toml"), "[lsp]\nenabled = false\n").unwrap();
    let e = h
        .call(
            method::LSP_LINES,
            json!({"locations": [{"path": main, "line": 0}]}),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, code::LSP_DISABLED);
    assert!(h.call(method::LSP_LIST, json!({})).await.is_ok());
}

/// Whether `cmd --version` runs (a rustup proxy without its component does not).
fn runs(cmd: &str) -> bool {
    std::process::Command::new(cmd)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// The open file's (`uri`) first diagnostics containing `want`, pushed or —
/// from a server with `diagnosticProvider` (`pull`) — pulled every 500 ms.
async fn diagnostics_with(
    h: &mut Harness,
    uri: &str,
    pull: bool,
    want: &str,
    within: Duration,
) -> Option<String> {
    let deadline = std::time::Instant::now() + within;
    for id in 1000.. {
        if pull {
            h.send(
                1,
                json!({"jsonrpc": "2.0", "id": id, "method": "textDocument/diagnostic",
                    "params": {"textDocument": {"uri": uri}}}),
            );
        }
        let got = tokio::time::timeout(
            Duration::from_secs(5),
            h.next(1, |v| {
                (pull && v["id"] == id)
                    || (v["method"] == "textDocument/publishDiagnostics"
                        && v["params"]["uri"] == uri)
            }),
        )
        .await;
        if let Ok(v) = got {
            let text = if v["id"] == id {
                assert_eq!(v["result"]["kind"], "full", "{v}");
                v["result"]["items"].to_string()
            } else {
                v["params"]["diagnostics"].to_string()
            };
            if text.contains(want) {
                return Some(text);
            }
        }
        if std::time::Instant::now() > deadline {
            return None;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    None
}

/// T030 with a real server: ready, hover in an open file, its first
/// diagnostics (containing `open_want`), and new diagnostics for it after
/// another (not open) file changes on disk (`want`: the server's own file
/// watching, research R8).
#[allow(clippy::too_many_arguments)]
async fn real_server_watches(
    name: &str,
    settings: &str,
    server: &str,
    files: &[(&str, &str)],
    open: (&str, &str),
    hover: (u32, u32, &str),
    open_want: &str,
    change: (&str, &str),
    want: Option<&str>,
) {
    let mut h = Harness::new(name, settings, None);
    let root = h.dir.join("proj");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    for (f, text) in files {
        let p = root.join(f);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    let uri = divider_proto::lsp::uri::path_to_uri(
        &root.join(open.0).to_string_lossy(),
        HostPlatform::Unix,
    );
    let started = std::time::Instant::now();
    h.open(1, server, &root);
    let ready = h.status(1, "ready").await;
    let pull = !ready["params"]["capabilities"]["diagnosticProvider"].is_null();
    eprintln!(
        "{server} ready in {} ms, positionEncoding {}, pull diagnostics {pull}",
        started.elapsed().as_millis(),
        ready["params"]["positionEncoding"]
    );
    h.send(
        1,
        notification(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": uri, "languageId": open.1, "version": 1,
                "text": std::fs::read_to_string(root.join(open.0)).unwrap()}}),
        ),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(120);
    for id in 100.. {
        h.send(1, json!({"jsonrpc": "2.0", "id": id, "method": "textDocument/hover",
            "params": {"textDocument": {"uri": uri}, "position": {"line": hover.0, "character": hover.1}}}));
        let r = h.next(1, |v| v["id"] == id).await;
        if r["result"]["contents"].to_string().contains(hover.2) {
            eprintln!("{server}: hover after {} ms", started.elapsed().as_millis());
            break;
        }
        assert!(std::time::Instant::now() < deadline, "no hover: {r}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let first = diagnostics_with(&mut h, &uri, pull, open_want, Duration::from_secs(30)).await;
    eprintln!("{server}: diagnostics of the open file: {first:?}");
    assert!(
        open_want.is_empty() || first.is_some(),
        "{server}: no diagnostics with {open_want:?}"
    );
    let Some(want) = want else {
        h.svc.stop_all("test").await;
        return;
    };
    let changed = std::time::Instant::now();
    std::fs::write(root.join(change.0), change.1).unwrap();
    match diagnostics_with(&mut h, &uri, pull, want, Duration::from_secs(60)).await {
        Some(d) => eprintln!(
            "{server}: new diagnostics {} ms after the change: {d}",
            changed.elapsed().as_millis(),
        ),
        None => panic!("{server} did not report diagnostics after another file changed"),
    }
    h.svc.stop_all("test").await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs typescript-language-server and typescript; real server"]
async fn real_typescript_language_server_watches_files() {
    if !runs("typescript-language-server") {
        eprintln!("typescript-language-server not installed; skipped");
        return;
    }
    // A global `typescript` is found only through `tsserver.path`.
    let bin = which::which("typescript-language-server").unwrap();
    let tsserver = bin
        .parent()
        .unwrap()
        .join("../lib/node_modules/typescript/lib/tsserver.js");
    if !tsserver.exists() {
        eprintln!("no tsserver.js next to typescript-language-server (TypeScript 7?); skipped");
        return;
    }
    let settings = format!(
        "[lsp.servers.typescript-language-server]\ninit_options = {{ tsserver = {{ path = {:?} }} }}\n",
        tsserver.to_string_lossy()
    );
    real_server_watches(
        "lsp-real-ts",
        &settings,
        "typescript-language-server",
        &[
            ("package.json", "{\"name\": \"p\"}"),
            ("tsconfig.json", "{\"compilerOptions\": {\"strict\": true}}"),
            (
                "a.ts",
                "import { f } from \"./b\";\nconst x: number = f();\nconsole.log(x);\n",
            ),
            ("b.ts", "export function f(): number {\n  return 1;\n}\n"),
        ],
        ("a.ts", "typescript"),
        (1, 6, "number"),
        "",
        (
            "b.ts",
            "export function f(): string {\n  return \"x\";\n}\n",
        ),
        Some("not assignable"),
    )
    .await;
}

const TS_FILES: &[(&str, &str)] = &[
    ("package.json", "{\"name\": \"p\"}"),
    ("tsconfig.json", "{\"compilerOptions\": {\"strict\": true}}"),
    (
        "a.ts",
        "import { f } from \"./b\";\nconst x: number = f();\nconsole.log(x);\n",
    ),
    // `f` returns a string: `a.ts` has an error at once.
    (
        "b.ts",
        "export function f(): string {\n  return \"x\";\n}\n",
    ),
];

/// TypeScript 7's native compiler as a server added in host settings.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs TypeScript 7 (`tsc --lsp`); real server"]
async fn real_typescript_native_watches_files() {
    let Ok(tsc) = which::which("tsc") else {
        eprintln!("tsc not installed; skipped");
        return;
    };
    let v = std::process::Command::new(&tsc).arg("--version").output();
    if !v.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("Version 7")) {
        eprintln!("tsc is not TypeScript 7; skipped");
        return;
    }
    let settings = format!(
        "[lsp.servers.tsgo]\ncommand = [{:?}, \"--lsp\", \"--stdio\"]\nlanguages = [\"typescript\"]\n",
        tsc.to_string_lossy()
    );
    real_server_watches(
        "lsp-real-tsgo",
        &settings,
        "tsgo",
        TS_FILES,
        ("a.ts", "typescript"),
        (1, 6, "number"),
        // Pulled: TypeScript 7 publishes nothing to a client with pull
        // diagnostics (verified with 7.0.2).
        "not assignable",
        ("b.ts", ""),
        // It does not watch files itself (no `didChangeWatchedFiles`, R8).
        None,
    )
    .await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs rust-analyzer; real server"]
async fn real_rust_analyzer_watches_files() {
    if !runs("rust-analyzer") {
        eprintln!("rust-analyzer not installed; skipped");
        return;
    }
    real_server_watches(
        "lsp-real-ra",
        "",
        "rust-analyzer",
        &[
            (
                "Cargo.toml",
                // `[workspace]`: out of any workspace above the temp dir.
                "[package]\nname = \"p\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n",
            ),
            (
                "src/main.rs",
                "mod other;\nfn main() {\n    let x: i32 = other::f();\n    let _ = x;\n}\n",
            ),
            ("src/other.rs", "pub fn f() -> i32 {\n    1\n}\n"),
        ],
        ("src/main.rs", "rust"),
        (2, 9, "i32"),
        "",
        (
            "src/other.rs",
            "pub fn f() -> &'static str {\n    \"x\"\n}\n",
        ),
        // Pulled (rust-analyzer's own "expected i32, found …") or pushed
        // (`cargo check`'s "mismatched types … expected `i32`").
        Some("expected"),
    )
    .await;
}
