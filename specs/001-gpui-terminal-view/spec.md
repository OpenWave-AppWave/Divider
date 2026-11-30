# Feature Specification: GPUI Terminal View Spike (Windows-first)

**Feature Branch**: `001-gpui-terminal-view`

**Created**: 2026-11-30

**Status**: Draft

**Input**: User description: "M0 spike 001: a live terminal in the native Divider desktop window on Windows 11 — remote VPS shell, replayable workloads and a local Windows shell — rendered with the Pryzmat glass look, plus a benchmark that decides ADR-004 (GPUI vs fallback Tauri 3 + CEF)."

## Context

Milestone M0 exists to retire the biggest technical risk before building the product: can a native,
lightweight desktop window show terminals as fast and as correctly as the best terminal emulators, on
the owner's primary machine (Windows 11), while being built entirely on the Linux development server?
The outcome of this spike is a recorded go / no-go for ADR-004. It is a spike: no persistence, no
daemon, no agent features (those belong to spec 002 and later milestones).

## Clarifications

### Session 2026-11-30

- Q: Where do remote-terminal bytes come from before spec 002's proxy exists? → A: 001 starts on replay files and the local shell; the remote pane and the echo-latency test (SC-003) connect through spec 002's proxy once it is ready — no throwaway relay.
- Q: Automatic pane grid only, or interactive layout? → A: Full dock layout from the start (tabs, splits, resizing, dragging panes).
- Q: How do copy and paste work, given Ctrl+C interrupts programs? → A: PuTTY style — selecting copies immediately, right-click pastes; Ctrl+Shift+C/V also work; Ctrl+C always goes to the program.
- Q: Native Windows title bar or Divider's own glass title bar? → A: Own glass title bar holding the dock tabs and window buttons, with Snap Layouts, dragging and double-click maximize.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Live remote terminal in the desktop window (Priority: P1)

The owner downloads the Windows build produced on the VPS, starts it, and gets a terminal connected to
a shell on the VPS. They work in it as in any terminal: run commands, use full-screen programs
(an editor, `htop`, Claude Code, omp), resize the window, scroll back, select and copy text, paste.

**Why this priority**: Without a correct, responsive terminal there is no Divider; everything else
builds on this view.

**Independent Test**: Start the app on Windows 11, connect to the VPS, run `htop`, `vim`, and an agent
CLI for 10 minutes; nothing renders wrong, input never lags noticeably, resizing reflows correctly.

**Acceptance Scenarios**:

1. **Given** the app is started on Windows 11 and the VPS is reachable over SSH, **When** the owner opens a remote terminal, **Then** an interactive VPS shell appears within 3 seconds of authentication.
2. **Given** a full-screen program is running, **When** the owner resizes the window or moves it to a monitor with different scaling, **Then** the program redraws to the new size with no leftover artifacts.
3. **Given** output with colours, bold/italic/underline, wide characters (CJK, emoji) and Polish diacritics, **When** it is displayed, **Then** every cell matches the same output shown in Windows Terminal.
4. **Given** text on screen or in scrollback, **When** the owner selects it with the mouse, **Then** the clipboard immediately holds exactly that text; **When** the owner right-clicks or presses Ctrl+Shift+V, **Then** the clipboard is pasted, as one bracketed paste when the program asked for it; Ctrl+C always reaches the program.
5. **Given** a program that requests extended keyboard reporting or mouse reporting, **When** the owner presses modified keys or clicks/scrolls, **Then** the program receives the corresponding events.

---

### User Story 2 - Benchmark and go / no-go gate (Priority: P1)

The owner runs a benchmark mode that replays standard workloads and a few live ones, and gets a report
comparing Divider against fixed thresholds and against Windows Terminal on the same machine. The
report decides whether the native UI direction stands (ADR-004) or the fallback is triggered.

**Why this priority**: This decision is the reason M0 exists; building further on an unproven
renderer would waste the whole roadmap if it fails.

**Independent Test**: Run the benchmark command on the owner's PC; it finishes unattended and writes a
report with pass/fail per criterion and a single overall verdict.

**Acceptance Scenarios**:

1. **Given** the benchmark mode is started, **When** it completes, **Then** it has run every workload in the suite (dense cells, scrolling, unicode, synchronized output, 100 MB dump, agent TUI session, 20-pane layout, idle) and written a human-readable summary plus a machine-readable result file.
2. **Given** a recorded workload file, **When** it is replayed twice, **Then** the terminal ends in an identical screen state both times (deterministic replay).
3. **Given** the report, **When** any gate criterion fails, **Then** the summary names the failing criterion, the measured value and the threshold.

---

### User Story 3 - Pryzmat glass baseline (Priority: P2)

The window looks like Divider from the first build: a translucent Acrylic backdrop on Windows 11,
tinted glass panes in the Pryzmat palette, the spectral edge on the focused pane, the bundled fonts,
and dark or light following the Windows setting, switching live.

**Why this priority**: The glass look has real rendering cost and real readability risk; measuring it
now (inside the same benchmark) avoids a surprise later. It is P2 because the gate can be judged on an
opaque window if needed.

**Independent Test**: Open the app over a busy desktop wallpaper, toggle Windows dark/light mode and
"Transparency effects"; the backdrop, palette and fallback behave as described in `DESIGN.md`.

**Acceptance Scenarios**:

1. **Given** Windows 11 with transparency effects on, **When** the window is shown, **Then** the desktop is visible, blurred, behind the window chrome and stays blurred after the first frame and after resize.
2. **Given** transparency effects are off, or the session is a Remote Desktop session, **When** the window is shown, **Then** it renders opaque with the same layout and colours, without errors.
3. **Given** the window is open, **When** the owner switches Windows between dark and light, **Then** the app switches palette within one second, without restart.
4. **Given** several panes, **When** focus moves, **Then** only the focused pane shows the spectral edge.
5. **Given** the window on Windows 11, **When** it is shown, **Then** the glass reaches the top edge: Divider's own title bar holds the dock tabs and window buttons; dragging moves the window, double-click maximizes, and hovering the maximize button offers Snap Layouts.

---

### User Story 4 - Local Windows shell (Priority: P3)

The owner can also open a terminal running a local Windows shell (PowerShell or cmd) in the same
window, as a secondary smoke test of the view on a local source.

**Why this priority**: Requested for the spike, but the product's main path is remote; local shells
on Windows go through the system pseudo-console, which alters the byte stream, so they are not part
of the performance gate.

**Independent Test**: Open a local PowerShell pane next to a remote pane; both work independently.

**Acceptance Scenarios**:

1. **Given** the app is running, **When** the owner opens a local shell pane, **Then** a working PowerShell prompt appears and accepts input.
2. **Given** a local and a remote pane, **When** the local shell exits, **Then** only that pane shows an "exited" state; the remote pane is unaffected.

---

### Edge Cases

- Remote connection drops mid-session: the pane shows a clear "disconnected" state and stops accepting input; it does not freeze the window. (Reconnect and restore are spec 002.)
- A flood of output while the window is minimized or the pane is hidden: output keeps being consumed, memory stays bounded, the screen is correct when shown again.
- Invalid UTF-8, binary garbage, extremely long lines without newlines, very wide windows (500+ columns).
- Combining characters, zero-width joiners, emoji sequences, right-to-left text (rendered, not necessarily shaped perfectly).
- Programs emitting sequences the view does not support (e.g. inline images): they are ignored without corrupting the screen.
- Rapid resize (dragging the window edge): no crash, no lost output, final size correct.
- DPI change while streaming (dragging between monitors).
- Theme change while streaming.
- Acrylic unavailable (Windows 10, Remote Desktop, battery saver, transparency effects off).
- Clean Windows 11 machine without developer tools or extra runtimes.
- A program has mouse reporting on: plain clicks and right-clicks go to the program; Shift+drag selects (and copies) and Shift+right-click pastes.
- Dragging a pane onto another dock area while it streams output: no lost output, pane keeps its scrollback.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: The terminal view MUST render a VT byte stream correctly: colours (16, 256, truecolor), text attributes, wide and combining characters, cursor shapes, alternate screen, scroll regions, and synchronized output.
- **FR-002**: The view MUST keep at least 10,000 lines of scrollback per pane, scrollable with mouse wheel and keyboard.
- **FR-003**: The view MUST deliver keyboard input with modifiers, extended keyboard reporting when the program requests it, bracketed paste, focus events and mouse reporting.
- **FR-004**: Resizing a pane MUST propagate the new size to the program behind it.
- **FR-005**: Selecting text with the mouse MUST copy it to the clipboard immediately; right-click and Ctrl+Shift+V MUST paste; Ctrl+Shift+C MUST copy the current selection; Ctrl+C MUST always be delivered to the program.
- **FR-006**: The window MUST provide a dock layout with tabs, horizontal and vertical splits, resizable dividers and drag-to-rearrange panes, holding at least 20 panes at once, with keyboard and mouse focus switching.
- **FR-007**: A pane MUST be able to take its bytes from: (a) a remote shell reached through spec 002's proxy over the system SSH client, without a pseudo-console in between (available once that proxy exists), (b) a recorded workload file replayed deterministically, (c) a local Windows shell.
- **FR-008**: The app MUST provide a benchmark mode that runs the workload suite unattended and records frame time (mean, P95, dropped frames), CPU usage, memory, throughput wall time and keystroke echo latency, writing a summary and a machine-readable result file.
- **FR-009**: The workload suite MUST include: dense cells, scrolling, unicode, synchronized output, a 100 MB text dump, a recorded agent TUI session, a 20-pane layout with 4 panes streaming, and idle.
- **FR-010**: On Windows 11 the window MUST use a translucent blurred backdrop that persists after the first frame, reaching the top edge through Divider's own title bar (dock tabs, window buttons, drag, double-click maximize, Snap Layouts), and MUST fall back to an opaque rendering when blur is unavailable.
- **FR-011**: Colours, glass levels, focused-pane edge and fonts MUST follow `DESIGN.md`; the terminal's 16-colour palette MUST be derived from the Pryzmat palette for both dark and light modes.
- **FR-012**: The app MUST follow the operating system's dark/light setting and switch live.
- **FR-013**: The Windows executable MUST be produced on the Linux build host and MUST run on a clean Windows 11 machine without installing additional runtimes or developer tools.
- **FR-014**: Code adapted from third-party projects MUST keep its licence notices and attribution.

### Key Entities

- **Pane**: one terminal surface with its size, scrollback, focus state and byte source.
- **Byte source**: where a pane's bytes come from and where its input goes — remote shell, replay file or local shell.
- **Workload**: a named, repeatable input (recorded file or scripted live run) with an expected final screen state where applicable.
- **Benchmark report**: per-workload measurements, thresholds, pass/fail, overall verdict, machine and build information.

## Success Criteria *(mandatory)*

### Measurable Outcomes

Measured on the owner's PC, release build. The frame budget targets a 144 Hz display (one frame ≈ 6.9 ms, two frames ≈ 13.9 ms) regardless of the owner's actual monitor, as the owner decided; the benchmark records the real refresh rate alongside the results.

- **SC-001**: Single 200×50 pane under output flood: mean frame time ≤ 6.9 ms and P95 ≤ 13.9 ms.
- **SC-002**: Dumping 100 MB of text completes in no more than 1.5× the time Windows Terminal needs on the same machine.
- **SC-003**: Keystroke echo latency under load ≤ 50 ms, measured on a remote pane through spec 002's proxy.
- **SC-004**: Recorded agent TUI session: fewer than 5% dropped frames.
- **SC-005**: 20 panes (about 100×30 each) with 4 streaming: P95 frame time ≤ 13.9 ms.
- **SC-006**: Idle window with 20 panes: CPU usage below 1%.
- **SC-007**: Memory ≤ 300 MB with 10 panes holding 10,000 lines of scrollback each.
- **SC-008**: Rendering correctness: the visual comparison checklist (US1 scenario 3) passes for every workload; zero crashes during the full benchmark and a 10-minute manual session.
- **SC-009**: The glass backdrop stays visible after first frame and resize on Windows 11, and the opaque fallback works with transparency effects off (US3).
- **SC-010**: The ADR-004 verdict (go, or fallback triggered) is recorded in `docs/decisions.md` with the report attached.

## Assumptions

- Technology under test is fixed by ADR-004 and the constitution: native GPU UI via `gpui-kit` 0.11, terminal engine `ghostty-vt` 0.9 (chosen for its documented Linux→Windows cross-build). The engine is vendored if upstream stalls.
- The published Windows UI backend cannot be cross-compiled from Linux as-is; it is vendored and patched locally to compile its shaders at application start (runtime compiler present on Windows 10/11) and to use the official Windows 11 Acrylic backdrop. No upstream PR (owner's decision).
- The terminal view is adapted from the Apache-2.0 terminal module of gpui-cn (itself derived from herdr and Muxy) rather than written from scratch, with attribution.
- The remote source uses spec 002's proxy over plain SSH pipes; until it exists, development and most of the gate run on replay files and the local shell. No persistence, reconnect or daemon logic in this spec.
- Local Windows shells go through the system pseudo-console, which alters the stream (drops inline images, answers some terminal queries itself); they are excluded from the performance gate.
- Program status reporting (OSC 7501) and its probe handling are out of scope (M1).
- Fonts: Instrument Sans (UI) and Monaspace Neon static faces (terminal), bundled; ligatures off in terminals. Polish coverage of Monaspace is verified during the spike.
- The owner runs the benchmark on their PC and sends back the result file; the VPS cannot execute Windows binaries.
- Benchmark comparisons use Windows Terminal (and WezTerm if installed) on the same machine.
