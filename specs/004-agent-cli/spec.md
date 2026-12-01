# Feature Specification: Agent-Native CLI (run, send, wait, read, helper trees, skill)

**Feature Branch**: `004-agent-cli`

**Created**: 2026-11-30

**Status**: Draft

**Input**: User description: "M1 spec 004: the `divider` command (alias `dv`) as the surface both the owner and agents use to run programs in persistent sessions, type into them, wait until they finish or need someone, and read what they printed. Agents start helper agents that live under them, report back into their input, and end with them. `divider --skill` teaches any agent the whole tool in one read."

## Context

Today an agent that wants a second opinion, a test run or a reviewer has to block its own terminal,
or the owner copies text between windows. herdr-core showed the pattern that works: a small CLI that
agents call to start other programs in persistent terminals, steer them, wait without polling, and get
reports back. Divider adopts that pattern on top of its own daemon (spec 002) and status (spec 003).
Decisions: `docs/decisions.md` round 5; prior art and edge cases: `docs/research-m1.md` §1, §5, §6.

## Clarifications

### Session 2026-11-30

- Q: Where does `divider` (and `dv`) come from on the host outside Divider sessions? → A: Always on PATH inside Divider sessions; outside them, `divider`/`dv` links in `~/.local/bin` only if that directory is already on PATH (no shell rc edits), otherwise a one-time hint.
- Q: What does a helper report contain? → A: Address, name, state, the agent's own status message, the last ≤ 5 non-empty screen lines (≤ 600 characters), and the `divider read <id>` / `divider send <id>` hints.
- Q: How do agents learn about Divider? → A: Inside Divider sessions the Claude Code wrapper (spec 003) adds the skill for that session only, without writing to the owner's files; permanent installation is manual with `divider skill install`.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Run, wait, read (Priority: P1)

An agent (or the owner) runs a program in a new persistent session — in the foreground (returns the
program's output and exit code) or in the background (returns its address) — waits until it finishes
working or needs someone, and reads its screen or recent history as plain text.

**Why this priority**: This is the minimal loop that lets one agent use another program without
blocking or polling.

**Independent Test**: From a shell on the VPS: `divider run --bg --name tests "cargo test"`, then
`divider wait tests`, then `divider read tests --lines 40`; the wait returns when tests finish with the
exit code, and read shows the last 40 lines without escape codes.

**Acceptance Scenarios**:

1. **Given** a command, **When** it is run in the foreground, **Then** its output streams to the caller and the caller exits with the program's exit code; if it runs past the timeout, the caller returns a distinct "still running" code and the program keeps running in its session.
2. **Given** a background run, **When** it starts, **Then** the caller immediately gets the session's address (and JSON when piped).
3. **Given** an agent session, **When** the caller waits on it, **Then** the wait returns as soon as the agent stops working (done, blocked, error, idle after a turn) or exits, with the reason and a distinct exit code; a program without status is waited on until it exits.
4. **Given** a running session, **When** the caller reads it, **Then** it gets the visible screen (and optionally the last N lines of history) as plain text, marked incomplete when history could not be included.
5. **Given** a background run of an agent with a first task, **When** the agent becomes ready for input, **Then** the task is delivered exactly once, and the run result says whether it was delivered.

---

### User Story 2 - Steer a running program (Priority: P1)

The caller types text into a session (as one paste plus Enter, the way a human would submit it) or
presses named keys (Enter, Esc, arrows, Ctrl+C), or interrupts the program.

**Why this priority**: Answering a helper's question or redirecting it is half of delegation.

**Independent Test**: Start an agent in the background, `divider send <it> "also check the tests"`
while it is idle; the agent receives it as one submitted message; `divider keys <it> esc` stops a turn.

**Acceptance Scenarios**:

1. **Given** a program that enabled bracketed paste, **When** text is sent, **Then** it arrives as one bracketed paste followed by Enter, with any embedded paste terminators removed.
2. **Given** a session that is blocked (waiting for a decision), **When** text is sent without force, **Then** the send is refused with a distinct exit code naming the blocked state.
3. **Given** the owner has typed an unsent draft into a session, **When** a send arrives, **Then** it waits (up to a limit) for the draft to be submitted or cleared instead of mixing into it.

---

### User Story 3 - Helper trees and reports (Priority: P2)

A program started from inside a Divider session becomes that session's helper. Helpers end when their
parent ends (unless started to outlive it). When a helper finishes, gets blocked, errors or exits,
a short framed report is typed into the parent agent's input — clearly marked as a helper report, not
an owner instruction — without colliding with the owner's draft. Reports can be turned off.

**Why this priority**: Turns "start and forget" into real delegation with results flowing back.

**Independent Test**: Inside a Claude Code session, ask it to start a reviewer with
`divider run --bg codex "review the diff"`; when the reviewer finishes, Claude Code's input receives
`<divider from="7 reviewer">…</divider>`; killing the Claude Code session ends the reviewer.

**Acceptance Scenarios**:

1. **Given** a run started inside a session, **When** it starts, **Then** it is recorded as that session's helper and listings show the tree.
2. **Given** a parent session ends, **When** it ends, **Then** its helpers end too, except those started with "outlive parent".
3. **Given** a helper changes to done, blocked, error or exits, **When** the parent is an agent accepting input, **Then** one framed report with the helper's address, name, state and a short summary is typed into the parent's input, respecting draft protection; with reports disabled nothing is typed.
4. **Given** a helper's report, **When** the parent wants to answer, **Then** the report tells it how to reach the helper.

---

### User Story 4 - Teach any agent the tool (Priority: P2)

`divider --skill` prints a concise manual an agent reads once; `divider skill install` writes it as
a skill for Claude Code, Codex and omp, or as a short AGENTS.md section pointing to `divider --skill`.
Inside Divider sessions the agent can tell it is in Divider and what its own address is.

**Why this priority**: Agents only use the tool if they know it exists and how; one read must be enough.

**Independent Test**: In a fresh Claude Code session inside Divider, run `divider skill install
--claude`, then ask Claude Code to "get a second opinion from codex on this diff"; it uses
`divider run/wait/read` correctly without further instruction.

**Acceptance Scenarios**:

1. **Given** any shell, **When** `divider --skill` runs, **Then** it prints the manual (under 8 KB) with the verbs, exit codes, the report format and the rule "one wait per tool call, never sleep or poll".
2. **Given** an install target, **When** `divider skill install` runs, **Then** the skill lands in that agent's skill location with valid frontmatter, idempotently.
3. **Given** a program inside a Divider session, **When** it inspects its environment, **Then** it finds its own session address and a marker that it runs under Divider.

---

### User Story 5 - Short name and machine-readable output (Priority: P3)

The owner and agents can type `dv` instead of `divider` where that name is free; every listing and
result is JSON when piped and a readable table on a terminal; errors are typed with stable exit codes.

**Why this priority**: Ergonomics and scriptability; the long name always works.

**Independent Test**: On a host without another `dv`, `dv ls | jq` works; on a host with
darrenburns/dv installed, Divider does not overwrite it.

**Acceptance Scenarios**:

1. **Given** no other `dv` on the host, **When** Divider installs, **Then** `dv` runs Divider inside sessions and, if `~/.local/bin` is on PATH, outside them too; **Given** another `dv` exists, **Then** it is left alone; shell configuration files are never edited.
2. **Given** any command, **When** stdout is not a terminal, **Then** results are JSON with stable fields.

---

### Edge Cases

- Send to a program that is still starting (no prompt yet): queued until it is ready, or fails after a limit with a distinct code.
- Waiting on a helper that reports done while background work continues (known Claude Code behaviour): the wait uses the turn counter and status together; the result says what it saw.
- Wait timeout: returns a distinct code with "still running", meant as a check-in, not an error.
- Read while the screen is changing: consistent snapshot of one moment.
- Reports while the parent is blocked or mid-turn: queued and delivered when the parent can take input; never more than one pending report per helper state change.
- A report containing text that looks like instructions: always wrapped and labelled as a helper report.
- Helper of a helper: trees nest; ending a parent ends the whole subtree.
- Addresses: by numeric id or unique name; ambiguous names are rejected.
- Called outside any session and outside the host (on a laptop): works against a host given by `--host`, through the same connection mechanism as spec 002.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: `divider run` MUST start a program (a command line, a shell string, or the user's shell) in a new session with optional name, working directory, timeout, and an optional first task for agents; foreground mode streams output and returns the program's exit code; background mode returns the address.
- **FR-002**: A first task given to `run` MUST be delivered exactly once when the agent is ready for input, and the result MUST report whether it was delivered.
- **FR-003**: `divider send` MUST submit text the way a human would (bracketed paste when enabled, embedded terminators removed, then Enter); MUST refuse while the target is blocked unless forced; MUST wait for an owner's unsent draft up to a limit.
- **FR-004**: `divider keys` MUST press named keys respecting the program's keyboard mode; `divider interrupt` MUST press the program's stop key.
- **FR-005**: `divider wait` MUST return when the target stops working or exits (or when given output appears, or when all/any of the caller's helpers finish), with a reason and distinct exit code, and a default timeout meant as a check-in.
- **FR-006**: `divider read` MUST return the visible screen and optionally the last N history lines as plain text from one consistent moment, flagging when history is incomplete.
- **FR-007**: Sessions started from inside a session MUST be recorded as its helpers; helpers MUST end with their parent unless started to outlive it; listings MUST show the tree.
- **FR-008**: Helper state changes (done, blocked, error, exit) MUST produce one framed report typed into the parent agent's input containing address, name, state, the helper's own status message, its last ≤ 5 non-empty screen lines (≤ 600 characters) and the read/send hints; delivery MUST respect draft protection and the parent's ability to take input; reports MUST be disableable globally and per run.
- **FR-009**: Every session MUST expose to its programs its own address and a marker that it runs under Divider.
- **FR-010**: `divider --skill` MUST print a manual under 8 KB; inside Divider sessions Claude Code MUST receive it as a session-only skill (through the spec 003 wrapper) without writes to owner files; `divider skill install` MUST install it permanently for Claude Code, Codex and omp (or as an AGENTS.md pointer), idempotently.
- **FR-011**: Commands MUST output JSON when stdout is not a terminal and readable tables otherwise; errors MUST map to stable, documented exit codes.
- **FR-012**: `divider` and the `dv` alias MUST be on PATH inside every session; outside sessions they MUST be linked into `~/.local/bin` only when that directory is on PATH (otherwise a one-time hint); `dv` MUST only be provided where no other `dv` exists; shell configuration files MUST NOT be edited.
- **FR-013**: All verbs MUST work on the host itself and from another machine with `--host`, through the spec 002 client.

### Key Entities

- **Address**: session id or unique name (later host-qualified, M2).
- **Helper relation**: parent session, child session, outlive flag.
- **Report**: helper address and name, state, summary, reply hint; delivery state.
- **Draft**: owner-typed input not yet submitted in a session.
- **Run result**: address, exit code or state, whether the first task was delivered.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: An agent following only `divider --skill` completes a "get a second opinion" delegation (run helper, wait, read result) in 4 of 5 live trials with Claude Code and omp on the VPS.
- **SC-002**: `divider wait` returns within 1 second of the target's status change or exit in 100% of scripted cases, with the documented exit code.
- **SC-003**: First tasks are delivered exactly once in 50 of 50 scripted runs of agents with slow start-up.
- **SC-004**: Sends never interleave with an owner draft in scripted tests; sends to blocked targets are refused without force in 100% of cases.
- **SC-005**: Ending a parent ends its whole helper subtree within 3 seconds; outliving helpers survive.
- **SC-006**: The skill manual is under 8 KB and every command in it is valid against the shipped CLI (checked by a test).

## Assumptions

- Builds on spec 002 (sessions, protocol, client) and spec 003 (status, turn counter, subscription); the daemon tracks parents, drafts and report delivery.
- Multi-host addressing (`--on host`, host-qualified addresses) is M2; M1 addresses sessions on one host.
- The existing `divider` subcommands from spec 002 (connect, list, new, attach, detach, rename, kill) stay; `ls` becomes an alias of `list`.
- Live delegation trials use the owner's logged-in Claude Code and omp sparingly; Codex is not installed, so trials use the agents that are.
