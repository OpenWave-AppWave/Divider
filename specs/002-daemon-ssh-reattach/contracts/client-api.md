# Contract: `divider-client` API (for the CLI and the desktop)

Crate `crates/divider-client`, async on tokio, no stdout/tty assumptions, compiles for Windows,
Linux and macOS. All methods are cancel-safe to drop. The desktop (spec 001) adds a byte-source
adapter over `Attachment` and does not need anything else from this crate.

## Setup in `main`

The client binary doubles as the `SSH_ASKPASS` helper. Any binary that connects (CLI or desktop)
calls this first thing in `main`:

```rust
if let Some(code) = divider_client::askpass_main() { std::process::exit(code); }
```

(It returns `None` unless the process was started by `ssh` as the askpass helper.)
The helper only uses the standard handles `ssh` passes (a socket to the client, the answer on
stdout), so a GUI-subsystem binary such as `divider-desktop.exe` works as the helper as well.
Alternatively set `ConnectOptions::askpass_program` to a `divider` binary.

## Connecting

```rust
pub struct ConnectOptions {
    pub host: String,                    // SSH config name or user@host
    pub ssh_program: PathBuf,            // default "ssh" (Windows: ssh.exe from PATH)
    pub ssh_args: Vec<OsString>,         // extra args before the host, e.g. ["-F", "cfg"]
    pub host_binaries: Option<PathBuf>,  // default: <client exe dir>/divider-hosts
    pub askpass_program: Option<PathBuf>,// default: the current executable
}
impl ConnectOptions { pub fn new(host: impl Into<String>) -> Self; }

pub enum PromptKind { HostKey, Password, Code, EnableLinger }
pub struct Prompt { pub kind: PromptKind, pub text: String }
impl Prompt { pub fn is_secret(&self) -> bool } // Password | Code: hide input
pub type Prompter = Arc<dyn Fn(Prompt) -> BoxFuture<'static, Option<String>> + Send + Sync>;

impl Client {
    pub async fn connect(opts: ConnectOptions, prompter: Prompter) -> Result<Client, Error>;
    #[cfg(unix)] pub async fn connect_unix(socket: &Path) -> Result<Client, Error>; // on-host / tests
    pub fn info(&self) -> HelloResult;                      // daemon of the current connection
    pub fn connect_report(&self) -> Option<ConnectReport>;  // platform, install id, transferred, keep-alive
    pub fn state(&self) -> watch::Receiver<ConnectionState>;
    pub async fn close(&self);                              // stop reconnecting, end ssh
}
pub enum ConnectionState { Connecting, Connected, Reconnecting { attempt: u32, error: String }, Disconnected { error: String } }
```

- `connect` returns after the first successful bootstrap + `hello`, or the first error
  (`Error::Ssh` with ssh's last stderr lines, `Error::Bootstrap`, `Error::UnsupportedPlatform`,
  `Error::NoHostBinary`, `Error::Rpc`).
- Prompts: the prompter is called for host-key confirmation (answer `yes`/`no` or a fingerprint),
  passwords/passphrases (cached in memory for the `Client`'s lifetime; asked again only if ssh
  rejects the cached one), other keyboard-interactive codes (never cached), and the keep-alive
  offer (`EnableLinger`, answer `yes`/`no`). `None` cancels.
- After a drop the client reconnects by itself (0.25 s → 5 s backoff, forever until `close`),
  re-attaches every open `Attachment` from its last position and reports progress on `state()`.

## Sessions

```rust
impl Client {
    pub async fn list_sessions(&self) -> Result<Vec<SessionInfo>, Error>;
    pub async fn create_session(&self, p: CreateParams) -> Result<SessionInfo, Error>;
    pub async fn rename_session(&self, session: &str, name: &str) -> Result<SessionInfo, Error>;
    pub async fn kill_session(&self, session: &str) -> Result<(), Error>;
    pub async fn detach_all(&self, session: &str) -> Result<(), Error>;
    pub async fn attach(&self, session: &str, cols: u16, rows: u16) -> Result<Attachment, Error>;
}
```

`SessionInfo`, `CreateParams` are the `divider-proto` types (rpc-methods.md).

## Attachment

```rust
pub enum AttachEvent {
    Snapshot { seq: u64, bytes: Vec<u8> }, // reset your terminal, feed bytes; output continues at seq
    Output { seq: u64, bytes: Vec<u8> },   // contiguous: seq == previous end
    Resized { cols: u16, rows: u16 },      // another client made the session this size
    Exited { exit_code: Option<u32> },     // program ended; attachment stays until dropped
    Detached,                              // detached by someone else or session killed; no more events
}
impl Attachment {
    pub fn session(&self) -> &SessionInfo;
    pub async fn next(&mut self) -> Option<AttachEvent>; // None after Detached / client closed
    pub fn send_input(&self, bytes: &[u8]);              // dropped while reconnecting
    pub fn resize(&self, cols: u16, rows: u16);
    pub async fn detach(self) -> Result<(), Error>;
}
```

- The first event is a `Snapshot` (VT bytes, protocol.md) unless the attachment resumed by replay.
  After a reconnect the stream continues with `Output` from the exact next byte, or with a new
  `Snapshot` when the daemon no longer holds that byte. Feeding events in order to one terminal
  emulator reproduces the session exactly.
- Consuming events through `next()` is what grants the daemon credit: an app that stops calling
  `next()` stops the flow for this attachment only, never the program.
