# Feature Specification: Port Forwarding

**Feature Branch**: `018-port-forwarding`

**Created**: 2026-12-01

**Status**: Draft

**Input**: Integrator brief: "Spec 018 — port forwarding. Round 9 #4: auto-forward ports opened by
processes in Divider sessions and URLs printed in session output; notification with an 'Open'
button, never auto-opening the browser. Scope: daemon detection (Linux `/proc/net/tcp{,6}` poll
1–2 s, inode→pid for new ports only, pid→session via session id / parent chain; macOS/Windows via
the `listeners` crate or native APIs), hybrid URL scan, forwarding over 009 byte streams (daemon
dials 127.0.0.1 and ::1), client local listener with the same port or the next free one (show the
mapping), privileged ports, noise control (Docker/root listeners shown unattributed, not
auto-forwarded), a ports panel in the desktop (list, open, stop, copy URL, per-session
attribution), a TUI list, CLI `divider ports [--host]` and `divider forward`, forwards surviving
client reconnect and 009 handover. Error codes 80–89, ADR-027."

## Context

The owner replaces "VS Code Remote-SSH, then a terminal" with Divider (PRODUCT.md). Agents on a
VPS start dev servers (Vite, Next, `python -m http.server`, API servers) and print their URLs; today
the owner cannot open them from the Windows PC without a separate `ssh -L`. VS Code's ports panel
is one of the features Remote-SSH users rely on daily (docs/research-m2.md Q1, Q5). Owner decision,
round 9 item 4: forward automatically what processes in Divider sessions open and what URLs their
output prints; show a notification with "Open"; never open the browser on its own. ADR-002 already
fixed the transport: forwarding travels inside Divider's own protocol over the one SSH connection,
not through `ssh -L`. Spec 009 provides the byte streams and the session handover this feature
builds on.

## Clarifications

### Session 2026-12-01

The owner is reachable only through the integrator: answers come from docs/decisions.md (round 9
item 4, ADR-001, ADR-002, ADR-020), docs/research-m2.md Q5 and conservative defaults; each is
repeated in research.md "Decisions".

- Q: Which ports are forwarded automatically? → A: A port whose listening process belongs to a Divider session (the session's program or anything it started, helpers included), and a port named in a URL printed by a session (`http://localhost:5173/`). Not automatically: listeners of other users (root, Docker), of processes outside Divider sessions, listeners on the system's ephemeral port range (test servers) unless a session printed their URL, and listeners younger than 2 seconds.
- Q: Is the browser ever opened automatically? → A: Never. A notification offers "Open"; the Ports view and the pane header offer it too.
- Q: Which local port does a forward use? → A: The same number when it is free on this computer; otherwise the next free one (for ports below 1024, starting at the port + 8000, so 80 becomes 8080), and the mapping is shown wherever the port appears. An explicitly requested local port is used exactly or the forward fails.
- Q: Who can reach a forward on the owner's computer? → A: Only this computer: forwards listen on the loopback addresses (127.0.0.1 and ::1), never on the network.
- Q: What survives a dropped connection or a daemon update (009 handover)? → A: Every forward and its local port. Connections open at that moment are closed (browsers reconnect by themselves); new connections made while Divider reconnects wait up to 10 seconds and then go through.
- Q: Which clients forward? → A: The desktop (automatic and manual) and the CLI (`divider forward`, manual ports or `--auto`). The TUI lists ports and tells the owner how to forward them with the CLI; it does not forward.
- Q: What is remembered? → A: Automatic forwards are rebuilt from the host's list whenever a client connects; ports the owner forwarded by hand in the desktop are remembered on the host and restored; a port the owner stopped stays stopped while the same process keeps listening (for the life of that client).
- Q: How is noise kept down? → A: The rules above, at most 20 automatic forwards per host and client (further ports are listed, not forwarded, with one notification), notifications grouped when several ports appear within a second, and no notification for ports already open when a client connects.
- Q: Can automatic forwarding be turned off? → A: Yes, one desktop setting (on by default); the CLI forwards automatically only with `--auto`.
- Q: Ports on "This computer" and on WSL distros? → A: This computer needs no forwarding: its ports are listed and opened directly, with the same notifications. On a WSL host, a port already reachable on this computer through WSL's own localhost forwarding is opened directly instead of being forwarded again.
- Q: Sessions of another daemon shown through this one (009 relay) and sessions on other hosts (011)? → A: A port belongs to the host where its process listens. Linux sessions of an older daemon are attributed through their environment; on Windows they are shown unattributed until they end. Ports of sessions on another host are seen by connecting to that host, not through a host link.
- Q: Error codes? → A: 80–89 (80 ports unsupported by the daemon, 81 local port unavailable, 82 listener table unreadable; 83–89 reserved). No new CLI exit code.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - An agent starts a dev server and the owner opens it in one click (Priority: P1)

The owner's agent on the VPS runs `npm run dev`. Vite prints `Local: http://localhost:5173/`.
Within a second the desktop on the Windows PC shows a notification "Port 5173 forwarded — vite in
claude-2 on vps" with an "Open" button. Clicking it opens `http://localhost:5173/` in the default
browser, and the page loads from the VPS, hot reload included. Nothing opened by itself.

**Why this priority**: This is the feature (round 9 #4); without it the owner keeps VS Code or
`ssh -L` for web work.

**Independent Test**: With the desktop connected to a remote host, start a web server in a
Divider session; observe the notification, click "Open", load the page; check that no browser
was started before the click.

**Acceptance Scenarios**:

1. **Given** a desktop connected to a host, **When** a process in one of its sessions starts listening on a TCP port, **Then** within 3 seconds the port is forwarded to the same local port and a notification names the port, the process and the session, with an "Open" button.
2. **Given** the same, **When** the session prints a URL with a local address and an explicit port (`http://localhost:5173/app`, `http://127.0.0.1:8000`, `http://0.0.0.0:3000`, `http://[::1]:4000`, `http://<host name>:8080`), **Then** the port is forwarded within 1 second of the URL appearing, even before the listener is seen, and the notification appears as soon as something listens on it (at once when it already does).
3. **Given** a notification, **When** the owner clicks "Open", **Then** the browser opens `http://localhost:<local port><path from the printed URL>`; **When** the owner does nothing, **Then** no browser opens, ever.
4. **Given** a forwarded dev server using a WebSocket for hot reload, **When** the owner edits a file on the host, **Then** the page reloads through the forward.
5. **Given** a server listening only on `::1` (or only on `127.0.0.1`), **When** the owner opens the forward, **Then** the page loads (the host side tries both).
6. **Given** the local port is taken on the owner's computer, **When** the port is forwarded, **Then** the next free local port is used and the notification and every listing show `localhost:5174 → 5173`.
7. **Given** the process stops listening, **When** the next check runs, **Then** the automatic forward is removed and its local port closed.

---

### User Story 2 - Forwards survive reconnects and Divider updates (Priority: P1)

The owner's Wi-Fi drops for a minute, or Divider updates and the daemon hands its sessions to the
new build. The forwarded app keeps its local address: after the reconnect, reloading the page
works without touching anything.

**Why this priority**: The core promise — disconnecting or updating never loses work (principle
I, ADR-020) — must also hold for the owner's open apps; otherwise every drop means re-forwarding.

**Independent Test**: Forward a port, kill the SSH connection (or run a 009 handover), wait for
the reconnect, reload the page; check the forward's local port is unchanged and listed.

**Acceptance Scenarios**:

1. **Given** a forwarded port, **When** the connection to the host drops and comes back, **Then** the forward is still listed with the same local port, and a new request succeeds within 5 seconds after the connection is back.
2. **Given** a forwarded port, **When** the daemon hands over to a newer build (009), **Then** the same holds; the port keeps its attribution and no new notification appears for it.
3. **Given** a request made while the connection is down, **When** the connection returns within 10 seconds, **Then** the request goes through; **When** it does not, **Then** the request's connection is closed.
4. **Given** a connection that was open through the forward (a WebSocket, a download), **When** the connection to the host drops or a handover happens, **Then** it is closed cleanly (the browser sees a closed connection and reconnects by itself).
5. **Given** a port that stopped listening while the client was disconnected, **When** the client reconnects, **Then** its automatic forward is removed; ports that started listening meanwhile are forwarded and notified.

---

### User Story 3 - The owner sees and manages every port (Priority: P2)

The owner opens the Ports view: each forwarded port with its local address and mapping, the
session that opened it (status mark, agent or name), the process, and the URL the session
printed; buttons to open it, copy its URL, stop forwarding it, or forward a port by hand. Other
listeners on the host (databases, Docker, system services) are listed separately, not forwarded.
The pane of a session shows that session's forwarded ports as links.

**Why this priority**: Control and trust; needed when the automatic choice is wrong, but
Story 1 already delivers the main value.

**Independent Test**: With ports from two sessions and one Docker container, open the Ports
view; check attribution and grouping; open, copy, stop and manually forward; check the pane
header links.

**Acceptance Scenarios**:

1. **Given** forwarded ports from several sessions on several hosts, **When** the owner opens the Ports view, **Then** each port shows its local address (and remote port when different), session, process and printed URL, grouped by host.
2. **Given** a port row, **When** the owner chooses Open / Copy URL / Stop, **Then** the browser opens it / the URL is on the clipboard / the forward ends and its local port closes; the stopped port is not forwarded again automatically while the same process listens.
3. **Given** a listener not attributed to any session (owned by root, Docker, or a process outside Divider), **When** the owner looks at the Ports view, **Then** it appears under "Other listeners" with the reason it was not forwarded, and the owner can forward it by hand.
4. **Given** the owner forwards a port by hand (by number, optionally with a local port), **When** the desktop restarts, **Then** the manual forward is restored; it stays even while nothing listens on it.
5. **Given** a session with forwarded ports, **When** its pane is visible, **Then** its header shows them as links that open the browser.
6. **Given** the automatic-forwarding setting is off, **When** a session opens a port, **Then** the port is listed but not forwarded and no notification appears.

---

### User Story 4 - Noise stays out (Priority: P2)

On the owner's VPS run Docker containers, Postgres as root, an editor server and agents that run
test suites binding random ports all day. Only what Divider sessions start for the owner is
forwarded and notified.

**Why this priority**: VS Code's auto-forwarding becomes noise with many ports (research-m2 Q5,
risk 6); without rules the notifications become something the owner ignores.

**Independent Test**: On a host with a root-owned listener, a process started outside Divider,
a session running a test that binds port 0 for a moment, and a session dev server: only the dev
server is forwarded and notified.

**Acceptance Scenarios**:

1. **Given** a listener owned by another user (root, Docker's proxy), **When** it is detected, **Then** it is listed without a session and not forwarded, unless a session printed a URL naming its port (then it is attributed to that session and forwarded).
2. **Given** a listener of the owner's own process started outside Divider, **When** it is detected, **Then** it is listed without a session and not forwarded.
3. **Given** a session process listening on a port in the system's ephemeral range, or for less than 2 seconds, **When** it is detected, **Then** it is not forwarded automatically.
4. **Given** more than 20 automatic forwards on one host for one client, **When** another port qualifies, **Then** it is listed but not forwarded, and one notification says automatic forwarding paused for that host.
5. **Given** a client connecting to a host where 5 ports are already open, **When** it forwards them, **Then** it shows no notification for them (they appear in the Ports view and status line).
6. **Given** three ports appearing within one second, **When** they are forwarded, **Then** one notification lists them with "Show ports".

---

### User Story 5 - Ports from the command line (Priority: P3)

The owner uses the TUI over SSH from a laptop. `divider ports --host vps` lists the host's ports;
`divider forward --host vps 5173` on the laptop forwards one until Ctrl+C; `divider forward
--host vps --auto` forwards whatever the sessions open, as the desktop would.

**Why this priority**: Covers the TUI and laptop workflow (ADR-005) and gives agents and scripts
a way to see ports; the desktop covers the primary workflow.

**Independent Test**: Run each command against a remote host with a session dev server; check
the listing (human and JSON), the forward, Ctrl+C, and `--auto`.

**Acceptance Scenarios**:

1. **Given** a host with session ports and other listeners, **When** the owner runs `divider ports --host H`, **Then** session ports are listed (port, session, process, address, URL); `--all` adds the other listeners with the reason; piped output is JSON.
2. **Given** `divider forward --host H 5173`, **When** it runs, **Then** it prints `forwarding localhost:5173 → H:5173` (or the mapping when the port is taken) and forwards until Ctrl+C, surviving reconnects.
3. **Given** `divider forward --host H 5173:9000` with local 9000 taken, **When** it runs, **Then** it fails with exit 1 and a message naming the local port.
4. **Given** `divider forward --host H --auto`, **When** sessions open and close ports, **Then** each forward and removal is printed as it happens.
5. **Given** a daemon without port support, **When** either command runs, **Then** it fails with exit 1: "<host> runs an older Divider that cannot list or forward ports".

---

### User Story 6 - Ports in the TUI (Priority: P3)

In the TUI, the owner opens a ports list with a key, sees each port with its session, jumps to
the session that opened it, or copies its URL, and is reminded how to forward it from their
computer.

**Why this priority**: Parity of information on the server and phone workflow; forwarding itself
happens in the desktop or CLI.

**Independent Test**: In the TUI with session ports, open the list, check rows, jump to a
session, copy a URL.

**Acceptance Scenarios**:

1. **Given** the TUI on a host with session ports, **When** the owner presses the ports key, **Then** a list shows each port with the session's status mark and name, the process and the URL; other listeners follow under a header when toggled.
2. **Given** a row, **When** the owner presses Enter, **Then** the TUI opens the owning session (as the goto picker does); **When** the owner presses `y`, **Then** the URL is copied.
3. **Given** the list, **When** it is open, **Then** a line reads `Forward from your computer: divider forward --host <host> <port>`.

### Edge Cases

- **Same port on several addresses or by several processes** (`0.0.0.0:3000` and `[::]:3000`; a
  root listener on `172.17.0.1:8080` beside a session's `127.0.0.1:8080`): one entry per port;
  the session's process is preferred for attribution; all addresses are listed.
- **URL printed for a port that never listens** (a remote service, a typo, an agent quoting
  documentation): shown as "announced" for 60 seconds and forwarded meanwhile (connections are
  refused cleanly), with no notification, then removed.
- **URL with escape codes in the middle** (Vite colours the port number): recognised.
- **URL without an explicit port** (`http://localhost/`): ignored.
- **Process daemonises** (double fork, `setsid`, reparented to init): attributed through its
  inherited Divider session marker; if that is gone, unattributed.
- **Session ends while its server keeps running**: the port loses its session; an existing
  forward stays until the listener goes away or the owner stops it.
- **Port reused by a different process**: treated as a new listener (a stopped port may be
  forwarded again).
- **Remote privileged port** (80 by root nginx): unattributed; a manual forward uses local 80 when
  the owner's OS allows it and it is free, else 8080 onward.
- **Local port free on IPv4 but taken on IPv6 loopback** (or the reverse): not used, because the
  browser may resolve `localhost` to the other application; the next port is tried.
- **IPv6 unavailable on the owner's computer**: IPv4 loopback alone is used.
- **More than 256 simultaneous connections through one host connection**: further connections
  are closed at once (logged); existing ones continue.
- **Host listener table unreadable** (`/proc` mounted with `hidepid`, API failure): the Ports view
  says "Ports on <host> cannot be listed: <reason>"; URL detection and manual forwards still work.
- **Client of a newer build talks to a daemon without port support**: nothing is forwarded; the
  Ports view says "<host> runs an older Divider that cannot list or forward ports".
- **Two clients** (desktop on the PC, CLI on the laptop) forward the same host port: independent;
  each uses its own computer's local port.
- **The host is this computer**: no local listener is opened; Open goes straight to the port.
- **WSL host with localhost forwarding**: a port already reachable locally is marked "reachable
  directly" and opened without a forward.

## Requirements *(mandatory)*

### Functional Requirements

**Detection (daemon)**

- **FR-001**: The daemon MUST detect TCP listening sockets on its host (IPv4 and IPv6) on Linux, macOS and Windows, checking every 1–2 seconds while at least one client watches ports (backing off to at most 5 seconds only when a check itself becomes slow), and not at all while none does.
- **FR-002**: The daemon MUST attribute each listener to the Divider session whose program started the listening process (directly or through descendants, helpers included), including processes that left the session's process group but kept its environment; it MUST do the costly process lookup only for listeners not seen before.
- **FR-003**: Listeners of other users, of processes the daemon may not inspect, and of the owner's processes outside Divider sessions MUST be listed without a session and with the reason. Sockets of the daemon itself (such as spec 010's per-session key proxies) MUST NOT be listed or forwarded.
- **FR-004**: The daemon MUST recognise URLs printed in a session's output whose host is local (`localhost`, `*.localhost`, `127.0.0.0/8`, `0.0.0.0`, `[::1]`, `[::]`, the machine's host name) and whose port is explicit, ignoring terminal escape sequences inside the URL, and MUST record the URL (scheme, port, path) for the session.
- **FR-005**: A recognised URL MUST make its port appear at once (the daemon checks listeners immediately), attributed to the printing session, before a listener is seen; an announced port without a listener MUST disappear after 60 seconds; a URL claim MUST attribute a listener that has no session of its own.
- **FR-006**: The daemon MUST mark each port as eligible for automatic forwarding or give the reason it is not: another user or uninspectable (`foreign`), outside sessions (`outside`), in the ephemeral port range without a URL claim (`ephemeral`), listening for under 2 seconds without a URL claim (`new`).
- **FR-007**: The daemon MUST report the port list on request and as a live feed (full list, then changes and removals) to watching clients.

**Forwarding**

- **FR-008**: A forwarded connection MUST travel over the existing connection to the daemon (no additional SSH connection), one byte stream per TCP connection, at the lowest priority below terminal output, with both directions and half-close preserved.
- **FR-009**: The daemon MUST connect only to loopback addresses or to an address a current listener of that port is bound to, trying the listener's own addresses first, then 127.0.0.1, then ::1, and MUST refuse other targets.
- **FR-010**: The client MUST listen only on loopback (127.0.0.1 and, when available, ::1) using the same port number on both; the same number as the host port when free, otherwise the next free one (privileged ports below 1024 continue at port + 8000), up to 100 candidates, then any free port; an explicitly requested local port MUST be used exactly or fail with code 81.
- **FR-011**: Every listing and notification MUST show the local address and, when it differs, the host port (`localhost:5174 → 5173`).
- **FR-012**: The client MUST never open a browser without the owner's explicit action.

**Automatic forwarding policy (client)**

- **FR-013**: The desktop MUST automatically forward eligible ports while the setting is on (default on) and stop automatic forwards when their port disappears.
- **FR-014**: The client MUST NOT notify for ports already present when it first connects to a host, for ports forwarded because the owner turned automatic forwarding on, or for announced ports nothing listens on; it MUST notify once for each other newly forwarded port when it is listening, grouping ports notified within one second on one host into one notification.
- **FR-015**: A port the owner stopped MUST NOT be forwarded automatically again while the same process listens on it.
- **FR-016**: At most 20 automatic forwards per host per client; beyond that, ports are listed, not forwarded, with one notification per host until the count drops.
- **FR-017**: Manual forwards MUST stay until the owner stops them (also while nothing listens); the desktop MUST store them on the host and restore them when it connects.

**Continuity**

- **FR-018**: Forwards and their local ports MUST survive a dropped connection and a daemon handover; connections accepted while the host is unreachable MUST wait up to 10 seconds for the reconnect, then be closed; connections open at the drop MUST be closed.
- **FR-019**: After a reconnect or handover, the client MUST reconcile its forwards with the host's list without notifying for ports it already forwarded, and the daemon MUST keep each port's attribution, age and printed URL across a handover.

**Surfaces**

- **FR-020**: The desktop MUST provide a Ports view listing ports per connected host with local address/mapping, session (status mark and name), process, printed URL and state, with Open, Copy URL, Stop / Forward actions, a "Forward a port…" field and the automatic-forwarding switch; other listeners in a separate collapsed group with their reasons.
- **FR-021**: The desktop MUST show a session's forwarded ports as links in its pane header and the count of forwarded ports in the status line (opening the Ports view).
- **FR-022**: `divider ports [--all] [--host HOST]` MUST list ports (session ports by default, every listener with `--all`) as a table, or JSON when piped.
- **FR-023**: `divider forward [--host HOST] [--auto] [PORT[:LOCAL]]...` MUST forward the given ports, and with `--auto` the eligible ones as they appear, until interrupted, printing each forward, mapping and removal and surviving reconnects; with the host `local` it MUST refuse (usage error).
- **FR-024**: The TUI MUST offer a ports list (key, rows, jump to session, copy URL, forwarding hint).

**Platforms, compatibility, safety**

- **FR-025**: For the host "This computer", clients MUST NOT open local listeners; Open MUST use the port directly. For WSL hosts, a port already reachable on the owner's computer MUST be opened directly instead of forwarded.
- **FR-026**: The feature MUST be negotiated as a capability; clients MUST NOT use it with daemons that lack it and MUST tell the owner when a host's daemon is too old; protocol-1 clients MUST see no change.
- **FR-027**: Ports of sessions shown from another daemon (009 relay) MUST be attributed to the relayed session where the platform allows (Linux), otherwise listed without a session; ports are never relayed across hosts (011 links).
- **FR-028**: The daemon MUST read from other processes only what attribution needs (socket ownership, session and parent ids, process name, the two Divider markers in the environment) and MUST NOT log or report other environment content.

### Key Entities

- **Port**: a TCP port number on a host with its bound addresses, state (listening / announced),
  owning session (if any), process (pid, name), printed URL (if any), eligibility or reason, and
  first-seen time.
- **URL hint**: a URL printed by a session (scheme, port, path, time); newest per port and session.
- **Forward**: on one client, a host port mapped to a local port, automatic or manual, with its
  open connections; belongs to one host.
- **Stopped mark**: on one client, a port and its owning process the owner stopped, so it is not
  forwarded again automatically.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: A server started in a session is forwarded and notified within 3 s of starting to listen, and within 1 s of printing its URL (desktop connected over SSH).
- **SC-002**: Zero browser windows opened without a click in every automated and manual test.
- **SC-003**: With ports watched on a host with 200 listeners and 1,000 connections, detection uses under 1 % of one CPU core on average and under 2 MB of daemon memory.
- **SC-004**: After a dropped connection or a daemon handover, 100 % of forwards keep their local port, and a page reload succeeds within 5 s after the connection is back.
- **SC-005**: In the noise test matrix (root listener, Docker port, process outside Divider, test server on an ephemeral port, sub-2-second listener), none is forwarded automatically or notified.
- **SC-006**: While a 100 MB download runs through a forward, keystroke echo on a visible terminal of the same host stays within 10 % of its latency without the download.
- **SC-007**: A WebSocket through a forward carries messages both ways, and a dev server's hot reload works through it.
- **SC-008**: The owner opens a newly started app in one click from the notification, or in two actions from the Ports view.

## Assumptions

- Spec 009 is merged (byte streams with Bulk priority and credit, capabilities, lineage,
  handover by exec-in-place, relay of other daemons). Spec 011 (host links, `HOST_UNREACHABLE`)
  and spec 015 (files) are not required; spec 011's client connection states and policy are used
  when present, otherwise the existing reconnect loop.
- Only TCP is forwarded; UDP, Unix sockets and reverse forwards (computer → host) are out of
  scope.
- No HTTP rewriting: the same local port keeps `Host` headers and OAuth callbacks working; when
  the port changes, servers that check the host or callback port may refuse (shown mapping makes
  it visible).
- Settings beyond the one switch (per-port rules, project files in `.divider/`) are later work.
- The owner's computers run Windows 11 (primary), macOS or Linux; browsers resolve `localhost` to
  127.0.0.1 or ::1.
- The phone workflow (TUI over SSH) cannot open forwarded pages on the phone; out of scope.
