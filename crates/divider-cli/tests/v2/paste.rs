//! Spec 012 against in-process daemons: `paste.put` end to end (stored
//! file, refusals, cancel and disconnect, a session ending mid-upload),
//! `session.paste`, the client's restart after a cut connection, and
//! uploads piped through another daemon's relay.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use divider_client::{Client, Error, PasteUpload, sniff_mime};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::{daemon, root};
use crate::common::{create, endpoint_client};

const PNG_HEAD: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

fn png(size: usize) -> Vec<u8> {
    let mut v = PNG_HEAD.to_vec();
    v.extend((0..size.saturating_sub(PNG_HEAD.len())).map(|i| (i % 251) as u8));
    v
}

fn sha_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn files(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|r| {
            r.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !ok() {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn screen_has(client: &Client, session: &str, text: &str) {
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let r = client.read_session(session, None).await.unwrap();
        if r.text.contains(text) {
            return;
        }
        assert!(Instant::now() < end, "{text:?} not on screen:\n{}", r.text);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A raw `paste.put` stream; its close as `(code, message)`.
async fn raw(
    client: &Client,
    params: serde_json::Value,
    data: &[u8],
) -> Result<Vec<u8>, (u8, String)> {
    let mut s = client.open_stream("paste.put", params).await.unwrap();
    let closed = |e| match e {
        Error::Stream { code, message } => (code, message),
        e => panic!("unexpected {e}"),
    };
    for c in data.chunks(64 * 1024) {
        if s.send(c).await.is_err() {
            break;
        }
    }
    s.finish();
    let mut out = Vec::new();
    while let Some(r) = s.recv().await {
        out.extend(r.map_err(closed)?);
    }
    Ok(out)
}

/// A session that shows typed bytes at once (raw `cat -v`), wide enough
/// for a pasted path on one line.
async fn wide(client: &Client, name: &str) -> divider_client::SessionInfo {
    client
        .create_session(divider_client::CreateParams {
            name: Some(name.into()),
            command: vec![
                "sh".into(),
                "-c".into(),
                "stty raw -echo; exec cat -v".into(),
            ],
            cwd: None,
            cols: 400,
            rows: 24,
        })
        .await
        .unwrap()
}

fn params(session: &str, mime: &str, data: &[u8]) -> serde_json::Value {
    json!({"session": session, "mime": mime, "size": data.len(), "sha256": sha_hex(data)})
}

#[tokio::test(flavor = "multi_thread")]
async fn paste_put_stores_pastes_and_refuses() {
    let r = root("pp");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let client = endpoint_client(&socket).await.unwrap();
    assert!(client.can_paste());
    let lineage = client.lineage();
    let cwd = r.join("project");
    std::fs::create_dir_all(&cwd).unwrap();
    let s = client
        .create_session(divider_client::CreateParams {
            name: Some("cat".into()),
            command: vec![
                "sh".into(),
                "-c".into(),
                "stty raw -echo; exec cat -v".into(),
            ],
            cwd: Some(cwd.to_string_lossy().into_owned()),
            cols: 400,
            rows: 24,
        })
        .await
        .unwrap();
    let folder = r.join("paste").join(format!("{lineage}-{}", s.id));

    // A clipboard image and a named file: stored, private, outside the cwd.
    let img = png(300_000);
    let mut calls = 0;
    let p = client
        .paste_upload(
            PasteUpload {
                session: "cat",
                mime: sniff_mime(&img),
                name: None,
                bytes: &img,
            },
            |sent, total| {
                calls += 1;
                assert!(sent <= total && total == img.len() as u64);
            },
        )
        .await
        .unwrap();
    assert!(calls >= 4, "progress per 64 KiB chunk");
    let name = Path::new(&p.path)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert!(p.path.starts_with(folder.to_str().unwrap()), "{}", p.path);
    assert_eq!(name.len(), "20261201T101502Z-ab12cd34.png".len(), "{name}");
    assert!(
        name.ends_with(&format!("Z-{}.png", &sha_hex(&img)[..8])),
        "{name}"
    );
    assert_eq!(std::fs::read(&p.path).unwrap(), img);
    assert_eq!(p.text, format!("{} ", p.path));
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(Path::new(&p.path)), 0o600);
        for dir in [&r.join("paste"), &r.join("paste/.tmp"), &folder] {
            assert_eq!(mode(dir), 0o700, "{}", dir.display());
        }
    }
    assert!(files(&cwd).is_empty(), "nothing in the working directory");
    let notes = b"some notes\n".to_vec();
    let q = client
        .paste_upload(
            PasteUpload {
                session: &s.id.to_string(),
                mime: sniff_mime(&notes),
                name: Some("my notes.txt"),
                bytes: &notes,
            },
            |_, _| {},
        )
        .await
        .unwrap();
    assert!(
        q.path
            .ends_with(&format!("-{}-my_notes.txt", &sha_hex(&notes)[..8]))
    );

    // Pasted without Enter; the owner's last input time is set.
    assert_eq!(client.list_sessions().await.unwrap()[0].last_input_ms, 0);
    let r1 = client.paste_text("cat", &p.text).await.unwrap();
    assert!(!r1.bracketed);
    client.paste_text("cat", &q.text).await.unwrap();
    screen_has(&client, "cat", &format!("{}{}", p.text, q.text.trim_end())).await;
    let shown = client.read_session("cat", None).await.unwrap().text;
    assert_eq!(shown.matches(&p.path).count(), 1, "pasted once, no Enter");
    assert!(client.list_sessions().await.unwrap()[0].last_input_ms > 0);

    // Refusals, each with its message, before any data is taken.
    let big = vec![0u8; 16];
    let mut over = params("cat", "image/png", &big);
    over["size"] = json!(21u64 << 20);
    let refusals = [
        (json!({"session": "cat"}), "bad paste request: "),
        (over, "image is 21 MB; the limit is 20 MB"),
        (params("nope", "image/png", &img), "no such session: nope"),
    ];
    for (params, want) in refusals {
        let (code, message) = raw(&client, params, &big).await.unwrap_err();
        assert_eq!(code, 3);
        assert!(message.starts_with(want), "{message:?} vs {want:?}");
    }
    // Errors while receiving: wrong kind, checksum.
    let text = b"definitely not an image".to_vec();
    let (code, message) = raw(&client, params("cat", "image/png", &text), &text)
        .await
        .unwrap_err();
    assert_eq!((code, message.as_str()), (2, "not a PNG image"));
    let mut wrong = params("cat", "application/octet-stream", &text);
    wrong["sha256"] = json!(sha_hex(b"other"));
    let (_, message) = raw(&client, wrong, &text).await.unwrap_err();
    assert_eq!(message, "checksum mismatch");
    assert!(files(&r.join("paste/.tmp")).is_empty());

    // A cancel mid-upload, and a lost connection, leave no file.
    let half = png(400_000);
    let mut st = client
        .open_stream("paste.put", params("cat", "image/png", &half))
        .await
        .unwrap();
    st.send(&half[..200_000]).await.unwrap();
    until("temp file", || files(&r.join("paste/.tmp")).len() == 1).await;
    st.cancel();
    until("temp removed after cancel", || {
        files(&r.join("paste/.tmp")).is_empty()
    })
    .await;
    let other = endpoint_client(&socket).await.unwrap();
    let mut st = other
        .open_stream("paste.put", params("cat", "image/png", &half))
        .await
        .unwrap();
    st.send(&half[..200_000]).await.unwrap();
    until("temp file", || files(&r.join("paste/.tmp")).len() == 1).await;
    other.close().await;
    until("temp removed after disconnect", || {
        files(&r.join("paste/.tmp")).is_empty()
    })
    .await;
    assert_eq!(files(&folder).len(), 2);

    // A program that ends mid-upload: the file is stored, the paste fails,
    // the folder gets its end marker.
    let short = create(&client, "short", &["sh", "-c", "read x"]).await;
    let mut st = client
        .open_stream("paste.put", params("short", "image/png", &half))
        .await
        .unwrap();
    st.send(&half[..100_000]).await.unwrap();
    let mut att = client.attach("short", 80, 24).await.unwrap();
    att.send_input(b"\r");
    let end = Instant::now() + Duration::from_secs(20);
    while !client
        .list_sessions()
        .await
        .unwrap()
        .iter()
        .any(|s| s.id == short.id && s.state == divider_client::SessionState::Exited)
    {
        assert!(Instant::now() < end, "short exited");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    st.send(&half[100_000..]).await.unwrap();
    st.finish();
    let mut reply = Vec::new();
    while let Some(c) = st.recv().await {
        reply.extend(c.unwrap());
    }
    let stored: serde_json::Value = serde_json::from_slice(&reply).unwrap();
    assert!(Path::new(stored["path"].as_str().unwrap()).exists());
    let short_dir = r.join("paste").join(format!("{lineage}-{}", short.id));
    until("end marker", || short_dir.join(".ended").exists()).await;
    let e = client
        .paste_text("short", stored["text"].as_str().unwrap())
        .await
        .unwrap_err();
    assert!(matches!(&e, Error::Rpc(e) if e.code == 7), "{e}");
    // Now refused before any data.
    let (_, message) = raw(&client, params("short", "image/png", &img), &img)
        .await
        .unwrap_err();
    assert_eq!(message, "short has ended");
    drop(att);

    // Bad `session.paste` text.
    let e = client.paste_text("cat", "").await.unwrap_err();
    assert!(matches!(&e, Error::Rpc(e) if e.code == -32602), "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unsafe_paste_folder_is_refused() {
    let r = root("pu");
    let elsewhere = r.join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, r.join("paste")).unwrap();
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let client = endpoint_client(&socket).await.unwrap();
    create(&client, "s", &["sleep", "60"]).await;
    let img = png(1000);
    let e = client
        .paste_upload(
            PasteUpload {
                session: "s",
                mime: "image/png",
                name: None,
                bytes: &img,
            },
            |_, _| {},
        )
        .await
        .unwrap_err();
    let Error::Stream { code: 3, message } = e else {
        panic!("{e}");
    };
    assert!(
        message.starts_with("paste folder is not safe: ") && message.ends_with("a symbolic link"),
        "{message}"
    );
    assert!(files(&elsewhere).is_empty());
}

/// A connection the test can cut; reconnects reach `target`.
struct Cuttable {
    target: std::sync::Mutex<PathBuf>,
    up: AtomicBool,
    streams: std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl Cuttable {
    fn cut(&self) {
        for t in self.streams.lock().unwrap().drain(..) {
            t.abort();
        }
    }
}

async fn cuttable_client(net: Arc<Cuttable>) -> Client {
    Client::connect_with(move || {
        let net = net.clone();
        async move {
            if !net.up.load(Ordering::SeqCst) {
                return Err(std::io::Error::other("down"));
            }
            let target = net.target.lock().unwrap().clone();
            let far = divider_core::ipc::connect(&target).await?;
            let (ours, theirs) = tokio::io::duplex(1 << 16);
            let proxy = tokio::spawn(async move {
                let (mut fr, mut fw) = divider_core::ipc::split(far);
                let (mut tr, mut tw) = tokio::io::split(theirs);
                tokio::select! {
                    _ = tokio::io::copy(&mut fr, &mut tw) => {}
                    _ = tokio::io::copy(&mut tr, &mut fw) => {}
                }
            });
            net.streams.lock().unwrap().push(proxy);
            Ok(ours)
        }
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_upload_restarts_once_on_the_same_daemon_only() {
    let r = root("pr");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let net = Arc::new(Cuttable {
        target: std::sync::Mutex::new(socket.clone()),
        up: AtomicBool::new(true),
        streams: Default::default(),
    });
    let client = cuttable_client(net.clone()).await;
    let s = wide(&client, "cat").await;
    let folder = r
        .join("paste")
        .join(format!("{}-{}", client.lineage(), s.id));
    let img = png(8 << 20);
    let mut cut = false;
    let p = client
        .paste_upload(
            PasteUpload {
                session: "cat",
                mime: "image/png",
                name: None,
                bytes: &img,
            },
            |sent, _| {
                if !cut && sent > 2 << 20 {
                    cut = true;
                    net.cut();
                }
            },
        )
        .await
        .unwrap();
    assert!(cut);
    client.paste_text("cat", &p.text).await.unwrap();
    screen_has(&client, "cat", &p.path).await;
    assert_eq!(files(&folder).len(), 1, "exactly one file");
    until("no temp left", || files(&r.join("paste/.tmp")).is_empty()).await;
    let shown = client.read_session("cat", None).await.unwrap().text;
    assert_eq!(shown.matches(&p.path).count(), 1, "pasted once");

    // Reconnecting to another daemon (another lineage): the original error.
    let r2 = root("pr2");
    let (_d2, socket2) = daemon(&r2, "0.0.1-1123456789abcdef").await;
    let mut cut = false;
    let e = client
        .paste_upload(
            PasteUpload {
                session: "cat",
                mime: "image/png",
                name: None,
                bytes: &img,
            },
            |sent, _| {
                if !cut && sent > 2 << 20 {
                    cut = true;
                    *net.target.lock().unwrap() = socket2.clone();
                    net.cut();
                }
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(e, Error::Disconnected), "{e}");
    assert_eq!(files(&folder).len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn pastes_into_another_daemons_session_land_in_its_folder() {
    let r = root("prl");
    let (_a, a_socket) = daemon(&r, "0.0.1-aaaaaaaaaaaaaaaa").await;
    let a = endpoint_client(&a_socket).await.unwrap();
    let old = wide(&a, "old").await;
    let (_b, b_socket) = daemon(&r, "0.0.1-bbbbbbbbbbbbbbbb").await;
    let b = endpoint_client(&b_socket).await.unwrap();
    let end = Instant::now() + Duration::from_secs(15);
    let shown = loop {
        if let Some(s) = b
            .list_sessions()
            .await
            .unwrap()
            .into_iter()
            .find(|s| s.name == "old")
        {
            break s;
        }
        assert!(Instant::now() < end, "not shown");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let img = png(700_000);
    let p = b
        .paste_upload(
            PasteUpload {
                session: &shown.id.to_string(),
                mime: "image/png",
                name: None,
                bytes: &img,
            },
            |_, _| {},
        )
        .await
        .unwrap();
    let far_folder = r.join("paste").join(format!("{}-{}", a.lineage(), old.id));
    assert!(
        p.path.starts_with(far_folder.to_str().unwrap()),
        "{}",
        p.path
    );
    assert_eq!(std::fs::read(&p.path).unwrap(), img);
    let r1 = b.paste_text(&shown.id.to_string(), &p.text).await.unwrap();
    assert_eq!(r1.session, shown.id, "id mapped back");
    screen_has(&a, "old", &p.path).await;
    let listed = b.list_sessions().await;
    let end = Instant::now() + Duration::from_secs(10);
    let mut listed = listed.unwrap();
    while !listed
        .iter()
        .any(|s| s.id == shown.id && s.last_input_ms > 0)
    {
        assert!(Instant::now() < end, "far last_input_ms shown");
        tokio::time::sleep(Duration::from_millis(200)).await;
        listed = b.list_sessions().await.unwrap();
    }
    // The far side refuses: its message comes through unchanged.
    let text = b"not an image at all".to_vec();
    let (code, message) = raw(&b, params(&shown.id.to_string(), "image/png", &text), &text)
        .await
        .unwrap_err();
    assert_eq!((code, message.as_str()), (2, "not a PNG image"));
    // A near cancel reaches the far side: its temp file goes.
    let half = png(600_000);
    let mut st = b
        .open_stream(
            "paste.put",
            params(&shown.id.to_string(), "image/png", &half),
        )
        .await
        .unwrap();
    st.send(&half[..300_000]).await.unwrap();
    until("far temp", || files(&r.join("paste/.tmp")).len() == 1).await;
    st.cancel();
    until("far temp removed", || {
        files(&r.join("paste/.tmp")).is_empty()
    })
    .await;
}

/// A daemon of the previous build (no `paste`): its sessions refuse
/// pastes with a message naming it. `DIVIDER_OLD_BIN`: a 009–011 binary.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs DIVIDER_OLD_BIN: a 009-011 divider binary"]
async fn an_older_daemons_session_refuses_pastes() {
    let bin = std::env::var("DIVIDER_OLD_BIN").expect("DIVIDER_OLD_BIN");
    let home = root("pold");
    let status = std::process::Command::new(&bin)
        .arg("daemon")
        .env("HOME", &home)
        .status()
        .unwrap();
    assert!(status.success());
    let run = home.join(".divider/run");
    let old_socket = loop {
        if let Some(d) = std::fs::read_dir(&run).ok().and_then(|mut d| d.next())
            && let Ok(d) = d
            && d.path().join("d.sock").exists()
        {
            break d.path().join("d.sock");
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let instance = old_socket
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let a = endpoint_client(&old_socket).await.unwrap();
    assert!(!a.can_paste());
    let img = png(1000);
    let e = a
        .paste_upload(
            PasteUpload {
                session: "x",
                mime: "image/png",
                name: None,
                bytes: &img,
            },
            |_, _| {},
        )
        .await
        .unwrap_err();
    assert!(matches!(&e, Error::Rpc(e) if e.code == 40), "{e}");
    create(&a, "old", &["sleep", "600"]).await;
    let (_b, b_socket) = daemon(&home.join(".divider"), "0.0.1-bbbbbbbbbbbbbbbb").await;
    let b = endpoint_client(&b_socket).await.unwrap();
    let end = Instant::now() + Duration::from_secs(15);
    let shown = loop {
        if let Some(s) = b
            .list_sessions()
            .await
            .unwrap()
            .into_iter()
            .find(|s| s.name == "old")
        {
            break s;
        }
        assert!(Instant::now() < end, "not shown");
        tokio::time::sleep(Duration::from_millis(100)).await;
    };
    let e = b
        .paste_upload(
            PasteUpload {
                session: &shown.id.to_string(),
                mime: "image/png",
                name: None,
                bytes: &img,
            },
            |_, _| {},
        )
        .await
        .unwrap_err();
    let Error::Stream { code: 3, message } = e else {
        panic!("{e}");
    };
    assert_eq!(
        message,
        format!("old belongs to an older Divider ({instance}) that cannot receive pastes")
    );
    let pid: i32 = std::fs::read_to_string(old_socket.with_file_name("daemon.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: ends the daemon this test started.
    unsafe { libc::kill(pid, libc::SIGKILL) };
}
