---
version: 1
slug: "crates-divider-desktop-src-ui-mod-rs"
primary_target: "crates/divider-desktop/src/ui/mod.rs"
related_targets: ["crates/divider-desktop"]
---

# Surface brief: Divider desktop workspace (main window)

Scope: the desktop app's main window on Windows 11 (primary), macOS, Linux — title bar with space/tab strip, sidebar (hosts → agents with status), dock of live terminal panes, status bar, overlays (palette, menus, dialogs). Mode: Operate. Also governs the TUI palette mapping (DESIGN.md TUI rules) once rebuilt.

Spec 017 additions: the explorer card's Changes mode (since-HEAD list and turn timeline on the sidebar tint) and diff cards (content cards, gpui-kit `Diff`). Diff tints are the only colour in them and come from existing palette values (ANSI green added, error removed); counts and sizes stay muted, signs and gutters carry the meaning, no warm hue (DESIGN.md "Diffs").

Audience and job: developers running many coding agents across servers and this computer; first glance answers "who needs me", then they answer one agent in its terminal. Long sessions, large monitor, dark or light following the OS.

Constraints: GPUI window-level blur only (Acrylic on Windows 11 via local patch, NSVisualEffectView on macOS, opaque fallback); no per-element backdrop blur, 2-stop gradients only, inset/multiple shadows available; terminals need high contrast; 144 Hz budget; standard controls (gpui-kit), no costume. Owner steer: more glass and transparency than v0's "subtle" plan, while text stays crisp. Owner rejects: neon/glowing edges, rainbow at scale, heavy chrome, muddy glass.

## Direction contract

THESIS: A night observatory where instruments track for hours on their own: the window is dark, clear glass and the only warm light marks the agent that needs you. It refuses the category default of a grey shell with a coloured dot per row and a rainbow of states.

OWN-WORLD: Night-sky ink glass (oklch ≈ .17 .025 265) laid thin over Acrylic so the desktop glows through chrome; starlight text (≈ #E8ECF5), dimmed slate secondary. One warm hue, observatory red-light (≈ #FF8A5C), reserved for "needs you"; cool starlight cyan (≈ #9FE3FF) for done, magenta-red (≈ #F0508A) for error, working is colourless. Status by shape: diamond, tracking arc, check, ×, hollow ring. Hairline edges: dark outer line plus a faint inner catch-light; panes are rounded cards floating 8 px apart.

STORY: The owner opens the window and reads the sidebar top-down: red-light diamonds first, then quiet tracking arcs, then fading names. They click the one that needs them, answer in its terminal, and watch it return to tracking. They trust that nothing stopped while they were away.

FIRST VIEWPORT: Own glass title bar (space/tab strip left, window buttons right) over a 292 px sidebar card: jump field (Ctrl K), groups Needs you / Working / Done / Idle with two-line rows (agent + project, host + last message, right-aligned age). Right: the focused terminal card fills the rest, its top edge carrying the catch-light; a bottom status line reads "2 need you · 3 working". Primary action: the blocked row at the top of the sidebar.

FORM: Night observatory, candidate 5 of 7 on the ordered list (assigned by the roll). seed:0b0870720de386ea

SIGNATURE: Brightness is recency: agent names dim with time since their last activity, like stars fading toward dawn; working rows carry a thin tracking arc; the only warm pixels anywhere are red-light marks of agents waiting for the owner.

Raises kept from declined challengers: state by form not hue (emission-line rail); colour quarantined to status marks, never row fills (lexicon plates); exited sessions in greyscale (character catalog); ages right-aligned tight (cassette j-card); rank by weight and case, one UI size (timetable rack).

FINISH: unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance

## Open decisions
- Exact glass opacities per level after the owner's "more glass" steer (to be tuned on real Windows hardware with the opacity slider).
- UI and mono faces (Instrument Sans is on impeccable's default list; replace with a system stack or a deliberate face).
- Light mode ("dawn") palette.
