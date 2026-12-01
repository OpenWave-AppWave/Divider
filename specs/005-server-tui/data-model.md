# Data Model: Divider TUI (spec 005)

## Host side

### SessionInfo.project (protocol, additive)

| Field | Type | Rule |
|---|---|---|
| `project` | string, omitted when empty | Nearest ancestor of the start directory (`cwd`, else `$HOME`) containing `.git` (dir or file); else the start directory. Set once at spawn. |

### Layout blob (daemon)

| Field | Type | Rule |
|---|---|---|
| key | string | `[a-z0-9_-]{1,32}`; file `~/.divider/state/layout-<key>.json` |
| layout | JSON value | Opaque; serialized ≤ 256 KiB; `null` when never saved |

Written atomically (temporary file in the same directory, then rename), file mode 0600, directory
0700. Shared by all daemon instances of the user (state outlives a daemon upgrade). Last writer wins.

## Client side (TUI)

### Saved layout (key `tui`, schema version 1)

```text
SavedLayout { version: 1, active: usize, spaces: [SavedSpace] }
SavedSpace  { project: String, name: Option<String>, active: usize, tabs: [SavedTab] }
SavedTab    { root: Node, focus: usize (leaf index, depth-first), zoom: bool }
Node        = Leaf { session: u64, created: u64 }
            | Split { dir: "right" | "down", ratio: u16 (permille 100..=900), a: Node, b: Node }
```

Validation on restore (the blob is untrusted input from disk via the daemon): unknown version →
ignored (fresh layout); ratios clamped to 100..=900; leaves whose `(session, created)` is not a
live session are removed and their split collapses into the sibling; tabs without leaves and spaces
without tabs and sessions are dropped; `active`/`focus` indexes clamped; depth limited to 16.

### Space

| Field | Type | Rule |
|---|---|---|
| project | String | Key: the sessions' `project` (or `cwd`) |
| name | Option<String> | Owner's rename; default = last path component, `~` for `$HOME` |
| tabs | Vec<Tab> | Tabs of this space |
| active | usize | Active tab |

Derived (not saved): its sessions (from `session.list`), the rolled-up mark (most urgent of its
sessions: blocked > error > done-unseen > working > idle > exited), shown in the sidebar header.

### Tab

| Field | Type | Rule |
|---|---|---|
| root | Node | Split tree; at least one leaf |
| focus | PaneId | A leaf of `root` |
| zoom | bool | Only the focused pane is drawn |

Label (derived): the focused pane's session name, with its mark.

### Split tree operations

- **split(focus, dir)**: the focused leaf becomes `Split{dir, 500, old, new}`; focus moves to new.
- **close(leaf)**: the leaf's parent split is replaced by the sibling; focus goes to the sibling's
  nearest leaf; closing the last leaf removes the tab (the session keeps running).
- **focus(direction)**: the leaf whose rectangle is adjacent in that direction and overlaps the
  focused rectangle's centre line most; none → unchanged.
- **resize(direction, step)**: the nearest ancestor split along that axis moves its ratio by 50‰,
  clamped 100..=900.
- **geometry(area)**: each split divides its rectangle by ratio (each child ≥ 3 cells along the
  axis when possible); dividers = the boundary column/row between children, hit-testable for drag.

### Pane view (runtime, visible panes only)

| Field | Type | Rule |
|---|---|---|
| pane | PaneId | Leaf it shows |
| session | u64 | Attached session |
| generation | u64 | Discards events from a previous attachment task |
| terminal | ghostty Terminal | Client emulator, size = pane inner size (or the session's size after another client's resize, until this pane sends input) |
| state | enum | `Attaching` → `Live` → `Exited(code)` / `Ended` (session gone) / `Detached` (detached by another client; reattached on click or key) |
| scroll | bool | Viewport above the live screen |
| selection | Option<(Cell, Cell)> | Viewport cells; copy mode cursor |
| cache | cells + dirty flag | Last rendered cells; rebuilt when the emulator changed and synchronized output is off |
| focused_sent | bool | Last value sent with `set_focused` |

### Key map

| Field | Type | Rule |
|---|---|---|
| prefix | KeyChord | Default `ctrl+b`; parsed from `ctrl+<letter>`, `ctrl+space`, `alt+<letter>`, `f<n>`; invalid → error at start |
| bindings | static table | `(keys, action, hint label, in hint bar)`; one table for dispatch, hint bar and `?` |

### Input mode (state machine)

```text
Normal ──prefix──▶ Prefix ──key──▶ action (back to Normal; the prefix again → sent to pane)
   │                 └─Esc──▶ Normal
   ├─ overlay open (Help | Picker{filter, query, cursor} | Prompt{kind, text}) ──Esc/Enter──▶ Normal
   └─ Copy (cursor, anchor) ──q/Esc/y──▶ Normal
```

### Config (`tui.toml`)

| Key | Type | Default |
|---|---|---|
| `prefix` | string | `"ctrl+b"` |
| `theme` | `"auto"` \| `"night"` \| `"dawn"` | `"auto"` |

Missing file → defaults; malformed → error at start with the file path (the owner asked for it).

### Theme

| Field | Night | Dawn |
|---|---|---|
| muted | `#9098B1` | `#555E75` |
| faint | `#6E7792` | `#727A91` |
| red-light | `#FF8A5C` | `#A13A20` |
| done | `#9FE3FF` | `#0E7490` |
| error | `#F0508A` | `#BE185D` |
| text | terminal default | terminal default |

Colour depth: truecolor or 256 (nearest xterm-256 index of each token, computed).

### Status mark (sidebar, tabs, pane titles)

| Session | Mark | Colour |
|---|---|---|
| blocked | ◆ | red-light |
| working | ◔ | default text |
| done, not seen | ✓ | done |
| error | × | error |
| idle, unknown, seen done | ○ | muted |
| program exited | ◌ | faint |

Sidebar order inside a space: needs you, working, done, idle, exited; most recent change first;
helpers indented under their parent (`└`).
