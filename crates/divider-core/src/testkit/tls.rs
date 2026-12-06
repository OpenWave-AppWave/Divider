//! A local HTTPS service for key-vault end-to-end tests (spec 010): a test
//! root (trust it with `SSL_CERT_FILE` before the daemon starts) and a
//! service on a loopback IP that records every request's header lines.
//!
//! Paths: `/echo` answers with the `authorization` header it got; `/slow`
//! streams [`SLOW_LEN`] bytes of [`slow_byte`] in 64 pieces over ~3 s;
//! anything else answers `hello`.

use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full, combinators::BoxBody};
use hyper::body::{Frame, Incoming};
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair, SanType};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

/// Bytes `/slow` sends.
pub const SLOW_LEN: usize = 64 * 16 * 1024;

/// Byte `i` of `/slow`.
pub fn slow_byte(i: usize) -> u8 {
    (i % 251) as u8
}

/// What the service received: `METHOD /path` then `name: value` lines.
pub type Seen = Arc<Mutex<Vec<String>>>;

/// A test certificate authority.
pub struct Pki {
    issuer: Issuer<'static, KeyPair>,
    root: CertificateDer<'static>,
}

impl Default for Pki {
    fn default() -> Self {
        Self::new()
    }
}

impl Pki {
    pub fn new() -> Pki {
        let cn = "Divider test root";
        let key = KeyPair::generate().expect("key");
        let ca = || {
            let mut p = CertificateParams::default();
            p.distinguished_name.push(rcgen::DnType::CommonName, cn);
            p.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            p
        };
        let cert = ca().self_signed(&key).expect("root");
        Pki {
            root: cert.der().clone(),
            issuer: Issuer::new(ca(), key),
        }
    }

    /// The root as PEM.
    pub fn root_pem(&self) -> String {
        crate::vault::ca::pem(&self.root)
    }

    fn leaf(&self, ip: IpAddr) -> (Vec<CertificateDer<'static>>, PrivateKeyDer<'static>) {
        let key = KeyPair::generate().expect("key");
        let mut params = CertificateParams::default();
        params.subject_alt_names = vec![SanType::IpAddress(ip)];
        let cert = params.signed_by(&key, &self.issuer).expect("leaf");
        (
            vec![cert.der().clone()],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
        )
    }

    /// Serves HTTPS (HTTP/1.1) on `ip`, port chosen by the system, with a
    /// certificate for `ip`. Runs on the current tokio runtime.
    pub async fn serve(&self, ip: IpAddr) -> (SocketAddr, Seen) {
        let listener = tokio::net::TcpListener::bind((ip, 0)).await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (chain, key) = self.leaf(ip);
        let mut config = rustls::ServerConfig::builder_with_provider(crate::vault::ca::provider())
            .with_safe_default_protocol_versions()
            .expect("versions")
            .with_no_client_auth()
            .with_single_cert(chain, key)
            .expect("cert");
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let seen: Seen = Arc::default();
        let seen2 = seen.clone();
        tokio::spawn(async move {
            while let Ok((s, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                let seen = seen2.clone();
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(s).await else {
                        return;
                    };
                    let svc = hyper::service::service_fn(move |r| answer(r, seen.clone()));
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(tls), svc)
                        .await;
                });
            }
        });
        (addr, seen)
    }
}

type Body = BoxBody<Bytes, Infallible>;

async fn answer(req: Request<Incoming>, seen: Seen) -> Result<Response<Body>, Infallible> {
    let mut lines = vec![format!("{} {}", req.method(), req.uri().path())];
    for (n, v) in req.headers() {
        lines.push(format!("{n}: {}", String::from_utf8_lossy(v.as_bytes())));
    }
    seen.lock().expect("seen").extend(lines);
    let full = |s: String| Full::new(Bytes::from(s)).boxed();
    Ok(match req.uri().path() {
        "/echo" => {
            let auth = req
                .headers()
                .get("authorization")
                .map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned())
                .unwrap_or_default();
            Response::new(full(format!("you sent {auth} ok\n")))
        }
        "/slow" => {
            let (tx, rx) = tokio::sync::mpsc::channel(2);
            tokio::spawn(async move {
                let piece = SLOW_LEN / 64;
                for k in 0..64 {
                    let data: Vec<u8> = (k * piece..(k + 1) * piece).map(slow_byte).collect();
                    if tx.send(Frame::data(Bytes::from(data))).await.is_err() {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            });
            let mut r = Response::new(Chan(rx).boxed());
            r.headers_mut()
                .insert("content-length", SLOW_LEN.to_string().parse().expect("len"));
            r
        }
        _ => Response::new(full("hello\n".into())),
    })
}

struct Chan(tokio::sync::mpsc::Receiver<Frame<Bytes>>);

impl hyper::body::Body for Chan {
    type Data = Bytes;
    type Error = Infallible;
    fn poll_frame(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.0.poll_recv(cx).map(|f| f.map(Ok))
    }
}
