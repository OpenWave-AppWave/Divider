# Contract: TUI ports list

Extends spec 005 `contracts/tui.md`. Implemented in `crates/divider-cli/src/tui/` (`app.rs`
state and keys, `view.rs` rendering). The TUI lists; it never forwards.

## Opening

- Prefix + `P` (key map row: `P` — ports). Hint bar in prefix mode gains `P ports` after `i inbox`.
- Right-side chip `n ports` (only when n > 0: listening ports with a session) before the inbox
  chips; click opens the list.
- Data: `subscribe_ports` while the list or the chip is shown (the chip keeps a subscription while
  the TUI runs, so the count is live); `PORTS_UNSUPPORTED` → no chip, the list shows `this host's
  Divider cannot list ports`.

## List (overlay, picker style)

```text
╭ Ports on vps ───────────────────────────────────────────────────────────╮
│ 3000   ◔ web          node 41233     http://localhost:3000/             │
│ 5173   ◆ claude-2     —              http://localhost:5173/ · announced │
│ 8000   ○ tests        python3 4120   0.0.0.0 · starting                 │
│ ── Other listeners (Tab) ──                                             │
│ 5432                  —              127.0.0.1 · another user           │
│                                                                         │
│ Forward from your computer: divider forward --host vps 3000             │
╰ ↑↓ move · Enter open session · y copy URL · Tab other listeners · Esc ──╯
```

- Rows: port, session mark (005 marks, shape mandatory) and name, process and pid, URL (else the
  bound address) and the state/reason in muted text (same words as cli.md NOTE, shortened:
  `announced`, `starting`, `ephemeral`, `outside`, `another user`).
- Other listeners hidden by default; `Tab` shows/hides them.
- The forwarding hint names the selected row's port and the TUI's host label (`--host` value;
  for a TUI started on the host itself, its host name from `gethostname`).
- Keys: `↑ ↓` move, `Enter` opens the owning session (as goto: focus its pane or open a tab;
  rows without a session do nothing), `y` copies the URL (or `http://localhost:<port>/`) through
  OSC 52 and shows `copied` in the hint bar for 2 s, `Esc` closes.
- Live: rows update from the feed; the selection stays on the same port.

## Colours

DESIGN.md TUI rules: text default foreground, muted for secondary text; marks with their colours;
background never painted.

## Tests

`insta` snapshots: list with session ports, announced and starting rows, other listeners
expanded, empty (`no ports`), unsupported; key handling (Enter → goto action for the session id,
`y` → OSC 52 payload, Tab toggles); prefix hint bar with `P ports`.
