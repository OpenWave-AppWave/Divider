# Research: Smart File Tabs (spec 024)

Owner unreachable for details: decisions marked **decided by integrator-proxy** follow round 15, the
constitution and the prior art below. Each decision lists what was rejected.

## R1 — Recency switcher with "hold Ctrl"

- **Prior art**: VS Code `workbench.action.quickOpenNavigateNextInEditorPicker` (list while Ctrl is
  held, release opens), Zed `tab_switcher` (a picker that listens to `ModifiersChangedEvent` and
  confirms when the modifiers it was opened with are released), JetBrains Switcher.
- **GPUI**: `InteractiveElement::on_modifiers_changed` registers a listener on the element's dispatch
  node; `Window::dispatch_modifiers_changed_event` walks the focus path, so a listener on the editor
  card's root hears every modifier change while anything inside the card has focus (the editor,
  a preview body, the card itself). gpui-kit's `Diff` uses the same hook (`diff/mod.rs`).
- **Decision**: the switcher is card state, not a dialog: it must not steal focus (a dialog would
  move focus out of the card and the modifier listener with it). Ctrl+Tab opens it on index 1
  (previous file), Ctrl+Shift+Tab on the last; further presses step; `capture_key_down` on the card
  takes Esc / Enter / ↑ / ↓ while it is open; release of Ctrl (the `control` flag, also on macOS where
  the key is Ctrl+Tab) commits. Rendered after 150 ms (a timer re-renders), so a quick switch draws
  nothing (**decided by integrator-proxy**; VS Code draws at once and flashes). A render that finds
  the switcher open, older than 150 ms and Ctrl no longer held commits too (release lost outside the
  window).
- Rejected: changing the active tab on every Tab press (JetBrains "preview" style) — it would load
  previews of large files while cycling.

## R2 — Positional keys

Ctrl+PgDn/PgUp (macOS Cmd+Alt+→/←) keep the existing `NextTab`/`PreviousTab` actions; Ctrl+Tab moves
to new actions `SwitchNext`/`SwitchPrevious`. Positional order = the strip order, which grouping keeps
contiguous (R6).

## R3 — Tab search key and matcher

- Free keys checked against `keys::WORKSPACE`, `keys::EDITOR`, gpui-kit 0.11 input bindings
  (`gpui-component/src/input`: no `ctrl-e`; macOS emacs `ctrl-e` = end of line) and terminals
  (readline Ctrl+E = end of line). **Decision**: Ctrl+E on Windows/Linux, Cmd+E on macOS, in the
  `Editor` and `Preview` contexts only (terminals keep Ctrl+E). VS Code uses Ctrl+E for quick open;
  here quick open is Ctrl+P, so Ctrl+E as "open tabs" is a close match (**decided by
  integrator-proxy**).
- **Matcher**: `nucleo-matcher` 0.3, already in the workspace lock (divider-core's quick-open index,
  same smart case, path-aware scoring) — the desktop gains it as a dependency instead of a hand-rolled
  scorer; MPL-2.0 (file-level copyleft, compatible with Apache-2.0 distribution; already shipped in
  `divider` through divider-core). Rows reuse quick open's row
  (name, folder, matched characters in SemiBold).
- gpui-kit `Command` filters by substring only: the overlay uses `filterable(false)` + `on_query` and
  ranks itself (as quick open and history do).

## R4 — Disambiguation

VS Code's `labelFormat: short` shows the shortest distinguishing parent folders; JetBrains appends
the parent. **Decision**: for each group of equal names (case-insensitive), the smallest k such that
the last k parent folders are unique within the group, per tab (a tab with a unique shorter suffix
keeps it); identical paths on different hosts use the host label. Shown muted after the name with a
middle dot; tooltip unchanged (full path on host).

## R5 — Auto-close and pins

- VS Code `workbench.editor.limit` closes least-recently-used editors beyond the limit, skipping dirty
  and pinned ones. **Decision**: same, per editor card, limit 12 (`editor.tab_limit` in the PC's
  `desktop.json`, 0 = off, clamped to 64 = `windowing::layout::MAX_FILES`). Only document tabs count;
  compare tabs never count or close; the active tab never closes. Checked after each new tab.
- "Pinned" = new explicit Pin (Clarification 1). The existing preview→kept promotion is renamed
  `Tabs::keep` in code to avoid two meanings of "pin". Pinned tabs stay where they are (no move to the
  front: grouping owns the order) (**decided by integrator-proxy**).

## R6 — Grouping

- VS Code "tab groups" are split panes; Chrome/Edge tab groups are user-made with a coloured label and
  collapse. **Decision**: automatic groups drawn Chrome-style inside the strip. Group key: an agent
  turn label (R8) if the tab came from the counter; else the longest repository root containing the
  file among the window's session projects on that host (spec 005 `project` = repo root) and the
  explorer's root; then the first folder below the root (files at the root: the repo alone); outside
  every known root: one "Other" group per host.
- Order: stable sort by first appearance of each group (the strip keeps its relative order inside a
  group); recomputed on draw so a new root regroups.
- Labels: `repo · folder`; the repo prefix is dropped when every group shares one repo. Drawn only
  with ≥ 2 groups (one group = no chrome).
- Colour: a 6 px dot from four cool ANSI hues of the terminal palette (green, blue, magenta, cyan;
  already ΔE-separated from status colours and contrast-tested on the content layer), one per
  repository by a stable hash; never a fill (DESIGN.md "Colour lives in marks", no warm hue)
  (**decided by integrator-proxy**).
- Collapse: click on the label; a collapsed group shows label + count and the active tab if it is in
  it; not persisted.

## R7 — Paths in terminal output

- Prior art: VS Code terminal link providers (`file:line:col`, `file(line,col)`, ` --> file:l:c`),
  WezTerm hyperlink rules, iTerm2 semantic history.
- **Decision**: the row scanner (terminal/links.rs, after URLs) recognises tokens of path bytes
  (no whitespace, quotes, `<>`, backticks, `()` only for the `(l,c)` suffix) that are absolute
  (`/…`, `C:\…`, `C:/…`), or relative with a separator, or a bare `name.ext` followed by
  `:line`; trailing punctuation trimmed; optional `:line`, `:line:col`, `(line)` or `(line,col)`;
  `a://` schemes and `1.2.3`-like versions refused (the last segment must contain a letter). The link
  carries a `path:` pseudo-URL internally (never handed to the OS opener). Relative paths resolve
  against the session's starting folder (`SessionInfo.cwd` / roster `cwd`); `~/` paths are **not** recognised: the client does not know the host's home folder (**decided by
  integrator-proxy**).
- `file://` (spec 022 `file_link`) gains `:line[:col]` and `#Lline[Ccol]` suffixes.
- Opening reuses `open_document` (existing tab focused, `Document::go`), mode Preview like 022.

## R8 — Agent changes counter

- spec 017 gives `changes.turns(root)` (namespaces per session, turns newest first with `files`) and
  `changes.list(root, Turn{ns, turn})` (entries with `abs`). **Decision**: the workspace refetches
  turns for the focused session's repository when the focused session changes or its agent state
  changes (turn ends show as state changes), picks the namespace whose `session` is the focused
  session id and its newest `Ended` turn with `files > 0`; shown unless that (host, root, ns, turn) was
  opened or dismissed this run. No `changes.watch`: the explorer's Changes mode owns the watch and
  unwatches on hide (a second watcher would be cancelled by it).
- Opening: `changes.list` for the turn, entries not deleted, first `tab_limit` by the list order, as
  kept tabs with the group override "<session> · turn <n>", and one `DiffCard` with a turn-scope
  `DiffTarget` on the first entry (the diff card shows one file; F7 and its list do the rest).

## R9 — Tab sets

- Prior art: JetBrains "contexts" per task/branch, VS Code GitLens "worktree workspaces".
- **Key**: (host, worktree root, branch). `task.repo(path)` (spec 020, capability `tasks`) returns
  `root` (the linked worktree's own root) and `head_branch`; asked on focus change of a session (one
  RPC, cached per (host, project) for the run, refreshed on refocus). Not a git tree / no capability
  → no switch (**decided by integrator-proxy**).
- **Switch**: per card: stash current doc tabs (strip order, pins, recency, active) under the old
  key; close unmodified docs; keep modified docs; open the new key's stash fresh from the host
  (spec 021 restore path), skipping files another window edits; restore pins, recency, active. A card
  with no set yet adopts its current tabs as the new set (no closing on first resolution).
- An empty card does not close during a switch (it would vanish from the layout); it draws "No files
  on <branch>" with "Back to <previous>".
- "Back": the window remembers the previous key; the button switches every card back.
- Rejected: hidden documents kept alive per set (memory, LSP documents and file watches for every set,
  and "one window per document" would see hidden docs).

## R10 — Persistence

`windowing::layout::CardRef::Editor` gains optional fields (`serde(default)`, skipped when empty):
`pinned: Vec<u32>` (indices into `files`), `recent: Vec<u32>` (recency order as indices),
`set: Option<SetKey>`, `sets: Vec<TabStash>`. `files` keep strip order. Older builds ignore unknown
fields (no `deny_unknown_fields` on the record); older records load with empty fields. An editor card
with no files but stashed sets is kept. Limits: ≤ 8 stashes per card, ≤ 64 files each.

## R11 — No protocol, no error codes

Everything uses existing RPCs (`fs.*`, `changes.turns`, `changes.list`, `task.repo`); codes 160–169
stay reserved and unused.

## Decisions

All R1–R10 decisions marked above, plus: Pin key Ctrl+K Shift+Enter (VS Code's); the switcher shows
at most 12 rows (scrolling the highlight into view is not needed at the limit); the counter text is
"Agent changed 1 file" / "Agent changed N files".

## Decisions taken during implementation

- **Switcher rows** show the file name and, for colliding names only, the muted distinguishing
  suffix (FR-005) instead of the folder: the suffix is what tells two rows apart, a folder for every
  row was noise.
- **Agent counter in the palette**: "Open agent's changed files" is an extra row of the palette's
  Editor group, offered only while the counter shows (`PaletteCommand::OpenAgentFiles`).
- **Set key source**: the focused session's project folder (spec 005, the repository root), else its
  current folder, goes to `task.repo`; no per-run cache map — the last asked (host, folder) is kept
  and asked again whenever a terminal gains focus (a refocus after "Back" or a checkout switches
  again); other refreshes of the window (roster updates) do not re-ask the same folder.
- **"Back"** needs no window-level "previous key": every card switches together, so the set stashed
  last *is* the previous one (`Sets::previous`). It survives a restart with the stashes.
- **Switch plan**: `Sets::switch(key, tabs, keep)` stashes the shown set (all its files, unsaved ones
  included, so "Back" restores the order) and returns the tab indices to close (saved ones) and the
  stash to open. A stash is pushed even when empty, so "Back" works from an empty set. Tabs on
  another host than the set's stay open and are not stashed.
- **Applying a resolution** happens from the `task.repo` task through the window handle
  (`update_window` → `Workspace::update`), outside any entity's update: a switch updates every
  editor card and reads the other windows (one window per document).
- **Empty cards**: a card stays open while it has stashed sets, whether a switch or closing its last
  tab emptied it ("No files on <branch>", "Back to <previous>"); "Close card" and the dock's × drop
  the stashes and close it.
- **New cards** join the window's current set; after a restart the window has no set until the
  focused session resolves, and restored cards keep their remembered sets until then.
- **Restore and switches** open files with one code path (`Workspace::open_stash`): files open in
  another card of the window or in another window are skipped; pins, recency and the active tab are
  matched by path. `windows.json` now writes an editor card's files in strip order (spec 021 wrote
  them in opening order). A stash of the shown set in a record is dropped at load.
