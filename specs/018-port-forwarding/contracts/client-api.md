# Contract: `divider-client` additions

Extends specs 002/003/009 client contracts (and 011's `Client::capabilities()` when present;
otherwise `Client::info().capabilities`). Types: data-model.md "Client".

```rust
// ports/mod.rs
impl Client {
    /// `ports.list`. PORTS_UNSUPPORTED (80) without a request when `ports`/`streams` are not negotiated.
    pub async fn list_ports(&self, all: bool) -> Result<Vec<PortInfo>, Error>;
    /// `ports.subscribe`; the feed re-subscribes by itself after every reconnect (like StatusFeed).
    pub async fn subscribe_ports(&self) -> Result<PortFeed, Error>;
    /// Opens a `port.connect` stream (window 1 MiB). REFUSED → `Error::Stream { code: 3, message }`.
    pub async fn connect_port(&self, port: u16, address: Option<IpAddr>) -> Result<Stream, Error>;
}
pub enum PortEvent { Snapshot { ports: Vec<PortInfo>, error: Option<String> }, Changed(PortInfo), Removed(u16) }
pub struct PortFeed;                      // next() -> Option<PortEvent>; drop unsubscribes when last

// ports/local.rs
pub enum LocalPort { Same, Exact(u16) }
/// Binds loopback listeners per research R8; returns them and the chosen port.
pub fn bind_local(remote: u16, want: LocalPort) -> Result<LocalListeners, Error>;   // 81 on Exact failure

// ports/forward.rs
pub enum HostKind { Remote, Local, Wsl }
pub struct Forwarder;                     // cheap to clone (Arc inside)
impl Forwarder {
    pub fn new(client: Client, kind: HostKind, auto: bool) -> Forwarder;   // starts the feed task
    pub fn set_auto(&self, on: bool);
    pub async fn forward(&self, remote: u16, local: LocalPort) -> Result<Forward, Error>;  // Manual
    pub fn stop(&self, remote: u16);                                       // records a stopped mark for Auto
    pub fn forwards(&self) -> Vec<Forward>;
    pub fn ports(&self) -> Vec<PortInfo>;                                  // last known list
    pub fn subscribe(&self) -> broadcast::Receiver<ForwardEvent>;
    pub async fn close(&self);                                             // closes every listener
}
```

## Behaviour

- **Feed task**: `subscribe_ports`; `PORTS_UNSUPPORTED` → `ForwardEvent::Unsupported` and the
  task ends (manual `forward` also fails with 80). Other errors: retried when the client is
  `Connected` again.
- **Reconcile** on `Snapshot` (research R10): for each port with `auto` and not forwarded, not
  stopped, auto on, not paused → start an `Auto` forward with `notify = !first_snapshot`; each
  `Auto` forward whose port is absent → stop (`Gone`); `Manual` forwards untouched; stopped marks
  whose `(port, pid, session)` no longer matches a listed port are cleared. `first_snapshot`
  becomes false afterwards. `Changed` → same rule for one port. `Removed` → stop `Auto` (`Gone`)
  and clear its stopped mark.
- **Switch**: `set_auto(false)` stops new automatic forwards (existing ones stay);
  `set_auto(true)` reconsiders every eligible port at once with `notify = false` (the owner's own
  action; the result is visible in the Ports view).
- **Cap**: starting an `Auto` forward when 20 exist sets `paused` and emits `Paused` once; it is
  cleared (`Resumed`) when the count drops below 20, and eligible ports are then reconsidered.
- **Kinds**: `Local` → no listener; `Forward { local: None }` (open at `remote`). `Wsl` → before
  binding, `TcpStream::connect(127.0.0.1:remote)` with 300 ms timeout; success → `direct: true`,
  no listener. `Remote` → `bind_local`.
- **Accept loop** per forward: on each accepted socket, if the client state is `Connected` open
  `connect_port(remote, None)`; otherwise wait on `Client::state()` up to 10 s (≤ 64 waiting; the
  65th is closed at once), then open or close. A REFUSED stream closes the socket (the browser
  sees a closed connection). Pumps: socket → `Stream::send` (64 KiB reads), `Stream::recv` →
  socket; EOF → `finish()`; peer END → `shutdown(Write)`; errors → `cancel()` / close.
- **Disconnect**: open streams fail `Disconnected`; their sockets are closed; listeners stay.
- **Notify rule**: a `Started` event has `notify = true` only when the forward was started by the
  policy outside the first snapshot and outside `set_auto(true)`, and the port is `listening`. A
  forward started for an `announced` port gets `notify = false`; when that port later turns
  `listening` (a `Changed`), the forwarder emits `Started {notify: true}` once for it
  (`Forward::notified`). Grouping into one notification within 1 s is the UI's job (desktop.md);
  the CLI prints each line.
- **close()**: stops the feed, closes listeners and sockets; used at host removal and app exit.

## Tests

Against an in-process daemon (009 testkit) with a real TCP echo server: bind rules (same port
free; taken on v4 → next; taken on v6 only → next; probe sees a wildcard listener → next;
privileged start 80 → 8080 on Linux; Exact busy → 81); forward round trip with half-close; 100
parallel connections; reconnect (connection killed: listener kept, a connection made during the
outage succeeds after reconnect within 10 s, one made with no reconnect is closed after 10 s);
reconcile table (first snapshot silent, later new port notifies, removed stops Auto not Manual,
stopped mark survives `changed` of the same pid and clears on a new pid, cap 20 → Paused/Resumed);
`Local` kind binds nothing; `Wsl` direct detection with a local listener; `PORTS_UNSUPPORTED`
against a daemon without the capability.
