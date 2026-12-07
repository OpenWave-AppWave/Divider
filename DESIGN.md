---
name: Divider
description: Remote-first workspace for coding agents — a night observatory where the only warm light is the agent that needs you.
colors:
  # night (dark, default)
  night-ink: "#0D1324"
  night-content: "#0F1526"
  night-raised: "#1A2236"
  night-text: "#E8ECF5"
  night-muted: "#9098B1"
  night-faint: "#6E7792"      # non-text only
  night-red-light: "#FF8A5C"  # needs you — the only warm colour
  night-done: "#9FE3FF"
  night-error: "#F0508A"
  night-terminal-fg: "#C9D1E3"
  # dawn (light)
  dawn-ink: "#E9EEF6"
  dawn-content: "#F4F7FB"
  dawn-raised: "#FFFFFF"
  dawn-text: "#141A2C"
  dawn-muted: "#555E75"
  dawn-faint: "#727A91"       # non-text only
  dawn-red-light: "#A13A20"
  dawn-done: "#0E7490"
  dawn-error: "#BE185D"
  dawn-terminal-fg: "#1F2740"
rounded:
  sm: 8px    # rows, chips, inputs, buttons
  md: 12px   # cards
  lg: 14px   # overlays
spacing: 4px rhythm — 4, 8, 12, 16, 24
fonts:
  ui: Geist 1.9.2 (Regular, Medium, SemiBold)
  mono: Geist Mono 1.9.2 (Regular, Bold, Italic, Bold Italic)
---

# Design System: Divider — "Obserwatorium"

Built in spec 008 (`specs/008-ui-observatory/`) from the direction contract
(`.impeccable/surfaces/crates-divider-desktop-src-ui-mod-rs.md`) and the owner-approved mocks
(`.impeccable/mocks/008/`). Replaces the v0 "Pryzmat" document. The code is the source of truth:
tokens in `crates/divider-desktop/src/palette.rs`, glass in `glass.rs`, status model in
`roster.rs`, GPUI mapping in `ui/theme.rs` and `ui/marks.rs`. Every number below is tested there.

## Thesis

A night observatory where instruments track for hours on their own. The window is dark, clear
glass; the desktop glows through the chrome. Text is starlight. The only warm pixels on screen
are the red-light marks of agents waiting for the owner. Working agents are colourless, only a
thin arc tracks. Names fade with time, like stars toward dawn.

## Colour

Tokens are sRGB values taken from the approved mocks, each documented in OKLCH next to its
constant (a test keeps the documentation honest). Four values were moved from the mocks so the
worst-case glass contrast holds: night muted (L .671 → .680), both faints (non-text only), dawn
muted (L .503 → .483) and dawn red-light (`#C2410C` → `#A13A20`).

| Role | Night | Dawn | Used for |
|---|---|---|---|
| ink | `#0D1324` | `#E9EEF6` | title bar and sidebar tint |
| content | `#0F1526` | `#F4F7FB` | terminal card, terminal background |
| raised | `#1A2236` | `#FFFFFF` | active tab chip, overlays, in-pane cards |
| text | `#E8ECF5` | `#141A2C` | primary text, focus ring, tracking arc |
| muted | `#9098B1` | `#555E75` | secondary text, ages, idle ring |
| faint | `#6E7792` | `#727A91` | exited ring, never text |
| red-light | `#FF8A5C` | `#A13A20` | needs you: diamond, header, count, "Waiting for you" |
| done | `#9FE3FF` | `#0E7490` | done check and its 16 % disc |
| error | `#F0508A` | `#BE185D` | error × |
| terminal fg | `#C9D1E3` | `#1F2740` | default terminal text |

### Named rules

- **One warm hue.** Red-light means "needs you" and nothing else. No other token is warm (tested).
- **Working is colourless.** The most common state carries motion, not colour.
- **Colour lives in marks.** Status colour is never a row fill or a background; rows differ by
  shape, weight and brightness. Selection is a neutral 7 % text-coloured fill.
- **ANSI is not status.** Terminals get their own palette (below), kept at least ΔE_ok 0.06 from
  red-light, done and error.

## Glass

One blurred window (Acrylic on Windows 11 through the vendored GPUI patch; the system material
does the blur), tinted layers over it, no per-element blur, no glass on glass.

| Surface | Tint | Opacity at default (terminal 85 %) | Follows the slider |
|---|---|---|---|
| Window gaps | none | 0 % | — |
| Status line | ink | 18 % (as the title bar) | × t / 0.85 |
| Title bar | ink | 18 % | × t / 0.85 |
| Sidebar card | ink | 30 % | × t / 0.85 |
| Terminal / content card | content | 85 % | = t (70–100 %) |
| Active tab chip | raised | 55 % | × t / 0.85 |
| Overlays (palette, dialogs, popovers) | raised | 97 % | fixed |

- **Solid fallback**: Windows transparency effects off, Remote Desktop, `--opaque` → every
  layer opaque, same layout and colours.
- **Contrast floor**: every text colour is tested on every surface it is drawn on, over the
  system material on a pure white and a pure black wallpaper, at 70 %, 85 %, 100 % and solid:
  text ≥ 4.5:1, marks and hairlines ≥ 3:1. The material model (Fluent Acrylic: night `#2C2C2C` at
  luminosity 0.96, dawn `#FCFCFC` at 0.85) awaits confirmation on real captures.
- **Overlays are thicker than chrome**, always (97 % ≥ any chrome level).

## Edges and depth

- Every card: 1 px outer hairline (night black 45 %, dawn ink 12 %) plus a 1 px inner
  catch-light drawn as an inset shadow (night white 8 %, dawn white 70 %).
- The focused pane's top edge carries a catch-light gradient (transparent → white 35 % (night) /
  90 % (dawn) → transparent), two 2-stop gradients side by side.
- Overlays add a shadow that deepens with height: `0 18 36` black 35 % and `0 2 6` black 25 %,
  over a black 28 % scrim.
- No glow, no neon, no coloured halo.

## Type

Geist for the UI, Geist Mono for terminals and code, bundled (OFL 1.1), Polish letters verified.
One size family, rank by weight: 13 px names and body (SemiBold for agent names), 12 px second
lines, ages and the status line, 11 px SemiBold uppercase group headers, 16 px SemiBold only for
the empty-state heading. Terminal: Geist Mono 13.5 px, ligatures off; glyphs Geist Mono lacks (⎿ ❯
✓ ◆) fall back to Cascadia Mono / Consolas / Segoe UI Symbol.

## Layout (1440 × 900 reference)

- Title bar 44 px: app mark (ring with a red-light dot while someone needs you), sidebar and
  files toggles (ghost icons), tab strip, `+`, then hosts and glass buttons before the window
  controls. On Windows only the empty parts of the bar (the app mark, the strip's empty space,
  the flexible space) are the window caption: drag moves with Aero Snap, double-click maximizes,
  right-click or Alt+Space opens the system menu (Alt+Space never reaches a terminal program);
  tabs and buttons are ordinary controls; the maximize button shows the Windows 11 snap layouts.
  In full screen (F11) the window controls give way to one ghost "Exit full screen" button; the
  quake window's bar has no window controls and no caption (spec 021).
- Sidebar card 300 px wide by default, 8 px from the window edge; content card fills the rest,
  8 px gap. The sidebar and the explorer card take their width from a drag on their trailing edge
  (sidebar 240–480 px, explorer 200–480 px) and hide from the title bar or the palette; both are
  remembered in `desktop.json`.
- Status line 36 px: hosts · sessions · connection on the left; drawn-mark counts on the right.
- Panes: the content area is the dock's split tree of cards (splits, draggable dividers, drag a
  card's header onto another card's edge to split there, or onto its centre to share a tab bar),
  8 px between cards, no tab strip inside a card; the title-bar strip has one tab per card and
  marks the focused one. A divider (and a side card's edge) is a 9 px grab band that rests
  invisible and shows a 2 px text-colour line on hover (45 %) and while held or dragged (90 %) —
  no accent hue; a double-click on a divider gives that split equal sizes. Zoom fills the dock
  area with one card. Drop zones are a text tint at 10 %.
- Focus mode (Shift+F11) draws neither the sidebar card nor the status line; the content starts
  at the window edge with the usual 8 px gap. A window whose cards all moved elsewhere shows its
  empty content card with the single muted line "Drag a card here or press +". While a card
  dragged in another window hovers over this one, a 2 px `text` 40 % hairline outlines the
  content area (no colour).

## Status marks

Drawn, 13 px box, never glyphs.

| State | Mark | Colour | Motion |
|---|---|---|---|
| Needs you (blocked) | filled diamond | red-light | none |
| Working | faint ring + 90° tracking arc | text | one sweep per 2.4 s; still when animation effects are off |
| Done (not seen) | check on a 16 % disc | done | none; becomes a ring once viewed |
| Error | × | error | none |
| Idle | hollow ring | muted 62 % | none |
| Exited | dashed ring | faint | none |

Groups: **Needs you** (pinned at the top), **Working**, **Done**, **Idle** (idle, seen done,
error, exited). Most recent first; exited last.

## Brightness is recency

An agent name is interpolated in OKLab from text toward a *floor* colour: full brightness up to
5 minutes since its last change, fading logarithmically to the floor at 24 hours. The floor is the
dimmest colour that still keeps 4.5:1 on the sidebar at the thinnest glass, so fading never costs
legibility. Needs-you and done rows never dim; exited rows sit on the floor.

## Components

- **Sidebar row**: 46 px, two lines. Line 1: mark · agent (SemiBold, recency colour) · project
  (muted) · age (right, muted). Line 2: host · question / task / "exited" (muted; needs-you rows
  in text). Hover: text 4 %; selected: text 7 %, plus a 2 × 22 px red-light tick when it needs you.
  Ellipsis truncation, full text in a tooltip, never a fade mask.
- **Row usage text** (spec 014): agent rows with usage end line 2 with `41k · ≈$1.20*` (12 px muted,
  tabular, never truncated; the host · message part truncates first). `*` = API-price estimate on a
  subscription or unknown billing. Needs-you rows show none. Tooltip: token split, model, what the
  amount is (agent's estimate, price table, or "estimate").
- **Limits block** (spec 014): bottom of the sidebar card under a hairline; one 30 px line per
  account, at most 3 (then it scrolls): label (12 px SemiBold) · window (`5h`, `wk`, muted) ·
  percent (text, tabular) · meter 24 × 3 px (track faint 40 %, fill text) · reset `↻ 1h14` (muted).
  Stale readings end with `· 12m ago`; a passed reset reads `5h reset` without a meter. Narrow:
  resets go first, then the second window, the label ellipsises last. A muted legend line
  `* ≈$ at API list price, not a bill` when a row shows `*`. No thresholds, no warm colour, not
  focusable; the tooltip lists every window with its source, host and age.
- **Jump field**: an input-shaped button ("Jump to agent or host…", "Ctrl Shift K" / "⌘ K")
  opening the palette. Plain Ctrl K always goes to the focused terminal.
- **Tab**: 28 px, mark + label, max 200 px; active = raised chip with hairline and catch-light and
  a close button, which the other tabs show on hover; a middle click closes too (the session
  keeps running).
- **Pane header**: 42 px — mark · agent · project · host · cwd · status phrase ("Waiting for you · 2m"
  in red-light, "Working · 4m", "Done · 1m", connection states; disconnected in error colour).
  After the cwd, up to two **port links** (spec 018): gpui-kit ghost xsmall buttons
  `localhost:5173` (text colour) for the session's forwarded, direct or this-computer ports, by
  port, then `+n` opening the Ports view filtered to the session; tooltip = full URL and
  `node 41233`. They shrink and clip before the cwd (which keeps ≥ 120 px). Every card header
  (terminal, editor strip, diff, history) ends with ghost xsmall zoom (Maximize / Minimize) and
  close icons; dragging the header moves the card, a double-click zooms it.
- **Ports view** (spec 018): overlay glass, 680 px, list ≤ 50 % of the window height. Filter input
  ("Filter by port, session or process"), per host an 11 px SemiBold uppercase label, rows, a
  muted chevron row `Other listeners (n)`, then "Forward a port…" (host menu when > 1 host, port
  input `3000` / `3000:9000`, primary "Forward"; inline error = × in red-light + muted text) and
  the switch "Forward new ports automatically". **Port row**: 46 px, two lines, sidebar row
  metrics. Line 1: `localhost:5173` (13 px SemiBold) · `→ 5173` (muted) when mapped. Line 2
  (12 px muted): status mark (13 px, or an empty slot) · session name · `node 41233` · state
  phrase (`forwarded · 2 connections`, `waiting for vps`, `announced, not listening yet`,
  `not forwarded`, `stopped`, `reachable directly`, `on this computer`; other listeners: the
  reason) · `manual`. Right: ghost icon buttons with tooltips and accessible labels — Open in
  browser, Copy URL, Stop forwarding or Forward. Every state is words, never colour alone.
- **Port notification**: gpui-kit notification, title `Port 5173 forwarded` (`opened` on this
  computer or WSL direct), message `vite in claude-2 on vps · localhost:5174 → 5173`, one
  action "Open" (or "Show ports" for a group); started ports of one host within 1 s share one
  notification. The browser opens only from a click.
- **Command palette** (Ctrl Shift K, ⌘ K on macOS): gpui-kit `Command`, 600 px, overlay glass; Agents (needs you →
  working → done → idle, two-line rows with mark and host), Hosts, Commands; footer key hint.
  "Show usage" opens a read-only 600 px overlay: accounts (label, one muted line per window with
  the host of the reading), then sessions (two-line rows, usage text right), legend and footer note.
- **Glass dialog**: gpui-kit `Slider` 70–100 % for the terminal layer; disabled with an
  explanation when glass is unavailable; persisted in `desktop.json`.
- **Empty state**: inside the content card — "No sessions yet", one sentence, primary "Open a
  terminal on this computer", ghost "Add a host…", a hint where hosts come from.
- **Buttons, inputs, sliders, dialogs, notifications**: gpui-kit components themed through
  `Theme::update` (primary = text on ink, no accent hue; focus ring = text colour).

## Terminals

- Default background: the content tint at the slider's opacity (opaque when solid).
- ANSI-16, night: normal OKLCH L 0.76 / C 0.115, bright L 0.83 / C 0.095; hues red 20°, green 150°,
  yellow 95°, blue 255°, magenta 320°, cyan 205°; black `#2F3546`, white `#CDD1DF`, bright black
  `#848CA2`, bright white = text. Dawn: normal L 0.50 / C 0.12, bright (deeper) L 0.44, red 5°,
  cyan 180°, slate neutrals. Every text colour ≥ 4.5:1 on the terminal layer's worst case.
- Minimum contrast: a run whose program-set foreground falls under 3:1 against its background is
  moved toward white or black until it reaches it (default, faint and invisible runs untouched).
- Selection: text mixed 22 % into the content colour; cursor: text.

## Diffs (spec 017)

- **Tints from existing values**: added lines use the ANSI green (night OKLCH 0.76 0.115 150,
  dawn 0.50 0.12 150, set as `theme.success`), removed lines the error token (`theme.danger`,
  cool magenta-red). gpui-kit `Diff` lays them as a 12 % row tint with a 30 % inline-change tint
  behind code text; text keeps ≥ 4.5:1 on both and muted line numbers on the row tint (tested in
  `glass.rs`). No warm hue: `theme.warning` is never used (no decoration or span highlight
  without an explicit colour).
- **Meaning never by colour alone**: `+`/`−` signs, a line-number gutter per side, kind letters
  and words in the Changes list ("modified", "renamed from …"), accessible names.
- **Counts stay grey**: `+12 −3`, sizes and "binary" in lists, turn rows and the CLI table are
  muted text, never coloured ("Colour lives in marks"); the CLI colours only patch lines
  (green / magenta, never red or yellow).
- **Changes mode** sits on the sidebar tint like the explorer (28 px rows, 12 px indent, group
  headers 11 px SemiBold uppercase); the diff card is a content card with a 42 px pane header
  (name SemiBold · folder · host · scope muted; Unified | Split, previous / next change, open
  file, revert). Hunk revert controls are ghost icon buttons in the gutter.

## Motion

Only the tracking arc moves (≤ 24 frames/s, the sidebar view alone re-renders), and the quake
window's 200 ms top-down reveal and conceal (spec 021); everything else changes state without
animation. Windows "Animation effects" off stops both (the quake window then appears at once).

## TUI / CLI (spec 005)

The TUI keeps the terminal's own background (so the terminal's blur shows) and maps: text → default
foreground, muted → `#9098B1`/`#555E75` truecolor, status marks as ◆ (red-light) ◔ ✓ (done) × (error)
○ ◌ with the same colours, ANSI output untouched. Shape is mandatory; colour is a second signal.

## Do

- Read the sidebar top-down: red-light first, quiet arcs, fading names.
- Put new status colour only in marks; prove contrast with a test in `glass.rs` before shipping a
  new text colour or surface.
- Keep overlays at 97 % and above chrome.

## Don't

- No second warm colour, no rainbow, no coloured row fills, no glow or neon edges.
- No glass on glass, no translucent popovers, no alpha fade masks.
- No Unicode glyphs or emoji as icons in the UI; marks are drawn, icons come from the gpui-kit set.
