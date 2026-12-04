# Contract: desktop and TUI usage surfaces

Look: DESIGN.md and the direction contract (`.impeccable/surfaces/crates-divider-desktop-src-ui-mod-rs.md`);
reasoning: research R13. Data: `divider_client::UsageBoard` (contracts/client-api.md). No alerts,
no colour thresholds (FR-018): usage uses only the text, muted and faint tokens.

## Desktop

### Subscription

The desktop opens every host watch's status feed with `StatusOptions { usage: true }` (local,
pinned and recent hosts per spec 011 `contracts/hosts.md` "Startup policy", plus any host the owner
opens). Usage events feed one `UsageBoard` owned by the roster model; `status.removed` calls
`remove_session`. Offline/reconnecting hosts keep their records (shown with their age).

### Limits block (sidebar)

- Position: bottom of the sidebar card, below the scrolling session list, separated by a 1 px
  hairline (sidebar edge colour); padding 8 px horizontal, 4 px vertical rhythm. Hidden when no
  merged account has a window and no session row shows a `*` amount.
- One line per merged account, 30 px high, at most 3 visible (more → the block scrolls with the
  wheel; it never grows past 3 lines). Order: provider (anthropic, openai, others), then label.
- Line content, left to right: label (12 px SemiBold, text; e.g. "Claude Max 20x"), then for each
  shown window (shortest unscoped window, then the weekly unscoped window if different; at most 2):
  window label (12 px, muted) · percent (12 px, text, tabular) · meter 24 × 3 px, radius 1.5
  (track: faint at 40 %; fill: text, width = used share) · reset (`↻ 1h14`, `↻ Thu`; 12 px muted).
  A passed reset: `5h reset` (muted), no meter. Stale reading: the line ends with `· 12m ago`
  (muted). Truncation: drop resets first, then the second window; label ellipsis last.
- Tooltip (gpui-kit tooltip, overlay glass): full label with plan and account name; one line per
  window including scoped ones: `5h · 62 % used · resets 14:32 (in 1h14m) · from Claude Code status
  line on vps · 2 min ago`; footer `Readings come from the agents; usage elsewhere (claude.ai,
  other computers) appears after the next request.`
- Legend: when any session row shows a `*` amount, the block ends with one 20 px muted 12 px line
  `* ≈$ at API list price, not a bill` (shown alone when there are no account lines).
- Interaction: none beyond the tooltip (counter only). Keyboard: the block is not focusable; the
  same data is in the palette command "Show usage" (below).

### Session row

- Agent session rows (agent `claude`, `codex`, `omp`, `gemini`) with a `SessionUsage`: line 2
  becomes `host · message` (left, truncates first) and `41k · ≈$1.20*` (right, 12 px muted,
  tabular, no truncation). `*` = billing `subscription` or `unknown` (API-price estimate, see the
  legend); no `*` for `api`; `41k · no price` without a price. Needs-you rows: unchanged (no usage
  text).
- Tooltip on the usage text: `Input 812 · Output 40.2k · Cache write 51.0k · Cache read 320.1k`,
  `Model claude-opus-5-5`, then `≈$3.10 — Claude Code's estimate at API list price; not a bill on a
  subscription` (agent cost, subscription/unknown), `≈$0.41 — estimated from the price table
  (as of 2026-12-01) at API list price` (table), `≈$… — estimate` (API billing), or
  `No price known for model X` (cost source none).

### Palette

Command "Show usage" opens a read-only overlay (97 % glass, 600 px) with the `divider usage` table
content for all merged accounts (with the host of each reading) and the open sessions; Esc closes.

### Accessibility

Every number is text (screen readers read `Claude Max 20x, 5 hours 62 percent, resets in 1 hour
14 minutes`); the meter is decorative. Contrast: text/muted on the sidebar surface — existing
`glass.rs` tests; a new test covers the meter fill (text) ≥ 3:1 against the sidebar worst case.

## TUI

### Subscription

`divider tui` opens its status feed with `usage: true` when the daemon offers `usage`; one host, so
the board holds one host.

### Sidebar footer

- When the sidebar is shown and accounts have windows: the last rows inside the sidebar box, above
  its bottom border, one row per account (at most 3), preceded by a faint `─` separator row.
- Row: `<short label> <win> <pct>% ↻<reset> · <win> <pct>%` — e.g.
  `claude 5h 62% ↻1h14m · wk 81%`; short label = provider short name (`claude`, `codex`, the omp
  provider id), followed by the plan only when two accounts share the short name. Muted text with the
  percentages in the default foreground; `reset` for a passed reset; ` (12m)` suffix when stale.
  Truncated from the right at the sidebar width (30 columns): reset of the second window never
  shown, then the second window dropped.
- Cost legend row when any shown cost is an API-price estimate: `* ≈$ at API price` (muted).

### Pane title

Agent sessions with usage: the title gets ` · 41k ≈$1.20*` after the status phrase (`*` = API-price
estimate, see legend; no `*` for API billing; `no price` when none). Dropped first when the title is
too long.

### Tests

`insta` snapshots: footer with 1 and 3 accounts, reset and stale variants, narrow sidebar, pane
title with and without the asterisk.
