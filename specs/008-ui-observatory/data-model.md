# Data Model: Desktop UI Redesign — "Obserwatorium"

All types below except the GPUI look live in plain modules (no `gui` feature) and are unit-tested.

## Mode (`palette::Mode`)

`Dark` ("night") | `Light` ("dawn"). Follows the OS (`WindowAppearance`) unless the demo
overrides it (F2).

## Tokens (`palette::Tokens`)

Per mode, sRGB values documented in OKLCH (research R1):

| Field | Night | Dawn | Use |
|---|---|---|---|
| `ink` | `#0d1324` | `#e9eef6` | chrome tint (title bar, sidebar) |
| `content` | `#0f1526` | `#f4f7fb` | terminal/content card tint, terminal background |
| `raised` | `#1a2236` | `#ffffff` | tab chip, in-pane cards, overlays |
| `text` | `#e8ecf5` | `#141a2c` | primary text, focus ring, tracking arc |
| `muted` | `#9098b1` | `#555e75` | secondary text, idle ring |
| `faint` | `#6e7792` | `#727a91` | non-text only: exited ring, hairline dividers |
| `red_light` | `#ff8a5c` | `#a13a20` | needs you — the only warm colour |
| `done` | `#9fe3ff` | `#0e7490` | done mark |
| `error` | `#f0508a` | `#be185d` | error mark |
| `terminal_fg` | `#c9d1e3` | `#1f2740` | terminal default foreground |
| `edge_outer` | black 45 % | `#0d1324` 12 % | outer hairline |
| `edge_inner` | white 8 % | white 70 % | inner catch-light (inset) |
| `catch_light` | white 35 % | white 90 % | top edge gradient of the content card |

Validation: every text token passes 4.5:1 on each surface it is used on (usage table, `glass.rs`)
in the worst case; marks and non-text ≥ 3:1.

## Glass (`glass::Glass`)

- `terminal_opacity: f32` ∈ [0.70, 1.00], default 0.85 (from settings).
- `solid: bool` — opaque fallback (no blur, `--opaque`, F3 in demo).
- Levels: `title = 0.18·k`, `sidebar = 0.30·k`, `content = t`, `chip = 0.55·k`,
  `raised = min(1, 0.92·k)`, `overlay = 0.97`, with `k = t / 0.85`; all 1.0 when solid.
- `Surface` = `Title | Sidebar | Content | Raised | Overlay`; `worst_backdrops(mode, surface)`
  returns the composites over white and black (system material model, research R3).

## Session row (`roster::Row`)

| Field | Type | Source |
|---|---|---|
| `key` | `RowKey::Session { host, id }` or `RowKey::Pane(u64)` | daemon session / local pane |
| `host` | `String` (address) | watcher |
| `host_label` | `String` | `host_label(host)` |
| `agent` | `String` | `status.agent`, else session name, else command basename, else `shell` |
| `project` | `String` | basename of `cwd` (`~` for home) |
| `cwd` | `String` | session |
| `state` | `AgentState` | `status.state` |
| `seen` | `bool` | `status.seen` |
| `message` | `Option<String>` | `status.message` |
| `progress` | `Option<u8>` | `status.progress` |
| `exited` | `Option<Option<u32>>` | session state + exit code |
| `changed_ms` | `u64` | max(`status.changed_ms`, `last_activity_ms`) |
| `note` | `Option<&'static str>` | "not persistent" / "replay" for local panes |

Derived: `group()`, `mark()`, `second_line()`, `age(now)`, `recency(now)`.

### Group

`NeedsYou` (blocked) → `Working` → `Done` (done ∧ ¬seen) → `Idle` (everything else). Rows sort by
`changed_ms` descending; inside Idle exited rows come last.

### Status mark (`roster::Mark`)

| State | Mark | Colour | Motion |
|---|---|---|---|
| blocked | `Diamond` (filled) | red-light | none |
| working | `Arc` (faint ring + 90° arc) | text | sweep 2.4 s, static when reduced motion |
| done, unseen | `Check` on 16 % disc | done | none |
| error | `Cross` | error | none |
| idle / unknown / seen done | `Ring` | muted 62 % | none |
| exited | `DashedRing` | faint | none |

### Roster (`roster::Roster`)

Rows by key; `apply_sessions(host, Vec<SessionInfo>)`, `apply_status(host, StatusEvent)`,
`remove_host(host)`, `set_panes(Vec<PaneRow>)`; readers `groups() → [(Group, Vec<&Row>)]`,
`counts() → Counts { needs_you, working, done, idle, sessions, hosts }`, `title() → String`,
`palette_order() → Vec<&Row>`, `mark_seen(key)` (demo).

## Recency (`roster::recency`)

`w(age) = clamp(1 − ln(age / 5 min) / ln(24 h / 5 min), 0, 1)`; `w = 1` for age ≤ 5 min; exited → 0.
Name colour = OKLCH lerp(floor, text, w). Floor: dimmest colour on the text→muted line that keeps
4.5:1 on the sidebar worst case at slider 70 %.

## Demo workspace (`demo`)

30 `Row`s: This computer (8), vps (10), build-box (7), Ubuntu (WSL) (5); states 2 blocked, 9
working, 1 done (unseen), 1 error, 1 exited, 16 idle; ages from "now" to "1d". Each row maps to a
canned screen (`demo::screen(row) → Vec<u8>` ANSI) chosen by state.

## Settings (`settings::Settings`)

`{ "terminal_opacity": 85 }` (percent, integer). Read: missing/invalid file → default 85; value
clamped to 70–100. Write: on slider release, creating the directory.

## Look (GPUI, `ui::theme::Look`)

`mode`, `glass: Glass`, `tokens` as `Hsla`, helpers `title()`, `sidebar()`, `content()`, `chip()`,
`raised()`, `overlay()`, `card(level)` (fill + outer hairline + inset catch-light + radius 12),
`overlay_shadow()`. Installed as a GPUI global and pushed into gpui-kit with `Theme::update`.
