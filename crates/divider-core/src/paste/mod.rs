//! Screenshot and file paste on the daemon (spec 012): the `paste.put`
//! stream kind stores an upload in the session's paste folder and answers
//! the text to paste; uploads for sessions of other daemons (spec 009
//! instances, spec 011 host links) are piped to the daemon that owns them.

pub mod store;
pub mod text;

use std::collections::HashSet;
use std::sync::{Arc, Weak};
use std::time::{Duration, SystemTime};

use divider_proto::rpc::{
    self, PASTE_FILE_MAX, PASTE_FILE_MIME, PASTE_IMAGE_MAX, PASTE_IMAGE_MIMES, PasteParams,
    PasteResult, SessionState,
};
use divider_proto::stream::close;
use serde_json::{Value, json};

use crate::log;
use crate::relay::Relay;
use crate::server::Daemon;
use crate::streams::{Opener, StreamIo};
use crate::upload::{ImageKind, Upload, UploadError, hex, parse_sha256};

/// Retention runs this often (deadlines are met within 10 minutes).
pub const SWEEP_EVERY: Duration = Duration::from_secs(600);

/// A checked `paste.put` request.
struct Request {
    params: PasteParams,
    sha: [u8; 32],
    kind: Option<ImageKind>,
}

/// Size in MB for messages, rounded up.
fn mb(bytes: u64) -> u64 {
    bytes.div_ceil(1024 * 1024)
}

/// The refusal checks that need no session (contracts/protocol.md order).
fn check(params: Value) -> Result<Request, String> {
    let bad = |d: &str| format!("bad paste request: {d}");
    let params: PasteParams = serde_json::from_value(params).map_err(|e| bad(&e.to_string()))?;
    let sha =
        parse_sha256(&params.sha256).ok_or_else(|| bad("sha256 is not 64 lowercase hex digits"))?;
    if params.name.as_ref().is_some_and(|n| n.len() > 255) {
        return Err(bad("name is longer than 255 bytes"));
    }
    let kind = ImageKind::from_mime(&params.mime);
    if kind.is_none() && params.mime != PASTE_FILE_MIME {
        return Err(bad(&format!(
            "unknown mime {:?} (want {} or {PASTE_FILE_MIME})",
            params.mime,
            PASTE_IMAGE_MIMES.join(", ")
        )));
    }
    let (what, max) = if kind.is_some() {
        ("image", PASTE_IMAGE_MAX)
    } else {
        ("file", PASTE_FILE_MAX)
    };
    if params.size == 0 || params.size > max {
        return Err(format!(
            "{what} is {} MB; the limit is {} MB",
            mb(params.size),
            max >> 20
        ));
    }
    Ok(Request { params, sha, kind })
}

/// The `paste.put` kind of `daemon`.
pub(crate) fn opener(daemon: Weak<Daemon>) -> Opener {
    Arc::new(move |params, io| {
        let daemon = daemon.clone();
        Box::pin(async move {
            if let Some(d) = daemon.upgrade() {
                put(d, params, io).await;
            }
        })
    })
}

async fn put(daemon: Arc<Daemon>, params: Value, io: StreamIo) {
    let req = match check(params) {
        Ok(r) => r,
        Err(msg) => {
            log!("paste: refused: {msg}");
            return io.refuse(&msg);
        }
    };
    let r = req.params.session.clone();
    let own = {
        let sessions = daemon.sessions.lock().expect("sessions");
        daemon
            .find(&sessions, &r)
            .ok()
            .map(|id| (id, sessions[&id].info()))
    };
    if let Some((id, info)) = own {
        if info.state == SessionState::Exited {
            return io.refuse(&format!("{} has ended", info.name));
        }
        return store(daemon, id, req, io).await;
    }
    let name = daemon
        .list()
        .into_iter()
        .find(|s| s.id.to_string() == r || s.name == r)
        .map_or_else(|| r.clone(), |s| s.name);
    if let Some((link, local)) = daemon.links.find(&r) {
        return match link
            .relay_for(local, crate::hostlink::FORWARD_DEADLINE)
            .await
        {
            Ok((relay, far)) => pipe(relay, far, &name, req, io).await,
            Err(e) => io.refuse(&e.message),
        };
    }
    if let Some((relay, far)) = daemon.foreign(&r) {
        return pipe(relay, far, &name, req, io).await;
    }
    io.refuse(&format!("no such session: {r}"));
}

/// Stores an upload for own session `id`.
async fn store(daemon: Arc<Daemon>, id: u64, req: Request, mut io: StreamIo) {
    let host = crate::vault::hostname();
    let store = &daemon.paste;
    let refuse = |io: StreamIo, msg: String| {
        log!("paste: session {id} refused: {msg}");
        io.refuse(&msg);
    };
    let dir = match store.prepare(id) {
        Ok(d) => d,
        Err(e) => return refuse(io, e.to_string()),
    };
    store.sweep(SystemTime::now(), &daemon.session_ids());
    let _reserved = match store.reserve(req.params.size) {
        Ok(r) => r,
        Err(e) => return refuse(io, e.to_string()),
    };
    let mut upload = match Upload::begin(
        &store.tmp_dir(),
        store.lineage(),
        &store.temps,
        req.params.size,
        req.sha,
        req.kind,
    ) {
        Ok(u) => u,
        Err(e) => return refuse(io, format!("cannot store the paste on {host}: {e}")),
    };
    io.accept();
    let fail = |mut io: StreamIo, e: UploadError| {
        let msg = match e {
            UploadError::Io(e) => format!("cannot store the paste on {host}: {e}"),
            e => e.to_string(),
        };
        log!("paste: session {id} failed: {msg}");
        io.abort(close::ERROR, &msg);
    };
    while let Some(chunk) = io.recv().await {
        if let Err(e) = upload.write(&chunk) {
            return fail(io, e);
        }
    }
    if io.is_aborted() {
        log!("paste: session {id} cancelled");
        return;
    }
    let name = store::file_name(
        SystemTime::now(),
        &hex(&req.sha),
        req.params.name.as_deref(),
        req.kind,
    );
    let dest = dir.join(name);
    // A concurrent sweep may have removed an emptied folder meanwhile.
    if let Err(e) = store::ensure_dir(&dir) {
        let msg = e.to_string();
        log!("paste: session {id} failed: {msg}");
        return io.abort(close::ERROR, &msg);
    }
    if let Err(e) = upload.commit(&dest) {
        return fail(io, e);
    }
    let agent = daemon
        .sessions
        .lock()
        .expect("sessions")
        .get(&id)
        .and_then(|s| s.info().status.agent);
    let path = dest.to_string_lossy().into_owned();
    let result = PasteResult {
        text: text::paste_text(&path, text::Host::this(), agent.as_deref()),
        path,
    };
    let data = serde_json::to_vec(&result).expect("result serializes");
    if io.send(&data).await.is_ok() {
        io.finish();
    }
    log!("paste: session {id} {} bytes stored", req.params.size);
}

/// Pipes an upload to the daemon that owns the session (`far` there).
async fn pipe(relay: Arc<Relay>, far: u64, name: &str, req: Request, mut io: StreamIo) {
    if !relay.has_paste() {
        return io.refuse(&format!(
            "{name} belongs to an older Divider ({}) that cannot receive pastes",
            relay.instance
        ));
    }
    let mut params = json!(req.params);
    params["session"] = json!(far.to_string());
    let mut out = relay.open_stream(rpc::STREAM_PASTE_PUT, params);
    if let Err((_, msg)) = out.accepted().await {
        return io.refuse(&msg);
    }
    io.accept();
    loop {
        let chunk = tokio::select! {
            c = io.recv() => c,
            r = out.recv() => {
                // The far side ended early (an error): pass it on.
                let (code, msg) = match r {
                    Some(Err(e)) => e,
                    _ => (close::ERROR, "the paste ended early".to_owned()),
                };
                return io.abort(code, &msg);
            }
        };
        let Some(chunk) = chunk else {
            break;
        };
        tokio::select! {
            r = out.send(&chunk) => {
                if let Err((code, msg)) = r {
                    return io.abort(code, &msg);
                }
            }
            () = io.closed() => return,
        }
    }
    if io.is_aborted() {
        return;
    }
    out.finish();
    loop {
        tokio::select! {
            r = out.recv() => match r {
                Some(Ok(data)) => {
                    if io.send(&data).await.is_err() {
                        return;
                    }
                }
                Some(Err((code, msg))) => return io.abort(code, &msg),
                None => break,
            },
            () = io.closed() => return,
        }
    }
    io.finish();
}

impl Daemon {
    /// Ids of this daemon's own sessions (for the "session ended" rule).
    pub(crate) fn session_ids(&self) -> HashSet<u64> {
        self.sessions
            .lock()
            .expect("sessions")
            .keys()
            .copied()
            .collect()
    }

    /// Retention at start (and after a handover) and every 10 minutes.
    pub(crate) async fn housekeeping(self: Arc<Self>) {
        self.paste.purge_own_temps();
        loop {
            let (daemon, ids) = (self.clone(), self.session_ids());
            let _ = tokio::task::spawn_blocking(move || {
                daemon.paste.sweep(SystemTime::now(), &ids);
            })
            .await;
            tokio::time::sleep(SWEEP_EVERY).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(mime: &str, size: u64) -> Value {
        json!({"session": "1", "mime": mime, "size": size, "sha256": "a".repeat(64)})
    }

    fn refused(v: Value) -> String {
        check(v).err().expect("refused")
    }

    #[test]
    fn request_checks_and_messages() {
        assert!(check(params("image/png", 1)).is_ok());
        assert!(check(params("application/octet-stream", PASTE_FILE_MAX)).is_ok());
        assert!(refused(json!({"session": "1"})).starts_with("bad paste request: "));
        let mut v = params("image/png", 1);
        v["sha256"] = json!("A".repeat(64));
        assert_eq!(
            refused(v),
            "bad paste request: sha256 is not 64 lowercase hex digits"
        );
        let mut v = params("image/png", 1);
        v["name"] = json!("n".repeat(256));
        assert_eq!(
            refused(v),
            "bad paste request: name is longer than 255 bytes"
        );
        assert!(refused(params("image/svg+xml", 1)).starts_with("bad paste request: unknown mime"));
        assert_eq!(
            refused(params("image/png", 34 * 1024 * 1024)),
            "image is 34 MB; the limit is 20 MB"
        );
        assert_eq!(
            refused(params("image/gif", PASTE_IMAGE_MAX + 1)),
            "image is 21 MB; the limit is 20 MB"
        );
        assert_eq!(
            refused(params("application/octet-stream", PASTE_FILE_MAX + 1)),
            "file is 101 MB; the limit is 100 MB"
        );
        assert_eq!(
            refused(params("application/octet-stream", 0)),
            "file is 0 MB; the limit is 100 MB"
        );
    }
}
