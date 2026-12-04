# Feature Specification: Usage and Subscription Limits Counter

**Feature Branch**: `014-usage-limits`

**Created**: 2026-12-01

**Status**: Draft

**Input**: User description: "Spec 014: a counter of agent usage and subscription limits. The owner sees, without opening anything, how much of each subscription's 5-hour and weekly windows is used and when they reset (Claude, Codex, accounts known to omp), and per agent session the tokens and the dollar cost — always in dollars too, marked as an API-price estimate on subscriptions. Divider chains in front of the owner's own Claude Code status line (switchable), never calls undocumented Anthropic endpoints, never reads credential files or keeps tokens, and raises no alerts: a counter only. Accounts are merged across hosts. Desktop sidebar, TUI footer, and `divider usage` for agents."

## Context

The owner runs many agents on several subscriptions (Claude Max, ChatGPT/Codex, accounts in omp) and
today finds out a window is exhausted only when an agent stops. Each agent shows its own figures in
its own place (`/usage` in Claude Code, `/status` in Codex, `omp usage`), one session at a time.
Divider already watches every session on every host (spec 003); this feature adds the numbers the
agents themselves expose to that view. Decisions: `docs/decisions.md` round 11 #3–#5; research:
`docs/research-extras.md` "Usage"; design reasoning: [research.md](research.md).

## Clarifications

### Session 2026-12-01

The owner is reachable only through the integrator; answers come from `docs/decisions.md` round 11
and the research, with reasoning in research.md.

- Q: Should dollar cost show for subscription sessions? → A: Always, next to tokens; on a subscription (or when the billing is unknown) it is labelled as an estimate at API list price, never as a bill (round 11 #3).
- Q: If the owner already has a Claude Code status line, does Divider replace it or skip injecting? → A: Divider puts itself in front of the owner's status line and runs it unchanged, so the owner sees their own line; a setting turns the injection off (round 11 #4).
- Q: Should limits trigger notifications or actions (pause, switch account)? → A: No. A counter only: no notification, no sound, no colour alarm, no automatic action (round 11 #5).
- Q: May Divider start agent tools to refresh accounts no session is using? → A: Yes for Codex (`codex app-server`) and omp (`omp usage`), on demand only while someone is looking, at most once every 5 minutes per account home; never anything equivalent for Claude. omp's Anthropic figures come from omp's own locally recorded readings, because omp's live Anthropic reading calls the undocumented endpoint round 11 #4 forbids (research R6).
- Q: How is one subscription recognised on several hosts, or in two tools on one host? → A: By a non-secret account key derived from the provider's organisation and account identity reported by the official tools (never from credential files); readings of the same window are never summed — the freshest one wins.
- Q: Does v1 include history (daily totals, past sessions)? → A: No. Live Divider sessions plus the latest reading per account; history belongs to spec 019 (history search).
- Q: Should the counter turn warm or red near a limit? → A: No. The one warm colour means "needs you" (DESIGN.md) and there are no alerts; fullness is shown by number and a colourless meter.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Subscription limits at a glance (Priority: P1)

In the desktop sidebar the owner sees one compact chip per subscription account: the share of each
limit window used (5-hour, weekly, and any model-specific weekly window), when each resets, and how
old the reading is. The same account seen on two hosts, or used by both Claude Code and omp, shows
once.

**Why this priority**: The owner's actual problem is running out of a window mid-work; this is the
whole value of the feature in one glance.

**Independent Test**: With the desktop connected to the VPS, run Claude Code in a Divider session
and send one prompt; within seconds the sidebar shows "Claude · 5h N% · wk M%" with N and M equal
to what Claude Code's `/usage` shows, plus reset times. Connect a second host where the same account
is used: still one chip.

**Acceptance Scenarios**:

1. **Given** a Claude Code session on a subscription has received a response, **When** the owner looks at the sidebar, **Then** the account chip shows each window's used percentage and reset time as Claude Code reported them.
2. **Given** a Codex session on a ChatGPT plan has made a request, **When** the owner looks, **Then** the Codex account chip shows its windows, classified by window length (a weekly-only plan shows a weekly window, never a "5h" one).
3. **Given** no Codex or omp session ran in the last few minutes but Codex or omp was used on a watched host within the last 7 days, **When** the owner has the desktop open, **Then** Divider refreshes that account through the tool's own command at most once every 5 minutes and the chip shows the result.
4. **Given** the same account is seen on two hosts or through two tools, **When** both report, **Then** one chip shows, each window taken from the freshest reading; values are never added up.
5. **Given** a window's reset time has passed since the last reading, **When** the owner looks, **Then** the window shows "reset" instead of the old percentage; a reading older than 10 minutes shows its age.
6. **Given** a window reaches 100 %, **When** the owner looks, **Then** the chip shows 100 % and the reset time — no notification, sound or colour change happens.

---

### User Story 2 - What each session spends (Priority: P1)

Each agent session's sidebar row shows its token total and a dollar figure; the tooltip breaks it
down (input, output, cache, model) and says how the dollars were obtained. On a subscription the
dollars are labelled as an estimate at API prices.

**Why this priority**: Tells the owner which agent is burning the window and what the work would
cost at API prices; equal in value to the account view.

**Independent Test**: Run Claude Code and omp sessions on the VPS, send a prompt to each; each row
shows e.g. "41k · ≈$1.20*" with the legend "* ≈$ at API list price, not a bill"; the token count equals the deduplicated total in the
agent's own transcript.

**Acceptance Scenarios**:

1. **Given** an agent session (Claude Code, Codex, omp or Gemini CLI) has made requests, **When** the owner looks at its row, **Then** the row shows the session's total tokens and a dollar amount.
2. **Given** the session runs on a subscription or the billing is unknown, **When** the dollar amount is shown, **Then** it is labelled as an estimate at API list price; on an API key it is labelled as an estimate.
3. **Given** an agent writes the same request to its transcript several times, **When** tokens are counted, **Then** each request counts once, with its final values.
4. **Given** a session runs a model with no known price, **When** the row is shown, **Then** tokens show and the dollar figure is replaced by "no price" with the model named in the tooltip.
5. **Given** a session needs the owner (blocked), **When** its row shows the question, **Then** the usage text is left out of that row so the question keeps the full width.

---

### User Story 3 - The owner's Claude status line keeps working (Priority: P2)

Divider reads Claude Code's limits through Claude Code's status line feature for its sessions only.
If the owner has their own status line, it still appears exactly as before; the owner can switch
Divider's injection off.

**Why this priority**: The only sanctioned live source of Claude limits, but it must not cost the
owner their own status line.

**Independent Test**: With a custom `statusLine` in `~/.claude/settings.json`, start Claude Code in
a Divider session: the owner's line renders as before and the account chip fills. Set the switch off,
start a new session: Divider no longer sits in front, and the chip only updates from other sources.

**Acceptance Scenarios**:

1. **Given** the owner has a status line in their user or project Claude settings, **When** Claude Code runs in a Divider session, **Then** the owner's command runs with the same input and its output is shown unchanged.
2. **Given** the owner has no status line, **When** Claude Code runs in a Divider session, **Then** Divider shows nothing in the status line area and still collects the figures.
3. **Given** the switch is off, **When** Claude Code starts, **Then** Divider adds no status line to it; token counts still come from the transcript (located through Divider's other hooks), and dollars from the price table. **Given** the session was started without hooks, **Then** Divider adds nothing to Claude Code and shows no usage for that session.
4. **Given** reporting to the daemon fails or is slow, **When** the status line runs, **Then** the owner's line still appears without added delay beyond a small bound.

---

### User Story 4 - Agents and scripts read usage (Priority: P2)

`divider usage` prints the account windows and the session figures of a host, as a table on a
terminal and as JSON when piped; the agent manual mentions it so a delegating agent can check
headroom before starting helpers.

**Why this priority**: Agents use Divider through the CLI (constitution II); an agent that knows the
weekly window is at 95 % can choose a smaller helper.

**Independent Test**: Inside a Divider session on the VPS, `divider usage --json | jq` lists the
Claude account with its windows and every agent session's tokens; from Windows,
`divider usage --host vps` shows the same table.

**Acceptance Scenarios**:

1. **Given** a host with readings, **When** `divider usage` runs on a terminal, **Then** it prints accounts (window, used, resets, source, age) and sessions (id, name, agent, model, tokens, dollars with their label).
2. **Given** stdout is not a terminal or `--json` is given, **When** it runs, **Then** it prints one JSON document with stable fields.
3. **Given** readings are older than 5 minutes and a refreshable tool is present, **When** it runs, **Then** due refreshes run first (bounded wait) and the output marks what is stale.
4. **Given** the host's daemon predates this feature, **When** it runs, **Then** it exits with an error saying the daemon is older than the client.
5. **Given** the agent manual, **When** an agent reads it, **Then** it finds `divider usage` and when to use it, within the existing size limit.

---

### User Story 5 - Usage in the TUI (Priority: P3)

The TUI shows the same account windows in a compact footer of its sidebar and the focused session's
tokens and dollars in its pane title.

**Why this priority**: The owner checks agents from a laptop or phone over SSH; same data, smaller
surface.

**Independent Test**: `divider tui` on the VPS with a Claude session running: the sidebar footer
reads `claude 5h 62% ↻1h14m · wk 81%`, the focused Claude pane title includes its tokens and dollars.

**Acceptance Scenarios**:

1. **Given** the TUI sidebar is visible and accounts have readings, **When** the screen draws, **Then** the sidebar ends with one line per account (shortest window and weekly window, reset of the shortest), dropping detail before truncating.
2. **Given** the focused pane shows an agent session with usage, **When** its title draws, **Then** it includes tokens and dollars with the estimate mark.

---

### Edge Cases

- Claude Code reports limits only to subscribers and only after a session's first response; each window may be missing on its own, and Claude drops a window after its reset — a missing window never erases a known one; after its reset time it shows "reset".
- Codex weekly-only plans report the weekly window in the slot other plans use for 5 hours; windows are always classified by their length.
- Codex snapshots for a separate premium bucket with empty windows are ignored (reading them as 0 % is a known bug).
- An agent writes one request several times to its transcript with growing output counts: dedupe by request identity, keep the last.
- A Claude session forks subagents: their transcripts are counted into the parent session.
- The owner `/clear`s or resumes another Claude conversation inside one Divider session: the session total covers every conversation seen in it.
- Two Codex or omp sessions in the same directory start together: if Divider cannot tell which log belongs to which session, it shows no usage for them rather than a wrong number.
- Usage on claude.ai, the ChatGPT app or another computer is invisible until the next request of a watched agent; the age shown makes that visible.
- The owner's org settings disable hooks or force a managed status line: Claude limit figures stop arriving; the chip ages, nothing else breaks.
- A host is offline: its last readings stay in the merge with their age until a fresher reading of the same account arrives.
- Two accounts of the same provider (personal and work): two chips; if an account's identity cannot be established, its chip is labelled by the config folder and the host, and is not merged across hosts.
- The owner's status line command hangs: it is stopped after a bound; Claude Code keeps working.
- The owner's status line command is itself Divider's command (copied settings): it is not run again (no loop).
- Transcripts grow to tens of megabytes: reading is incremental; a restart re-reads from the start without double counting.
- Daemon handover (spec 009) or restart: session totals are rebuilt from the agents' own files; account readings survive with their original time.
- A model price changes: the owner can override the shipped price table without a release.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: The daemon MUST keep, per host, the latest reading of every limit window of every account it learns about: window length, optional model scope, used share (0–100 %), reset time when known, the time of the reading and the source it came from.
- **FR-002**: For Claude Code sessions with Divider hooks enabled, the daemon MUST receive Claude Code's own status line data (limits, session cost, conversation identity, transcript location) through a status line command added to the session-only settings, and MUST chain the owner's own status line command (user and project settings) with the same input, showing its output unchanged.
- **FR-003**: The status line injection MUST be switchable off globally in the Divider settings file; it MUST also be off when Claude hooks are off for the session or globally. When off, no status line is added.
- **FR-004**: The daemon MUST count each agent session's tokens (input, output, cache write, cache read) from the agent's own session files — Claude Code transcripts including subagent transcripts, Codex rollouts, omp session logs, Gemini CLI chat files — deduplicating repeated records of one request and keeping its final values.
- **FR-005**: The daemon MUST take Codex limit windows from the latest token-count record of a live Codex session's rollout, classify windows by their length, and ignore snapshots whose windows are empty.
- **FR-006**: When a client is watching usage (or `divider usage` asks) and an account's reading is older than 5 minutes, the daemon MUST refresh Codex through Codex's own app server and omp accounts through `omp usage` — only for tools used on that host within the last 7 days — at most once every 5 minutes per account home, with a bounded run time; it MUST NOT start anything to refresh Claude limits (the only Claude command it runs is the official CLI's account status, for identity).
- **FR-007**: Divider MUST NOT call any undocumented Anthropic endpoint, directly or by asking a tool to make a live reading that uses one; omp's Anthropic figures MUST come only from omp's locally recorded readings.
- **FR-008**: Divider MUST NOT read agent credential stores (credential files, `auth.json`, keychains, `~/.claude.json`) and MUST NOT receive, keep or persist any token; account identity MUST come only from non-secret identity the official tools report. Claude settings files MAY be read only by the status line command, only to find the owner's status line, keeping nothing else.
- **FR-009**: Each account MUST carry a non-secret account key, equal for the same subscription across hosts and tools when the identity is known, and a readable label (provider, plan, account name); without known identity the key MUST be scoped to the host and config folder.
- **FR-010**: Every session usage figure MUST show a dollar amount next to tokens: the agent's own cost figure when it provides one, otherwise tokens × a shipped per-model price table that the owner can override; the amount MUST be marked as an estimate, and as an estimate at API list price when the session is on a subscription or its billing is unknown; a model without a price MUST be shown as "no price".
- **FR-011**: The protocol MUST offer, under a negotiated capability, a usage snapshot and change notifications delivered alongside the existing status subscription, a one-shot usage read, and a usage report method for the status line command; daemons and clients without the capability MUST keep working unchanged.
- **FR-012**: Change notifications MUST be coalesced (at most one per second per connection) and always deliver the latest values; usage MUST NOT be pushed to a connection that did not ask for it, and refresh commands MUST NOT run while no connection asks.
- **FR-013**: The client library MUST merge account readings from every connected or cached host by account key, taking each window from the freshest reading and never summing; session figures stay per host and session.
- **FR-014**: The desktop sidebar MUST show one chip per account that has at least one window: label, each window's used share with a colourless meter, reset time of each window, age when older than 10 minutes, "reset" after a passed reset time, and a tooltip with exact reset times, plan, source and host of each reading, and the estimate notes; the same information MUST be reachable from the keyboard (command palette).
- **FR-015**: The desktop sidebar row of an agent session MUST show its tokens and dollars on the second line (not on rows that need the owner), with a tooltip breaking down token kinds, model, cost source and label.
- **FR-016**: The TUI MUST show account windows in a sidebar footer and the focused session's tokens and dollars in its pane title.
- **FR-017**: `divider usage [--json] [--host HOST]` MUST print the host's accounts and sessions (table on a terminal, JSON when piped or with `--json`), refresh due sources first within a bounded wait, follow the spec 004 host rules and error format, and report an older daemon clearly; the agent manual MUST describe it within its size limit.
- **FR-018**: There MUST be no alerts: usage never triggers notifications, sounds, warm or error colours, or automatic actions.
- **FR-019**: Account readings MUST survive daemon restarts and handover (stored on the host without secrets); session totals MUST be rebuilt from the agents' files after a handover without double counting; account readings older than 8 days MUST be dropped.
- **FR-020**: Sessions shown through another daemon (spec 009 instances, spec 011 host links) MUST carry their usage when that daemon offers the capability; account readings MUST travel only between daemons of the same host.
- **FR-021**: Reading agent files MUST be incremental and bounded (no full re-read on every change, oversized records skipped), and only while sessions of that agent exist or a refresh is due.

### Key Entities

- **Account**: one subscription or API account of one provider; account key, label, plan, billing (subscription, API, unknown), limit windows.
- **Limit window**: window length, optional model scope, used share, reset time, reading time, source.
- **Session usage**: per Divider session: agent, account (when known), model, token counts by kind, dollar amount, cost source, billing label.
- **Source**: where a reading came from (Claude status line, Codex rollout, Codex app server, omp, transcript), with its time.
- **Price table**: per-model prices per million tokens by token kind, with source and date; shipped, overridable.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: After a Claude Code response in a Divider session, the account chip shows the same used percentages and reset times as Claude Code's own status line input within 5 seconds, in 10 of 10 trials.
- **SC-002**: Token totals per session equal the deduplicated totals of the recorded transcript, rollout and log fixtures exactly (100 % of fixtures, including duplicated and subagent records).
- **SC-003**: With the injection on, the owner's status line output is byte-identical to running their command directly in 100 % of tests, and the chain adds at most 50 ms at the 95th percentile.
- **SC-004**: The same account reported from two hosts or two tools appears as exactly one chip in 100 % of merge tests; no window value is ever the sum of readings.
- **SC-005**: Over a 24-hour run with the desktop open, each Codex or omp account home is refreshed at most once per 5 minutes, and nothing is refreshed while no client watches usage.
- **SC-006**: A test run of the usage module touches no file outside the allowed set (agent session files, Divider's own state and price files; Claude settings files only from the status line command) and opens no network connection of its own.
- **SC-007**: `divider usage` answers within 6 seconds including due refreshes, in 10 of 10 runs on the VPS.
- **SC-008**: The agent manual stays under 8 KB with `divider usage` included, and every command in it parses (existing test).

## Assumptions

- Builds on spec 003 (session-only Claude settings and hooks, `status.subscribe`, agent identity, the foreground process), spec 004 (CLI host rules, exit codes, the manual), spec 005 (TUI layout), spec 008 (Observatory look), spec 009 (capabilities, relay, handover, restart), spec 010 (session key badges name the variables a session got) and spec 011 (watched and cached hosts in the desktop). Contract points: plan.md "Dependencies".
- The agents' file formats and status line fields are those verified on 2026-12-01 (research R2–R8); formats marked unverified are checked against real samples or upstream sources before their parser is written.
- Codex is not installed on the VPS; Codex parsing is tested on fixtures, and live checks happen where the owner uses Codex.
- Gemini CLI provides tokens only; its quota is not available in machine-readable form.
- Dollar prices are copied from the providers' published price pages at implementation time, with date and source per entry; none are invented in this spec.
