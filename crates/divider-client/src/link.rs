//! One live connection to a daemon: framed I/O over any byte stream, the
//! send queue, request/response matching and liveness pings.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use divider_proto::rpc::RpcError;
use divider_proto::{Frame, Message, Priority, SendQueue};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;

use crate::Error;

/// The read half of a byte stream to a daemon.
pub type BoxRead = Box<dyn AsyncRead + Unpin + Send>;
/// The write half of a byte stream to a daemon.
pub type BoxWrite = Box<dyn AsyncWrite + Unpin + Send>;

/// A transport's read half that owns the transport process (`ssh`,
/// `wsl.exe`): dropping it kills and reaps the process ([`crate::dial`]).
pub(crate) struct ChildRead {
    inner: BoxRead,
    child: Option<Child>,
}

impl ChildRead {
    pub fn new(inner: BoxRead, child: Option<Child>) -> ChildRead {
        ChildRead { inner, child }
    }
}

impl AsyncRead for ChildRead {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl Drop for ChildRead {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            return;
        };
        let _ = child.start_kill();
        // Reaped here when it ends at once (it was killed), so no zombie
        // survives a handover's exec.
        for _ in 0..20 {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

pub(crate) const PING_INTERVAL: Duration = Duration::from_secs(5);
/// Consecutive pings without a pong (each given `PING_INTERVAL`) before the
/// link is declared dead.
pub(crate) const PING_MISSES: u32 = 5;
const WRITE_BATCH: usize = 256 * 1024;

/// Receives channel traffic (output, snapshots, notifications).
pub(crate) trait Sink: Send + Sync {
    /// `Err(reason)` closes the link (e.g. a gap in the output stream).
    fn frame(&self, link: &Link, frame: Frame) -> Result<(), String>;
    fn notification(&self, method: &str, params: Value);
}

type Pending = HashMap<u64, oneshot::Sender<Result<Value, RpcError>>>;

pub(crate) struct Link {
    out: mpsc::UnboundedSender<(Priority, Vec<u8>)>,
    pending: Mutex<Pending>,
    next_id: AtomicU64,
    dead: watch::Sender<Option<String>>,
    pong: AtomicU64,
    child: Mutex<Option<Child>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
}

impl Link {
    pub fn start(
        rd: BoxRead,
        wr: BoxWrite,
        child: Option<Child>,
        sink: Weak<dyn Sink>,
    ) -> Arc<Link> {
        let (out, queue_rx) = mpsc::unbounded_channel();
        let link = Arc::new(Link {
            out,
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            dead: watch::channel(None).0,
            pong: AtomicU64::new(0),
            child: Mutex::new(child),
            tasks: Mutex::new(Vec::new()),
        });
        let tasks = vec![
            tokio::spawn(write_loop(link.clone(), wr, queue_rx)),
            tokio::spawn(read_loop(link.clone(), rd, sink)),
            tokio::spawn(ping_loop(link.clone())),
        ];
        link.tasks.lock().expect("tasks").extend(tasks);
        link
    }

    /// Queues a frame; dropped silently once the link is dead.
    pub fn send(&self, priority: Priority, frame: Frame) {
        // Only control frames can be too large; callers of `send` pass
        // input (chunked by the caller's reads), acks and small requests.
        if let Ok(bytes) = frame.to_bytes() {
            let _ = self.out.send((priority, bytes));
        }
    }

    /// Sends a request whose response nobody waits for.
    pub fn send_request(&self, priority: Priority, method: &str, params: impl Serialize) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let msg = Message::request(id, method, params);
        self.send(priority, Frame::Control(msg.encode()));
    }

    pub async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: impl Serialize,
    ) -> Result<T, Error> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().expect("pending").insert(id, tx);
        // Checked after inserting, so `kill` cannot miss this request.
        if self.is_dead() {
            self.pending.lock().expect("pending").remove(&id);
            return Err(Error::Disconnected);
        }
        let msg = Message::request(id, method, params);
        match Frame::Control(msg.encode()).to_bytes() {
            Ok(bytes) => {
                let _ = self.out.send((Priority::Control, bytes));
            }
            Err(e) => {
                self.pending.lock().expect("pending").remove(&id);
                return Err(Error::Protocol(format!("{method} request: {e}")));
            }
        }
        let value = rx.await.map_err(|_| Error::Disconnected)??;
        serde_json::from_value(value).map_err(|e| Error::Protocol(format!("{method} result: {e}")))
    }

    /// Why the link died, once it has.
    pub fn reason(&self) -> Option<String> {
        self.dead.borrow().clone()
    }

    pub fn is_dead(&self) -> bool {
        self.dead.borrow().is_some()
    }

    /// Waits until the link is dead and returns why.
    pub async fn closed(&self) -> String {
        let mut rx = self.dead.subscribe();
        let reason = rx.wait_for(Option::is_some).await.map(|r| r.clone());
        reason.ok().flatten().unwrap_or_default()
    }

    /// Ends the link: fails pending requests, stops `ssh` and the tasks.
    pub fn kill(&self, reason: &str) {
        let first = self.dead.send_if_modified(|r| {
            if r.is_none() {
                *r = Some(reason.to_owned());
                true
            } else {
                false
            }
        });
        if !first {
            return;
        }
        self.pending.lock().expect("pending").clear();
        if let Some(mut child) = self.child.lock().expect("child").take() {
            let _ = child.start_kill();
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
        }
        for task in self.tasks.lock().expect("tasks").drain(..) {
            task.abort();
        }
    }

    fn response(&self, id: u64, result: Result<Value, RpcError>) {
        if let Some(tx) = self.pending.lock().expect("pending").remove(&id) {
            let _ = tx.send(result);
        }
    }
}

async fn write_loop(
    link: Arc<Link>,
    mut wr: BoxWrite,
    mut rx: mpsc::UnboundedReceiver<(Priority, Vec<u8>)>,
) {
    let mut queue = SendQueue::default();
    let mut batch = Vec::with_capacity(WRITE_BATCH);
    loop {
        if queue.is_empty() {
            match rx.recv().await {
                Some((p, f)) => queue.push(p, f),
                None => return,
            }
        }
        while let Ok((p, f)) = rx.try_recv() {
            queue.push(p, f);
        }
        batch.clear();
        while batch.len() < WRITE_BATCH
            && let Some(f) = queue.pop()
        {
            batch.extend_from_slice(&f);
        }
        if let Err(e) = async {
            wr.write_all(&batch).await?;
            wr.flush().await
        }
        .await
        {
            link.kill(&format!("write failed: {e}"));
            return;
        }
    }
}

async fn read_loop(link: Arc<Link>, mut rd: BoxRead, sink: Weak<dyn Sink>) {
    let mut buf = Vec::with_capacity(128 * 1024);
    let mut chunk = vec![0u8; 64 * 1024];
    let reason = 'read: loop {
        let n = match rd.read(&mut chunk).await {
            Ok(0) => break "connection closed".to_owned(),
            Ok(n) => n,
            Err(e) => break format!("read failed: {e}"),
        };
        buf.extend_from_slice(&chunk[..n]);
        let mut used = 0;
        loop {
            match Frame::decode(&buf[used..]) {
                Ok(Some((frame, len))) => {
                    used += len;
                    if let Err(reason) = dispatch(&link, &sink, frame) {
                        break 'read reason;
                    }
                }
                Ok(None) => break,
                Err(e) => break 'read format!("protocol error: {e}"),
            }
        }
        buf.drain(..used);
    };
    link.kill(&reason);
}

fn dispatch(link: &Link, sink: &Weak<dyn Sink>, frame: Frame) -> Result<(), String> {
    let Some(sink) = sink.upgrade() else {
        return Err("client dropped".into());
    };
    match frame {
        Frame::Control(json) => match Message::decode(&json) {
            Ok(Message::Response { id, result }) => link.response(id, result),
            Ok(Message::Notification { method, params }) => sink.notification(&method, params),
            Ok(Message::Request { .. }) => {}
            Err(e) => return Err(format!("bad control message: {e}")),
        },
        Frame::Pong(token) => link.pong.store(token, Ordering::Relaxed),
        f @ (Frame::Output { .. }
        | Frame::Snapshot { .. }
        | Frame::StreamOpen { .. }
        | Frame::StreamData { .. }
        | Frame::StreamCredit { .. }
        | Frame::StreamClose { .. }) => sink.frame(link, f)?,
        Frame::Input { .. } | Frame::Ack { .. } | Frame::Ping(_) => {}
    }
    Ok(())
}

async fn ping_loop(link: Arc<Link>) {
    let mut token = 0u64;
    let mut misses = 0;
    loop {
        tokio::time::sleep(PING_INTERVAL).await;
        if token > 0 && link.pong.load(Ordering::Relaxed) != token {
            misses += 1;
            if misses >= PING_MISSES {
                link.kill(&format!("no answer to {PING_MISSES} pings"));
                return;
            }
        } else {
            misses = 0;
        }
        token += 1;
        link.send(Priority::Control, Frame::Ping(token));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    struct NoSink;
    impl Sink for NoSink {
        fn frame(&self, _: &Link, _: Frame) -> Result<(), String> {
            Ok(())
        }
        fn notification(&self, _: &str, _: Value) {}
    }

    fn link_over_duplex() -> (Arc<Link>, tokio::io::DuplexStream, Arc<dyn Sink>) {
        let (ours, theirs) = duplex(1 << 16);
        let (rd, wr) = tokio::io::split(ours);
        let sink: Arc<dyn Sink> = Arc::new(NoSink);
        (
            Link::start(Box::new(rd), Box::new(wr), None, Arc::downgrade(&sink)),
            theirs,
            sink,
        )
    }

    #[tokio::test(start_paused = true)]
    async fn silent_peer_is_dead_after_five_missed_pings() {
        let (link, _peer, _sink) = link_over_duplex();
        let start = tokio::time::Instant::now();
        let reason = link.closed().await;
        assert_eq!(reason, "no answer to 5 pings");
        let took = start.elapsed();
        // FR-012: well within 45 s.
        assert!(
            took >= Duration::from_secs(25) && took <= Duration::from_secs(31),
            "{took:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn answered_pings_keep_the_link_and_calls_resolve() {
        let (link, peer, _sink) = link_over_duplex();
        let (mut prd, mut pwr) = tokio::io::split(peer);
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = prd.read(&mut chunk).await.unwrap();
                if n == 0 {
                    return;
                }
                buf.extend_from_slice(&chunk[..n]);
                while let Some((f, used)) = Frame::decode(&buf).unwrap() {
                    buf.drain(..used);
                    let reply = match f {
                        Frame::Ping(t) => Frame::Pong(t),
                        Frame::Control(json) => match Message::decode(&json).unwrap() {
                            Message::Request { id, .. } => Frame::Control(
                                Message::Response {
                                    id,
                                    result: Ok(serde_json::json!({"ok": true})),
                                }
                                .encode(),
                            ),
                            _ => continue,
                        },
                        _ => continue,
                    };
                    pwr.write_all(&reply.to_bytes().unwrap()).await.unwrap();
                }
            }
        });
        tokio::time::sleep(Duration::from_secs(120)).await;
        assert!(!link.is_dead());
        let v: Value = link.call("x", serde_json::json!({})).await.unwrap();
        assert_eq!(v["ok"], true);
        link.kill("done");
        assert!(matches!(
            link.call::<Value>("x", ()).await,
            Err(Error::Disconnected)
        ));
    }
}
