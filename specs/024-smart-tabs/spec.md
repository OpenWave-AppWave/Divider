# Feature Specification: Smart File Tabs

**Feature Branch**: `024-smart-tabs`

**Created**: 2026-12-08

**Status**: Draft

**Input**: Integrator brief: "Spec 024 smart file tabs in the editor card. Owner round 15: (1) Ctrl+Tab
is MRU, a list stays visible while Ctrl is held, a quick Ctrl+Tab goes to the previous file,
Ctrl+PgDn/PgUp stay positional; (2) search among open tabs by name (fuzzy) with the path shown, a free
key (Ctrl+E suggested); (3) auto-close the least recently used tabs above 12 per editor card
(configurable), pinned and unsaved never; (4) files changed by an agent do not open by themselves, a
counter 'Agent changed N files' opens them as a tab group with the turn diff (spec 017); (5) tab sets
per git worktree / branch, switched automatically (spec 020 task worktrees too), one click back;
(6) automatic grouping by repo, then top-level folder, with a label, a subtle colour and collapse;
(7) identical names show the shortest distinguishing path; (8) Ctrl+click on a path with :line[:col]
in the terminal or agent output opens it in the existing tab at that line (extend spec 022's
`file://` Ctrl+click). Scope: editor files and previews only; terminals and diff cards unchanged.
Error codes 160–169 if any; ADR-036."

## Context

The editor card (spec 016) holds files as tabs: a single click opens an italic preview tab, editing or
a double-click keeps it, Ctrl+Tab walks the strip left to right, nothing limits the number of tabs,
and two `mod.rs` tabs look the same. Owners who work with several agents in several worktrees end up
with dozens of tabs from different repositories, cannot get back to "the file I was just in" with one
key, and lose track of which tab belongs to which worktree. Round 15 asks for the habits of modern
editors (VS Code, JetBrains, Zed) adapted to Divider: tabs follow recency, stay few, are grouped and
named so they can be told apart, follow the worktree being worked on, and agent output links straight
into them. Everything here is client state over files that stay on their hosts (Principle I); no
daemon or protocol change is needed: the spec 017 turn list and spec 020 repository lookup already
exist.

## Clarifications

### Session 2026-12-08

Owner unreachable: every answer below was **decided by integrator-proxy**, conservatively, from round
15, the constitution, specs 016/017/020/021/022 and research.md ("Decisions").

- Q: "Pinned" tabs are never auto-closed — is that every kept (non-preview) tab, or a new explicit pin? → A: A new explicit **Pin tab** (VS Code meaning), separate from the preview/kept distinction; otherwise the limit could only ever close the single preview tab. Pinned tabs show a pin instead of ×, toggled from the tab's context menu, the palette and Ctrl+K Shift+Enter. (decided by integrator-proxy)
- Q: Which agent's changes feed the counter "Agent changed N files"? → A: The focused terminal session's newest ended turn that changed files (spec 017 turn timeline of its repository), the same session the explorer's Changes mode follows. The counter sits in the status line; opening or dismissing it hides it for that turn. Hosts without spec 017 `changes` show no counter. (decided by integrator-proxy)
- Q: What switches the tab set, and what happens to unsaved files and empty sets? → A: Focusing a terminal session whose folder is a git working tree (spec 020's `task.repo` gives root and branch) switches every editor card of the window to that worktree+branch's set. Unsaved files are never closed: they stay visible in the new set. A set with no files leaves the card open with "No files on <branch>" and the one-click "Back to <previous>". Hosts without `tasks` (older daemons) and folders outside git never switch. (decided by integrator-proxy)
- Q: Which key searches open tabs? → A: Ctrl+E (Cmd+E on macOS), bound only in the editor and preview key contexts, so terminals keep readline's Ctrl+E (end of line); it is free in the workspace, editor and gpui-kit input tables. (decided by integrator-proxy)
- Q: Which path forms does Ctrl+click recognise in terminal output? → A: Absolute paths and relative paths containing a folder separator (resolved against the session's starting folder), each optionally followed by `:line` or `:line:col` (also `(line,col)`); a bare `name.ext` only with `:line`; `file://` links (spec 022) additionally accept `:line[:col]` and `#Lline`. Never URLs with other schemes, never paths on another machine. (decided by integrator-proxy)

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Jump back to the previous file with Ctrl+Tab (Priority: P1) 🎯 MVP

The owner edits `server.rs`, opens `client.rs` to check a signature, and presses Ctrl+Tab: they are
back in `server.rs`. Holding Ctrl and pressing Tab again shows a list of the card's files in the
order they were last used; releasing Ctrl opens the highlighted one.

**Why this priority**: The most frequent tab action; positional Ctrl+Tab makes it a hunt.

**Independent Test**: Open A, B, C in one card (C active). Ctrl+Tab → B. Ctrl+Tab → C. Hold Ctrl,
Tab, Tab → list shows C, B, A with A highlighted; release → A. Ctrl+PgDn still goes to the tab right
of the active one.

**Acceptance Scenarios**:

1. **Given** files A then B were used, **When** Ctrl+Tab is pressed and released quickly, **Then** A
   becomes active and no list flashes.
2. **Given** Ctrl is held, **When** Tab is pressed repeatedly (Shift+Tab backwards), **Then** a list
   in recency order is visible and the highlight moves, wrapping; **When** Ctrl is released, **Then**
   the highlighted file becomes active and focused.
3. **Given** the list is visible, **When** Esc is pressed, **Then** nothing changes; **When** a row is
   clicked or Enter is pressed, **Then** that file opens.
4. **Given** any tabs, **When** Ctrl+PgDn / Ctrl+PgUp are pressed, **Then** the strip is walked by
   position as before.

---

### User Story 2 - Find an open tab by name (Priority: P1)

With 15 tabs open the owner presses Ctrl+E, types `wsmod`, and `workspace/mod.rs` is the first
result, with its folder shown; Enter focuses it.

**Independent Test**: Open files with similar names in a card, press Ctrl+E, type a fuzzy query:
results are ranked, show name and path, highlight matched letters; Enter focuses the tab.

**Acceptance Scenarios**:

1. **Given** an editor card has focus, **When** Ctrl+E is pressed, **Then** a search over the card's
   open tabs appears, listing them in recency order while the query is empty.
2. **Given** a query, **When** it is typed, **Then** only tabs whose name or path fuzzily match are
   listed, best first, with matched characters emphasised and the folder shown.
3. **Given** a terminal has focus, **When** Ctrl+E is pressed, **Then** the terminal receives it.

---

### User Story 3 - Tell identical names apart (Priority: P2)

Three `mod.rs` tabs show `mod.rs · editor`, `mod.rs · ui`, `mod.rs · windowing`: the shortest
trailing folders that make each one unique.

**Independent Test**: Open `a/x/mod.rs`, `b/x/mod.rs`, `c/mod.rs`: labels read `mod.rs · a/x`,
`mod.rs · b/x`, `mod.rs · c`; a unique name has no suffix.

**Acceptance Scenarios**:

1. **Given** two tabs share a file name, **When** the strip is drawn, **Then** each shows the shortest
   distinguishing folder suffix after the name, muted; the tooltip keeps the full path and host.
2. **Given** the same path is open from two hosts, **Then** the suffix is the host name.

---

### User Story 4 - Keep the strip short automatically (Priority: P2)

Opening the 13th file closes the least recently used tab that is neither pinned, unsaved nor active.

**Independent Test**: Set the limit to 3, open A, B, C, pin A, edit B without saving, open D → C
closes; open E → D closes (A pinned, B unsaved, E active).

**Acceptance Scenarios**:

1. **Given** a card at its limit (default 12, `editor.tab_limit` in the desktop settings, 0 = off), **When** a new
   file opens, **Then** the least recently used tabs above the limit close, never a pinned, unsaved
   or active one, never a compare tab.
2. **Given** only pinned/unsaved tabs remain, **Then** the card may exceed the limit; nothing is lost.
3. **Given** a tab, **When** Pin tab is chosen (context menu, palette, Ctrl+K Shift+Enter), **Then**
   it shows a pin instead of × and is never auto-closed; Unpin reverses it.

---

### User Story 5 - Ctrl+click a path in terminal output (Priority: P2)

rustc prints `--> crates/core/src/lib.rs:42:7`; Ctrl+click opens `lib.rs` (or focuses its tab) with
the cursor on line 42, column 7.

**Independent Test**: In a session started in a repository, print `src/main.rs:3:5`,
`/abs/path/file.txt:10`, `file:///abs/x.rs:7`; Ctrl+click each: the file opens or its tab is
focused, cursor at the line (and column).

**Acceptance Scenarios**:

1. **Given** terminal output with a path and `:line[:col]`, **When** Ctrl (Cmd) hovers it, **Then** it
   is underlined like a URL; **When** clicked, **Then** the file on the session's host opens in its
   existing tab if one exists, at that line and column.
2. **Given** a relative path, **Then** it resolves against the session's starting folder.
3. **Given** a `file://` link with `:line` or `#L12`, **Then** it opens at that line (spec 022
   behaviour otherwise unchanged).

---

### User Story 6 - Tabs grouped by repository and folder (Priority: P3)

Tabs from two repositories sit in two groups, each with a label (`divider · crates`), a quiet colour
mark and a collapse toggle; inside a repository, tabs group by top-level folder.

**Independent Test**: Open files from repo R1 (`crates/a.rs`, `docs/b.md`) and R2 (`src/c.ts`): the
strip shows groups `R1 · crates`, `R1 · docs`, `R2 · src`, contiguous, with labels; clicking a label
collapses its tabs to the label and a count.

**Acceptance Scenarios**:

1. **Given** tabs from more than one group, **Then** each group is contiguous and introduced by a
   label with a small colour dot (one colour per repository, cool hues only); with one group, no
   labels are drawn.
2. **Given** a group label, **When** clicked, **Then** the group collapses to its label and count (the
   active tab stays visible); clicked again it expands.
3. **Given** a new tab, **Then** it joins its group; positional Ctrl+PgDn follows the drawn order.

---

### User Story 7 - Open what the agent changed, on demand (Priority: P3)

An agent finishes a turn that changed 4 files. Nothing opens; the status line reads "Agent changed 4
files". A click opens those files as a tab group labelled with the session and turn, plus the turn's
diff card.

**Independent Test**: Run an agent turn that edits files in a repository session; focus it: the
counter appears; click it: the files open grouped as "claude-1 · turn 3" and a diff card shows the
turn's first file; the counter disappears and does not return for that turn.

**Acceptance Scenarios**:

1. **Given** the focused session's newest ended turn changed N > 0 files, **Then** the status line
   shows "Agent changed N files" (singular for 1) and no file opens by itself.
2. **When** the counter is clicked, **Then** the changed files that still exist open as kept tabs in
   one group labelled "<session> · turn <n>" (at most the tab limit), and the diff card opens on the
   turn's first file; **Then** the counter hides for that turn.
3. **Given** the dismiss (×) on the counter, **Then** it hides for that turn without opening anything.

---

### User Story 8 - Tab sets per worktree and branch (Priority: P3)

The owner works in `main`, then focuses the agent working in the task worktree `PROJ-12-login`: the
editor shows that worktree's tabs. A "Back to main" button returns to the previous set in one click.

**Independent Test**: Open files while a session in worktree W1 is focused; focus a session in
worktree W2: W1's tabs are replaced by W2's (empty the first time); open a file; click "Back to W1":
W1's tabs return with the same order, pins and active tab; focus W2's session again: W2's tabs return.

**Acceptance Scenarios**:

1. **Given** the focused session's folder is a git working tree on a host with `tasks`, **When** its
   (host, worktree root, branch) differs from the window's current set, **Then** every editor card
   saves its tabs under the old set and shows the new set's tabs, read fresh from the host.
2. **Given** an unsaved file, **When** the set switches, **Then** it stays open in the new set.
3. **Given** a previous set exists, **Then** the strip shows the current set (branch) and "Back to
   <previous>"; one click switches back.
4. **Given** a restart, **Then** cards come back with their sets, pins and recency (spec 021 records).

---

### Edge Cases

- Ctrl released outside the window while the list is open: the next key or a click commits or cancels
  (Esc); the list never traps focus.
- One tab only: Ctrl+Tab does nothing; the list needs two.
- A compare tab (spec 016) is part of the recency list and the strip but never counted or auto-closed.
- A preview tab replaced by another preview leaves the recency list.
- The tab limit lower than the pinned + unsaved count: the card stays above the limit.
- A path under the pointer that looks like a version (`1.2.3`) or a bare word: not a link.
- `path:line` beyond the file's end: the cursor goes to the last line (spec 016 goto rules).
- A file listed by the agent turn was deleted: it is skipped; the diff card still shows the turn.
- Set switch while a file of the old set is open in another window: untouched there.
- A set's file deleted on the host meanwhile: its tab shows spec 016's "Deleted on disk" state.
- Grouping roots change (a new session in a new repo): tabs regroup on the next draw.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: Each editor card MUST keep its tabs' recency order (most recently active first), updated
  whenever a tab becomes active, and drop closed tabs from it.
- **FR-002**: Ctrl+Tab / Ctrl+Shift+Tab MUST open a recency switcher starting on the previous / last
  file; the list MUST become visible only after the key is held ~150 ms, MUST stay while Ctrl is
  held, and releasing Ctrl MUST activate the highlighted file; Esc cancels, Enter or click commits.
- **FR-003**: Ctrl+PgDn / Ctrl+PgUp (macOS Cmd+Alt+→/←) MUST keep walking tabs by drawn position.
- **FR-004**: Ctrl+E (macOS Cmd+E), only in editor and preview contexts, MUST open a fuzzy search over
  the card's tabs (name and path, ranked, matched characters emphasised, folder shown, recency order
  when empty); Enter focuses the tab. A palette command MUST do the same.
- **FR-005**: Tabs whose file names collide MUST show the shortest trailing folder path (or the host
  name) that makes each unique, muted after the name; unique names show no suffix.
- **FR-006**: Opening a tab MUST close least-recently-used tabs while the card's file tabs exceed the
  limit (`editor.tab_limit`, default 12, 0 = off, at most 64), never pinned, unsaved, active or compare
  tabs.
- **FR-007**: Pin tab / Unpin tab MUST be available from the tab's context menu, the palette and
  Ctrl+K Shift+Enter (macOS Cmd+K Shift+Enter); pinned tabs show a pin icon instead of ×; pinning a
  preview tab keeps it.
- **FR-008**: Ctrl+click (macOS Cmd+click) in a terminal MUST open paths with optional `:line[:col]`
  or `(line,col)` (forms in Clarifications) on the session's host, focusing an existing tab and
  moving the cursor; `file://` links MUST accept `:line[:col]` and `#Lline`; hover underlines them as
  links already are.
- **FR-009**: With tabs from two or more groups, the strip MUST order tabs contiguously by group
  (group = repository root known from the window's sessions and explorer, then top-level folder; files
  outside known repositories form one "Other" group per host) and draw a label per group with a
  colour dot (one of four cool palette hues per repository, never warm, never a fill) and a collapse
  toggle; a collapsed group shows its label, count and only the active tab.
- **FR-010**: The status line MUST show "Agent changed N file(s)" for the focused session's newest
  ended turn with changed files (spec 017), with a dismiss control; files MUST NOT open by themselves.
- **FR-011**: Clicking the counter MUST open the turn's existing files as kept tabs in one group
  labelled "<session> · turn <n>" (at most the tab limit) in the target editor card and open the turn
  diff card on the first file; the counter hides for that turn (also after dismiss).
- **FR-012**: Each editor card MUST keep a tab set per (host, worktree root, branch); when the focused
  session resolves to a different git working tree or branch, all editor cards of the window MUST
  stash their tabs (order, pins, recency, active) under the old set and open the new set's files fresh
  from the host; unsaved documents MUST stay open; documents open in another window are skipped.
- **FR-013**: The strip MUST show the current set's branch and, when a previous set exists, a "Back to
  <previous>" control switching back in one click; an editor card with an empty set stays open with
  that control.
- **FR-014**: Window records (spec 021) MUST persist each editor card's files in strip order, pins,
  recency and tab sets; older records without them load as before and older builds ignore them.
- **FR-015**: Terminals, diff cards and the spec 016 preview/kept tab rules MUST behave as before.

### Key Entities

- **Tabs**: a card's tab ids in drawn order, active index, preview tab, recency list, pinned set.
- **Switcher**: the recency order captured at Ctrl+Tab and the highlighted index.
- **Tab group**: key (agent turn label, or repository root + top-level folder, or "Other" per host),
  label, colour index, collapsed flag.
- **Set key**: host, worktree root, branch (or none for a detached HEAD); **Stash**: files in order,
  pinned, recency, active.
- **Agent turn**: host, repository root, namespace, turn number, session name, file count.
- **Path reference**: path, optional line and column, absolute or relative.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Returning to the previously used file takes one Ctrl+Tab press in 100 % of cases with ≥
  2 tabs, and no list is drawn for a press shorter than 150 ms.
- **SC-002**: Any open tab is reachable with Ctrl+E and ≤ 4 typed characters in a card of 12 tabs with
  distinct names.
- **SC-003**: No editor card holds more than the limit plus its pinned and unsaved tabs; auto-close
  never closes an unsaved document (unit-tested).
- **SC-004**: Every tab label in a card is unique after disambiguation (unit-tested over colliding
  paths).
- **SC-005**: Ctrl+click on `path:line:col` lands on that line and column in ≤ 1 click, reusing the
  open tab.
- **SC-006**: Switching back to the previous tab set takes one click and restores the same files,
  order, pins and active tab.
- **SC-007**: Pure logic (recency, switcher, eviction, disambiguation, grouping, set stash, path
  parsing, turn selection, record round trip) is covered by tests that run on Linux without GPUI.

## Assumptions

- Specs 016, 017, 020, 021 and 022 are merged (they are on `main`).
- A session's `project` (spec 005) is its repository root; `task.repo` (spec 020) returns the
  worktree root and branch, so no protocol change is needed; hosts without `tasks` get no automatic
  sets, hosts without `changes` no counter.
- Relative terminal paths resolve against the session's starting folder (the daemon reports no live
  working folder).
- Collapsed groups and agent-turn group labels are not persisted.
- The desktop is built and run by the owner on Windows; the VPS checks pure logic and compiles views.
