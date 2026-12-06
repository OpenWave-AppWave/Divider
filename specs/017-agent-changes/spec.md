# Feature Specification: Agent Changes

**Feature Branch**: `017-agent-changes`

**Created**: 2026-12-01

**Status**: Draft

**Input**: Integrator brief: "Feature 017 agent changes: diffs since HEAD AND per agent turn now
(round 9 #3). Research: docs/research-m2.md Q4 (Conductor checkpoints, T3 Code, Emdash; ADR-008
refs `refs/divider/checkpoints/*`; temporary index + add -A + write-tree + commit-tree at status
transitions to working, never touching the user's index; git-produced patches rendered with the
gpui-kit Diff split/unified). Scope: daemon git module (status, diff vs HEAD incl. untracked,
per-turn checkpoint capture on spec 003 status transitions and turn counter, diff between
checkpoints, retention/GC of refs, large repos/binaries), RPC + change-driven refresh, desktop
Changes card (file list Changed/Untracked, per-turn timeline per session, split/unified toggle,
open in editor via 016 if present, revert file/hunk to checkpoint with confirmation), TUI
summary, CLI `divider changes [--turn N] [--json]` for agents (skill text), behaviour across
handover, worktrees. Codes 110–119, ADR-030."

## Context

The owner delegates work to agents and must review what they produced (PRODUCT.md: "review what
agents produced"). Today that means a terminal with `git diff`, which shows neither untracked
files nor what one particular answer of an agent changed. Round 9 #3 decided: show the changes
since the last commit **and**, from the start, the changes of every agent turn, kept as
checkpoints in hidden git references (ADR-008) so nothing appears on the owner's branches.
Prior art (docs/research-m2.md Q4): Conductor captures the working state before each agent reply
and lets the owner review and revert per turn; T3 Code wraps every turn in hidden checkpoints
(and breaks when a thread moves between worktrees); Emdash lists changed files that refresh from
file and git events with a unified/split toggle. Spec 003 already counts turns (the counter rises
each time an agent starts working on a new task), spec 015 provides the host's file watching and
safe file replacement, and spec 016 the editor.

## Clarifications

### Session 2026-12-01

Owner reachable only through the integrator: answers come from docs/decisions.md (round 9 #3,
round 11 order, ADR-001/008/014/020), docs/research-m2.md Q4, specs 003/009/015 and conservative
defaults. Details: research.md "Decisions".

- Q: What exactly is a turn? → A: Spec 003's turn: it starts when the agent's status enters "working" from not working (idle, done, error, unknown) — the moment the turn counter rises — and ends when the status leaves working/blocked for any other state, when the program exits, or when the next turn starts. Waiting for the owner (blocked) does not end a turn: approving a permission continues it, as in spec 003.
- Q: How fast must the list follow changes? → A: Within 3 seconds while an agent of that working tree is working (or when the change is in a folder that already holds a listed file, or in git's own state); within 10 seconds otherwise (e.g. the owner's editor creating a file in a new folder while no agent works). Refresh (F5) is immediate.
- Q: Which repository do a session's turns belong to? → A: The session's project (spec 005: the repository or worktree root of the folder it started in), when that is a git working tree. Sessions started outside a repository have no turns; the "since last commit" view still works for any repository the owner opens.
- Q: Does a turn show only that agent's edits? → A: It shows everything that changed in the working tree during the turn. When other sessions worked in the same working tree at the same time, the turn is marked "overlapped with <names>" so the owner knows the changes may mix. Separate worktrees per task (spec 020) avoid the mix.
- Q: Are staged and unstaged changes shown separately? → A: No. "Changed" means the working tree differs from the last commit (staged or not); "Untracked" means files git does not track and does not ignore. Staging, committing and pushing belong to the later PR flow (ADR-008).
- Q: What does "revert" restore, and how is it protected? → A: The file (or one change hunk) goes back to the older side of the diff being viewed: the last commit for "since last commit", the turn's start for a turn. A confirmation names the file, the host and what it goes back to, and says when later changes are discarded too or when the file will be deleted (it did not exist then). The revert is refused if the file changed since the diff was shown. The version replaced is kept for 7 days and the notification offers Undo.
- Q: Does Divider ever change the owner's git state? → A: Never the index (staging area), HEAD, branches, tags, stash or configuration. It only adds and deletes its own hidden references and the objects they need, and writes working-tree files only for a revert the owner confirmed.
- Q: How long are checkpoints kept? → A: The newest 200 turns of each session; all checkpoints of a session 7 days after it ended; revert backups 7 days. Divider deletes only its references; git's own housekeeping later removes the unreferenced data.
- Q: Large repositories and files? → A: The "since last commit" list shows at most 5,000 files with the total; a diff over 4 MB is not shown (open the file instead); binary files show "binary" and sizes; untracked files over 16 MB are not captured in checkpoints (marked "not captured"); a single checkpoint that would have to store more than 10,000 new files is skipped with the reason.
- Q: Where does it live in the desktop? → A: A third mode "Changes" in the explorer card of spec 015 (Ctrl+Shift+G), following the same root, with the files changed since the last commit and the turn timeline of each session; a file opens in a diff card in the dock (reused like the file card, "to the side" makes another), with a Unified/Split toggle that is remembered.
- Q: How much in the TUI? → A: An overview (prefix key then `D`): files changed since the last commit and the focused session's turns with counts; Enter shows a file's diff in a new tab through a pager. No revert in the TUI.
- Q: Is the CLI for agents too? → A: Yes. `divider changes` lists changes since the last commit, `--turn N` (or `last`) a turn of the calling session, `--turns` the timeline, `--patch` prints the diff; it is added to the agent manual so an agent can check what it or its helper changed.
- Q: What about sessions of an older daemon shown through the 009 relay, and other hosts? → A: Checkpoints are captured by the daemon that owns the session (older daemons capture nothing). The changes view belongs to the host's repositories: each client asks the daemon of the host it shows; nothing is forwarded through the relay or host links.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - See what changed since the last commit (Priority: P1)

The owner opens the Changes view beside an agent's terminal. It lists every file of that project
that differs from the last commit, grouped as Changed and Untracked, with what happened to each
(modified, added, deleted, renamed) and added/removed line counts. Clicking a file shows its
diff, in one column or side by side. When the agent writes more, the list and the open diff
update by themselves.

**Why this priority**: Reviewing agent output without a second tool is the reason this feature
exists, and "since the last commit" is the view every reviewer starts with.

**Independent Test**: In a repository on a host, modify two tracked files, delete one, rename one,
create an untracked file and an untracked binary; open the Changes view: groups, kinds and
counts match `git status`/`git diff HEAD`; open each diff in both layouts; while an agent session
of the project is working, let a script modify a listed file and create a new one in another
folder: both appear within 3 seconds; with no agent working, the new file appears within 10.

**Acceptance Scenarios**:

1. **Given** a focused session in a repository, **When** the Changes view is shown, **Then** it lists the files whose working-tree content differs from the last commit under "Changed" and the untracked, non-ignored files under "Untracked", each with its kind and line counts (size for untracked files), and the branch and last commit in its header.
2. **Given** a listed file, **When** the owner opens it, **Then** a diff card shows the git diff of that file with line numbers and syntax colouring, in the layout last chosen (Unified or Split), switchable without reloading.
3. **Given** an open Changes view, **When** a program on the host changes, creates or deletes files in the project, **Then** the list (and an open diff of an affected file) is updated without any action: within 3 seconds while an agent session of the project works or when the folder already holds a listed file, within 10 seconds otherwise.
4. **Given** a binary file or a diff larger than 4 MB, **When** opened, **Then** the card says "Binary file" with the old and new sizes, or "Diff too large to show", and offers to open the file instead.
5. **Given** a repository with no commits yet, **When** the view is shown, **Then** every file is listed (added or untracked) and the header says "No commits yet".
6. **Given** a folder that is not inside a git repository, or a host without git, **When** the view is shown, **Then** it says so ("Not a git repository" / "git is not installed on <host>") and nothing else fails.

---

### User Story 2 - See what each agent turn changed (Priority: P1)

Every time an agent starts working on a new task, Divider quietly takes a snapshot of the
project's working tree, and another when the turn ends. The Changes view shows each session's
turns, newest first — "Turn 12 · working", "Turn 11 · 4m ago · 3 files +40 −2" — and selecting a
turn lists exactly the files that changed during it, with their diffs. The owner can review the
last answer of an agent even after several more turns, after the agent exited, or after Divider
was updated.

**Why this priority**: Round 9 #3 requires per-turn changes from the start; it answers "what did
it just do?" when several turns pile up between reviews.

**Independent Test**: Start an agent (Claude Code with hooks, and one program reporting status by
OSC 7501) in a repository; give it three tasks that edit, create and delete files; check that the
timeline shows three turns whose file lists and diffs match what each task did, that the running
turn updates live, that the user's index and branches are unchanged (`git status`,
`git stash list`, `git branch -a` identical before and after), and that the turns survive the
agent exiting and a daemon handover.

**Acceptance Scenarios**:

1. **Given** an agent session whose project is a git working tree, **When** its status enters working for a new task, **Then** a start checkpoint is recorded for that turn number; **When** the turn ends, **Then** an end checkpoint is recorded; neither changes the owner's staging area, HEAD, branches, stash or working files.
2. **Given** a session with turns, **When** the owner opens its timeline, **Then** turns are listed newest first with number, state (working / ended / interrupted), start age, duration, number of files and lines changed, and an "overlapped with <names>" note when other sessions worked in the same working tree meanwhile.
3. **Given** a turn, **When** selected, **Then** the files that changed between its start and end checkpoints are listed (a running turn: between its start and now, refreshed live), and each opens as a diff.
4. **Given** an agent that reports its status through Divider's Claude Code hooks, **When** the owner submits a prompt, **Then** the start checkpoint is complete before the agent can change any file.
5. **Given** an agent that asks the owner a question mid-turn (blocked) and continues after the answer, **When** the turn ends, **Then** it is one turn, not two.
6. **Given** an agent that committed its work during a turn, **When** that turn is viewed, **Then** the committed changes still appear as that turn's changes.
7. **Given** a session that ended (exited or killed) hours ago, **When** the owner opens the project's Changes view, **Then** its turns are still listed (marked ended) for 7 days.

---

### User Story 3 - Undo an agent's change (Priority: P2)

Reviewing a diff, the owner decides a change is wrong. "Revert file…" puts the whole file back
to how it was before the turn (or at the last commit); "Revert this change" on one hunk puts back
only those lines. A confirmation says exactly what will happen; if the agent touched the file
again meanwhile, Divider refuses instead of destroying the new work; a notification offers Undo.

**Why this priority**: Review leads to corrections; reverting one hunk without a terminal is the
step after seeing it. It needs the views above first.

**Independent Test**: For a modified, an added and a deleted file in a turn and since the last
commit: revert the file, revert one hunk, undo; then let a script change the file between opening
the diff and confirming: the revert is refused and the diff refreshed; the staging area is never
touched.

**Acceptance Scenarios**:

1. **Given** a diff of a modified file, **When** the owner chooses "Revert file…" and confirms, **Then** the file's content (and executable bit) becomes the older side's content, atomically, and the file leaves the list or the turn's diff shows no difference.
2. **Given** a file that the turn (or the work since the last commit) created, **When** reverted, **Then** the confirmation says the file will be deleted, and after confirming it is deleted; **Given** a file that was deleted, **When** reverted, **Then** it is recreated.
3. **Given** a diff with several hunks, **When** the owner reverts one hunk and confirms, **Then** only those lines change back; the other hunks remain.
4. **Given** a file changed on the host after its diff was shown, **When** the owner confirms a revert, **Then** nothing is written, the reason is shown ("changed since the diff was shown") and the diff refreshes.
5. **Given** a past turn whose file was changed again by later turns, **When** the owner reverts the whole file to that turn's start, **Then** the confirmation says later changes to it are discarded too; reverting a single hunk of such a turn is not offered.
6. **Given** a completed revert, **When** the owner presses Undo in its notification, **Then** the replaced version comes back (refused, with the reason, if the file changed again since the revert).
7. **Given** a revert, **When** it completes, **Then** the staging area, HEAD and branches are unchanged.

---

### User Story 4 - Agents check their own changes from the command line (Priority: P2)

An agent (or the owner in any terminal) runs `divider changes` to list what changed since the last
commit, `divider changes --turn last --patch` to see what its current turn changed, or
`divider changes --session reviewer --turns` to see what a helper did, and gets JSON when the
output is piped.

**Why this priority**: Agents drive Divider through the same CLI (constitution II); a parent agent
checking a helper's turn is the cheapest review loop. The desktop covers the owner first.

**Independent Test**: Inside a Divider session in a repository: `divider changes`,
`divider changes --turn last --patch`, `divider changes --turns`, piped and on a terminal;
`--session` of a helper; `--host` from another machine with `--root`.

**Acceptance Scenarios**:

1. **Given** a session in a repository, **When** an agent runs `divider changes`, **Then** the changed and untracked files since the last commit are printed (a table on a terminal, JSON when piped).
2. **Given** `--turn N` or `--turn last`, **When** run inside a session, **Then** that turn of the calling session (or of `--session`) is listed; `--patch` prints the git diff instead; an unknown or expired turn exits with "not found".
3. **Given** `--turns`, **When** run, **Then** the timeline (turn, state, times, files, lines) is printed.
4. **Given** the agent manual (`divider --skill`), **When** read, **Then** it explains these commands in a few lines.

---

### User Story 5 - A changes summary in the TUI (Priority: P3)

In the TUI over SSH the owner presses the prefix key then `D` and sees the project's files changed
since the last commit and the focused session's turns with counts; Enter on a file opens its diff
in a new tab through the host's pager; Enter on a turn lists its files.

**Why this priority**: Laptop/phone access; the desktop is the main review surface.

**Independent Test**: `divider tui` on the VPS, `^B D` in a space whose project is a repository
with changes and an agent with two turns; navigate, open a diff, quit the pager: the tab closes.

**Acceptance Scenarios**:

1. **Given** the TUI in a space whose project is a repository, **When** the owner presses the prefix then `D`, **Then** an overlay lists Changed and Untracked files with kind letters and counts, then the focused session's turns.
2. **Given** a file row, **When** Enter, **Then** a new tab shows the coloured diff in the host's pager; quitting the pager closes the tab.
3. **Given** a turn row, **When** Enter, **Then** the overlay lists that turn's files; Esc goes back.

### Edge Cases

- More than 5,000 changed or untracked files (e.g. a dependency folder missing from `.gitignore`): the first 5,000 are listed with "and N more"; the counts are complete.
- Untracked file over 16 MB: listed since the last commit (size only), not captured in checkpoints; turn views mark it "not captured (over 16 MB)" and it cannot be reverted to a checkpoint.
- A checkpoint that would store more than 10,000 new files at once: skipped; the turn shows "not captured: too many new files (N) — are they missing from .gitignore?".
- Line endings or git filters (e.g. `core.autocrlf`, Git LFS) convert the file between disk and git: diffs show git's view; reverting a whole file writes the content as a checkout would; reverting a single hunk is not offered for such a file (the reason is in its tooltip).
- Symbolic links: shown as links (diff of the target text); reverting recreates the link on Unix hosts and is refused on Windows hosts. Submodules and nested repositories: shown as one entry ("submodule"), never reverted.
- Merge conflicts in progress: conflicted files are listed under Changed as "conflicted"; their diff shows the working file with conflict markers against the last commit.
- The agent switches branches or stashes during a turn: the turn shows the resulting working-tree difference (possibly large), as it is what happened.
- Two sessions working in one working tree at once: both turns contain all changes of the period, each marked "overlapped with <other>".
- The working tree is deleted (e.g. `git worktree remove`): its checkpoints are deleted at the next cleanup.
- A program reports "working" by OSC 7501 or the screen fallback: the start checkpoint is taken as soon as the status arrives; changes the agent made before it can land in the previous period (documented; only hook-reported turns are exact).
- A turn that never ended (Divider stopped during it, or the host rebooted): shown as "interrupted", compared with the next checkpoint of that session, else with the current files.
- A checkpoint could not be taken (git error, timeout): the turn shows "not captured" with the reason; the agent is never delayed beyond 2 seconds and never fails because of it.
- Status flapping (screen inference) producing many tiny turns: each is a turn; turns without changes say "No file changes" and cost no new data.
- The owner's own git commands at the same time (commit, rebase, checkout): never blocked or broken by Divider (no lock on the owner's staging area is ever taken).
- A repository owned by another user or refused by git's safety checks: the view shows git's message.
- File names with non-UTF-8 bytes: listed with replacement characters and a note; they cannot be opened or reverted.
- An older daemon without this feature: the Changes view and `divider changes` say the host needs updating; terminals keep working.
- A host disconnected while the view is open: the list is kept, marked disconnected; after reconnecting it is re-read.

## Requirements *(mandatory)*

### Functional Requirements

**Changes since the last commit**

- **FR-001**: The host's daemon MUST report, for a folder inside a git working tree, that working tree's root, branch (or detached commit, or "no commits yet") and the list of files whose working-tree content differs from the last commit (kind: modified, added, deleted, renamed with its old path, type change, conflicted, submodule; added/removed line counts; binary flag) plus the untracked files that are not ignored (with their size), at most 5,000 entries with the total count.
- **FR-002**: Producing the list or a diff MUST NOT modify the repository's index, HEAD, references (other than Divider's own), configuration or working files, and MUST NOT take any lock that a concurrent git command of the owner or an agent needs.
- **FR-003**: The daemon MUST provide the diff of one listed file as a git unified diff (3 lines of context), stating binary files and old/new sizes instead of lines, refusing diffs over 4 MiB with a "too large" result, and naming the change hunks, the content versions it compares and whether the file and each hunk can be reverted.
- **FR-004**: The daemon MUST notify clients that watch a working tree when its list or its turns changed: in 95 % of cases within 3 seconds of a change while a session of that working tree is in a turn or when the change is in a folder holding a listed file or in git's own state, and within 10 seconds otherwise; it MUST NOT poll faster than every 2 seconds, MUST work only while some client watches, and MUST back off on repositories where computing the list is slow.

**Turn checkpoints**

- **FR-005**: For every session whose project is a git working tree, the daemon MUST record a start checkpoint when the session's turn counter (spec 003) rises and an end checkpoint when that turn ends (status leaves working/blocked for any other state; the program exits; or the next turn starts), each a snapshot of every tracked and untracked non-ignored file of the working tree.
- **FR-006**: Checkpoints MUST be stored only as Divider's hidden references in the repository (ADR-008) pointing to snapshot commits that record the session, turn number, edge, time, agent, working tree, the commit HEAD pointed to, the files not captured and the other sessions that worked in the same working tree meanwhile; they MUST NOT change the owner's index, HEAD, branches, stash, configuration or working files, MUST NOT run the owner's hooks or signing, and MUST be identified so that sessions of different daemon lifetimes never collide.
- **FR-007**: When a turn starts through Divider's Claude Code hook, the hook's acknowledgement MUST wait until the start checkpoint is recorded (at most 2 seconds), so the snapshot precedes the agent's first change; checkpoint work MUST never delay a program otherwise, nor make it fail.
- **FR-008**: Untracked files over 16 MiB MUST NOT be captured (recorded as not captured); a checkpoint that would add more than 10,000 new files MUST be skipped with the reason; a checkpoint whose content equals the previous one MUST add no new file data.
- **FR-009**: The daemon MUST list, per working tree, the sessions with checkpoints (live and ended, with name and agent) and their turns: number, state (running, ended, interrupted), start and end times, files and lines changed, whether captured late, not captured (with the reason) or overlapped (with session names), newest first.
- **FR-010**: The daemon MUST list the files changed during a turn (between its start and end checkpoints; a running turn between its start and the current files; an interrupted turn up to the session's next checkpoint, else the current files) and provide each file's diff as in FR-003.
- **FR-011**: The daemon MUST keep the newest 200 turns of each live session, delete every checkpoint of a session 7 days after the session ended, delete checkpoints of working trees that no longer exist, and delete revert backups after 7 days; it MUST only delete its own references and MUST NOT run garbage collection on the owner's repository.

**Revert**

- **FR-012**: The daemon MUST restore one file of a working tree to the older side of a diff (the last commit, or a turn's start checkpoint) — content, executable bit, link, or deletion when the file did not exist there — only if the file's current content still equals the version the client names; otherwise it MUST refuse with "changed since shown" carrying the current version.
- **FR-013**: The daemon MUST restore a single hunk of a diff when the file's current content equals the diff's newer side and git does not convert the file between disk and git; otherwise it MUST refuse with the reason.
- **FR-014**: Every restore MUST first keep the current working-tree state as a revert backup (7 days), write the file atomically keeping its permissions (spec 015's replacement rules), never touch the index, and return what is needed to undo it; undo MUST be a restore from that backup with the same "changed since" protection.
- **FR-015**: Restore MUST refuse submodules, files not captured, names that are not valid UTF-8, symbolic links on Windows hosts, and files outside the working tree, each with a distinct reason.

**Protocol and compatibility**

- **FR-016**: Everything MUST be available only when the client and daemon both support the changes feature (and spec 009 streams for diffs); clients of older daemons MUST show that the host needs updating; older clients MUST keep working with the new daemon; the instances relay and host links MUST NOT forward it.
- **FR-017**: Diff content MUST travel at spec 009's Bulk priority so terminals stay responsive; lists and notifications are small control messages.
- **FR-018**: Errors MUST use codes 110–119 with a complete sentence for the owner (not a repository, git missing or too old, git failed with its message, unknown or expired turn, changed since shown, cannot be restored, git timed out).

**Desktop**

- **FR-019**: The desktop MUST offer a "Changes" mode in the explorer card (Ctrl+Shift+G, palette "Show changes") for the working tree of the explorer's root (following the focused session as in spec 015), with a header (host, repository folder, branch or "detached at …"/"No commits yet", refresh) and groups "Changed" and "Untracked" whose rows show file name, folder, kind as a letter with a tooltip, and line counts or size, as text (never colour alone).
- **FR-020**: Below them the mode MUST show the turn timeline per session of that working tree — the focused session first and expanded, others collapsed, ended sessions marked — with turn rows as in FR-009; expanding a turn lists its files; the running turn refreshes live.
- **FR-021**: Opening a file (click, Enter) MUST show a diff card in the dock (reused for successive opens; Ctrl+Enter or "Open diff to the side" makes another) with file name, folder, host and scope ("since last commit" / "turn 12 · claude-1"), a Unified/Split toggle remembered across restarts, previous/next change navigation, "Open file" and "Revert file…"; binary, too large, not captured, no longer changed and disconnected states MUST be stated in words.
- **FR-022**: "Open file" (and double-clicking a line) MUST open the file at that line in spec 016's editor when present, else in spec 015's read-only file card; it is unavailable for a deleted file.
- **FR-023**: Each revertible hunk MUST offer "Revert this change" next to its first line; reverts (file or hunk) MUST ask for confirmation stating the file, the host, the target ("the last commit" / "before turn N"), deletion or recreation, and discarded later changes; the result MUST be notified with Undo; refusals MUST be shown with the reason and refresh the diff.
- **FR-024**: Lists and diff cards MUST refresh on the daemon's change notifications, on reconnect and on Refresh (F5), keeping selection, expansion and the diff's scroll line.
- **FR-025**: Added and removed lines MUST be marked by signs and line-number gutters as well as tint; the tints MUST be cool hues (no new warm colour; DESIGN.md "One warm hue") with text contrast proven on the content surface; every control MUST be reachable by keyboard with accessible labels.

**TUI and CLI**

- **FR-026**: The TUI MUST offer a changes overview (prefix, then `D`) for the active space's project: Changed/Untracked rows with kind letters and counts, then the focused session's turns; Enter on a file opens a new tab showing the coloured diff through the host's pager; Enter on a turn lists its files; Esc closes. No revert.
- **FR-027**: The CLI MUST offer `divider changes [--root PATH] [--session S] [--turn N|last | --turns] [--patch] [--path P]... [--color WHEN] [--json] [--host HOST]` with spec 004's host and output rules (table on a terminal, JSON when piped, existing exit codes; `not_found` for an unknown session or turn), defaulting the root to the current folder and the session to the calling one.
- **FR-028**: The agent manual MUST describe `divider changes`, `--turn last --patch` and `--turns` in at most 450 bytes, keeping the manual under 8 KiB.

**Robustness**

- **FR-029**: Across a daemon handover (spec 009) no checkpoint MUST be lost or duplicated: checkpoints, backups and the daemon's per-working-tree scratch files are on disk; captures and restores running at the freeze MUST finish first (bounded 2 s; a capture cut off is redone by the new daemon and marked "captured late"); open turns MUST be recognised from the references and spec 003's restored turn counters; watches and diff streams end with their connection and clients re-establish them; nothing is added to the handover state.
- **FR-030**: Each working tree of a repository (git worktrees) MUST be handled separately: its own list, its own scratch state, turns shown only in the working tree they were captured in, restores only into that working tree.
- **FR-031**: Native Windows hosts MUST work with Git for Windows (paths, line-ending conversion, no symlink restore); WSL hosts as Linux.
- **FR-032**: Logs MUST record operations, working trees, durations and outcomes, never file contents or diff text.

### Key Entities

- **Working tree**: one checkout of a git repository on a host (the main one or a linked worktree): root folder, branch/HEAD; the unit of lists, checkpoints and reverts.
- **Change entry**: one file that differs between two versions: path, old path for renames, kind, group (changed/untracked), line counts or size, binary, not-captured flag.
- **Checkpoint**: a snapshot of a working tree's files at one edge (start or end) of one session's turn, kept as a hidden reference with its metadata.
- **Turn**: one task of an agent session (spec 003 turn counter) with its start and end checkpoints, state, counts and overlap.
- **Checkpoint namespace**: all checkpoints of one session of one daemon lifetime; outlives the session for 7 days.
- **Revert backup**: the working-tree state kept just before a revert, for undo.
- **Diff card**: a dock card showing one file's diff for one scope (since last commit / a turn).

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: On a 100,000-file repository with 50 changed files, the Changes list appears within 1 second (plus one round trip) of opening the view, and a 2,000-line diff within 500 ms (plus one round trip); switching Unified/Split is immediate.
- **SC-002**: A file created, changed or deleted on the host appears in an open Changes view within 3 seconds in 95 % of trials while an agent of that project works, and within 10 seconds in 95 % of trials otherwise.
- **SC-003**: With a warm scratch state, a checkpoint takes at most 300 ms on a 10,000-file repository and 2 s on a 100,000-file one (no new files); a Claude Code prompt is delayed by at most that, never more than 2 s.
- **SC-004**: In 1,000 automated captures, restores and list refreshes interleaved with the owner's own `git add`, `commit`, `rebase` and `checkout`, the owner's commands never fail because of Divider and the owner's index, HEAD, branches, stash and configuration are unchanged by anything except the owner's commands (100 %).
- **SC-005**: For hook-reported turns, 100 % of the files an agent changes in a turn appear in that turn and in no other (scripted agent, 50 turns).
- **SC-006**: Reverts never overwrite a change made after the diff was shown, in 100 % of race tests, and undo restores the replaced version byte for byte.
- **SC-007**: Across 20 handovers injected at random points of a turn, every turn keeps a start and an end checkpoint (exact or marked late), none duplicated.
- **SC-008**: After the retention period, 100 % of expired references are removed, and a repository with 50 sessions × 200 turns lists its timeline within 1 second.
- **SC-009**: The daemon's memory grows by less than 20 MB with three watched working trees and returns to its previous level after the views close.

## Assumptions

- Spec 009 (merged) provides streams, Bulk priority, capabilities, handover and the instances relay; spec 003's turn counter and status transitions are reported to an in-daemon observer.
- Spec 015 (planned, branch `015-remote-files`) provides the daemon's watch hub (extended with an in-daemon subscriber), the atomic file replacement core, `RpcError.data`, and the explorer card and file card this feature extends; if 015 merges later, 017 waits for it (main dependency).
- Spec 016 (planned) provides an editor that can open a host file at a line; until it exists, "Open file" uses 015's file card.
- Git ≥ 2.20 is installed on hosts that use the feature (Git for Windows on Windows hosts); Divider does not bundle git.
- The daemon runs as the owner's user and may run git in any repository that user can (round 1 #14).
- Checkpoint references appear in tools that list every reference (`git log --all`, graph views); they are never pushed by default refspecs (ADR-008 accepted this).
