//! Grant store, CA, handover field and proxy end-to-end tests (spec 010
//! T009, T019, T022, T033). The proxy talks to a local TLS "service" whose
//! certificate comes from a test root; test domains resolve to it.

use std::collections::{HashMap, HashSet};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::time::{Duration, Instant};

use bytes::Bytes;
use divider_proto::rpc::{AuditEvent, Grant, GrantMode, Secret};
use http_body_util::{BodyExt, Full};
use hyper::body::{Frame, Incoming};
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair, SanType};
use rustls::client::danger::ServerCertVerifier;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::*;

const VALUE_A: &str = "sk-test-REALVALUEAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const VALUE_B: &str = "tok_REALVALUEBBBBBBBBBBBBBBBBBBBBBBBBBBB";
const VALUE_ENV: &str = "postgres://user:REALVALUEENV@db/x";

#[test]
fn placeholders_keep_prefix_and_length_and_are_random() {
    let p = placeholder("sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGH");
    let p = p.expose();
    assert!(p.starts_with("sk-ant-"), "{p}");
    assert_eq!(p.len(), 57, "the value's length");
    let p = placeholder("ghp_0123456789abcdefghijklmnopqrstuvwxyzAB");
    assert!(p.expose().starts_with("ghp_"));
    // `github_pat_…` is cut at the last separator within 12 characters.
    let p = placeholder("github_pat_11ABCDEFG0123456789_abcdefghijklmnopqrstuvwxyz");
    assert!(p.expose().starts_with("github_pat_"), "{}", p.expose());
    // Short values still get 32 random characters.
    let p = placeholder("xoxb-12");
    assert_eq!(p.expose().len(), "xoxb-".len() + 32);
    let p = placeholder("short");
    assert_eq!(p.expose().len(), 32);
    assert!(p.expose().bytes().all(|b| b.is_ascii_alphanumeric()));
    let all: HashSet<String> = (0..1000)
        .map(|_| placeholder("sk-proj-x").expose().to_owned())
        .collect();
    assert_eq!(all.len(), 1000);
}

fn grant(
    item: &str,
    env: &str,
    mode: GrantMode,
    value: &str,
    hosts: &[&str],
    project: &str,
) -> Grant {
    Grant {
        item: item.into(),
        version: 1,
        name: format!("Key {item}"),
        env: env.into(),
        mode,
        value: Secret::new(value.into()),
        project: project.into(),
        hosts: hosts.iter().map(|h| h.to_string()).collect(),
        methods: None,
        header: None,
    }
}

fn test_vault(name: &str) -> (Arc<Vault>, PathBuf) {
    let dir = crate::daemon::tests::test_dir(&format!("vault-{name}"));
    let project = dir.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let paths = Paths::new(&dir.join(".divider"), "0.0.1-0123456789abcdef");
    (Vault::new(&paths, "lin0123"), project)
}

fn env_of(a: &Attached, k: &str) -> Option<String> {
    a.env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
}

#[tokio::test(flavor = "multi_thread")]
async fn store_grants_shares_revokes_and_wipes() {
    let (vault, project) = test_vault("store");
    let p = project.to_string_lossy().into_owned();
    let a = vault
        .attach(
            1,
            &p,
            vec![
                grant(
                    "a",
                    "KEY_A",
                    GrantMode::Hidden,
                    VALUE_A,
                    &["api.test.example"],
                    &p,
                ),
                grant("e", "KEY_E", GrantMode::Env, VALUE_ENV, &[], &p),
            ],
            None,
        )
        .unwrap()
        .unwrap();
    vault.started(1, &p);
    let ph = env_of(&a, "KEY_A").unwrap();
    assert_ne!(ph, VALUE_A);
    assert!(ph.starts_with("sk-test-"));
    assert_eq!(env_of(&a, "KEY_E").unwrap(), VALUE_ENV);
    assert!(
        env_of(&a, "HTTPS_PROXY")
            .unwrap()
            .starts_with("http://127.0.0.1:")
    );
    assert_eq!(a.keys.len(), 2);
    // A helper in the same project shares the hidden grant, not the env one.
    let h = vault.attach(2, &p, Vec::new(), Some(1)).unwrap().unwrap();
    vault.started(2, &p);
    assert_eq!(env_of(&h, "KEY_A").unwrap(), ph);
    assert!(env_of(&h, "KEY_E").is_none());
    assert_eq!(h.keys[0].source, KeySource::Inherited);
    let rows = vault.rows(None);
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows.iter()
            .find(|r| r.session == 1 && r.env == "KEY_A")
            .unwrap()
            .shared_with,
        [2]
    );
    // Another project gets nothing from the parent.
    let other = project.parent().unwrap().join("other");
    std::fs::create_dir_all(&other).unwrap();
    assert!(
        vault
            .attach(3, other.to_str().unwrap(), Vec::new(), Some(1))
            .unwrap()
            .is_none()
    );
    // The grant outlives the parent while the helper holds it; the env
    // grant ends with its only session.
    let weak_a = Arc::downgrade(&vault.hidden_for(1)[0]);
    vault.session_ended(1, true);
    assert!(weak_a.upgrade().is_some());
    assert_eq!(vault.rows(None).len(), 1);
    vault.session_ended(2, true);
    assert!(
        weak_a.upgrade().is_none(),
        "dropped (value wiped) with the last session"
    );
    assert!(!vault.has_live());
    // Revoke forms.
    vault
        .attach(
            4,
            &p,
            vec![grant(
                "a",
                "KEY_A",
                GrantMode::Hidden,
                VALUE_A,
                &["api.test.example"],
                &p,
            )],
            None,
        )
        .unwrap();
    vault.attach(5, &p, Vec::new(), Some(4)).unwrap();
    vault
        .attach(
            6,
            &p,
            vec![grant("e", "KEY_E", GrantMode::Env, VALUE_ENV, &[], &p)],
            None,
        )
        .unwrap();
    assert_eq!(
        vault.revoke(Some(9), None).unwrap_err().code,
        code::NO_SUCH_GRANT
    );
    let (r, touched) = vault.revoke(Some(5), Some("a")).unwrap();
    assert_eq!(r.revoked.len(), 2, "cascades to every sharing session");
    assert_eq!(touched, [4, 5]);
    assert!(r.exposed.is_empty());
    let (r, _) = vault.revoke(None, Some("e")).unwrap();
    assert_eq!(r.exposed, ["Key e"]);
    assert!(vault.revoke(None, None).is_err());
    let log = std::fs::read_to_string(vault.audit_log().path()).unwrap();
    assert!(!log.contains("REALVALUE") && !log.contains(&ph));
    for event in ["\"grant\"", "\"inherit\"", "\"end\"", "\"revoke\""] {
        assert!(log.contains(event), "{event}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_grants_leave_nothing_and_never_echo_values() {
    let (vault, project) = test_vault("invalid");
    let p = project.to_string_lossy().into_owned();
    let bad = grant(
        "a",
        "PATH",
        GrantMode::Hidden,
        "MARKERVALUE123",
        &["a.example.com"],
        &p,
    );
    let e = vault.attach(1, &p, vec![bad], None).err().unwrap();
    assert_eq!(e.code, code::KEY_REJECTED);
    assert!(!format!("{e:?}").contains("MARKER"));
    let dup = vec![
        grant("a", "K", GrantMode::Env, "x", &[], &p),
        grant("b", "K", GrantMode::Env, "y", &[], &p),
    ];
    assert_eq!(
        vault.attach(1, &p, dup, None).err().unwrap().code,
        code::KEY_REJECTED
    );
    let elsewhere = grant("a", "K", GrantMode::Env, "x", &[], "/nonexistent/project");
    assert_eq!(
        vault
            .attach(1, &p, vec![elsewhere], None)
            .err()
            .unwrap()
            .code,
        code::KEY_PROJECT_MISMATCH
    );
    assert!(!vault.has_live());
    assert!(vault.proxies.lock().unwrap().is_empty());
}

#[test]
fn ca_leaves_verify_and_files_hold_the_ca() {
    let ca = Ca::generate("lin").unwrap();
    assert_eq!(ca.fingerprint().len(), 16);
    let (leaf, _key) = ca.mint("api.test.example").unwrap();
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from(ca.cert_der().to_vec()))
        .unwrap();
    let verifier = rustls::client::WebPkiServerVerifier::builder_with_provider(
        Arc::new(roots),
        ca::provider(),
    )
    .build()
    .unwrap();
    let now = rustls::pki_types::UnixTime::now();
    let name = ServerName::try_from("api.test.example").unwrap();
    verifier
        .verify_server_cert(&leaf, &[], &name, &[], now)
        .expect("leaf verifies against the CA");
    let other = ServerName::try_from("other.test.example").unwrap();
    assert!(
        verifier
            .verify_server_cert(&leaf, &[], &other, &[], now)
            .is_err()
    );
    let dir = crate::daemon::tests::test_dir("vault-ca-files");
    ca.write_files(&dir).unwrap();
    let ca_pem = std::fs::read_to_string(ca.ca_file(&dir)).unwrap();
    let bundle = std::fs::read_to_string(ca.bundle_file(&dir)).unwrap();
    assert!(bundle.ends_with(&ca_pem));
    assert!(!ca_pem.contains("PRIVATE"));
    // The handover successor rebuilds an issuer whose leaves verify too.
    let again = Ca::from_der("lin", ca.key_der().to_vec(), ca.cert_der().to_vec()).unwrap();
    let (leaf2, _) = again.mint("api.test.example").unwrap();
    verifier
        .verify_server_cert(&leaf2, &[], &name, &[], now)
        .expect("leaf of the handed-over CA verifies");
    assert!(Ca::from_der("lin", vec![1, 2, 3], ca.cert_der().to_vec()).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn handover_field_round_trip_and_rejections() {
    let (vault, project) = test_vault("handed");
    let p = project.to_string_lossy().into_owned();
    vault
        .attach(
            7,
            &p,
            vec![grant(
                "a",
                "KEY_A",
                GrantMode::Hidden,
                VALUE_A,
                &["api.test.example"],
                &p,
            )],
            None,
        )
        .unwrap();
    vault.attach(9, &p, Vec::new(), Some(7)).unwrap();
    vault.started(7, &p);
    vault.started(9, &p);
    vault.hidden_for(7)[0].used();
    vault.drain().await.unwrap();
    let handed = vault.handed().unwrap();
    assert_eq!(handed.grants.len(), 1);
    assert_eq!(handed.proxies.len(), 2);
    assert_eq!(handed.grants[0].uses, 1);
    assert!(!format!("{handed:?}").contains("REALVALUE"));
    handed.check("lin0123").unwrap();
    let json = serde_json::to_vec(&handed).unwrap();
    let back: Handed = serde_json::from_slice(&json).unwrap();
    assert_eq!(back.grants[0].value.expose(), VALUE_A);
    assert_eq!(back.grants[0].sessions.len(), 2);
    assert_eq!(back.proxies, handed.proxies);
    assert_eq!(back.fds().len(), 2);
    let mut wrong = serde_json::from_slice::<Handed>(&json).unwrap();
    wrong.format = 2;
    assert!(wrong.check("lin0123").is_err());
    let mut dup = serde_json::from_slice::<Handed>(&json).unwrap();
    dup.proxies[1].listener_fd = dup.proxies[0].listener_fd;
    assert!(dup.check("lin0123").is_err());
    let mut bad = serde_json::from_slice::<Handed>(&json).unwrap();
    bad.grants[0].env = "PATH".into();
    assert!(bad.check("lin0123").is_err());
    // A secret buffer is wiped when dropped.
    let mut buf = json.clone();
    zeroize::Zeroize::zeroize(&mut buf);
    assert!(buf.iter().all(|b| *b == 0) || buf.is_empty());
    vault.resume();
}

// ---- Proxy end to end ----

struct Pki {
    issuer: Issuer<'static, KeyPair>,
    root: CertificateDer<'static>,
}

impl Pki {
    fn new(cn: &str) -> Pki {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::default();
        params
            .distinguished_name
            .push(rcgen::DnType::CommonName, cn);
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let cert = params.self_signed(&key).unwrap();
        let mut again = CertificateParams::default();
        again.distinguished_name.push(rcgen::DnType::CommonName, cn);
        again.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        Pki {
            root: cert.der().clone(),
            issuer: Issuer::new(again, key),
        }
    }

    fn leaf(&self, names: &[&str]) -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
        let key = KeyPair::generate().unwrap();
        let mut params = CertificateParams::default();
        params.subject_alt_names = names
            .iter()
            .map(|n| SanType::DnsName((*n).try_into().unwrap()))
            .collect();
        let cert = params.signed_by(&key, &self.issuer).unwrap();
        (
            vec![cert.der().clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
        )
    }
}

/// What the service received: header lines `name: value`.
type Seen = Arc<StdMutex<Vec<String>>>;

async fn service(
    req: Request<Incoming>,
    seen: Seen,
) -> Result<Response<http_body_util::combinators::BoxBody<Bytes, Infallible>>, Infallible> {
    let mut lines = vec![format!("{} {}", req.method(), req.uri().path())];
    for (n, v) in req.headers() {
        lines.push(format!("{}: {}", n, String::from_utf8_lossy(v.as_bytes())));
    }
    seen.lock().unwrap().extend(lines);
    let auth = req
        .headers()
        .get("authorization")
        .or(req.headers().get("x-api-key"))
        .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
        .unwrap_or_default();
    let full = |s: String| Full::new(Bytes::from(s)).boxed();
    Ok(match req.uri().path() {
        "/echo" => {
            let mut r = Response::new(full(format!("you sent {auth} ok")));
            r.headers_mut().insert(
                "x-echo",
                auth.parse()
                    .unwrap_or(hyper::header::HeaderValue::from_static("-")),
            );
            r
        }
        "/chunked" => {
            let mid = auth.len() / 2;
            let parts = vec![
                format!("start {}", &auth[..mid]),
                auth[mid..].to_string(),
                " end".to_string(),
            ];
            Response::new(chunks(parts).boxed())
        }
        "/gzip" => {
            let mut r = Response::new(full(format!("compressed? {auth}")));
            r.headers_mut()
                .insert("content-encoding", "gzip".parse().unwrap());
            r
        }
        "/ws" => {
            let mut req = req;
            let up = hyper::upgrade::on(&mut req);
            tokio::spawn(async move {
                if let Ok(u) = up.await {
                    let mut io = TokioIo::new(u);
                    let mut buf = [0u8; 64];
                    if let Ok(n) = io.read(&mut buf).await {
                        let _ = io.write_all(&buf[..n]).await;
                    }
                }
            });
            let mut r = Response::new(full(String::new()));
            *r.status_mut() = hyper::StatusCode::SWITCHING_PROTOCOLS;
            r.headers_mut()
                .insert("upgrade", "websocket".parse().unwrap());
            r.headers_mut()
                .insert("connection", "upgrade".parse().unwrap());
            r
        }
        _ => Response::new(full("hello".into())),
    })
}

/// A body of one frame per string, a little apart.
fn chunks(parts: Vec<String>) -> ChanBody {
    let (tx, rx) = tokio::sync::mpsc::channel(4);
    tokio::spawn(async move {
        for p in parts {
            let _ = tx.send(Frame::data(Bytes::from(p))).await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
    ChanBody(rx)
}

struct ChanBody(tokio::sync::mpsc::Receiver<Frame<Bytes>>);

impl hyper::body::Body for ChanBody {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.0.poll_recv(cx).map(|f| f.map(Ok))
    }
}

/// A TLS service on 127.0.0.1 presenting `cert`.
async fn start_service(
    cert: (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>),
) -> (SocketAddr, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let mut config = rustls::ServerConfig::builder_with_provider(ca::provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(cert.0, cert.1)
        .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let seen: Seen = Arc::default();
    let seen2 = seen.clone();
    tokio::spawn(async move {
        loop {
            let Ok((s, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            let seen = seen2.clone();
            // As production HTTPS servers do: with Nagle on this side, each proxied first
            // request waited ~40 ms for a delayed ACK (SC-006 measured the test service).
            let _ = s.set_nodelay(true);
            tokio::spawn(async move {
                let Ok(tls) = acceptor.accept(s).await else {
                    return;
                };
                let svc = hyper::service::service_fn(move |r| service(r, seen.clone()));
                let _ = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(tls), svc)
                    .with_upgrades()
                    .await;
            });
        }
    });
    (addr, seen)
}

/// CONNECT through the proxy; returns the stream after `200`, or the
/// status line and body of a refusal.
async fn connect_via(port: u16, target: &str) -> Result<TcpStream, String> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    s.write_all(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if s.read(&mut b).await.unwrap() == 0 {
            break;
        }
        head.push(b[0]);
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    if text.starts_with("HTTP/1.1 200") {
        Ok(s)
    } else {
        let mut rest = String::new();
        let _ = s.read_to_string(&mut rest).await;
        Err(text + &rest)
    }
}

async fn tls_client(
    s: TcpStream,
    name: &str,
    root: &[u8],
) -> std::io::Result<hyper::client::conn::http1::SendRequest<Full<Bytes>>> {
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from(root.to_vec())).unwrap();
    let mut config = rustls::ClientConfig::builder_with_provider(ca::provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
    let tls = connector
        .connect(ServerName::try_from(name.to_owned()).unwrap(), s)
        .await?;
    let (sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
        .await
        .map_err(std::io::Error::other)?;
    tokio::spawn(async move {
        let _ = conn.with_upgrades().await;
    });
    Ok(sender)
}

async fn send(
    c: &mut hyper::client::conn::http1::SendRequest<Full<Bytes>>,
    method: &str,
    host: &str,
    path: &str,
    headers: &[(&str, &str)],
) -> (u16, hyper::HeaderMap, String) {
    let mut b = Request::builder()
        .method(method)
        .uri(path)
        .header("host", host);
    for (n, v) in headers {
        b = b.header(*n, *v);
    }
    // The connection task may not have taken the previous response off yet.
    c.ready().await.unwrap();
    let resp = c
        .send_request(b.body(Full::new(Bytes::new())).unwrap())
        .await
        .unwrap();
    let status = resp.status().as_u16();
    let headers = resp.headers().clone();
    let body = resp.into_body().collect().await.unwrap().to_bytes();
    (status, headers, String::from_utf8_lossy(&body).into_owned())
}

#[tokio::test(flavor = "multi_thread")]
async fn proxy_end_to_end() {
    let pki = Pki::new("Test Root");
    let names = [
        "api.test.example",
        "other.test.example",
        "plain.test.example",
        "wrong.test.example",
    ];
    let (addr, seen) = start_service(pki.leaf(&names[..3])).await;
    let foreign = Pki::new("Untrusted Root");
    let (untrusted, _) = start_service(foreign.leaf(&["untrusted.test.example"])).await;
    let (vault, project) = test_vault("proxy");
    let p = project.to_string_lossy().into_owned();
    // The daemon CA as the upstream issuer: never trusted upstream.
    let own_ca = vault.ca().unwrap();
    let (own_leaf, own_key) = own_ca.mint("selfca.test.example").unwrap();
    let (selfca, _) = start_service((vec![own_leaf], own_key)).await;
    let mut roots = rustls::RootCertStore::empty();
    roots.add(pki.root.clone()).unwrap();
    roots
        .add(CertificateDer::from(own_ca.cert_der().to_vec()))
        .unwrap();
    let resolve: HashMap<String, SocketAddr> = [
        ("api.test.example", addr),
        ("other.test.example", addr),
        ("plain.test.example", addr),
        ("wrong.test.example", addr),
        ("untrusted.test.example", untrusted),
        ("selfca.test.example", selfca),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect();
    vault.set_test_network(roots, resolve);
    let mut a = grant(
        "a",
        "KEY_A",
        GrantMode::Hidden,
        VALUE_A,
        &[
            "api.test.example",
            "wrong.test.example",
            "untrusted.test.example",
            "selfca.test.example",
        ],
        &p,
    );
    a.methods = Some(vec!["GET".into(), "POST".into()]);
    let mut b = grant(
        "b",
        "KEY_B",
        GrantMode::Hidden,
        VALUE_B,
        &["other.test.example"],
        &p,
    );
    b.header = Some("x-api-key".into());
    let attached = vault.attach(1, &p, vec![a, b], None).unwrap().unwrap();
    vault.started(1, &p);
    let ph_a = env_of(&attached, "KEY_A").unwrap();
    let ph_b = env_of(&attached, "KEY_B").unwrap();
    let port: u16 = env_of(&attached, "HTTPS_PROXY")
        .unwrap()
        .rsplit(':')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let ca_der = own_ca.cert_der().to_vec();
    let bearer = format!("Bearer {ph_a}");

    // Replacement in `authorization`, echo scrubbed in header and body.
    let s = connect_via(port, "api.test.example:443").await.unwrap();
    let mut c = tls_client(s, "api.test.example", &ca_der).await.unwrap();
    let (status, headers, body) = send(
        &mut c,
        "GET",
        "api.test.example",
        "/echo",
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body, format!("you sent Bearer {ph_a} ok"));
    assert_eq!(headers["x-echo"].to_str().unwrap(), bearer);
    assert!(
        seen.lock()
            .unwrap()
            .contains(&format!("authorization: Bearer {VALUE_A}"))
    );
    assert!(
        seen.lock()
            .unwrap()
            .contains(&"accept-encoding: identity".to_owned())
    );
    // Streamed echo split across chunks.
    let (_, _, body) = send(
        &mut c,
        "GET",
        "api.test.example",
        "/chunked",
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(body, format!("start Bearer {ph_a} end"));
    // Compressed bodies pass, marked `scrub: skipped`.
    let (_, _, body) = send(
        &mut c,
        "GET",
        "api.test.example",
        "/gzip",
        &[("authorization", &bearer)],
    )
    .await;
    assert!(body.contains(VALUE_A), "documented gap: compressed echo");
    // Method rule.
    let (status, headers, body) = send(
        &mut c,
        "DELETE",
        "api.test.example",
        "/echo",
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(headers["x-divider-refused"], "method");
    assert!(body.contains("Key a") && !body.contains(VALUE_A));
    // Another key's placeholder on this host.
    let (status, headers, _) = send(
        &mut c,
        "GET",
        "api.test.example",
        "/echo",
        &[("x-api-key", &ph_b)],
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(headers["x-divider-refused"], "host");
    // WebSocket handshake replaced, then raw bytes both ways.
    let s = connect_via(port, "api.test.example:443").await.unwrap();
    let mut ws = tls_client(s, "api.test.example", &ca_der).await.unwrap();
    let req = Request::builder()
        .uri("/ws")
        .header("host", "api.test.example")
        .header("connection", "upgrade")
        .header("upgrade", "websocket")
        .header("authorization", &bearer)
        .body(Full::new(Bytes::new()))
        .unwrap();
    let resp = ws.send_request(req).await.unwrap();
    assert_eq!(resp.status(), 101);
    let mut io = TokioIo::new(hyper::upgrade::on(resp).await.unwrap());
    io.write_all(b"ping").await.unwrap();
    let mut buf = [0u8; 4];
    io.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"ping");
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .filter(|l| l.contains(VALUE_A))
            .count()
            >= 4
    );

    // Header rule on the other key.
    let s = connect_via(port, "other.test.example:443").await.unwrap();
    let mut c2 = tls_client(s, "other.test.example", &ca_der).await.unwrap();
    let (status, _, _) = send(
        &mut c2,
        "GET",
        "other.test.example",
        "/echo",
        &[("x-api-key", &ph_b)],
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        seen.lock()
            .unwrap()
            .contains(&format!("x-api-key: {VALUE_B}"))
    );
    let (status, headers, _) = send(
        &mut c2,
        "GET",
        "other.test.example",
        "/",
        &[("authorization", &ph_b)],
    )
    .await;
    assert_eq!(status, 403);
    assert_eq!(headers["x-divider-refused"], "header");

    // A domain no key allows is tunnelled untouched: the service's own
    // certificate, the placeholder arrives as sent.
    let s = connect_via(port, "plain.test.example:443").await.unwrap();
    let mut c3 = tls_client(s, "plain.test.example", &pki.root)
        .await
        .unwrap();
    let (status, _, _) = send(
        &mut c3,
        "GET",
        "plain.test.example",
        "/",
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(status, 200);
    assert!(
        seen.lock()
            .unwrap()
            .contains(&format!("authorization: {bearer}"))
    );

    // Not CONNECT.
    let mut raw = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    raw.write_all(b"GET http://api.test.example/ HTTP/1.1\r\nHost: api.test.example\r\n\r\n")
        .await
        .unwrap();
    let mut text = String::new();
    raw.read_to_string(&mut text).await.unwrap();
    assert!(
        text.starts_with("HTTP/1.1 405") && text.contains("only tunnels HTTPS"),
        "{text}"
    );

    // Upstream certificates that must not be trusted: 502, value never sent.
    let before = seen.lock().unwrap().len();
    for host in [
        "wrong.test.example",
        "untrusted.test.example",
        "selfca.test.example",
    ] {
        let s = connect_via(port, &format!("{host}:443")).await.unwrap();
        let mut c = tls_client(s, host, &ca_der).await.unwrap();
        let (status, _, body) =
            send(&mut c, "GET", host, "/echo", &[("authorization", &bearer)]).await;
        assert_eq!(status, 502, "{host}");
        assert!(body.contains("upstream certificate"), "{host}: {body}");
    }
    assert_eq!(
        seen.lock().unwrap().len(),
        before,
        "nothing reached a bad upstream"
    );

    // Revoke: the next request on the same connection carries the placeholder.
    vault.revoke(Some(1), Some("a")).unwrap();
    let (status, _, _) = send(
        &mut c,
        "GET",
        "api.test.example",
        "/echo",
        &[("authorization", &bearer)],
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(
        seen.lock()
            .unwrap()
            .iter()
            .rev()
            .find(|l| l.starts_with("authorization"))
            .unwrap(),
        &format!("authorization: {bearer}")
    );

    // Audit: one entry per use and refusal, never a value or placeholder.
    let entries = vault.audit_log().read(Some(2000), None);
    let count = |ev: AuditEvent, reason: Option<&str>| {
        entries
            .iter()
            .filter(|e| e.event == ev && e.reason.as_deref() == reason)
            .count()
    };
    assert_eq!(
        count(AuditEvent::Use, None),
        5,
        "echo, chunked, gzip, ws, x-api-key"
    );
    assert_eq!(count(AuditEvent::Refuse, Some("method")), 1);
    assert_eq!(count(AuditEvent::Refuse, Some("host")), 1);
    assert_eq!(count(AuditEvent::Refuse, Some("header")), 1);
    assert_eq!(count(AuditEvent::Refuse, Some("upstream_tls")), 3);
    assert!(
        entries
            .iter()
            .any(|e| e.scrub.as_deref() == Some("skipped"))
    );
    let log = std::fs::read_to_string(vault.audit_log().path()).unwrap();
    for secret in [VALUE_A, VALUE_B, &ph_a, &ph_b] {
        assert!(!log.contains(secret));
    }
    assert!(!log.contains("/echo"), "no paths");
}

#[tokio::test(flavor = "multi_thread")]
async fn proxy_latency_and_connection_limit() {
    let pki = Pki::new("Test Root");
    let (addr, _) = start_service(pki.leaf(&["api.test.example"])).await;
    let (vault, project) = test_vault("latency");
    let p = project.to_string_lossy().into_owned();
    let mut roots = rustls::RootCertStore::empty();
    roots.add(pki.root.clone()).unwrap();
    vault.set_test_network(roots, [("api.test.example".to_owned(), addr)].into());
    let attached = vault
        .attach(
            1,
            &p,
            vec![grant(
                "a",
                "KEY_A",
                GrantMode::Hidden,
                VALUE_A,
                &["api.test.example"],
                &p,
            )],
            None,
        )
        .unwrap()
        .unwrap();
    vault.started(1, &p);
    let port: u16 = env_of(&attached, "HTTPS_PROXY")
        .unwrap()
        .rsplit(':')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let ca_der = vault.ca().unwrap().cert_der().to_vec();
    let bearer = format!("Bearer {}", env_of(&attached, "KEY_A").unwrap());
    // SC-006: added latency of a new inspected connection (CONNECT, TLS to
    // the proxy, upstream TLS on the first request) vs going direct.
    let mut added = Vec::new();
    for _ in 0..100 {
        let t = Instant::now();
        let s = TcpStream::connect(addr).await.unwrap();
        let mut c = tls_client(s, "api.test.example", &pki.root).await.unwrap();
        send(&mut c, "GET", "api.test.example", "/", &[]).await;
        let direct = t.elapsed();
        let t = Instant::now();
        let s = connect_via(port, "api.test.example:443").await.unwrap();
        let mut c = tls_client(s, "api.test.example", &ca_der).await.unwrap();
        send(
            &mut c,
            "GET",
            "api.test.example",
            "/",
            &[("authorization", &bearer)],
        )
        .await;
        added.push(t.elapsed().saturating_sub(direct));
    }
    added.sort();
    let p95 = added[94];
    println!("added connect latency p95 {p95:?}");
    // SC-006 is asserted for optimised builds; debug builds get a sanity bound.
    let bound = if cfg!(debug_assertions) { 250 } else { 50 };
    assert!(p95 <= Duration::from_millis(bound), "p95 {p95:?}");
    // 256 open connections; the 257th is closed at once.
    let mut open = Vec::new();
    for _ in 0..256 {
        open.push(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let mut extra = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut buf = [0u8; 1];
    let n = tokio::time::timeout(Duration::from_secs(5), extra.read(&mut buf))
        .await
        .expect("closed promptly")
        .unwrap_or(0);
    assert_eq!(n, 0);
    let entries = vault.audit_log().read(None, None);
    assert!(entries.iter().any(|e| e.reason.as_deref() == Some("limit")));
    drop(open);
}

#[tokio::test(flavor = "multi_thread")]
async fn tunnels_park_and_resume_without_losing_bytes() {
    // An echo service on plain TCP; the tunnel parks mid-stream and resumes.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let (mut r, mut w) = s.split();
        let _ = tokio::io::copy(&mut r, &mut w).await;
    });
    let (vault, project) = test_vault("park");
    let p = project.to_string_lossy().into_owned();
    vault.set_test_network(
        rustls::RootCertStore::empty(),
        [("echo.test.example".to_owned(), addr)].into(),
    );
    let attached = vault
        .attach(
            1,
            &p,
            vec![grant(
                "a",
                "KEY_A",
                GrantMode::Hidden,
                VALUE_A,
                &["api.test.example"],
                &p,
            )],
            None,
        )
        .unwrap()
        .unwrap();
    vault.started(1, &p);
    let port: u16 = env_of(&attached, "HTTPS_PROXY")
        .unwrap()
        .rsplit(':')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    let mut s = connect_via(port, "echo.test.example:443").await.unwrap();
    let mut sent = Vec::new();
    let mut got = Vec::new();
    for round in 0..20u8 {
        let chunk = vec![round; 1000];
        s.write_all(&chunk).await.unwrap();
        sent.extend_from_slice(&chunk);
        if round == 10 {
            vault.drain().await.unwrap();
            let h = vault.handed().unwrap();
            assert_eq!(h.tunnels.len(), 1);
            assert_eq!(h.proxies.len(), 1);
            vault.resume();
        }
        let mut buf = vec![0u8; 1000];
        s.read_exact(&mut buf).await.unwrap();
        got.extend_from_slice(&buf);
    }
    assert_eq!(got, sent);
}
