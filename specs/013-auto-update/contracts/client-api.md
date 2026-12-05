# Contract: `divider-client::update` and `divider-proto` additions

Shared by the desktop updater, `divider update` and the TUI check. Blocking API (callers run it
on a background thread / `spawn_blocking`); no async runtime needed. Types: data-model.md "Feed".

```rust
// divider-proto/src/version.rs
pub const VERSION: &str = /* option_env!("DIVIDER_VERSION") or CARGO_PKG_VERSION */;
pub fn cmp(a: &str, b: &str) -> Option<std::cmp::Ordering>;   // SemVer precedence
pub fn newer(candidate: &str, running: &str) -> bool;
pub fn running() -> String;   // VERSION; debug builds: DIVIDER_UPDATE_TEST_RUNNING overrides

// divider-proto/src/rpc.rs
pub mod capability { pub const RETIRE: &str = "retire"; }
pub mod method { pub const DAEMON_RETIRE: &str = "daemon.retire"; }
pub struct RetireResult { pub retired: bool, pub reason: Option<String> }

// divider-client/src/update/mod.rs
pub enum Channel { Stable, Preview }
pub enum Kind { Desktop, Host }
pub enum UpdateSource { Folder(PathBuf), FileUrl(PathBuf), Http(String) }
impl std::str::FromStr for UpdateSource { type Err = UpdateError; }   // BadSource

pub struct CheckRequest<'a> {
    pub source: &'a UpdateSource,
    pub channel: Channel,
    pub kind: Kind,
    pub platform: &'a str,          // bootstrap platform name of this machine
    pub running: &'a str,           // version::running()
    pub skip: &'a [String],         // ids from `failed` (desktop); empty for hosts
}
pub enum CheckOutcome { UpToDate { latest: String }, Skipped { version: String }, Available(Release) }
pub struct Release { pub manifest: Manifest, pub package: Package, pub id: String }

/// feed.md "Verification" steps 1–7.
pub fn check(req: &CheckRequest) -> Result<CheckOutcome, UpdateError>;

/// feed.md step 8: downloads every file of `release.package` into `staging` (created; resumable),
/// verifying each; `progress(done, total)` at most every 250 ms. Returns when all files are
/// complete; writes `staging/.complete` last.
pub fn download(release: &Release, staging: &Path, progress: &mut dyn FnMut(u64, u64))
    -> Result<(), UpdateError>;

/// Host install for `divider update` (cli.md step 4): download + verify into
/// `<home>/.divider/bin/.tmp.<pid>-update/`, rename to `bin/<release.id>/`. Returns the folder.
pub fn install_host(release: &Release, divider_home: &Path) -> Result<PathBuf, UpdateError>;

pub enum UpdateError {
    BadSource(String), Unreachable(String), Untrusted(UntrustedReason),
    NoPackage { platform: String, version: String }, Io(String),
}
impl std::fmt::Display for UpdateError;   // the texts shown in the panel / CLI
impl UpdateError { pub fn untrusted(&self) -> bool; }   // CLI exit 50
```

## Behaviour

- `check` never writes to disk except temp files for HTTP fetches (deleted before returning).
- `download` deletes a `.part` whose final check failed and returns `Untrusted(Checksum|Size)`;
  disk-full errors return `Io` with the "Not enough disk space…" text (desktop-install.md).
- Platform name: the bootstrap's `local_platform()` (made `pub` for this).
- Bootstrap id rule shared: `install_id(version, divider_bytes_sha256)` — one function used by
  `bootstrap.rs` and `update` so the host install id always equals the bootstrap's.
- `PROTOCOL_MISMATCH` mapping (FR-023): `Error::TooOld { host, version: Option<String> }` produced
  by `Client::connect` when the protocol-1 fallback also fails; `Display` = cli.md "Client too old".
