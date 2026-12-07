use super::*;
use crate::ports::attribution::Ctx as PortCtx;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("serve-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn service(home: &Path) -> Arc<ServeService> {
    let ports = Ports::new(
        crate::ports::scan::platform(),
        Box::new(PortCtx::default),
        "vps-1",
    );
    ServeService::new(home.to_path_buf(), ports)
}

/// One raw HTTP/1.1 request; the status code and the body.
async fn get(port: u16, method: &str, path: &str, host: &str) -> (u16, String) {
    let mut s = tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
    let req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    s.read_to_end(&mut out).await.unwrap();
    let text = String::from_utf8_lossy(&out).into_owned();
    let code = text[9..12].parse().unwrap();
    let body = text
        .split_once("\r\n\r\n")
        .map(|(_, b)| b.to_owned())
        .unwrap_or_default();
    (code, body)
}

#[test]
fn segment_rules() {
    let t = "abc";
    assert_eq!(
        segments(t, "/abc/index.html"),
        Some(vec!["index.html".into()])
    );
    assert_eq!(
        segments(t, "/abc/css/my%20site.css"),
        Some(vec!["css".into(), "my site.css".into()])
    );
    for bad in [
        "/abc/",
        "/abc",
        "/abd/index.html",
        "/index.html",
        "/abc/../x",
        "/abc/%2e%2e/x",
        "/abc/a/../../x",
        "/abc/.env",
        "/abc/.git/config",
        "/abc/a%2fb",
        "/abc/a%5Cb",
        "/abc/c:x",
        "/abc/a//b",
        "/abc/%zz",
        "/abc/a%00b",
    ] {
        assert_eq!(segments(t, bad), None, "{bad}");
    }
}

#[test]
fn hosts_and_types() {
    for ok in [
        "127.0.0.1:8080",
        "localhost",
        "LOCALHOST:1",
        "[::1]:5000",
        "127.0.0.1",
    ] {
        assert!(host_ok(Some(ok)), "{ok}");
    }
    for bad in [
        None,
        Some("evil.example:8080"),
        Some("10.0.0.1"),
        Some("[::2]:1"),
        Some(""),
    ] {
        assert!(!host_ok(bad), "{bad:?}");
    }
    assert_eq!(content_type("a.HTML"), "text/html; charset=utf-8");
    assert_eq!(content_type("app.js"), "text/javascript; charset=utf-8");
    assert_eq!(content_type("noext"), "application/octet-stream");
    assert_eq!(url_path("t", "my page.html"), "/t/my%20page.html");
}

#[tokio::test]
async fn serves_the_folder_and_nothing_else() {
    let home = dir("folder");
    let site = home.join("site");
    std::fs::create_dir_all(site.join("css")).unwrap();
    std::fs::create_dir_all(site.join(".git")).unwrap();
    std::fs::write(site.join("index.html"), "<h1>hi</h1>").unwrap();
    std::fs::write(site.join("css/a.css"), "body{}").unwrap();
    std::fs::write(site.join(".env"), "SECRET=1").unwrap();
    std::fs::write(site.join(".git/config"), "x").unwrap();
    std::fs::write(home.join("outside.txt"), "outside").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(home.join("outside.txt"), site.join("link.txt")).unwrap();
        // A name that reaches a hidden file another way (a link here; an 8.3 short name
        // such as `ENV~1` on Windows) is refused like the hidden name itself.
        std::os::unix::fs::symlink(site.join(".env"), site.join("env.txt")).unwrap();
        std::os::unix::fs::symlink(site.join(".git"), site.join("repo")).unwrap();
    }
    let svc = service(&home);
    let r = svc
        .start(
            1,
            ServeParams {
                path: site.join("index.html").to_string_lossy().into_owned(),
            },
        )
        .unwrap();
    let token = r.url_path.split('/').nth(1).unwrap().to_owned();
    assert_eq!(token.len(), 32);
    assert!(svc.ports.is_served(r.port));
    let local = std::net::TcpStream::connect((Ipv4Addr::LOCALHOST, r.port)).unwrap();
    assert!(local.peer_addr().unwrap().ip().is_loopback());
    drop(local);

    let host = format!("127.0.0.1:{}", r.port);
    assert_eq!(
        get(r.port, "GET", &r.url_path, &host).await,
        (200, "<h1>hi</h1>".into())
    );
    assert_eq!(
        get(r.port, "GET", &format!("/{token}/css/a.css"), &host).await,
        (200, "body{}".into())
    );
    assert_eq!(
        get(r.port, "HEAD", &r.url_path, &host).await,
        (200, String::new())
    );
    for p in [
        format!("/{token}/.env"),
        format!("/{token}/.git/config"),
        format!("/{token}/../outside.txt"),
        format!("/{token}/%2e%2e/outside.txt"),
        format!("/{token}/link.txt"),
        format!("/{token}/env.txt"),
        format!("/{token}/repo/config"),
        format!("/{token}/css"),
        format!("/{token}/"),
        "/index.html".to_owned(),
        format!("/{}/index.html", "0".repeat(32)),
    ] {
        assert_eq!(get(r.port, "GET", &p, &host).await.0, 404, "{p}");
    }
    assert_eq!(get(r.port, "GET", &r.url_path, "evil.example").await.0, 403);
    assert_eq!(get(r.port, "POST", &r.url_path, &host).await.0, 405);

    // The same folder again: the same server.
    let again = svc
        .start(
            1,
            ServeParams {
                path: site.join("index.html").to_string_lossy().into_owned(),
            },
        )
        .unwrap();
    assert_eq!((again.id, again.port), (r.id, r.port));
    // Another connection may not stop it; its own may.
    svc.stop(2, r.id);
    assert_eq!(svc.count(), 1);
    svc.stop(1, r.id);
    assert_eq!(svc.count(), 0);
    assert!(!svc.ports.is_served(r.port));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, r.port))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn refusals_limits_idle_and_connection_end() {
    let home = dir("limits");
    std::fs::write(home.join("notes.txt"), "x").unwrap();
    let svc = service(&home);
    let start = |conn: u64, name: &str| {
        svc.start(
            conn,
            ServeParams {
                path: home.join(name).to_string_lossy().into_owned(),
            },
        )
    };
    assert_eq!(start(1, "notes.txt").unwrap_err().code, code::FS_WRONG_KIND);
    assert_eq!(start(1, "none.html").unwrap_err().code, code::FS_NOT_FOUND);
    for i in 0..PER_CONN {
        let d = home.join(format!("d{i}"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("i.html"), "x").unwrap();
        start(1, &format!("d{i}/i.html")).unwrap();
    }
    std::fs::create_dir_all(home.join("more")).unwrap();
    std::fs::write(home.join("more/i.html"), "x").unwrap();
    assert_eq!(start(1, "more/i.html").unwrap_err().code, code::SERVE_LIMIT);
    svc.release_conn(1);
    assert_eq!(svc.count(), 0);

    svc.set_idle(Duration::from_millis(200));
    let r = start(3, "more/i.html").unwrap();
    assert_eq!(svc.count(), 1);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(svc.count(), 0, "idle server still running");
    assert!(!svc.ports.is_served(r.port));
}
