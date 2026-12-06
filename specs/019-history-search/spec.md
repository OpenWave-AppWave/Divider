# Feature Specification: Session History Search

**Feature Branch**: `019-history-search`

**Created**: 2026-12-01

**Status**: Draft

**Input**: User description: "Feature 019 session history search. Decision round 11 #8: persist text of Divider sessions on the host (30 days / 2 GB, per-session 'do not record') plus index Claude/Codex/omp transcripts read-only; index stays on the host. Scope: daemon journal from emulator plain text with monotonic line numbers, full-text substring index, incremental transcript ingestion with per-agent extractors, redaction of env-mode vault values (010), history search streamed and cancellable over 009 streams, client fan-out to connected hosts, desktop palette 'Search history' + read-only viewer + jump to line in live sessions + Resume for transcripts, TUI '/' in goto, CLI `divider search` (agent skill text). Disk quotas visible."

## Context

Today nothing a session printed survives on disk. Each session keeps a 4 MiB resume buffer and an
emulator with 10,000 lines of history in memory; when the program exits the text stays only until
the session is removed, and a daemon restart loses it. The owner runs dozens of agents for hours
and regularly needs to find "that error from yesterday", "the command the agent ran for the
migration", or "which session talked about the payment webhook". The agents themselves keep
transcripts (Claude Code, Codex, omp), but each in its own folder and escaped JSON, unsearchable
as a whole and on several machines.

Owner decision (`docs/decisions.md` round 11 #8): keep the text of Divider sessions on the host
for 30 days within 2 GB, with a per-session "do not record" switch, and also index the agents'
transcripts read-only; the index stays on the host. Research: `docs/research-extras.md`
("Search"). The owner is reachable only through the integrator; the remaining questions were
answered from that decision and the research (Clarifications below, `research.md` "Decisions").

## Clarifications

### Session 2026-12-01

Each answer below follows round 11 #8, round 9 #5 and round 10, choosing the conservative option
where they leave room; the reasoning is in `research.md` ("Decisions taken while the owner was
away").

- Q: What exactly is recorded from a Divider session? → A: The plain text (no colours or control codes) of the session's main screen, line by line in the order lines leave the screen, plus the final screen when the program ends or the session is removed. Full-screen ("alternate screen") programs leave nothing in history; their agents are covered by transcripts.
- Q: Is recording on by default, and how does "do not record" work? → A: On by default for every session. "Do not record" can be chosen when a session starts and toggled at any time; helpers inherit their parent's choice; turning it on stops recording from that moment (text recorded before stays until the owner deletes it with "Forget"). A host-wide setting turns recording off entirely.
- Q: How are the 30 days and 2 GB applied? → A: Per host user, over everything this feature stores (session text and the index together). Text older than 30 days (by the time it was recorded) is removed; when storage exceeds 2 GB the oldest material goes first, finished sessions before live ones. A single session can occupy at most a quarter of the limit (its oldest text goes first). Storage never lowers free disk space below 1 GB: recording and indexing pause instead, visibly. Both limits are settings on the host.
- Q: Which transcripts, and what part of them? → A: Claude Code, Codex and omp transcripts (including sub-agent transcripts) of the host user, read-only, from the default locations and from agent homes that Divider sessions set (e.g. a different Claude config folder). Only transcripts changed within the retention window are indexed. Indexed: what the user typed, what the agent wrote, tool calls with their arguments (shortened) and the beginning of tool results; not the model's hidden reasoning, system prompts or attachments. Gemini and other agents are out of scope.
- Q: How does matching work? → A: Like a case-insensitive `grep -F`: the query is one literal piece of text of at least 3 characters, matched anywhere (inside words, paths, code), ignoring letter case; diacritics must match as typed. Results are newest first; there is no relevance ranking.
- Q: Which secrets are removed? → A: Before anything is written to disk or returned in results: values of env-mode keys (spec 010) that sessions on that host hold, replaced by `«key:NAME»`, and well-known token formats (provider API keys, GitHub tokens, private key blocks), replaced by `«secret»`. Transcript text written while no session held the key can still contain it; this limit is shown in the help text.
- Q: Which hosts does a search cover? → A: In the desktop and TUI, every host the client is connected to at that moment; a search never opens a connection or asks for a password. Hosts that are not connected, too old, or still indexing are listed as such. The CLI searches its own host by default; `--all-hosts` adds this computer and the pinned hosts, connecting without any prompt.
- Q: Can the owner delete recorded history? → A: Yes, the recorded text of a Divider session can be forgotten (deleted from disk and index) from the CLI, the TUI and the desktop. Agent transcripts are never modified or deleted by Divider.
- Q: Where can the text be read? → A: Only on the host, by the host user, and by clients through results and the viewer; the index file is never copied to another machine and clients store no history on disk.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Find text from any session on a host (Priority: P1)

The owner remembers that some session printed `relation "orders_v2" does not exist` yesterday.
They open "Search history" in the desktop command palette, type `orders_v2`, and within a second
see matching lines grouped by host and session — including sessions that ended hours ago and
lines that scrolled out of the live sessions' screens long ago — each with session name, agent,
project, time and line number.

**Why this priority**: This is the feature: today the text is gone once a session ends or the
daemon restarts. On its own it already answers "where did I see this?".

**Independent Test**: Run a session that prints a unique marker, end it, restart the daemon,
search for the marker from the CLI and the desktop: the hit names the session and line.

**Acceptance Scenarios**:

1. **Given** a session printed a line and then 20,000 more lines, **When** the owner searches for
   the first line's text, **Then** the hit shows that session, its exact line number counted from
   the session's start, and the time it was recorded.
2. **Given** a session ended and the daemon restarted, **When** the owner searches for text it
   printed, **Then** it is found and marked "ended".
3. **Given** a query shorter than 3 characters, **When** the owner searches, **Then** they are
   told the minimum length and no search runs.
4. **Given** a query matching thousands of lines, **When** results stream in, **Then** the newest
   matches appear first, the list stops at the result limit, and the owner is told there are more.
5. **Given** the owner types further while results are still arriving, **When** the query
   changes, **Then** the previous search stops on every host and only the new results show.
6. **Given** text of the live session's current screen, **When** the owner searches for it,
   **Then** it is found too, marked "on screen".

---

### User Story 2 - Open a hit: jump into a live session, or read a finished one (Priority: P1)

From a hit the owner presses Enter. If the session is still running, its terminal opens and
scrolls to that line, highlighted. If the line is no longer in the terminal's scrollback, or the
session has ended, a read-only viewer opens at that line with the surrounding text, the same
query highlighted, and the session's name, host and times in its header.

**Why this priority**: A hit without its context is half the answer; jumping straight into the
running agent is what makes search part of the daily flow.

**Independent Test**: In a live session print a marker, then 500 lines; search; Enter → the
terminal shows the marker row highlighted. Repeat for an ended session → the viewer opens at the
marker line.

**Acceptance Scenarios**:

1. **Given** a hit in a live session whose line is still in its scrollback, **When** the owner
   opens it, **Then** the session's terminal is shown scrolled so the line is visible and
   highlighted.
2. **Given** a hit in a live session whose line fell out of the terminal's scrollback, **When**
   the owner opens it, **Then** the viewer opens at that line.
3. **Given** a hit in an ended session, **When** the owner opens it, **Then** the viewer shows the
   text around the line and lets the owner scroll through the whole recorded session.
4. **Given** the viewer is open, **When** the owner copies text, **Then** it is the plain text.

---

### User Story 3 - Search the agents' own transcripts and resume a conversation (Priority: P2)

The owner looks for the conversation where Claude designed the webhook retry policy last week. The
search also covers Claude Code, Codex and omp transcripts on the host, even for agents started
outside Divider. A transcript hit shows the agent, the folder, the role (you / agent / tool) and
time. Enter opens the conversation in the viewer; "Resume" starts the agent on that host, in that
folder, continuing that conversation, as a new Divider session.

**Why this priority**: Agents' transcripts hold what full-screen agents never leave in a terminal's
history, and resuming the right conversation is the most common reason to look for it.

**Independent Test**: With a transcript of each agent on the host, search for a phrase from each;
open one in the viewer; Resume a Claude transcript → a new session runs the agent's resume
command in the transcript's folder.

**Acceptance Scenarios**:

1. **Given** transcripts of Claude Code, Codex and omp on the host, **When** the owner searches
   for a phrase that appears in each, **Then** each is found with its agent, folder, role and time.
2. **Given** an agent keeps writing to a transcript, **When** the owner searches 30 seconds after
   a new message, **Then** the new message is found.
3. **Given** a transcript hit, **When** the owner chooses Resume, **Then** a new Divider session
   starts the agent's resume command for that conversation in its folder on that host.
4. **Given** a sub-agent transcript, a transcript whose folder no longer exists, or an agent that
   is not installed, **When** the owner views the hit, **Then** Resume is not offered (or fails
   with the reason) and the viewer still works.
5. **Given** a transcript line Divider cannot understand (new agent version), **When** it is
   ingested, **Then** it is skipped and the rest of the transcript is still indexed.

---

### User Story 4 - Control what is recorded and see the disk it takes (Priority: P2)

Before starting a session that will print secrets, the owner switches "Do not record" on; they can
also flip it on a running session from its menu, and forget everything recorded for a session.
They can see, per host, how much disk history uses against its limit, whether the host is
indexing, and whether recording is paused because the disk is almost full.

**Why this priority**: Recording terminal text is sensitive and the owner's servers are short on
disk; the feature is only acceptable if both are under the owner's control and visible.

**Independent Test**: Start a session with "do not record", print a marker, search → nothing.
Toggle recording on, print another marker → found. Forget the session → neither found, its files
gone. Check the usage figure before and after.

**Acceptance Scenarios**:

1. **Given** a session started with "do not record", **When** it prints text, **Then** nothing of
   it reaches the disk and searches do not find it (including its current screen).
2. **Given** a recording session, **When** the owner turns recording off, **Then** later text is
   not recorded and the session shows it is not recording.
3. **Given** a helper started from a non-recording session, **When** it runs, **Then** it is not
   recorded either.
4. **Given** a session's recorded history, **When** the owner forgets it, **Then** its text is
   removed from disk and index and no longer found.
5. **Given** a host, **When** the owner opens the search or runs the history status command,
   **Then** they see the space used, the limit, the free disk space, and whether the host is
   recording, indexing (with progress) or paused (and why).
6. **Given** free disk space falls below 1 GB, **When** sessions keep printing, **Then** recording
   and indexing pause, the owner sees "paused: disk almost full", and they resume by themselves
   once space is available.
7. **Given** the history passes its size limit, **When** clean-up runs, **Then** the oldest
   material is removed first and usage returns under the limit.

---

### User Story 5 - Search from the TUI and the CLI, including agents recalling past work (Priority: P2)

In the TUI the owner presses `/` in the goto picker, types a query and gets the same hits for the
TUI's host; Enter jumps or opens a read-only view; a key resumes a transcript. From any shell —
including an agent inside a Divider session — `divider search "orders_v2"` prints hits (JSON when
piped), and `divider history show` prints the text around a hit, so agents can recall what was done
before. The agent manual explains both.

**Why this priority**: The owner works from the TUI over SSH from a laptop, and agents are told to
use the same CLI as humans (constitution II).

**Independent Test**: Run `divider search MARKER --json` inside a session and outside with
`--host`; run `divider history show` on the returned reference; use `/` in the TUI goto picker.

**Acceptance Scenarios**:

1. **Given** the TUI, **When** the owner presses `/` in the goto picker and types a query,
   **Then** hits for the TUI's host appear; Enter on a live hit opens the session scrolled to the
   line; Enter on an ended session or transcript opens a read-only view; the resume key on a
   transcript resumes it.
2. **Given** an agent inside a session, **When** it runs `divider search TEXT --json`, **Then** it
   gets machine-readable hits with references, and `divider history show REF` prints the lines
   around the hit.
3. **Given** `divider search TEXT --all-hosts` on the owner's computer, **When** a pinned host
   needs a password, **Then** that host is reported as not reachable without asking, and the
   other hosts' hits are printed.
4. **Given** no hits, **When** the command ends, **Then** it says so and exits with the "not found"
   code.

---

### User Story 6 - Several hosts at once, and history that survives updates (Priority: P3)

With the desktop connected to this computer and two servers, one search covers all three; results
are grouped by host, merged newest first, and each host shows its own state (searching, done,
indexing, not connected, older Divider). Updating Divider on a host (spec 009 handover) neither
loses nor duplicates any recorded line, and searching keeps working right after.

**Why this priority**: Multi-host is the product's premise, but each host already works alone
(US1–US5).

**Independent Test**: Desktop connected to two hosts with distinct markers → one search shows
both groups. On a host, print continuous numbered lines during a daemon handover → every number
recorded exactly once.

**Acceptance Scenarios**:

1. **Given** the desktop connected to several hosts, **When** the owner searches, **Then** results
   from each host appear under that host as they arrive, and a slow host does not delay others.
2. **Given** a pinned host that is not connected, **When** the owner searches, **Then** it is listed
   as "not connected" and no connection is attempted.
3. **Given** a host whose Divider is older than this feature, **When** the owner searches, **Then**
   it is listed as "older Divider: no history".
4. **Given** a session printing numbered lines during a daemon handover, **When** the owner reads
   its recorded history, **Then** every number appears exactly once, in order.
5. **Given** a search running during a handover, **When** the connection is re-established,
   **Then** the client re-runs the search once and shows complete results.

### Edge Cases

- **Program floods output** (`cat` of a huge file): no line between recorded ones is lost, the
  session is not slowed noticeably, and the per-session cap trims that session's oldest text.
- **Program erases scrollback** (`clear`, `CSI 3 J`, terminal reset): the lines are recorded before
  they are erased.
- **Full-screen program** (alternate screen): nothing from it is recorded; leaving it continues
  recording of the main screen.
- **Resize / reflow**: lines are recorded as logical lines (wrapped rows joined), so a resize does
  not split or duplicate them.
- **Daemon crash or host reboot**: at most the last second of text is missing; the session's history
  is kept and shown as "ended (daemon stopped)".
- **Two daemons of the user on one host** (Windows relay, refused handover): both record their
  own sessions; one indexes for both; a search through either finds both.
- **Windows elevated sessions**: recorded and indexed separately from normal sessions; a normal
  client never sees them.
- **Damaged or deleted index**: it is rebuilt from the recorded text and the transcripts; searches
  answer "indexing" meanwhile.
- **Transcript deleted by its agent** (e.g. Claude's 30-day clean-up): its hits disappear at the
  next scan.
- **Transcript rewritten or truncated** (not just appended): it is indexed again from the start.
- **Huge transcript folders** (gigabytes): first indexing goes newest first, in the background,
  with visible progress, without slowing terminals; the size limit stops it before the disk does.
- **Query that matches almost everything** (`the`): the result limit applies; the host stops work
  as soon as the limit is reached or the owner cancels.
- **Owner closes the search or disconnects mid-search**: the host stops working on it at once.
- **Session renamed**: history follows the session (shown with its latest name).
- **"Do not record" turned on, then off**: text printed while off is never recorded; the viewer
  marks the gap.
- **Secret printed in a session**: an env-mode key value shown on screen is stored and shown as
  `«key:NAME»`; a well-known token format as `«secret»`.
- **Very long lines**: stored whole up to 64 KB per line, longer ones cut with a marker.
- **Line number of a hit in a live session's current screen**: provisional, marked "on screen";
  Enter just opens the session.
- **Clock changes**: ordering uses recorded times; line numbers never depend on the clock.

## Requirements *(mandatory)*

### Functional Requirements

**Recording Divider sessions (host)**

- **FR-001**: The host MUST record, for each recording session, the plain text of every logical
  line of the main screen when it leaves the visible screen, before scrollback is erased or the
  terminal reset, and the remaining screen when the program ends or the session is removed.
- **FR-002**: Every recorded line MUST carry a line number counted from 1 at the session's start
  that never changes, never repeats and never decreases; lines that could not be recorded (not
  recording, disk paused) leave a marked gap rather than renumbering.
- **FR-003**: Recording MUST NOT lose lines under any output rate while recording is active, and
  MUST NOT delay the session's output to clients by more than a few milliseconds per screenful.
- **FR-004**: Recording MUST be on by default, MUST be switchable off per session at creation and
  at any time (on and off), MUST be inherited by helpers from their parent, and MUST be disabled
  for all sessions by a host setting.
- **FR-005**: While a session is not recording, nothing it prints MAY reach the disk or search
  results (including its current screen).
- **FR-006**: Each recorded session MUST keep its metadata with the text: name (latest), host,
  command, folder and project, agent (when known), start and end times, exit code, and the
  linked agent transcript when known.
- **FR-007**: A recorded session's history MUST survive the program's end, the session's removal,
  a daemon restart, crash or handover; after a crash it MUST be shown as ended.

**Agent transcripts (host)**

- **FR-008**: The host MUST index Claude Code, Codex and omp transcripts of the host user,
  including sub-agent transcripts, from the default locations and from agent homes set in
  Divider sessions' environments, read-only, without modifying, moving or deleting them.
- **FR-009**: Transcript indexing MUST be incremental (only new content is read), MUST detect
  rewritten or truncated files and re-index them, and MUST drop a transcript's entries when the
  file disappears.
- **FR-010**: For each transcript, the index MUST record agent, folder, conversation id, title
  when available, and per message its role, time and text: user and agent text, tool calls with
  arguments shortened to 4 KB, the first 1 KB of each tool result; never hidden reasoning, system
  prompts or attachments.
- **FR-011**: Unknown or malformed transcript lines MUST be skipped without stopping ingestion of
  the rest; each skip is counted and visible in the history status.
- **FR-012**: First indexing of existing transcripts MUST go newest first, in the background, at
  low priority, with progress visible.

**Index, retention and disk**

- **FR-013**: History MUST be searchable by a literal text of at least 3 characters, matched
  anywhere, case-insensitively (diacritics as typed); results MUST be newest first and limited
  (default 100, at most 1,000) with an indication that more exist.
- **FR-014**: Searches MUST support filters: source (sessions, transcripts), agent, folder
  (project), time range, and a single session or transcript.
- **FR-015**: A search MUST also cover the current, not yet recorded text of the host's own
  recording live sessions.
- **FR-016**: Recorded text and index MUST stay on the host in the host user's Divider folder,
  readable only by that user; elevated Windows sessions MUST use a separate store; nothing of it
  MAY be copied to clients except results and viewer text on request.
- **FR-017**: Retention MUST remove recorded text and transcript entries older than the retention
  period (default 30 days), keep total usage under the size limit (default 2 GB) by removing
  oldest material first (ended sessions before live ones), and cap one session at a quarter of
  the limit (its oldest text first).
- **FR-018**: Recording and indexing MUST pause when free disk space would drop below 1 GB, and
  resume automatically above 1.5 GB; the pause and its reason MUST be visible.
- **FR-019**: The index MUST be rebuildable from recorded text and transcripts; a damaged or
  incompatible index MUST be rebuilt automatically while searches report "indexing".
- **FR-020**: Retention period, size limit, transcript indexing and recording MUST be settings of
  the host, validated with safe bounds.

**Privacy**

- **FR-021**: Before text is written to disk or returned in any result or viewer, values of env-mode
  keys held by sessions on that host (8 characters or longer) MUST be replaced by `«key:NAME»`,
  and well-known token formats by `«secret»`.
- **FR-022**: The owner MUST be able to forget a recorded session: its text and index entries are
  deleted and it no longer appears in results.
- **FR-023**: The help text of search and recording MUST state the limits honestly: text printed
  by programs is recorded as shown, only literal key values held at that time and listed token
  formats are removed, and transcripts written before a key was held are not cleaned.

**Search across clients and hosts**

- **FR-024**: Results MUST stream as they are found and MUST be cancellable; cancelling,
  replacing the query or disconnecting MUST stop the host's work promptly.
- **FR-025**: The desktop and TUI MUST search every currently connected host in parallel, never
  open a connection or prompt for a search, merge results newest first grouped by host, and show
  each host's state (searching, done, indexing with progress, paused, not connected, older
  Divider, error).
- **FR-026**: Each host's history state (usage, limit, free space, recording, indexing progress,
  paused reason, skipped transcript lines) MUST be available to every client and shown in the
  desktop search, the TUI search and the CLI.

**Opening results**

- **FR-027**: Opening a hit in a live session whose line is still in the terminal's scrollback MUST
  show that session's terminal scrolled to the line with the match highlighted; otherwise, and for
  ended sessions, a read-only viewer MUST open at the line.
- **FR-028**: The viewer MUST show the recorded text around the line, allow scrolling through the
  whole recorded session or transcript, highlight the query, show gaps, and allow copying plain
  text; it MUST NOT allow editing.
- **FR-029**: For a top-level transcript of an installed agent whose folder exists, the owner MUST
  be able to Resume it: a new Divider session on that host starts the agent's resume command for
  that conversation in that folder.

**Surfaces**

- **FR-030**: The desktop command palette MUST offer "Search history", showing results grouped by
  host and source, per-host state and disk usage, opening hits per FR-027–FR-029, with keyboard
  operation throughout.
- **FR-031**: The desktop pane menu and new-session flow MUST offer "Do not record" / "Record", and
  "Forget recorded history" for a session.
- **FR-032**: The TUI goto picker MUST switch to history search on `/`, with the same results for
  its host, Enter to open (jump or read-only view), a key to resume a transcript, Esc back; the
  TUI MUST also let the owner toggle recording of the focused session and forget a session's
  recorded history.
- **FR-033**: The CLI MUST provide `divider search` (filters, `--host`, `--all-hosts`, `--json`),
  `divider history` (state and usage), `divider history show` (text around a hit or a range),
  `divider history forget`, and a "do not record" option on `run`/`new` plus a toggle for a running
  session, following the CLI's existing host, JSON and exit-code conventions.
- **FR-034**: The agent manual MUST explain how agents search past work and read context.

**Compatibility and lifecycle**

- **FR-035**: Every addition MUST be negotiated as a capability; older clients and daemons MUST
  keep working unchanged, and a client MUST present an older host as "no history" rather than an
  error.
- **FR-036**: Across a daemon handover, no recorded line MAY be lost or duplicated, recording
  settings MUST be kept, and searches in progress MUST be re-run by the client once reconnected.
- **FR-037**: When several daemons of the same user and elevation run on a host, each MUST record
  its own sessions, exactly one MUST index at a time, and searches through any of them MUST cover
  everything indexed.

### Key Entities

- **Session journal**: the recorded text of one Divider session on one host — numbered lines in
  order, gaps, and metadata (name, command, folder, project, agent, times, exit code, recording
  state, linked transcript).
- **Transcript source**: one agent transcript file — agent, folder, conversation id, title, how far
  it has been read, and whether it can be resumed.
- **Index entry**: a searchable piece of text from a journal (a few lines) or a transcript (one
  message), with its position (line number or message number), time and role.
- **Hit**: one matching line or message — source, position, time, the matching text with the match
  marked, live/ended/on-screen state.
- **History state**: per host — usage, limit, free space, recording on/off, indexing progress,
  paused reason, skipped lines.
- **Search**: a query, filters and limit sent to each connected host, producing a stream of hits
  and a final summary per host.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: On a host holding 1 GB of history, a search for a string that occurs fewer than 100
  times shows its first hit within 1 second and all hits within 2 seconds.
- **SC-002**: A session printing 1,000,000 numbered lines (at full speed) has exactly those lines,
  in order, numbered 1–1,000,000, in its recorded history — also when a daemon handover happens in
  the middle.
- **SC-003**: Printing 100 MB through a recording session takes at most 10 % longer than through a
  non-recording one.
- **SC-004**: A line is findable within 5 seconds after it leaves the screen; a new transcript
  message within 30 seconds after the agent writes it.
- **SC-005**: Total history usage never exceeds the size limit by more than 5 % for longer than a
  minute, and history never brings the disk's free space below 1 GB.
- **SC-006**: After a session with an env-mode key prints the key's value, the value occurs 0 times
  in any file under the host's history folder and in any search result or viewer text.
- **SC-007**: Cancelling a search stops the host's work on it within 200 ms.
- **SC-008**: Opening a hit of a live session shows the right line highlighted within 1 second in
  every test case where the line is still in the session's scrollback.
- **SC-009**: While the first indexing of 2 GB of transcripts runs, keystroke echo in a live
  session is not measurably slower (median within 5 ms of an idle host), and the daemon's resident
  memory grows by at most 15 MB.
- **SC-010**: In the owner's test, finding a line from yesterday and opening it in context takes
  under 15 seconds from pressing the palette key.

## Assumptions

- Spec 009 (merged) provides capabilities, byte streams with Bulk priority and cancellation, the
  exec-in-place handover with its memory-file state and the relay of other daemons' sessions.
- Spec 010 provides env-mode key values in the daemon's memory for the sessions holding them;
  without 010 only token-format redaction applies.
- Spec 011 provides the set of connected and pinned hosts on the client; spec 014 provides the
  link between a Claude Code session and its transcript file and the allowed transcript locations.
- Transcript formats are those observed on the development host (Claude Code, omp) and upstream
  Codex; they are undocumented and may change, so extractors are tolerant and tested on samples.
- One host user's history is private to that user; multi-user hosts keep separate histories by
  home folder.
- Out of scope: semantic or fuzzy search, regular expressions, ranking, indexing files of projects
  (spec 015), cross-host index merging or sync, exporting history, per-project recording rules,
  Gemini and other agents' transcripts, editing or deleting transcripts.
