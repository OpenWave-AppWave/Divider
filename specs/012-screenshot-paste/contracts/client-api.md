# Contract: `divider-client` additions

Extends specs 002/003/009/011 client contracts. Uses 009's `Client::open_stream` and 011's
`Client::capabilities()` / `Client::lineage()`.

```rust
// paste.rs
pub struct PasteUpload<'a> {
    pub session: &'a str,          // id or name
    pub mime: &'a str,             // contracts/protocol.md
    pub name: Option<&'a str>,     // original file name, for files
    pub bytes: &'a [u8],           // whole content (≤ 100 MiB, held by the caller)
}
pub struct Pasted { pub path: String, pub text: String }

impl Client {
    /// Uploads one file over `paste.put` and returns the stored path and the text to paste.
    /// `progress(sent, total)` runs after each chunk. Fails with `Error::Rpc(PASTE_UNSUPPORTED)`
    /// without sending when `paste`/`streams` were not negotiated; with 009's
    /// `Error::Stream { code, message }` for REFUSED (3) / ERROR (2), message as sent by the daemon.
    /// Restarts once after a reconnect (see below).
    pub async fn paste_upload(&self, upload: PasteUpload<'_>,
                              progress: impl FnMut(u64, u64)) -> Result<Pasted, Error>;
    /// `session.paste`; retried once after a reconnect (see below).
    pub async fn paste_text(&self, session: &str, text: &str) -> Result<SessionPasteResult, Error>;
}
/// MIME from content: PNG/JPEG/GIF/WebP magic → image kind, else `application/octet-stream`.
pub fn sniff_mime(head: &[u8]) -> &'static str;
/// Size limit for a MIME (20 MiB images, 100 MiB files).
pub fn paste_limit(mime: &str) -> u64;
```

## Behaviour

- `paste_upload` computes the SHA-256 first, checks `paste_limit` locally (error without a
  request), opens the stream, sends the bytes in 64 KiB chunks, calls `finish()`, reads until END
  and parses `PasteResult` (malformed → `Error::Protocol`). Dropping the future cancels the stream
  (CANCEL) — this is how the desktop's cancel works.
- Reconnect rule (both methods): on `Error::Disconnected` or `Error::Rpc(HANDOVER)`, wait for the
  supervisor to reconnect (≤ 30 s); if `lineage()` is unchanged, run the operation once more from
  the start (uploads from byte 0; the daemon removed the old temp file); otherwise return the
  original error. A second failure is returned as is.
- `paste_text` maps `EXITED`, `NO_SUCH_SESSION` and `HOST_UNREACHABLE` to their existing
  `Error::Rpc` codes.
- Unit tests: limit and sniff tables; against an in-process daemon: upload + result, refusal
  messages, cancel removes the temp file, reconnect restart (connection killed mid-upload) yields
  exactly one stored file and one paste.
