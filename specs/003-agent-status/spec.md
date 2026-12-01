# Feature Specification: Agent Status (OSC 7501, hooks, screen fallback)

**Feature Branch**: `003-agent-status`

**Created**: 2026-11-30

**Status**: Draft

**Input**: User description: "M1 spec 003: every session on a host knows what its agent is doing — working, blocked on you (and why), done, idle, error — from the agent's own OSC 7501 reports first, Claude Code hooks second, and screen reading only as a last, clearly marked fallback. Status is visible in session listings and streamed live to every client; it is the base for `divider wait` (004) and the TUI sidebar (005)."

## Context

The owner runs many agents on many servers and needs to see, without opening each one, which agent is
waiting for them. Agents increasingly report their state through OSC 7501 (Claude Code, Codex, omp,
Pi, OpenCode, Copilot CLI…), but Claude Code only reports when its terminal answers a capability
probe before the standard device-attributes reply — today that answer depends on which terminal the
owner happens to be attached from. Gemini CLI and Cursor do not report at all. This spec makes the
daemon the single, authoritative owner of agent status for every session, independent of the client.
Decisions: `docs/decisions.md` round 5; research: `docs/research-m1.md`.

## Clarifications

### Session 2026-11-30

- Q: Do status hooks apply when the owner types `claude` in a plain shell inside a Divider session? → A: Yes — every Divider session has a small `claude` wrapper first on its PATH that adds the session-only hook settings and runs the real Claude Code; disableable in config.
- Q: What counts as "viewed" for done → idle? → A: The session was in the focused pane of a client whose window is visible, or the owner attached to it with the CLI; background attachments do not count.
- Q: May status tests run real agents on the owner's logged-in accounts? → A: Recorded byte streams for routine tests, plus a few short live runs with `claude` and `omp` (tiny prompts) whenever status handling changes; Codex, Pi and OpenCode are covered by recordings.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - See which agent needs me (Priority: P1)

The owner lists the sessions on a host and sees, for each one, the agent's state — working, blocked
(with the kind: permission, question or login, and the agent's message), done, idle or error — plus
where the information came from. This works the same whether nobody, one or several clients are
attached, and from any client terminal.

**Why this priority**: Knowing who is waiting is the core value of an agent workspace.

**Independent Test**: Start Claude Code, Codex and omp in three sessions, give each a task that ends
with a permission prompt; `divider list` shows all three as blocked/permission with their messages;
approve one, it shows working, then done.

**Acceptance Scenarios**:

1. **Given** an agent that reports program status, **When** it starts working, asks for permission, and finishes, **Then** the session's status goes working → blocked (permission, with message) → done, within one second of each report.
2. **Given** Claude Code started in a session while a client is attached from Windows Terminal, the desktop app or nothing at all, **When** Claude Code probes for status support, **Then** the daemon answers the probe first, Claude Code enables reporting, and the program never receives a second answer.
3. **Given** an agent reported working or blocked, **When** its process exits or the shell shows a new prompt, **Then** those states are cleared; done and error remain.
4. **Given** a session reported done, **When** the owner views that session in a client, **Then** done changes to idle (seen).

---

### User Story 2 - Live status for every client (Priority: P1)

Any client — CLI, TUI, desktop — can subscribe to status changes of all sessions on a host, without
attaching to them, and receives every change as it happens, plus the current state on subscribe.

**Why this priority**: The TUI sidebar, desktop inbox and `divider wait` all build on this.

**Independent Test**: Subscribe from one client, drive three agents from another; the subscriber sees
every transition in order, and after a reconnect it receives the current state of all sessions.

**Acceptance Scenarios**:

1. **Given** a subscribed client, **When** any session's status changes, **Then** the client receives the change within 200 ms.
2. **Given** a client reconnects after a drop, **When** it subscribes again, **Then** it first receives the current status of every session, then live changes.
3. **Given** a status change, **When** it is delivered, **Then** it carries a turn counter that increases each time the agent starts working, so a waiter can tell "finished the task I gave it" from "still on the previous one".

---

### User Story 3 - Claude Code gaps filled by hooks (Priority: P2)

When a session runs Claude Code, Divider adds session-only hooks (without touching the owner's own
settings files) that report prompt submitted, stop, notification and permission request — covering
cases where Claude Code's own reports are late or missing.

**Why this priority**: Claude Code is the owner's main agent and has known reporting gaps (stays
working during questions, reports done while background tasks run, nothing on Esc).

**Independent Test**: Start Claude Code in a session, press Esc mid-turn and answer a question
dialog; the status follows correctly; the owner's `~/.claude/settings.json` is byte-identical before
and after.

**Acceptance Scenarios**:

1. **Given** a Divider session, **When** Claude Code is started in it — directly as the session's program or typed in its shell — **Then** session-only hooks are active and the owner's settings files are not modified.
2. **Given** both a program report and a hook event about the same moment, **When** they disagree, **Then** the program's own report wins unless the hook event is newer.
3. **Given** the owner disabled hook injection in config or for a session, **When** Claude Code starts, **Then** it runs with exactly the command line the owner gave.

---

### User Story 4 - Inferred status for agents that do not report (Priority: P3)

For agents without program status (Gemini CLI, Cursor's agent), Divider infers working / blocked /
idle from the screen using per-agent rules shipped with Divider and overridable by the owner, and
always marks such status as inferred.

**Why this priority**: Fills the remaining gap, but screen rules are fragile, so they never override
real reports.

**Independent Test**: Replay recorded Gemini CLI sessions; inferred status matches the annotated
truth for at least 90% of transitions; the listing shows "inferred".

**Acceptance Scenarios**:

1. **Given** a session running an agent with a rule set and no program reports, **When** its screen matches a rule, **Then** the session shows that state marked as inferred.
2. **Given** the agent starts sending program reports, **When** the next report arrives, **Then** screen inference stops for that session.
3. **Given** an owner override file for an agent, **When** it is present, **Then** its rules replace the shipped ones for that agent without restarting the daemon.

---

### Edge Cases

- Malformed, oversized (> 4096 bytes) or flooding status sequences: ignored or rate-limited; never crash or bloat memory; at most 256 records per session (least recently updated evicted).
- Hierarchical records (an agent reporting sub-tasks with ids): kept per id; `clear` removes a subtree; the session's summary state rolls up (blocked > error > working > done > idle).
- Probe split across output chunks, or sent while a client's own terminal also answers: exactly one answer reaches the program, in order before device attributes.
- Status sequences inside the resume stream: exact resume (spec 002) still holds byte for byte for everything the client is meant to see.
- Agent killed by signal mid-turn: working cleared, exit shown.
- Agent running inside tmux inside a session: its reports may not pass through tmux; status falls back to inferred/none, no false state.
- Hook command missing (older Divider binary on PATH, sandboxed agent): status degrades to program reports only, with a log line.
- Daemon restart: statuses are rebuilt from scratch (sessions are lost anyway per spec 002).

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: The daemon MUST parse OSC 7501 program status reports (revision 0.4) from every session's output: states idle, working, done, blocked (kind permission/question/auth, message), error; optional progress, app, title, hierarchical ids, clear; size and record limits of the spec.
- **FR-002**: The daemon MUST answer the OSC 7501 capability probe of every session itself, immediately and in output order (before any device-attributes reply), regardless of how many clients are attached, and MUST ensure attached clients' terminals do not also answer it.
- **FR-003**: The daemon MUST clear working and blocked records when the program exits or a new shell prompt is marked (OSC 133 A), keep done and error, and clear everything on terminal reset (RIS).
- **FR-004**: Each session MUST expose a summary status (state, kind, message, progress, source, agent name, turn counter, last change time) in session listings.
- **FR-005**: Clients MUST be able to subscribe to status changes of all sessions without attaching, receiving the full current state first and then every change in order.
- **FR-006**: Status sources MUST be ranked: program reports > session-only hooks > screen inference; each status carries its source; a lower source never overrides a fresher higher one.
- **FR-007**: When Claude Code runs in a Divider session — as the session's program or started from its shell (via a `claude` wrapper placed first on the session's PATH) — it MUST get session-only hooks that report prompt-submit (working), stop (done), notification and permission request (blocked) to the daemon, without modifying any owner settings file; injection MUST be disableable globally and per session.
- **FR-008**: The daemon MUST identify the agent running in a session (from its reports, its command, or its foreground process) to pick screen rules and to display a name.
- **FR-009**: For identified agents without program reports, the daemon MUST infer status from per-agent screen rules (shipped for at least Gemini CLI and Cursor's agent), overridable from the owner's config directory and reloaded without restart; inferred status MUST be marked as such.
- **FR-010**: A done status MUST become idle once the session has been viewed after the done report: shown in the focused pane of a client whose window is visible, or attached with the CLI. Background attachments do not count.
- **FR-011**: Status handling MUST NOT break exact resume (spec 002): what a client receives on replay or snapshot equals what a never-disconnected client would have received.
- **FR-012**: The CLI MUST show the status in `divider list` and offer `divider status [session]` printing the summary and records (human-readable on a terminal, JSON when piped).
- **FR-013**: Sessions MUST run with a terminal environment that lets agents enable modern features (colour, extended keyboard, status probe) the same way they do in current terminals.

### Key Entities

- **Status record**: id path, state, kind, message, progress, app, title, source, updated time.
- **Session status**: summary rolled up from records + source + agent name + turn counter + seen flag.
- **Screen rule set**: per agent, ordered rules matching screen regions or the title to a state; shipped or owner-overridden.
- **Status subscription**: a client's live feed of all sessions' status on a host.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Live runs of Claude Code and omp (installed and logged in on the VPS, tiny prompts) and recorded streams of Codex, Pi and OpenCode show the correct sequence working → blocked → working → done in 100% of runs, both with no client and with a client attached.
- **SC-002**: In recorded probe tests (split chunks, attached clients answering), the program receives exactly one probe answer, before the device-attributes reply, in 100% of cases.
- **SC-003**: A subscribed client sees a status change within 200 ms of the agent emitting it.
- **SC-004**: The spec 002 exact-resume suite (100 cycles) still passes with status traffic in the workloads.
- **SC-005**: Inferred status for recorded Gemini CLI sessions matches annotated truth for ≥ 90% of transitions; inferred never replaces a reported status.
- **SC-006**: Status scanning adds less than 5% CPU at 100 MB/s session output and no more than 1 MB memory per session.
- **SC-007**: The owner's Claude Code settings files are byte-identical before and after hook-injected sessions.

## Assumptions

- Builds on the spec 002 daemon, protocol (additive JSON-RPC methods/notifications) and client crate; the desktop and TUI consume the new status feed in their own specs (005, M2).
- The terminal engine parses OSC 7501 internally but does not expose it; Divider scans for it next to the engine.
- Desktop notifications, sounds and the inbox UI are M3; this spec delivers the data.
- Live tests use the owner's logged-in Claude Code and omp on the VPS sparingly (tiny prompts, only when status handling changes); routine tests use recorded byte streams.
- Hook reporting goes back to the daemon through the `divider` binary installed on the host (spec 002 bootstrap), identified by the session it runs in.
