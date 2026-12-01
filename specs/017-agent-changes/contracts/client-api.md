# Contract: `divider-client` additions (`changes.rs`)

Extends specs 002/009/015 client contracts; uses 009's `Client::open_stream` and the capability
set from `hello`. Types from `divider_proto::changes`.

```rust
impl Client {
    /// `changes` and `streams` both negotiated.
    pub fn has_changes(&self) -> bool;

    /// All methods fail with `Error::Rpc(CHANGES_UNSUPPORTED)` without sending when
    /// `has_changes()` is false.
    pub async fn changes_list(&self, root: &str, scope: &Scope) -> Result<ListResult, Error>;
    pub async fn changes_turns(&self, root: &str) -> Result<TurnsResult, Error>;

    /// Opens a `changes.diff` stream, reads the header line and `patch_len` bytes
    /// (≤ 4 MiB), returns both. Cancelling the future cancels the stream.
    pub async fn changes_diff(&self, root: &str, scope: &Scope, path: &str,
                              old_path: Option<&str>) -> Result<FileDiff, Error>;

    pub async fn changes_restore(&self, params: RestoreParams) -> Result<RestoreResult, Error>;

    /// Adds `root` to this client's watch list (kept across reconnects) and sends
    /// `changes.watch`; returns the normalised root.
    pub async fn changes_watch(&self, root: &str) -> Result<String, Error>;
    pub async fn changes_unwatch(&self, root: &str) -> Result<(), Error>;

    /// `changes.changed` notifications of this connection. After a reconnect the client re-sends
    /// `changes.watch` for every watched root and then delivers one synthetic
    /// `{root, list: true, turns: true}` per root.
    pub fn changes_events(&self) -> tokio::sync::broadcast::Receiver<ChangesChanged>;
}

pub struct FileDiff { pub header: DiffHeader, pub patch: String /* lossy UTF-8 */ }
```

Rules:

- `HANDOVER` (10) answers to `changes_list`, `changes_turns`, `changes_diff` are retried once
  after the reconnect, transparently; `changes_restore` is retried once too (the `expect`
  precondition makes a duplicate harmless: an already applied restore answers
  `CHANGES_CHANGED_SINCE`, which the caller shows as "already changed — refreshed").
- A stream that ends before `patch_len` bytes, or a header that does not parse →
  `Error::Protocol` (no retry).
- Errors keep `RpcError.data` (015) so callers read `current` / `reason` / `stderr`.

Tests: capability gate (no frame sent), diff stream framing (header split across StreamData
frames, exact `patch_len`, too-large header with no body), reconnect re-watch + synthetic event,
retry on `HANDOVER`.
