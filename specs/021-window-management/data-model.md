# Data Model: Window Management (spec 021)

Everything here lives on the owner's computer, in the desktop client. Types marked *pure* are in
the GPUI-free module `crates/divider-desktop/src/windowing/` and are unit-tested on Linux
(`--no-default-features`). Units: **lp** = logical pixels of one monitor (GPUI `Pixels`), **pp** =
physical pixels (Win32). The canonical field rules are below; tasks cite them as
`data-model.md Entity.field`.

## Monitor (*pure*, runtime only)

What the placement rules need about one monitor, built from GPUI `PlatformDisplay`.

| Field | Type | Rules |
|---|---|---|
| `uuid` | `Option<String>` | `PlatformDisplay::uuid()` as hyphenated text; `None` when the platform fails |
| `bounds` | `Rect` (lp) | whole monitor; origin may be negative |
| `work_area` | `Rect` (lp) | `visible_bounds()`; inside `bounds`; equals `bounds` with an auto-hide taskbar |
| `primary` | `bool` | exactly one monitor is primary; if the platform reports none, the first |

`Rect { x: f32, y: f32, w: f32, h: f32 }` with `w, h > 0`.

## WindowsFile (*pure*, persisted as `windows.json`)

| Field | Type | Rules |
|---|---|---|
| `version` | `u32` | `1`. A file with a higher version, invalid JSON or a missing `version` is ignored (defaults) and replaced at the next save |
| `windows` | `Vec<WindowRecord>` | normal windows in z-order at save time (front first); ≤ 16 kept, extra records dropped at load; ids unique (a duplicate id keeps the first) |
| `quake` | `Option<QuakeRecord>` | absent until the quake window was first summoned |

Written atomically (temp file + rename, `divider_launcher::state::write_atomic`), 1 s after the
last change (debounce) and immediately on window close and quit. Only the holder of
`windows.lock` writes (WindowLock).

## WindowRecord (*pure*)

| Field | Type | Rules |
|---|---|---|
| `id` | `u64` | random at window creation, stable across runs; never reused within one file |
| `placement` | `Placement` | required for normal windows; ignored for the quake window |
| `focus_mode` | `bool` | default `false` |
| `sidebar` | `PanelSide` | width and collapsed state of the sidebar (round 13 baseline fields) |
| `explorer` | `ExplorerRecord` | |
| `layout` | `Option<LayoutNode>` | `None` = empty content area |
| `focused` | `Option<u32>` | index of the focused card in layout leaf order (depth-first); out of range → first card |

## Placement (*pure*)

| Field | Type | Rules |
|---|---|---|
| `monitor_uuid` | `Option<String>` | uuid of the window's monitor at save |
| `monitor_bounds` | `Rect` (lp) | that monitor's bounds at save (second matching key) |
| `offset` | `Point` (lp) | window restore-rectangle origin minus monitor origin |
| `size` | `Size` (lp) | restore-rectangle size; each side ≥ 1 |
| `maximized` | `bool` | true also when the window was minimized after being maximized |

Capture: from `Window::window_bounds()` and `Window::display()`; `Fullscreen(b)` stores `b` with
the maximized flag it had before full screen (spec FR-007); a minimized window does not update
the record (the last non-minimized snapshot stays).

Resolution (`resolve`, research R6) → `Opening { monitor: index, bounds: Rect (lp), maximized }`:
1. monitor = uuid match, else `monitor_bounds` equal (±1 lp), else primary;
2. `w = clamp(size.w, min_w, work.w)`, `h = clamp(size.h, min_h, work.h)` with
   `min = min(400 × 300, work)`;
3. origin = monitor origin + offset if the monitor matched, else centred in the work area;
4. origin shifted so the rectangle lies inside `work_area`;
5. no placement → `w = min(1440, 0.9 × work.w)`, `h = min(900, 0.9 × work.h)`, centred on primary.

## PanelSide (*pure*)

| Field | Type | Rules |
|---|---|---|
| `width` | `u16` (lp) | the baseline's bounds (sidebar 240–480, default 300; explorer 200–480, default 280); out of range → clamped |
| `collapsed` | `bool` | default `false`; the baseline stores the inverse (`desktop.json` `sidebar.visible`, `explorer.visible`) |

## ExplorerRecord (*pure*)

| Field | Type | Rules |
|---|---|---|
| `visible` | `bool` | default from `desktop.json` `explorer.visible` |
| `side` | `PanelSide` | default width from `desktop.json` `explorer.width` |
| `host` | `Option<String>` | host key as used by the roster (`local`, ssh alias, `wsl:<name>`); `None` = follow the focused session (spec 015) |
| `root` | `Option<String>` | pinned root path on that host; `None` = follow |
| `mode` | `ExplorerMode` | the explorer's current view: `files`, `problems`, `changes`; unknown → `files` |

`desktop.json` `explorer.visible` / `width` stay the defaults for windows without a record and are
still updated on every change (last used); `recent_roots` stays global.

## LayoutNode (*pure*)

```text
LayoutNode = Split { axis: "row" | "column", children: [ { size: f32, node: LayoutNode } ] }
           | Card(CardRef)
           | Tabs { cards: [CardRef], active: u32 }   // cards dropped onto another card's centre
```

| Field | Type | Rules |
|---|---|---|
| `Split.axis` | enum | `row` = side by side, `column` = stacked |
| `Split.children` | `Vec` | ≥ 2 after normalisation; a split with one child is replaced by the child, with none is removed |
| `Split.children[].size` | `f32` | relative weight > 0; normalised to sum 1 at load; non-finite or ≤ 0 → equal share |
| depth | — | ≤ 8 levels; deeper subtrees are flattened into their parent at load |
| leaves | — | ≤ 32 cards per window; extra leaves dropped at load (a `Tabs` with one card left becomes a `Card`, with none is removed) |

Built from the dock's split tree (`DockArea::layout`, measured sizes from the baseline's `Geometry`) and the workspace's own card lists; rebuilt
with the `DockLayout` builder. Cards that cannot be restored (session gone, host never listed) are
removed and the tree re-normalised.

## CardRef (*pure*, persisted leaves)

| Variant | Fields | Rules |
|---|---|---|
| `terminal` | `pane: PaneRef` | spec 013's `updater::PaneRef` unchanged (host, lineage, id, instance, name, created_ms, focused ignored); matched by 013's `match_pane` |
| `editor` | `host: String`, `files: Vec<String>`, `active: u32` | absolute paths on `host`; ≤ 64 files; `active` out of range → 0; preview tabs are saved as normal tabs; unsaved text is not saved |

Diff, history viewer, replay and demo cards are never persisted (they are skipped by the layout
writer).

## CardTransfer (runtime only)

What moves between windows (research R12); never written to disk. A move carries one card or a
card's split group (owner, round 12 follow-up): the group is the smallest `Split` holding the card,
moved with its arrangement as a `LayoutNode` whose leaves are the live cards below.

| Variant | Carries |
|---|---|
| `Terminal` | the live `Entity<TerminalPane>` (attachment and emulator keep running) |
| `Editor` | the `Document` entities in tab order, active index, per-document selections and scroll offset |
| `Diff` | `host`, `path`, `scope` (`head` or turn), view mode (`unified` / `split`) |
| `Explorer` | `host`, `root`, `mode` |

## ItemKey and the item index (runtime only)

`ItemKey = Session { host, id } | Document { host, path }`. The index is not stored: `Shell` answers
"which window shows this item" by asking each registered window (≤ 17) for its open sessions and
documents, so it can never go stale when a card closes or moves (implementation decision D3).
Opening an item that another window shows activates that window and focuses the card (spec
FR-026).

## QuakeRecord (*pure*)

| Field | Type | Rules |
|---|---|---|
| `height` | `f32` | fraction of the work-area height, clamped to 0.2–0.9, default 0.5 |
| `window` | `WindowRecord` | its `placement` is ignored |

## QuakeSettings (*pure*, in `desktop.json` as `quake`)

| Field | Type | Rules |
|---|---|---|
| `hotkey` | `String` | GPUI keystroke syntax, default `"ctrl-\`"`; must have ≥ 1 of ctrl/alt/shift/win and one key; unparsable → default and a log line |
| `pass_through` | `Vec<String>` | program file names, case-insensitive, default `["Code.exe"]` (owner: VS Code only); ≤ 32 entries; empty entries dropped |

Parsed hotkey: `Hotkey { ctrl, alt, shift, win: bool, key: Key }` with `Key = Char(char) | F(u8 1–24)
| Named(space, tab, enter, …)`.

## QuakeState (*pure* state machine)

States: `Absent` (never summoned) → `Shown` ⇄ `Hidden`; transient `Revealing` / `Concealing`
during the animation.

`toggle(state, foreground_is_quake, quake_monitor, mouse_monitor) →`
- `Absent | Hidden` → **Show** on the mouse's monitor (`Revealing` → `Shown`);
- `Shown` and foreground and same monitor → **Hide** (`Concealing` → `Hidden`);
- `Shown` otherwise → **BringForward** on the mouse's monitor (re-frame, no animation);
- a press during `Revealing` / `Concealing` reverses the animation from its current height.

`reveal_height(elapsed_ms, duration_ms = 200, full_pp) → pp`, linear, clamped to `[0, full]`;
`duration_ms = 0` when animation effects are off. `quake_frame(work_area_pp, height) → Rect (pp)`.

## TearOff (*pure* decision, runtime state)

| Field | Type | Rules |
|---|---|---|
| `source` | `WindowId` | |
| `card` | card identity in the source dock | set by the drag start, cleared by any mouse-up |
| `hover` | `Option<WindowId>` | Divider window under the cursor while outside the source viewport; drives the target highlight |

`classify_drop(inside_source_viewport, hit: Option<WindowId>, source, cards_in_source, cursor,
source_size, cursor_work_area) →`
- inside the source viewport → `InWindow` (baseline docking);
- `hit = Some(id)`, `id ≠ source` → `Window(id)`;
- no Divider window hit and `cards_in_source ≥ 2` → `NewWindow(bounds)` with top-left at the
  cursor, the source size, clamped into `cursor_work_area`;
- otherwise → `Nothing`.

## WindowLock (runtime)

`windows.lock` beside `windows.json`, opened and `try_lock`ed at start for the process lifetime.
Held → this process reads and writes window state and registers the quake key. Not held → one
default window, no reads or writes of `windows.json`, quake off with the "key taken" notice
suppressed (the first copy owns it).

## LegacyRestart (migration, read-only)

spec 013 `restart.json` (`RestartRecord { written_ms, from_version, panes }`): read once at start
by `updater::take_restart` only when `windows.json` does not exist; its panes open in one window
through the existing `Restore`; the file is deleted as today. Nothing writes it any more.
