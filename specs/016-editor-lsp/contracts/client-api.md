# Contract: `divider-client` additions (`lsp.rs`)

Extends specs 002/009/011/015 client contracts; uses 009's `Client::open_stream` and 015's
`files.rs`. Types from `divider_proto::lsp`. The client library stays LSP-agnostic beyond framing,
ids and the Divider notifications: LSP params/results are `serde_json::Value` (the desktop converts
to `lsp-types`).

```rust
impl Client {
    /// `LSP_UNSUPPORTED` (100) without sending when `lsp`, `files` or `streams` is not negotiated.
    pub fn has_lsp(&self) -> bool;

    pub async fn lsp_resolve(&self, paths: &[String]) -> Result<Vec<Resolved>, Error>;
    pub async fn lsp_list(&self) -> Result<Vec<ServerInfo>, Error>;
    pub async fn lsp_stop(&self, which: StopTarget) -> Result<u32, Error>;   // Id(u32) | All
    pub async fn lsp_lines(&self, locations: &[(String, u32)]) -> Result<Vec<Option<String>>, Error>;

    /// Opens an `lsp` stream for (server, root). Refusals map to `Error::Rpc` with codes 71/75/77,
    /// 101, 102, 104, 105.
    pub async fn open_lsp(&self, server: &str, root: &str) -> Result<LspConn, Error>;
}

pub struct LspConn { /* stream, id counter, pending map, event sender */ }
impl LspConn {
    /// Sends a request and waits for its response. Dropping the future sends `$/cancelRequest`.
    /// LSP error responses → `LspError::Rpc {code, message, data}`; stream end → `Disconnected`.
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, LspError>;
    pub fn notify(&self, method: &str, params: Value) -> Result<(), LspError>;
    /// Answers a forwarded server request (`LspEvent::ApplyEdit`).
    pub fn respond(&self, id: Value, result: Result<Value, (i64, String)>) -> Result<(), LspError>;
    /// Events in arrival order; one receiver per conn.
    pub fn events(&mut self) -> mpsc::Receiver<LspEvent>;
    /// END (detach).
    pub fn close(self);
}

pub enum LspEvent {
    Status(Status),                  // $/divider/status
    DocumentTaken(String),           // uri
    Truncated(Option<String>),       // uri or whole server
    Diagnostics(Value),              // PublishDiagnosticsParams
    Progress(Value),                 // ProgressParams
    Message(Value),                  // ShowMessageParams
    DiagnosticRefresh,               // $/divider/diagnosticRefresh: pull open documents again
    ApplyEdit { id: Value, params: Value },
    Closed(Option<Error>),           // stream ended (None = END after `stopped`)
}

pub enum LspError { Rpc { code: i64, message: String, data: Option<Value> }, Disconnected }

pub mod encoding {
    pub enum Encoding { Utf8, Utf16, Utf32 }
    /// Column in `enc` units of the char index `col` in `line` (line text without its break).
    pub fn to_lsp(line: &str, col: usize, enc: Encoding) -> u32;
    /// Char index of the `enc` column `col` in `line`, clamped to the line's end (and to a char
    /// boundary for utf-8/utf-16 columns inside a character).
    pub fn from_lsp(line: &str, col: u32, enc: Encoding) -> usize;
}

pub use divider_proto::lsp::uri::{path_to_uri, uri_to_path};
```

## Change to 015's `files.rs`

`read_file(path, max)`: the cap on `max` rises from 16 MiB to 64 MiB (the large-file view). Files over
16 MiB come with 015's hash-less tag; the client still stops after the header when `size > max` or
`binary`. No protocol change.

## Behaviour

- Framing: JSON lines (contracts/lsp-stream.md), 16 MiB cap per incoming message (larger → stream
  cancelled, `Closed(Some(IO_ERROR "message too large"))`).
- Ids: integers from 1 per conn; responses matched by id; unknown ids ignored.
- `request` futures resolve with `Disconnected` when the stream or connection ends; nothing is
  retried by the library (the desktop re-opens and re-sends documents, its requests are interactive).
- `events()` is bounded (1,024); when full, `Diagnostics`/`Progress` for the same URI/token replace
  the queued one (latest wins) so a flood cannot block the reader; other events wait.
- No reconnect logic in `LspConn`: the desktop observes `Closed`/host reconnect and re-opens.

## Tests (in-process daemon + fake server)

Request/response and cancel on drop; events order; `ApplyEdit` → `respond` reaches the fake server;
oversize message handling; `encoding` tables (ASCII, `é`, CJK, emoji `😀` = 2 utf-16 units / 4 utf-8
bytes / 1 char, columns past line end, a utf-16 column in the middle of a surrogate pair → clamped to
the character start); `has_lsp` with each capability missing.
