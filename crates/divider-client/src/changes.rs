//! Agent changes, client side (spec 017 contracts/client-api.md): typed
//! `changes.*` calls, the `changes.diff` stream reader, and
//! `changes.changed` with watch re-subscription after reconnects.

use std::sync::Arc;

pub use divider_proto::changes::{
    ChangeEntry, ChangeKind, ChangesChanged, DiffHeader, Group, HeadInfo, Hunk, ListResult,
    Namespace, Restorable, RestoreParams, RestoreResult, Scope, Side, ToKind, ToSide, Turn,
    TurnState, TurnsResult, reason, reason_words,
};
use divider_proto::changes::{
    DiffParams, ListParams, MAX_PATCH, RootParams, STREAM_CHANGES_DIFF, WatchResult,
};
use divider_proto::fs::parse_close_message;
use divider_proto::rpc::{capability, code, method};
use divider_proto::stream::close;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::link::Link;
use crate::{Client, Error, RpcError};

/// One file's diff: the header and the patch (lossy UTF-8 for display).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub header: DiffHeader,
    pub patch: String,
}

fn handover(e: &Error) -> bool {
    matches!(e, Error::Rpc(e) if e.code == code::HANDOVER)
}

/// A refused or failed stream as the daemon's error object.
fn stream_error(e: Error) -> Error {
    match e {
        Error::Stream { code: c, message } if c == close::REFUSED || c == close::ERROR => {
            let e = parse_close_message(&message);
            // A plain-text refusal (no JSON) is a git failure here.
            if e.code == code::FS_IO_ERROR && !message.starts_with('{') {
                return Error::Rpc(RpcError::new(code::CHANGES_GIT_FAILED, message));
            }
            Error::Rpc(e)
        }
        e => e,
    }
}

impl Client {
    /// `changes` and `streams` both negotiated.
    pub fn has_changes(&self) -> bool {
        let info = self.info();
        info.has(capability::CHANGES) && info.has(capability::STREAMS)
    }

    fn changes_unsupported(&self) -> Error {
        Error::Rpc(RpcError::new(
            code::CHANGES_UNSUPPORTED,
            "the host runs an older Divider without the changes view",
        ))
    }

    /// A `changes.*` call, sent again once after a `HANDOVER` answer.
    async fn changes_call<T: DeserializeOwned>(
        &self,
        name: &str,
        params: impl serde::Serialize + Clone,
    ) -> Result<T, Error> {
        if !self.has_changes() {
            return Err(self.changes_unsupported());
        }
        let link = self.shared.link()?;
        match link.call(name, params.clone()).await {
            Err(e) if handover(&e) => self.shared.next_link(&link).await?.call(name, params).await,
            r => r,
        }
    }

    pub async fn changes_list(&self, root: &str, scope: &Scope) -> Result<ListResult, Error> {
        let p = ListParams {
            root: root.into(),
            scope: scope.clone(),
        };
        self.changes_call(method::CHANGES_LIST, p).await
    }

    pub async fn changes_turns(&self, root: &str) -> Result<TurnsResult, Error> {
        let p = RootParams { root: root.into() };
        self.changes_call(method::CHANGES_TURNS, p).await
    }

    /// Reverts or undoes; retried once after a handover (the `expect`
    /// precondition makes a repeat harmless: it answers
    /// `CHANGES_CHANGED_SINCE`).
    pub async fn changes_restore(&self, params: RestoreParams) -> Result<RestoreResult, Error> {
        self.changes_call(method::CHANGES_RESTORE, params).await
    }

    /// Adds `root` to this client's watch list (kept across reconnects) and
    /// sends `changes.watch`; returns the normalised root.
    pub async fn changes_watch(&self, root: &str) -> Result<String, Error> {
        let p = RootParams { root: root.into() };
        let r: WatchResult = self.changes_call(method::CHANGES_WATCH, p).await?;
        self.shared
            .changes_watches
            .lock()
            .expect("changes watches")
            .insert(r.root.clone());
        Ok(r.root)
    }

    pub async fn changes_unwatch(&self, root: &str) -> Result<(), Error> {
        self.shared
            .changes_watches
            .lock()
            .expect("changes watches")
            .remove(root);
        let p = RootParams { root: root.into() };
        let _: Value = self.changes_call(method::CHANGES_UNWATCH, p).await?;
        Ok(())
    }

    /// `changes.changed` of this client. After a reconnect the watches are
    /// sent again and one `{root, list: true, turns: true}` per root
    /// follows.
    pub fn changes_events(&self) -> tokio::sync::broadcast::Receiver<ChangesChanged> {
        self.shared.changes_events.subscribe()
    }

    /// One file's diff over a `changes.diff` stream (dropping the future
    /// cancels it); retried once after a handover.
    pub async fn changes_diff(
        &self,
        root: &str,
        scope: &Scope,
        path: &str,
        old_path: Option<&str>,
    ) -> Result<FileDiff, Error> {
        if !self.has_changes() {
            return Err(self.changes_unsupported());
        }
        let params = DiffParams {
            root: root.into(),
            scope: scope.clone(),
            path: path.into(),
            old_path: old_path.map(str::to_owned),
        };
        let link = self.shared.link()?;
        match self.diff_on(&link, &params).await {
            Err(e) if handover(&e) || matches!(e, Error::Disconnected) => {
                let next = self.shared.next_link(&link).await.map_err(|_| e)?;
                self.diff_on(&next, &params).await
            }
            r => r,
        }
    }

    async fn diff_on(&self, link: &Arc<Link>, params: &DiffParams) -> Result<FileDiff, Error> {
        let mut s = crate::stream::open(
            &self.shared.streams,
            link.clone(),
            STREAM_CHANGES_DIFF,
            serde_json::to_value(params).expect("params serialize"),
        )?;
        s.finish();
        let mut buf: Vec<u8> = Vec::new();
        let mut header: Option<DiffHeader> = None;
        loop {
            if header.is_none()
                && let Some(i) = buf.iter().position(|b| *b == b'\n')
            {
                let h: DiffHeader = serde_json::from_slice(&buf[..i])
                    .map_err(|e| Error::Protocol(format!("bad diff header: {e}")))?;
                if h.patch_len as usize > MAX_PATCH {
                    return Err(Error::Protocol("diff larger than 4 MiB".into()));
                }
                buf.drain(..=i);
                header = Some(h);
            }
            if let Some(h) = &header
                && buf.len() as u64 > h.patch_len
            {
                return Err(Error::Protocol("more diff bytes than announced".into()));
            }
            match s.recv().await {
                Some(Ok(c)) => buf.extend_from_slice(&c),
                Some(Err(e)) => return Err(stream_error(e)),
                None => break,
            }
        }
        let Some(header) = header else {
            return Err(Error::Protocol(
                "the diff stream ended before its header".into(),
            ));
        };
        if buf.len() as u64 != header.patch_len {
            return Err(Error::Protocol(format!(
                "the diff stream ended after {} of {} bytes",
                buf.len(),
                header.patch_len
            )));
        }
        Ok(FileDiff {
            patch: String::from_utf8_lossy(&buf).into_owned(),
            header,
        })
    }
}

/// Re-sends the changes watches after a reconnect, then one synthetic
/// `changes.changed` per root.
pub(crate) async fn rewatch(shared: Arc<crate::Shared>, link: Arc<Link>) {
    let roots: Vec<String> = shared
        .changes_watches
        .lock()
        .expect("changes watches")
        .iter()
        .cloned()
        .collect();
    if roots.is_empty() {
        return;
    }
    let ok = shared
        .info
        .lock()
        .expect("info")
        .as_ref()
        .is_some_and(|i| i.has(capability::CHANGES) && i.has(capability::STREAMS));
    for root in roots {
        if ok {
            let _ = link
                .call::<Value>(method::CHANGES_WATCH, RootParams { root: root.clone() })
                .await;
        }
        let _ = shared.changes_events.send(ChangesChanged {
            root,
            list: true,
            turns: true,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use divider_proto::rpc::HelloResult;
    use divider_proto::{Frame, Message, rpc};
    use serde_json::json;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[derive(Default)]
    struct Seen {
        methods: Mutex<Vec<String>>,
        frames: AtomicUsize,
        connections: AtomicUsize,
    }

    /// A daemon on an in-memory stream: `hello` with `caps`, `changes.*`
    /// answers, and `changes.diff` streams sending `diff` in 7-byte frames.
    /// The first connection answers `changes.list` with `HANDOVER` and ends.
    fn fake(
        caps: &'static [&'static str],
        diff: Vec<u8>,
        seen: Arc<Seen>,
    ) -> tokio::io::DuplexStream {
        let (ours, mut theirs) = tokio::io::duplex(1 << 20);
        let conn = seen.connections.fetch_add(1, Ordering::SeqCst);
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let Ok(n) = theirs.read(&mut chunk).await else {
                    return;
                };
                if n == 0 {
                    return;
                }
                buf.extend_from_slice(&chunk[..n]);
                while let Ok(Some((frame, len))) = Frame::decode(&buf) {
                    buf.drain(..len);
                    seen.frames.fetch_add(1, Ordering::SeqCst);
                    let mut out: Vec<Vec<u8>> = Vec::new();
                    match frame {
                        Frame::Ping(t) => out.push(Frame::Pong(t).to_bytes().unwrap()),
                        Frame::Control(json) => {
                            let Ok(Message::Request { id, method, params }) =
                                Message::decode(&json)
                            else {
                                continue;
                            };
                            seen.methods.lock().unwrap().push(method.clone());
                            let result = match method.as_str() {
                                "hello" => Ok(json!(HelloResult {
                                    protocol: 2,
                                    daemon_version: "0.0.1".into(),
                                    instance: "0.0.1-0000000000000000".into(),
                                    pid: 1,
                                    lost_sessions: 0,
                                    other_daemons: Vec::new(),
                                    elevated: false,
                                    capabilities: caps.iter().map(|c| (*c).to_owned()).collect(),
                                    lineage: "x".into(),
                                })),
                                "changes.list" if conn == 0 => {
                                    Err(RpcError::new(code::HANDOVER, "handing over"))
                                }
                                "changes.list" => Ok(json!(ListResult {
                                    root: params["root"].as_str().unwrap().into(),
                                    head: HeadInfo::default(),
                                    scope: Scope::Head,
                                    entries: Vec::new(),
                                    total: 0,
                                    capped: false,
                                    to: ToSide {
                                        kind: ToKind::Work,
                                        at_ms: None
                                    },
                                    error: None,
                                })),
                                "changes.watch" => Ok(json!({"root": params["root"]})),
                                _ => Err(RpcError::new(code::METHOD_NOT_FOUND, "no")),
                            };
                            let reply =
                                rpc::control_frame(&Message::Response { id, result }).unwrap();
                            out.push(reply);
                            if method == "changes.list" && conn == 0 {
                                let _ = theirs.write_all(&out.concat()).await;
                                return;
                            }
                        }
                        Frame::StreamOpen { stream, .. } => {
                            out.push(
                                Frame::StreamCredit {
                                    stream,
                                    grant: 1 << 20,
                                }
                                .to_bytes()
                                .unwrap(),
                            );
                            for c in diff.chunks(7) {
                                out.push(
                                    Frame::StreamData {
                                        stream,
                                        data: c.to_vec(),
                                    }
                                    .to_bytes()
                                    .unwrap(),
                                );
                            }
                            out.push(
                                Frame::StreamClose {
                                    stream,
                                    code: close::END,
                                    message: Vec::new(),
                                }
                                .to_bytes()
                                .unwrap(),
                            );
                        }
                        _ => {}
                    }
                    for f in out {
                        if theirs.write_all(&f).await.is_err() {
                            return;
                        }
                    }
                }
            }
        });
        ours
    }

    fn diff_bytes(h: &DiffHeader, patch: &[u8]) -> Vec<u8> {
        let mut b = serde_json::to_vec(h).unwrap();
        b.push(b'\n');
        b.extend_from_slice(patch);
        b
    }

    async fn client(caps: &'static [&'static str], diff: Vec<u8>, seen: Arc<Seen>) -> Client {
        Client::connect_with(move || {
            let (d, s) = (diff.clone(), seen.clone());
            async move { Ok(fake(caps, d, s)) }
        })
        .await
        .unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn without_the_capability_nothing_is_sent() {
        let seen = Arc::new(Seen::default());
        let c = client(&["streams"], Vec::new(), seen.clone()).await;
        let before = seen.frames.load(Ordering::SeqCst);
        let r = c.changes_list("/r", &Scope::Head).await;
        assert!(matches!(r, Err(Error::Rpc(e)) if e.code == code::CHANGES_UNSUPPORTED));
        let r = c.changes_diff("/r", &Scope::Head, "a", None).await;
        assert!(matches!(r, Err(Error::Rpc(e)) if e.code == code::CHANGES_UNSUPPORTED));
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(seen.frames.load(Ordering::SeqCst), before);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_diff_header_split_across_frames_and_the_exact_patch() {
        let patch = b"diff --git a/x b/x\n@@ -1 +1 @@\n-a\n+b\n";
        let h = DiffHeader {
            path: "x".into(),
            patch_len: patch.len() as u64,
            ..DiffHeader::default()
        };
        let seen = Arc::new(Seen::default());
        let c = client(&["streams", "changes"], diff_bytes(&h, patch), seen).await;
        assert!(c.has_changes());
        let d = c.changes_diff("/r", &Scope::Head, "x", None).await.unwrap();
        assert_eq!(d.header, h);
        assert_eq!(d.patch.as_bytes(), patch);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_short_or_too_large_header_is_handled() {
        let h = DiffHeader {
            path: "x".into(),
            too_large: true,
            patch_len: 0,
            ..DiffHeader::default()
        };
        let seen = Arc::new(Seen::default());
        let c = client(&["streams", "changes"], diff_bytes(&h, b""), seen).await;
        let d = c.changes_diff("/r", &Scope::Head, "x", None).await.unwrap();
        assert!(d.header.too_large && d.patch.is_empty());
        let short = DiffHeader {
            patch_len: 100,
            ..h
        };
        let seen = Arc::new(Seen::default());
        let c = client(&["streams", "changes"], diff_bytes(&short, b"abc"), seen).await;
        let r = c.changes_diff("/r", &Scope::Head, "x", None).await;
        assert!(matches!(r, Err(Error::Protocol(_))), "{r:?}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn handover_is_retried_once_and_watches_come_back_with_a_synthetic_event() {
        let seen = Arc::new(Seen::default());
        let c = client(&["streams", "changes"], Vec::new(), seen.clone()).await;
        let mut events = c.changes_events();
        assert_eq!(c.changes_watch("/r").await.unwrap(), "/r");
        // The first connection answers HANDOVER and ends; the call goes
        // to the next one.
        let l = c.changes_list("/r", &Scope::Head).await.unwrap();
        assert_eq!(l.root, "/r");
        let e = tokio::time::timeout(std::time::Duration::from_secs(10), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            e,
            ChangesChanged {
                root: "/r".into(),
                list: true,
                turns: true
            }
        );
        let methods = seen.methods.lock().unwrap().clone();
        assert_eq!(
            methods.iter().filter(|m| *m == "changes.watch").count(),
            2,
            "{methods:?}"
        );
    }
}
