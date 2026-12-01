# Feature Specification: Screenshot Paste

**Feature Branch**: `012-screenshot-paste`

**Created**: 2026-12-01

**Status**: Draft

**Input**: Integrator brief: "Spec 012 — screenshot paste. Owner decisions round 11 #1–2: Ctrl+V /
Alt+V with an image (and no text) in the clipboard are intercepted, configurable; plus
Ctrl+Shift+V, right click and dropping a file on a pane. The file is uploaded over a spec 009 byte
stream kind `paste.put` (a subset of spec 015's future upload) into `~/.divider/paste/<session>/`
on the host, outside the repository, private to the owner; the agent receives the path, formatted
for its kind (spec 003). Retention 24 h and 1 h after the session ends, at most 512 MB per host.
For the TUI, `divider paste` runs on the owner's PC. Paste without Enter needs its own RPC. Pastes
survive a daemon handover." Research: docs/research-extras.md, section "Screenshot paste".

## Context

The owner's agents run on servers. Every agent's own image paste (Claude Code Ctrl+V / Alt+V,
Codex, omp) reads the clipboard of the machine the agent runs on; over SSH there is none, so
pasting a screenshot into a remote agent fails today, and no terminal protocol carries a clipboard
image across SSH in the terminals the owner uses (research R1). What every agent accepts is a
pasted path to an image that exists on its own machine. Divider already has the one connection
that can carry the bytes (spec 009 streams) and knows which agent runs in each session (spec 003).

## Clarifications

### Session 2026-12-01

The owner is reachable only through the integrator; answers come from docs/decisions.md round 11
(#1, #2), the research's recommendations, and conservative defaults. Recorded again in
research.md "Decisions".

- Q: When exactly are Ctrl+V and Alt+V taken over? → A: Only when the clipboard holds an image or copied files and no text; otherwise the key reaches the program exactly as today. One desktop setting turns the takeover off; the dedicated paste gestures (Ctrl+Shift+V, Shift+Insert, right click, Cmd+V on macOS) always handle images.
- Q: Should Divider downscale or re-encode screenshots? → A: No downscaling (agents resize themselves). Only clipboard formats agents cannot read (BMP/DIB, TIFF) are converted to PNG. Images are limited to 20 MiB, other dropped files to 100 MiB.
- Q: Where do files go, and how is a session's folder named? → A: Under the owner's Divider directory on the host (`~/.divider/paste/`, `%USERPROFILE%\.divider\paste\` on Windows hosts), one folder per session named by the daemon's lineage and the session id, because session ids restart with each fresh daemon and several daemons of one user can run at once (spec 009). Never inside a repository or worktree.
- Q: Are retention values configurable? → A: No. Round 11 #2 fixes them: 24 h after upload, 1 h after the session ends, at most 512 MiB per host (oldest evicted first).
- Q: What text does the agent receive? → A: The absolute host path, quoted only when it needs quoting, followed by one space; `@path` for omp; several files become several separate pastes (Codex attaches only a single pasted path). The daemon of the session chooses the format, so every client pastes the same text.
- Q: Is Enter pressed? → A: Never. The path lands in the agent's prompt draft; the owner finishes the message.
- Q: Which session does `divider paste` target without a name? → A: The session the owner last typed into on that host.
- Q: TUI over SSH (e.g. in Windows Terminal) — can the TUI paste images itself? → A: No: it runs on the server and cannot see the PC's clipboard. The owner runs `divider paste` on the PC; when the TUI receives a pasted path that only exists on the owner's computer, it shows a hint with the command. Clipboard shims and terminal clipboard protocols are later work.
- Q: Does an update (daemon handover) affect pastes? → A: Pasted files stay at their paths and keep their retention; an upload cut by the handover is restarted by the client once it reconnects; nothing is pasted twice.
- Q: Who handles a drop on a pane versus the file explorer? → A: This spec handles drops onto terminal panes; drops onto the explorer belong to spec 015.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Paste a screenshot into a remote agent (Priority: P1)

The owner takes a screenshot (Win+Shift+S), focuses a desktop pane where Claude Code runs on a
VPS, and presses Ctrl+V (or Alt+V, Ctrl+Shift+V, or right-clicks). The image is copied to the VPS
and the agent's prompt receives the image's path in the form that agent attaches as an image. The
owner types the rest of the message and presses Enter. Text in the clipboard pastes exactly as
before.

**Why this priority**: This is the reason for the feature: the owner shows agents screenshots many
times a day and today cannot do it for remote agents.

**Independent Test**: With an agent session on a remote host, copy an image, press Ctrl+V in its
pane: the agent shows the image as attached; the file exists on the host under the paste folder;
with text in the clipboard, Ctrl+V sends the same bytes to the program as before the feature.

**Acceptance Scenarios**:

1. **Given** a focused pane of a session on any host and an image (no text) in the clipboard, **When** the owner presses Ctrl+V, Alt+V, Ctrl+Shift+V, Shift+Insert, or right-clicks in the pane (Shift+right-click while the program uses the mouse), **Then** the image is stored on the session's host and the agent's prompt receives its path, without Enter.
2. **Given** text in the clipboard (with or without an image), **When** the owner presses Ctrl+V or Alt+V, **Then** the key reaches the program exactly as without this feature; Ctrl+Shift+V pastes the text as today.
3. **Given** the setting "image paste on Ctrl+V / Alt+V" turned off, **When** the owner presses Ctrl+V with an image in the clipboard, **Then** the key reaches the program unchanged, and Ctrl+Shift+V still pastes the image.
4. **Given** Claude Code, Codex, omp, a shell and an unknown program, **When** an image is pasted into each, **Then** each receives the text form defined for it (path for Claude Code, Codex, shells and unknown programs; `@path` for omp), quoted when the path contains spaces.
5. **Given** an image in a format agents cannot read (BMP from the Windows clipboard, TIFF on macOS), **When** it is pasted, **Then** a PNG is stored instead; an unsupported format (e.g. SVG) is refused with a message.
6. **Given** an upload that takes longer than a moment, **When** it runs, **Then** the pane shows its progress and the owner can cancel it (button or Esc); nothing is pasted after a cancel.
7. **Given** an image larger than 20 MiB, **When** the owner pastes it, **Then** nothing is uploaded and a message states the size and the limit.
8. **Given** a session that ended, or belongs to an older Divider that cannot receive pastes, **When** the owner pastes an image into it, **Then** nothing is pasted and a message says why.

---

### User Story 2 - Drop files onto a pane (Priority: P2)

The owner drags one or more files (a screenshot from the desktop, a PDF, a log) from Explorer onto
a pane. Each file is copied to the session's host and its path is pasted into the agent's prompt.

**Why this priority**: Same need as Story 1 for images already saved as files and for other
documents; reuses Story 1's path.

**Independent Test**: Drop two image files and one text file onto a pane of a remote agent: three
files exist on the host, three separate pastes arrive in order.

**Acceptance Scenarios**:

1. **Given** a pane, **When** the owner drags files over it, **Then** the pane shows that dropping will paste them into that session.
2. **Given** a drop of several files, **When** it completes, **Then** each file is stored and pasted as a separate paste, in the order of the drop.
3. **Given** a drop that includes a folder or a file over 100 MiB (20 MiB for images), **When** it happens, **Then** that item is refused with a message and the others proceed.
4. **Given** files copied in Explorer (Ctrl+C on files) and no text in the clipboard, **When** the owner pastes into a pane, **Then** they are handled as a drop.

---

### User Story 3 - Paste from the owner's computer into a TUI session (Priority: P2)

The owner works in the TUI over SSH in Windows Terminal. They take a screenshot and run
`divider paste --host vps` in a local terminal on the PC (or give file paths). The image goes to
the session they last typed into, and its path appears in the agent's prompt in the TUI. If they
drop a file into the TUI instead, the TUI explains that the path exists only on their computer and
shows the command to run.

**Why this priority**: The TUI cannot read the PC's clipboard; this gives TUI users the same result
with one command.

**Independent Test**: With a TUI attached to an agent on the VPS, run `divider paste --host vps
shot.png` on another machine: the path appears in that agent's prompt; with an image in the PC's
clipboard and no file, the clipboard image is pasted.

**Acceptance Scenarios**:

1. **Given** an image in the computer's clipboard, **When** the owner runs `divider paste --host H`, **Then** the image is stored on H and pasted into the session on H the owner last typed into, and the command prints the session and path.
2. **Given** file arguments, **When** the owner runs `divider paste --host H FILE…`, **Then** each file is stored and pasted in order.
3. **Given** `--to SESSION`, **When** the command runs, **Then** that session is the target.
4. **Given** text only or nothing in the clipboard, **When** the command runs without files, **Then** it fails with a message and pastes nothing.
5. **Given** a TUI receiving a paste that consists only of paths that exist on the owner's computer and not on the host, **When** it arrives, **Then** the paste is passed on unchanged and the TUI shows a hint with the `divider paste` command to run on the computer.

---

### User Story 4 - Pasted files stay private, temporary and out of the repository (Priority: P2)

Pasted screenshots can contain secrets. They are stored readable only by the owner, never inside
a project, removed 24 hours after upload or one hour after their session ends, and never take more
than 512 MiB of a host's disk. An update of Divider (daemon handover) does not lose or duplicate
them.

**Why this priority**: Without cleanup the paste folder grows forever and leaks screenshots;
without the repository rule a screenshot could end up in a commit.

**Independent Test**: Paste into a session, end it, advance time: the folder is gone after an
hour; paste files totalling more than 512 MiB: the oldest disappear; check permissions and that no
file is under the session's working directory; hand over the daemon: files keep their paths and
retention.

**Acceptance Scenarios**:

1. **Given** a paste, **When** it is stored, **Then** it is outside every repository and working directory, in a folder only the owner can open, as a file only the owner can read.
2. **Given** a pasted file, **When** 24 hours pass since its upload, **Then** it is deleted (within 10 minutes) whether or not its session still runs.
3. **Given** a session with pasted files, **When** the session ends, **Then** its folder is deleted one hour later (within 10 minutes).
4. **Given** stored pastes close to 512 MiB, **When** a new paste would exceed it, **Then** the oldest pastes on that host are deleted first until it fits; if it still cannot fit, the paste is refused.
5. **Given** pasted files and a daemon handover, **When** the new build takes over, **Then** the files keep their paths and deadlines, and a session that ends afterwards still has its folder removed an hour later.
6. **Given** an upload in progress when a handover or a reconnect happens, **When** the client reconnects to the same session set, **Then** the upload restarts once by itself and the path is pasted exactly once; a partially received file never remains.

### Edge Cases

- The clipboard holds both text and an image (e.g. copied from a browser): text wins, as today.
- Two images pasted quickly into one pane: uploaded and pasted in order; neither is lost.
- The owner keeps typing while an upload runs: the path is pasted where the cursor is when the upload finishes.
- The session's program exits during the upload: the file is stored (and removed an hour later); the paste fails with "session ended".
- The pane's host disconnects mid-upload: the client waits up to 30 s for the reconnect and restarts the upload once; otherwise it reports the failure and pastes nothing.
- A relayed session of an older daemon on the same host (spec 009) or a helper session on another host (spec 011): the paste reaches the daemon that owns the session; if that daemon is too old, the paste is refused with a message.
- A Windows host whose profile path contains spaces: the pasted path is quoted for that host.
- A WSL host: the path is a Linux path inside the distribution.
- The paste folder on the host was replaced by a symbolic link or is not owned by the owner: pastes are refused rather than written elsewhere.
- The host disk is full: the paste fails with the host's error; no partial file remains.
- The same image pasted twice in the same second: one file; both pastes name it.
- Several daemons of the owner on one host (old and new builds, elevated and normal on Windows): their folders never collide; each daemon only applies the "session ended" rule to its own sessions; age and size limits apply to all.
- No daemon runs on the host for a while: overdue files are removed at the next daemon start.
- `divider paste` on a machine without a clipboard (a server without a display): clear message to run it on the computer where the screenshot was copied.
- An agent copies the pixels into its own transcript (Claude Code, Codex): Divider's deletion does not remove those copies (documented).

## Requirements *(mandatory)*

### Functional Requirements

**Storing pastes on the host**

- **FR-001**: The daemon MUST accept a paste upload for a running session (the file's content, its kind — PNG, JPEG, WebP, GIF image, or any other file — its size, checksum, and optionally its original name) over the spec 009 byte stream of the session's connection, as stream kind `paste.put`, a subset of spec 015's upload.
- **FR-002**: The daemon MUST refuse uploads over 20 MiB for images and 100 MiB for other files before receiving data, and MUST refuse images whose content does not match the declared image kind.
- **FR-003**: The daemon MUST write the upload to a temporary file and make it visible under its final name only after its size and checksum match; a cancelled, failed or interrupted upload MUST leave no file behind.
- **FR-004**: Files MUST be stored under the owner's Divider directory on the session's host, in a folder per session that cannot collide between daemons or daemon restarts, never inside a repository, worktree or the session's working directory. Folders MUST be accessible only by the owner (Unix: folders 0700, files 0600) and the daemon MUST refuse to write if the paste folder is a symbolic link or not owned by the owner.
- **FR-005**: File names MUST be derived from the upload time and checksum, plus the sanitised original name when given (no path components, no characters outside a safe set, bounded length); image files MUST carry the extension of their kind.
- **FR-006**: After storing, the daemon MUST answer with the absolute path on the host and the text to paste for that session (FR-012).

**Pasting**

- **FR-007**: The protocol MUST offer pasting text into a session without pressing Enter: encoded like any paste (bracketed when the program enabled it, control characters neutralised), written without waiting for readiness, the owner's draft or a blocked state, and never between a pending send's paste and its Enter; it fails only for a missing session, an exited program, invalid text, or an unreachable owning daemon.
- **FR-008**: Pasting via FR-007 and typing in an attached client MUST record the time of the owner's last input per session, exposed in the session list, so a client can target the session the owner last typed into.
- **FR-009**: The desktop MUST start an image paste from Ctrl+V and Alt+V (Ctrl+V on macOS) only when the clipboard holds an image or copied files and no text, and when the setting is on (default on); in every other case these keys MUST reach the program unchanged.
- **FR-010**: The desktop's paste gestures (Ctrl+Shift+V, Shift+Insert, right click and Shift+right click per spec 001, Cmd+V on macOS) MUST paste text as today and otherwise paste the clipboard's image or copied files.
- **FR-011**: The desktop MUST paste files dropped onto a terminal pane (each file separately, in order; folders refused), showing the drop target while dragging.
- **FR-012**: The pasted text MUST be the absolute host path, quoted only when the host's shell would need it (POSIX quoting on Unix hosts, double quotes on Windows hosts), followed by one space; for omp it MUST be `@` followed by the path; the choice MUST follow the session's identified agent (spec 003) at the time of the upload and live in one place.
- **FR-013**: Several files from one gesture MUST become separate pastes, in order; a failure stops the remaining files and reports which were pasted.
- **FR-014**: Clipboard images in BMP/DIB or TIFF MUST be converted to PNG before upload; PNG, JPEG, WebP and GIF MUST be uploaded unchanged; other image formats MUST be refused with a message. No image is resized.
- **FR-015**: While an upload runs for longer than 300 ms, the pane MUST show its progress and offer cancel (button and Esc); failures MUST be reported with their reason; size limits MUST be checked before uploading.
- **FR-016**: The CLI MUST offer `divider paste` that, run on the owner's computer, takes files given as arguments, or else the clipboard's copied files or image, uploads them to the target host and pastes them into a named session or, by default, the session the owner last typed into on that host.
- **FR-017**: The TUI MUST pass pastes on unchanged and, when a paste consists only of paths that exist on the owner's computer but not on the host, show a hint with the `divider paste` command.

**Housekeeping**

- **FR-018**: Pasted files MUST be deleted 24 hours after upload, and a session's folder one hour after the session ends (its program exited or it was removed), each within 10 minutes of the deadline while a daemon runs, and at the next daemon start otherwise.
- **FR-019**: The pasted files on a host MUST NOT exceed 512 MiB in total after any upload completes: before accepting an upload the daemon deletes the oldest pasted files until the new one fits, and refuses the upload if it cannot.
- **FR-020**: Each daemon MUST apply the "session ended" rule only to its own sessions; the age and size rules apply to the whole paste folder; concurrent cleanup by several daemons MUST be safe.

**Updates, relays, compatibility**

- **FR-021**: Pasted files, their deadlines and the per-session last-input time MUST survive a daemon handover (spec 009); an upload interrupted by a handover or reconnect MUST restart once after the client reconnects to the same session set and paste exactly once; a paste request cut by a handover MUST be retried once.
- **FR-022**: Uploads and pastes for sessions shown through another daemon (spec 009 relayed sessions, spec 011 helpers on other hosts) MUST be carried to the daemon that owns the session, which stores and formats them; if that daemon does not support pastes, the paste MUST be refused with a message naming it.
- **FR-023**: Everything in this feature MUST be behind one protocol capability; clients MUST NOT start an upload when it is not negotiated and MUST say the host's Divider is too old.
- **FR-024**: The daemon MUST NOT log file contents; logs carry only session, size and outcome.

### Key Entities

- **Paste upload**: one file sent for one session: kind, size, checksum, optional original name; ends stored or not at all.
- **Paste file**: a stored file on the host: path, upload time, size; deleted by age, session end or the size cap.
- **Session paste folder**: all paste files of one session of one daemon lineage; carries the session's end time once it ended.
- **Paste text**: what the agent receives for one file, chosen by the session's agent and host.
- **Last input time**: per session, when the owner last typed or pasted into it.
- **Image paste setting**: desktop preference controlling the Ctrl+V / Alt+V takeover.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: A 1 MiB screenshot pasted into a remote session appears as a path in the agent's prompt within 1.5 s of the key press over a link with 100 ms round trip and 20 Mbit/s (measured on the owner's PC → VPS; in tests, under 500 ms over the local throwaway sshd).
- **SC-002**: With text or nothing image-like in the clipboard, 100% of Ctrl+V and Alt+V presses deliver the same bytes to the program as before this feature (automated test of the key routing).
- **SC-003**: During a 100 MiB file upload, keystroke echo in another pane of the same host stays within 2× of its median without the upload (spec 009 SC-004 holds with a real kind).
- **SC-004**: In automated tests with a controllable clock, every file is gone within 10 minutes of its deadline (24 h after upload, 1 h after session end) and the paste folder never exceeds 512 MiB after an upload completes.
- **SC-005**: In automated tests, 0 paste files are created inside the session's working directory or any repository, and 100% of paste folders and files on Unix have modes 0700 and 0600.
- **SC-006**: In the owner's test, a pasted screenshot is attached as an image by Claude Code and by Codex on 10 of 10 tries each, on a Linux VPS and on the Windows host.
- **SC-007**: In an automated handover test, 100% of pasted files keep their paths and remain deleted on schedule afterwards, and an upload interrupted by the handover ends with exactly one paste.

## Assumptions

- Spec 009 is in place: streams, capability negotiation, lineage, handover and the relay of other daemons; spec 011's host links reuse the same relay and forwarding table. This spec adds the first production stream kind and extends the relay to carry it (contracts/protocol.md).
- Spec 015 (files, transfers) will define the general upload; `paste.put` uses the same receive-verify-rename rules and reply shape so 015 extends them instead of adding a second convention. Drops onto the explorer are 015's.
- The agent kind comes from spec 003's identified agent; the per-agent text rules are heuristics that agents may change between versions; the plain path remains a fallback every agent can open with its read tool.
- Agents (Claude Code, Codex) copy pasted pixels into their own transcripts; Divider's deletion does not reach those copies. The quickstart documents this.
- Retention values are fixed (round 11 #2); no setting.
- Clipboard shims for agents' own Ctrl+V on the host (`xclip`/`wl-paste` replacements) and terminal clipboard protocols (OSC 5522) are out of scope (v2 in the research).
- The TUI running on the owner's computer (`divider tui --host`) gets the hint and `divider paste`, not its own clipboard upload.
