# Contract: `divider-client` and `divider-proto` additions

Everything in specs 002–014 client contracts is unchanged unless listed. Types: data-model.md.

## `divider-proto::history`

```rust
pub const MIN_QUERY_CHARS: usize = 3;
pub const MAX_QUERY_BYTES: usize = 256;
pub const DEFAULT_LIMIT: u32 = 100;
pub const MAX_LIMIT: u32 = 1000;
/// Case fold used by the daemon's verifier and every client's highlighter: per char, the
/// lowercase mapping when it is a single char, else the char itself.
pub fn fold(s: &str) -> String;
/// Byte ranges of every non-overlapping match of `query` in `text` under `fold`
/// (ranges refer to `text`, not to the folded copy); ≤ `max` ranges.
pub fn find(text: &str, query: &str, max: usize) -> Vec<(u32, u32)>;
pub struct SearchParams { .. }  pub struct SearchFilters { .. }
pub struct SourceInfo { .. }    pub struct Hit { .. }   pub struct SearchEnd { .. }
pub enum SearchLine { Source(SourceInfo), Hit(Hit), End(SearchEnd) }  // serde: {"source"|"hit"|"end": …}
pub struct HistoryState { .. }  pub struct ReadResult { .. }  pub struct LocateResult { .. }
pub struct SourceId(String);    // parse/format of `s:`/`t:` forms and `<id>#<pos>` refs
```

Constants in `rpc.rs`: `capability::HISTORY`, `method::{HISTORY_STATE, HISTORY_READ,
HISTORY_LOCATE, HISTORY_FORGET, SESSION_RECORD}`, `stream_kind::HISTORY_SEARCH =
"history.search"`, `code::{HISTORY_UNSUPPORTED = 90, QUERY_TOO_SHORT = 91, HISTORY_OFF = 92,
NO_SUCH_SOURCE = 93, LINE_GONE = 94}`. `CreateOptions.record:
Option<bool>`, `SessionInfo.record: bool` (`serde(default = "yes")`).

## `divider-client`

```rust
impl Client {
    /// Opens `history.search`; HISTORY_UNSUPPORTED without sending when `history`/`streams`
    /// were not negotiated; QUERY_TOO_SHORT checked locally first.
    pub async fn history_search(&self, params: SearchParams) -> Result<SearchStream, Error>;
    pub async fn history_state(&self) -> Result<HistoryState, Error>;
    pub async fn history_read(&self, source: &SourceId, from: u64, count: u32) -> Result<ReadResult, Error>;
    pub async fn history_locate(&self, session: &str, line: u64) -> Result<LocateResult, Error>;
    pub async fn history_forget(&self, target: ForgetTarget) -> Result<(SourceId, u64), Error>;
    pub async fn session_record(&self, session: &str, record: bool) -> Result<bool, Error>;
}
pub enum ForgetTarget { Session(String), Source(SourceId) }

pub struct SearchStream { /* wraps spec 009 Stream; NDJSON line splitter (≤ 64 KiB per line) */ }
impl SearchStream {
    /// Next parsed line; None after END. A malformed line → Err(Error::Protocol) and CANCEL.
    pub async fn next(&mut self) -> Option<Result<SearchLine, Error>>;
    pub fn cancel(self);   // CANCEL; also on Drop
}
```

`create_session_with(params, options)`: `options.record = Some(_)` is sent only to daemons with
`history` (otherwise dropped silently: an older daemon records nothing anyway).

### Fan-out (`divider_client::history::MultiSearch`)

Used by the desktop and by `divider search --all-hosts`; the TUI uses a single `SearchStream`.

```rust
pub struct HostTarget { pub label: String, pub client: Option<Client> }  // None = not connected
pub enum HostEvent {
    State(HostSearch),                 // data-model.md "HostSearch"
    Source(SourceInfo), Hit(Hit),      // in arrival order for that host
}
impl MultiSearch {
    pub fn start(hosts: Vec<HostTarget>, params: SearchParams) -> MultiSearch;
    pub async fn next(&mut self) -> Option<(String /*host label*/, HostEvent)>;
    pub fn cancel(self);               // cancels every host's stream; also on Drop
}
```

Rules:
- One task per host, all started at once; a host never waits for another.
- `client == None` → `State(NotConnected)` at once, no connection attempt (round 9 #5).
- `HISTORY_UNSUPPORTED` → `State(NoHistory)`; REFUSED → `State(Error{message})` with the
  daemon's text; `SearchEnd` → `State(Done | Indexing | Paused | Unavailable)` (Indexing/Paused/
  Unavailable carry the hit count too).
- Disconnect mid-search (`Error::Disconnected`): if the client reconnects within 30 s with the
  same `lineage()` (spec 009 handover), the search is re-run once for that host, hits already
  delivered are de-duplicated by `(source, pos, part)`; otherwise `State(Error{"disconnected"})`.
- Merging and ordering are the caller's (data-model.md "Result list").

### Jump helper (`divider_client::history::nearest_row`)

```rust
/// Row index (0 = top of history) of the row containing `needle` (fold match) closest to
/// `estimate`, searching ±`window` rows; None when absent.
pub fn nearest_row(rows: &[&str], estimate: usize, needle: &str, window: usize) -> Option<usize>;
```

Callers (desktop pane, TUI pane) pass their emulator's row texts around the estimate computed
from `LocateResult` (`estimate = total_rows − 1 − rows_from_end`; exact when the client's applied
output position equals `seq`, otherwise searched with `window = 200`). A long line (wrapped over
rows) is matched on the joined logical line; the first row of the logical line is returned.
