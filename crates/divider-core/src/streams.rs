//! Byte streams on one client connection (spec 009
//! contracts/streams.md): the connection's stream table, and the handle a
//! stream kind's handler uses. The handler accepts (first credit) or
//! refuses its stream; spec 012's `paste.put` is the first production kind,
//! tests register more through `testkit`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use divider_proto::stream::{self, OpenHeader, RecvWindow, SendCredit, close};
use divider_proto::{Frame, Priority};
use tokio::sync::{Notify, mpsc};

use crate::Outbox;

/// A stream kind's handler, running until the stream is done.
pub type Handler = std::pin::Pin<Box<dyn Future<Output = ()> + Send>>;

/// Starts a stream kind's handler for one accepted stream.
pub type Opener = Arc<dyn Fn(serde_json::Value, StreamIo) -> Handler + Send + Sync>;

/// Stream kinds a daemon offers, by name, with the priority of their data
/// and END frames (spec 016: `Bulk` unless the kind chooses another; local to
/// this sender, nothing on the wire).
pub type Kinds = HashMap<String, (Opener, Priority)>;

/// What reaches a handler.
enum Event {
    Data(Vec<u8>),
    End,
}

/// Shared by the table and the handler of one stream.
struct Shared {
    credit: Mutex<SendCredit>,
    recv: Mutex<RecvWindow>,
    /// Credit arrived, or the stream was aborted.
    wake: Notify,
    /// Aborted by either side or by the connection's end.
    aborted: AtomicBool,
    /// The handler sent END.
    ended_out: AtomicBool,
}

struct Entry {
    to_handler: mpsc::UnboundedSender<Event>,
    shared: Arc<Shared>,
    ended_in: bool,
    task: tokio::task::JoinHandle<()>,
}

impl Entry {
    fn done(&self) -> bool {
        self.shared.aborted.load(Ordering::Acquire)
            || (self.ended_in && self.shared.ended_out.load(Ordering::Acquire))
    }
}

/// The streams of one connection.
pub struct Table {
    out: Outbox,
    /// The connection's id (handlers may hold per-connection limits).
    conn: u64,
    entries: HashMap<u32, Entry>,
}

fn send(out: &Outbox, priority: Priority, frame: Frame) {
    if let Ok(bytes) = frame.to_bytes() {
        let _ = out.send((priority, bytes));
    }
}

fn close_frame(stream: u32, code: u8, message: &str) -> Frame {
    let mut message = message.as_bytes().to_vec();
    message.truncate(stream::MAX_CLOSE_MESSAGE);
    Frame::StreamClose {
        stream,
        code,
        message,
    }
}

impl Table {
    pub fn new(out: Outbox, conn: u64) -> Table {
        Table {
            out,
            conn,
            entries: HashMap::new(),
        }
    }

    /// Streams still open (finished ones are forgotten first).
    pub fn len(&mut self) -> usize {
        self.prune();
        self.entries.len()
    }

    pub fn is_empty(&mut self) -> bool {
        self.len() == 0
    }

    fn prune(&mut self) {
        self.entries.retain(|_, e| !e.done());
    }

    /// Refuses or accepts a `StreamOpen` from the client.
    pub fn open(&mut self, kinds: &Kinds, id: u32, window: u32, header: &[u8]) {
        self.prune();
        if self.entries.contains_key(&id) {
            self.abort(id, close::ERROR, "stream id already in use");
            return;
        }
        let refuse = |reason: &str| {
            send(
                &self.out,
                Priority::Control,
                close_frame(id, close::REFUSED, reason),
            );
        };
        if id >= stream::DAEMON_IDS {
            return refuse("client stream ids are below 2^31");
        }
        if !stream::valid_window(window) {
            return refuse("window must be 256 KiB to 1 MiB");
        }
        let header: OpenHeader = match serde_json::from_slice(header) {
            Ok(h) => h,
            Err(e) => return refuse(&format!("bad stream header: {e}")),
        };
        let Some((opener, priority)) = kinds.get(&header.kind) else {
            return refuse(&format!("unknown stream kind {:?}", header.kind));
        };
        let mut credit = SendCredit::default();
        credit.grant(window);
        let shared = Arc::new(Shared {
            credit: Mutex::new(credit),
            recv: Mutex::new(RecvWindow::new(stream::DEFAULT_WINDOW)),
            wake: Notify::new(),
            aborted: AtomicBool::new(false),
            ended_out: AtomicBool::new(false),
        });
        // The handler accepts (our receive window) or refuses.
        let (to_handler, rx) = mpsc::unbounded_channel();
        let io = StreamIo {
            id,
            conn: self.conn,
            out: self.out.clone(),
            rx,
            shared: shared.clone(),
            accepted: false,
            priority: *priority,
        };
        let task = tokio::spawn(opener(header.params, io));
        self.entries.insert(
            id,
            Entry {
                to_handler,
                shared,
                ended_in: false,
                task,
            },
        );
    }

    pub fn data(&mut self, id: u32, data: Vec<u8>) {
        self.prune();
        let Some(e) = self.entries.get_mut(&id) else {
            return;
        };
        let failure = if e.ended_in {
            Some((close::ERROR, "data after END"))
        } else if let Err(v) = e.shared.recv.lock().expect("recv").received(data.len()) {
            Some((close::ERROR, v.0))
        } else if e.to_handler.send(Event::Data(data)).is_err() {
            Some((close::CANCEL, "the stream's handler ended"))
        } else {
            None
        };
        if let Some((code, message)) = failure {
            self.abort(id, code, message);
        }
    }

    pub fn credit(&mut self, id: u32, grant: u32) {
        if let Some(e) = self.entries.get(&id) {
            e.shared.credit.lock().expect("credit").grant(grant);
            e.shared.wake.notify_waiters();
        }
    }

    pub fn close(&mut self, id: u32, code: u8) {
        let Some(e) = self.entries.get_mut(&id) else {
            return;
        };
        if code == close::END {
            e.ended_in = true;
            let _ = e.to_handler.send(Event::End);
        } else {
            mark_aborted(&e.shared);
            self.entries.remove(&id);
        }
        self.prune();
    }

    /// Aborts stream `id` from this side.
    fn abort(&mut self, id: u32, code: u8, message: &str) {
        if let Some(e) = self.entries.remove(&id) {
            mark_aborted(&e.shared);
        }
        send(&self.out, Priority::Control, close_frame(id, code, message));
    }

    /// The connection ended: every stream is cancelled.
    pub fn cancel_all(&mut self) {
        for (_, e) in self.entries.drain() {
            mark_aborted(&e.shared);
            e.task.abort();
        }
    }
}

fn mark_aborted(shared: &Shared) {
    shared.aborted.store(true, Ordering::Release);
    shared.wake.notify_waiters();
}

/// Why a stream operation failed: the stream was aborted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Aborted;

/// One accepted stream, as its kind's handler sees it.
pub struct StreamIo {
    id: u32,
    conn: u64,
    out: Outbox,
    rx: mpsc::UnboundedReceiver<Event>,
    shared: Arc<Shared>,
    accepted: bool,
    /// Data and END frames' priority (the kind's).
    priority: Priority,
}

impl StreamIo {
    /// The id of the connection the stream belongs to.
    pub fn conn(&self) -> u64 {
        self.conn
    }

    pub fn is_aborted(&self) -> bool {
        self.shared.aborted.load(Ordering::Acquire)
    }

    /// Accepts the stream: grants the client our receive window. Implied
    /// by the first `recv` or `send`.
    pub fn accept(&mut self) {
        if std::mem::replace(&mut self.accepted, true) || self.is_aborted() {
            return;
        }
        send(
            &self.out,
            Priority::Control,
            Frame::StreamCredit {
                stream: self.id,
                grant: stream::DEFAULT_WINDOW,
            },
        );
    }

    /// Resolves once the stream is aborted (the client's CANCEL, the
    /// connection's end).
    pub async fn closed(&self) {
        loop {
            let notified = self.shared.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_aborted() {
                return;
            }
            notified.await;
        }
    }

    /// Like [`StreamIo::closed`], without borrowing the handle (a handler
    /// that awaits `recv`/`send` and the abort at once).
    pub fn aborted(&self) -> impl Future<Output = ()> + Send + 'static {
        let shared = self.shared.clone();
        async move {
            loop {
                let notified = shared.wake.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if shared.aborted.load(Ordering::Acquire) {
                    return;
                }
                notified.await;
            }
        }
    }

    /// Refuses a stream not yet accepted (`REFUSED` with `message`).
    pub fn refuse(mut self, message: &str) {
        if self.accepted {
            return self.abort(close::ERROR, message);
        }
        self.shared.ended_out.store(true, Ordering::Release);
        if !self.shared.aborted.swap(true, Ordering::AcqRel) {
            self.shared.wake.notify_waiters();
            send(
                &self.out,
                Priority::Control,
                close_frame(self.id, close::REFUSED, message),
            );
        }
    }

    /// Sends `data` in chunks of at most 64 KiB, waiting for credit.
    pub async fn send(&mut self, mut data: &[u8]) -> Result<(), Aborted> {
        self.accept();
        if self.shared.ended_out.load(Ordering::Acquire) {
            return Err(Aborted);
        }
        while !data.is_empty() {
            let notified = self.shared.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.is_aborted() {
                return Err(Aborted);
            }
            let n = self.shared.credit.lock().expect("credit").take(data.len());
            if n == 0 {
                notified.await;
                continue;
            }
            send(
                &self.out,
                self.priority,
                Frame::StreamData {
                    stream: self.id,
                    data: data[..n].to_vec(),
                },
            );
            data = &data[n..];
        }
        Ok(())
    }

    /// The next chunk from the client; `None` after its END or an abort.
    /// Credit is granted back as chunks are taken.
    pub async fn recv(&mut self) -> Option<Vec<u8>> {
        self.accept();
        match self.rx.recv().await? {
            Event::Data(data) => {
                let grant = self.shared.recv.lock().expect("recv").consumed(data.len());
                if let Some(grant) = grant {
                    send(
                        &self.out,
                        Priority::Control,
                        Frame::StreamCredit {
                            stream: self.id,
                            grant,
                        },
                    );
                }
                Some(data)
            }
            Event::End => None,
        }
    }

    /// Bytes `send` takes now without waiting for credit.
    pub fn credit(&self) -> usize {
        let n = self.shared.credit.lock().expect("credit").available();
        usize::try_from(n).unwrap_or(usize::MAX)
    }

    /// Resolves once there is credit or the stream is aborted; owned, so it
    /// can be awaited beside `recv` (a full-duplex handler).
    pub fn credit_ready(&self) -> impl Future<Output = ()> + Send + 'static {
        let shared = self.shared.clone();
        async move {
            loop {
                let notified = shared.wake.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if shared.credit.lock().expect("credit").available() > 0
                    || shared.aborted.load(Ordering::Acquire)
                {
                    return;
                }
                notified.await;
            }
        }
    }

    /// Ends our direction (END).
    pub fn finish(&mut self) {
        if self.is_aborted() || self.shared.ended_out.swap(true, Ordering::AcqRel) {
            return;
        }
        send(
            &self.out,
            self.priority,
            close_frame(self.id, close::END, ""),
        );
    }

    /// Aborts the whole stream (`close::CANCEL` or `close::ERROR`).
    pub fn abort(&mut self, code: u8, message: &str) {
        if self.shared.aborted.swap(true, Ordering::AcqRel) {
            return;
        }
        self.shared.wake.notify_waiters();
        send(
            &self.out,
            Priority::Control,
            close_frame(self.id, code, message),
        );
    }
}

impl Drop for StreamIo {
    /// A handler that returns without finishing ends the stream with an
    /// error, so the client is never left waiting.
    fn drop(&mut self) {
        if !self.shared.ended_out.load(Ordering::Acquire) {
            self.abort(close::ERROR, "the stream's handler ended");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(rx: &mut mpsc::UnboundedReceiver<(Priority, Vec<u8>)>) -> Vec<(Priority, Frame)> {
        let mut out = Vec::new();
        while let Ok((p, bytes)) = rx.try_recv() {
            out.push((p, Frame::decode(&bytes).unwrap().unwrap().0));
        }
        out
    }

    fn kinds() -> Kinds {
        let echo: Opener = Arc::new(|_, mut io: StreamIo| {
            Box::pin(async move {
                while let Some(d) = io.recv().await {
                    if io.send(&d).await.is_err() {
                        return;
                    }
                }
                io.finish();
            })
        });
        HashMap::from([
            ("test.echo".to_owned(), (echo.clone(), Priority::Bulk)),
            ("test.lsp".to_owned(), (echo, Priority::Background)),
        ])
    }

    fn header(kind: &str) -> Vec<u8> {
        format!(r#"{{"kind":"{kind}","params":null}}"#).into_bytes()
    }

    #[tokio::test]
    async fn refusals() {
        let (out, mut rx) = mpsc::unbounded_channel();
        let mut t = Table::new(out, 1);
        let k = kinds();
        t.open(&k, 1, stream::DEFAULT_WINDOW, &header("nope"));
        t.open(&k, 2, 1000, &header("test.echo"));
        t.open(
            &k,
            stream::DAEMON_IDS,
            stream::DEFAULT_WINDOW,
            &header("test.echo"),
        );
        t.open(&k, 3, stream::DEFAULT_WINDOW, b"{");
        let codes: Vec<u8> = frames(&mut rx)
            .into_iter()
            .map(|(p, f)| match f {
                Frame::StreamClose { code, .. } => {
                    assert_eq!(p, Priority::Control);
                    code
                }
                f => panic!("unexpected {f:?}"),
            })
            .collect();
        assert_eq!(codes, vec![close::REFUSED; 4]);
        assert!(t.is_empty());
    }

    #[tokio::test]
    async fn echo_credit_violations_and_cancel() {
        let (out, mut rx) = mpsc::unbounded_channel();
        let mut t = Table::new(out, 1);
        let k = kinds();
        t.open(&k, 1, stream::DEFAULT_WINDOW, &header("test.echo"));
        // The handler accepts as it starts.
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert!(matches!(
            frames(&mut rx)[..],
            [(
                Priority::Control,
                Frame::StreamCredit {
                    stream: 1,
                    grant: stream::DEFAULT_WINDOW
                }
            )]
        ));
        t.data(1, b"hello".to_vec());
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let got = frames(&mut rx);
        assert!(got.iter().any(|(p, f)| *p == Priority::Bulk
            && *f
                == Frame::StreamData {
                    stream: 1,
                    data: b"hello".to_vec()
                }));
        // Frames for unknown streams are ignored.
        t.data(9, b"x".to_vec());
        t.credit(9, 10);
        t.close(9, close::CANCEL);
        assert!(frames(&mut rx).is_empty());
        // Data beyond the granted window (the handler does not run between
        // these calls, so nothing is granted back) aborts with ERROR.
        for _ in 0..=stream::DEFAULT_WINDOW as usize / stream::MAX_DATA {
            t.data(1, vec![0; stream::MAX_DATA]);
        }
        let errs = frames(&mut rx);
        assert!(
            errs.iter().any(|(_, f)| matches!(
                f,
                Frame::StreamClose {
                    stream: 1,
                    code: close::ERROR,
                    ..
                }
            )),
            "{errs:?}"
        );
        assert!(t.is_empty());
        // A cancelled stream is forgotten; its handler is stopped.
        t.open(&k, 2, stream::DEFAULT_WINDOW, &header("test.echo"));
        t.close(2, close::CANCEL);
        assert!(t.is_empty());
    }

    #[tokio::test]
    async fn both_ends_finish() {
        let (out, mut rx) = mpsc::unbounded_channel();
        let mut t = Table::new(out, 1);
        t.open(&kinds(), 1, stream::DEFAULT_WINDOW, &header("test.echo"));
        t.close(1, close::END);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        assert!(frames(&mut rx).iter().any(|(p, f)| *p == Priority::Bulk
            && matches!(
                f,
                Frame::StreamClose {
                    stream: 1,
                    code: close::END,
                    ..
                }
            )));
        assert!(t.is_empty(), "both directions ended");
    }

    #[tokio::test]
    async fn a_kind_chooses_its_data_priority() {
        let (out, mut rx) = mpsc::unbounded_channel();
        let mut t = Table::new(out, 1);
        let k = kinds();
        t.open(&k, 1, stream::DEFAULT_WINDOW, &header("test.echo"));
        t.open(&k, 2, stream::DEFAULT_WINDOW, &header("test.lsp"));
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        frames(&mut rx);
        t.data(1, b"bulk".to_vec());
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        t.data(2, b"lsp".to_vec());
        t.close(2, close::END);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let got = frames(&mut rx);
        // Same frames as before; only the sender's queue priority differs.
        let mut queue = divider_proto::SendQueue::default();
        for (p, f) in &got {
            let want = match f {
                Frame::StreamData { stream: 1, .. } => Priority::Bulk,
                Frame::StreamData { stream: 2, .. } => Priority::Background,
                Frame::StreamClose {
                    stream: 2,
                    code: close::END,
                    ..
                } => Priority::Background,
                _ => *p,
            };
            assert_eq!(*p, want, "{f:?}");
            queue.push(*p, f.to_bytes().unwrap());
        }
        // The `lsp`-priority data overtakes the queued `Bulk` data.
        let first_data = std::iter::from_fn(|| queue.pop())
            .map(|b| Frame::decode(&b).unwrap().unwrap().0)
            .find(|f| matches!(f, Frame::StreamData { .. }))
            .unwrap();
        assert!(matches!(first_data, Frame::StreamData { stream: 2, .. }));
    }
}
