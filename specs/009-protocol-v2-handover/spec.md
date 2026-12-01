# Feature Specification: Protocol v2 and Session Handover

**Feature Branch**: `009-protocol-v2-handover`

**Created**: 2026-12-01

**Status**: Draft

**Input**: Integrator brief: "Spec 009 — protocol v2 infrastructure for M2: generic byte-stream
channels (Open/Data ≤64 KiB/Credit/Close) with a new Bulk send priority below background output
and per-stream credit windows (256 KiB–1 MiB), cancellation; capability negotiation so later M2
features (files, transfers, ports, LSP) can be added without breaking clients; and session
handover between daemon versions so updating Divider never hides or interrupts running agents: on
Linux/macOS a new-version daemon takes over the old daemon's sessions (terminals, engine state,
history, status, helper tree), with no output lost and attached clients reconnecting
transparently; on Windows the new client shows and attaches sessions of the older running
instance until they end."

## Context

Every Divider build runs its own daemon instance, so today an update starts a fresh, empty daemon
while the agents of the previous build keep running out of sight (docs/research-m2.md, risk #1).
M2 (files, transfers, ports, editor with LSP, specs 010–018) also needs to move bulk data over the
one SSH connection without slowing terminals (risk #2), and to add capabilities without breaking
the clients already in use. Owner decisions: round 9, item 7 ("hand sessions to the new daemon
without interruption on Linux/macOS; on Windows the new client shows the old version's sessions").

## Clarifications

### Session 2026-12-01

Owner reachable only through the integrator: answers come from docs/decisions.md (round 9, item 7;
ADR-003; ADR-019) and conservative defaults.

- Q: Which build takes over when several are involved? → A: The build of the client that connects, when no daemon of that build runs yet and the running one is not newer (semantic version; equal versions allowed, so the owner's 0.0.1 test artifacts hand over). A newer running daemon is never downgraded.
- Q: Should the old daemon process survive as a helper (e.g. to collect exit codes)? → A: No daemon of the old build may remain (brief); the programs must keep their parent so exit statuses stay exact — the plan must satisfy both.
- Q: What happens to clients attached during the switch? → A: They reconnect through their normal reconnect path and resume from their last received position; no new user-visible state. Clients over SSH re-run SSH (keys + agent, ADR-002).
- Q: Agent operations in flight (`send`, `wait`)? → A: Never typed twice, never lost silently: a started paste completes; queued sends and pending waits fail with a "handover, retry" error that the client library retries after reconnecting.
- Q: Pre-009 daemons on Linux (the owner's VPS today)? → A: Same as Windows: shown and usable through the new daemon until their sessions end (Story 2); no attempt to move them.
- Q: Do relayed (older) daemons get stopped when empty? → A: No; they are left running (they never stop themselves today). Recorded as a risk.
- Q: Stream kinds in this spec? → A: None in production; the layer is verified with test kinds. Screenshot paste (012, `paste.put`), files (015) and ports (018) add kinds.
- Q: Which side opens streams? → A: Either side; ids are split (client below 2^31, daemon from 2^31) so they never collide.
- Q: Compatibility rule for protocol 1 clients? → A: The daemon accepts protocol 1 and 2 and never sends protocol-1 connections frames or fields they do not know; new clients fall back to protocol 1 for a protocol-1 daemon.
- Q: Handover on Windows? → A: Never (ConPTY handles cannot move); Story 2 covers it.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Updating Divider never hides or stops agents (Priority: P1)

The owner runs agents on a server (or on their own Mac/Linux machine) with Divider build N. They
install build N+1 and connect with it. The sessions of build N appear in N+1 with the same names
and ids, the programs were never restarted, the screen, history, status and turn counters are as
they were, helpers still belong to their parents, and any client that was watching a terminal
keeps receiving its output without a gap or a repeated byte. No daemon of build N remains.

**Why this priority**: The owner's core promise — closing or updating a client never loses work —
breaks today with every update; M2 will ship many updates.

**Independent Test**: Start build N on a host with a counting session, a fake agent reporting
status, and a helper; attach a client; connect with build N+1; verify ids, program process ids,
screen text, status and turn, helper links, contiguous output on the attached client, and that
only one daemon (running build N+1) remains.

**Acceptance Scenarios**:

1. **Given** a host whose daemon of build N holds sessions, **When** a client of a newer build connects, **Then** the newer build's daemon holds the same sessions (same ids, names, size, start time) and the old build's daemon is gone.
2. **Given** the handover, **When** it completes, **Then** every program keeps its process id and never received a signal from Divider.
3. **Given** a client attached to a session that is printing continuously, **When** the handover happens, **Then** the client reconnects by itself and its stream continues with no missing and no repeated output; its screen equals the session's.
4. **Given** an agent that reported status (working, turn count) and a helper session started from it, **When** the handover completes, **Then** status, turn and the helper relationship are unchanged, and later status reports and helper reports keep working.
5. **Given** tools inside a session that talk to the daemon (the `divider` CLI, status hooks) of build N, **When** they run after the handover, **Then** they reach the new daemon and work.
6. **Given** a handover that cannot complete (the new build cannot read the state, the old daemon fails to switch), **When** it fails, **Then** the old daemon keeps serving its sessions unchanged and the new build still shows them (Story 2 behaviour).

---

### User Story 2 - Sessions of a daemon that cannot hand over stay visible (Priority: P1)

On Windows, where terminals cannot be handed to another process, and on any host whose older
daemon cannot hand over (a build from before this feature, a newer build than the client), the
owner connecting with the new build still sees and uses the older daemon's sessions: they appear
in the session list marked as belonging to the older build, can be attached, typed into, resized,
read, waited on and ended, and they report status. New sessions start in the new build. When the
old sessions end they disappear.

**Why this priority**: Without it the Windows host, and every host still running a pre-009
daemon, hides running agents after an update.

**Independent Test**: Run an older daemon that does not hand over with a session, connect with
the new build, list sessions (the old one is listed, marked), attach and type into it, read its
status, end it.

**Acceptance Scenarios**:

1. **Given** an older daemon that cannot hand over, **When** the new build's daemon starts, **Then** the older daemon's sessions appear in the session list with their names, marked with the older build.
2. **Given** such a session, **When** the owner attaches, types, resizes, reads, waits or ends it, **Then** it behaves as a native session, including exact resume after reconnecting.
3. **Given** status changes in such a session, **When** they happen, **Then** subscribers of the new daemon receive them.
4. **Given** the older daemon's sessions all end (or it stops), **When** that happens, **Then** they vanish from the list.
5. **Given** elevated (administrator) and normal daemons on Windows, **When** a new build starts, **Then** each shows only the older sessions of its own elevation level.

---

### User Story 3 - Bulk data never stalls terminals (Priority: P2)

Later features move files, directory archives, port traffic and language-server data over the
same connection as the terminals. The protocol offers byte streams that either side opens,
that carry data in bounded chunks with per-stream flow control, that can be cancelled at any
time, and whose data always yields to terminal input and output.

**Why this priority**: Every M2 feature after this one depends on it; on its own it has no
user-visible effect yet.

**Independent Test**: Open a stream that sends 64 MiB while a terminal prints continuously and the
owner types; keystroke echo and terminal output stay as fast as without the stream; cancel the
stream midway; both sides stop and the connection keeps working.

**Acceptance Scenarios**:

1. **Given** a stream transferring data and a terminal printing, **When** both compete for the connection, **Then** terminal input and output are always sent before stream data.
2. **Given** a receiver that stops reading, **When** the sender has used the receiver's window, **Then** the sender sends nothing more on that stream until the receiver grants credit, and other streams and terminals are unaffected.
3. **Given** a stream in progress, **When** either side cancels it, **Then** both sides stop within one round trip and release its resources; the connection and other streams continue.
4. **Given** a client disconnect, **When** it happens, **Then** every stream of that connection is cancelled on the daemon.
5. **Given** a malformed stream frame (oversized chunk, data beyond the granted window), **When** it arrives, **Then** that stream is closed with an error and the daemon stays up; frames for an unknown or closed stream are ignored.

---

### User Story 4 - New features without breaking clients (Priority: P2)

A client and a daemon agree on which optional features both understand when they connect. A
client that knows a feature the daemon lacks (or the reverse) keeps working with everything else.
Clients of the previous protocol keep working against the new daemon.

**Why this priority**: Specs 010–018 each add capabilities; without negotiation each would force
every client and daemon to update together.

**Independent Test**: Connect a client announcing an unknown capability: it connects and the
capability is not used. Connect with the previous protocol version: all existing operations work.

**Acceptance Scenarios**:

1. **Given** a client announcing capabilities the daemon does not know, **When** it connects, **Then** the connection succeeds and only common capabilities are used.
2. **Given** a client of protocol version 1, **When** it connects to the new daemon, **Then** listing, creating, attaching, typing, status, send/wait/read and layouts work as before, and the daemon never sends it anything protocol 1 does not define.
3. **Given** the new client and a daemon of protocol version 1, **When** they connect, **Then** they agree on version 1 and the client works without the new capabilities.

### Edge Cases

- Two clients of the new build connect at the same moment: exactly one handover happens; both end up on the same daemon.
- A client of the old build connects after the handover (e.g. a TUI on the server, a CLI in a session): it reaches the new daemon and is not offered a second, empty daemon of the old build.
- The program of a session exits during the handover: its exit status is kept and reported.
- A session that already exited (listed with its exit code) is handed over as exited.
- A paste typed by `divider send` whose Enter is still pending finishes before the handover; queued sends and pending waits are answered "retry", and the CLI retries them by itself.
- A session being ended when the handover starts is ended completely, not left orphaned.
- Several older daemons run: one is handed over, the others are shown (Story 2).
- The older daemon is newer than the connecting client (a downgrade): no handover; the client's daemon shows the newer daemon's sessions only if their protocols are compatible; nothing is hidden silently (they stay listed as other daemons).
- A handover chain (N → N+1 → N+2): clients and tools of N and N+1 still reach the current daemon.
- The state of a session with a full history (10,000 lines) and a full resume buffer moves without truncation.
- The host disk is full: the state does not need disk space (memory only on Linux).
- An older daemon on Windows ends its last session: its sessions disappear from the new client.

## Requirements *(mandatory)*

### Functional Requirements

**Handover (Linux, macOS)**

- **FR-001**: When a client of a newer or equal-version build connects to a host where a daemon of another build that supports handover is running, and no daemon of the client's build runs, the old daemon MUST hand all its sessions to the new build before the client's first request is served.
- **FR-002**: Handed-over sessions MUST keep their id, name, command, start directory, size, creation and activity times, exit state, helper parent and outlive flag, project, status (records, source, turn, seen), and the daemon MUST keep allocating ids above the highest one.
- **FR-003**: Programs MUST keep running under the same process id, MUST keep the same parent process, and MUST NOT receive any signal or terminal hangup from the handover; an exit during the handover MUST be reported with its status.
- **FR-004**: The terminal screen, history (at least the 10,000 lines kept today), modes and the resume buffer MUST move with the session, so that a client resuming from any position the old daemon still held gets exactly the missing output.
- **FR-005**: Output produced by programs during the handover MUST NOT be lost or duplicated; programs may be paused for at most the handover duration by terminal flow control, never stopped.
- **FR-006**: Clients attached to the old daemon MUST reconnect without user action and resume every attachment and status subscription; clients MUST recognise the new daemon as the same session set (not a restarted daemon).
- **FR-007**: The endpoints of every handed-over build MUST keep accepting connections (served by the new daemon), so tools and clients of older builds, including those inside sessions, keep working; no new daemon of a handed-over build may start while the new daemon runs.
- **FR-008**: Pending agent operations MUST NOT be silently lost: a paste whose Enter is pending completes; queued sends and pending waits are answered with a distinct "handover, retry" error which the client library retries once reconnected.
- **FR-009**: A handover MUST be all-or-nothing up to the switch: if the new build cannot read the state or the switch fails, the old daemon MUST resume serving unchanged.
- **FR-010**: Only one handover may run at a time per user and host; concurrent connects of new clients MUST end on one daemon.
- **FR-011**: A daemon MUST hand over only to a build of the same user whose version is not older than its own, installed in the user's Divider directory.

**Older daemons that cannot hand over (Windows, pre-009, downgrades)**

- **FR-012**: A daemon MUST show the sessions of every other running daemon of the same user and elevation level that it can talk to and that did not hand over to it, marked with that daemon's build, with ids that do not collide with its own sessions.
- **FR-013**: Listing, attaching (with exact resume), input, resize, focus, detach, rename, end, status (subscribe, get, report), send, keys, read and wait MUST work on such sessions as on native ones; new sessions MUST start in the client's own daemon.
- **FR-014**: When such a session ends or its daemon stops, it MUST disappear from the list and subscribers MUST be told.

**Streams**

- **FR-015**: Either side MUST be able to open a byte stream naming a stream kind and parameters; the receiver accepts by granting a window or refuses with a reason.
- **FR-016**: Stream data MUST travel in chunks of at most 64 KiB; each receiver MUST grant a window of 256 KiB to 1 MiB and the sender MUST NOT exceed granted credit.
- **FR-017**: Stream data MUST be sent at a priority below background terminal output; terminal input, control messages and terminal output always go first.
- **FR-018**: Each direction of a stream MUST end with a close carrying success or an error; either side MUST be able to cancel the whole stream; a lost connection MUST cancel all its streams.
- **FR-019**: Protocol violations on a stream (oversized chunk, data beyond credit, data after the sender ended) MUST close that stream with an error without affecting others; frames for a stream that is unknown or already closed MUST be ignored (a cancel may overtake data already sent).

**Negotiation and compatibility**

- **FR-020**: Client and daemon MUST exchange the optional capabilities they support when connecting and use only common ones; unknown capability names MUST be ignored.
- **FR-021**: The daemon MUST accept clients of protocol version 1 and serve them exactly as before; the client MUST connect to a daemon of protocol version 1 using version 1.
- **FR-022**: Protocol changes MUST be documented with a compatibility rule (constitution II).

### Key Entities

- **Lineage**: identity of a set of sessions that survives handovers; tells clients the daemon they reconnected to holds the same sessions.
- **Handover state**: everything a session needs to continue in another build: metadata, terminal state, resume buffer, status, agent bookkeeping, helper links, program and terminal handles.
- **Redirected endpoint**: the endpoint of a handed-over build, now served by the current daemon.
- **Other instance**: a running daemon of another build that did not hand over; its sessions are shown through the current daemon.
- **Stream**: a numbered, flow-controlled, cancellable byte channel of a given kind between a client and the daemon.
- **Capability**: a named optional protocol feature both sides must support before use.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: In an end-to-end test (over SSH and on the local host), after a handover 100% of sessions are present with the same ids, 100% of program process ids are unchanged, and attached clients' screens equal the reference with zero missing or duplicated bytes.
- **SC-002**: A handover with 10 busy sessions completes (new daemon serving) within 3 s on the dev VPS; programs are never paused longer than that.
- **SC-003**: Repeated handovers (5 in a row, N → N+1 → … ) keep all sessions and all old endpoints working.
- **SC-004**: With a stream sending 64 MiB at full speed, keystroke echo through a terminal stays within 2× of its median without the stream, and terminal output is never delayed behind more than one write batch of stream data.
- **SC-005**: Cancelling a stream stops data on it within one round trip; 1,000 open/cancel cycles leave no stream state behind on the daemon.
- **SC-006**: Every existing test suite (specs 002–008) passes unchanged against the new daemon, and a protocol-1 client completes the core operations against it.
- **SC-007**: On Windows (and with a non-handover older daemon on Linux in tests), 100% of the older daemon's sessions are listed, attachable with exact resume, and report status.

## Assumptions

- "Not older" compares the semantic version of the build; builds of the same version (development and owner test artifacts, all 0.0.1) may hand over to each other in either direction, the most recently connected build winning.
- Daemons built before this feature have no handover; on Unix they are covered by Story 2 until their sessions end.
- Handover moves terminals of the same user on the same host; no cross-host or cross-user moves.
- No stream kinds are offered by this feature itself; specs 012 (screenshot paste, `paste.put`, a subset of 015's upload), 015 (files, transfers) and 018 (ports) add the first ones. Stream behaviour is verified with test kinds.
- Clients connected through SSH reconnect through SSH after a handover; with key-based login (the supported setup, ADR-002) this needs no user action.
