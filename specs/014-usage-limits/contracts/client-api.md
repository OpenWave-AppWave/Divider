# Contract: `divider-client` additions

Extends spec 003 `contracts/client-api.md` (status feed) and spec 011 `contracts/client-api.md`
(`Client::capabilities`). Types: data-model.md "Protocol" and "Client". Everything existing keeps
its signature except the `StatusEvent` enum (new variant; every in-repo `match` is updated).

```rust
pub use divider_proto::rpc::{AccountUsage, Billing, CostSource, LimitWindow, SessionUsage,
    Tokens, UsageChanged, UsageSnapshot, UsageSource};

#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct StatusOptions {
    /// Also deliver usage (only when the daemon negotiated `usage`; ignored otherwise).
    pub usage: bool,
}

impl Client {
    /// Like `subscribe_status`, with options. `subscribe_status()` = default options.
    pub async fn subscribe_status_with(&self, o: StatusOptions) -> Result<StatusFeed, Error>;
    /// One-shot usage of this host (`usage.get`). `Error::Rpc(USAGE_UNSUPPORTED)` without a
    /// request when the daemon did not negotiate `usage`.
    pub async fn usage(&self, refresh: bool) -> Result<UsageSnapshot, Error>;
}

pub enum StatusEvent {
    Snapshot(Vec<(u64, SessionStatus)>),
    Changed { session: u64, status: SessionStatus },
    Removed { session: u64 },
    /// Only on feeds opened with `usage: true` against a daemon with `usage`.
    Usage(UsageEvent),
}

pub enum UsageEvent {
    /// Replaces everything this host reported (also after every reconnect).
    Snapshot(UsageSnapshot),
    /// Replaces the listed records.
    Changed(UsageChanged),
}

/// Cross-host merge (pure, no I/O; research R12).
#[derive(Default)]
pub struct UsageBoard { /* data-model.md UsageBoard */ }

impl UsageBoard {
    pub fn apply(&mut self, host: &str, event: &UsageEvent);
    pub fn remove_session(&mut self, host: &str, session: u64);
    pub fn forget(&mut self, host: &str);
    /// Accounts merged by key; each window from the freshest reading; never summed.
    /// Ordered by provider, then label.
    pub fn accounts(&self) -> Vec<MergedAccount>;
    pub fn session(&self, host: &str, session: u64) -> Option<&SessionUsage>;
}

pub struct MergedAccount {
    pub key: String, pub provider: String, pub label: String, pub plan: Option<String>,
    pub billing: Billing, pub windows: Vec<MergedWindow>, pub hosts: Vec<String>,
}
pub struct MergedWindow {
    pub window: LimitWindow, pub host: String, pub age_ms: u64, pub is_reset: bool,
    pub is_stale: bool,
}

/// Display helpers shared by desktop, TUI and CLI (data-model.md number formats).
pub mod usage_fmt {
    pub fn window_label(minutes: u32, scope: Option<&str>) -> String;   // "5h", "wk fable"
    pub fn tokens(n: u64) -> String;                                     // "41k"
    pub fn dollars(usd: f64) -> String;                                  // "≈$1.20"
    pub fn cost_label(billing: Billing) -> &'static str;                 // "API price est." | "est."
    pub fn reset_in(now_ms: u64, resets_ms: u64) -> String;              // "1h14m", "Thu 09:00"
}
```

## Behaviour

- A feed opened with `usage: true` re-subscribes with `usage: true` after every reconnect; the
  first usage event after a (re)subscribe is always `Usage(Snapshot)`, right after the status
  `Snapshot`.
- A daemon change after reconnect (restart, handover with a new lineage) shows up as a new
  `Usage(Snapshot)`; the board replaces that host's records.
- `UsageBoard` freshness: per window identity `(minutes, scope)`, the record with the greatest
  `observed_ms`; equal → the host that `apply`'d first keeps it. `merge: host` accounts never meet
  another host's (their key differs).
- Ages: `age_ms = host.now_ms + received_at.elapsed() − observed_ms` (saturating).
- Tests (pure): merge of two hosts with the same key and different windows, freshest-wins per
  window, no sum, reset/stale flags, snapshot replacing a host, removal on `status.removed`,
  formatters.
