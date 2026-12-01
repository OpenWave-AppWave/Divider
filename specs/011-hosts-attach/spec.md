# Feature Specification: Hosts, Attaching Existing Sessions, Cross-Host Helpers

**Feature Branch**: `011-hosts-attach`

**Created**: 2026-12-01

**Status**: Draft

**Input**: Integrator brief: "Spec 011 — hosts, attaching existing sessions, cross-host helpers.
Desktop + TUI + CLI: a host list from `~/.ssh/config` with a small parser that follows `Include`
(globs, relative to ~/.ssh), skips wildcard/Match patterns, plus `ssh -G <alias>` for the effective
HostName/User/ProxyJump; plus 'this computer', WSL distros and native Windows (specs 006/007).
Per-host state badges (connected / connecting / reconnecting with backoff / auth needed / error with
a CLI fix hint / offline with dimmed cached sessions), pinning; at startup connect only to pinned
and recently used hosts, never prompt for passwords/2FA in the background (round 9 #5). An attach
picker for existing sessions on any host (desktop + TUI), one click to open in a pane. `divider run
--on <host>` (and `new --on`): an agent on host A starts a helper on host B; A's daemon connects to
B over SSH with A's own ssh config and keys (round 9 #8); the helper tree and report semantics of
spec 004 are preserved across hosts."

## Context

The owner works across a VPS, a Mac, their Windows PC (natively and in WSL) and more servers. Today
the host list reads only the `Host` lines of `~/.ssh/config` (no `Include`, so hosts kept in
`config.d/` are missing), every host looks the same until something fails, a failed host is retried
every 30 s and may open a password or 2FA dialog in the middle of other work, and the only way to
reach existing sessions on a host is "Reopen", which opens every detached session at once. Agents
can start helpers only on their own host. Herdr shows the pattern that works (machines reconnect on
their own with backoff, dimmed cached state while lost, `! auth` / `! error` badges with a CLI fix,
no background prompts); Tern adds import from ssh config and visible connection states.
Owner decisions: `docs/decisions.md` round 9 items 5 and 8, round 4 item 9, round 6/7 (every
machine is a host), round 10 item 5 (helpers and keys). Research: `docs/research-m2.md` §Q6.

## Clarifications

### Session 2026-12-01

The owner is reachable only through the integrator: answers come from docs/decisions.md and
docs/research-m2.md, with conservative defaults recorded in research.md.

- Q: Which hosts connect automatically at startup? → A: This computer always; WSL distros and SSH hosts only when pinned or used in the last 14 days (at most the 10 most recent besides the pinned ones). Every other host is listed and connects only when the owner acts on it (round 9 #5).
- Q: What counts as "background"? → A: Every connection attempt the owner did not start in that moment: startup connects, automatic reconnects, retries with backoff, refreshes. Only an owner action on that host (new terminal, attach, sign in, connect, opening a cached session) may show a password, 2FA or host-key prompt; a password typed then is reused silently for reconnects while the app runs (round 4 #9); 2FA codes never are.
- Q: How does the desktop look when a host needs a password in the background? → A: The host shows "Sign in needed" with a "Sign in" action and stops retrying; nothing pops up.
- Q: How long between retries? → A: One quick retry (a fraction of a second, for blips and Divider updates), then intervals doubling from 1 s up to 2 minutes (herdr), reset on success; "Retry now" is always available. Sign-in-needed and errors that cannot fix themselves (changed host key, unsupported platform, broken ssh config) stop automatic retries.
- Q: Does the TUI get its own SSH connections to other hosts? → A: No. The TUI asks its own daemon, which reaches other hosts with that machine's ssh config and keys, the same way `run --on` does (round 9 #8). The TUI shows the daemon's host list and states; pinning is a desktop concept (it decides what the app connects to at startup).
- Q: Which credentials does A's daemon use to reach B? → A: A's own `~/.ssh/config`, keys and the agent named by `IdentityAgent` there; never a prompt, never an agent forwarded from the desktop's connection (it would work only while the desktop is connected, which round 9 #8 rejected). Unknown host keys are not accepted automatically.
- Q: Do helpers on another host get vault keys (spec 010)? → A: No. A key's project is a folder on one host, so a helper on another host never shares its parent's project and inherits nothing; `--key` together with `--on` is refused, because key values would pass through A. To give keys to work on B, the owner starts that session on B directly with keys (spec 010).
- Q: What happens to a helper on B when the link from A to B drops? → A: It keeps running (constitution I). A shows it as unreachable, keeps retrying, and on reconnect reports its current state once if that changed; if the parent ended meanwhile, A ends the helper as soon as B is reachable again.
- Q: What does "attach" open on the desktop? → A: A picker per host listing all its sessions (status, name, agent, project, age, whether another client has it open); one click opens the session in a pane (or focuses the pane that already shows it); "Open all detached" replaces the old per-host "Reopen".
- Q: Are cached sessions of an offline host trusted? → A: They are shown dimmed with their last known name, project and age, and never with a live status mark — a stale "waiting for you" must not light the one warm colour.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - A complete, honest host list (Priority: P1)

The owner opens the host list and sees this computer, their WSL distros (Windows) and every
concrete host from their ssh configuration, including hosts kept in included files, without
wildcard or conditional entries. Each SSH host shows where it really goes (user, address, port,
jump host) as ssh itself would resolve it, and every host shows its state at a glance.

**Why this priority**: Everything else (pinning, attach, helpers on other hosts) starts from a host
list that is complete and correct.

**Independent Test**: With a config that includes `config.d/*` and a relative `work.conf`, uses
`Host=name` and quoted names, and contains `Host *`, `Host !bastion *.corp` and a `Match` block,
the list shows exactly the concrete aliases in file order, each with its effective target, and none
of the patterns.

**Acceptance Scenarios**:

1. **Given** an ssh config with `Include` lines (globs, relative paths, `~`), **When** the host list is built, **Then** hosts from every included file appear, in the order ssh reads them, each once.
2. **Given** `Host` lines with wildcards, negations or `Match` blocks, **When** the list is built, **Then** none of the patterns appear as hosts.
3. **Given** an alias whose `HostName`, `User`, `Port` or `ProxyJump` come from other blocks or included files, **When** the list shows it, **Then** the shown target equals what ssh resolves for that alias.
4. **Given** a config using `Match exec`, **When** the list is built, **Then** no command from the config is run to build it; aliases are listed without a resolved target.
5. **Given** Windows, **When** the list is built, **Then** it starts with this computer (native Windows host), then the WSL distros, then the ssh aliases; on macOS/Linux with this computer, then the ssh aliases.
6. **Given** a missing, unreadable or cyclic include, **When** the list is built, **Then** the rest of the list is still shown.

---

### User Story 2 - Hosts connect quietly and say what is wrong (Priority: P1)

At startup the app connects to this computer and to the hosts the owner pinned or used recently,
without a single prompt. Each host shows its state: connected, connecting, reconnecting (with the
time to the next attempt), offline (its last known sessions dimmed), sign-in needed, or an error with
a one-line command that shows or fixes the problem. Lost hosts come back on their own.

**Why this priority**: The owner has many hosts; surprise password and 2FA dialogs and silent
failures are what makes a multi-host tool unusable (round 9 #5).

**Independent Test**: Pin four hosts: one reachable with a key, one needing a password, one needing a
2FA code, one switched off. Start the app: no dialog appears; the first host is connected, the
second and third show "Sign in needed", the fourth shows offline with its cached sessions dimmed.
Click "Sign in" on the second: the password prompt appears and the host connects. Switch the fourth
host on: it connects by itself within the retry interval.

**Acceptance Scenarios**:

1. **Given** pinned and recently used hosts, **When** the app starts, **Then** it connects to exactly those plus this computer, and to no other host.
2. **Given** any connection attempt the owner did not start, **When** ssh would ask for a password, a 2FA code or a host-key confirmation, **Then** no prompt is shown, the host shows "Sign in needed" with the kind of sign-in, and automatic retries stop.
3. **Given** a host showing "Sign in needed", **When** the owner chooses "Sign in", **Then** the prompt is shown once and on success the host connects; a password given there is reused for later reconnects while the app runs.
4. **Given** a connected host whose network drops, **When** the connection is lost, **Then** the host shows "reconnecting" with the attempt and the time to the next attempt, retries follow one quick retry and then intervals doubling from 1 s up to 2 minutes, and on success the host is connected again without owner action.
5. **Given** a host that could not be reached since the app started, **When** it is listed, **Then** it shows "offline" with the sessions it had the last time it was connected, dimmed and without live status marks, and keeps retrying.
6. **Given** a failure that cannot fix itself (changed host key, broken ssh config, unsupported platform, missing host build), **When** it happens, **Then** the host shows "error" with the reason and a single command the owner can run to see or fix it, and automatic retries stop until the owner retries.
7. **Given** any host, **When** the owner pins or unpins it, **Then** the choice survives restarts and changes only what connects at startup.

---

### User Story 3 - Attach to an existing session on any host (Priority: P1)

The owner picks a host and sees all its sessions — which agent, which project, its status, how long
since it last did something, whether another window has it open — and opens one in a pane with one
click. In the TUI the same picker lists the hosts the server can reach and their sessions.

**Why this priority**: Sessions outlive clients (constitution I); getting back to the right one
quickly is the daily path, and today it is "open all of them".

**Independent Test**: On a host with five sessions (two attached elsewhere), open the attach picker
from the host list: five rows with status marks; click one: it opens in a pane showing its current
screen; click it again: the existing pane is focused instead of a second one. In the TUI on the VPS,
press the attach key, choose another host, choose a session: it opens in a pane.

**Acceptance Scenarios**:

1. **Given** a host, **When** the owner opens its attach picker, **Then** every session of that host is listed with status mark, name, agent, project, age and an "open elsewhere" note when another client is attached, ordered as the sidebar (needs you, working, done, idle, exited).
2. **Given** the picker, **When** the owner clicks (or presses Enter on) a session, **Then** a pane opens attached to it with its current screen, or the pane already showing it is focused.
3. **Given** a host that is not connected, **When** the owner opens its picker, **Then** the app connects (this is an owner action, so prompts are allowed) and fills the list when connected, showing connection progress and errors in place.
4. **Given** the picker, **When** the owner chooses "Open all detached", **Then** every session without an attached client opens in its own pane (the former "Reopen").
5. **Given** the TUI, **When** the owner opens the attach picker, **Then** it lists the hosts the TUI's own host can reach with their states, then the chosen host's sessions, and Enter opens the session in a pane; a host that needs a password shows how to fix it from the server instead of prompting.
6. **Given** a session reached through another host that becomes unreachable, **When** the link comes back, **Then** reopening the pane resumes the screen without lost or repeated output.

---

### User Story 4 - An agent starts a helper on another host (Priority: P2)

An agent on host A runs `divider run --on B …` (or `divider new --on B`). The helper starts on B in
a persistent session, belongs to the agent like any helper: it appears under its parent, its reports
come back into the parent's input marked with the host, it can be read, sent to, waited on and
interrupted through the same commands, and it ends when the parent ends unless started to outlive
it. A's daemon reaches B by itself, with A's ssh config and keys, whether or not the desktop is
connected.

**Why this priority**: Delegation across machines (GPU box, macOS builder, Windows tester) is the
next step after spec 004's helpers, but it depends on the host links and states above.

**Independent Test**: In a Claude Code session on the VPS, run `divider run --on mac --bg --name
build -- make test`; `divider list` shows `build` under the agent, marked "on mac"; when it finishes
the agent's input receives a helper report naming host `mac`; `divider read build` works; ending the
agent's session ends `build` on the Mac; with `--outlive-parent` it survives.

**Acceptance Scenarios**:

1. **Given** a session on A, **When** a program in it runs `divider run --on B` (foreground or background), **Then** the program starts in a new session on B, recorded as a helper of the session on A, and the foreground run streams its output and returns its exit code as a local run does.
2. **Given** a helper on B, **When** it becomes done, blocked or errors, or exits, **Then** one framed report is typed into the parent's input on A with the spec 004 rules (draft protection, one pending report per helper), naming the host, with reply hints that work from A.
3. **Given** a helper on B, **When** the agent on A uses read, send, keys, interrupt or wait on it by its address on A, **Then** they behave as for a local helper; `wait --children` includes it.
4. **Given** a parent on A with helpers on B, **When** the parent ends, **Then** the helpers on B end too, except those started to outlive their parent; helpers that the helper started on B end with it (spec 004 rule applied on B).
5. **Given** A cannot reach B (offline, needs sign-in, host key unknown, error), **When** `run --on B` is called, **Then** it fails within 60 s with a distinct exit code, the reason, and the command to run on A that shows or fixes it; nothing is prompted.
6. **Given** the link from A to B drops while a helper runs, **When** it drops, **Then** the helper keeps running on B, A lists it as unreachable, waits on it keep waiting until their timeout, and when the link returns its current state is reported once if it changed.
7. **Given** a helper started with `--key` and `--on`, **When** the command runs, **Then** it is refused before anything starts and no key value leaves the vault.
8. **Given** B's own session list, **When** a helper started from A is listed there, **Then** it shows which host and session started it.

---

### User Story 5 - Host details for scripts and agents (Priority: P3)

`divider hosts` shows every host with its kind and effective target, as text on a terminal and JSON
when piped, so agents know which `--on` names exist and where they go.

**Why this priority**: Agents need the names to use `--on`; humans need to check what an alias
resolves to.

**Independent Test**: `divider hosts | jq '.[] | select(.kind=="ssh") | .target'` prints the resolved
`user@host:port` (and jump host) of every alias.

**Acceptance Scenarios**:

1. **Given** any machine, **When** `divider hosts` runs, **Then** each host is listed with kind and, for SSH aliases, the effective user, address, port and jump host when they could be resolved.
2. **Given** stdout is not a terminal, **When** it runs, **Then** the output is JSON with stable fields.

### Edge Cases

- The same alias appears in several files or several `Host` lines: listed once, at its first place.
- Alias spelled with different case in two places: ssh matches case-insensitively, so it is one host.
- An `Include` inside a `Host` or `Match` block: its hosts are listed (listing is harmless; ssh decides what applies).
- Include depth beyond 16 or a cycle: deeper files are skipped, the rest is listed.
- `ssh -G` missing, failing or slow: the alias is listed without a target.
- Two windows of the desktop: pins and the cache are one file; the last write wins.
- A host removed from ssh config while pinned: it stays in the pinned list, marked "not in ssh config", until unpinned.
- WSL distro that is not running: connecting boots it (spec 006); it auto-connects only when pinned or recent.
- The machine sleeps and wakes: connections that died show reconnecting and come back with backoff; "Retry now" connects at once.
- A password changes while the app runs: the remembered one is rejected once, forgotten, and the host shows "Sign in needed" (no retry loop that could lock the account).
- Host key changed: never accepted automatically, shown as an error with the command to inspect it.
- `run --on` with the caller's own host (`--on local`, or an alias that leads back to the same Divider daemon): the same as a local helper.
- `run --on B` where B is a different platform and has no Divider of A's build: refused with the hint to connect to B once from the desktop app (which carries every platform's build).
- Helper on B starts its own helper on C: each daemon keeps its own direct helpers; ending the top parent ends the chain hop by hop.
- A's daemon is replaced by a newer build (spec 009 handover): helper records move with it; links to B reconnect.
- B's daemon hands over to a newer build: A's link reconnects and keeps the helper (same session set).
- A's daemon stops without a handover (reboot): helpers on B keep running, marked with their origin on B, and the owner can end them there.
- Name collisions: a helper name must be unique on A and on B.
- A session reached through a link is attached by two clients: both see it, as with local sessions.
- A cached session of an offline host is clicked: the host connects (owner action) and the session opens if it still exists, otherwise a notification says it ended.
- Duplicate view: the desktop is connected to both A and B and A has a helper on B: the helper is listed once.

## Requirements *(mandatory)*

### Functional Requirements

**Host list**

- **FR-001**: The host list MUST contain this computer (native on Windows, spec 007), the visible WSL distros (Windows, spec 006) and every concrete host alias from the user's ssh configuration, in that order, without duplicates.
- **FR-002**: Reading the ssh configuration MUST follow `Include` the way ssh does for user configurations (several paths per line, `~` and environment references, paths relative to `~/.ssh`, wildcards expanded in lexical order, included files read in place, nesting up to 16 levels, cycles skipped); missing or unreadable files MUST be skipped without hiding the rest.
- **FR-003**: Host patterns (containing `*` or `?`, or negated with `!`) and `Match` conditions MUST NOT be listed as hosts; `Host=name` and quoted names MUST be read; keywords MUST be case-insensitive; aliases MUST be deduplicated case-insensitively keeping the first spelling and position.
- **FR-004**: Each SSH alias MUST show its effective user, address, port and jump host as resolved by the system ssh for that alias, when it can be resolved within 3 seconds; resolution MUST NOT run commands from the configuration (`Match exec`), and failures MUST leave the alias listed without a target.

**Host state and policy**

- **FR-005**: Every listed host MUST have exactly one state: not connected, connecting, connected, reconnecting (attempt and time to the next one), offline (time to the next attempt), sign-in needed (password, 2FA code, key, or host key) or error (reason and a fix command), shown in the desktop host list, the command palette, the status line and the TUI attach picker.
- **FR-006**: Connection attempts the owner did not start MUST NOT show any prompt; when one would be needed, the host MUST enter "sign-in needed" with the kind of sign-in and stop retrying until the owner signs in or retries. Passwords given during an owner action MAY be reused silently for reconnects while the app runs; 2FA answers MUST NOT be reused.
- **FR-007**: Lost or failed connections MUST be retried automatically — one quick retry within 1 s, then intervals doubling from 1 s to at most 2 minutes — reset after a successful connection, except for sign-in-needed and for errors that cannot fix themselves (changed host key, invalid ssh configuration, unsupported platform, missing host build), which wait for the owner; "Retry now" MUST be available in every non-connected state.
- **FR-008**: Each failure MUST be classified (offline, sign-in needed, error) from what ssh and the host reported, and every sign-in-needed and error state MUST carry one shell command that shows or fixes the problem.
- **FR-009**: The owner MUST be able to pin and unpin any host; pins MUST persist across restarts.
- **FR-010**: At startup the desktop MUST connect to this computer and to pinned hosts and hosts used in the last 14 days (at most 10 besides the pinned ones), and to no other host; using a host means opening, attaching or creating a session on it.
- **FR-011**: The desktop MUST remember, for pinned and recently used hosts, the session list of the last connection (name, agent, project, last activity) and show it dimmed and without live status marks while the host is offline or reconnecting; opening such a session MUST connect as an owner action and open it if it still exists.

**Attach**

- **FR-012**: The desktop MUST offer, per host, an attach picker listing every session of that host with status mark, name, agent, project, age and whether another client is attached, ordered like the sidebar, with a filter; choosing a session MUST open it in a pane with one click, or focus the pane already showing it; "Open all detached" MUST open every session without an attached client.
- **FR-013**: The TUI MUST offer an attach picker listing the hosts its daemon can reach (the daemon's host list) with their states, then the chosen host's sessions; choosing one MUST open it in a pane through the TUI's own daemon; the TUI MUST NOT prompt for another host's credentials and MUST show the fix command instead.
- **FR-014**: Sessions reached through another daemon MUST keep exact resume (no lost or repeated output) across reattaching after a link loss.
- **FR-015**: When a client sees the same session both directly and through another host's daemon, it MUST list it once and open it directly.

**Cross-host helpers**

- **FR-016**: `divider run` and `divider new` MUST accept `--on HOST` (any host address as seen from the daemon that serves the command); the daemon MUST start the program on that host in a new session recorded as a helper of the calling session (when called from inside a session), with the outlive and report options of spec 004.
- **FR-017**: The daemon MUST reach the other host with its own machine's ssh configuration, keys and configured agent, with no prompt of any kind, without using an agent forwarded to it, and without accepting unknown or changed host keys; it MUST install its own build there when the platforms match and the build is missing, and otherwise fail with a hint.
- **FR-018**: A cross-host helper MUST appear in its parent's daemon listing under its parent, marked with its host; read, send, keys, interrupt, wait (including `--children`), rename and kill on its address MUST work as for a local helper.
- **FR-019**: Reports of cross-host helpers MUST follow spec 004 (when, delivery, text, sanitising) and name the host; reply hints MUST use addresses valid on the parent's host.
- **FR-020**: Ending a parent MUST end its cross-host helpers unless they outlive it; when the other host is unreachable, the end MUST be retried until it succeeds while the parent's daemon runs.
- **FR-021**: A link loss MUST NOT end or pause a cross-host helper; the parent's daemon MUST list it as unreachable, keep reconnecting with the backoff of FR-007, keep waits pending until their own timeout, and after reconnecting report the helper's current state once if it differs from the last report.
- **FR-022**: `run --on` / `new --on` MUST fail within 60 s with a distinct exit code, the host state and its fix command when the host cannot be reached; MUST refuse `--key`; and the parent's daemon MUST never pass key values or grants to the other host.
- **FR-023**: The helper's session on the other host MUST show which host and session started it, in that host's listings (CLI, TUI, desktop).
- **FR-024**: Cross-host helper records MUST survive a spec 009 handover of the parent's daemon, and links MUST survive a handover of the other host's daemon (same session set).

**CLI**

- **FR-025**: `divider hosts` MUST list every host with kind and, for SSH aliases, the effective target, as a table on a terminal and JSON when piped; the agent manual (`divider --skill`) MUST describe `--on` and how to find host names.

### Key Entities

- **Host entry**: an address (`local`, `wsl:<name>`, an SSH alias), a label, a kind, and for SSH an effective target (user, address, port, jump host).
- **Host state**: one of the FR-005 states, with attempt count, next retry time and, when not connected, a problem (class, kind of sign-in, message, fix command).
- **Host preferences** (desktop): pinned, last used, and the cached session list of the last connection.
- **Host link** (daemon): the daemon's own connection to another host, with its state, used by cross-host helpers and the TUI attach picker.
- **Cross-host helper**: a session on host B recorded under a parent session on host A, with outlive/report flags, reachability and the last reported state.
- **Origin**: on host B, the label of the host and session that started a helper.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: For a fixture configuration with nested includes, relative and `~` paths, globs, `Host=` and quoted forms, patterns, negations and `Match` blocks, the host list equals the expected alias list exactly (100%), and builds in under 50 ms for 500 aliases.
- **SC-002**: In a startup with four pinned hosts (key, password, 2FA, unreachable), zero prompts appear before an owner action, and every host reaches its final badge (connected, sign-in needed ×2, offline) within 30 s.
- **SC-003**: After a network loss the host shows reconnecting within 45 s; after the network returns it is connected again within the current retry interval plus 10 s (never more than 2 min 10 s) without owner action, and no retry interval exceeds 2 minutes.
- **SC-004**: From the host list, an existing session on a connected host opens in a pane in at most two clicks and shows its screen within 2 s; opening it again focuses the existing pane in 100% of trials.
- **SC-005**: In an end-to-end test with two hosts, a helper started with `run --on` is listed under its parent within 2 s, its "done" report reaches the parent within 3 s of the state change, and ending the parent ends it on the other host within 5 s; an outliving helper survives.
- **SC-006**: With the link cut for 60 s while the helper finishes, the helper keeps running (pid unchanged), and after the link returns exactly one report with the final state reaches the parent.
- **SC-007**: Every failure class in the contract's table (from captured ssh outputs) maps to its badge and a non-empty fix command in 100% of cases; `run --on` with `--key` is refused in 100% of cases with no key value sent.

## Assumptions

- Builds on specs 002 (SSH transport, bootstrap, reconnect), 004 (helpers, reports, CLI), 005 (TUI), 006/007 (this computer, WSL, native Windows) and 009 (protocol capabilities, relay of sessions of another daemon, handover). Where 009's documents are not final, the plan states the assumed contract.
- Key vault (spec 010) rules apply unchanged; this spec only adds the refusal of keys for helpers on another host.
- The system `ssh` supports `-G` (OpenSSH ≥ 6.8, Win32-OpenSSH 8.x); without it, targets are not shown.
- Only the user's ssh config is read for the list; the system-wide config contributes no aliases (it normally holds defaults and patterns).
- Agents already have full permissions on their host (round 1 #14), including running `ssh` with the same keys, so letting the daemon reach other hosts with those keys gives agents no new power.
- The desktop keeps its own direct connections; daemon links serve the TUI, the CLI and agents.
