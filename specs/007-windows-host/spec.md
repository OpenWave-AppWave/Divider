# Feature Specification: Native Windows Host

**Feature Branch**: `007-windows-host`

**Created**: 2026-11-30

**Status**: Draft

**Input**: User description: "Spec 007: the Divider daemon runs natively on Windows 11 — persistent PowerShell/cmd/Git Bash sessions and Windows-native agents on this computer, surviving the app closing — and a Windows machine can be a host reached over SSH from another computer. Elevated (administrator) sessions are kept separate from normal ones."

## Context

Spec 006 makes macOS, Linux and WSL distros hosts. Windows itself remains the gap: native PowerShell
panes are throw-away, and a Windows PC cannot be reached as a Divider host from the owner's Mac or
another machine. This spec brings the daemon to Windows with the same session model. It is the
highest-risk platform: Windows' pseudo-console (ConPTY) alters terminal streams and changes between
versions, so Divider ships Microsoft's current ConPTY build (1.25) with the app. Decisions: owner
rounds 6–7; research: `docs/research-local-host.md` §1, §5.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Persistent native Windows sessions (Priority: P1)

On Windows the owner opens sessions on "This computer" running PowerShell, cmd, Git Bash or a
Windows-native agent CLI. Closing the desktop app or CLI leaves them running; reopening reattaches
exactly, with status.

**Why this priority**: Completes "every machine is a host" on the owner's primary client OS.

**Independent Test**: `divider new local --name w -d -- powershell -NoLogo -Command "1..600 | % { $_; Start-Sleep 1 }"`,
close all Divider windows, five minutes later `divider attach local w` shows the counter still going
with full history.

**Acceptance Scenarios**:

1. **Given** no daemon running, **When** the owner targets `local` on Windows, **Then** a daemon of the client's exact version starts in the background and the command succeeds.
2. **Given** native sessions, **When** every Divider window and command is closed, **Then** the sessions keep running until logoff or explicit end.
3. **Given** a reattach, **When** it completes, **Then** screen, history and status are restored as on other hosts.
4. **Given** the desktop on Windows, **When** the owner opens a terminal on "This computer", **Then** it is a persistent daemon session, and the old throw-away PowerShell pane no longer exists.

---

### User Story 2 - Faithful terminal stream on Windows (Priority: P1)

Programs in native sessions look and behave as in Windows Terminal: colours, Unicode, full-screen
programs, extended keyboard, mouse; agents can detect status support; sessions do not stall at start.

**Why this priority**: A persistent session is useless if the stream is distorted.

**Independent Test**: Run the spec 001 workloads, `vim`/`nano` from Git Bash, and Claude Code for
Windows in a native session; screens match Windows Terminal; Claude Code reports status (or hooks
cover it).

**Acceptance Scenarios**:

1. **Given** a native session, **When** it starts, **Then** the shell prompt appears within 1 s (no multi-second stall waiting for terminal replies).
2. **Given** the spec 001 workloads replayed through a native session, **When** compared with Windows Terminal, **Then** the final screens match.
3. **Given** Claude Code for Windows, **When** it runs in a native session, **Then** its status is reported (program reports or session hooks, spec 003).

---

### User Story 3 - Windows as a host over SSH (Priority: P2)

From the Mac (or another PC), the owner adds the Windows machine as an SSH host (Windows' built-in
OpenSSH server) and works with its native sessions exactly like with the VPS: install on first
connect, persistent sessions, reattach.

**Why this priority**: Requested by the owner; makes the PC reachable from the laptop or phone.

**Independent Test**: On the Mac: `divider connect winpc` installs Divider on the PC; open a session,
close the Mac's lid, reopen, reattach.

**Acceptance Scenarios**:

1. **Given** a Windows machine with OpenSSH server, **When** a client connects for the first time, **Then** the Windows binary is installed in the user's profile over the same connection, verified, and a session opens, whichever default shell the SSH server uses.
2. **Given** an SSH disconnect, **When** the client reconnects, **Then** the Windows sessions are intact.

---

### User Story 4 - Elevated sessions kept apart (Priority: P3)

When Divider runs with administrator rights, its sessions are separate from normal ones: a normal
client can neither see nor control elevated sessions, and the owner can tell which is which.

**Why this priority**: Prevents an unelevated process from typing into an administrator shell.

**Independent Test**: Start an elevated Divider and a normal one; each lists only its own sessions;
the elevated one is clearly marked.

**Acceptance Scenarios**:

1. **Given** an elevated daemon, **When** a normal client connects, **Then** it reaches only the normal daemon.
2. **Given** both kinds, **When** the desktop lists hosts, **Then** an elevated host is shown separately and marked.

---

### Edge Cases

- Logoff, sign-out or reboot: sessions end (no persistence across logoff); the next connect reports lost sessions.
- Programs that need a real console window (rare legacy tools): run, with a documented limitation if output differs.
- ConPTY files missing or damaged next to the binary: the daemon refuses to start sessions with a clear error rather than silently using the system console host.
- Windows Defender/SmartScreen on first launch of the daemon: clear guidance, no silent failure.
- Ctrl+C, Ctrl+Break and closing a session reach the right process tree; killing a session ends all its child processes.
- Paths with spaces and non-ASCII user names.
- Windows on ARM: arm64 build and matching ConPTY files.
- SSH server default shell cmd vs PowerShell: bootstrap works with both.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: The daemon MUST run natively on Windows 11 (x64, arm64) with the same protocol, per-version instances and single-instance locking as on other hosts, reachable locally only by the same user.
- **FR-002**: Starting the daemon MUST detach it from the starting client so it survives the client's exit; sessions end at logoff.
- **FR-003**: Native sessions MUST use the ConPTY build shipped with Divider (1.25, `conpty.dll` + `OpenConsole.exe`), refusing to fall back silently to the system console host.
- **FR-004**: The daemon MUST answer terminal queries needed at session start so sessions never stall, and handle the status probe as in spec 003.
- **FR-005**: Ending a session MUST terminate its whole process tree; interrupt keys MUST reach the foreground program.
- **FR-006**: The desktop's throw-away local PowerShell pane MUST be removed; "This computer" on Windows opens native persistent sessions (and WSL distros, spec 006).
- **FR-007**: A Windows machine with OpenSSH server MUST be usable as an SSH host: first-connect install into the user profile over the same connection (works with cmd or PowerShell as the server's default shell), verification, persistent sessions, reattach.
- **FR-008**: Elevated daemons MUST be separate from normal ones (distinct endpoint), invisible to unelevated clients, and marked in listings.
- **FR-009**: `local` in the CLI MUST target the native Windows host on Windows (replacing spec 006's interim error).

### Key Entities

- **Windows host**: native daemon instance per user, version and elevation level.
- **ConPTY bundle**: the shipped `conpty.dll` + `OpenConsole.exe` pair, version-pinned, verified at start.
- **Session process tree**: all processes of a session, ended together.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Native sessions survive closing all Divider windows and commands in 10 of 10 trials; reattach is exact (spec 002 suite adapted to Windows passes).
- **SC-002**: A new native session shows its prompt within 1 s.
- **SC-003**: The spec 001 workloads replayed through native sessions produce the same final screens as in Windows Terminal.
- **SC-004**: First connect to a Windows SSH host installs and opens a session within 30 s on a 20 Mbit/s link; later connects within 2 s.
- **SC-005**: An unelevated client never reaches an elevated daemon (tested both ways).
- **SC-006**: Killing a session leaves no orphaned processes (checked with the process list) in 20 of 20 trials.

## Assumptions

- Verification of Windows behaviour happens on the owner's PC; the VPS cross-builds and unit-tests platform-independent logic.
- Microsoft's ConPTY NuGet package (MIT) may be redistributed with Divider; its licence is included.
- Persistence across logoff/reboot (resume) is part of M3, not this spec.
- Spec 006 (local host, WSL) and spec 003 (status) are merged first.
