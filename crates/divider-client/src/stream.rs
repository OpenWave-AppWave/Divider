//! Byte streams, client side (spec 009 contracts/streams.md): the client
//! opens, the daemon accepts with its first credit or refuses; data waits
//! for credit and travels at `Bulk` priority unless the kind chooses another
//! (spec 016: `lsp` uses `Background`); streams end with the link.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use divider_proto::stream::{self, OpenHeader, RecvWindow, SendCredit, close};
use divider_proto::{Frame, Priority};
use serde_json::Value;
use tokio::sync::{Notify, mpsc};

use crate::Error;
use crate::link::Link;

enum Event {
    Data(Vec<u8>),
    End,
    Closed { code: u8, message: String },
}

struct Entry {
    tx: mpsc::UnboundedSender<Event>,
    credit: Mutex<SendCredit>,
    recv: Mutex<RecvWindow>,
    wake: Notify,
    /// Aborted (by either side) or the link ended.
    aborted: AtomicBool,
    ended_out: AtomicBool,
}

/// The streams of one client.
pub(crate) struct Streams {
    next: AtomicU32,
    map: Mutex<HashMap<u32, Arc<Entry>>>,
}

impl Default for Streams {
    fn default() -> Self {
        Streams {
            next: AtomicU32::new(1),
            map: Mutex::new(HashMap::new()),
        }
    }
}

impl Streams {
    /// A stream frame from the daemon.
    pub(crate) fn frame(&self, link: &Link, frame: Frame) {
        let mut map = self.map.lock().expect("streams");
        match frame {
            Frame::StreamOpen { stream, .. } => {
                // This client offers no stream kinds.
                link.send(
                    Priority::Control,
                    close_frame(stream, close::REFUSED, "the client offers no stream kinds"),
                );
            }
            Frame::StreamData { stream, data } => {
                let Some(e) = map.get(&stream) else {
                    return;
                };
                if e.recv.lock().expect("recv").received(data.len()).is_err()
                    || e.tx.send(Event::Data(data)).is_err()
                {
                    abort(e);
                    link.send(
                        Priority::Control,
                        close_frame(stream, close::ERROR, "credit exceeded"),
                    );
                    map.remove(&stream);
                }
            }
            Frame::StreamCredit { stream, grant } => {
                if let Some(e) = map.get(&stream) {
                    e.credit.lock().expect("credit").grant(grant);
                    e.wake.notify_waiters();
                }
            }
            Frame::StreamClose {
                stream,
                code,
                message,
            } => {
                let Some(e) = map.get(&stream) else {
                    return;
                };
                if code == close::END {
                    let _ = e.tx.send(Event::End);
                } else {
                    let message = String::from_utf8_lossy(&message).into_owned();
                    let _ = e.tx.send(Event::Closed { code, message });
                    abort(e);
                    map.remove(&stream);
                }
            }
            _ => {}
        }
    }

    /// The link ended: every stream fails.
    pub(crate) fn fail_all(&self) {
        for (_, e) in self.map.lock().expect("streams").drain() {
            abort(&e);
        }
    }

    fn forget(&self, id: u32) {
        self.map.lock().expect("streams").remove(&id);
    }
}

fn abort(e: &Entry) {
    e.aborted.store(true, Ordering::Release);
    e.wake.notify_waiters();
}

fn close_frame(stream: u32, code: u8, message: &str) -> Frame {
    Frame::StreamClose {
        stream,
        code,
        message: message.as_bytes().to_vec(),
    }
}

/// Sends `StreamOpen` for a new stream whose data travels at `Bulk`.
pub(crate) fn open(
    streams: &Arc<Streams>,
    link: Arc<Link>,
    kind: &str,
    params: Value,
) -> Result<Stream, Error> {
    open_at(streams, link, kind, params, Priority::Bulk)
}

/// Sends `StreamOpen` for a new stream whose data and END travel at
/// `priority` (local to this sender; the frames are the same).
pub(crate) fn open_at(
    streams: &Arc<Streams>,
    link: Arc<Link>,
    kind: &str,
    params: Value,
    priority: Priority,
) -> Result<Stream, Error> {
    let id = streams.next.fetch_add(1, Ordering::Relaxed);
    if id >= stream::DAEMON_IDS {
        return Err(Error::Protocol("stream ids exhausted".into()));
    }
    let header = serde_json::to_vec(&OpenHeader {
        kind: kind.to_owned(),
        params,
    })
    .expect("header serializes");
    let (tx, rx) = mpsc::unbounded_channel();
    let entry = Arc::new(Entry {
        tx,
        // The daemon's first credit is its acceptance.
        credit: Mutex::new(SendCredit::default()),
        recv: Mutex::new(RecvWindow::new(stream::DEFAULT_WINDOW)),
        wake: Notify::new(),
        aborted: AtomicBool::new(false),
        ended_out: AtomicBool::new(false),
    });
    streams
        .map
        .lock()
        .expect("streams")
        .insert(id, entry.clone());
    link.send(
        Priority::Control,
        Frame::StreamOpen {
            stream: id,
            window: stream::DEFAULT_WINDOW,
            header,
        },
    );
    Ok(Stream {
        id,
        link,
        entry,
        rx,
        streams: streams.clone(),
        ended_in: false,
        priority,
    })
}

/// One byte stream to the daemon.
pub struct Stream {
    id: u32,
    link: Arc<Link>,
    entry: Arc<Entry>,
    rx: mpsc::UnboundedReceiver<Event>,
    streams: Arc<Streams>,
    ended_in: bool,
    priority: Priority,
}

impl Stream {
    fn gone(&self) -> Error {
        if self.link.is_dead() {
            Error::Disconnected
        } else {
            Error::Protocol(format!("stream {} was closed", self.id))
        }
    }

    /// Sends `data` (in chunks of at most 64 KiB), waiting for credit.
    pub async fn send(&mut self, mut data: &[u8]) -> Result<(), Error> {
        while !data.is_empty() {
            let notified = self.entry.wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.entry.aborted.load(Ordering::Acquire)
                || self.entry.ended_out.load(Ordering::Acquire)
                || self.link.is_dead()
            {
                return Err(self.gone());
            }
            let n = self.entry.credit.lock().expect("credit").take(data.len());
            if n == 0 {
                tokio::select! {
                    () = &mut notified => {}
                    _ = self.link.closed() => {}
                }
                continue;
            }
            self.link.send(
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

    /// The next chunk; `None` after the daemon's END. A refusal, cancel or
    /// error from the daemon, or a lost link, is an error.
    pub async fn recv(&mut self) -> Option<Result<Vec<u8>, Error>> {
        if self.ended_in {
            return None;
        }
        let event = tokio::select! {
            e = self.rx.recv() => e,
            _ = self.link.closed() => None,
        };
        match event {
            Some(Event::Data(data)) => {
                if let Some(grant) = self.entry.recv.lock().expect("recv").consumed(data.len()) {
                    self.link.send(
                        Priority::Control,
                        Frame::StreamCredit {
                            stream: self.id,
                            grant,
                        },
                    );
                }
                Some(Ok(data))
            }
            Some(Event::End) => {
                self.ended_in = true;
                None
            }
            Some(Event::Closed { code, message }) => {
                self.ended_in = true;
                Some(Err(Error::Stream { code, message }))
            }
            None => {
                self.ended_in = true;
                Some(Err(Error::Disconnected))
            }
        }
    }

    /// Bytes `send` takes now without waiting for credit.
    pub fn credit(&self) -> usize {
        let n = self.entry.credit.lock().expect("credit").available();
        usize::try_from(n).unwrap_or(usize::MAX)
    }

    /// Resolves once there is credit, or the stream or link ended; owned,
    /// so it can be awaited beside `recv` (a full-duplex pump never blocks
    /// in `send` while the daemon waits for this side's credit).
    pub fn credit_ready(&self) -> impl Future<Output = ()> + Send + 'static {
        let (entry, link) = (self.entry.clone(), self.link.clone());
        async move {
            loop {
                let notified = entry.wake.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if entry.credit.lock().expect("credit").available() > 0
                    || entry.aborted.load(Ordering::Acquire)
                    || link.is_dead()
                {
                    return;
                }
                tokio::select! {
                    () = &mut notified => {}
                    _ = link.closed() => return,
                }
            }
        }
    }

    /// Ends this side's data (END); the daemon may still send.
    pub fn finish(&mut self) {
        if self.entry.ended_out.swap(true, Ordering::AcqRel)
            || self.entry.aborted.load(Ordering::Acquire)
        {
            return;
        }
        self.link
            .send(self.priority, close_frame(self.id, close::END, ""));
    }

    /// Aborts the whole stream (CANCEL).
    pub fn cancel(self) {
        drop(self);
    }
}

impl Drop for Stream {
    /// A stream dropped before both sides finished is cancelled.
    fn drop(&mut self) {
        let done = self.ended_in && self.entry.ended_out.load(Ordering::Acquire);
        if !done && !self.entry.aborted.swap(true, Ordering::AcqRel) {
            self.link
                .send(Priority::Control, close_frame(self.id, close::CANCEL, ""));
        }
        self.streams.forget(self.id);
    }
}
