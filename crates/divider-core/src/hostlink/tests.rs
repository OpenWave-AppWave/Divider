//! Host links between two in-process daemons (spec 011 T022, T028, T029):
//! daemon A reaches daemon B through an in-memory dial whose streams the
//! tests can cut, like an `ssh` that dies.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use divider_proto::rpc::{HostKind, ProblemClass, SignInKind};
use divider_proto::{Frame, Message};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use super::*;
use crate::paths::Paths;

const COLS: u16 = 80;
const ROWS: u16 = 24;
const IDLE: &str = r"printf '\033]7501;state=idle:app=fake\007'";
const PASTE_ON: &str = r"printf '\033[?2004h'";

fn root(name: &str) -> PathBuf {
    let r = std::env::temp_dir().join(format!("hl{name}{}", std::process::id() % 100000));
    let _ = std::fs::remove_dir_all(&r);
    std::fs::create_dir_all(&r).unwrap();
    r
}

async fn daemon(root: &Path, instance: &str) -> (Arc<Daemon>, PathBuf) {
    let paths = Paths::new(root, instance);
    paths.create().unwrap();
    let listener = crate::ipc::Listener::bind(&paths).unwrap();
    let socket = paths.socket.clone();
    let d = Daemon::new(paths, 0);
    tokio::spawn(d.clone().serve(vec![(instance.to_owned(), listener)]));
    (d, socket)
}

/// The dial of daemon A: `b` and `self` reach real daemons through a
/// proxy task the test can abort (`cut`); `down`/`pw`/`hk` fail.
struct Net {
    up: AtomicBool,
    streams: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    dials: std::sync::atomic::AtomicU32,
}

impl Net {
    fn cut(&self) {
        for t in self.streams.lock().unwrap().drain(..) {
            t.abort();
        }
    }
}

fn offline(host: &str) -> Problem {
    Problem {
        class: ProblemClass::Offline,
        kind: None,
        fatal: false,
        message: "ssh: connect to host port 22: Connection refused".into(),
        fix: format!("ssh {host}"),
    }
}

fn access(net: Arc<Net>, b: PathBuf, a: PathBuf) -> HostAccess {
    let dial: Dial = Arc::new(move |host: String| {
        let (net, b, a) = (net.clone(), b.clone(), a.clone());
        Box::pin(async move {
            net.dials.fetch_add(1, Ordering::SeqCst);
            let target = match host.as_str() {
                "b" if net.up.load(Ordering::SeqCst) => b,
                "self" => a,
                "pw" => {
                    return Err(Problem {
                        class: ProblemClass::SignIn,
                        kind: Some(SignInKind::Password),
                        fatal: true,
                        message: "sign-in needed (password)".into(),
                        fix: "ssh pw".into(),
                    });
                }
                h => return Err(offline(h)),
            };
            let far = crate::ipc::connect(&target)
                .await
                .map_err(|e| offline(&e.to_string()))?;
            let (ours, theirs) = tokio::io::duplex(1 << 16);
            let proxy = tokio::spawn(async move {
                let (mut fr, mut fw) = crate::ipc::split(far);
                let (mut tr, mut tw) = tokio::io::split(theirs);
                tokio::select! {
                    _ = tokio::io::copy(&mut fr, &mut tw) => {}
                    _ = tokio::io::copy(&mut tr, &mut fw) => {}
                }
            });
            net.streams.lock().unwrap().push(proxy);
            let (rd, wr) = tokio::io::split(ours);
            Ok((Box::new(rd) as BoxRead, Box::new(wr) as BoxWrite))
        })
    });
    HostAccess {
        dial,
        list: Arc::new(|| {
            Box::pin(async {
                ["local", "b", "down", "pw"]
                    .iter()
                    .map(|h| HostInfo {
                        host: (*h).into(),
                        label: (*h).into(),
                        kind: if *h == "local" {
                            HostKind::Local
                        } else {
                            HostKind::Ssh
                        },
                        target: None,
                        link: LinkInfo::default(),
                    })
                    .collect()
            })
        }),
        parse: Arc::new(|t: &str| {
            let t = t.trim();
            if t.is_empty() || t.starts_with('-') {
                Err(format!("bad host address {t:?}"))
            } else {
                Ok(t.to_owned())
            }
        }),
        label: "hosta".into(),
    }
}

/// A raw protocol client: requests answered in order, notifications and
/// output frames kept for inspection.
struct Rpc {
    out: mpsc::UnboundedSender<Vec<u8>>,
    rx: mpsc::UnboundedReceiver<Frame>,
    next: u64,
    seen: Vec<Frame>,
}

impl Rpc {
    async fn connect(socket: &Path) -> Rpc {
        Self::connect_with(socket, &["hosts", "instances"]).await
    }

    async fn connect_with(socket: &Path, caps: &[&str]) -> Rpc {
        let stream = crate::ipc::connect(socket).await.unwrap();
        let (mut rd, mut wr) = crate::ipc::split(stream);
        let (out, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            while let Some(b) = out_rx.recv().await {
                if wr.write_all(&b).await.is_err() {
                    return;
                }
            }
        });
        let (tx, rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let mut chunk = vec![0u8; 65536];
            loop {
                let Ok(n) = rd.read(&mut chunk).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                buf.extend_from_slice(&chunk[..n]);
                while let Ok(Some((f, len))) = Frame::decode(&buf) {
                    buf.drain(..len);
                    if tx.send(f).is_err() {
                        return;
                    }
                }
            }
        });
        let mut c = Rpc {
            out,
            rx,
            next: 1,
            seen: Vec::new(),
        };
        c.call(
            "hello",
            json!({"protocol": 2, "client_version": "test", "capabilities": caps}),
        )
        .await
        .unwrap();
        c
    }

    async fn call(&mut self, name: &str, params: Value) -> Result<Value, RpcError> {
        let id = self.next;
        self.next += 1;
        let frame = rpc::control_frame(&Message::request(id, name, params)).unwrap();
        self.out.send(frame).unwrap();
        loop {
            let f = tokio::time::timeout(Duration::from_secs(90), self.rx.recv())
                .await
                .unwrap_or_else(|_| panic!("no answer to {name}"))
                .expect("connection open");
            if let Frame::Control(json) = &f
                && let Ok(Message::Response { id: got, result }) = Message::decode(json)
                && got == id
            {
                return result;
            }
            self.seen.push(f);
        }
    }

    fn input(&self, channel: u32, data: &[u8]) {
        let f = Frame::Input {
            channel,
            data: data.to_vec(),
        };
        self.out.send(f.to_bytes().unwrap()).unwrap();
    }

    /// Frames until `pred` holds for one (kept in `seen` too).
    async fn until(&mut self, what: &str, mut pred: impl FnMut(&Frame) -> bool) -> Frame {
        if let Some(i) = self.seen.iter().position(&mut pred) {
            return self.seen.remove(i);
        }
        let end = tokio::time::Instant::now() + Duration::from_secs(20);
        loop {
            let f = tokio::time::timeout_at(end, self.rx.recv())
                .await
                .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
                .expect("connection open");
            if pred(&f) {
                return f;
            }
            self.seen.push(f);
        }
    }

    /// Output of `channel` (concatenated) until it contains `text`;
    /// returns the position after it.
    async fn output_until(&mut self, channel: u32, text: &str) -> u64 {
        let mut got = String::new();
        let mut end_seq = 0;
        self.until(text, |f| {
            if let Frame::Output {
                channel: c,
                seq,
                data,
            } = f
                && *c == channel
            {
                got.push_str(&String::from_utf8_lossy(data));
                end_seq = seq + data.len() as u64;
            }
            got.contains(text)
        })
        .await;
        end_seq
    }
}

fn notification(f: &Frame, name: &str) -> Option<Value> {
    match f {
        Frame::Control(json) => match Message::decode(json) {
            Ok(Message::Notification { method, params }) if method == name => Some(params),
            _ => None,
        },
        _ => None,
    }
}

struct Pair {
    a: Arc<Daemon>,
    a_sock: PathBuf,
    b: Arc<Daemon>,
    b_sock: PathBuf,
    net: Arc<Net>,
    _dirs: (PathBuf, PathBuf),
}

async fn pair(name: &str) -> Pair {
    let (ra, rb) = (root(&format!("{name}a")), root(&format!("{name}b")));
    let (a, a_sock) = daemon(&ra, "0.0.1-aaaaaaaaaaaaaaaa").await;
    let (b, b_sock) = daemon(&rb, "0.0.1-bbbbbbbbbbbbbbbb").await;
    let net = Arc::new(Net {
        up: AtomicBool::new(true),
        streams: Mutex::new(Vec::new()),
        dials: Default::default(),
    });
    a.set_hosts(access(net.clone(), b_sock.clone(), a_sock.clone()));
    Pair {
        a,
        a_sock,
        b,
        b_sock,
        net,
        _dirs: (ra, rb),
    }
}

fn create_params(name: &str, script: &str) -> Value {
    json!({"name": name, "command": ["sh", "-c", script], "cols": COLS, "rows": ROWS})
}

async fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !ok() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sessions_of_a_host_attach_through_the_link_and_resume_exactly_after_loss() {
    let p = pair("att").await;
    let mut b = Rpc::connect(&p.b_sock).await;
    let far = b
        .call(
            "session.create",
            create_params("far1", "stty -echo; while read l; do echo got:$l; done"),
        )
        .await
        .unwrap();
    let far_id = far["id"].as_u64().unwrap();
    let mut a = Rpc::connect(&p.a_sock).await;
    let list = a.call("session.list", json!({"host": "b"})).await.unwrap();
    let item = list
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "far1")
        .expect("listed")
        .clone();
    let local = item["id"].as_u64().unwrap();
    assert_eq!(item["remote"]["host"], "b");
    assert_eq!(item["remote"]["id"], far_id);
    assert_eq!(item["remote"]["lineage"], p.b.lineage.as_str());
    // A's own list does not show B's sessions.
    let own = a.call("session.list", json!({})).await.unwrap();
    assert!(own.as_array().unwrap().iter().all(|s| s["name"] != "far1"));
    // host.list: b connected, the others idle.
    let hosts = a.call("host.list", json!({})).await.unwrap();
    let state = |h: &str| {
        hosts
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["host"] == h)
            .unwrap()["link"]["state"]
            .clone()
    };
    assert_eq!(
        (state("local"), state("b"), state("down")),
        (json!("connected"), json!("connected"), json!("idle"))
    );

    // Attach by the local id, type, see the answer.
    let att = a
        .call(
            "session.attach",
            json!({"session": local.to_string(), "channel": 1, "cols": COLS, "rows": ROWS}),
        )
        .await
        .unwrap();
    assert_eq!(att["session"]["id"], local);
    a.input(1, b"one\r");
    let pos = a.output_until(1, "got:one").await;

    // The link dies: the attachment ends with reason "link".
    p.net.cut();
    let f = a
        .until("detached", |f| {
            notification(f, "session.detached").is_some()
        })
        .await;
    let d = notification(&f, "session.detached").unwrap();
    assert_eq!(
        (d["channel"].as_u64(), d["reason"].as_str()),
        (Some(1), Some("link"))
    );
    // B wrote more meanwhile (typed directly on B).
    b.call(
        "session.send",
        json!({"session": far_id.to_string(), "text": "two", "force": true}),
    )
    .await
    .unwrap();
    // Reattach by the same id from where the stream stopped (the client
    // retries while the link comes back): no gap, no repeat.
    let mut tries = 0;
    let att = loop {
        match a
            .call(
                "session.attach",
                json!({"session": local.to_string(), "channel": 2, "cols": COLS, "rows": ROWS, "last_seq": pos}),
            )
            .await
        {
            Ok(v) => break v,
            Err(e) if e.code == code::HOST_UNREACHABLE && tries < 40 => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(e) => panic!("reattach: {e}"),
        }
    };
    assert_eq!(att["resume"], "replay");
    let f = a
        .until("first replayed output", |f| {
            matches!(f, Frame::Output { channel: 2, .. })
        })
        .await;
    let Frame::Output { seq, data, .. } = f else {
        unreachable!()
    };
    assert_eq!(seq, pos, "resumes exactly where it stopped");
    let first = String::from_utf8_lossy(&data).into_owned();
    assert!(!first.contains("got:one"), "{first}");
    if !first.contains("got:two") {
        a.output_until(2, "got:two").await;
    }
    // The same id after the redial (same lineage).
    let list = a.call("session.list", json!({"host": "b"})).await.unwrap();
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == local && s["name"] == "far1")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn failing_hosts_show_their_problem_and_self_links_are_local() {
    let p = pair("fail").await;
    let mut a = Rpc::connect(&p.a_sock).await;
    let info = a
        .call("host.connect", json!({"host": "down"}))
        .await
        .unwrap();
    assert_eq!(info["state"], "offline");
    assert_eq!(info["problem"]["class"], "offline");
    assert!(info["next_in_ms"].as_u64().is_some());
    let info = a.call("host.connect", json!({"host": "pw"})).await.unwrap();
    assert_eq!(
        (
            &info["state"],
            &info["problem"]["kind"],
            &info["problem"]["fix"]
        ),
        (&json!("sign_in"), &json!("password"), &json!("ssh pw"))
    );
    // A fatal problem answers a request at once with the state and fix.
    let t = Instant::now();
    let e = a
        .call("session.list", json!({"host": "pw"}))
        .await
        .unwrap_err();
    assert_eq!(e.code, code::HOST_UNREACHABLE);
    assert_eq!(e.data.as_ref().unwrap()["link"]["state"], "sign_in");
    assert!(t.elapsed() < Duration::from_secs(5));
    let hosts = a.call("host.list", json!({})).await.unwrap();
    let pw = hosts
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["host"] == "pw")
        .unwrap();
    assert_eq!(pw["link"]["state"], "sign_in");
    // An alias that leads back to this daemon: local.
    a.call("session.create", create_params("mine", "sleep 30"))
        .await
        .unwrap();
    let mine = a
        .call("session.list", json!({"host": "self"}))
        .await
        .unwrap();
    assert!(mine.as_array().unwrap().iter().any(|s| s["name"] == "mine"));
    let made = a
        .call("session.create", {
            let mut v = create_params("here", "sleep 30");
            v["on"] = json!("self");
            v
        })
        .await
        .unwrap();
    assert!(made.get("remote").is_none(), "{made}");
    assert!(
        p.a.sessions
            .lock()
            .unwrap()
            .values()
            .any(|s| s.info().name == "here")
    );
    // Grants never travel.
    let mut v = create_params("k", "true");
    v["on"] = json!("b");
    v["grants"] = json!([{"item": "i", "version": 1, "name": "n", "env": "K", "mode": "env",
        "value": "v", "project": "/p"}]);
    let e = a.call("session.create", v).await.unwrap_err();
    assert_eq!(e.code, code::KEYS_NOT_FORWARDED);
    assert!(p.b.sessions.lock().unwrap().is_empty());
}

/// A fake agent on A recording what is typed into it (spec 004 tests).
fn parent_script(file: &Path) -> String {
    format!(
        "{IDLE}; stty raw -echo; {PASTE_ON}; exec cat > '{}'",
        file.display()
    )
}

fn recorded(file: &Path) -> String {
    String::from_utf8_lossy(&std::fs::read(file).unwrap_or_default()).into_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn cross_host_helpers_report_end_with_their_parent_and_survive_link_loss() {
    let p = pair("help").await;
    let dir = root("helpfiles");
    let mut a = Rpc::connect(&p.a_sock).await;
    let parent = a
        .call(
            "session.create",
            create_params("agent", &parent_script(&dir.join("typed"))),
        )
        .await
        .unwrap();
    let pid = parent["id"].as_u64().unwrap();
    wait_for("parent agent", || {
        p.a.sessions.lock().unwrap()[&pid]
            .info()
            .status
            .agent
            .is_some()
    })
    .await;
    // A helper on B that finishes after a moment.
    let mut v = create_params("h1", "echo working-on-b; sleep 1; echo finished-b; exit 3");
    v["on"] = json!("b");
    v["parent"] = json!(pid);
    let h = a.call("session.create", v).await.unwrap();
    let hid = h["id"].as_u64().unwrap();
    assert_eq!(h["parent"], pid);
    assert_eq!(h["remote"]["host"], "b");
    let far = h["remote"]["id"].as_u64().unwrap();
    // Listed under its parent on A; B shows who started it.
    let list = a.call("session.list", json!({})).await.unwrap();
    let row = list
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == hid)
        .expect("helper listed on A")
        .clone();
    assert_eq!(
        (row["parent"].as_u64(), row["remote"]["reachable"].as_bool()),
        (Some(pid), Some(true))
    );
    let on_b = p.b.sessions.lock().unwrap()[&far].info();
    assert_eq!(
        on_b.origin.as_deref(),
        Some(format!("hosta/{pid} agent").as_str())
    );
    assert_eq!(on_b.parent, None);
    // Name rule on this daemon.
    let mut v = create_params("h1", "true");
    v["on"] = json!("b");
    assert_eq!(
        a.call("session.create", v).await.unwrap_err().code,
        code::NAME_TAKEN
    );
    // Forwarded read works on the local id.
    let read = a
        .call("session.read", json!({"session": hid.to_string()}))
        .await;
    assert!(read.is_ok(), "{read:?}");
    // The exit report reaches the parent within 3 s, with the host.
    let typed = dir.join("typed");
    wait_for("exit report", || recorded(&typed).contains("</divider>")).await;
    let got = recorded(&typed);
    assert!(
        got.contains(&format!(
            "<divider from=\"{hid} h1\" host=\"b\" state=\"exited:3\">"
        )),
        "{got}"
    );
    assert!(got.contains("| finished-b"), "{got}");
    assert!(got.contains(&format!("divider send {hid}")), "{got}");
    assert_eq!(got.matches("<divider from=").count(), 1);

    // Ending the parent ends a running helper on B (not an outliving one).
    let mut v = create_params("h2", "sleep 300");
    v["on"] = json!("b");
    v["parent"] = json!(pid);
    let h2 = a.call("session.create", v).await.unwrap();
    let far2 = h2["remote"]["id"].as_u64().unwrap();
    let mut v = create_params("h3", "sleep 300");
    v["on"] = json!("b");
    v["parent"] = json!(pid);
    v["outlive"] = json!(true);
    let h3 = a.call("session.create", v).await.unwrap();
    let far3 = h3["remote"]["id"].as_u64().unwrap();
    let t = Instant::now();
    a.call("session.kill", json!({"session": pid.to_string()}))
        .await
        .unwrap();
    wait_for("helper ended on B", || {
        !p.b.sessions.lock().unwrap().contains_key(&far2)
    })
    .await;
    assert!(t.elapsed() < Duration::from_secs(5));
    assert!(p.b.sessions.lock().unwrap().contains_key(&far3));
}

#[tokio::test(flavor = "multi_thread")]
async fn link_down_reports_once_after_restore_and_kills_pending_ends() {
    let p = pair("loss").await;
    let dir = root("lossfiles");
    let typed = dir.join("typed");
    let mut a = Rpc::connect(&p.a_sock).await;
    let parent = a
        .call(
            "session.create",
            create_params("agent", &parent_script(&typed)),
        )
        .await
        .unwrap();
    let pid = parent["id"].as_u64().unwrap();
    wait_for("parent agent", || {
        p.a.sessions.lock().unwrap()[&pid]
            .info()
            .status
            .agent
            .is_some()
    })
    .await;
    let mut v = create_params("slow", "sleep 2; echo done-while-away; exit 0");
    v["on"] = json!("b");
    v["parent"] = json!(pid);
    let h = a.call("session.create", v).await.unwrap();
    let (hid, far) = (
        h["id"].as_u64().unwrap(),
        h["remote"]["id"].as_u64().unwrap(),
    );
    // The link drops and stays down while the helper finishes.
    p.net.up.store(false, Ordering::SeqCst);
    p.net.cut();
    wait_for("unreachable", || {
        p.a.links
            .helper_infos()
            .iter()
            .any(|i| i.id == hid && i.remote.as_ref().is_some_and(|r| !r.reachable))
    })
    .await;
    // A wait on it answers HOST_UNREACHABLE (the CLI retries).
    let e = a
        .call(
            "session.wait",
            json!({"session": hid.to_string(), "until": "exit", "timeout_ms": 1000}),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, code::HOST_UNREACHABLE);
    wait_for("helper finished on B", || {
        p.b.sessions.lock().unwrap()[&far].info().state == SessionState::Exited
    })
    .await;
    // The same session (never restarted) finished on its own.
    assert!(p.b.sessions.lock().unwrap().contains_key(&far));
    assert!(!recorded(&typed).contains("<divider"));
    // Back: exactly one report with the final state.
    p.net.up.store(true, Ordering::SeqCst);
    wait_for("report after restore", || {
        recorded(&typed).contains("</divider>")
    })
    .await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let got = recorded(&typed);
    assert_eq!(got.matches("<divider from=").count(), 1, "{got}");
    assert!(got.contains("state=\"exited:0\""), "{got}");

    // A parent ending while B is unreachable: its helper ends on restore.
    let mut v = create_params("orphan", "sleep 300");
    v["on"] = json!("b");
    v["parent"] = json!(pid);
    let h = a.call("session.create", v).await.unwrap();
    let far2 = h["remote"]["id"].as_u64().unwrap();
    p.net.up.store(false, Ordering::SeqCst);
    p.net.cut();
    a.call("session.kill", json!({"session": pid.to_string()}))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(p.b.sessions.lock().unwrap().contains_key(&far2));
    p.net.up.store(true, Ordering::SeqCst);
    wait_for("pending end done", || {
        !p.b.sessions.lock().unwrap().contains_key(&far2)
    })
    .await;
}

#[test]
fn handover_state_round_trips() {
    let h = Handed {
        format: 1,
        ids: vec![("b".into(), "ab".into(), 4, 17)],
        helpers: vec![RemoteHelper {
            local: 17,
            host: "b".into(),
            lineage: "ab".into(),
            remote: 4,
            parent: 2,
            outlive: false,
            report: true,
            last_reported: Some("done".into()),
            kill_pending: true,
            info: None,
            seen: Some("x".into()),
            settling: false,
        }],
    };
    let v = serde_json::to_value(&h).unwrap();
    assert!(v["helpers"][0].get("info").is_none() && v["helpers"][0].get("seen").is_none());
    let back: Handed = serde_json::from_value(v).unwrap();
    assert_eq!(back.ids, h.ids);
    let r = &back.helpers[0];
    assert_eq!(
        (
            r.local,
            r.remote,
            r.parent,
            r.kill_pending,
            r.last_reported.as_deref()
        ),
        (17, 4, 2, true, Some("done"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn restored_records_keep_ids_and_redial_on_demand() {
    let p = pair("hand").await;
    let mut b = Rpc::connect(&p.b_sock).await;
    let far = b
        .call("session.create", create_params("kept", "sleep 300"))
        .await
        .unwrap();
    let far_id = far["id"].as_u64().unwrap();
    let mut a = Rpc::connect(&p.a_sock).await;
    let list = a.call("session.list", json!({"host": "b"})).await.unwrap();
    let local = list
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "kept")
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    // What a handover carries, restored into a fresh daemon (A after exec).
    let handed = p.a.links.handed().expect("records");
    p.a.links.stop_all();
    let (c, c_sock) = daemon(&root("handc"), "0.0.1-cccccccccccccccc").await;
    c.next_session.store(local + 1, Ordering::Relaxed);
    c.set_hosts(access(p.net.clone(), p.b_sock.clone(), c_sock.clone()));
    c.links.restore(handed);
    let mut cc = Rpc::connect(&c_sock).await;
    let r = cc
        .call("session.read", json!({"session": local.to_string()}))
        .await
        .unwrap();
    assert_eq!(r["session"], local);
    assert_eq!(r["name"], "kept");
    let list = cc.call("session.list", json!({"host": "b"})).await.unwrap();
    assert!(list.as_array().unwrap().iter().any(|s| s["id"] == local));
    let _ = far_id;
}

#[tokio::test(flavor = "multi_thread")]
async fn pastes_into_a_cross_host_helper_are_stored_on_its_host() {
    use divider_proto::stream::{DEFAULT_WINDOW, OpenHeader, close};
    use sha2::Digest;
    let p = pair("paste").await;
    let mut a = Rpc::connect_with(&p.a_sock, &["hosts", "instances", "streams", "paste"]).await;
    let parent = a
        .call("session.create", create_params("agent", "sleep 600"))
        .await
        .unwrap();
    let mut v = create_params("h", "stty raw -echo; exec cat -v");
    v["on"] = json!("b");
    v["parent"] = parent["id"].clone();
    let h = a.call("session.create", v).await.unwrap();
    let (hid, far) = (
        h["id"].as_u64().unwrap(),
        h["remote"]["id"].as_u64().unwrap(),
    );
    let data = b"GIF89a a tiny image".to_vec();
    let sha: String = sha2::Sha256::digest(&data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let header = serde_json::to_vec(&OpenHeader {
        kind: "paste.put".into(),
        params: json!({"session": hid.to_string(), "mime": "image/gif", "size": data.len(),
            "sha256": sha}),
    })
    .unwrap();
    let send = |f: Frame| a.out.send(f.to_bytes().unwrap()).unwrap();
    send(Frame::StreamOpen {
        stream: 1,
        window: DEFAULT_WINDOW,
        header,
    });
    a.until("acceptance", |f| {
        matches!(f, Frame::StreamCredit { stream: 1, .. })
    })
    .await;
    let send = |f: Frame| a.out.send(f.to_bytes().unwrap()).unwrap();
    send(Frame::StreamData {
        stream: 1,
        data: data.clone(),
    });
    send(Frame::StreamClose {
        stream: 1,
        code: close::END,
        message: Vec::new(),
    });
    let reply = a
        .until("result", |f| {
            matches!(f, Frame::StreamData { stream: 1, .. })
        })
        .await;
    let Frame::StreamData { data: reply, .. } = reply else {
        unreachable!()
    };
    a.until("end", |f| {
        matches!(
            f,
            Frame::StreamClose {
                stream: 1,
                code: close::END,
                ..
            }
        )
    })
    .await;
    let r: rpc::PasteResult = serde_json::from_slice(&reply).unwrap();
    let folder =
        p.b.paths
            .root
            .join("paste")
            .join(format!("{}-{far}", p.b.lineage));
    assert!(r.path.starts_with(folder.to_str().unwrap()), "{}", r.path);
    assert!(r.path.ends_with(".gif"));
    assert_eq!(std::fs::read(&r.path).unwrap(), data);
    assert!(
        !p.a.paths
            .root
            .join("paste")
            .join(format!("{}-{hid}", p.a.lineage))
            .exists()
    );
    // `session.paste` on the mapped id reaches B's session.
    let pasted = a
        .call(
            "session.paste",
            json!({"session": hid.to_string(), "text": r.text}),
        )
        .await
        .unwrap();
    assert_eq!(pasted["session"], hid);
    wait_for("pasted on b", || {
        p.b.sessions.lock().unwrap()[&far].info().last_input_ms > 0
    })
    .await;
}
