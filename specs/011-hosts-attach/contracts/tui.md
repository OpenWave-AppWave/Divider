# Contract: TUI — attach picker, host states, sign-in

Extends spec 005 `contracts/tui.md`. Implements FR-005 (TUI side), FR-013, FR-014. Data from the
TUI's own daemon: `host.list`, `host.connect`, `session.list {host}` (contracts/rpc.md). The TUI
opens no SSH connection besides its own (`divider tui --host X`, unchanged).

## Key map (prefix, then)

| Key | Action |
|---|---|
| `a` | attach picker |
| `R` | reconnect the TUI's own connection now, prompts allowed (`retry_now(Initial)`) |

## Attach picker

Two steps in the picker frame of spec 005 (same rows, filter, `↑ ↓`, `Esc`):

1. **Hosts**: rows `mark  label  state  target` from `host.list`, refreshed every 2 s while open.
   Marks follow the DESIGN.md TUI rules (shape first, colour second): connecting/reconnecting `◔`,
   offline `◌`, sign-in needed `○`, error `×` (error colour); connected and idle have no mark. The
   state text is contracts/hosts.md "States shown". The TUI's own host (`local` of the daemon) is
   first.
   `Enter`: connected → step 2; idle/offline/reconnecting/error → `host.connect` (shows
   `connecting…`), then step 2 on success; sign-in needed → the row expands to
   `on <daemon host> run: <fix>` and stays.
2. **Sessions of HOST**: as the goto picker (mark, name, agent, project, age; blocked rows show the
   message), from `session.list {host}`; own host → the daemon's own list. Title `Attach · HOST`.
   `Enter` opens the session (spec 005 "Opening a session"; space = the session's project prefixed
   `HOST:` for sessions of another host). `Backspace` on an empty filter → step 1.

Hint bar (Picker mode): `↑↓ move` · `enter open` · `⌫ back` · `tab filter` · `esc close`.

## Panes on sessions of another host

- Title adds ` · on HOST`.
- On `session.detached {reason: "link"}`: status phrase `host unreachable — click to reattach`;
  click or Enter reattaches by the same id with the last position (exact resume, FR-014).

## Sidebar

Cross-host helpers (`SessionInfo.remote`) appear under their parent (spec 005 `└`), suffixed
` @HOST` in muted; unreachable ones show `◌` and ` @HOST unreachable`.
Sessions started from another host (`SessionInfo.origin`) show ` ← ORIGIN` in muted after the name
in the sidebar and the pickers, and in the pane title (FR-023).

## Own connection

Tab-bar connection chip adds `sign in needed (^B R)` (`ConnectionState::SignIn`) and
`reconnecting (n) · 40s` (`next_in`). The TUI connects with policy `Initial`; reconnects never
prompt.
