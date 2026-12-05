//! The per-session loopback proxy (spec 010 contracts/proxy.md): CONNECT
//! only; blind tunnels for every host except the session's allowed domains,
//! where TLS is terminated with a leaf of the daemon CA, placeholders in
//! request headers become real keys (or the request is refused), and echoes
//! are scrubbed from responses. Tunnels and the listener can park for a
//! handover (contracts/handover.md).

use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use divider_proto::rpc::AuditEvent;
use divider_proto::vault::host_matches;
use http_body_util::combinators::BoxBody;
use http_body_util::{BodyExt, Full};
use hyper::body::{Body, Frame, Incoming};
use hyper::header::{ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_LENGTH, HeaderValue};
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};

use super::scrub::Scrubber;
use super::{Granted, Vault};

/// Concurrent client connections per session.
pub const MAX_OPEN: usize = 256;
/// Largest CONNECT head and request head.
const MAX_HEAD: usize = 64 * 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
/// Inspected connections get this long at a handover.
pub const DRAIN_GRACE: Duration = Duration::from_secs(2);
/// An inspected connection without a byte either way for this long closes
/// (contracts/proxy.md: idle keep-alive 90 s).
const IDLE_KEEP_ALIVE: Duration = Duration::from_secs(90);
/// Copy buffer per tunnel direction.
const TUNNEL_BUF: usize = 16 * 1024;

/// A parked tunnel's descriptors: client, upstream, and which directions
/// already ended (client EOF, upstream EOF).
pub type ParkedFds = (i64, i64, bool, bool);

type ProxyBody = BoxBody<Bytes, hyper::Error>;

/// What the proxy's tasks do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ctl {
    Serving,
    /// A handover is being prepared: accept nothing, park tunnels.
    Draining,
    /// The session ended: close everything.
    Stopped,
}

/// A blind tunnel's two sockets with the directions already closed.
pub struct Tunnel {
    pub client: TcpStream,
    pub upstream: TcpStream,
    pub client_eof: bool,
    pub upstream_eof: bool,
}

/// A tunnel stopped for a handover, its buffers flushed.
pub struct Parked {
    pub client: std::net::TcpStream,
    pub upstream: std::net::TcpStream,
    pub client_eof: bool,
    pub upstream_eof: bool,
}

pub struct Proxy {
    pub session: u64,
    pub port: u16,
    vault: Weak<Vault>,
    ctl: watch::Sender<Ctl>,
    open: Arc<Semaphore>,
    /// The listener while no accept loop runs (draining or handed over).
    parked_listener: Mutex<Option<std::net::TcpListener>>,
    parked: Mutex<Vec<Parked>>,
    tunnels: AtomicUsize,
    inspected: Mutex<HashMap<u64, tokio::task::AbortHandle>>,
    next_conn: AtomicU64,
    #[cfg(unix)]
    pub listener_fd: std::os::fd::RawFd,
}

impl Proxy {
    /// A listener on `127.0.0.1:<ephemeral>`; serving starts with [`start`].
    pub fn bind(vault: &Arc<Vault>, session: u64) -> io::Result<Arc<Proxy>> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        Ok(Proxy::with_listener(vault, session, listener))
    }

    /// Wraps an existing listener (a handover's inherited one).
    pub fn with_listener(
        vault: &Arc<Vault>,
        session: u64,
        listener: std::net::TcpListener,
    ) -> Arc<Proxy> {
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        Arc::new(Proxy {
            session,
            port,
            vault: Arc::downgrade(vault),
            ctl: watch::channel(Ctl::Serving).0,
            open: Arc::new(Semaphore::new(MAX_OPEN)),
            #[cfg(unix)]
            listener_fd: std::os::fd::AsRawFd::as_raw_fd(&listener),
            parked_listener: Mutex::new(Some(listener)),
            parked: Mutex::new(Vec::new()),
            tunnels: AtomicUsize::new(0),
            inspected: Mutex::new(HashMap::new()),
            next_conn: AtomicU64::new(1),
        })
    }

    /// Serves (again): the accept loop and every parked tunnel.
    pub fn start(self: &Arc<Self>) -> io::Result<()> {
        self.ctl.send_replace(Ctl::Serving);
        if let Some(l) = self.parked_listener.lock().expect("listener").take() {
            l.set_nonblocking(true)?;
            let listener = TcpListener::from_std(l)?;
            tokio::spawn(self.clone().accept_loop(listener));
        }
        for p in std::mem::take(&mut *self.parked.lock().expect("parked")) {
            self.resume_tunnel(p)?;
        }
        Ok(())
    }

    /// Adds a tunnel handed over by the previous build.
    pub fn resume_tunnel(self: &Arc<Self>, p: Parked) -> io::Result<()> {
        p.client.set_nonblocking(true)?;
        p.upstream.set_nonblocking(true)?;
        let t = Tunnel {
            client: TcpStream::from_std(p.client)?,
            upstream: TcpStream::from_std(p.upstream)?,
            client_eof: p.client_eof,
            upstream_eof: p.upstream_eof,
        };
        self.tunnels.fetch_add(1, Ordering::AcqRel);
        tokio::spawn(self.clone().tunnel(t));
        Ok(())
    }

    pub fn stop(&self) {
        self.ctl.send_replace(Ctl::Stopped);
        for (_, h) in self.inspected.lock().expect("inspected").drain() {
            h.abort();
        }
        self.parked.lock().expect("parked").clear();
        self.parked_listener.lock().expect("listener").take();
    }

    /// Handover prepare: no accept, tunnels parked with their buffers
    /// flushed, inspected connections finish within [`DRAIN_GRACE`], then
    /// are closed. `Err` if a tunnel could not park in time.
    pub async fn drain(&self) -> Result<(), String> {
        self.ctl.send_replace(Ctl::Draining);
        let deadline = Instant::now() + DRAIN_GRACE;
        loop {
            let listener_parked = self.parked_listener.lock().expect("listener").is_some();
            let tunnels = self.tunnels.load(Ordering::Acquire);
            let inspected = self.inspected.lock().expect("inspected").len();
            if listener_parked && tunnels == 0 && inspected == 0 {
                return Ok(());
            }
            if Instant::now() >= deadline {
                for (_, h) in self.inspected.lock().expect("inspected").drain() {
                    h.abort();
                }
                if listener_parked && tunnels == 0 {
                    return Ok(());
                }
                return Err(format!(
                    "the key proxy of session {} did not pause in time",
                    self.session
                ));
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    /// The parked listener and tunnels, for the handover header: their
    /// descriptors stay open until the exec.
    pub fn parked_fds(&self) -> (Option<i64>, Vec<ParkedFds>) {
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let listener = self
                .parked_listener
                .lock()
                .expect("listener")
                .as_ref()
                .map(|l| l.as_raw_fd() as i64);
            let tunnels = self
                .parked
                .lock()
                .expect("parked")
                .iter()
                .map(|p| {
                    (
                        p.client.as_raw_fd() as i64,
                        p.upstream.as_raw_fd() as i64,
                        p.client_eof,
                        p.upstream_eof,
                    )
                })
                .collect();
            (listener, tunnels)
        }
        #[cfg(not(unix))]
        (None, Vec::new())
    }

    async fn accept_loop(self: Arc<Self>, listener: TcpListener) {
        let mut ctl = self.ctl.subscribe();
        loop {
            match *ctl.borrow_and_update() {
                Ctl::Serving => {}
                Ctl::Draining => {
                    // Connections wait in the backlog; the listener moves on.
                    if let Ok(l) = listener.into_std() {
                        *self.parked_listener.lock().expect("listener") = Some(l);
                    }
                    return;
                }
                Ctl::Stopped => return,
            }
            tokio::select! {
                r = listener.accept() => match r {
                    Ok((stream, _)) => self.clone().accepted(stream),
                    Err(e) => {
                        crate::log!("key proxy of session {}: accept: {e}", self.session);
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                },
                _ = ctl.changed() => {}
            }
        }
    }

    fn accepted(self: Arc<Self>, stream: TcpStream) {
        let Ok(permit) = self.open.clone().try_acquire_owned() else {
            drop(stream);
            if let Some(v) = self.vault.upgrade() {
                v.refuse_limit(self.session);
            }
            return;
        };
        tokio::spawn(async move {
            let _permit = permit;
            if let Err(e) = self.clone().connection(stream).await {
                // Connection-level failures carry no request data.
                let _ = e;
            }
        });
    }

    async fn connection(self: Arc<Self>, mut stream: TcpStream) -> io::Result<()> {
        let _ = stream.set_nodelay(true);
        let head = match tokio::time::timeout(HEAD_TIMEOUT, read_head(&mut stream)).await {
            Ok(Ok(h)) => h,
            _ => return Ok(()),
        };
        let Some((host, port)) = parse_connect(&head) else {
            let body = "divider: this proxy only tunnels HTTPS (CONNECT)";
            let resp = format!(
                "HTTP/1.1 405 Method Not Allowed\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).await?;
            return Ok(());
        };
        let Some(vault) = self.vault.upgrade() else {
            return Ok(());
        };
        let inspect = vault
            .hidden_for(self.session)
            .iter()
            .any(|g| g.hosts.iter().any(|p| host_matches(p, &host, port)));
        if inspect {
            let id = self.next_conn.fetch_add(1, Ordering::Relaxed);
            let proxy = self.clone();
            let task = tokio::spawn(async move {
                let _ = proxy.inspect(vault, stream, host, port).await;
            });
            self.inspected
                .lock()
                .expect("inspected")
                .insert(id, task.abort_handle());
            let _ = task.await;
            self.inspected.lock().expect("inspected").remove(&id);
            return Ok(());
        }
        let upstream = match vault.connect_upstream(&host, port).await {
            Ok(s) => s,
            Err(e) => {
                let body = format!("divider: cannot reach {host}: {}", e.kind());
                let resp = format!(
                    "HTTP/1.1 502 Bad Gateway\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(resp.as_bytes()).await?;
                return Ok(());
            }
        };
        stream
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        let _ = upstream.set_nodelay(true);
        if *self.ctl.borrow() != Ctl::Serving {
            // Draining started meanwhile: park at once.
            self.tunnels.fetch_add(1, Ordering::AcqRel);
            self.park(Tunnel {
                client: stream,
                upstream,
                client_eof: false,
                upstream_eof: false,
            });
            return Ok(());
        }
        self.tunnels.fetch_add(1, Ordering::AcqRel);
        self.clone()
            .tunnel(Tunnel {
                client: stream,
                upstream,
                client_eof: false,
                upstream_eof: false,
            })
            .await;
        Ok(())
    }

    /// The blind copy loop: stops only between whole writes, so a parked
    /// tunnel has written everything it read.
    async fn tunnel(self: Arc<Self>, mut t: Tunnel) {
        let mut ctl = self.ctl.subscribe();
        let mut a = vec![0u8; TUNNEL_BUF];
        let mut b = vec![0u8; TUNNEL_BUF];
        loop {
            match *ctl.borrow_and_update() {
                Ctl::Serving => {}
                Ctl::Draining => return self.park(t),
                Ctl::Stopped => break,
            }
            if t.client_eof && t.upstream_eof {
                break;
            }
            tokio::select! {
                r = t.client.read(&mut a), if !t.client_eof => match r {
                    Ok(0) | Err(_) => {
                        t.client_eof = true;
                        let _ = t.upstream.shutdown().await;
                    }
                    Ok(n) => if t.upstream.write_all(&a[..n]).await.is_err() { break },
                },
                r = t.upstream.read(&mut b), if !t.upstream_eof => match r {
                    Ok(0) | Err(_) => {
                        t.upstream_eof = true;
                        let _ = t.client.shutdown().await;
                    }
                    Ok(n) => if t.client.write_all(&b[..n]).await.is_err() { break },
                },
                _ = ctl.changed() => {}
            }
        }
        self.tunnels.fetch_sub(1, Ordering::AcqRel);
    }

    fn park(&self, t: Tunnel) {
        if let (Ok(client), Ok(upstream)) = (t.client.into_std(), t.upstream.into_std()) {
            self.parked.lock().expect("parked").push(Parked {
                client,
                upstream,
                client_eof: t.client_eof,
                upstream_eof: t.upstream_eof,
            });
        }
        self.tunnels.fetch_sub(1, Ordering::AcqRel);
    }

    /// TLS with the client, HTTP/1.1 requests one by one.
    async fn inspect(
        self: Arc<Self>,
        vault: Arc<Vault>,
        mut stream: TcpStream,
        host: String,
        port: u16,
    ) -> io::Result<()> {
        let tls_name = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        let config = vault.server_config(&tls_name)?;
        stream
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
        let acceptor = tokio_rustls::TlsAcceptor::from(config);
        let started = Instant::now();
        let activity = Arc::new(AtomicU64::new(0));
        let stream = Active {
            inner: stream,
            started,
            last_ms: activity.clone(),
        };
        let tls = tokio::time::timeout(HEAD_TIMEOUT, acceptor.accept(stream))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
        let ctx = Arc::new(Inspected {
            session: self.session,
            vault: Arc::downgrade(&vault),
            host,
            port,
            upstream: tokio::sync::Mutex::new(None),
        });
        drop(vault);
        let service = hyper::service::service_fn(move |req| {
            let ctx = ctx.clone();
            async move { Ok::<_, std::convert::Infallible>(ctx.handle(req).await) }
        });
        let mut builder = hyper::server::conn::http1::Builder::new();
        builder
            .timer(TokioTimer::new())
            .header_read_timeout(HEAD_TIMEOUT)
            .max_buf_size(MAX_HEAD);
        let conn = builder
            .serve_connection(TokioIo::new(tls), service)
            .with_upgrades();
        tokio::pin!(conn);
        let mut ctl = self.ctl.subscribe();
        let idle = async {
            loop {
                let last = Duration::from_millis(activity.load(Ordering::Relaxed));
                let quiet = started.elapsed().saturating_sub(last);
                if quiet >= IDLE_KEEP_ALIVE {
                    return;
                }
                tokio::time::sleep(IDLE_KEEP_ALIVE - quiet).await;
            }
        };
        let draining = tokio::select! {
            _ = &mut conn => false,
            r = ctl.wait_for(|c| *c != Ctl::Serving) => r.is_ok(),
            () = idle => true,
        };
        if draining {
            conn.as_mut().graceful_shutdown();
            let _ = tokio::time::timeout(DRAIN_GRACE, conn).await;
        }
        Ok(())
    }
}

/// A client socket that records when a byte last moved (milliseconds
/// after `started`), for the idle keep-alive limit.
struct Active {
    inner: TcpStream,
    started: Instant,
    last_ms: Arc<AtomicU64>,
}

impl Active {
    fn touch(&self) {
        self.last_ms
            .store(self.started.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
}

impl tokio::io::AsyncRead for Active {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        if buf.filled().len() > before {
            self.touch();
        }
        r
    }
}

impl tokio::io::AsyncWrite for Active {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        data: &[u8],
    ) -> Poll<io::Result<usize>> {
        let r = Pin::new(&mut self.inner).poll_write(cx, data);
        if matches!(r, Poll::Ready(Ok(n)) if n > 0) {
            self.touch();
        }
        r
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// One inspected client connection.
struct Inspected {
    session: u64,
    vault: Weak<Vault>,
    host: String,
    port: u16,
    upstream: tokio::sync::Mutex<Option<hyper::client::conn::http1::SendRequest<Incoming>>>,
}

fn text(status: StatusCode, body: String) -> Response<ProxyBody> {
    let mut r = Response::new(Full::new(Bytes::from(body)).map_err(|n| match n {}).boxed());
    *r.status_mut() = status;
    r.headers_mut()
        .insert("content-type", HeaderValue::from_static("text/plain"));
    r
}

impl Inspected {
    async fn handle(&self, mut req: Request<Incoming>) -> Response<ProxyBody> {
        let Some(vault) = self.vault.upgrade() else {
            return text(StatusCode::BAD_GATEWAY, "divider: the session ended".into());
        };
        let method = req.method().as_str().to_owned();
        // A key only goes to the site the tunnel was opened to: no other
        // `Host` or absolute-form target on the same front end.
        let same_site = same_site(&req, &self.host, self.port);
        let mut carried: Vec<Arc<Granted>> = Vec::new();
        for g in vault.hidden_for(self.session) {
            let Some(ph) = g.placeholder.as_ref() else {
                continue;
            };
            let ph = ph.expose().as_bytes();
            let names: Vec<String> = req
                .headers()
                .iter()
                .filter(|(_, v)| contains(v.as_bytes(), ph))
                .map(|(n, _)| n.as_str().to_owned())
                .collect();
            if names.is_empty() {
                continue;
            }
            let reason = if !same_site
                || !g
                    .hosts
                    .iter()
                    .any(|p| host_matches(p, &self.host, self.port))
            {
                Some("host")
            } else if g.methods.as_ref().is_some_and(|m| !m.contains(&method)) {
                Some("method")
            } else if g
                .header
                .as_ref()
                .is_some_and(|h| names.iter().any(|n| !n.eq_ignore_ascii_case(h)))
            {
                Some("header")
            } else {
                None
            };
            if let Some(reason) = reason {
                vault.audit_proxy(
                    AuditEvent::Refuse,
                    self.session,
                    Some(&g),
                    &self.host,
                    &method,
                    None,
                    Some(reason),
                    false,
                );
                let mut r = text(
                    StatusCode::FORBIDDEN,
                    format!(
                        "divider: key \"{}\" is not allowed for {method} {} ({reason})",
                        g.name, self.host
                    ),
                );
                r.headers_mut()
                    .insert("x-divider-refused", HeaderValue::from_static(reason));
                return r;
            }
            carried.push(g);
        }
        for g in &carried {
            let ph = g.placeholder.as_ref().expect("hidden").expose().as_bytes();
            let value = g.value.expose().as_bytes();
            for v in req.headers_mut().values_mut() {
                if contains(v.as_bytes(), ph) {
                    let mut replaced = replace(v.as_bytes(), ph, value);
                    if let Ok(new) = HeaderValue::from_bytes(&replaced) {
                        *v = new;
                        v.set_sensitive(true);
                    }
                    zeroize::Zeroize::zeroize(&mut replaced);
                }
            }
        }
        if !carried.is_empty() {
            req.headers_mut()
                .insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
        }
        let wants_upgrade = req.headers().get(hyper::header::UPGRADE).is_some();
        let client_upgrade = wants_upgrade.then(|| hyper::upgrade::on(&mut req));
        let mut sender = match self.sender(&vault).await {
            Ok(s) => s,
            Err((status, body, tls)) => {
                if tls {
                    vault.audit_proxy(
                        AuditEvent::Refuse,
                        self.session,
                        carried.first(),
                        &self.host,
                        &method,
                        None,
                        Some("upstream_tls"),
                        false,
                    );
                }
                return text(status, body);
            }
        };
        let result = sender.send_request(req).await;
        *self.upstream.lock().await = Some(sender);
        let mut resp = match result {
            Ok(r) => r,
            Err(e) => {
                return text(
                    StatusCode::BAD_GATEWAY,
                    format!("divider: cannot reach {}: {}", self.host, kind_of(&e)),
                );
            }
        };
        let status = resp.status();
        if status == StatusCode::SWITCHING_PROTOCOLS
            && let Some(client) = client_upgrade
        {
            let upstream = hyper::upgrade::on(&mut resp);
            tokio::spawn(async move {
                if let (Ok(c), Ok(u)) = (client.await, upstream.await) {
                    let _ =
                        tokio::io::copy_bidirectional(&mut TokioIo::new(c), &mut TokioIo::new(u))
                            .await;
                }
            });
        }
        if carried.is_empty() {
            return resp.map(|b| b.boxed());
        }
        let scrubber = Scrubber::new(
            carried
                .iter()
                .map(|g| {
                    (
                        g.value.expose().as_bytes().to_vec(),
                        g.placeholder
                            .as_ref()
                            .expect("hidden")
                            .expose()
                            .as_bytes()
                            .to_vec(),
                    )
                })
                .collect(),
        );
        for v in resp.headers_mut().values_mut() {
            let scrubbed = scrubber.all(v.as_bytes());
            if scrubbed != v.as_bytes()
                && let Ok(new) = HeaderValue::from_bytes(&scrubbed)
            {
                *v = new;
            }
        }
        let encoded = resp
            .headers()
            .get(CONTENT_ENCODING)
            .is_some_and(|e| !e.as_bytes().eq_ignore_ascii_case(b"identity"));
        for g in &carried {
            g.used();
            vault.audit_proxy(
                AuditEvent::Use,
                self.session,
                Some(g),
                &self.host,
                &method,
                Some(status.as_u16()),
                None,
                encoded,
            );
        }
        if encoded {
            return resp.map(|b| b.boxed());
        }
        // Replacements change the length.
        resp.headers_mut().remove(CONTENT_LENGTH);
        resp.map(|body| {
            Scrubbed {
                body,
                scrubber,
                done: false,
            }
            .boxed()
        })
    }

    /// The upstream connection, opened on first use (TLS verified against
    /// the host's roots, never the daemon CA).
    async fn sender(
        &self,
        vault: &Vault,
    ) -> Result<hyper::client::conn::http1::SendRequest<Incoming>, (StatusCode, String, bool)> {
        if let Some(mut s) = self.upstream.lock().await.take()
            && s.ready().await.is_ok()
        {
            return Ok(s);
        }
        let tcp = vault
            .connect_upstream(&self.host, self.port)
            .await
            .map_err(|e| {
                (
                    StatusCode::BAD_GATEWAY,
                    format!("divider: cannot reach {}: {}", self.host, e.kind()),
                    false,
                )
            })?;
        let _ = tcp.set_nodelay(true);
        let name = self.host.trim_start_matches('[').trim_end_matches(']');
        let server_name =
            rustls::pki_types::ServerName::try_from(name.to_owned()).map_err(|_| {
                (
                    StatusCode::BAD_GATEWAY,
                    format!("divider: cannot reach {}: bad name", self.host),
                    false,
                )
            })?;
        let connector = tokio_rustls::TlsConnector::from(vault.client_config());
        let tls = match tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(server_name, tcp))
            .await
        {
            Ok(Ok(t)) => t,
            Ok(Err(e)) => {
                let tls = e
                    .get_ref()
                    .and_then(|i| i.downcast_ref::<rustls::Error>())
                    .is_some();
                let body = if tls {
                    format!(
                        "divider: upstream certificate for {} is not valid",
                        self.host
                    )
                } else {
                    format!("divider: cannot reach {}: {}", self.host, e.kind())
                };
                return Err((StatusCode::BAD_GATEWAY, body, tls));
            }
            Err(_) => {
                return Err((
                    StatusCode::BAD_GATEWAY,
                    format!("divider: cannot reach {}: timed out", self.host),
                    false,
                ));
            }
        };
        let (sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(|e| {
                (
                    StatusCode::BAD_GATEWAY,
                    format!("divider: cannot reach {}: {}", self.host, kind_of(&e)),
                    false,
                )
            })?;
        tokio::spawn(async move {
            let _ = conn.with_upgrades().await;
        });
        Ok(sender)
    }
}

/// A coarse, data-free description of a hyper error.
fn kind_of(e: &hyper::Error) -> &'static str {
    if e.is_timeout() {
        "timed out"
    } else if e.is_closed() || e.is_incomplete_message() {
        "connection closed"
    } else if e.is_parse() {
        "bad response"
    } else {
        "connection error"
    }
}

/// A response body with carried values replaced by their placeholders.
struct Scrubbed {
    body: Incoming,
    scrubber: Scrubber,
    done: bool,
}

impl Body for Scrubbed {
    type Data = Bytes;
    type Error = hyper::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, hyper::Error>>> {
        loop {
            if self.done {
                return Poll::Ready(None);
            }
            match Pin::new(&mut self.body).poll_frame(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(Err(e))) => return Poll::Ready(Some(Err(e))),
                Poll::Ready(Some(Ok(frame))) => match frame.into_data() {
                    Ok(data) => {
                        let out = self.scrubber.push(&data);
                        if !out.is_empty() {
                            return Poll::Ready(Some(Ok(Frame::data(Bytes::from(out)))));
                        }
                    }
                    Err(frame) => {
                        // Trailers: flush the held bytes first.
                        let rest = self.scrubber.finish();
                        if rest.is_empty() {
                            return Poll::Ready(Some(Ok(frame)));
                        }
                        return Poll::Ready(Some(Ok(Frame::data(Bytes::from(rest)))));
                    }
                },
                Poll::Ready(None) => {
                    self.done = true;
                    let rest = self.scrubber.finish();
                    if !rest.is_empty() {
                        return Poll::Ready(Some(Ok(Frame::data(Bytes::from(rest)))));
                    }
                }
            }
        }
    }
}

/// Whether the request's absolute-form target and `Host` header (where
/// present) name `host:port`, the CONNECT target (`host` lower case, IPv6
/// in brackets).
fn same_site<B>(req: &Request<B>, host: &str, port: u16) -> bool {
    let names = |authority: &str| {
        authority
            .parse::<hyper::http::uri::Authority>()
            .is_ok_and(|a| {
                a.host().trim_end_matches('.').eq_ignore_ascii_case(host)
                    && a.port_u16().unwrap_or(443) == port
            })
    };
    let target_ok = req.uri().authority().is_none_or(|a| names(a.as_str()));
    let host_ok = req
        .headers()
        .get(hyper::header::HOST)
        .is_none_or(|h| h.to_str().is_ok_and(names));
    target_ok && host_ok
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

fn replace(hay: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(hay.len() + to.len());
    let mut i = 0;
    while i < hay.len() {
        if hay[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(hay[i]);
            i += 1;
        }
    }
    out
}

/// Reads a request head (through the blank line), at most 64 KiB.
async fn read_head(stream: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut head = Vec::with_capacity(512);
    let mut byte = [0u8; 1];
    // Byte by byte: nothing after the head may be consumed (the TLS
    // handshake or tunnelled bytes follow it).
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= MAX_HEAD || stream.read(&mut byte).await? == 0 {
            return Err(io::ErrorKind::InvalidData.into());
        }
        head.push(byte[0]);
    }
    Ok(head)
}

/// `CONNECT host:port HTTP/1.x` → `(host, port)`; host lower case, IPv6 in
/// brackets.
pub fn parse_connect(head: &[u8]) -> Option<(String, u16)> {
    let line = head.split(|&b| b == b'\r').next()?;
    let line = std::str::from_utf8(line).ok()?;
    let mut parts = line.split(' ');
    if parts.next()? != "CONNECT" {
        return None;
    }
    let target = parts.next()?;
    if !parts.next()?.starts_with("HTTP/1.") {
        return None;
    }
    let (host, port) = if let Some(rest) = target.strip_prefix('[') {
        let (h, p) = rest.split_once("]:")?;
        h.parse::<std::net::Ipv6Addr>().ok()?;
        (format!("[{h}]"), p)
    } else {
        let (h, p) = target.rsplit_once(':')?;
        (h.to_owned(), p)
    };
    let port: u16 = port.parse().ok().filter(|p| *p > 0)?;
    let host = host.to_ascii_lowercase();
    if host.is_empty()
        || host.len() > 253
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_:[]".contains(&b))
    {
        return None;
    }
    Some((host, port))
}

/// Where a CONNECT goes: the test override, else the system resolver.
pub async fn connect(
    overrides: &HashMap<String, SocketAddr>,
    host: &str,
    port: u16,
) -> io::Result<TcpStream> {
    let target = host.trim_start_matches('[').trim_end_matches(']');
    let fut = async {
        match overrides.get(host) {
            Some(addr) => TcpStream::connect(addr).await,
            None => TcpStream::connect((target, port)).await,
        }
    };
    tokio::time::timeout(CONNECT_TIMEOUT, fut)
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_heads() {
        assert_eq!(
            parse_connect(b"CONNECT API.example.com:443 HTTP/1.1\r\nHost: x\r\n\r\n"),
            Some(("api.example.com".into(), 443))
        );
        assert_eq!(
            parse_connect(b"CONNECT [::1]:8443 HTTP/1.1\r\n\r\n"),
            Some(("[::1]".into(), 8443))
        );
        assert_eq!(parse_connect(b"GET http://x/ HTTP/1.1\r\n\r\n"), None);
        assert_eq!(parse_connect(b"CONNECT x HTTP/1.1\r\n\r\n"), None);
        assert_eq!(parse_connect(b"CONNECT x:0 HTTP/1.1\r\n\r\n"), None);
        assert_eq!(parse_connect(b"CONNECT a b:1 HTTP/1.1\r\n\r\n"), None);
    }

    #[test]
    fn header_replacement() {
        assert!(contains(b"Bearer sk-PH", b"sk-PH"));
        assert_eq!(replace(b"a PH b PH", b"PH", b"VAL"), b"a VAL b VAL");
    }

    #[test]
    fn keys_stay_with_the_connect_target() {
        let req = |uri: &str, host: Option<&str>| {
            let mut b = Request::builder().uri(uri);
            if let Some(h) = host {
                b = b.header("host", h);
            }
            b.body(()).unwrap()
        };
        let api = "api.example.com";
        assert!(same_site(&req("/v1", Some("api.example.com")), api, 443));
        assert!(same_site(
            &req("/v1", Some("API.example.com.:443")),
            api,
            443
        ));
        assert!(same_site(&req("/v1", None), api, 443));
        assert!(same_site(
            &req("/v1", Some("api.example.com:8443")),
            api,
            8443
        ));
        assert!(!same_site(&req("/v1", Some("attacker.example")), api, 443));
        assert!(!same_site(
            &req("/v1", Some("api.example.com:8443")),
            api,
            443
        ));
        assert!(!same_site(
            &req("https://attacker.example/", Some("api.example.com")),
            api,
            443
        ));
        assert!(same_site(&req("/", Some("[::1]:8443")), "[::1]", 8443));
    }
}
