# Feature Specification: Divider TUI (server and over SSH)

**Feature Branch**: `005-server-tui`

**Created**: 2026-11-30

**Status**: Draft

**Input**: User description: "M1 spec 005: `divider tui` — a terminal UI that runs on the server (talking to the local daemon) or on a laptop (`divider tui --host vps`), showing live terminals in tabs and splits next to a sidebar of sessions with their agent status, mouse-first with a Ctrl+B prefix and a permanent hint bar, in the Pryzmat look. A simplified version of the desktop app, replacing tmux/herdr on the server."

## Context

The owner sometimes reaches a server from a phone, a borrowed machine or a plain SSH session, without
the desktop app. The TUI gives the same workspace there: every session on the host, which agent needs
attention, and live panes to work in. It is a client of the same daemon and protocol as the desktop
(constitution II), so sessions are shared: what the owner starts in the TUI is visible in the desktop
and vice versa. Herdr's TUI is the reference; its main criticism — users could not find how to leave
or what keys do — is addressed by a hint bar that is always visible.
Decisions: `docs/decisions.md` round 5 and ADR-005/013; look: `DESIGN.md` (TUI/CLI section);
research: `docs/research-m1.md` §4.

## Clarifications

### Session 2026-11-30

- Note (plan, 2026-11-30): spec 008 replaced the v0 "Pryzmat" look with "Obserwatorium" (ADR-016); "Pryzmat" in the input above means the current DESIGN.md system, the spectral edge became the catch-light and status bands became drawn marks.

- Q: Are tabs free-form or per-project spaces? → A: Spaces per project (the repository of the session's working directory, created automatically, renamable), with tabs per task inside a space; the sidebar groups sessions by space with a rolled-up status.
- Q: How does the TUI behave on small screens (phone, 80×24)? → A: Below about 100 columns the sidebar hides (opened by a key or click), splits collapse into a single pane with switching, and an inbox view (blocked and done sessions) is one key away.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Workspace of live panes (Priority: P1)

The owner runs `divider tui` on the server (or `divider tui --host vps` on a laptop) and gets a full
screen with a sidebar of sessions and a main area of live terminal panes in tabs and splits. They can
open a new session, split, switch focus with mouse or keys, zoom a pane, close a pane (detach, the
session keeps running) and quit the TUI (everything keeps running).

**Why this priority**: Without live panes the TUI is just a list.

**Independent Test**: Over SSH from Windows Terminal, run `divider tui`, open three sessions in two
splits and a second tab, run `htop` and Claude Code in them, quit, run `divider tui` again: the same
sessions are there, still running.

**Acceptance Scenarios**:

1. **Given** the TUI is started, **When** the owner creates a session or splits a pane, **Then** a live terminal appears and accepts input immediately.
2. **Given** several panes, **When** the owner clicks a pane or uses prefix + direction, **Then** focus moves there and only the focused pane shows the catch-light top edge.
3. **Given** a pane, **When** the owner closes it, **Then** the session keeps running and stays in the sidebar; **When** the owner quits the TUI, **Then** all sessions keep running.
4. **Given** full-screen programs in panes, **When** the TUI or a pane is resized, **Then** each program redraws to its new size.
5. **Given** the TUI is started again (same or another machine), **When** it opens, **Then** it restores the previous layout of tabs and panes for that host.

---

### User Story 2 - Sidebar: who needs me (Priority: P1)

The sidebar lists every session on the host with its name, agent, status mark (working, blocked,
done-unseen, error, idle, per DESIGN.md) and helper tree. A goto picker filters to blocked or done
sessions and opens one in the focused pane.

**Why this priority**: Status at a glance is the reason to use Divider over tmux.

**Independent Test**: With three agents running, one blocked, the blocked one is marked with the red-light diamond at
the top of the picker; opening it clears nothing until it is viewed; a done agent turns idle once its
pane was focused.

**Acceptance Scenarios**:

1. **Given** sessions with statuses, **When** the TUI shows the sidebar, **Then** each row shows its status mark and blocked rows show the agent's message on demand.
2. **Given** a status change on the host, **When** it happens, **Then** the sidebar updates within 200 ms without the owner doing anything.
3. **Given** the goto picker, **When** the owner filters by blocked or done, **Then** only those sessions are listed and choosing one shows it in the focused pane.

---

### User Story 3 - Discoverable keys, mouse-first (Priority: P1)

Everything works with the mouse (click to focus, drag dividers, scroll, click tabs and sidebar rows).
A bottom hint bar always shows the prefix (Ctrl+B) and the most useful next keys for the current mode,
including how to quit. `?` shows the full key map. The prefix is configurable.

**Why this priority**: The top complaint about herdr; the TUI must be usable on first launch.

**Independent Test**: A first-time user is asked to split a pane, switch to it and quit without
reading docs; they succeed using only the hint bar and mouse.

**Acceptance Scenarios**:

1. **Given** the TUI in any mode, **When** it is displayed, **Then** the hint bar shows the prefix, the main actions and how to quit.
2. **Given** the owner presses the prefix, **When** the TUI waits for the next key, **Then** the hint bar switches to the prefix actions.
3. **Given** a program in a pane wants the prefix key itself, **When** the owner presses the prefix twice, **Then** the program receives it.

---

### User Story 4 - Obserwatorium look in a terminal (Priority: P2)

The TUI follows the TUI rules of DESIGN.md: it does not paint the background (the terminal's own
transparency or blur shows through), uses the Obserwatorium palette in truecolor with a 256-colour fallback,
rounded borders, and the catch-light gradient on the focused pane's top border. Divider ships matching
colour schemes for Windows Terminal, Ghostty and WezTerm.

**Why this priority**: Brand and comfort; the TUI is fully usable without it.

**Independent Test**: Open the TUI in Windows Terminal with acrylic on, then in a 256-colour terminal;
both are readable; the shipped Windows Terminal scheme applies cleanly.

**Acceptance Scenarios**:

1. **Given** a truecolor terminal with transparency, **When** the TUI runs, **Then** the terminal background shows through behind chrome and panes.
2. **Given** a 256-colour terminal, **When** the TUI runs, **Then** colours map to the nearest palette entries and status remains distinguishable.
3. **Given** the shipped themes, **When** applied to Windows Terminal, Ghostty or WezTerm, **Then** they match the Obserwatorium palette.

---

### User Story 5 - Scrollback and copy (Priority: P3)

The owner scrolls a pane's history with the mouse wheel or a copy mode, selects text and copies it to
the local clipboard — also when the TUI runs on a remote server over SSH.

**Why this priority**: Needed for daily use; simple fallbacks exist (terminal's own selection with Shift).

**Independent Test**: Over SSH from Windows Terminal, select a line in a pane's history and paste it
into Notepad.

**Acceptance Scenarios**:

1. **Given** a pane with history, **When** the owner scrolls up, **Then** history is shown without disturbing the program; any key returns to live view.
2. **Given** a selection, **When** it is copied, **Then** the local clipboard receives it (through the terminal's clipboard escape when remote).

---

### Edge Cases

- Running inside tmux or another multiplexer: works; prefix clash is resolved by configuration; status and colours degrade gracefully.
- Small terminal (below ~100 columns, e.g. 80×24 or a phone): the sidebar hides and opens on a key or click, splits collapse to one pane with switching, and the inbox view (blocked and done sessions) is one key away.
- Many sessions (50+): sidebar scrolls; only visible panes stream full output.
- Connection drop when used with `--host`: panes show reconnecting and resume exactly (spec 002).
- Session killed elsewhere (desktop, CLI): its pane shows "ended" and the sidebar updates.
- Owner's terminal lacks mouse or extended keyboard support: keyboard-only paths work.
- Unicode width differences between the host terminal and panes: no corruption of borders.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: `divider tui` MUST run against the local daemon on the host and against a remote host with `--host`, using the spec 002 client and the spec 003 status feed.
- **FR-002**: The TUI MUST organise sessions into spaces per project (derived from the repository of the session's working directory, created automatically, renamable) with tabs per task inside each space, and show live terminal panes in those tabs and splits, with create, split, focus, zoom, resize, close (detach) and quit; sessions keep running after close and quit.
- **FR-003**: Panes MUST render with the same terminal engine as the daemon and desktop, honour the program's keyboard and mouse modes, and pass the prefix key through when pressed twice.
- **FR-004**: Only visible panes MUST stream full output; others receive status only.
- **FR-005**: The sidebar MUST list all sessions grouped by space (with each space's rolled-up status), each with name, agent, status mark, unseen-done marker and helper tree, updating live; a goto picker and an inbox view MUST filter by status (blocked, done) and open a session in the focused pane; below ~100 columns the sidebar hides and splits collapse to one switchable pane.
- **FR-006**: Focusing a session in a visible TUI pane MUST count as viewing it (spec 003 done → idle).
- **FR-007**: The TUI MUST be fully usable with the mouse and with the keyboard; a hint bar MUST always show the prefix, the current mode's main actions and how to quit; `?` MUST show the full key map; the prefix MUST be configurable (default Ctrl+B).
- **FR-008**: The TUI MUST follow DESIGN.md's TUI rules: no painted background, Obserwatorium truecolor with 256-colour fallback, rounded borders, catch-light edge on the focused pane only.
- **FR-009**: Divider MUST ship Obserwatorium colour schemes for Windows Terminal, Ghostty and WezTerm.
- **FR-010**: Layout (spaces, tabs, splits, which session in which pane) MUST be saved per host and restored on the next start, from any machine.
- **FR-011**: Scrollback MUST be browsable per pane; selections MUST be copyable to the local clipboard, including over SSH.

### Key Entities

- **Space**: a project (repository root or working directory), its display name, its tabs and rolled-up status.
- **Layout**: per host; spaces, tabs, split tree, pane → session mapping, focused pane, zoom state.
- **Pane view**: a session shown in a pane, its scroll position and selection.
- **Key map**: prefix, bindings, configurable by the owner.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Typing latency in a pane stays under 30 ms on the host and adds under 10 ms over the network round trip with `--host`.
- **SC-002**: With 20 sessions and 6 visible panes streaming, the TUI keeps CPU under 15% of one core on the VPS and redraws without visible tearing.
- **SC-003**: 4 of 5 first-time users complete "split, switch, quit" using only the hint bar and mouse.
- **SC-004**: Sidebar status changes appear within 200 ms of the daemon's status event.
- **SC-005**: Quitting and restarting the TUI restores the same layout and sessions in 100% of trials.
- **SC-006**: Screens in TUI panes match the desktop's for the spec 001 workloads (same engine, same final screen digest).

## Assumptions

- Builds on specs 002 and 003; reuses the desktop's terminal engine handling where it is not GUI-specific.
- Workspaces across several hosts in one TUI are M2 (one host per TUI in M1).
- Agent-level actions (run helpers, send, wait) stay in the CLI (spec 004); the TUI offers "new session with command" only.
- First-time-user trials (SC-003) are informal, run by the owner.
