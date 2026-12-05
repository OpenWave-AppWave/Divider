# Contract: Desktop ports — notification, Ports view, pane header, status line

Implements FR-011–FR-017, FR-020, FR-021, FR-025 in `crates/divider-desktop`. Look and words
follow DESIGN.md ("Obserwatorium") and `.impeccable/surfaces/crates-divider-desktop-src-ui-mod-rs.md`;
components are gpui-kit 0.11 (`.claude/skills/gpui-kit`); the overlay matches spec 011's Hosts view.

## Wiring (`remote.rs`, `ui/workspace.rs`)

- One `Forwarder` per watched host, created when the host's `Client` exists (after its first
  successful connect), with `HostKind` from the address (`local` → Local, `wsl:` → Wsl, else
  Remote) and `auto = settings.ports_auto_forward`; closed when the host is removed or the app
  exits. The forwarder outlives reconnects (the `Client` reconnects inside).
- After creation: `get_layout("desktop-ports")` → `forward(port, Exact(local) | Same)` for each
  stored manual forward (failures → one notification `Could not restore port 3000 on vps: <reason>`).
- `ForwardEvent`s are forwarded to the workspace entity (`cx.spawn` loop) and trigger re-render.

## Notification (in-app, gpui-kit `Notification`)

| Event | Title | Message | Action |
|---|---|---|---|
| one `Started {notify: true}` | `Port 5173 forwarded` | `vite in claude-2 on vps · localhost:5173` | "Open" |
| same, mapped | `Port 5173 forwarded` | `vite in claude-2 on vps · localhost:5174 → 5173` | "Open" |
| same, Local / direct | `Port 5173 opened` | `vite in claude-2 on this computer · localhost:5173` | "Open" |
| ≥ 2 `Started {notify}` on one host within 1 s | `3 ports forwarded on vps` | `5173, 8000, 9229` | "Show ports" |
| `Paused` | `Automatic forwarding paused on vps` | `20 ports are forwarded; forward more from Ports` | "Show ports" |
| `Unsupported` (once per host and run) | `Ports unavailable on vps` | `vps runs an older Divider that cannot list or forward ports` | — |
| `ScanError` (once per distinct reason) | `Ports on vps cannot be listed` | reason | — |

- Process/session part: `<process> in <agent or session name>`; without a process `<agent or
  session name>`; URL-only `from claude-2's output`.
- Built with `.action(...)` then `.autohide(true)` (gpui-kit turns autohide off when an action is
  set). Grouping: the first `Started` waits 1 s for others on the same host before showing.
- "Open" → `cx.open_url(forward.url(port))`, then dismisses the notification. A port removed while
  its notification is visible dismisses it.
- No notification when `notify` is false (first snapshot, `set_auto(true)`, manual and restored
  forwards, announced ports until they listen — client-api.md "Notify rule").

## Ports view (overlay)

Opened by: palette command "Ports…", the status line ports segment, "Show ports" actions, a pane
header's `+n`. gpui-kit dialog, overlay glass 97 %, 680 px wide, max 70 % window height with a
scrolling list; Esc closes.

Layout top to bottom:
1. Filter input ("Filter by port, session or process").
2. Per connected host (hosts in sidebar order; a host label header 11 px SemiBold uppercase as
   sidebar group headers), rows of ports with a session or a forward, by port.
3. Per host, a collapsed row `Other listeners (4)` (chevron, muted) expanding to unattributed
   ports.
4. Footer: "Forward a port…" — host select (only when > 1 host), port input (`3000` or
   `3000:9000`), "Forward" button; and a gpui-kit `Switch` "Forward new ports automatically"
   bound to `ports_auto_forward`.

Row (46 px, two lines, sidebar row metrics):
- Line 1: local address (`localhost:5173`, SemiBold) · `→ 5173` (muted) when mapped · right side:
  actions.
- Line 2 (muted): session status mark (DESIGN.md marks, 13 px) and agent or session name ·
  process and pid (`node 41233`) · state phrase.
- State phrase: `forwarded` · `forwarded · 2 connections` · `waiting for vps` (host reconnecting) ·
  `announced, not listening yet` · `not forwarded` · `stopped` · `reachable directly` (WSL) · `on
  this computer` (Local); for Other listeners the reason: `another user`, `outside Divider
  sessions`, `ephemeral port`, `starting`.
- Actions (gpui-kit ghost icon buttons with tooltips and accessible labels): "Open in browser"
  (forwarded / direct / Local), "Copy URL" (same; copies `Forward::url`), "Stop forwarding"
  (forwarded) or "Forward" (not forwarded); manual forwards carry a "manual" muted tag on line 2.
- Keyboard: ↑↓ move, Enter = Open (else Forward), Ctrl+C = Copy URL, Delete = Stop.
- Host problems: a host without `ports` shows one muted line `vps runs an older Divider that
  cannot list or forward ports`; scan errors `Ports on vps cannot be listed: <reason>`; a
  disconnected host keeps its rows with the state phrase `waiting for vps`.
- "Forward a port…" errors show inline under the input (muted text + error mark ×):
  `local port 9000 is not available: address in use`, `enter a port from 1 to 65535`.

Manual changes ("Forward" on a listed port, the footer, "Stop" on a manual forward) rewrite the
host's `desktop-ports` layout key.

## Pane header

After the cwd: up to two gpui-kit ghost link buttons `localhost:5173` (12 px, text colour, no
underline until hover) for the pane session's forwarded/direct/Local ports (by port), then `+n`
(opens the Ports view filtered to the session). Click → `cx.open_url`. Tooltip: full URL and
`node 41233`. Hidden when the header is too narrow (they are the first items to drop).

## Status line

After the session summary: `· 1 port` / `· 3 ports` (count of forwards across hosts, plus Local
ports with a session) when > 0; clickable (Ports view). Muted like the rest of the status line.

## Palette

Commands group: "Ports…", and "Turn off automatic port forwarding" / "Turn on automatic port
forwarding" (worded by state; applies at once to every forwarder and is saved). Turning it off
does not stop existing forwards.

## Accessibility

Keyboard-complete (palette → Ports view → keys above); every state is text, never colour alone;
icon buttons have labels; no new text colour or surface (overlay glass and muted/text colours are
already contrast-tested in `glass.rs`), so no new contrast test is needed.

## Tests (headless GPUI / unit)

Notification text table (mapped, Local, URL-only, grouped, paused); grouping window with a fake
clock; Open calls the URL opener exactly once per click and never otherwise (SC-002: a recording
opener asserts zero calls across a scripted run of events without clicks); Ports view rows and
grouping from a fixed `PortInfo` list; "Forward a port…" parsing (`3000`, `3000:9000`, invalid);
settings round trip with `ports_auto_forward` (old files → true); layout key round trip.
