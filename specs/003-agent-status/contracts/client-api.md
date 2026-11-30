# Contract: `divider-client` additions

Extends `specs/002-daemon-ssh-reattach/contracts/client-api.md`. Everything existing keeps its
signature; the additions:

```rust
pub use divider_proto::rpc::{AgentState, BlockedKind, CreateOptions, SessionStatus,
    StatusDetail, StatusRecord, StatusSource};

impl Client {
    /// Like create_session, with options (per-session hook switch).
    pub async fn create_session_with(&self, p: CreateParams, o: CreateOptions) -> Result<SessionInfo, Error>;
    /// Summary and records of one session.
    pub async fn session_status(&self, session: &str) -> Result<StatusDetail, Error>;
    /// Live status of every session: a Snapshot first, then changes in order.
    pub async fn subscribe_status(&self) -> Result<StatusFeed, Error>;
}

pub enum StatusEvent {
    /// Current status of every session (also after each reconnect); replaces what you had.
    Snapshot(Vec<(u64, SessionStatus)>),
    Changed { session: u64, status: SessionStatus },
    Removed { session: u64 },
}
impl StatusFeed { pub async fn next(&mut self) -> Option<StatusEvent>; } // None after close

impl Attachment {
    /// The owner is (not) looking at this session: marks `done` seen. Kept across reconnects.
    pub fn set_focused(&self, focused: bool);
}
```

`CreateOptions` is `#[non_exhaustive]` with `Default` (`hooks: true`); set fields on a default value.

- A feed's first event is always a `Snapshot`. After a reconnect every live feed gets a new
  `Snapshot` (the client re-subscribes by itself), then changes. A different daemon after reconnect
  (restart) shows up as a `Snapshot` without the old sessions.
- Dropping the last feed unsubscribes.
