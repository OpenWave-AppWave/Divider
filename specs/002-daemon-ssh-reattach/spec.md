# Feature Specification: Daemon, SSH Bootstrap and Reattach Spike

**Feature Branch**: `002-daemon-ssh-reattach`

**Created**: 2026-11-30

**Status**: Draft

**Input**: User description: "M0 spike 002: dividerd daemon + SSH bootstrap + reattach. The client starts the system ssh, installs the matching static divider binary on the host if needed, starts a detached daemon that owns terminal sessions, and talks to it through a stdio proxy. Killing the connection must not kill sessions; reconnecting restores the screen and continues output without gaps or duplicates."

## Context

The core promise of Divider is that agents keep working on the server when the owner disconnects —
the reason to leave VS Code Remote-SSH. This spike proves the server side of that promise end to end,
headless: install on a plain SSH host with no root and no open ports, keep sessions alive across
disconnects and logouts, and reattach with a perfect screen. The desktop view from spec 001 plugs into
it once its gate passes; until then the client is a command-line attach that runs in any local
terminal (Windows Terminal, Linux, macOS).

## Clarifications

### Session 2026-11-30

- Q: Which key detaches from a session in the terminal client while the program keeps running? → A: `Ctrl+\`; pressing it twice in a row sends a literal `Ctrl+\` to the program.
- Q: With several clients of different window sizes attached, which size does the program get? → A: The size of the most recently active client (last to type or resize); other clients show the session scrolled or framed, never cropped.
- Q: How much server memory may one session use for history and resume buffer? → A: At most 32 MB per session, including a 4 MB raw-output resume buffer.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Work survives disconnect (Priority: P1)

The owner connects to a server by its SSH config name, opens a session and starts a long-running
program (an agent CLI, a build). They then lose the connection — close the laptop, kill the network,
or kill the SSH process. The program keeps running on the server as if nothing happened.

**Why this priority**: This is the product's reason to exist.

**Independent Test**: Start `yes | head -c 50G | sha256sum` (or an agent run) in a session, kill the
client's SSH process, wait 5 minutes, check on the server that the program is still running and
finishes with the correct result.

**Acceptance Scenarios**:

1. **Given** a session running a program, **When** the client's SSH connection is killed, **Then** the program keeps running and its output keeps being recorded on the server.
2. **Given** a session running a program, **When** the owner logs out of every SSH session on the host, **Then** the program keeps running (on hosts that kill user processes at logout, after the owner accepted the keep-alive setting offered during setup).
3. **Given** the daemon is not running, **When** a client connects, **Then** exactly one daemon is started for that user, even if two clients connect at the same moment.

---

### User Story 2 - Reattach with a perfect screen (Priority: P1)

The owner reconnects — from the same or another machine — and attaches to the session. They see
exactly the screen a never-disconnected terminal would show, can scroll back through recent history,
and output continues live with nothing missing and nothing repeated.

**Why this priority**: Surviving is worthless if the owner cannot pick up where the agent is; a
garbled or partial screen breaks full-screen agent UIs.

**Independent Test**: Automated: stream a recorded workload into a session, disconnect at random
points, reattach, and compare the client's final screen and scrollback with a reference terminal that
received the whole stream; repeat 100 times.

**Acceptance Scenarios**:

1. **Given** a detached session that produced output meanwhile, **When** the owner attaches, **Then** the visible screen, cursor, colours and modes match the reference exactly, and the last 10,000 lines of history are available.
2. **Given** a brief connection drop while attached, **When** the client reconnects, **Then** output resumes from exactly the next byte — no gap, no duplicate.
3. **Given** a full-screen program (alternate screen) was active during the drop, **When** the owner reattaches, **Then** the full-screen view is restored and the normal-screen history is still intact after the program exits.
4. **Given** two clients attached to the same session, **When** either types, **Then** both see the same screen.

---

### User Story 3 - Zero-install first connect (Priority: P2)

The owner points the client at a fresh server where Divider has never run. The client detects the
server's operating system and architecture, installs the exact matching version in the owner's home
directory over the same connection, and opens a session — with a single authentication prompt and no
root access.

**Why this priority**: "Plain SSH, nothing to set up" is a core promise, but sessions (US1, US2) can
be tested with a manually installed binary first.

**Independent Test**: On a host with an empty home directory, run the client's connect command once;
a shell session opens, and `~/.divider` contains exactly one installed version.

**Acceptance Scenarios**:

1. **Given** a host without Divider, **When** the client connects, **Then** the matching binary is transferred over the existing connection, verified, installed atomically, and a session opens.
2. **Given** the exact version is already installed, **When** the client connects, **Then** no transfer happens.
3. **Given** a host where user processes are killed at logout and keep-alive is not enabled, **When** the client connects for the first time, **Then** the owner is asked whether to enable keep-alive for their account, with a one-line explanation, and the answer is respected.
4. **Given** an interrupted transfer, **When** the client connects again, **Then** the partial file is discarded and the install completes cleanly.

---

### User Story 4 - Authentication without friction (Priority: P2)

Connecting uses the owner's existing SSH keys and agent. When the server asks for a password, a 2FA
code or confirmation of a new host key, the client shows that prompt itself — on Windows too — and
remembers a password only in memory while it runs, so automatic reconnects do not ask again.

**Why this priority**: Without it, reconnects on Windows would fail silently or prompt repeatedly.

**Independent Test**: Connect from Windows 11 to a password-only test account; disconnect the network
and restore it; the client reconnects without a second prompt; after restarting the client it asks
again.

**Acceptance Scenarios**:

1. **Given** key-based auth works, **When** the client connects, **Then** no prompt appears.
2. **Given** a password or 2FA prompt, **When** the client connects, **Then** the owner answers it once in the client, and each connection asks at most once.
3. **Given** an unknown host key, **When** the client connects, **Then** the owner sees the fingerprint and must confirm before anything is sent.

---

### User Story 5 - Session management (Priority: P3)

The owner lists sessions on a host (with name, command, state, size, last activity), creates new ones
with a command and working directory, renames, detaches and kills them.

**Why this priority**: Needed to exercise the daemon, but the polished UX comes with the desktop and
TUI clients.

**Independent Test**: Create three sessions, list them, kill one, detach from another, list again.

**Acceptance Scenarios**:

1. **Given** several sessions, **When** the owner lists them, **Then** each shows name, command, running/exited state with exit code, and last activity.
2. **Given** a session whose program exited, **When** the owner lists sessions, **Then** it stays listed as exited, with its final screen attachable, until the owner removes it.

---

### Edge Cases

- Slow or stalled client while a program floods output: the program is never slowed; the client catches up by snapshot when it recovers.
- History overflow: output older than the retained history is dropped; reattach still shows a correct screen.
- Programs asking the terminal questions (capability queries, cursor position) while no client is attached: the daemon answers so programs do not hang.
- Host reboot: sessions end (restoring after reboot is a later milestone); the next connect starts a fresh daemon and reports that previous sessions were lost.
- A daemon of a different Divider version is already running with sessions: it keeps running; the client reports it and does not kill it. Live upgrade handover is out of scope.
- Home directory on a network filesystem, or socket path too long: the client reports a clear error with the fix.
- Disk full during install: install fails cleanly, previous version untouched.
- Unsupported OS or architecture: clear message naming the detected platform.
- Two clients with different window sizes on the same session: the program gets the size of the most recently active client (last to type or resize); the other client displays that size scrolled or framed, never cropped.
- Client machine sleeps for hours: on wake the dead connection is detected and the client reconnects.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: The client MUST connect to a host by its name in the owner's SSH configuration using the system SSH client, with a single long-lived connection per host carrying all traffic.
- **FR-002**: On connect, the client MUST detect the host's OS and architecture and ensure the exact matching Divider version is installed under the owner's home directory, transferring it over the same connection when missing, verifying its integrity, and installing atomically. No root access, no open ports.
- **FR-003**: Concurrent first connects from several clients MUST result in one intact installation and one running daemon per user per version.
- **FR-004**: The daemon MUST run detached from any SSH session, survive disconnects and logouts, and refuse to start a second instance for the same user and version.
- **FR-005**: The client MUST detect hosts that kill user processes at logout without keep-alive enabled, and offer to enable keep-alive; it MUST NOT change the setting without consent.
- **FR-006**: Users MUST be able to create (command, working directory, size, name), list, attach, detach, rename and kill sessions; exited sessions stay listed with exit status until removed. In the terminal client, `Ctrl+\` detaches; pressing it twice sends a literal `Ctrl+\` to the program.
- **FR-007**: On attach, the client MUST receive the current screen state (including alternate-screen state, cursor and modes) plus the last 10,000 lines of history, followed by live output with no gaps or duplicates.
- **FR-008**: After a connection drop, the client MUST reconnect automatically with backoff and resume each attached session from the exact next byte, or from a fresh screen snapshot when that byte is no longer retained.
- **FR-009**: A slow, stalled or disconnected client MUST NOT slow down or block any session's program; memory used per session (history plus resume buffer) MUST stay at or below 32 MB, of which 4 MB is the raw-output resume buffer.
- **FR-010**: Multiple clients MUST be able to attach to the same session at once, all seeing the same screen; input from any of them is delivered; the session size follows the most recently active client.
- **FR-011**: The daemon MUST answer terminal queries from programs (capability, cursor position, colours) whether or not a client is attached.
- **FR-012**: The system MUST detect a dead connection within 45 seconds and report the connection state to the owner.
- **FR-013**: Password, 2FA and host-key prompts MUST be presented by the client on Windows, Linux and macOS; a password MAY be kept in memory for the lifetime of the client process only, never written to disk.
- **FR-014**: Resizing on the client MUST resize the session; keyboard input MUST be delivered unchanged.
- **FR-015**: Supported hosts: Linux x86_64 and aarch64 (static binary, no runtime dependencies) and macOS. Supported clients: Windows 11, Linux, macOS.
- **FR-016**: The daemon MUST write a log on the host that is enough to diagnose start-up, install and session failures.
- **FR-017**: All traffic between client and daemon MUST use the versioned protocol defined in ADR-003, so the desktop and TUI clients can use it later without change.

### Key Entities

- **Host**: an SSH config entry; detected OS/arch, installed Divider versions, keep-alive status, connection state.
- **Daemon**: one per user per version on a host; owns sessions; has a lock and a local socket in the owner's home.
- **Session**: a program running in a terminal on the host; name, command, working directory, size, state (running/exited + code), retained history, screen state, attached clients.
- **Attachment**: a client's view of a session; last received position in the output stream, credit window.
- **Output position**: a monotonically increasing count of bytes produced by a session, used to resume exactly.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: In 100 automated disconnect/reattach cycles at random points of recorded workloads, the reattached screen and history match the reference in 100% of cases, with zero gaps and zero duplicates.
- **SC-002**: Sessions survive 100% of: killed SSH process, 5-minute network loss, client sleep, and logout of all SSH sessions (with keep-alive enabled where needed).
- **SC-003**: Reattach (screen + 10,000 lines) is displayed within 1 second of the connection being established, on a link with ≤ 100 ms round-trip time.
- **SC-004**: Connecting to a host with Divider already installed opens a session within 2 seconds of authentication; first install completes within 30 seconds on a 20 Mbit/s uplink.
- **SC-005**: Each connection shows at most one authentication prompt; automatic reconnects within one client run show none.
- **SC-006**: A client stalled for 60 seconds while a session produces 1 GB of output slows that program by less than 10%, and the session's memory stays at or below 32 MB.
- **SC-007**: A dead connection is detected within 45 seconds; after the network returns, the client is reattached within 10 seconds without user action.
- **SC-008**: Idle daemon memory below 30 MB, plus at most 32 MB per session.
- **SC-009**: Two clients starting a first connect at the same second produce one installation and one daemon in 20 out of 20 trials.
- **SC-010**: All scenarios pass from a Windows 11 client to a Linux aarch64 host; the x86_64 Linux build passes the automated suite; macOS host support passes the same scenarios on the owner's Mac laptop (reachable over SSH during test runs).

## Assumptions

- Transport and protocol follow ADR-002/ADR-003 (system SSH, one connection per host, same-connection bootstrap, binary frames, byte-position resume with snapshot fallback). The daemon uses the same terminal engine as the desktop (`ghostty-vt`) to keep screen state and answer queries.
- The client in this spike is a command-line attach running in the local terminal; desktop integration follows the spec 001 gate.
- Linux binaries are static and cross-built on the VPS; the macOS binary is cross-built if feasible, otherwise built on a Mac — verified during planning.
- x86_64 Linux is verified by running the automated suite under emulation on the aarch64 VPS or on an x86_64 host if one becomes available.
- Out of scope: agent detection and status (OSC 7501, M1/M3), restoring sessions after host reboot (M3), live upgrade handover between daemon versions (M6), port forwarding and file operations (M2), Windows hosts.
- Keep-alive on hosts that kill user processes means enabling user lingering, which may require the host's policy to allow it; if refused, the client explains the limitation.
