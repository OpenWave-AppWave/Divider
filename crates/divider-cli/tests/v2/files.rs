//! Spec 015 against in-process daemons: the `fs.*` methods, `fs.read`,
//! `fs.write` and `fs.search` over real streams through the client library
//! (refusal order, conflicts, resume after a cut connection, archives,
//! cancel cleanup, free space), watches across a reconnect, and the
//! protocol-1 / no-`files` boundary.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

use divider_client::{
    Client, Conflict, CreateKind, Error, Progress, ReadFile, SearchItem, SearchParams,
    SearchStream, code,
};
use divider_core::testkit::Rng;
use divider_proto::fs::{ReadHeader, WriteParams};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::{daemon, root};
use crate::common::endpoint_client;

fn sha_hex(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn rpc_code(e: &Error) -> i64 {
    match e {
        Error::Rpc(r) => r.code,
        e => panic!("not an rpc error: {e}"),
    }
}

fn data(n: usize, seed: u8) -> Vec<u8> {
    (0..n)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

/// Files in `dir`, sorted.
fn names(dir: &Path) -> Vec<String> {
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
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A raw stream's outcome: its data, or the daemon's error object.
async fn raw(
    client: &Client,
    kind: &str,
    params: serde_json::Value,
    send: &[u8],
) -> Result<Vec<u8>, divider_client::RpcError> {
    let mut st = client.open_stream(kind, params).await.unwrap();
    let mut got = Vec::new();
    // fs.write answers its first line before the client's data.
    if kind == "fs.write" {
        match st.recv().await {
            Some(Ok(c)) => got.extend_from_slice(&c),
            Some(Err(Error::Stream { message, .. })) => {
                return Err(divider_proto::fs::parse_close_message(&message));
            }
            other => panic!("{other:?}"),
        }
        for c in send.chunks(64 * 1024) {
            if st.send(c).await.is_err() {
                break;
            }
        }
    }
    st.finish();
    while let Some(c) = st.recv().await {
        match c {
            Ok(c) => got.extend_from_slice(&c),
            Err(Error::Stream { message, .. }) => {
                return Err(divider_proto::fs::parse_close_message(&message));
            }
            Err(e) => panic!("{e}"),
        }
    }
    Ok(got)
}

fn set_mtime(p: &Path, t: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(p)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn methods_end_to_end() {
    let r = root("fsm");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let c = endpoint_client(&socket).await.unwrap();
    assert!(c.has_files());
    let info = c.fs_info().await.unwrap();
    assert!(!info.home.is_empty());
    let w = r.join("work");
    std::fs::create_dir_all(w.join("src")).unwrap();
    std::fs::write(w.join("src/main.rs"), "fn main() {}\n").unwrap();
    std::fs::write(w.join("docs.md"), "x").unwrap();
    let l = c.fs_list(&s(&w), 0, 100).await.unwrap();
    let got: Vec<&str> = l.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(got, ["src", "docs.md"]);
    let st = c
        .fs_stat(&[s(&w.join("docs.md")), s(&w.join("nope"))])
        .await
        .unwrap();
    assert!(st[0].is_some() && st[1].is_none());
    let e = c.fs_list("relative/path", 0, 10).await.unwrap_err();
    assert_eq!(rpc_code(&e), code::FS_INVALID_PATH);
    let e = c.fs_list(&s(&w.join("a/../b")), 0, 10).await.unwrap_err();
    assert_eq!(rpc_code(&e), code::FS_INVALID_PATH);
    let f = c
        .fs_create(&s(&w), "new.txt", CreateKind::File)
        .await
        .unwrap();
    assert_eq!(f.size, 0);
    let e = c
        .fs_create(&s(&w), "new.txt", CreateKind::Dir)
        .await
        .unwrap_err();
    assert_eq!(rpc_code(&e), code::FS_EXISTS);
    let renamed = c.fs_rename(&f.path, "renamed.txt").await.unwrap();
    let moved = c.fs_move(&renamed.path, &s(&w.join("src"))).await.unwrap();
    assert_eq!(moved.path, s(&w.join("src/renamed.txt")));
    assert_eq!(c.fs_delete(&s(&w.join("src"))).await.unwrap(), 3);
    let e = c.fs_delete(&info.home).await.unwrap_err();
    assert_eq!(rpc_code(&e), code::FS_INVALID_PATH);
    // Quick open: repeated while indexing, then complete.
    std::fs::create_dir_all(w.join("lib")).unwrap();
    std::fs::write(w.join("lib/main_helper.rs"), "").unwrap();
    let mut found = c.fs_find(&s(&w), "main", 10).await.unwrap();
    while !found.complete {
        tokio::time::sleep(Duration::from_millis(50)).await;
        found = c.fs_find(&s(&w), "main", 10).await.unwrap();
    }
    assert_eq!(found.items.len(), 1);
    assert!(found.items[0].rel.ends_with("main_helper.rs"));
    let e = c
        .fs_find(&s(&w.join("docs.md")), "x", 10)
        .await
        .unwrap_err();
    assert_eq!(rpc_code(&e), code::FS_WRONG_KIND);
}

/// T011 / T033: tags, conditional saves, kinds, resume by offset.
#[tokio::test(flavor = "multi_thread")]
async fn reads_saves_and_conflicts() {
    let r = root("fsc");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let c = endpoint_client(&socket).await.unwrap();
    let f = r.join("a.txt");
    std::fs::write(&f, "aaaa").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o640)).unwrap();
    }
    let t0 = SystemTime::now();
    set_mtime(&f, t0);
    let ReadFile::Content(first) = c.read_file(&s(&f), 1 << 20).await.unwrap() else {
        panic!("small text is content");
    };
    assert_eq!(first.bytes, b"aaaa");
    // Someone rewrites it: same size, same second.
    std::fs::write(&f, "bbbb").unwrap();
    set_mtime(&f, t0);
    let e = c
        .write_file(&s(&f), b"mine", Some(&first.etag))
        .await
        .unwrap_err();
    let Error::Rpc(conflict) = &e else {
        panic!("{e}")
    };
    assert_eq!(conflict.code, code::FS_CONFLICT);
    assert_eq!(std::fs::read(&f).unwrap(), b"bbbb", "file untouched");
    let ReadFile::Content(now) = c.read_file(&s(&f), 1 << 20).await.unwrap() else {
        panic!()
    };
    assert_eq!(conflict.data.as_ref().unwrap()["etag"], now.etag.as_str());
    let saved = c
        .write_file(&s(&f), b"mine!", Some(&now.etag))
        .await
        .unwrap();
    assert_eq!(std::fs::read(&f).unwrap(), b"mine!");
    assert!(saved.etag.is_some());
    #[cfg(unix)]
    assert_eq!(saved.entry.mode.unwrap() & 0o777, 0o640, "mode kept");
    let e = c.write_file(&s(&f), b"x", None).await.unwrap_err();
    assert_eq!(rpc_code(&e), code::FS_EXISTS);
    c.write_file(&s(&r.join("new.txt")), b"new", None)
        .await
        .unwrap();
    // Kinds and stale reads.
    let e = c.read_file(&s(&r), 10).await.unwrap_err();
    assert_eq!(rpc_code(&e), code::FS_WRONG_KIND);
    let e = raw(
        &c,
        "fs.read",
        json!({"path": s(&f), "if_match": first.etag}),
        &[],
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, code::FS_CONFLICT);
    // Resume from an offset with the current tag.
    let tag = saved.etag.unwrap();
    let got = raw(
        &c,
        "fs.read",
        json!({"path": s(&f), "offset": 2, "if_match": tag}),
        &[],
    )
    .await
    .unwrap();
    let nl = got.iter().position(|b| *b == b'\n').unwrap();
    let header: ReadHeader = serde_json::from_slice(&got[..nl]).unwrap();
    assert!(matches!(header, ReadHeader::File { size: 5, .. }));
    assert_eq!(&got[nl + 1..], b"ne!");
    let e = raw(&c, "fs.read", json!({"path": s(&f), "offset": 99}), &[])
        .await
        .unwrap_err();
    assert_eq!(e.code, code::INVALID_PARAMS);
    // Binary and too-large files stop after the header.
    std::fs::write(r.join("bin"), b"\0\x01\x02").unwrap();
    assert!(matches!(
        c.read_file(&s(&r.join("bin")), 1 << 20).await.unwrap(),
        ReadFile::Skipped { binary: true, .. }
    ));
    assert!(matches!(
        c.read_file(&s(&f), 2).await.unwrap(),
        ReadFile::Skipped { size: 5, .. }
    ));
}

/// A large file appended to while it is downloaded fails with CONFLICT.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_growing_during_a_large_read_conflicts() {
    let r = root("fsg");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let c = endpoint_client(&socket).await.unwrap();
    let f = r.join("big.bin");
    std::fs::write(&f, data(20 << 20, 1)).unwrap();
    let mut st = c
        .open_stream("fs.read", json!({"path": s(&f)}))
        .await
        .unwrap();
    st.finish();
    let first = st.recv().await.unwrap().unwrap();
    assert!(first.starts_with(b"{\"kind\":\"file\""));
    use std::io::Write;
    std::fs::OpenOptions::new()
        .append(true)
        .open(&f)
        .unwrap()
        .write_all(b"more")
        .unwrap();
    let mut outcome = None;
    while let Some(c) = st.recv().await {
        if let Err(Error::Stream { message, .. }) = c {
            outcome = Some(divider_proto::fs::parse_close_message(&message));
        }
    }
    assert_eq!(outcome.expect("an error").code, code::FS_CONFLICT);
}

/// SC-007 / US7 #3: a reader never sees a mixed file during saves.
#[tokio::test(flavor = "multi_thread")]
async fn readers_never_see_a_mixed_file_during_saves() {
    let r = root("fsx");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let c = endpoint_client(&socket).await.unwrap();
    let f = r.join("hot.txt");
    std::fs::write(&f, vec![b'A'; 4096]).unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let (path, stop2) = (f.clone(), stop.clone());
    let reader = std::thread::spawn(move || {
        let mut reads = 0u64;
        while !stop2.load(Ordering::Relaxed) {
            let b = std::fs::read(&path).unwrap();
            assert_eq!(b.len(), 4096, "torn length");
            assert!(b.iter().all(|x| *x == b[0]), "mixed content");
            reads += 1;
        }
        reads
    });
    for i in 0..1000 {
        let byte = if i % 2 == 0 { b'B' } else { b'A' };
        c.write_file(&s(&f), &vec![byte; 4096], Some("*"))
            .await
            .unwrap();
    }
    stop.store(true, Ordering::Relaxed);
    assert!(reader.join().unwrap() > 0);
}

/// A connection the test can cut; reconnects reach the same daemon. Counts
/// the bytes it carried each way.
pub(super) struct Cuttable {
    target: PathBuf,
    proxies: std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// Client → daemon.
    up: AtomicU64,
    /// Daemon → client.
    down: AtomicU64,
}

impl Cuttable {
    pub(super) fn new(target: PathBuf) -> Arc<Cuttable> {
        Arc::new(Cuttable {
            target,
            proxies: Default::default(),
            up: AtomicU64::new(0),
            down: AtomicU64::new(0),
        })
    }

    pub(super) fn cut(&self) {
        for t in self.proxies.lock().unwrap().drain(..) {
            t.abort();
        }
    }
}

/// Copies `r` to `w`, adding the bytes delivered to `n`.
async fn pipe(mut r: impl AsyncRead + Unpin, mut w: impl AsyncWrite + Unpin, n: &AtomicU64) {
    let mut buf = vec![0u8; 64 * 1024];
    while let Ok(k) = r.read(&mut buf).await
        && k > 0
    {
        if w.write_all(&buf[..k]).await.is_err() {
            return;
        }
        n.fetch_add(k as u64, Ordering::Relaxed);
    }
}

pub(super) async fn cuttable_client(net: Arc<Cuttable>) -> Client {
    Client::connect_with(move || {
        let net = net.clone();
        async move {
            let far = divider_core::ipc::connect(&net.target).await?;
            let (ours, theirs) = tokio::io::duplex(1 << 16);
            let counts = net.clone();
            let proxy = tokio::spawn(async move {
                let (fr, fw) = divider_core::ipc::split(far);
                let (tr, tw) = tokio::io::split(theirs);
                tokio::select! {
                    _ = pipe(fr, tw, &counts.down) => {}
                    _ = pipe(tr, fw, &counts.up) => {}
                }
            });
            net.proxies.lock().unwrap().push(proxy);
            Ok(ours)
        }
    })
    .await
    .unwrap()
}

/// T021: an upload cut at ~30 % continues from the bytes on the host.
#[tokio::test(flavor = "multi_thread")]
async fn upload_resumes_after_a_cut_connection() {
    let r = root("fsu");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let net = Cuttable::new(socket);
    let c = cuttable_client(net.clone()).await;
    let src = r.join("local.bin");
    let body = data(8 << 20, 7);
    std::fs::write(&src, &body).unwrap();
    let dest = r.join("remote");
    std::fs::create_dir(&dest).unwrap();
    let (mut cut, mut last, mut resumed_at) = (false, 0u64, None);
    let up = c
        .upload(&src, &s(&dest), Conflict::Fail, |p| {
            if p.done < last && resumed_at.is_none() {
                resumed_at = Some(p.done);
            }
            last = p.done;
            if !cut && p.done > (8 << 20) * 3 / 10 {
                cut = true;
                net.cut();
            }
        })
        .await
        .unwrap();
    assert!(cut);
    let resumed_at = resumed_at.expect("progress went back after the cut");
    assert!(
        resumed_at > 1 << 20,
        "continued from the host's bytes: {resumed_at}"
    );
    assert_eq!(std::fs::read(dest.join("local.bin")).unwrap(), body);
    assert_eq!(up.result.entry.size, body.len() as u64);
    assert!(names(&r.join("upload")).is_empty(), "part committed");
}

/// T021: a cut download continues by offset; a file changed meanwhile
/// restarts it once from 0.
#[tokio::test(flavor = "multi_thread")]
async fn download_resumes_and_restarts_on_change() {
    let r = root("fsd");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let net = Cuttable::new(socket);
    let c = cuttable_client(net.clone()).await;
    let remote = r.join("big.bin");
    let body = data(24 << 20, 3);
    std::fs::write(&remote, &body).unwrap();
    let local = r.join("local");
    std::fs::create_dir(&local).unwrap();
    let entry = c.fs_stat(&[s(&remote)]).await.unwrap().remove(0).unwrap();
    let mut cut = false;
    let got = c
        .download(&entry, &local, Conflict::Fail, |p| {
            if !cut && p.done > (24 << 20) * 3 / 10 {
                cut = true;
                net.cut();
            }
        })
        .await
        .unwrap();
    assert!(cut);
    assert_eq!(std::fs::read(&got.path).unwrap(), body);
    // Changed while cut: the resume is refused, the download restarts.
    let changed = data(24 << 20, 9);
    let (mut cut, mut restarted) = (false, false);
    let mut last = 0;
    let got = c
        .download(&entry, &local, Conflict::KeepBoth, |p| {
            if p.done < last {
                restarted = true;
            }
            last = p.done;
            if !cut && p.done > (24 << 20) * 3 / 10 {
                cut = true;
                net.cut();
                std::fs::write(&remote, &changed).unwrap();
            }
        })
        .await
        .unwrap();
    assert!(cut && restarted);
    assert_eq!(got.path, local.join("big (1).bin"));
    assert_eq!(std::fs::read(&got.path).unwrap(), changed);
    assert!(!names(&local).iter().any(|n| n.ends_with(".divider-part")));
}

/// T019 / T021: folders both ways, links skipped, never merged.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn folder_round_trip() {
    let r = root("fsf");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let c = endpoint_client(&socket).await.unwrap();
    let src = r.join("proj");
    std::fs::create_dir_all(src.join("a/b")).unwrap();
    std::fs::create_dir_all(src.join("empty")).unwrap();
    std::fs::write(src.join("a/b/f.txt"), "deep").unwrap();
    std::fs::write(src.join("top.txt"), "top").unwrap();
    std::os::unix::fs::symlink("/etc/passwd", src.join("link")).unwrap();
    let remote = r.join("remote");
    std::fs::create_dir(&remote).unwrap();
    let up = c
        .upload(&src, &s(&remote), Conflict::Fail, |_| {})
        .await
        .unwrap();
    assert_eq!(up.result.skipped_links, 1);
    assert_eq!(names(&remote.join("proj")), ["a", "empty", "top.txt"]);
    assert_eq!(
        std::fs::read(remote.join("proj/a/b/f.txt")).unwrap(),
        b"deep"
    );
    let e = c
        .upload(&src, &s(&remote), Conflict::Fail, |_| {})
        .await
        .unwrap_err();
    assert_eq!(rpc_code(&e), code::FS_EXISTS);
    let kept = c
        .upload(&src, &s(&remote), Conflict::KeepBoth, |_| {})
        .await
        .unwrap();
    assert_eq!(kept.result.entry.name, "proj (1)");
    // A link inside the remote copy is downloaded as skipped.
    std::os::unix::fs::symlink("/", remote.join("proj/to-root")).unwrap();
    let back = r.join("back");
    std::fs::create_dir(&back).unwrap();
    let entry = c
        .fs_stat(&[s(&remote.join("proj"))])
        .await
        .unwrap()
        .remove(0)
        .unwrap();
    let got = c
        .download(&entry, &back, Conflict::Fail, |_| {})
        .await
        .unwrap();
    assert_eq!(got.skipped_links, 1);
    assert_eq!(names(&back.join("proj")), ["a", "empty", "top.txt"]);
    assert_eq!(std::fs::read(back.join("proj/top.txt")).unwrap(), b"top");
    let e = c
        .download(&entry, &back, Conflict::Fail, |_| {})
        .await
        .unwrap_err();
    assert_eq!(rpc_code(&e), code::FS_EXISTS);
    assert!(names(&back).iter().all(|n| !n.contains("divider-part")));
}

/// A tar header for `name` (written raw: the tar crate refuses `..`).
fn tar_entry(name: &[u8], kind: u8, body: &[u8]) -> Vec<u8> {
    let mut h = [0u8; 512];
    h[..name.len()].copy_from_slice(name);
    h[100..107].copy_from_slice(b"0000644");
    h[108..115].copy_from_slice(b"0000000");
    h[116..123].copy_from_slice(b"0000000");
    h[124..135].copy_from_slice(format!("{:011o}", body.len()).as_bytes());
    h[136..147].copy_from_slice(b"00000000000");
    h[156] = kind;
    h[157..161].copy_from_slice(b"/etc");
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[148..156].copy_from_slice(b"        ");
    let sum: u32 = h.iter().map(|b| u32::from(*b)).sum();
    h[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    let mut out = h.to_vec();
    out.extend_from_slice(body);
    out.resize(out.len().div_ceil(512) * 512, 0);
    out
}

/// T019: crafted archives never write outside; truncation leaves nothing.
#[tokio::test(flavor = "multi_thread")]
async fn crafted_archives_are_refused() {
    let r = root("fsa");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let c = endpoint_client(&socket).await.unwrap();
    let dest = r.join("in");
    std::fs::create_dir(&dest).unwrap();
    let write = |name: &str| json!({"path": s(&dest.join(name)), "archive": true, "bytes": 10});
    let end = vec![0u8; 1024];
    for bad in [&b"../escape.txt"[..], b"/abs.txt", b"a/../../x"] {
        let mut t = tar_entry(bad, b'0', b"evil");
        t.extend_from_slice(&end);
        let e = raw(&c, "fs.write", write("x"), &t).await.unwrap_err();
        assert_eq!(e.code, code::FS_INVALID_PATH, "{bad:?}");
    }
    assert!(!r.join("escape.txt").exists() && !Path::new("/abs.txt").exists());
    // Links are skipped and counted.
    let mut t = tar_entry(b"ok.txt", b'0', b"fine");
    t.extend(tar_entry(b"sym", b'2', b""));
    t.extend(tar_entry(b"hard", b'1', b""));
    t.extend_from_slice(&end);
    let out = raw(&c, "fs.write", write("good"), &t).await.unwrap();
    let last = out.split(|b| *b == b'\n').rfind(|l| !l.is_empty()).unwrap();
    let res: divider_client::WriteResult = serde_json::from_slice(last).unwrap();
    assert_eq!(res.skipped_links, 2);
    assert_eq!(names(&dest.join("good")), ["ok.txt"]);
    // Truncated: no end marker.
    let t = tar_entry(b"cut.txt", b'0', &[1u8; 2000]);
    let e = raw(&c, "fs.write", write("cut"), &t[..1024])
        .await
        .unwrap_err();
    assert_eq!(e.code, code::FS_IO_ERROR);
    assert_eq!(names(&dest), ["good"], "nothing left behind");
    assert!(names(&r.join("upload")).is_empty());
}

/// T018: refusals in order, keep-both, free space, cancel, BUSY.
#[tokio::test(flavor = "multi_thread")]
async fn write_refusals_and_cleanup() {
    let r = root("fsw");
    let (d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let c = endpoint_client(&socket).await.unwrap();
    let body = b"hello world";
    let params = |name: &str, extra: serde_json::Value| {
        let mut p = serde_json::to_value(WriteParams {
            path: s(&r.join(name)),
            size: Some(body.len() as u64),
            sha256: Some(sha_hex(body)),
            ..Default::default()
        })
        .unwrap();
        p.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        p
    };
    raw(&c, "fs.write", params("a.txt", json!({})), body)
        .await
        .unwrap();
    let e = raw(&c, "fs.write", params("a.txt", json!({})), body)
        .await
        .unwrap_err();
    assert_eq!(e.code, code::FS_EXISTS);
    assert_eq!(e.data.unwrap()["path"], s(&r.join("a.txt")));
    for _ in 0..2 {
        raw(
            &c,
            "fs.write",
            params("a.txt", json!({"keep_both": true})),
            body,
        )
        .await
        .unwrap();
    }
    assert!(names(&r).contains(&"a (2).txt".to_owned()));
    let e = raw(
        &c,
        "fs.write",
        params("a.txt", json!({"if_match": "1-2-3-4--"})),
        body,
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, code::FS_CONFLICT);
    let e = raw(
        &c,
        "fs.write",
        params("b.txt", json!({"keep_both": true, "if_match": "*"})),
        body,
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, code::INVALID_PARAMS);
    let e = raw(&c, "fs.write", params("nodir/b.txt", json!({})), body)
        .await
        .unwrap_err();
    assert_eq!(e.code, code::FS_NOT_FOUND);
    // Checksum and size.
    let e = raw(&c, "fs.write", params("c.txt", json!({})), b"hello WORLD")
        .await
        .unwrap_err();
    assert_eq!(
        (e.code, e.message.as_str()),
        (code::FS_IO_ERROR, "checksum mismatch")
    );
    let e = raw(
        &c,
        "fs.write",
        params("c.txt", json!({})),
        b"hello world, and more",
    )
    .await
    .unwrap_err();
    assert_eq!(e.code, code::INVALID_PARAMS);
    assert!(!r.join("c.txt").exists());
    // Free space (injected): size + 64 MiB must fit.
    d.files().set_free_space(Some(10 << 20));
    let e = raw(&c, "fs.write", params("d.txt", json!({})), body)
        .await
        .unwrap_err();
    assert_eq!(e.code, code::FS_NO_SPACE);
    assert_eq!(e.data.unwrap()["free"], 10 << 20);
    d.files().set_free_space(Some(super::FREE));
    // The same upload_id twice at once → BUSY; CANCEL removes the part.
    let id = "0123456789abcdef0123456789abcdef";
    let mut big = params("e.bin", json!({"upload_id": id}));
    big["size"] = json!(4u64 << 20);
    big["sha256"] = json!(sha_hex(&data(4 << 20, 1)));
    let mut first = c.open_stream("fs.write", big.clone()).await.unwrap();
    assert!(first.recv().await.unwrap().is_ok());
    first.send(&data(1 << 20, 1)[..100_000]).await.unwrap();
    let e = raw(&c, "fs.write", big.clone(), &[]).await.unwrap_err();
    assert_eq!(e.code, code::FS_BUSY);
    let part = r.join("upload").join(format!("{id}.part"));
    until("part written", || {
        std::fs::metadata(&part).is_ok_and(|m| m.len() == 100_000)
    })
    .await;
    first.cancel();
    until("part removed on cancel", || !part.exists()).await;
    // Interrupted (connection gone): the part stays; a re-open resumes it.
    let body4 = data(4 << 20, 1);
    let mut s1 = c.open_stream("fs.write", big.clone()).await.unwrap();
    assert!(s1.recv().await.unwrap().is_ok());
    s1.send(&body4[..1 << 20]).await.unwrap();
    until("1 MiB on the host", || {
        std::fs::metadata(&part).is_ok_and(|m| m.len() == 1 << 20)
    })
    .await;
    c.close().await;
    drop(s1);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(part.exists(), "kept after a disconnect");
    let c = endpoint_client(&socket).await.unwrap();
    let mut s2 = c.open_stream("fs.write", big).await.unwrap();
    let start = s2.recv().await.unwrap().unwrap();
    assert_eq!(start, b"{\"offset\":1048576}\n");
    s2.send(&body4[1 << 20..]).await.unwrap();
    s2.finish();
    while let Some(x) = s2.recv().await {
        x.unwrap();
    }
    assert_eq!(std::fs::read(r.join("e.bin")).unwrap(), body4);
}

/// T012: watches report within a second and survive a reconnect.
#[tokio::test(flavor = "multi_thread")]
async fn watches_notify_and_come_back_after_a_reconnect() {
    let r = root("fsn");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let net = Cuttable::new(socket);
    let c = cuttable_client(net.clone()).await;
    let w = r.join("watched");
    std::fs::create_dir(&w).unwrap();
    let mut changes = c.fs_changes();
    let res = c.fs_watch(&[s(&w)]).await.unwrap();
    assert_eq!(res.watching, [s(&w)]);
    std::fs::write(w.join("one"), "1").unwrap();
    let got = tokio::time::timeout(Duration::from_secs(1), changes.recv())
        .await
        .expect("within 1 s")
        .unwrap();
    assert_eq!(got.paths, [s(&w)]);
    net.cut();
    let rescan = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let c = changes.recv().await.unwrap();
            if c.rescan {
                return c;
            }
        }
    })
    .await
    .expect("a rescan after the reconnect");
    assert!(rescan.paths.is_empty());
    std::fs::write(w.join("two"), "2").unwrap();
    let got = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let c = changes.recv().await.unwrap();
            if c.paths.contains(&s(&w)) {
                return c;
            }
        }
    })
    .await
    .expect("watch re-sent");
    assert!(!got.rescan);
}

/// T024: streamed search, BUSY beyond two per connection, cancel frees.
#[tokio::test(flavor = "multi_thread")]
async fn search_streams_limits_and_cancel() {
    let r = root("fss");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let c = endpoint_client(&socket).await.unwrap();
    let w = r.join("tree");
    std::fs::create_dir(&w).unwrap();
    let line = format!("needle {}\n", "x".repeat(400));
    for i in 0..400 {
        std::fs::write(w.join(format!("f{i}.txt")), line.repeat(100)).unwrap();
    }
    std::fs::write(w.join("one.rs"), "fn needle_here() {}\n").unwrap();
    let p = SearchParams {
        root: s(&w),
        query: "needle_here".into(),
        ..Default::default()
    };
    let mut st = c.search(p).await.unwrap();
    let mut files = Vec::new();
    let summary = loop {
        match st.next().await.unwrap().unwrap() {
            SearchItem::File(f) => files.push(f),
            SearchItem::Done(s) => break s,
            SearchItem::Restarted => panic!("no reconnect here"),
        }
    };
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].matches[0].ranges, [[3, 14]]);
    assert_eq!((summary.files, summary.matches), (1, 1));
    // Two searches producing more than the credit window, not read.
    let big = || SearchParams {
        root: s(&w),
        query: "needle".into(),
        ..Default::default()
    };
    let a = c.search(big()).await.unwrap();
    let b = c.search(big()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut third = c.search(big()).await.unwrap();
    match third.next().await.unwrap() {
        Err(Error::Rpc(e)) => assert_eq!(e.code, code::FS_BUSY),
        other => panic!("{other:?}"),
    }
    drop(a);
    drop(b);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut again = c.search(big()).await.unwrap();
    assert!(matches!(
        again.next().await.unwrap(),
        Ok(SearchItem::File(_))
    ));
    let e = c
        .search(SearchParams {
            root: s(&w),
            query: "(".into(),
            regex: true,
            ..Default::default()
        })
        .await
        .unwrap()
        .next()
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(rpc_code(&e), code::INVALID_PARAMS);
}

/// T037: protocol-1 connections and connections without `files` get no
/// `fs.*` (and so never `fs.changed`).
#[tokio::test(flavor = "multi_thread")]
async fn no_files_without_the_capability() {
    let r = root("fsp");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let sock = socket.clone();
    tokio::task::spawn_blocking(move || {
        for (protocol, caps) in [(1u32, vec![]), (2, vec!["streams".to_owned()])] {
            let mut st =
                divider_core::ipc::connect_blocking(&sock, Some(Duration::from_secs(10))).unwrap();
            let hello = divider_proto::rpc::HelloParams {
                protocol,
                client_version: "0.0.1".into(),
                capabilities: caps,
            };
            divider_core::ipc::call(&mut st, 1, "hello", hello).unwrap();
            let e = divider_core::ipc::call(&mut st, 2, "fs.watch", json!({"paths": ["~"]}))
                .unwrap_err();
            assert!(e.contains("unknown method"), "{e}");
        }
    })
    .await
    .unwrap();
}

/// Waits until the client is connected again after a cut.
async fn relinked(c: &Client) {
    let end = Instant::now() + Duration::from_secs(20);
    while c.fs_info().await.is_err() {
        assert!(Instant::now() < end, "no reconnect");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// T041 (SC-006): 50 transfers (uploads and downloads in turn), each cut at
/// a random point, resume by themselves, end byte-identical and re-send at
/// most 2 MiB over the link (counted on the wire, protocol overhead
/// included).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored"]
async fn fifty_cut_transfers_resume_byte_identical() {
    const SIZE: u64 = 16 << 20;
    let r = root("fsr");
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let net = Cuttable::new(socket);
    let c = cuttable_client(net.clone()).await;
    let (local, remote) = (r.join("local"), r.join("remote"));
    std::fs::create_dir_all(&local).unwrap();
    std::fs::create_dir_all(&remote).unwrap();
    let mut rng = Rng::new(15_006);
    let mut worst = 0;
    for run in 0..50u64 {
        let body = data(SIZE as usize, run as u8);
        let at = SIZE * (5 + rng.below(90)) / 100;
        let mut cut = false;
        let mut on_progress = |p: Progress| {
            if !cut && p.done > at {
                cut = true;
                net.cut();
            }
        };
        let name = format!("f{run}.bin");
        let (got, wire) = if run % 2 == 0 {
            let src = local.join(&name);
            std::fs::write(&src, &body).unwrap();
            let before = net.up.load(Ordering::Relaxed);
            c.upload(&src, &s(&remote), Conflict::Fail, &mut on_progress)
                .await
                .unwrap();
            std::fs::remove_file(&src).unwrap();
            (remote.join(&name), net.up.load(Ordering::Relaxed) - before)
        } else {
            let src = remote.join(&name);
            std::fs::write(&src, &body).unwrap();
            let entry = c.fs_stat(&[s(&src)]).await.unwrap().remove(0).unwrap();
            let before = net.down.load(Ordering::Relaxed);
            let got = c
                .download(&entry, &local, Conflict::Fail, &mut on_progress)
                .await
                .unwrap();
            std::fs::remove_file(&src).unwrap();
            (got.path, net.down.load(Ordering::Relaxed) - before)
        };
        assert!(cut, "run {run}: no cut at {at}");
        assert!(
            std::fs::read(&got).unwrap() == body,
            "run {run}: not byte-identical"
        );
        std::fs::remove_file(&got).unwrap();
        let resent = wire.saturating_sub(SIZE);
        assert!(resent <= 2 << 20, "run {run}: {resent} bytes re-sent");
        worst = worst.max(resent);
    }
    assert!(names(&r.join("upload")).is_empty(), "parts committed");
    eprintln!(
        "SC-006: 50 cut transfers resumed byte-identical; at most {worst} bytes re-sent (protocol overhead included)"
    );
}

/// T041 (SC-007): 100 writes of 2 MiB over four names, faults injected in
/// four of every five (cancel or connection cut half way, checksum error,
/// full disk through the injected free space), every other one a resumable
/// upload: a reader polling the final names never sees partial or mixed
/// content, each name holds its old or its new content, no temp file stays.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored"]
async fn hundred_faulty_writes_never_show_partial_content() {
    const SIZE: usize = 2 << 20;
    let r = root("fsk");
    let (d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let net = Cuttable::new(socket);
    let c = cuttable_client(net.clone()).await;
    let dir = r.join("w");
    std::fs::create_dir(&dir).unwrap();
    let targets: Vec<PathBuf> = (0..4).map(|i| dir.join(format!("f{i}.bin"))).collect();
    let stop = Arc::new(AtomicBool::new(false));
    let reader = {
        let (targets, stop) = (targets.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut reads = 0u64;
            while !stop.load(Ordering::Relaxed) {
                for p in &targets {
                    if let Ok(b) = std::fs::read(p) {
                        assert_eq!(b.len(), SIZE, "partial content in {}", p.display());
                        assert!(
                            b.iter().all(|x| *x == b[0]),
                            "mixed content in {}",
                            p.display()
                        );
                        reads += 1;
                    }
                }
            }
            reads
        })
    };
    let mut held: [Option<u8>; 4] = [None; 4];
    for trial in 0..100usize {
        let (i, fault) = (trial % 4, trial / 4 % 5);
        let byte = b'a' + (trial % 26) as u8;
        let body = vec![byte; SIZE];
        let mut p = json!({"path": s(&targets[i]), "size": SIZE, "sha256": sha_hex(&body)});
        if held[i].is_some() {
            p["if_match"] = json!("*");
        }
        if trial % 2 == 1 {
            p["upload_id"] = json!(format!("{:032x}", trial + 1));
        }
        match fault {
            0 => {
                raw(&c, "fs.write", p, &body).await.unwrap();
                held[i] = Some(byte);
            }
            1 | 2 => {
                let mut st = c.open_stream("fs.write", p).await.unwrap();
                assert!(st.recv().await.unwrap().is_ok());
                st.send(&body[..SIZE / 2]).await.unwrap();
                if fault == 1 {
                    st.cancel();
                } else {
                    net.cut();
                    drop(st);
                    relinked(&c).await;
                }
            }
            3 => {
                let mut bad = body.clone();
                bad[SIZE - 1] ^= 1;
                let e = raw(&c, "fs.write", p, &bad).await.unwrap_err();
                assert_eq!(e.code, code::FS_IO_ERROR, "trial {trial}");
            }
            _ => {
                d.files().set_free_space(Some(1 << 20));
                let e = raw(&c, "fs.write", p, &body).await.unwrap_err();
                assert_eq!(e.code, code::FS_NO_SPACE, "trial {trial}");
                d.files().set_free_space(Some(super::FREE));
            }
        }
        until("temp files removed", || {
            names(&dir).iter().all(|n| !n.ends_with(".divider-tmp"))
        })
        .await;
        match held[i] {
            Some(b) => assert!(
                std::fs::read(&targets[i]).unwrap() == vec![b; SIZE],
                "trial {trial}: not the last saved content"
            ),
            None => assert!(!targets[i].exists(), "trial {trial}: created"),
        }
    }
    stop.store(true, Ordering::Relaxed);
    let reads = reader.join().unwrap();
    assert!(reads > 0);
    eprintln!(
        "SC-007: 100 writes, 80 with faults; {reads} reads of the final names, none partial or mixed"
    );
}

/// A 100,000-file tree `r/big`: 100 folders of 1,000 files, empty but for
/// one in 100 holding 100 `needle` lines; an ignored folder of 1,000 more
/// files with the same names (ten of them with the needle).
fn big_tree(r: &Path) -> PathBuf {
    let root = r.join("big");
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(root.join(".gitignore"), "ignored/\n").unwrap();
    let needles = format!("needle {}\n", "x".repeat(400)).repeat(100);
    let fill = |dir: PathBuf, every: usize| {
        std::fs::create_dir(&dir).unwrap();
        for f in 0..1000 {
            let body = if f % every == 0 { needles.as_str() } else { "" };
            std::fs::write(dir.join(format!("f{f:04}.txt")), body).unwrap();
        }
    };
    for d in 0..100 {
        fill(root.join(format!("d{d:03}")), 100);
    }
    fill(root.join("ignored"), 100);
    root
}

/// The first search result's file.
async fn first_file(st: &mut SearchStream) -> String {
    match st.next().await {
        Some(Ok(SearchItem::File(f))) => f.file,
        other => panic!("{other:?}"),
    }
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// T041 (SC-001, SC-003, SC-004) on a 100,000-file tree, daemon side (local
/// socket): a 1,000-entry listing, quick open cold and warm, the first
/// content-search result and the stop after a cancel. Prints the numbers;
/// the budgets are asserted in release builds (debug ones are slower).
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored"]
async fn hundred_thousand_files_budgets() {
    let r = root("fsh");
    let big = big_tree(&r);
    let (_d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let c = endpoint_client(&socket).await.unwrap();
    let median = |v: Vec<f64>| crate::common::median_p95(v).0;
    let mut list = Vec::new();
    for d in 0..11 {
        let t = Instant::now();
        let l = c
            .fs_list(&s(&big.join(format!("d{d:03}"))), 0, 1000)
            .await
            .unwrap();
        list.push(ms(t));
        assert_eq!(l.entries.len(), 1000);
    }
    let list = median(list);
    let root_s = s(&big);
    let t = Instant::now();
    let mut found = c.fs_find(&root_s, "f0050", 50).await.unwrap();
    while found.items.is_empty() {
        tokio::time::sleep(Duration::from_millis(10)).await;
        found = c.fs_find(&root_s, "f0050", 50).await.unwrap();
    }
    let cold_first = ms(t);
    while !found.complete {
        tokio::time::sleep(Duration::from_millis(50)).await;
        found = c.fs_find(&root_s, "f0050", 50).await.unwrap();
    }
    let cold_complete = ms(t);
    assert!(
        (100_000..101_000).contains(&found.indexed),
        "ignored files indexed: {}",
        found.indexed
    );
    let mut warm = Vec::new();
    for q in 0..11 {
        let t = Instant::now();
        let f = c
            .fs_find(&root_s, &format!("d0{q:02}f09"), 50)
            .await
            .unwrap();
        warm.push(ms(t));
        assert!(!f.items.is_empty());
        assert!(f.items.iter().all(|i| !i.rel.starts_with("ignored")));
    }
    let warm = median(warm);
    let params = || SearchParams {
        root: root_s.clone(),
        query: "needle".into(),
        ..Default::default()
    };
    let t = Instant::now();
    let mut a = c.search(params()).await.unwrap();
    let file = first_file(&mut a).await;
    let search_first = ms(t);
    assert!(!file.starts_with("ignored"), "{file}");
    // Two unread searches (more results than their credit) take both of
    // this connection's slots; a third gets one once a cancelled one stops.
    let mut b = c.search(params()).await.unwrap();
    first_file(&mut b).await;
    drop(a);
    let t = Instant::now();
    loop {
        let mut x = c.search(params()).await.unwrap();
        match x.next().await {
            Some(Ok(SearchItem::File(_))) => break,
            Some(Err(Error::Rpc(e))) if e.code == code::FS_BUSY => {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            other => panic!("{other:?}"),
        }
        assert!(t.elapsed() < Duration::from_secs(10), "still running");
    }
    let cancel = ms(t);
    drop(b);
    let _ = std::fs::remove_dir_all(&r);
    eprintln!(
        "100,000 files (debug build: {}): list of 1,000 {list:.1} ms (SC-001 ≤ 100); quick open cold first {cold_first:.0} ms (SC-003 ≤ 2000), complete {cold_complete:.0} ms, warm {warm:.1} ms (≤ 100); search first {search_first:.0} ms (SC-004 ≤ 1000), stop after cancel {cancel:.0} ms (≤ 200)",
        cfg!(debug_assertions)
    );
    if !cfg!(debug_assertions) {
        assert!(list <= 100.0, "list {list} ms");
        assert!(cold_first <= 2000.0, "cold {cold_first} ms");
        assert!(warm <= 100.0, "warm {warm} ms");
        assert!(search_first <= 1000.0, "search {search_first} ms");
        assert!(cancel <= 200.0, "cancel {cancel} ms");
    }
}

/// T041 (SC-010): on the 100,000-file tree, the explorer (listings and a
/// watch), quick open, an unread search and a 64 MiB upload at once grow
/// this process (daemon and client) by less than 60 MB; once they end and
/// the index's idle drop runs 15 minutes later (injected clock), what it
/// still holds is back within 15 MB (measured after `malloc_trim`: glibc
/// keeps freed pages, the musl release hosts give them back). Run it alone:
/// it reads this process's resident memory.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "long: run with --ignored, alone"]
async fn hundred_thousand_files_memory() {
    let r = root("fsmem");
    let big = big_tree(&r);
    let src = r.join("up.bin");
    std::fs::write(&src, data(64 << 20, 5)).unwrap();
    let dest = r.join("dest");
    std::fs::create_dir(&dest).unwrap();
    let (d, socket) = daemon(&r, "0.0.1-0123456789abcdef").await;
    let c = endpoint_client(&socket).await.unwrap();
    let rss = || crate::sshd::rss_kib(std::process::id() as i32);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let before = rss();
    let watched = [s(&big), s(&big.join("d000"))];
    for w in &watched {
        c.fs_list(w, 0, 1000).await.unwrap();
    }
    c.fs_watch(&watched).await.unwrap();
    let mut found = c.fs_find(&watched[0], "f0050", 50).await.unwrap();
    while !found.complete {
        tokio::time::sleep(Duration::from_millis(50)).await;
        found = c.fs_find(&watched[0], "f0050", 50).await.unwrap();
    }
    let mut search = c
        .search(SearchParams {
            root: watched[0].clone(),
            query: "needle".into(),
            ..Default::default()
        })
        .await
        .unwrap();
    first_file(&mut search).await;
    let mut peak = rss();
    c.upload(&src, &s(&dest), Conflict::Fail, |p| {
        if p.done % (8 << 20) < 64 << 10 {
            peak = peak.max(rss());
        }
    })
    .await
    .unwrap();
    peak = peak.max(rss());
    drop(search);
    c.fs_unwatch(&watched).await.unwrap();
    c.close().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    d.files()
        .drop_idle_indexes(Instant::now() + Duration::from_secs(15 * 60));
    // Idle blocking threads (and their stacks) go after tokio's 10 s.
    tokio::time::sleep(Duration::from_secs(11)).await;
    let untrimmed = rss();
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: no preconditions; returns free heap pages to the system.
    unsafe {
        libc::malloc_trim(0);
    }
    let after = rss();
    eprintln!(
        "SC-010: RSS {before} KiB before, {peak} KiB with all open (+{} KiB), {untrimmed} KiB after closing and the idle drop (+{} KiB), {after} KiB after malloc_trim (+{} KiB)",
        peak.saturating_sub(before),
        untrimmed.saturating_sub(before),
        after.saturating_sub(before)
    );
    assert!(peak.saturating_sub(before) < 60 << 10);
    assert!(after.saturating_sub(before) < 15 << 10);
    let _ = std::fs::remove_dir_all(&r);
}
