# Contract: desktop UI (spec 008)

## Command line

```text
divider-desktop [--opaque] [--demo] [--remote <host>] [--replay <file>]...
divider-desktop --bench [...]            # unchanged (spec 001)
```

- `--demo`: opens the demo workspace (data-model "Demo workspace"); no host connection, no daemon,
  no settings write. Cannot be combined with `--bench`, `--remote` or `--replay` (error names the
  conflict, exit code 2).
- `--opaque`: forces the solid fallback (as before).

## Window layout (1440 × 900 reference, px)

| Region | Geometry | Surface |
|---|---|---|
| Title bar | full width × 44; mark, tab strip, `+`, hosts, settings; window buttons right | title (18 %) |
| Sidebar card | x 8, y 48, w 300, to status line − 8; radius 12 | sidebar (30 %) |
| Content card | right of sidebar + 8 gap, same top/bottom; radius 12; catch-light on top edge | content (t) |
| Status line | full width × 36 | title (18 %) |

Spacing rhythm 4 px (4 / 8 / 12 / 16 / 24). Edges: outer hairline + inner catch-light on every card.

## Sidebar

- Jump field (button look of an input): "Jump to agent or host…" + "Ctrl Shift K" (⌘ K) hint → opens the palette.
- Groups in order Needs you / Working / Done / Idle, header uppercase 11 px semibold + count right;
  the Needs-you header is red-light, others muted; empty groups are hidden.
- Row (two lines, 50 px): mark (13 px box) · line 1 agent (semibold) + project (muted) · line 2
  host label · message (muted; needs-you rows in text) · age right-aligned (muted, tabular).
- Selected row: text-7 % fill, radius 8; a selected needs-you row adds a 2 × 22 px red-light tick
  at the left edge.
- Truncation with ellipsis; full text in a tooltip.
- Needs you stays pinned above the scrolling list.
- Click → selects the row's pane (attaching to the session if no pane shows it yet).

## Title-bar tabs

One per open pane: mark + label (agent, else pane title); active tab = chip (raised 55 %, hairline
edges), inactive muted text. Click selects; middle-click does nothing (closing stays in the pane).

## Pane card header

`agent` semibold · `project · host · cwd` muted · right: status phrase — "Waiting for you · 2m"
(red-light), "Working · 4m", "Done · 1m", "Error · …", connection states ("Connecting…",
"Reconnecting (n)…", "Disconnected: …" in error colour). Hairline divider under the header.

## Status line

Left: `N hosts · M sessions` + connection summary (`vps connected`, `build-box reconnecting`).
Right: `◆ N need you` (red-light), `◔ N working`, `✓ N done` — marks drawn, zero counts hidden.

## Keys

| Key | Action | Scope |
|---|---|---|
| Ctrl Shift K (Cmd K) | open / close the command palette (plain Ctrl K always goes to the terminal) | global |
| Alt+Shift+= / Alt+Shift+- (Cmd D / Cmd Shift D) | split the focused card right / down | global |
| Ctrl+Shift+W (Cmd W) | close the focused card (session keeps running) | global |
| Alt+arrows (Cmd+Alt+arrows) | move focus to the neighbouring card | global |
| Ctrl+Shift+L (Cmd Shift K) | clear the terminal (was Ctrl+Shift+K) | terminal |
| ↑ ↓ ↵ Esc | navigate / open / close in the palette | palette |
| F2 | night ↔ dawn | `--demo` only |
| F3 | glass ↔ solid | `--demo` only |
| F4 | demo workspace ↔ empty state | `--demo` only |

Terminal bindings (spec 001) are unchanged.

## Command palette

Dialog 600 wide, raised at 97 %, shadow `0 18 36` black 35 % + `0 2 6` black 25 %, scrim black
28 %. Placeholder "Jump to agent, host, command or file…". Groups: Agents (needs you → working →
done → idle; two-line rows with mark, host right), Hosts, Commands. Footer hint
"↑↓ select · ↵ open · Esc close".

## Glass dialog (title-bar gear, palette "Glass opacity…")

"Glass opacity" slider 70–100 % (terminal layer; chrome follows), live; persisted on release in
`desktop.json` (data-model). Disabled with the note "Transparency effects are off" when glass is
unavailable.

## Empty state (no sessions, no panes)

Inside the content card: heading "No sessions yet", one sentence ("Divider runs your agents on
this computer and on any SSH host; they keep running when you close the window."), buttons
"Open a terminal on this computer" (primary) and "Add a host…" (opens the host list), and a hint
"Hosts come from ~/.ssh/config and your WSL distros."

## Window title (taskbar badge)

`Divider` when nobody needs the owner; `(N) Divider — N need you` otherwise. Updated when N changes.
