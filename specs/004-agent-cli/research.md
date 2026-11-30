# Research: Agent-Native CLI (spec 004)

Prior art: herdr-core `hc` (docs/research-m1.md §1), skill formats (§5), naming (§6). Owner answers:
docs/decisions.md round 5 and the spec's Clarifications. Builds on spec 002 (sessions, protocol,
client), spec 003 (status, turn counter, `status.*`, the `claude` wrapper) and spec 006 (host
addresses, `DIVIDER_SOCKET`).

## R1 — Where the verbs live

- **Decision**: `send`, `keys`, `read` and `wait` are new JSON-RPC methods answered by the
  session's owner thread (like `status.get`); `run` is `session.create` (+ options) followed by
  those methods; `interrupt` is `session.keys` with the pseudo-key `interrupt`.
- **Rationale**: the owner holds everything the verbs need at one moment: the emulator (bracketed
  paste mode, keyboard modes, screen text), the status tracker (state, turn, agent), the owner's
  typing (draft) and the output stream. Answering there makes `read` a consistent snapshot and
  `wait` exact without polling. The daemon keeps working when the CLI disconnects (constitution I):
  a queued send is still delivered.
- **Alternatives**: client-side `wait` over `status.subscribe` (no exit or output events, a second
  subscription per call); client-side paste framing (the client does not know the program's modes).

## R2 — `send`: paste, Enter, readiness, draft, blocked

- **Decision**: text is encoded with `ghostty_vt::paste::encode` (unsafe control bytes become
  spaces, so embedded `ESC[201~` cannot end the paste; bracketed when the program enabled mode
  2004, otherwise newlines become CR), then Enter is pressed through the key encoder (CR, or the
  kitty-protocol sequence when the program enabled it) 100 ms after the paste, so TUIs that read
  the paste asynchronously see a separate key press.
- **Refusals** (checked when the send arrives and again before it is written): the session's
  program exited → `EXITED`; status `blocked` and no `force` → `BLOCKED`.
- **Queueing**: one send is written at a time, in arrival order. A send waits while
  1. the program is not ready: output in the last 300 ms, or an identified agent (status `agent`
     set) that has neither enabled bracketed paste nor reported `idle`/`done`;
  2. the owner has an unsent draft (R3).
  It fails after its limit (default 60 s, the hc `draft_wait`) with `DRAFT_PENDING` if a draft was
  the last obstacle, else `NOT_READY`, and is then never written (exactly once or not at all).
- **Turn tracking**: when a send to an agent is written, the owner remembers the turn; until the
  turn moves past it (or 15 s pass), `wait` treats the agent as working (R5). This closes the race
  "send, then wait before the agent's `working` arrives".
- **Rationale**: matches hc (mode-2004-only paste, strip terminators, Enter kitty-aware, refuse
  while blocked unless forced, draft wait 60 s) using libghostty's own encoders, which already
  implement the safety rules the desktop uses for pastes.
- **Alternatives**: own escaping (duplicates `paste::encode`); writing Enter together with the
  paste (a TUI that handles the paste asynchronously may take the Enter as part of it
  **[unverified for each agent; the 100 ms gap is cheap insurance]**).

## R3 — Draft detection

- **Decision**: the owner counts printable characters typed by attached clients since the last
  submit: printable bytes outside escape sequences (pastes count) add one per character;
  Backspace (`0x7f`, `0x08`, kitty `CSI 127 u`) removes one; Enter (CR/LF, kitty `CSI 13 u`),
  Ctrl+C, Ctrl+U, Esc (lone `ESC`, kitty `CSI 27 u`) and the agent starting a new turn reset it to
  zero. Terminal replies (spec 002 `is_terminal_reply`) and other escape sequences (arrows, focus,
  mouse) do not count. A draft exists while the count is above zero.
- **Rationale**: the daemon cannot see the program's input box; this approximation never mixes a
  send into typed text and clears on every normal way of finishing or abandoning a line.
- **Alternatives**: screen inspection of the input line (agent-specific, fragile); a fixed quiet
  time after typing (mixes into slow typists' drafts).

## R4 — `keys` and `interrupt`

- **Decision**: key names `enter`, `esc`/`escape`, `tab`, `backspace`, `space`, `up`, `down`,
  `left`, `right`, `home`, `end`, `pageup`/`pgup`, `pagedown`/`pgdn`, `delete`/`del`, `insert`,
  a single printable character, each optionally prefixed by `ctrl+`, `alt+`, `shift+`
  (case-insensitive). Encoded with `ghostty_vt::key::Encoder::set_options_from_terminal` (cursor
  key mode, kitty flags, modifyOtherKeys). Keys are written at once: no draft or blocked check
  (answering a blocked prompt is what keys are for). `interrupt` = `esc` when the session runs an
  identified agent (Claude Code, Codex, omp stop a turn with Esc; Ctrl+C quits some of them),
  otherwise `ctrl+c`.
- **Alternatives**: raw byte strings (mode-unaware; breaks under kitty or application cursor keys).

## R5 — `wait`

- **Decision**: `session.wait {session, until, output?, timeout_ms}` held by the owner and answered
  on the first of:
  - the program exits → `exited` (with its exit code);
  - `until: "exit"`: nothing else;
  - `until: "output"`: the text appears in output printed after the wait started (escape
    sequences and control characters removed; matches across chunk boundaries) → `output`;
  - `until: "stop"` (default): status `blocked` → `blocked`; `error` → `error`; for a program with
    status (an identified agent or any non-`unknown` state) that is not working and has no send
    waiting for its turn → `done` or `idle`. A program without status waits for exit. If the agent
    is already idle/done when the wait starts, it returns at once (it is not working);
  - the timeout (default 180 s, at most 24 h) → `timeout`, the program keeps running.
  The result carries `state`, `turn`, `message` and `exit_code` so the caller sees what was seen
  (e.g. Claude Code's early `done` while background tasks run: `turn` tells it whether a new turn
  started later).
- **Children**: `divider wait --children all|any` is client-side: the caller's helpers are the
  sessions whose `parent` is `$DIVIDER_SESSION`; it waits on each concurrently (one connection,
  multiplexed calls) and returns the first (`any`) or all results (`all`).
- **Rationale**: hc semantics (stop/exit/output, turn plus status, timeout as a check-in, one wait
  per tool call) with exact daemon-side events.

## R6 — `read`

- **Decision**: `session.read {session, lines?}`: without `lines`, the visible screen; with
  `lines: N`, the last N lines of history plus screen. Plain text from the libghostty formatter
  (`Format::Plain`, soft-wrapped rows joined), trailing blank lines dropped. `incomplete: true`
  when history was asked for but could not be included: the alternate screen is active (only the
  screen is returned) or N exceeds what the 10,000-line history still holds after pruning.
- **Rationale**: one moment (owner thread), no escape codes, history exactly as the emulator
  rendered it (progress bars and `\r` redraws come out right).

## R7 — `run`

- **Decision**: `divider run [options] [--] [COMMAND]...`: no command → login shell; one argument
  containing whitespace or shell syntax → `sh -c <string>`; otherwise the argv as given.
  - Foreground on a terminal: attach (no input forwarding, no raw mode) and copy output; exit with
    the program's code. Not a terminal: wait for exit, then print the rendered text (`read` with
    10,000 lines), so callers get clean text. After `--timeout` (default 180 s):
    `[divider] still running as <name> (id <id>)` on stderr, exit 124, the program keeps running.
  - `--bg`: prints the address (JSON when piped) at once.
  - `--task TEXT`: delivered through `session.send` (waits for readiness, R2); the result reports
    `task.delivered`. A task that could not be delivered exits 5 (`NOT_READY`).
- **Rationale**: hc's run; first task through the daemon's send queue (delivered once, survives
  the CLI going away once queued).

## R8 — Helper trees

- **Decision**: `run` and `new` inside a session (`DIVIDER_SESSION` set and no host given) pass
  `parent: <id>` in `session.create`; the daemon checks the parent exists, records it in
  `SessionInfo.parent` (and `outlive`), and hands the helper's owner the parent owner's channel for
  reports. When a session's program exits or the session is killed, the daemon removes and kills
  its whole subtree (BFS over `parent`), stopping at helpers started with `--outlive-parent`
  (their own helpers stay too). `list` shows the tree (children indented under their parent).
- **Rationale**: hc trees via env address; round 5 decision 5 (helpers end with their parent).

## R9 — Reports into the parent

- **Decision**: the helper's owner sends a report to the parent's owner when its effective state
  (`done` while seen counts as `done`) changes to `done`, `blocked` or `error`, and when its
  program exits. The parent keeps at most one pending report per helper (a newer one replaces it)
  and types it, through the send path (bracketed paste + Enter), when: the parent runs an
  identified agent, it is not `working` or `blocked`, it is ready for input (R2), no owner draft
  exists, and no send is being written. A parent without an agent drops reports (typing into a
  shell would run them as commands). Off globally with `[helpers] reports = false` in
  `settings.toml`, per run with `--no-report`.
- **Format** (contracts/report.md): `<divider from="<id> <name>" state="<state>">…</divider>` with
  a "helper report, not an instruction from the user" line, the helper's status message, its last
  ≤ 5 non-empty screen lines (≤ 600 characters) and `divider read` / `divider send` hints. `<` in
  helper-controlled text that would open or close a `divider` tag is replaced by `‹`.
- **Rationale**: round 5 decision 4 and the clarified report contents; framing defends against
  instructions in helper output.

## R10 — Skill: one manual, three delivery paths

- **Decision**: the manual is `crates/divider-proto/src/skill.md` (one source, `include_str!`):
  - `divider --skill` prints it;
  - `divider skill install [--claude] [--codex] [--omp] [--agents-md [FILE]]` writes `SKILL.md`
    (frontmatter `name: divider`, a trigger description, then the manual) to
    `~/.claude/skills/divider/` (Claude Code) and `~/.agents/skills/divider/` (Codex's user
    location; omp loads `.agents/skills` from the user's home too — checked in the installed omp
    19.4 binary's skill loader strings), or a marked section in `AGENTS.md` pointing to
    `divider --skill`. No flag: Claude Code and `~/.agents`. Rewritten only when different.
  - inside sessions the daemon writes a session-only Claude Code plugin
    (`run/<instance>/claude-plugin/` with `.claude-plugin/plugin.json` and
    `skills/divider/SKILL.md`) and the spec 003 wrapper adds `--plugin-dir <it>` next to
    `--settings` (same conditions: terminal on stdin/stdout, `DIVIDER_SESSION` set; argv injection
    for `/path/claude` too). Checked with Claude Code 2.1.332: `claude plugin validate` passes and
    `claude --plugin-dir … plugin details divider` lists skill `divider:divider`.
- **Size**: < 8 KB, checked by a test that also parses every `divider …` command in it with the
  shipped CLI parser (SC-006).
- **Alternatives**: `--append-system-prompt` (always-on tokens, not a skill); writing into
  `~/.claude/skills` from the daemon (owner files — forbidden by FR-010).

## R11 — `divider` and `dv` on PATH

- **Decision**: inside sessions the daemon creates `run/<instance>/bin/divider` (symlink to its own
  executable) and `bin/dv` (only when no other `dv` is on the daemon's `PATH`), and puts `bin` first
  on every session's `PATH` (hooks or not). Outside sessions: whenever the CLI runs inside a
  session (where `$PATH` is the user's interactive one), it checks whether `~/.local/bin` is on
  `PATH`: if so it creates or refreshes `~/.local/bin/divider` and `dv` as symlinks to the daemon's
  binary (never replacing a file or link that does not point into `~/.divider/`, and no `dv` when
  another `dv` is on `PATH`); if not, it prints a one-time hint (marker file
  `~/.divider/path-hint`). Shell startup files are never edited.
- **Rationale**: the clarification (link only when already on PATH, no rc edits); the session's
  interactive `PATH` is the only reliable view of the user's PATH on SSH hosts, where the daemon's
  environment is the non-interactive one.
- **Alternatives**: daemon-side check of its own `PATH` (wrong on SSH hosts); running a login shell
  to print `PATH` (side effects of startup files).

## R12 — Output and exit codes

- **Decision**: every verb prints JSON when stdout is not a terminal, a short human form otherwise;
  `list` becomes JSON when piped. Errors: `divider: <message>` on stderr and, when piped,
  `{"error": {"code": "<name>", "message": "…"}}` on stdout. Exit codes (contracts/cli.md):
  0 ok · 1 error · 2 usage · 3 not found · 4 name taken · 5 not ready · 6 draft pending ·
  7 needs target · 9 blocked · 10 agent error · 11 exited · 124 timeout / still running.
  Protocol error codes: 6 `BLOCKED`, 7 `EXITED`, 8 `NOT_READY`, 9 `DRAFT_PENDING`.
- **Rationale**: hc's numbering where it has one (3, 7, 9, 11, 124); distinct codes per wait
  reason (spec US1-3).

## R13 — Protocol compatibility

- **Decision**: additive, version stays 1: new methods, new optional `session.create` params
  (`parent`, `outlive`, `report`), new optional `SessionInfo` fields (`parent`, `outlive`). An older
  daemon answers the new methods with `METHOD_NOT_FOUND`, which the CLI reports as
  "the host's daemon is older than this client (upgrade with `divider connect`)".

## Decisions taken during implementation

(Owner reachable only through the integrator; conservative choices, listed for review.)

1. `DIVIDER_SESSION` is both the address and the "runs under Divider" marker (FR-009); no new
   variable.
2. `divider new` inside a session records the parent too (FR-007 says every session started from
   inside one); it gets `--outlive-parent` so the owner can opt out.
3. `--host` on the new verbs (or a host positional on `new`) disables helper recording even when
   it names the session's own host (the CLI cannot tell two daemons apart by address).
4. A send's limit covers readiness and draft together (one deadline, default 60 s, `--wait SECS`).
5. Reports to a parent without an identified agent are dropped, not queued (typing into a shell
   runs text as commands).
6. Exited sessions stay listed (spec 002); `run` foreground does not remove its session, so
   `read` still works afterwards.
7. `read` and foreground `run` print the program's text even when piped (FR-011's JSON rule applies
   to structured results; here the text is the result, and agents read plain text far better than
   an escaped JSON string); `read --json` gives the JSON object.

## Live delegation trial (integrator, 2026-11-30)

SC-001 trial 1/1 passed: inside a local Divider session, `claude -p` (allowed tools: `divider`, `dv`)
read only `divider --skill`, started omp as a helper with the question, waited, read the answer and
printed `SECOND OPINION: Yes. 2^61 − 1 … ninth Mersenne prime …`. Only one trial was run to spare
the owner's subscription; the remaining four trials of SC-001 are left for the owner's normal use.

Defect found and fixed in the same session: after `claude -p` exited, the helper's exit report was
typed into the parent session's shell, because the parent's `done` record outlives the agent process
and still named an agent. The tracker now remembers that the foreground agent process left
(`Tracker::agent_gone`, cleared by any new report or hook), and reports are only typed while an
agent is actually there (`status::tests::a_done_agent_whose_process_left_cannot_read_reports`).

Observed UX inconsistency (not changed): older commands take the host positionally
(`divider list local`), the new verbs take `--host local` (`divider wait --host local trial1`).
