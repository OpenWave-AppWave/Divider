# Feature Specification: This Computer as a Host (local macOS/Linux, WSL)

**Feature Branch**: `006-local-host`

**Created**: 2026-11-30

**Status**: Draft

**Input**: User description: "Divider must work not only on servers but on the owner's own computer. Spec 006: the local machine is a host like any server — on macOS and Linux the daemon runs locally and clients connect without SSH; on Windows every WSL distro is a host reached through wsl.exe; sessions survive closing the app. The desktop shows 'This computer' first in its host list. Native Windows sessions are spec 007."

## Context

Until now Divider's daemon ran only on servers reached over SSH; local panes in the desktop were
throw-away terminals that die with the window. Constitution 1.1.0 (principle VII "Every Machine Is a
Host") and owner rounds 6–7 make the owner's computer a full host: the same persistent sessions,
status and reattach as on the VPS. This spec covers the low-risk paths first — local macOS/Linux and
WSL distros on Windows; the native Windows daemon (ConPTY, named pipes, Windows as an SSH target) is
spec 007. Research: `docs/research-local-host.md`.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Local sessions on macOS and Linux (Priority: P1)

On a Mac or Linux machine, the owner opens sessions on "this computer" from the CLI (and the desktop
and TUI as they adopt it) without any SSH setup. Closing the terminal or the app leaves the sessions
running; reopening reattaches exactly, with status, as on a server.

**Why this priority**: The simplest local path and the base the others reuse.

**Independent Test**: On the owner's Mac: `divider new local --name t -d -- sh -c 'sleep 600'`, quit
the terminal app, open a new one, `divider list local` shows `t` running; `divider attach local t`
works.

**Acceptance Scenarios**:

1. **Given** no daemon running locally, **When** the owner runs any command against the local host, **Then** a local daemon of the client's exact version starts and the command succeeds, with no SSH and no password.
2. **Given** local sessions, **When** the client, terminal app or desktop app is closed, **Then** the sessions keep running until the owner logs out or ends them.
3. **Given** a local session, **When** the owner reattaches, **Then** screen, history and status are restored exactly as specified for remote hosts (specs 002, 003).

---

### User Story 2 - WSL distros as hosts on Windows (Priority: P1)

On Windows, each installed WSL distro appears as a host. Connecting to one installs Divider inside it
(if needed) through the WSL bridge, without sshd and without passwords. Sessions in a distro keep
running after the desktop app or CLI is closed, because Divider keeps the distro awake while it has
sessions.

**Why this priority**: Gives Windows users Linux-quality agent sessions on their own PC quickly,
reusing the server daemon unchanged.

**Independent Test**: On Windows with Ubuntu in WSL: `divider list` shows `wsl:Ubuntu`;
`divider new wsl:Ubuntu --name a -d -- sh -c 'yes | head -c 5G | sha256sum'`; close every window;
two minutes later `divider list wsl:Ubuntu` shows `a` still running and it finishes correctly.

**Acceptance Scenarios**:

1. **Given** WSL distros installed, **When** the owner lists hosts, **Then** each real distro appears as `wsl:<name>` (helper distros such as Docker's are hidden).
2. **Given** a distro without Divider, **When** the owner connects, **Then** the matching Linux binary is installed inside it over the bridge (copied through the shared filesystem when possible), verified, and a session opens.
3. **Given** sessions running in a distro, **When** every Divider window and command is closed, **Then** the distro stays awake and the sessions keep running; **When** the last session ends, **Then** Divider stops keeping the distro awake.
4. **Given** the distro is shut down by the owner (`wsl --shutdown`) or Windows restarts, **When** the owner connects again, **Then** Divider reports that previous sessions were lost.

---

### User Story 3 - "This computer" in the desktop (Priority: P2)

The desktop app lists "This computer" first, then WSL distros (on Windows), then SSH hosts. Opening a
terminal on this computer creates a persistent daemon session (on macOS/Linux; on Windows in a chosen
WSL distro until spec 007 adds native Windows sessions).

**Why this priority**: Makes the local host the default place to work, consistent with remote hosts.

**Independent Test**: On the Mac, open three local panes in the desktop, quit the app, reopen: the
three sessions are still there and reattach. On Windows, the same with a WSL distro.

**Acceptance Scenarios**:

1. **Given** the desktop starts, **When** the host list shows, **Then** "This computer" is first and opens without any network or SSH step.
2. **Given** local panes, **When** the desktop quits and reopens, **Then** the sessions are still running and can be reopened.
3. **Given** Windows, **When** the owner opens a terminal on "This computer", **Then** the owner can pick a WSL distro for a persistent session; a native PowerShell pane remains available, clearly labelled as not persistent, until spec 007 replaces it.

---

### User Story 4 - Same CLI everywhere (Priority: P2)

Every `divider` command takes the local host as `local` and WSL distros as `wsl:<name>`, exactly like
an SSH host name, so scripts and agents work the same on any machine.

**Why this priority**: One addressing scheme for CLI, TUI and the coming agent CLI (spec 004).

**Independent Test**: `divider list local`, `divider list wsl:Ubuntu`, `divider list vps` all work
from the same Windows/Mac shell.

**Acceptance Scenarios**:

1. **Given** the CLI, **When** a host argument is `local`, **Then** it targets this computer (on Windows before spec 007: an explanatory error suggesting a WSL distro).
2. **Given** a host argument `wsl:<name>`, **When** run on Windows, **Then** it targets that distro; on other systems it fails with a clear message.
3. **Given** a command run inside a session (local, WSL or remote), **When** it omits the host, **Then** it targets the host the session runs on.

---

### Edge Cases

- Linux desktop sessions started from a terminal tab or app: they must not die when that tab or app's process group/scope ends.
- macOS privacy prompts (folder access) triggered by agents in local sessions: attributed sensibly; no hang.
- Two clients starting the local daemon at once: one daemon (spec 002 locking).
- Socket path length on macOS (104 bytes): guarded with a clear error.
- WSL distro booting slowly (cold start): connect waits with progress, times out with a clear message.
- WSL on Windows on ARM: aarch64 Linux binary used.
- `wsl.exe` text output in UTF-16: distro names decoded correctly, including non-ASCII.
- Keeper process killed by the owner (Task Manager): the distro may idle-stop; next connect reports lost sessions.
- Divider binary inside a distro older/newer than the client: exact-version policy (spec 002) applies.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: The client MUST reach a local daemon on macOS and Linux without SSH, starting a daemon of its exact version when none runs, with the same protocol, locking and per-version instances as spec 002.
- **FR-002**: Local daemons and their sessions MUST survive the exit of the client, terminal or app that started them (on Linux desktops including the starting process's session scope), until logout or explicit end.
- **FR-003**: On Windows, the client MUST discover installed WSL distros (hiding helper distros) and present each as host `wsl:<name>`.
- **FR-004**: The client MUST connect to a WSL distro through the WSL bridge (no sshd, no passwords), install the matching Linux binary inside the distro when needed (preferring a copy through the shared filesystem over streaming), verify it and start the daemon there, reusing spec 002's bootstrap.
- **FR-005**: While a WSL distro has running sessions, Divider MUST keep the distro awake through a hidden keeper process (no changes to the owner's WSL configuration), and stop doing so when its last session ends.
- **FR-006**: CLI host arguments MUST accept `local` and `wsl:<name>` in addition to SSH names; commands run inside a session MUST default to that session's host.
- **FR-007**: The desktop MUST list "This computer" first, then WSL distros (Windows), then SSH hosts, and open persistent daemon sessions on them; on Windows before spec 007 a native PowerShell pane MAY remain, labelled as not persistent.
- **FR-008**: Status (spec 003) and exact reattach (spec 002) MUST behave identically on local and WSL hosts.
- **FR-009**: Connection to a WSL distro MUST report progress during cold start and fail clearly after a timeout.

### Key Entities

- **Host kind**: SSH host, local host, WSL distro (native Windows host in spec 007).
- **Keeper**: per WSL distro, alive while the distro has sessions.
- **Host address**: `local`, `wsl:<name>`, or an SSH config name.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: On macOS and Linux, local sessions survive closing the starting terminal/app in 100% of trials, and reattach is exact (spec 002 suite passes against the local host).
- **SC-002**: Opening a local session on macOS/Linux takes under 500 ms when the daemon runs, under 2 s when it must start.
- **SC-003**: On Windows, a WSL session keeps running 10 minutes after all Divider windows and commands are closed, in 10 of 10 trials.
- **SC-004**: Connecting to a warm WSL distro with Divider installed opens a session within 2 s; a cold distro within 15 s with visible progress.
- **SC-005**: Throughput through the WSL bridge sustains at least 50 MB/s of session output [measured on the owner's PC; gate adjusted if WSL itself is slower].
- **SC-006**: The owner's WSL configuration files are untouched.

## Assumptions

- Native Windows sessions, Windows as an SSH target and elevated sessions are spec 007 (owner round 7); until then "This computer" on Windows means WSL distros plus the existing non-persistent PowerShell pane.
- Autostart of the local daemon at login is out of scope (owner round 6); sessions end at logout.
- The VPS (Linux aarch64) verifies the local-Linux path; macOS is verified on the owner's Mac laptop; WSL is verified on the owner's Windows PC, with the transport logic unit-tested on the VPS against a fake bridge.
- The desktop's visual redesign is a separate later pass; this spec only adds hosts and persistent local sessions to it.
