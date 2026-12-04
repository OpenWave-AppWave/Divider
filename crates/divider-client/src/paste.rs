//! Screenshot and file paste (spec 012 contracts/client-api.md): upload a
//! file to the session's host over `paste.put`, then paste the text the
//! session's daemon chose for it, without Enter. Both restart once after a
//! reconnect to the same set of sessions (a handover).

use std::sync::Arc;

use divider_proto::rpc::{
    self, PASTE_FILE_MAX, PASTE_FILE_MIME, PASTE_IMAGE_MAX, PasteParams, PasteResult,
    SessionPasteParams, SessionPasteResult, capability, code, method,
};
use divider_proto::stream::{MAX_DATA, close};
use sha2::{Digest, Sha256};

use crate::link::Link;
use crate::{Client, Error, RpcError};

/// One file to paste.
#[derive(Debug, Clone, Copy)]
pub struct PasteUpload<'a> {
    /// Session id or name.
    pub session: &'a str,
    /// `image/png`, `image/jpeg`, `image/webp`, `image/gif` or
    /// `application/octet-stream` ([`sniff_mime`]).
    pub mime: &'a str,
    /// The original file name, for files.
    pub name: Option<&'a str>,
    pub bytes: &'a [u8],
}

/// A stored paste: its host path and the text to paste for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pasted {
    pub path: String,
    pub text: String,
}

/// The MIME type of content starting with `head`: an image kind from its
/// magic bytes, else `application/octet-stream`.
pub fn sniff_mime(head: &[u8]) -> &'static str {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if head.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        "image/gif"
    } else if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        "image/webp"
    } else {
        PASTE_FILE_MIME
    }
}

/// The size limit for `mime`: 20 MiB for images, 100 MiB otherwise.
pub fn paste_limit(mime: &str) -> u64 {
    if mime.starts_with("image/") {
        PASTE_IMAGE_MAX
    } else {
        PASTE_FILE_MAX
    }
}

/// `"<label> is 34 MB; the limit is 20 MB"`, or `None` within the limit.
pub fn over_limit(label: &str, mime: &str, size: u64) -> Option<String> {
    let limit = paste_limit(mime);
    (size > limit).then(|| {
        format!(
            "{label} is {} MB; the limit is {} MB",
            size.div_ceil(1024 * 1024),
            limit >> 20
        )
    })
}

/// Errors after which the operation runs once more on the next link.
fn cut(e: &Error) -> bool {
    match e {
        Error::Disconnected => true,
        Error::Rpc(e) => e.code == code::HANDOVER,
        _ => false,
    }
}

impl Client {
    /// The daemon negotiated `paste` and `streams`.
    pub fn can_paste(&self) -> bool {
        let info = self.info();
        info.has(capability::PASTE) && info.has(capability::STREAMS)
    }

    fn paste_unsupported() -> Error {
        Error::Rpc(RpcError::new(
            code::PASTE_UNSUPPORTED,
            "the host runs an older Divider that cannot receive pastes",
        ))
    }

    /// Uploads one file over `paste.put`; `progress(sent, total)` runs after
    /// each chunk. Restarts once from byte 0 after a reconnect to the same
    /// lineage. Dropping the future cancels the upload.
    pub async fn paste_upload(
        &self,
        upload: PasteUpload<'_>,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<Pasted, Error> {
        let size = upload.bytes.len() as u64;
        let label = upload.name.unwrap_or("file");
        if let Some(message) = over_limit(label, upload.mime, size) {
            return Err(Error::Stream {
                code: close::REFUSED,
                message,
            });
        }
        let digest = Sha256::digest(upload.bytes);
        let sha256 = digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let params = PasteParams {
            session: upload.session.to_owned(),
            mime: upload.mime.to_owned(),
            size,
            sha256,
            name: upload.name.map(str::to_owned),
        };
        let link = self.shared.link()?;
        let lineage = self.lineage();
        match self
            .upload_once(&link, &params, upload.bytes, &mut progress)
            .await
        {
            Err(e) if cut(&e) => {
                let Ok(next) = self.shared.next_link(&link).await else {
                    return Err(e);
                };
                if self.lineage() != lineage {
                    return Err(e);
                }
                self.upload_once(&next, &params, upload.bytes, &mut progress)
                    .await
            }
            r => r,
        }
    }

    async fn upload_once(
        &self,
        link: &Arc<Link>,
        params: &PasteParams,
        bytes: &[u8],
        progress: &mut impl FnMut(u64, u64),
    ) -> Result<Pasted, Error> {
        if !self.can_paste() {
            return Err(Self::paste_unsupported());
        }
        let mut s = crate::stream::open(
            &self.shared.streams,
            link.clone(),
            rpc::STREAM_PASTE_PUT,
            serde_json::to_value(params).expect("params serialize"),
        )?;
        let total = bytes.len() as u64;
        let mut sent = 0;
        for chunk in bytes.chunks(MAX_DATA) {
            if let Err(e) = s.send(chunk).await {
                // A refusal or error from the daemon carries its message.
                return Err(match s.recv().await {
                    Some(Err(closed @ Error::Stream { .. })) => closed,
                    _ => e,
                });
            }
            sent += chunk.len() as u64;
            progress(sent, total);
        }
        s.finish();
        let mut reply = Vec::new();
        while let Some(chunk) = s.recv().await {
            reply.extend_from_slice(&chunk?);
        }
        let r: PasteResult = serde_json::from_slice(&reply)
            .map_err(|e| Error::Protocol(format!("bad paste result: {e}")))?;
        Ok(Pasted {
            path: r.path,
            text: r.text,
        })
    }

    /// `session.paste`: `text` into the session's prompt without Enter;
    /// sent once more after a reconnect to the same lineage.
    pub async fn paste_text(&self, session: &str, text: &str) -> Result<SessionPasteResult, Error> {
        if !self.can_paste() {
            return Err(Self::paste_unsupported());
        }
        let p = SessionPasteParams {
            session: session.into(),
            text: text.into(),
        };
        let link = self.shared.link()?;
        let lineage = self.lineage();
        match link.call(method::SESSION_PASTE, p.clone()).await {
            Err(e) if cut(&e) => {
                let Ok(next) = self.shared.next_link(&link).await else {
                    return Err(e);
                };
                if self.lineage() != lineage {
                    return Err(e);
                }
                next.call(method::SESSION_PASTE, p).await
            }
            r => r,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniff_and_limit_tables() {
        assert_eq!(sniff_mime(b"\x89PNG\r\n\x1a\nrest"), "image/png");
        assert_eq!(sniff_mime(b"\xff\xd8\xff\xe0"), "image/jpeg");
        assert_eq!(sniff_mime(b"GIF87a.."), "image/gif");
        assert_eq!(sniff_mime(b"GIF89a.."), "image/gif");
        assert_eq!(sniff_mime(b"RIFF\0\0\0\0WEBPVP8 "), "image/webp");
        assert_eq!(sniff_mime(b"RIFF\0\0\0\0WAVE"), PASTE_FILE_MIME);
        assert_eq!(sniff_mime(b"%PDF-1.7"), PASTE_FILE_MIME);
        assert_eq!(sniff_mime(b""), PASTE_FILE_MIME);
        assert_eq!(paste_limit("image/gif"), 20 << 20);
        assert_eq!(paste_limit(PASTE_FILE_MIME), 100 << 20);
        assert_eq!(over_limit("a.png", "image/png", 20 << 20), None);
        assert_eq!(
            over_limit("a.png", "image/png", 34 << 20).as_deref(),
            Some("a.png is 34 MB; the limit is 20 MB")
        );
        assert_eq!(
            over_limit("x.zip", PASTE_FILE_MIME, (100 << 20) + 1).as_deref(),
            Some("x.zip is 101 MB; the limit is 100 MB")
        );
    }
}
