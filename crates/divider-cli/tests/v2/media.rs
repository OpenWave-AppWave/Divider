//! Spec 022 against in-process daemons: binary reads with progress
//! (`read_bytes`), `media.probe` with fake ffprobe/ffmpeg scripts through
//! the client library, and "Open in browser" — a static server reached
//! through a spec 018 forward, stopped by `serve.stop` and by the end of
//! its connection.

use std::net::Ipv4Addr;
use std::path::Path;
use std::time::Duration;

use divider_client::ports::forward::{Forwarder, HostKind};
use divider_client::ports::local::LocalPort;
use divider_client::{Error, ReadFile, code};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::{daemon, root};
use crate::common::endpoint_client;

fn rpc_code(e: &Error) -> i64 {
    match e {
        Error::Rpc(r) => r.code,
        e => panic!("not an rpc error: {e}"),
    }
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn read_bytes_returns_binary_with_progress() {
    let r = root("mbytes");
    let (_d, socket) = daemon(&r, "default").await;
    let client = endpoint_client(&socket).await.unwrap();
    let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    let file = r.join("shot.png");
    std::fs::write(&file, &data).unwrap();
    let mut seen = Vec::new();
    let got = client
        .read_bytes(&s(&file), 1 << 20, |done, total| seen.push((done, total)))
        .await
        .unwrap();
    let ReadFile::Content(c) = got else {
        panic!("skipped")
    };
    assert_eq!(c.bytes, data);
    assert!(seen.windows(2).all(|w| w[0].0 <= w[1].0));
    assert_eq!(seen.last(), Some(&(300_000, 300_000)));
    match client.read_bytes(&s(&file), 1000, |_, _| {}).await.unwrap() {
        ReadFile::Skipped { size, binary, .. } => assert_eq!((size, binary), (300_000, true)),
        ReadFile::Content(_) => panic!("read past max"),
    }
}

#[cfg(unix)]
fn script(dir: &Path, name: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A 2 × 1 PNG.
#[cfg(unix)]
fn png() -> Vec<u8> {
    let mut out = Vec::new();
    let mut e = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    e.extend_from_slice(&[0, 0, 0, 13]);
    e.extend_from_slice(b"IHDR");
    e.extend_from_slice(&2u32.to_be_bytes());
    e.extend_from_slice(&1u32.to_be_bytes());
    e.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    out.extend_from_slice(&e);
    out
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn media_probe_with_fake_tools() {
    let r = root("mprobe");
    let (d, socket) = daemon(&r, "default").await;
    let tools = r.join("bin");
    std::fs::create_dir_all(&tools).unwrap();
    d.media()
        .set_test_path(Some(tools.clone().into_os_string()));
    let client = endpoint_client(&socket).await.unwrap();
    assert!(client.has_media());
    let video = r.join("demo.mp4");
    std::fs::write(&video, b"not really a video").unwrap();

    // No ffprobe on the PATH.
    let e = client.media_probe(&s(&video), true).await.unwrap_err();
    assert_eq!(rpc_code(&e), code::MEDIA_NO_TOOL);

    std::fs::write(
        tools.join("out.json"),
        r#"{"streams":[{"codec_type":"video","codec_name":"h264","width":2,"height":1,"avg_frame_rate":"25/1"}],
            "format":{"format_name":"mov,mp4","duration":"10.0"}}"#,
    )
    .unwrap();
    std::fs::write(tools.join("p.png"), png()).unwrap();
    // The tools run with only the login PATH (here: the tools folder).
    script(
        &tools,
        "ffprobe",
        &format!("/bin/cat {}/out.json", tools.display()),
    );
    d.media()
        .set_test_path(Some(tools.clone().into_os_string()));
    // ffprobe but no ffmpeg: details, no poster.
    let p = client.media_probe(&s(&video), true).await.unwrap();
    assert_eq!(p.info.duration_ms, Some(10_000));
    assert_eq!(p.info.size, 18);
    assert_eq!(p.info.poster, divider_proto::media::PosterPlan::NoTool);
    assert!(p.poster.is_none());

    script(
        &tools,
        "ffmpeg",
        &format!("/bin/cat {}/p.png", tools.display()),
    );
    d.media()
        .set_test_path(Some(tools.clone().into_os_string()));
    let p = client.media_probe(&s(&video), true).await.unwrap();
    assert_eq!(p.poster.as_deref(), Some(png().as_slice()));
    let p = client.media_probe(&s(&video), false).await.unwrap();
    assert_eq!(p.info.poster, divider_proto::media::PosterPlan::None);

    script(&tools, "ffmpeg", "echo 'decoder broke' >&2; exit 1");
    d.media()
        .set_test_path(Some(tools.clone().into_os_string()));
    let p = client.media_probe(&s(&video), true).await.unwrap();
    assert_eq!(p.poster_error.as_deref(), Some("failed: decoder broke"));

    // Path rules come before tools.
    let e = client.media_probe(&s(&r), true).await.unwrap_err();
    assert_eq!(rpc_code(&e), code::FS_WRONG_KIND);
    let e = client
        .media_probe(&s(&r.join("missing.mp4")), true)
        .await
        .unwrap_err();
    assert_eq!(rpc_code(&e), code::FS_NOT_FOUND);
    script(&tools, "ffprobe", "echo 'moov atom not found' >&2; exit 1");
    let e = client.media_probe(&s(&video), true).await.unwrap_err();
    assert_eq!(rpc_code(&e), code::MEDIA_PROBE_FAILED);
}

async fn http_get(port: u16, path: &str) -> String {
    let mut s = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(10), s.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_in_browser_through_a_forward() {
    let r = root("mserve");
    let (d, socket) = daemon(&r, "default").await;
    let site = r.join("site");
    std::fs::create_dir_all(site.join("img")).unwrap();
    std::fs::write(site.join("report.html"), "<img src=img/a.png>").unwrap();
    std::fs::write(site.join("img/a.png"), "PNGDATA").unwrap();
    std::fs::write(site.join(".env"), "SECRET").unwrap();
    let client = endpoint_client(&socket).await.unwrap();
    assert!(client.has_serve());
    let e = client
        .serve_start(&s(&site.join("img/a.png")))
        .await
        .unwrap_err();
    assert_eq!(rpc_code(&e), code::FS_WRONG_KIND);
    let served = client
        .serve_start(&s(&site.join("report.html")))
        .await
        .unwrap();
    let fwd = Forwarder::new(client.clone(), HostKind::Remote, false);
    let f = fwd.forward(served.port, LocalPort::Same).await.unwrap();
    let local = f.local_port();
    let page = http_get(local, &served.url_path).await;
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");
    assert!(page.ends_with("<img src=img/a.png>"));
    let token = served.url_path.split('/').nth(1).unwrap();
    let img = http_get(local, &format!("/{token}/img/a.png")).await;
    assert!(img.ends_with("PNGDATA"), "{img}");
    let hidden = http_get(local, &format!("/{token}/.env")).await;
    assert!(hidden.starts_with("HTTP/1.1 404"), "{hidden}");

    client.serve_stop(served.id).await.unwrap();
    assert_eq!(d.servers().count(), 0);
    fwd.close().await;

    // The connection ends: its servers stop.
    let again = client
        .serve_start(&s(&site.join("report.html")))
        .await
        .unwrap();
    assert_ne!(again.id, served.id);
    assert_eq!(d.servers().count(), 1);
    client.close().await;
    let end = std::time::Instant::now() + Duration::from_secs(10);
    while d.servers().count() != 0 {
        assert!(
            std::time::Instant::now() < end,
            "server outlived its connection"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
