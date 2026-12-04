//! Spec 015 against in-process daemons: the `fs.*` methods, `fs.read`,
//! `fs.write` and `fs.search` over real streams through the client library
//! (refusal order, conflicts, resume after a cut connection, archives,
//! cancel cleanup, free space), watches across a reconnect, and the
//! protocol-1 / no-`files` boundary.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use divider_client::{
    Client, Conflict, CreateKind, Error, ReadFile, SearchItem, SearchParams, code,
};
use divider_proto::fs::{ReadHeader, WriteParams};
use serde_json::json;
use sha2::{Digest, Sha256};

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

/// A connection the test can cut; reconnects reach the same daemon.
struct Cuttable {
    target: PathBuf,
    proxies: std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl Cuttable {
    fn cut(&self) {
        for t in self.proxies.lock().unwrap().drain(..) {
            t.abort();
        }
    }
}

async fn cuttable_client(net: Arc<Cuttable>) -> Client {
    Client::connect_with(move || {
        let net = net.clone();
        async move {
            let far = divider_core::ipc::connect(&net.target).await?;
            let (ours, theirs) = tokio::io::duplex(1 << 16);
            let proxy = tokio::spawn(async move {
                let (mut fr, mut fw) = divider_core::ipc::split(far);
                let (mut tr, mut tw) = tokio::io::split(theirs);
                tokio::select! {
                    _ = tokio::io::copy(&mut fr, &mut tw) => {}
                    _ = tokio::io::copy(&mut tr, &mut fw) => {}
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
    let net = Arc::new(Cuttable {
        target: socket,
        proxies: Default::default(),
    });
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
    let net = Arc::new(Cuttable {
        target: socket,
        proxies: Default::default(),
    });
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
    let last = out
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .last()
        .unwrap();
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
    d.files().set_free_space(None);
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
    let net = Arc::new(Cuttable {
        target: socket,
        proxies: Default::default(),
    });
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
