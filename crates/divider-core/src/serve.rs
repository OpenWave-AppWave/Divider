//! "Open in browser" for HTML previews (spec 022 research R17): a static
//! server bound to 127.0.0.1 that serves one HTML file's folder under an
//! unguessable prefix, reached from the PC through a `port.connect`
//! forward. No listing, no hidden files, nothing outside the folder; it
//! stops on `serve.stop`, after 15 minutes without a request, and when the
//! connection that started it ends.

use std::collections::HashMap;
use std::convert::Infallible;
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use divider_proto::media::{ServeParams, ServeResult};
use divider_proto::rpc::{RpcError, code};
use hyper::body::{Frame, Incoming, SizeHint};
use hyper::header::{self, HeaderValue};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::fs::path::{Platform, resolve};
use crate::fs::platform::io_error;
use crate::log;
use crate::ports::Ports;

/// A server without requests for this long stops.
pub const IDLE: Duration = Duration::from_secs(15 * 60);
/// Servers per connection.
pub const PER_CONN: usize = 4;
/// Servers per daemon.
pub const PER_DAEMON: usize = 16;
const CHUNK: usize = 64 * 1024;
const HTML: [&str; 3] = ["html", "htm", "xhtml"];

struct Server {
    conn: u64,
    root: PathBuf,
    port: u16,
    token: String,
    task: JoinHandle<()>,
}

#[derive(Default)]
struct Inner {
    next: u64,
    servers: HashMap<u64, Server>,
}

/// The daemon's static servers.
pub struct ServeService {
    home: PathBuf,
    ports: Arc<Ports>,
    idle: Mutex<Duration>,
    inner: Mutex<Inner>,
}

/// What a running server's requests need.
struct Ctx {
    root: PathBuf,
    token: String,
    last: Mutex<Instant>,
}

impl ServeService {
    pub fn new(home: PathBuf, ports: Arc<Ports>) -> Arc<ServeService> {
        Arc::new(ServeService {
            home,
            ports,
            idle: Mutex::new(IDLE),
            inner: Mutex::new(Inner::default()),
        })
    }

    /// Tests: a shorter idle time for servers started from now on.
    pub fn set_idle(&self, idle: Duration) {
        *self.idle.lock().expect("idle") = idle;
    }

    /// Running servers (tests).
    pub fn count(&self) -> usize {
        self.inner.lock().expect("serve").servers.len()
    }

    /// `serve.start` for connection `conn`.
    pub fn start(
        self: &Arc<Self>,
        conn: u64,
        params: ServeParams,
    ) -> Result<ServeResult, RpcError> {
        let path = resolve(&params.path, &self.home, Platform::HOST)
            .map_err(|e| RpcError::new(code::FS_INVALID_PATH, e))?;
        let m = std::fs::metadata(&path).map_err(|e| io_error(&e, &path))?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase);
        if !m.is_file() || !ext.is_some_and(|e| HTML.contains(&e.as_str())) {
            return Err(RpcError::new(
                code::FS_WRONG_KIND,
                format!("{} is not an HTML file", path.display()),
            ));
        }
        std::fs::File::open(&path).map_err(|e| io_error(&e, &path))?;
        let path = std::fs::canonicalize(&path).map_err(|e| io_error(&e, &path))?;
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(RpcError::new(code::FS_WRONG_KIND, "no folder to serve"));
        };
        let name = name.to_string_lossy().into_owned();
        let mut g = self.inner.lock().expect("serve");
        if let Some((id, s)) = g
            .servers
            .iter()
            .find(|(_, s)| s.conn == conn && s.root == dir)
        {
            return Ok(ServeResult {
                id: *id,
                port: s.port,
                url_path: url_path(&s.token, &name),
            });
        }
        let mine = g.servers.values().filter(|s| s.conn == conn).count();
        if mine >= PER_CONN || g.servers.len() >= PER_DAEMON {
            return Err(RpcError::new(
                code::SERVE_LIMIT,
                format!(
                    "{PER_CONN} pages per window and {PER_DAEMON} per host can be open in a browser; close one first"
                ),
            ));
        }
        let std_listener = std::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
            .and_then(|l| l.set_nonblocking(true).map(|()| l))
            .map_err(|e| RpcError::new(code::FS_IO_ERROR, format!("cannot listen: {e}")))?;
        let port = std_listener.local_addr().map(|a| a.port()).unwrap_or(0);
        let listener = tokio::net::TcpListener::from_std(std_listener)
            .map_err(|e| RpcError::new(code::FS_IO_ERROR, format!("cannot listen: {e}")))?;
        let token = random_token();
        g.next += 1;
        let id = g.next;
        let ctx = Arc::new(Ctx {
            root: dir.to_path_buf(),
            token: token.clone(),
            last: Mutex::new(Instant::now()),
        });
        let idle = *self.idle.lock().expect("idle");
        let task = tokio::spawn(run(listener, ctx, Arc::downgrade(self), id, idle));
        self.ports.set_served(port, true);
        g.servers.insert(
            id,
            Server {
                conn,
                root: dir.to_path_buf(),
                port,
                token: token.clone(),
                task,
            },
        );
        log!("serve: {id} started on 127.0.0.1:{port}");
        Ok(ServeResult {
            id,
            port,
            url_path: url_path(&token, &name),
        })
    }

    /// `serve.stop`: unknown ids are fine (it may have stopped when idle).
    pub fn stop(&self, conn: u64, id: u64) {
        let mut g = self.inner.lock().expect("serve");
        if g.servers.get(&id).is_some_and(|s| s.conn == conn)
            && let Some(s) = g.servers.remove(&id)
        {
            self.close(id, s, "stopped");
        }
    }

    /// The connection ended: its servers stop.
    pub fn release_conn(&self, conn: u64) {
        let mut g = self.inner.lock().expect("serve");
        let ids: Vec<u64> = g
            .servers
            .iter()
            .filter(|(_, s)| s.conn == conn)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if let Some(s) = g.servers.remove(&id) {
                self.close(id, s, "connection ended");
            }
        }
    }

    fn close(&self, id: u64, s: Server, why: &str) {
        s.task.abort();
        self.ports.set_served(s.port, false);
        log!("serve: {id} {why}");
    }

    /// A server's task ended by itself (idle).
    fn ended(&self, id: u64) {
        let mut g = self.inner.lock().expect("serve");
        if let Some(s) = g.servers.remove(&id) {
            self.ports.set_served(s.port, false);
            log!("serve: {id} idle");
        }
    }
}

async fn run(
    listener: tokio::net::TcpListener,
    ctx: Arc<Ctx>,
    svc: Weak<ServeService>,
    id: u64,
    idle: Duration,
) {
    let mut conns = tokio::task::JoinSet::new();
    let mut tick =
        tokio::time::interval((idle / 4).clamp(Duration::from_millis(10), Duration::from_secs(30)));
    loop {
        tokio::select! {
            a = listener.accept() => {
                let Ok((socket, _)) = a else { continue };
                *ctx.last.lock().expect("last") = Instant::now();
                let ctx = ctx.clone();
                conns.spawn(async move {
                    let svc = hyper::service::service_fn(move |r| answer(r, ctx.clone()));
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(socket), svc)
                        .await;
                });
            }
            _ = tick.tick() => {
                if ctx.last.lock().expect("last").elapsed() >= idle {
                    break;
                }
            }
            Some(_) = conns.join_next(), if !conns.is_empty() => {}
        }
    }
    if let Some(svc) = svc.upgrade() {
        svc.ended(id);
    }
}

/// 32 random hex digits.
fn random_token() -> String {
    let mut b = [0u8; 16];
    getrandom::getrandom(&mut b).expect("system randomness");
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// Percent-encodes everything but unreserved characters.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn url_path(token: &str, name: &str) -> String {
    format!("/{token}/{}", encode(name))
}

fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The path segments below the folder for a request path, or `None`:
/// wrong prefix, the folder itself, an empty, `.`/`..` or hidden segment,
/// a separator, `:` or NUL inside a segment, a bad escape.
pub fn segments(token: &str, path: &str) -> Option<Vec<String>> {
    let rest = path
        .strip_prefix('/')?
        .strip_prefix(token)?
        .strip_prefix('/')?;
    if rest.is_empty() {
        return None;
    }
    rest.split('/')
        .map(|raw| {
            let s = decode(raw)?;
            let bad = s.is_empty() || s.starts_with('.') || s.contains(['/', '\\', ':', '\0']);
            (!bad).then_some(s)
        })
        .collect()
}

/// Whether a `Host` header names this machine's loopback (DNS rebinding).
pub fn host_ok(host: Option<&str>) -> bool {
    let Some(h) = host else { return false };
    let name = if let Some(rest) = h.strip_prefix('[') {
        match rest.split_once(']') {
            Some((inner, _)) => return inner == "::1",
            None => return false,
        }
    } else {
        h.split(':').next().unwrap_or("")
    };
    name == "127.0.0.1" || name.eq_ignore_ascii_case("localhost")
}

/// The `Content-Type` for a file name.
pub fn content_type(name: &str) -> &'static str {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("xhtml") => "application/xhtml+xml",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("ico") => "image/x-icon",
        Some("bmp") => "image/bmp",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("mp4") => "video/mp4",
        Some("webm") => "video/webm",
        Some("mp3") => "audio/mpeg",
        Some("wav") => "audio/wav",
        Some("ogg") => "audio/ogg",
        Some("txt" | "md" | "log") => "text/plain; charset=utf-8",
        Some("csv") => "text/csv; charset=utf-8",
        Some("xml") => "application/xml",
        Some("pdf") => "application/pdf",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// The file a request names, when it is a regular file inside the folder
/// (symbolic links leaving it are refused). The rules apply to the resolved
/// path too: a link or a Windows 8.3 short name (`ENV~1`) that reaches a
/// hidden file or folder is refused like the hidden name itself.
fn target(ctx: &Ctx, path: &str) -> Option<(PathBuf, u64)> {
    let segs = segments(&ctx.token, path)?;
    let mut p = ctx.root.clone();
    p.extend(&segs);
    let real = std::fs::canonicalize(&p).ok()?;
    let below = real.strip_prefix(&ctx.root).ok()?;
    if below
        .components()
        .any(|c| c.as_os_str().to_string_lossy().starts_with('.'))
    {
        return None;
    }
    let m = std::fs::metadata(&real).ok()?;
    m.is_file().then_some((real, m.len()))
}

/// A response body: a short text or a file read on a blocking thread.
pub struct Body {
    text: Option<Bytes>,
    rx: Option<mpsc::Receiver<std::io::Result<Bytes>>>,
    len: u64,
}

impl Body {
    fn text(s: &'static str) -> Body {
        Body {
            text: Some(Bytes::from_static(s.as_bytes())),
            rx: None,
            len: s.len() as u64,
        }
    }

    fn empty(len: u64) -> Body {
        Body {
            text: None,
            rx: None,
            len,
        }
    }
}

impl hyper::body::Body for Body {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        if let Some(t) = self.text.take() {
            return Poll::Ready(Some(Ok(Frame::data(t))));
        }
        match self.rx.as_mut() {
            None => Poll::Ready(None),
            Some(rx) => rx.poll_recv(cx).map(|o| o.map(|r| r.map(Frame::data))),
        }
    }

    fn size_hint(&self) -> SizeHint {
        if self.rx.is_some() || self.text.is_some() {
            SizeHint::with_exact(self.len)
        } else {
            SizeHint::with_exact(0)
        }
    }
}

fn status(code: StatusCode, text: &'static str) -> Response<Body> {
    let mut r = Response::new(Body::text(text));
    *r.status_mut() = code;
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    r
}

async fn answer(req: Request<Incoming>, ctx: Arc<Ctx>) -> Result<Response<Body>, Infallible> {
    *ctx.last.lock().expect("last") = Instant::now();
    let head = match *req.method() {
        Method::GET => false,
        Method::HEAD => true,
        _ => {
            let mut r = status(StatusCode::METHOD_NOT_ALLOWED, "Method not allowed\n");
            r.headers_mut()
                .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
            return Ok(r);
        }
    };
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok());
    if !host_ok(host) {
        return Ok(status(StatusCode::FORBIDDEN, "Forbidden\n"));
    }
    let path = req.uri().path().to_owned();
    let c = ctx.clone();
    let found = tokio::task::spawn_blocking(move || target(&c, &path))
        .await
        .ok()
        .flatten();
    let Some((file, len)) = found else {
        return Ok(status(StatusCode::NOT_FOUND, "Not found\n"));
    };
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let body = if head {
        Body::empty(len)
    } else {
        let (tx, rx) = mpsc::channel(4);
        tokio::task::spawn_blocking(move || send_file(&file, &tx));
        Body {
            text: None,
            rx: Some(rx),
            len,
        }
    };
    let mut r = Response::new(body);
    let h = r.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(&name)),
    );
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    Ok(r)
}

fn send_file(file: &Path, tx: &mpsc::Sender<std::io::Result<Bytes>>) {
    let mut f = match std::fs::File::open(file) {
        Ok(f) => f,
        Err(e) => {
            let _ = tx.blocking_send(Err(e));
            return;
        }
    };
    let mut buf = vec![0u8; CHUNK];
    loop {
        match f.read(&mut buf) {
            Ok(0) => return,
            Ok(n) => {
                if tx
                    .blocking_send(Ok(Bytes::copy_from_slice(&buf[..n])))
                    .is_err()
                {
                    return;
                }
            }
            Err(e) => {
                let _ = tx.blocking_send(Err(e));
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests;
