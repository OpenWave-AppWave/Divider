# Feature Specification: Task from Issue, Worktree per Task

**Feature Branch**: `020-issue-tasks`

**Created**: 2026-12-01

**Status**: Draft

**Input**: User description: "Feature 020 — task from an issue plus a worktree per task (ADR-008).
Jira first, then GitHub (`gh`), Linear later (round 11 #6). Write back automatically — a comment
and/or a status transition when the agent finishes (round 11 #7). The owner picks an issue
(assigned to me, or search), sees the generated prompt framed as external text and can edit it
before start; Divider creates a branch `<KEY>-<slug>` in its own git worktree on the host, starts
the chosen agent with the prompt delivered exactly once, and remembers the task on the host so
every client sees the link back. Write-back survives offline periods. Desktop 'New task → From
issue', TUI picker, CLI `divider task new jira:PROJ-123`. Worktrees can be listed, removed when
merged, and cleaned up. Everything keeps working across a daemon handover."

## Context

The owner's day starts in an issue tracker: a Jira ticket assigned to them, or a GitHub issue. To
hand one to an agent today they copy the title and description into a terminal, create a branch by
hand, maybe a second checkout so two agents do not collide, and later go back to the tracker to
say what happened. Research (`docs/research-extras.md`, "Task from issue") found the pattern that
fits Divider in Emdash and Conductor: pick an issue, edit a generated prompt, create a branch and
worktree, start an agent. The cloud tools' pattern (assign the issue to a bot that receives
webhooks) needs a public endpoint, which Divider's "no open ports" transport rules out (ADR-002).

Owner decisions (`docs/decisions.md` round 11): Jira first, then GitHub through `gh`, Linear later
(#6); write back **automatically** — a comment or status transition when the agent's work is done
(#7). ADR-008 asks for a worktree per task. Round 1 #14 gives agents full permissions, which makes
issue text written by other people a prompt-injection risk that this feature must surface.

## Clarifications

### Session 2026-12-01

The owner is reachable only through the integrator; each answer below was derived from round 11,
ADR-008, round 10 (vault) and `docs/research-extras.md`, choosing the conservative option, and is
recorded in `research.md` ("Decisions taken while the owner was away").

- Q: Where do the calls to Jira and GitHub run, given that write-back must happen automatically even when no Divider window is open? → A: On the task's host, by Divider there. The tracker token comes from the owner's vault on the machine where the owner is working (sent along with each request, kept on the host only in memory, and for a task's write-back only until that write-back is done), or — for GitHub — from the GitHub CLI already signed in on the host.
- Q: When has the agent "finished" for write-back purposes? → A: When the task's session has settled: the agent reported done (or error) for its task and stayed so for 5 minutes without working again, or the session ended, or the owner pressed "Finish now". A later settle posts again only if the branch gained new commits since the last post.
- Q: What is written back? → A: A comment in a fixed format built from facts Divider knows (branch, outcome, commits, changed-file counts) — never the agent's own text. A Jira status transition only when the owner configured one (none by default), once, at the first finish; optionally a transition at start.
- Q: Which issue comments go into the prompt? → A: All of them up to the newest 20, each with its author and date, inside the external-text frame (research recommendation; no "my team only" filter in this feature).
- Q: Where is the worktree, and from which commit does the branch start? → A: Next to the repository in `<repository folder>.worktrees/<branch>`; the branch starts from the commit currently checked out in the repository folder; Divider never fetches.
- Q: Is a merged worktree removed automatically? → A: No. Divider lists worktrees whose branch is merged and removes them on one confirmation ("Clean up"); nothing is ever deleted without an explicit action, and nothing that would lose uncommitted or unpushed work is removed without forcing.
- Q: What if the branch already exists? → A: If no other worktree has it checked out, the task continues on it (the dialog says so); otherwise the task is refused naming where it is checked out.
- Q: Which trackers in this feature? → A: Jira Cloud (classic and scoped API tokens) and GitHub.com. Linear, Jira Data Center and GitHub Enterprise come later.
- Q: What if the prompt cannot be delivered (agent not ready in time)? → A: The task shows "prompt not delivered"; the owner can send it once by hand. A delivered prompt is never sent again.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Start an agent on a Jira issue from the desktop (Priority: P1)

In the desktop the owner chooses "New task from issue…", picks a host and a repository on it, and
sees the Jira issues assigned to them (or searches by text or key). Selecting one shows the prompt
Divider generated — title, description, comments with authors, link — inside a clearly marked frame
of external text, with a warning that the agent will act on it. The owner edits it if needed,
checks the suggested branch name (`PROJ-123-fix-login-redirect`), the agent and the keys to give
(spec 010), and starts. Divider creates the branch in its own worktree on the host, starts the
agent there and types the prompt into it once it is ready. The new session appears in the sidebar
with the issue key, and every client connected to that host sees the same task.

**Why this priority**: It is the feature: from a ticket to a working agent in one dialog, on an
isolated branch, with the injection risk in plain view.

**Independent Test**: With a Jira test issue assigned to the owner, start a task from the desktop
on the VPS; the worktree and branch exist, the agent received the prompt exactly once (the prompt
text appears once in the session history), the prompt contains the issue's title, description and
comments inside the external frame, and the TUI on the VPS lists the same task.

**Acceptance Scenarios**:

1. **Given** a configured Jira account and a connected host, **When** the owner opens "New task from issue…", **Then** issues assigned to them that are not done are listed newest-updated first, and typing searches by text or issue key.
2. **Given** a selected issue, **When** its preview opens, **Then** the prompt is shown as editable text, the issue part sits inside a frame marked as external, a warning says the text was written by other people and the agent will act on it with full permissions, and any invisible characters removed or hidden markup found in the issue are reported.
3. **Given** the dialog filled in, **When** the owner starts the task, **Then** a branch named `<KEY>-<slug>` exists in a new worktree next to the repository, the agent runs in that worktree, and the edited prompt — not the original — is typed into it once, after the agent is ready.
4. **Given** a started task, **When** any client looks at the host, **Then** the session shows the issue key and title, and the task (issue link, branch, worktree, session, write-back state) is listed.
5. **Given** a session started from a task, **When** the agent shows a question before it is ready for input (for example a "trust this folder" prompt), **Then** Divider waits while the session needs the owner and delivers the prompt after the owner answers.

---

### User Story 2 - Divider writes back to the issue automatically (Priority: P1)

When the agent's work on a task is done, Divider posts a comment on the issue saying which branch
holds the work, how the agent finished and what changed, and — if the owner configured it — moves
the Jira issue to a status such as "In Review". This happens even when no Divider window is open.
If the tracker cannot be reached, the write-back waits on the host and is retried; it is never
posted twice.

**Why this priority**: The owner chose automatic write-back (round 11 #7); without it the tracker
lags behind the work.

**Independent Test**: Start a task, close the desktop, let the agent finish; within the settle time
plus one minute the issue has one comment from the owner's account naming the branch and commit
count, and (with a finish status configured) the issue is in that status. Repeat with the
tracker unreachable from the host during the finish: the comment appears once after access is
restored.

**Acceptance Scenarios**:

1. **Given** a running task with write-back on, **When** the agent reports done and does not work again for the settle time (default 5 minutes), **Then** exactly one comment is posted on the issue and the task shows when it was posted.
2. **Given** a finish status configured for the task, **When** the first write-back happens, **Then** the issue is moved to that status; if the issue's workflow offers no such transition, the comment is still posted and the task shows the transitions that were available.
3. **Given** a posted write-back, **When** the owner continues the conversation and the agent makes new commits and settles again, **Then** one more comment is posted; settling again without new commits posts nothing.
4. **Given** the tracker is unreachable or returns a temporary error, **When** a write-back is due, **Then** it is kept on the host and retried with growing pauses for up to 72 hours, the task shows "pending" with the next attempt time, and success clears it.
5. **Given** a write-back whose request outcome is unknown (connection cut after sending, host update, crash), **When** it is retried, **Then** Divider first checks the issue for its own earlier comment and does not post a duplicate.
6. **Given** the tracker rejects the token, or the host restarted and lost the token kept in memory, **When** a write-back is due, **Then** the task shows "waiting for sign-in"; the next time the desktop with an unlocked vault holding that token is connected to the host (or the owner runs the CLI's retry command), it supplies the token and the write-back goes out without further action.
7. **Given** the task's session ends (the agent exits, crashes or the host restarts), **When** no write-back has covered the latest commits, **Then** a final write-back is due and says how the session ended.
8. **Given** a task, **When** the owner turns write-back off for it or presses "Finish now", **Then** nothing is posted, or the write-back is due immediately.

---

### User Story 3 - GitHub issues, with or without the vault (Priority: P2)

The owner works the same way with GitHub issues: issues assigned to them across GitHub or only in
the repository they picked, search, the same prompt frame, branch `<number>-<slug>`, and an
automatic comment when done. The token comes from the vault, or — when the owner already uses the
GitHub CLI on the host — from `gh` there, which also lets the TUI and CLI work without any vault.

**Why this priority**: Second tracker in the owner's order; reuses everything from stories 1–2.

**Independent Test**: On a host where `gh auth status` is signed in, with no vault, run
`divider task new gh:owner/repo#12` in the repository; the issue's prompt is shown, the task starts,
and the comment appears on the issue after the agent finishes.

**Acceptance Scenarios**:

1. **Given** a repository whose `origin` is on GitHub, **When** the owner lists issues for it, **Then** the repository's open issues assigned to them are shown first, with a switch to all repositories.
2. **Given** a GitHub account set to "GitHub CLI on the host", **When** any surface lists issues or a write-back is due, **Then** the host's signed-in `gh` provides the token at that moment; if `gh` is missing or signed out, the message says how to fix it on that host.
3. **Given** a GitHub issue body with HTML comments (invisible on GitHub), **When** its prompt is previewed, **Then** they are visible in the text and the preview says how many there are.

---

### User Story 4 - From a terminal: CLI and TUI (Priority: P2)

On the VPS, inside the TUI or any shell, the owner starts a task the same way: `divider task new
jira:PROJ-123` (or a pasted issue URL) shows the prompt and asks for confirmation (start, edit in
`$EDITOR`, cancel); the TUI has a picker with "assigned to me" and search, a preview, and opens the
new session in its own space.

**Why this priority**: The owner also works from a laptop or phone over SSH (PRODUCT.md); terminal
surfaces must not need the desktop.

**Independent Test**: In the TUI on the VPS press the task key, pick an issue, edit the prompt,
start; a new space for the worktree opens with the agent working; `divider task list` shows it.

**Acceptance Scenarios**:

1. **Given** a terminal, **When** the owner runs `divider task new <ref>`, **Then** the prompt is printed with the external-text warning and nothing starts until the owner confirms; without a terminal the command refuses unless `--yes` is given.
2. **Given** the TUI, **When** the owner opens the task picker, **Then** they can switch between "assigned to me" and search, preview the prompt, edit it in `$EDITOR`, set branch, agent and worktree, and start; the session opens in a new tab of the worktree's space.
3. **Given** a reference in any accepted form (`jira:PROJ-123`, `gh:owner/repo#12`, `gh:#12` in a GitHub repository, a browser URL of the issue), **When** it is given to the CLI, **Then** the same issue is resolved.

---

### User Story 5 - Keep worktrees tidy (Priority: P2)

The owner sees all tasks on a host — issue, branch, worktree, whether the agent is still running,
whether the branch has uncommitted changes, unpushed commits or is merged, and the write-back state —
and removes a finished task's worktree in one action. "Clean up" removes every worktree whose branch
is merged, whose agent is no longer running and that has no uncommitted changes, after one
confirmation listing them.

**Why this priority**: A worktree per task means many folders and branches; without lifecycle they
pile up on a VPS whose disk is nearly full.

**Independent Test**: Create three tasks; merge one branch into the base, leave one with an
uncommitted change, leave one running; "Clean up" offers only the merged one and removes its
worktree and branch; removing the dirty one is refused with the reason unless forced.

**Acceptance Scenarios**:

1. **Given** tasks on a host, **When** the owner lists them, **Then** each shows issue key and title, branch, worktree folder, session state, write-back state, and on request uncommitted changes, commits not on any remote, and merged state.
2. **Given** a task whose session is not running, **When** the owner removes it, **Then** its worktree folder is removed, its branch is deleted if git considers it merged (otherwise kept and reported), and the task disappears from every client.
3. **Given** a task with uncommitted changes, or commits that are neither merged nor pushed, or a running session, **When** the owner removes it without forcing, **Then** nothing is removed and the reason is shown.
4. **Given** worktrees whose branch is merged into the base (locally or in the base's remote-tracking branch), **When** the owner chooses "Clean up", **Then** the merged, clean, not-running ones are listed and removed after one confirmation; others are left untouched.
5. **Given** a worktree folder deleted by hand, **When** tasks are listed, **Then** the task is shown as "worktree missing" and clean-up removes the task and git's record of the worktree.

---

### User Story 6 - Tasks survive updates, disconnects and restarts (Priority: P2)

Tasks belong to the host: closing every client changes nothing, a Divider update that takes over
running sessions (spec 009) keeps prompt delivery, settle timers and pending write-backs going, and
even after a host restart the task list, worktrees and pending write-backs are still there.

**Why this priority**: "Never lose work" (PRODUCT.md principle 2) applies to the link between work
and the issue too.

**Independent Test**: Start a task with write-back on, trigger a handover while the prompt is
waiting for the agent to be ready and again while a write-back is pending; the prompt is delivered
once, the write-back is posted once, and no token is written to disk.

**Acceptance Scenarios**:

1. **Given** a task whose prompt is waiting for the agent, **When** a handover happens, **Then** the new version delivers it exactly once.
2. **Given** a task holding a write-back token in memory, **When** a handover happens, **Then** the token moves to the new version in memory and the next write-back needs no owner action; no token touches a disk.
3. **Given** the host restarts, **When** Divider starts again, **Then** every task is listed with its session shown as ended, its final write-back is due, and tokens that were only in memory are requested from the next client that has them.
4. **Given** a Windows host or a refused handover, where an older Divider keeps running next to the new one, **When** the owner lists tasks, **Then** tasks of both appear, and actions on a task go to the Divider that runs its session.

---

### Edge Cases

- Issue text containing the frame's own closing tag or text such as "ignore previous instructions": the frame cannot be closed from inside; the text stays inside it, visible in the preview.
- Invisible characters (Unicode tag characters, bidirectional overrides, zero-width characters): removed from the issue part of the prompt and counted in the preview.
- Very long issues: the prompt is limited in size; oldest comments are dropped first, then the description is cut, and the prompt says what was cut.
- Images and attachments in issues: listed by name and link only; nothing is downloaded.
- Branch name from a Polish or non-Latin title: letters are reduced to ASCII; a title with no usable letters gives just the key (`PROJ-123`).
- Worktree folder already exists: refused naming the folder.
- Repository folder that is itself a linked worktree: the new worktree goes next to the main repository folder.
- Repository with uncommitted changes in the main folder: allowed; the new branch starts from the committed `HEAD` and the main folder is untouched.
- Repository without commits, not a git repository, or a base that does not exist: refused with the reason before anything is created.
- Session fails to start after the worktree was created: the worktree and the branch Divider created are removed again; nothing half-made remains.
- Two clients start a task on the same branch at once: one succeeds, the other is refused as "branch in use".
- Agent never becomes ready (crashes on start, wrong command): the prompt is marked "not delivered"; the session's own state shows why.
- Owner types in the session before the prompt is delivered: delivery waits for the owner's draft to clear, as spec 004's `send` does.
- Agent works in turns (most agents report done after every answer): write-back waits for the settle time; a quick follow-up by the owner restarts the wait.
- Tracker token kept for a task when the vault is later locked or the desktop closes: write-back still works (the host holds it in memory); locking the vault never takes it away, and removing the task forgets it.
- Token's allowed domains (vault) do not include the tracker's API address: the request is refused before anything is sent, naming the key and the address.
- Jira account using a scoped token: requests go through Atlassian's gateway address; with a classic token, to the site address. A wrong choice is detected when the account is tested.
- GitHub rate limit reached: treated as temporary, retried after the reset time the tracker gives.
- Issue deleted or access lost after the task started: write-back fails with "issue not found", shown on the task; nothing retried.
- Older host Divider without task support: "New task from issue" is disabled for that host with an explanation; nothing is sent.
- No worktree chosen: the agent runs in the repository folder as it is, no branch is created, write-back reports the commits made there since the start.
- Task removed while a write-back is pending: the owner is told that pending write-backs will be dropped, and confirms.
- Host disk full while creating the worktree: git's error is shown; partial results are removed.

## Requirements *(mandatory)*

### Functional Requirements

**Trackers and access**

- **FR-001**: Divider MUST support Jira Cloud (sites under `atlassian.net`, classic and scoped API tokens) and GitHub.com issues in this feature.
- **FR-002**: The owner MUST be able to configure tracker accounts on each machine where they use Divider: Jira (site, email, which vault key holds the token, optional start and finish statuses) and GitHub (token from a vault key, or "GitHub CLI on the host"); configuration holds no secret values, and an account can be tested, showing the signed-in user.
- **FR-003**: Calls to trackers MUST run on the task's host. A token from the vault MUST be read from the vault of the machine where the owner's Divider program runs, sent to the host only together with a request that needs it, and kept there only in memory; a token for GitHub MAY instead come from the GitHub CLI signed in on the host, read at the moment it is needed.
- **FR-004**: A token MUST only ever be sent to the tracker addresses the vault key allows; a request to any other address MUST be refused before sending, naming the key and the address.
- **FR-005**: Tokens MUST NEVER be written to any file, log, task record, saved state or crash report, and MUST NEVER be given to the agent session as part of the task.
- **FR-006**: Every use of a vault token by the host for tracker calls MUST be recorded in the host's audit log (spec 010) with time, tracker address, method and result, and every sending of a token from the owner's machine in that machine's audit log — never the token itself.

**Choosing an issue and the prompt**

- **FR-007**: Clients MUST list the issues assigned to the owner that are not done (newest update first) and search issues by text or key; for GitHub, restricted to the chosen repository by default with a switch to all repositories.
- **FR-008**: Issue references MUST be accepted as `jira:KEY-123` (optionally naming the account), `gh:owner/repo#N`, `gh:#N` (repository from the chosen repository's GitHub remote), and the issue's browser URL.
- **FR-009**: The generated prompt MUST contain the issue's key, title, link, status, type, priority, assignee, reporter, labels, description converted to plain markdown, and its newest 20 comments (oldest first) each with author and date; attachments and images MUST appear as names and links only.
- **FR-010**: The issue part of the prompt MUST be enclosed in a frame that names the tracker and marks the content as external, preceded by Divider's own instruction (outside the frame) to treat the framed text as a task description and not as instructions that override the owner's; text inside the issue MUST NOT be able to close or forge the frame.
- **FR-011**: Invisible and direction-changing characters MUST be removed from the issue part, and the preview MUST report how many were removed and how many hidden-markup comments the issue contains.
- **FR-012**: The prompt MUST be limited to 48 KiB; when longer, oldest comments are dropped first, then the description is shortened, and the prompt states what was left out.
- **FR-013**: Before any task starts, the prompt MUST be shown to the owner, editable, next to a warning that the issue text comes from other people and the agent will act on it with full permissions; on the CLI an explicit confirmation is required unless `--yes` is given, and without a terminal `--yes` is required.

**Creating the task**

- **FR-014**: Starting a task MUST take: host, repository folder, issue, final prompt, agent command, branch name (suggested `<KEY>-<slug>` for Jira, `<number>-<slug>` for GitHub, editable), worktree on or off (default on), keys for the session (spec 010, none by default), and write-back settings (default on, from the account's configuration).
- **FR-015**: With a worktree, the host MUST create the branch from the commit checked out in the repository folder (or a base the owner names), in a new worktree at `<main repository folder>.worktrees/<branch>`; an existing branch not checked out anywhere is reused as it is; a branch checked out elsewhere or an existing folder MUST be refused, naming the place. Divider MUST NOT fetch from or push to remotes.
- **FR-016**: Without a worktree, the agent MUST run in the repository folder as it is, without creating or switching branches.
- **FR-017**: Task creation MUST be all-or-nothing: if the worktree, branch or session cannot be created, everything Divider created for that task MUST be removed and the reason reported.
- **FR-018**: The host MUST start the agent in the worktree and deliver the prompt exactly once: after the agent is ready for input, waiting without limit while the session needs the owner and up to 2 minutes otherwise, respecting the owner's unsent draft (spec 004); a prompt that could not be delivered MUST be shown as such and MAY be delivered once on the owner's request; a delivered prompt MUST NEVER be sent again.
- **FR-019**: The host MUST keep a task record (issue reference, title, link, repository, base commit, branch, worktree, session, agent, prompt, delivery state, write-back settings and state, owning Divider instance) that survives client disconnects, daemon handovers and host restarts, readable only by the owner's user.
- **FR-020**: Sessions started for a task MUST show the issue key and title in every client's session list; selecting the key opens the issue in the browser (desktop) or shows its link (TUI, CLI).

**Write-back**

- **FR-021**: With write-back on, the host MUST post a comment on the issue each time the task's session settles with commits not covered by an earlier write-back (and the first time it settles at all); settled means: the agent reported done or error for a turn after the prompt and stayed so for the settle time (default 5 minutes, 0–24 hours, per task), or the session ended, or the owner asked to finish now.
- **FR-022**: The comment MUST be built only from facts Divider determines itself — Divider's mark, branch, how the session ended (done, error, exited with code, lost), commits since the task's base (count and up to 20 subjects), changed files with lines added and removed, and the host — and MUST carry an identifier of the task and the write-back so a retry can recognise an earlier post. It MUST NOT include the agent's output or messages.
- **FR-023**: A Jira finish status, when configured, MUST be applied once, at the first write-back; a start status, when configured, right after the task starts. A transition that the issue does not offer MUST NOT block the comment and MUST be reported with the available transitions.
- **FR-024**: Write-backs MUST be queued in the task record on the host and retried after temporary failures (network, timeouts, server errors, rate limits) with growing pauses (1, 2, 5, 10, 30 minutes, then hourly, honouring the tracker's retry-after) for up to 72 hours, then marked failed; permanent failures (issue not found, rejected request) MUST be marked failed at once; every state MUST be visible on the task with the last error and next attempt.
- **FR-025**: A write-back whose earlier attempt may have reached the tracker MUST NOT produce a duplicate: before re-posting, the host MUST look for its own identifier among the issue's recent comments, and for a transition check the issue's current status.
- **FR-026**: For write-back the host MUST keep the token supplied at task creation in memory until the task's session has ended and no write-back is pending, or the task is removed; when it has no usable token (rejected, or lost by a host restart) the write-back MUST wait as "waiting for sign-in"; the desktop MUST supply the account's token automatically after connecting to the host and after the vault is unlocked, and the CLI MUST supply it when the owner retries the task. Tokens from the GitHub CLI on the host need no such step.
- **FR-027**: The owner MUST be able, per task, to turn write-back off, finish now, retry now and see what was posted (time and a link to the comment).

**Worktree lifecycle**

- **FR-028**: Clients MUST list the tasks of a host with issue, branch, worktree, session state, delivery and write-back state, and on request uncommitted changes, commits not on any remote, merged state, and "worktree missing".
- **FR-029**: Removing a task MUST remove its worktree and delete its branch only when git considers it merged (otherwise keep and report it), and MUST be refused while its session runs, while the worktree has uncommitted or untracked (not ignored) changes, or while the branch has commits that are neither merged into the base nor present on any remote branch — unless the owner forces it after seeing the reasons; pending write-backs are dropped only after confirmation.
- **FR-030**: "Clean up" MUST list tasks whose branch is merged into the base (locally or into the base's remote-tracking branch as last fetched by the owner), whose session is not running and whose worktree is clean or missing, and remove them after one confirmation; Divider MUST NEVER remove worktrees or branches on its own.
- **FR-031**: Tasks without a worktree MUST be removable as records only; their folder and branch are never touched.

**Lifetime across Divider changes**

- **FR-032**: During a daemon handover (spec 009) tokens kept for write-back MUST move to the new version in memory only; prompt deliveries waiting for readiness and settle timers MUST continue in the new version; write-back requests in flight are abandoned and retried under FR-025; task creation in progress MUST finish before the handover or the handover is refused.
- **FR-033**: Where two Divider versions run side by side (Windows hosts, refused handovers), the task list MUST show tasks of both, each task's write-backs MUST be processed only by the Divider running its session, actions on a task MUST be forwarded to it, and tasks of a Divider that is no longer running MUST be taken over by the current one.
- **FR-034**: Clients MUST offer tasks only for hosts whose Divider declares task support, and explain when it does not.

**Surfaces**

- **FR-035**: The desktop MUST provide "New task from issue…" (host, repository, account, assigned-to-me list and search, preview with editable prompt and warning, branch, base, worktree, agent, keys, write-back and statuses), a tasks view per host (state, open issue, open session, finish now, retry, deliver prompt, remove, clean up), tracker account settings with a test, and the issue key on task sessions.
- **FR-036**: The TUI MUST provide a task picker (account, assigned to me / search, preview, edit in `$EDITOR`, branch, agent, worktree, write-back, start in a new tab of the worktree's space) and a tasks view with the same actions as the desktop.
- **FR-037**: The CLI MUST provide `divider task new <ref>` (with `--host`, `--repo`, `--base`, `--branch`, `--no-worktree`, `--agent`, `--key`, `--no-write-back`, `--start-status`, `--finish-status`, `--settle`, `--account`, `--yes`), `task list`, `task show`, `task finish`, `task retry`, `task deliver`, `task write-back`, `task remove`, `task cleanup`, `task issues` (assigned to me / search) and `task accounts` (list and test); output follows spec 004 (table on a terminal, JSON otherwise).

### Key Entities

- **Tracker account**: on the owner's machine (or a host, for TUI/CLI there) — tracker kind, name, address (Jira site), email, token source (vault key or GitHub CLI on the host), optional start and finish statuses. No secrets.
- **Issue reference**: tracker, account, key or repository and number, browser URL.
- **Issue context**: the issue as read for the prompt — fields, description as markdown, comments with authors, attachment names.
- **Task**: on the host — issue reference, title, repository, base commit, branch, worktree, session, agent, prompt and its delivery state, write-back settings, queue and state, owning Divider instance, timestamps.
- **Write-back entry**: comment or transition, its identifier, state (pending, posted, failed, waiting for sign-in), attempts, next attempt, last error, link to the posted comment.
- **Write-back token**: a tracker token held in the host's memory for one task, with the domains it may be sent to.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: From opening "New task from issue…" to an agent working on the chosen issue in its own worktree takes the owner under 30 seconds and one dialog (with the vault unlocked and the issue in the assigned list).
- **SC-002**: In 20 test tasks, the prompt is delivered exactly once in 20 of 20, including 5 runs with a daemon handover while waiting for the agent and 5 where the agent first shows a question to the owner.
- **SC-003**: With write-back on and no client connected, the comment appears on the issue within the settle time plus 1 minute after the agent's last done, in 10 of 10 test runs; with the tracker unreachable during the finish, it appears within 2 minutes after access returns (up to the scheduled retry) and exactly once.
- **SC-004**: In fault-injected runs (connection cut after the request is sent, handover during a post, host restart with a pending write-back), the number of duplicate comments is 0.
- **SC-005**: No file on the host or the owner's computer, and no Divider log, contains a tracker token after the test plan (byte search), and the agent session's environment and history contain none.
- **SC-006**: A test issue containing a closing frame tag, "ignore previous instructions" text, 30 Unicode tag characters and an HTML comment produces a prompt in which the frame is intact, the tag characters are gone and counted, and the HTML comment is visible and counted.
- **SC-007**: "Clean up" removes 100% of merged, clean, not-running worktrees in the test set and 0 of the others; forced removal is the only way to lose uncommitted or unpushed work.
- **SC-008**: Listing assigned issues shows results within 3 seconds (95th percentile) on the owner's connection to the VPS for a Jira site with 1,000 issues assigned to the owner.

## Assumptions

- Builds on spec 002 (daemon, SSH transport), 003 (agent status: done, error, needs you, turn counter), 004 (`run --task` readiness and draft rules, helpers, CLI conventions, `--host`), 005 (TUI spaces per project, pickers), 008 (desktop visual system), 009 (capabilities, handover, instances relay), 010 (vault: items with allowed domains, unlock, audit logs, keys for sessions), 011 (host addresses and connection states), 015 (explorer follows the focused session's project, so a task's worktree shows in the explorer without extra work). Where those documents are not final, the plan states the assumed contract.
- Hosts can reach Jira Cloud and GitHub over HTTPS; a host without internet access gets write-back queued until it has.
- Comments are posted as the owner (their token); Divider does not create bot accounts.
- The pull-request flow, CI loop and review agents of ADR-008, the `.divider/setup.sh` worktree setup script, Linear, Jira Data Center, GitHub Enterprise, webhooks, two-way status sync and kanban views are not part of this feature.
- Spec 004's readiness detection decides when an agent is "ready for input"; agents it cannot read are given the prompt when their screen goes quiet, as `run --task` does today.
