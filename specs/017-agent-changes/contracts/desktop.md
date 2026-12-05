# Contract: Desktop — Changes mode and diff card

Implements FR-019–FR-025 in `crates/divider-desktop/src/changes/`. Look and words follow
DESIGN.md ("Obserwatorium"), the direction contract
(`.impeccable/surfaces/crates-divider-desktop-src-ui-mod-rs.md`), spec 008
`contracts/desktop-ui.md` and spec 015 `contracts/desktop.md` (explorer card, file card, dialogs).
Components from gpui-kit 0.11 (read the gpui-kit Coding and Design Guides; every API named here was
checked in `gpui-component-0.11.0/src/diff/` and `tree.rs` — never invent one). Types:
data-model.md "Desktop".

## Placement

015's explorer card header switch gains a third item: "Files · Search · **Changes**".
Ctrl+Shift+G (Cmd+Shift+G) shows the card if hidden and selects Changes; palette commands "Show
changes" and "Refresh changes". The mode uses the card's root (015: following the focused
session's project, or pinned) and resolves its working tree with `changes.list {scope: head}`.
No new surface: rows sit on the sidebar tint like the explorer.

## Changes mode

**Root line (32 px)**: host (muted) · repository folder name (SemiBold, tooltip = root path) ·
branch (muted 12 px: `main`, `detached at 1a2b3c4`, `No commits yet`) · right: Refresh ghost icon
button ("Refresh changes", F5 while the list is focused).

**List** — one gpui-kit `Tree` (015 R12 pattern: items rebuilt with `set_items`, selection
re-applied):

```text
CHANGED · 5                                   ← group header, 11 px SemiBold uppercase, muted
  main.rs        src/           M   +12 −3    ← file row
  old.rs → new.rs  src/         R   +0 −0
  logo.png       assets/        M   binary
UNTRACKED · 2
  notes.md                      ?   2.1 KB
and 4,996 more                                ← when capped (muted, not a button)
TURNS
  ◇ claude-1 · claude                         ← session row: drawn mark (spec 008), name SemiBold, agent muted
    Turn 12 · Working                         ← turn row; running: tracking arc mark, "Working"
    Turn 11 · 4m · 3 files +40 −2
      main.rs    src/           M   +30 −1    ← turn-file row (loaded on expand)
    Turn 10 · 1h · No file changes            (muted)
  ○ reviewer · codex · ended                  ← ended session (exited ring), collapsed
```

- Rows 28 px; indent 12 px per level; file icon from the gpui-kit set. Kind is a letter in a
  fixed 16 px column (`M A D R C T U ?`, and `S` for submodule), 12 px muted, tooltip and
  accessible name in words ("modified", "untracked", "renamed from src/old.rs"). Counts `+12 −3`
  12 px muted tabular; `binary`, sizes for untracked, `not captured` for skipped (tooltip "Larger
  than 16 MB; not captured in checkpoints"). Counts are never coloured (DESIGN.md "Colour lives in
  marks").
- Accessible name of a file row: "src/main.rs, modified, 12 lines added, 3 removed".
- Turn rows: "Turn N · <state or age> · <counts>"; suffixes as muted text: "· captured late",
  "· overlapped with reviewer" (tooltip lists names), "· not captured: <reason>", "·
  interrupted". The running turn's mark is the spec 008 working arc (still when animation effects
  are off).
- Order: the focused session's namespace first and expanded with its newest turn expanded; other
  live sessions by newest turn; ended sessions last, collapsed. Empty "Changed"/"Untracked" groups
  are hidden; nothing at all → centred muted "No changes since the last commit".
- Expanding a turn → `changes.list {scope: turn}`; a turn with `error` shows one muted row with
  the reason.
- Selection = text 7 % fill, hover text 4 % (sidebar rule).

**Context menu** (gpui-kit `context_menu`; Shift+F10 / Menu key):

| Item | File row | Turn row | Action |
|---|---|---|---|
| Open diff | ✓ | | diff card (reused) |
| Open diff to the side | ✓ | | new diff card split right of the focused card |
| Open file | ✓ (not deleted) | | 015/016 file-open entry |
| Revert file… | ✓ (restorable) | | confirmation → `changes.restore` |
| Copy path / Copy relative path | ✓ | | clipboard (`abs` / `path`) |
| Copy turn diff command | | ✓ | `divider changes --root <root> --session <ns or id> --turn N --patch` |

**Keyboard** (list focused): ↑/↓ move, ←/→ collapse/expand, Enter open diff, Ctrl+Enter to the
side, F5 refresh, Shift+F10 menu.

**States**: host without `changes` → body "<host> runs an older Divider without the changes view.
Update it from the Hosts view." (muted, centred); not a repository → "<folder> is not in a git
repository"; git missing → the daemon's message; disconnected → list kept, root line
"Disconnected" in the error colour, actions disabled except Refresh.

**Refresh**: the model calls `changes_watch(root)` while the mode is visible (unwatch when hidden
or the root changes). `changes.changed {list}` → re-list `head` and every expanded running turn;
`{turns}` → `changes.turns` and re-list expanded turns whose state changed. Reconnect → everything
re-read. Answers with an older `seq` are dropped.

## Diff card

Dock card like 015's file card; title-bar tab: icon + file name (tooltip: path on host + scope).

**Header (42 px, spec 008 pane header metrics)**: file name SemiBold · folder (muted) · host
(muted) · scope phrase (muted): "since last commit" / "turn 12 · claude-1" / "turn 12 ·
claude-1 · running" · right: a two-button segmented control "Unified" | "Split" (gpui-kit
button group, selected = text colour SemiBold; persisted `changes.diff_mode`), ghost icon buttons
"Previous change" (Shift+F7), "Next change" (F7), "Open file", "Revert file…".

**Body**: gpui-kit `Diff::new(&state)` with `.line_number(true)`, `.syntax_highlight(true)`,
`.hunk_separator(DiffHunkSeparator::Metadata)`, `.change_indicator(DiffChangeIndicator::Signs)`,
`.hover_highlight(DiffHoverHighlight::Line)`, `.header_visible(false)` (the card header replaces
it); `DiffState::new([DiffFile::parse(patch)?.with_language(<by extension>)])`,
`state.set_mode(DiffMode::Unified | DiffMode::Split)` on toggle (no refetch). Geist Mono 13.5 px,
content surface per DESIGN.md "Terminals" background rules.

- **Hunk reverts**: `gutter_markers` — one `DiffGutterMarker::new(("hunk", i), DiffLinePosition::
  new(file.path(), side, line))` per restorable hunk at its first changed line (Modified side if
  `new_lines > 0`, else Original), label "Revert this change"; `render_gutter_marker` returns a
  gpui-kit ghost icon button (undo icon, accessible label "Revert this change, lines 40–52",
  tooltip same). Not rendered when `header.restore.hunks` is false; the header's "Revert file…"
  tooltip then explains why hunks cannot be reverted (`reason` in words).
- **Open at line**: double-click on a line (`on_line_click`, `ClickEvent` click count 2) or "Open
  file" → the 015/016 file-open entry at that line (Modified side line; Original-side lines map to
  the nearest Modified line of the hunk). Deleted file → disabled with tooltip "Deleted in this
  version".
- **Navigation**: F7 / Shift+F7 → `state.next_change()` / `previous_change()`; the card tracks the
  current hunk index for Alt+R ("Revert this change" on the current hunk).
- **States** (centred, 16 px SemiBold empty-state heading + muted sentence + buttons):
  "Binary file" + "12 KB → 14 KB" + "Open file"; "Diff too large to show" + "over 4 MB" + "Open
  file"; "Not captured" + "Larger than 16 MB; Divider did not store it in this turn's
  checkpoints"; "No longer changed" (the file now matches the older side); "Submodule" + "Commit
  1a2b3c4 → 5d6e7f8"; errors with the daemon's sentence; "Not connected" (error colour) keeping
  the last diff.
- **Live**: on `changes.changed {list}` for the card's root and scope `head` or a running turn,
  re-fetch; keep the scroll line (`scroll_to_line` with the previous top line's position). Ended
  turns never change and are not re-fetched.
- **Reuse**: Open replaces the most recently focused diff card's file; "to the side" makes a new
  card (spec 008 split rules); Ctrl+Shift+W closes it.

## Revert flow

1. "Revert file…" / "Revert this change" / Alt+R → gpui-kit dialog (overlay 97 %):
   - File, modified: title "Revert <name>?", body "<name> on <host> goes back to how it was
     <before turn 12 | in the last commit>." Added in the scope: "This deletes <name> on <host>; it
     did not exist <before turn 12 | in the last commit>." Deleted in the scope: "This recreates
     <name> on <host> as it was <…>." When `current ≠ new` (past turn changed later): "+ It also
     discards the changes made to it after turn 12."
   - Hunk: title "Revert this change in <name>?", body "Lines 40–52 go back to how they were
     <before turn 12 | in the last commit>."
   - Always: "The current version is kept for 7 days; you can undo right after." Buttons "Revert"
     (danger style) and "Cancel" (default focus).
2. Confirm → `changes_restore {expect: header.current.blob, hunk?, hunk_header?}`.
3. Success → notification "Reverted <name>" (or "Reverted a change in <name>") with "Undo"
   (until the notification closes, default gpui-kit duration ×2) → `changes_restore {scope:
   backup, expect: result.current}`; list and card refresh by notification.
4. `CHANGES_CHANGED_SINCE` → notification (error colour title) "<name> changed since the diff was
   shown. The diff was refreshed; check it and try again." and re-fetch. `NOT_RESTORABLE` → the
   daemon's sentence.

## Colours (FR-025)

- `ui/theme.rs` sets `theme.success` to the ANSI green token (night OKLCH 0.76 0.115 150, dawn
  0.50 0.12 150) — `Diff` uses `success` for added lines and `danger` (= error token, already
  set) for removed lines. No decoration or span highlight is passed without an explicit colour, so
  `theme.warning` (warm) never appears.
- `glass.rs` test: text and muted colours over the strongest `Diff` change background (as gpui-kit
  composes it) on the content surface at 70 %, 85 %, 100 % and solid keep ≥ 4.5:1; the green token
  stays ΔE_ok ≥ 0.06 from done and red-light (existing ANSI rule).
- Meaning never by colour alone: `+`/`−` signs, line-number gutters per side, accessible names.

## Keys (added to `keys.rs` and the spec 008 key table)

| Key | Action | Scope |
|---|---|---|
| Ctrl+Shift+G (Cmd+Shift+G) | show explorer card in Changes mode (focus the list) | global |
| Enter, Ctrl+Enter, F5, Shift+F10, ←/→ | list actions | changes list |
| F7 / Shift+F7 | next / previous change | diff card |
| Alt+R | revert the current change (confirmation) | diff card |

`keys.rs` tests: none equals `ctrl-k`; Ctrl+Shift+G and Alt+R are not terminal bindings and are
distinct from 015's keys; F7 is free in the workspace table.

## Accessibility

Keyboard-complete (every action has a key or a keyboard-reachable menu/button); kinds, states,
overlap and "not captured" are words in tooltips and accessible names; buttons have labels; no new
surface; one new text-backing tint tested; reduced motion: only the existing working arc moves.

## Tests (headless / unit)

Model: tree items from `ListResult` + `TurnsResult` (groups hidden when empty, capped row, focused
namespace first/expanded, ended last), selection/expansion kept across reloads, `seq` dropping,
`changes.changed` routing (list vs turns, running turn re-list only), disconnected state; diff
card: view choice (binary, too large, skipped, submodule, no longer changed, error), gutter
markers only for restorable hunks at the right side/line, Original→Modified line mapping for
"Open file", mode toggle without refetch, scroll line kept on refresh; revert dialog wording for
modified/added/deleted/later-changes/hunk; undo call parameters; settings round trip
(`changes.diff_mode`, old files → `unified`); keys tests above; `glass.rs` tint contrast.
