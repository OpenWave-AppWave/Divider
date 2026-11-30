# Contract: the TUI screen and its controls

## Regions

```text
 ≡ host · space ▸ [◆ api] [◔ web] [+]                       ◆ 1  ✓ 2   ● connected     ← tab bar (row 0)
╭ Sessions ─────────────╮╭ ◆ api · claude · Waiting for you · 2m ───╮╭ ◔ web ─────╮
│ divider            ◆ │ │ live terminal (focused: catch-light top) ││            │
│ ◆ api  claude    2m  │ │                                          ││            │
│   Allow Bash(ls)?    │ │                                          ││            │
│ ◔ web            4m  │ │                                          ││            │
│ ~                  ○ │ │                                          ││            │
│ ○ shell         1h   │ │                                          ││            │
╰──────────────────────╯╰──────────────────────────────────────────╯╰────────────╯
 ^B prefix   ^B v split   ^B ←→ move   ^B c new tab   ^B g goto   ^B ? keys   ^B q quit    ← hint bar
```

- **Tab bar**: `≡` toggles the sidebar; host and the active space; one chip per tab of the active
  space (mark + focused session name; active chip bold); `+` new tab. Right side: inbox chips
  (`◆ n` blocked, `✓ n` done-unseen; click → inbox), small-screen pane chip `n/m`, connection state
  (`connected`, `reconnecting (n)` in error colour, `disconnected`).
- **Sidebar** (≥ 100 columns, 30 columns wide; hidden below, shown over the panes on demand): one
  header per space (name, rolled-up mark; the active space bold), then its sessions: mark, name,
  agent, age; helpers indented `└`; blocked rows show the agent's message on a second line when
  the row is hovered, selected in the picker, or shown in the focused pane. Scrolls with the wheel
  when longer than the screen.
- **Panes**: rounded border boxes (faint); title = mark · session name · agent · status phrase
  (`Waiting for you · 2m` red-light, `Working · 4m`, `Done · 1m`, `exited 0`, `ended`,
  `detached — click to reattach`, `reconnecting…`, `scrolled ↑n`). The focused pane's top border
  is the catch-light. Content = the live emulator.
- **Hint bar** (last row): never hidden, see "Hint bar".
- **Empty state** (no sessions): centred `No sessions yet` + `Press ^B c or click + for a shell`.

## Opening a session

From the sidebar (click), the goto picker or the inbox (Enter/click):

1. the session is already in a pane of some tab → switch to that space and tab, focus the pane;
2. otherwise switch to the session's space; if it has a tab, the focused pane of its active tab now
   shows the session (the previous session keeps running); if not, a new tab is created for it.

## Key map (prefix, default `Ctrl+B`, then one key)

| Key | Action |
|---|---|
| `c` | new tab with a shell in this space's directory |
| `C` | new tab running a command (prompt; run as `sh -c <line>`) |
| `v` `%` | split right (new shell) |
| `-` `"` | split down (new shell) |
| `h` `j` `k` `l` / arrows | focus left/down/up/right |
| `o` | next pane |
| `z` | zoom / unzoom the focused pane |
| `x` | close the pane (detach; the session keeps running) |
| `H` `J` `K` `L` | resize the focused pane |
| `n` `p` / `1`–`9` | next / previous / numbered tab |
| `(` `)` | previous / next space |
| `r` | rename the active space (prompt) |
| `g` | goto picker |
| `i` | inbox (blocked and done) |
| `b` | show / hide the sidebar |
| `[` | scroll / copy mode |
| `?` | key map |
| `q` `d` | quit (everything keeps running) |
| prefix | send the prefix key to the pane |
| `Esc` | cancel |

Outside prefix mode every key goes to the focused pane (encoded for that program's keyboard mode).

### Picker (goto / inbox)

`Tab` cycles the filter: all → blocked → done → working → idle (inbox starts at "blocked + done");
typing filters by name/agent/space; `↑ ↓` move; `Enter` opens; `Esc` closes. Rows: mark, name,
agent, space, age; blocked rows show the message below. Order: needs you, working, done, idle,
exited; most recent first.

### Copy mode

`↑ ↓ ← →`/`h j k l` move the cursor, `PgUp`/`PgDn` page, `g`/`G` top/bottom of history, `v` start
selection, `y`/`Enter` copy (OSC 52) and leave, `q`/`Esc` leave.

### Prompt

One line in place of the hint bar: label, text, `Enter` accept, `Esc` cancel, `Backspace`. SSH
prompts (password, 2FA) are masked.

## Mouse

| Where | Action |
|---|---|
| tab chip / `+` / `≡` / inbox chip / pane chip | switch tab / new tab / sidebar / inbox / next pane |
| sidebar space header / session row | switch space / open the session |
| pane (program not tracking the mouse) | click focuses; drag selects and copies on release; wheel scrolls history (alternate screen with mode 1007: arrow keys) |
| pane (program tracking the mouse) | click focuses, events go to the program (encoded for its mode) |
| border between two panes | drag resizes the split |
| hint-bar item | performs that action |

## Hint bar

| Mode | Items (left to right; dropped from the right when narrow, "quit" always kept) |
|---|---|
| Normal | `^B prefix` · `^B v split` · `^B ←→ move` · `^B c new tab` · `^B g goto` · `^B i inbox` · `^B ? keys` · `^B q quit` |
| Prefix | `PREFIX` · `v split →` · `- split ↓` · `←↓↑→ move` · `c new tab` · `x close` · `z zoom` · `g goto` · `i inbox` · `[ scroll` · `? keys` · `q quit` · `esc cancel` |
| Copy | `COPY` · `←↓↑→ move` · `v select` · `y copy` · `q leave` |
| Picker | `↑↓ move` · `enter open` · `tab filter` · `esc close` |
| Help | `esc close` · `^B q quit` |

`^B` is the configured prefix, rendered as `^A`, `M-a`, `F12`, …

## Colours and marks

See data-model.md "Theme" and "Status mark". The chrome never sets a background colour; selections
and the copy cursor use reversed video.
