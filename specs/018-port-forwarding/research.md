# Research: Port Forwarding

Inputs: docs/research-m2.md Q5 (detection, forwarding details) and Q1 (VS Code's process / output
/ hybrid modes, the "20+ ports" complaints #10926 and #200795), docs/decisions.md round 9 #4,
ADR-001/002/020, spec 009 contracts (streams, protocol v2, handover, instances) and code
(`divider-core/src/streams.rs` `Opener`/`StreamIo`, `handover.rs` `Header`, `session.rs`
`pid`), spec 004 CLI conventions, spec 005 TUI contract, spec 007 (Windows job objects, process
table), spec 008 / DESIGN.md, spec 011 client connection states, spec 012 (first stream kind,
relay piping), gpui-kit 0.11 sources (`notification.rs`: `Notification::action`,
`autohide`). The owner is reachable only through the integrator: decisions are taken from round
9 and the research and repeated in "Decisions" at the end.

## R1 — Listener detection on Linux

**Decision**: read `/proc/net/tcp` and `/proc/net/tcp6` every 1 s while at least one connection
subscribes to ports (FR-001); keep lines with state `0A` (LISTEN); parse local address (IPv4 is a
little-endian 32-bit hex word; IPv6 four such words), port (hex), `uid` and `inode`. A scan
compares the inode set with the previous one: only new inodes go to attribution (R2). If a scan
takes longer than 50 ms, the interval doubles up to 5 s and returns to 1 s once scans are fast
again. No subscriber → no polling; `ports.list` without subscribers runs one scan on demand.

**Rationale**: research-m2 Q5 ("cheap"); the file holds every socket of the network namespace,
so 1,000 connections are ~150 KB per read, parsed in well under a millisecond [INFERENCE: measured
by the T012 bench]. Polling only for watchers keeps an idle daemon idle (principle VI).

**Alternatives**: netlink `sock_diag` with a LISTEN filter (kernel-side filtering, better with
100k connections; ~200 lines of raw netlink — later if the bench shows a need); eBPF/`inotify`
(not possible on procfs without root); the `listeners` crate on Linux (walks every `/proc/*/fd`
on every call — the expensive part we avoid).

**Changed at the 020 release gate (2026-12-06)**: the T031 bench measured the `/proc` read at
7.6 ms of kernel time per scan with 200 listeners and 1,000 local connections (1.18 % of a core,
over SC-003's 1 %). Scans now use netlink `sock_diag` with the LISTEN state filter (the kernel
walks only its listening table): 0.22 % of a core. `/proc/net/tcp{,6}` is the fallback when the
netlink socket fails (logged once).

## R2 — From listener to session

**Decision** (Linux; one module `ports/attribution`):
1. `uid` of the socket ≠ the daemon's uid → `foreign`, no process lookup (root, Docker's
   `docker-proxy`).
2. Own uid: walk `/proc/<pid>/fd/*` of the daemon user's processes, newest pids first, reading
   links `socket:[<inode>]`, until every new inode is found. Not found (exited, not permitted) →
   `foreign` with no pid.
3. pid → session, first match wins:
   - `getsid(pid)` equals the pid of a session's program (portable-pty makes every program a
     session leader with `setsid`);
   - a parent chain (`/proc/<pid>/stat` field 4, parsed after the last `)`) reaches a session
     program's pid;
   - `/proc/<pid>/environ` holds `DIVIDER_SESSION=<id>` and `DIVIDER_SOCKET=<path>`: the path of
     this daemon's endpoint (own or inherited at a handover) → that session if it still exists;
     the endpoint of a relayed instance (009 instances) → that relay's local id for the foreign id;
     anything else → `outside`. Only these two variables are read; the rest is discarded
     (FR-028).
   - else `outside`.
4. The process name is `/proc/<pid>/comm`.

**Rationale**: research-m2 Q5 proposed session id with a parent-chain fallback. Dev tools
regularly escape both (`nohup`, `setsid`, `docker compose` daemons, `npm` spawning detached
servers); the environment marker set by spec 004 (`DIVIDER_SESSION`, `DIVIDER_SOCKET`) survives
reparenting because children inherit it. Checking the socket path makes the marker unambiguous
with several daemons (009) and gives relayed Linux sessions their attribution for free.

**Alternatives**: a cgroup per session (`systemd-run --scope` per program: needs a user manager,
heavy, absent on macOS/Windows); ptrace/eBPF (root).

## R3 — macOS

**Decision**: the `listeners` crate 0.6.1 (MIT; on macOS it depends only on `byteorder`) as a
macOS-only dependency, called every 2 s while watched, giving (socket address, pid, process
name). The crate walks all processes (libproc), so new-vs-known is decided after the call; the
2 s interval and the same 50 ms back-off apply. pid → session: `getsid(pid)`, then the parent
chain via `proc_pidinfo(PROC_PIDTBSDINFO)` (`pbi_ppid`) from `libc`. The environment marker is not
read on macOS (it needs `KERN_PROCARGS2` parsing): daemonised processes are `outside`. Socket uid:
from `proc_pidinfo` `pbi_uid`; another uid → `foreign`.

**Rationale**: research-m2 Q5 named the crate; implementing `proc_pidfdinfo` socket decoding by
hand duplicates it. A macOS host is secondary (owner's laptop).

**Alternatives**: `lsof -nP -iTCP -sTCP:LISTEN` every 2 s (a process spawn per tick, ~50–100 ms
[unverified]); own libproc FFI (~150 lines of unsafe structs).

## R4 — Windows

**Decision**: `GetExtendedTcpTable(TCP_TABLE_OWNER_PID_LISTENER)` for `AF_INET` and `AF_INET6`
every 1 s while watched (one call each, owning pid included), via `windows-sys` (features
`Win32_NetworkManagement_IpHelper`, `Win32_Networking_WinSock` added; the crate is already a
`divider-core` dependency). pid → session: `IsProcessInJob(process, job)` against each session's
job object (spec 007 `session::terminator` keeps one per session, kill-on-close); then the
parent chain from the Toolhelp snapshot spec 007 already uses (an ancestor's creation time must
precede the child's, so reused pids do not match). Process name: `QueryFullProcessImageNameW`
file stem. A pid the daemon cannot open (other user, elevated, pid 4 / `http.sys`) → `foreign`.
Sessions of an older daemon shown through the 009 relay cannot be attributed (their jobs belong
to that daemon) → `outside`.

**Rationale**: native, cheap, and no new crate; the job object is exact for all descendants,
including those that leave the console.

**Alternatives**: `listeners` on Windows (pulls `windows` 0.62 as a second Windows API crate);
`netstat -ano` (process spawn).

## R5 — URLs in session output (hybrid)

**Decision**: every session's output passes through a small URL scanner beside the existing
status scanner (`status/scan.rs`): a state machine drops CSI, OSC and other escape sequences and
control bytes, collects printable text per line (cap 2 KiB; longer lines are cut), and on newline
(or the cap) searches the line for `http://` / `https://` (`memchr::memmem`). A match is accepted
when the host is `localhost`, `*.localhost`, `127.x.y.z`, `0.0.0.0`, `[::1]`, `[::]` or the
machine's host name (short or as `gethostname` returns it, case-insensitive), and an explicit
port 1–65535 follows; the URL ends at whitespace, quotes, `<>`, or a trailing `.,;:)` /`]`. The
scanner records `UrlHint {session, port, url, at_ms}` with `url` normalised to
`<scheme>://localhost:<port><path>` (query kept, fragment dropped, ≤ 512 bytes); newest per
(session, port), at most 16 per session (oldest dropped); hints of a removed session are dropped.

Effects (detection.md): a new hint triggers an immediate scan (when the poller runs), so the
port's state is known at once; a hint for a port with no listener creates an `announced` port
(eligible at once — VS Code hybrid "forwards from output immediately"), removed after 60 s without
a listener; a hint attributes a listener that has no session of its own (`attribution: url`);
the URL is shown and used by "Open". Clients forward announced ports silently and notify only
once a listener exists, so an agent quoting `http://localhost:8080` from documentation causes no
notification.

**Rationale**: Vite prints `http://localhost:\e[1m5173\e[22m/` (port in bold), so matching raw
bytes fails; stripping escapes in a streaming pass costs one table lookup per byte and needs no
regex crate. Scanning is always on (cheap) so hints exist when a client later subscribes.

**Alternatives**: scanning the daemon's terminal screen (wrapped lines, redraws, more work per
frame); `regex` crate (new dependency for one pattern).

## R6 — Noise control (who is forwarded automatically)

**Decision** (daemon computes eligibility; client applies its own limits):

| Port | `auto` | `reason` |
|---|---|---|
| URL-claimed (announced or listening) | true | — |
| listener attributed to a session, outside the ephemeral range, seen ≥ 2 s | true | — |
| same, seen < 2 s | false | `new` (becomes eligible on the scan after 2 s) |
| same, in the ephemeral range | false | `ephemeral` |
| own uid, no session | false | `outside` |
| other uid / not inspectable / no pid | false | `foreign` |

Ephemeral range: Linux `/proc/sys/net/ipv4/ip_local_port_range` (default 32768–60999), macOS
`sysctl net.inet.ip.portrange.first/last` (49152–65535), Windows 49152–65535 (the default dynamic
range; not queried). Client: at most 20 automatic forwards per host (FR-016), "stopped" marks
(FR-015), the desktop switch (FR-013), no notifications for the first snapshot (FR-014), one
notification for ports forwarded within 1 s on one host.

**Rationale**: agents run test suites that bind port 0 constantly — those land in the ephemeral
range; dev servers use fixed low ports (3000, 5173, 8000, 8080). VS Code's automatic mode switch
after 20 ports confused users (#10926, #200795): a fixed cap with a clear message replaces it.
Docker/root listeners stay visible (Ports view "Other listeners") because the owner may want them
by hand.

## R7 — Transport: stream kind `port.connect`

**Decision**: the client opens one 009 stream per accepted TCP connection: kind `port.connect`,
params `{port, address?}`, window 1 MiB (009 `MAX_WINDOW`). The daemon chooses targets (FR-009):
`address` if given and allowed; else the port's bound addresses from the current table (a
wildcard maps to the loopback of its family), then `127.0.0.1`, then `::1`, de-duplicated; each
connect has a 3 s budget in total. Success → `StreamCredit {grant: 1 MiB}` (acceptance); every
target failed → `REFUSED "nothing accepts connections on port <p> (tried 127.0.0.1, ::1)"`.
Bytes are copied both ways in ≤ 64 KiB chunks within credit; TCP FIN ↔ stream END (half-close
via `shutdown(Write)`); a reset or I/O error ↔ `ERROR "<io error>"`; CANCEL closes the socket.
At most 256 port streams per connection (`REFUSED "too many forwarded connections"`). Sockets
are close-on-exec (Rust default), so none leaks into a handed-over build.

**Rationale**: ADR-002 (forwarding inside the protocol); 009 already multiplexes, prioritises
(Bulk under terminals, SC-006) and flow-controls streams, so a stream per connection needs no
second multiplexer. 1 MiB windows give ~10 MB/s at 100 ms RTT for bundles; memory stays bounded
because each side reads from its socket only within credit.

**Alternatives**: `ssh -L`/`ssh -O forward` (a new SSH channel per port; ControlMaster
unavailable on Windows, ADR-002); one stream per forward carrying many connections (a second
framing layer). Arbitrary targets (SOCKS-like) are refused: forwarding is about the host's own
ports.

## R8 — The client's local listener

**Decision** (`divider-client` `ports/local.rs`, FR-010):
- Candidates: the host port; then `port+1 …` (privileged ports below 1024: `port+8000 …`, so
  80 → 8080, 443 → 8443), 100 candidates in total, skipping above 65535; then port 0 (any free).
- A candidate is accepted when (1) a wildcard probe bind on `0.0.0.0:<n>` and `[::]:<n>` succeeds
  and is released (so no other application owns the port on any address), then (2) binds on
  `127.0.0.1:<n>` and `[::1]:<n>` both succeed (`[::1]` failing with "address not available" =
  no IPv6 loopback → IPv4 alone). Probe and listeners use `socket2` with the platform's exclusive
  semantics: Linux `SO_REUSEADDR` (still refuses a port with a listener, tolerates TIME_WAIT left
  by our own previous forward), macOS no reuse option, Windows `SO_EXCLUSIVEADDRUSE`. [INFERENCE:
  on Windows and macOS a specific-address bind may otherwise succeed beside another program's
  wildcard listener and shadow it — the probe exists for that; verified on Linux by tests, on
  Windows by quickstart §2 row 7.]
- An explicit local port (`5173:9000`, Ports view "Forward a port…" with a local port) is tried
  alone; failure → `Error::Rpc(LOCAL_PORT_UNAVAILABLE)` (81) with the OS reason.
- Privileged local ports are not special-cased beyond the candidate start: Windows allows binding
  80 to normal users, Linux does not (the bind fails and the next candidate is tried).

**Rationale**: research-m2 Q5 (same port keeps `Host` headers and OAuth callbacks working);
binding both loopback families on one number avoids `localhost` reaching a different local
application through the other family. `socket2` is already in Cargo.lock (tokio), so adding it as
a direct dependency of `divider-client` adds no crate.

## R9 — Reconnects and handover

**Decision**:

| Thing | Dropped connection (client reconnects) | 009 handover |
|---|---|---|
| Client local listeners, local ports, manual forwards, stopped marks | Kept (the forwarder outlives connections) | Kept |
| TCP connections open through a forward | Closed (their streams fail `Disconnected`, 009) | Closed (A closes all connections; target sockets close with A's exec) |
| TCP connections accepted while down | Wait ≤ 10 s for `Connected`, then a stream; else closed; ≤ 64 waiting per forward | Same |
| Port feed | `PortFeed` re-subscribes; new snapshot reconciled (R10) | Same; snapshot from B |
| Daemon poller | — | Stops with A; B starts one on its first subscriber |
| Listener table (ports, attribution, first-seen, hints) | — | Moved in the handover state (`Header.ports`, optional) |
| URL scanner line buffers | — | Dropped (a URL split exactly across the handover is missed) |
| `port.connect` streams in progress | Cancelled | Cancelled at 009 step 7.2 |

**Rationale**: 009 streams do not survive reconnects, and a TCP stream cannot be resumed without
the far end's cooperation; keeping the listener and mapping is what the owner sees (the URL keeps
working after a reload). Moving the table keeps the 2-second age and attribution stable, so B's
first snapshot equals A's last and clients notify nothing (FR-019). An older A (no `ports`
field) means no client watched ports yet: B starts empty.

## R10 — Where the automatic policy lives

**Decision**: the daemon reports facts and eligibility (R6); `divider-client::ports::Forwarder`
(one per host connection, shared by the desktop and `divider forward --auto`) owns forwards and
applies the client rules: switch, cap, stopped marks, first-snapshot silence, grouping window.
Reconcile on every snapshot: start eligible ports not forwarded (notify unless this is the
forwarder's first snapshot or the switch was just turned on, and only once the port listens),
stop automatic forwards whose port is absent, keep manual ones. `changed` with eligibility
gained → start (notify when listening); `removed` → stop automatic. A forward never
stops because eligibility was lost (e.g. the session ended but the server still listens). The
owner key for stopped marks is `(port, pid, session)`.

**Rationale**: forwards are per client (each owns its own local ports); host-wide facts belong to
the daemon (principle I); one implementation serves desktop and CLI (principle III).

## R11 — Desktop surfaces

**Decision**:
- **Notification** (gpui-kit `Notification`, in-app, `.action(...)` button "Open", then
  `.autohide(true)` because `action` disables autohide): title `Port 5173 forwarded`, message
  `vite in claude-2 on vps · localhost:5173` (`localhost:5174 → 5173` when mapped); grouped:
  `3 ports forwarded on vps` with action "Show ports". Cap reached: `Automatic forwarding paused
  on vps: 20 ports are forwarded` with "Show ports". Clicking Open is the only path to
  `cx.open_url` besides the Ports view and header links (SC-002 test).
- **Ports view**: an overlay like spec 011's Hosts view (97 % glass, 680 px, gpui-kit dialog):
  per connected host, port rows (two lines), "Other listeners (n)" collapsed, "Forward a port…"
  field, automatic-forwarding switch. Opened from the palette ("Ports…"), the status line count,
  notification "Show ports" and a pane header's "+n".
- **Pane header**: up to two ghost link buttons `localhost:5173` for the session's forwarded
  ports, then `+n`.
- **Status line**: `· 3 ports` after the session summary when > 0 forwards exist.
- **Persistence**: `desktop.json` `ports_auto_forward` (default true); manual forwards per host
  in the host's layout store (005 `layout.get/set`, key `desktop-ports`), so they come back from
  any computer.

**Rationale**: matches the existing overlay pattern (palette, Hosts view) without a new dock card
kind; "status first" keeps the count visible; DESIGN.md: no colour, standard gpui-kit components.

**Alternatives**: a dock card "Ports" (new pane kind for a list the owner glances at); gpui-kit
`Sheet` side drawer (new surface type, no precedent in DESIGN.md).

## R12 — CLI and TUI

**Decision**: `divider ports [--all] [--host HOST]` (spec 004 host rule, JSON when piped);
`divider forward [--host HOST] [--auto] [PORT[:LOCAL]]...` in the foreground until Ctrl+C (exit
0), human lines only (it is interactive), errors per spec 004 (JSON error object when piped).
TUI: prefix + `P` opens a ports list (005 picker style); Enter opens the owning session, `y`
copies the URL via OSC 52, `Tab` shows/hides other listeners, a hint line names the
`divider forward` command; a right-side chip `n ports` (attributed, listening) opens it.

**Rationale**: research-m2 Q5 and the brief; `P` is free in the 005 key map (lowercase `p` is
"previous tab").

## R13 — This computer and WSL

**Decision**: a host whose address is `local` gets no listeners; ports are listed and notified as
elsewhere and opened at their own port. For `wsl:<distro>` hosts, before forwarding an eligible
port the forwarder tries `127.0.0.1:<port>` on this computer (300 ms): if it connects, the port is
marked `direct` (WSL's own localhost forwarding already serves it) and opened at its own port
without a forward. `divider forward --host local` → usage error.

**Rationale**: WSL 2 forwards `localhost` to Windows by default (NAT mode `localhostForwarding`,
mirrored mode); forwarding again would collide on the same port and push Divider's forward to
`port+1`, a confusing mapping.

## R14 — Security

- Client listeners bind loopback only; other users of the same computer can connect to a loopback
  port (same as `ssh -L`, VS Code) — recorded as a risk.
- The daemon dials only loopback or a current listener's own address (no pivot into the host's
  network).
- Environment reads are limited to two variables, never logged (vault secrets of spec 010 may sit
  in a process environment).
- No new endpoint: everything rides the authenticated SSH/IPC connection.

## Decisions

Taken while the owner is reachable only through the integrator (round 9 #4 and research-m2 Q5):

1. Automatic forwarding for session processes and URL claims; never for other users, processes
   outside sessions, ephemeral ports or listeners younger than 2 s (R6).
2. Never open the browser; notification with "Open" (R11).
3. Same local port, else next free (privileged +8000), probe for other programs, both loopback
   families on one number; exact local port on request (R8).
4. Forwards survive reconnect and handover; open TCP connections do not (R9).
5. Detection: Linux `/proc/net/tcp{,6}` at 1 s with environment-marker attribution; macOS
   `listeners` crate at 2 s; Windows `GetExtendedTcpTable` + job objects at 1 s; polling only while
   watched (R1–R4).
6. Stream kind `port.connect`, one stream per TCP connection, 1 MiB windows, loopback/listener
   targets only (R7).
7. Policy in `divider-client::ports::Forwarder` (desktop + CLI); cap 20 per host per client (R10).
8. Desktop: Ports overlay, pane header links, status line count, one switch; manual forwards in
   the host's layout store (R11).
9. CLI `divider ports`, `divider forward [--auto]`; TUI `^B P` list without forwarding (R12).
10. This computer: no forwarding; WSL: open directly when already reachable (R13).
11. Error codes: 80 `PORTS_UNSUPPORTED` (client-side), 81 `LOCAL_PORT_UNAVAILABLE` (client-side),
    82 `PORT_SCAN_FAILED`; 83–89 reserved. No new exit code (exit 1 / 2).
12. Capability `ports` (requires `streams`); protocol version unchanged; ADR-027.

## Decisions taken during implementation

Re-checked against the merged code of specs 009–017 before writing code (the owner is reachable
only through the integrator; conservative choices, each recorded here):

1. **Wire types live in `divider-proto/src/ports.rs`** (the 015–017 module convention); the
   capability, method names and error codes stay in `rpc.rs` with the others.
2. **Window**: 009's `stream::DEFAULT_WINDOW` is already 1 MiB (015 transfer work), and the
   daemon's stream table always accepts with it; `PORT_WINDOW` is that constant, nothing new.
3. **Layout key `desktop-ports`**: spec 005 keys are `[a-z0-9_-]{1,32}`; `desktop.ports` is not a
   valid key, so the dot became a hyphen in every artifact.
4. **Key proxies (010)** are `std::net::TcpListener`s inside the daemon process on
   `127.0.0.1:0`; after a 009 handover (exec in place) the pid is the same, so "sockets whose
   only owner is the daemon's pid" covers them on every platform. On Linux the daemon's own
   socket inodes come from `/proc/self/fd`.
5. **Endpoint marker**: sessions get `DIVIDER_SOCKET = paths.socket`; endpoints inherited at a
   handover and relayed instances are matched through `Paths::endpoint_of(instance)`.
6. **URL hints reach the ports table through the status `Hub`** (as usage events do since 014):
   the session owner thread hands each hint to `Hub::port_hint`, and `Hub::remove` drops a
   session's hints, so no new plumbing through `Spawn` is needed.
7. **Windows attribution**: the session job object moves from `Terminator` into an `Arc` shared
   with the session handle, so `IsProcessInJob` can be asked from the ports scanner; the
   Toolhelp parent chain (with creation-time check) stays as the fallback.
8. **Client feed**: `ports.*` notifications go to a broadcast channel in the client; a lagging
   receiver re-subscribes (a fresh snapshot replaces the missed changes) instead of growing an
   unbounded queue.
9. **Connection states (011)** are used as `Client::state()`; "waiting for vps" is
   `state != Connected`.
10. **A printed URL skips the 2 s wait, not the ephemeral exclusion**: a session's own listener
    whose port a session printed is eligible at once (the server says it is ready), but a
    listener in the system's ephemeral range stays `ephemeral` even with a URL — test servers
    bound to port 0 often print their URL too. A URL that claims another user's or an outside
    listener (`attribution: url`) is eligible, as R4 says.
11. **Unknown port on `port.connect` forces a fresh scan**: the table is rescanned when older
    than 1 s, and once more at once when the port is not in it (a server that started since the
    last scan, or Divider's own port, which is then refused), instead of refusing a just-started
    server.
12. **Desktop wiring**: the host watcher creates the host's `Forwarder` after its first
    connection (reading the switch from a process-wide flag set from `desktop.json`), restores
    `desktop-ports`, and relays events to the window; notification grouping, texts, view rows and
    the layout value live in `divider-desktop/src/ports.rs` (tested without GPUI). The Ports
    view's Delete key stops a forward only while the filter is empty (it edits the filter
    otherwise); its footer errors use the forwarder's message as is.
13. **TUI list layout**: the 72-column picker box is kept (spec 005); columns are port 7, mark 2,
    name 13, process 13, then URL or address and the note, so `http://localhost:5173/ ·
    announced` fits; the key hints stay in the hint bar like the other pickers.
