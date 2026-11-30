# Research: Desktop UI Redesign — "Obserwatorium"

Inputs: `docs/research-ui.md` (glass, colour, GPUI capabilities, calm status), the direction
contract, the approved mocks (token values visible in the SVG), spec Clarifications. Each entry:
Decision / Rationale / Alternatives.

## R1 — Tokens come from the approved mocks, documented in OKLCH

**Decision**: the night and dawn token sets use the mock hex values (ink, content, raised, text,
red-light, done, error, edges); each is documented with its OKLCH coordinates and a test checks the
documentation (ΔL, ΔC ≤ 0.01). Four values move where the worst-case model (R3) demanded it, keeping
hue and chroma: night muted `#8d95ab` → `#9098b1` (L .671 → .680), night faint `#5f6780` →
`#6e7792` (non-text only), dawn muted `#5b6479` → `#555e75`, dawn faint `#8a93a8` → `#727a91`
(non-text only), dawn red-light `#c2410c` → `#a13a20` (needs-you text on 18 % glass must pass 4.5:1;
the darker step pulls the hue from 38° to ~35° at the sRGB gamut edge).

**Rationale**: the owner approved the mocks; the contract asks for OKLCH-derived tokens. Lifting
only what fails keeps the approved look and makes SC-002 hold.

**Alternatives**: deriving every value from three LCH inputs (Linear style) — would drift from the
approved pixels.

## R2 — No colour crate

**Decision**: OKLab/OKLCH ↔ sRGB (Björn Ottosson's matrices), WCAG 2 luminance/contrast, alpha
compositing and lightness search live in `palette.rs`/`glass.rs` (~100 lines, tested).

**Rationale**: Principle III; `palette` or `colorgrad` would add a dependency for four functions.

## R3 — Worst-case composite model for translucent text surfaces

**Decision**: a text surface's worst case is its tint at its opacity over the *system material*
over a pure white and a pure black wallpaper. The system material is modelled with Fluent's Acrylic
defaults: night `#2C2C2C` at luminosity opacity 0.96, dawn `#FCFCFC` at 0.85 (research-ui §1, values
recalled from WinUI, not re-checked — **to be confirmed on the owner's captures**). In the solid
fallback the surface is opaque. Tests check every (text token, surface) pair the build uses, at
slider 70 %, 85 % (default) and 100 %, plus solid: body text ≥ 4.5:1, status marks and non-text
graphics ≥ 3:1 (WCAG 1.4.11).

**Rationale**: SC-002 names the composite over white and black; GPUI's `Blurred` is the system
Acrylic (`DWMSBT_TRANSIENTWINDOW`, vendor patch), whose own luminosity layer sits between the
wallpaper and our tint.

**Alternatives**: raw wallpaper behind our tint (no material) — then 30 % chrome over white cannot
carry light text at all, which contradicts the owner-approved look and how Acrylic actually
composites; APCA — kept as a later refinement, WCAG 2 is what SC-002 names.

## R4 — Glass levels and the slider

**Decision**: levels at the default (terminal 85 %): title bar 18 %, sidebar card 30 %, terminal /
content card 85 %, raised (tab chip 55 %, in-pane cards 92 %), overlays 97 %. The slider sets the
terminal level t ∈ [0.70, 1.00]; chrome levels scale proportionally (`level × t / 0.85`), overlays
stay at 97 %. Window gaps carry no tint (the desktop glows through). Solid fallback: every level
1.0, the window background opaque.

**Rationale**: the mocks' values; "chrome proportional" in the spec; overlays thicker than chrome
(research-ui §1).

## R5 — Dedicated ANSI-16 palette

**Decision**: night: normal colours at OKLCH L 0.76 / C 0.115, bright at L 0.83 / C 0.095, hues red
20°, yellow 95°, green 150°, cyan 205°, blue 255°, magenta 320° (dawn: red 5°, cyan 180°, see
decision 1); black `#2f3546`, white `#cdd1df`,
bright black `#848ca2`, bright white = text. Dawn mirrors it: normal L 0.50 / C 0.12, bright L 0.44,
neutrals dark slate. Terminal default foreground is softer than UI text (night `#c9d1e3`, dawn
`#1f2740`, as in the mocks); background = content tint.

**Rationale**: research-ui §3 (L 0.72–0.82, C ≤ 0.13 survives glass); the mock's diff colours sit
in this band; status hues (red-light 42°, done 226°, error 2°) are kept away in OKLab distance
(tested ≥ 0.06).

## R6 — Minimum contrast for terminal cells

**Decision**: when a run's foreground and background (after inverse) fall under 3:1, the
foreground moves toward white or black (whichever reaches 3:1 sooner, binary search on the mix).
Faint and invisible runs are left alone; default-on-default runs skip the check.

**Rationale**: Ghostty's `minimum-contrast` (3 = readable); agents paint explicit backgrounds.

## R7 — Status marks, groups, sorting

**Decision**: marks are drawn (canvas + `PathBuilder`), 13 px box: blocked = filled diamond in
red-light; working = 270° faint ring with a 90° text-coloured tracking arc (sweeps once per 2.4 s);
done = check on a 16 % done disc; error = × in error colour; idle = hollow ring (muted 62 %);
exited = dashed ring (faint). Groups: Needs you (blocked) · Working · Done (done, not seen) · Idle
(idle, unknown, seen done, error, exited — as in the mock). Inside a group: most recent first;
exited last.

**Rationale**: contract (state by shape), mock layout, research-ui §5; no Unicode glyphs as icons
(craft floor).

## R8 — Brightness is recency, inside the contrast floor

**Decision**: a row's name colour is interpolated in OKLCH from text toward a *floor* colour (the
dimmest that keeps 4.5:1 on the sidebar's worst case at 70 %). Weight 1 for ≤ 5 min since the last
change, falling logarithmically to 0 at 24 h; exited rows sit on the floor. Needs-you and done rows
never dim.

**Rationale**: the signature move without breaking SC-002 (the mock's 45 % alpha would fail).

## R9 — Live data: which hosts the sidebar watches

**Decision**: the sidebar watches every host the window has a pane on, plus "This computer" at
start on macOS/Linux (it is opened there anyway). A watcher uses the shared per-host client
(`client_for`): `list_sessions` at start and every 5 s (names, cwd, exits, new sessions) and
`subscribe_status` for live changes. Hosts are not auto-connected from `~/.ssh/config` (that would
fire password/2FA prompts at start). Local non-daemon panes (Windows PowerShell, replays) appear
as Idle rows labelled "not persistent" / "replay".

**Rationale**: spec 003 feed, spec 006 host model; no surprise prompts.

## R10 — Title-bar tabs and the dock

**Decision**: the title-bar strip lists open panes (status mark + agent/project label); the centre
card shows the selected pane as a single-panel dock group, whose own title bar is declined
(`Panel::title_bar → false`) so the pane draws the mock's header. "Show all panes" (palette) lays
every open pane out in a grid through the existing `set_grid` path (without closing terminals);
choosing a tab or row returns to the single view. The benchmark keeps calling `set_grid`.

**Rationale**: the approved mock has one tab strip in the title bar and a single pane card; dock
tabs inside the card would duplicate it.

**Alternatives**: keep every pane as a dock tab (duplicate strips); title-bar tabs as projects
(spaces don't exist yet).

## R11 — Command palette

**Decision**: Ctrl K (Cmd K on macOS) opens gpui-kit `Command` inside a dialog at 97 % raised
glass with a two-layer shadow; groups: Agents (needs-you first, then working, done, idle), Hosts
(connect / new terminal), Commands (new terminal on this computer, hosts…, open replay…, show all
panes, glass opacity…). The binding is global, so it wins over the terminal (readline's Ctrl K
kill-line is lost inside Divider; same trade VS Code makes).

## R12 — Taskbar badge

**Decision**: the window title becomes `(N) Divider — N need you` when N > 0, else `Divider`
(`Window::set_window_title`); the taskbar and Alt-Tab show it.

**Rationale**: simplest robust option; an overlay icon needs `ITaskbarList3` COM plus icon rendering.

## R13 — Fonts

**Decision**: Geist 1.9.2 (Regular, Medium, SemiBold) and Geist Mono 1.9.2 (Regular, Bold, Italic,
Bold Italic), static TTF from the official release, embedded with `include_bytes!`, `LICENSE-Geist.txt`
(OFL 1.1). Polish letters ąćęłńóśźż/ĄĆĘŁŃÓŚŹŻ verified present in all seven files (fontTools cmap);
⎿ ❯ ✓ ◆ are not in Geist Mono — the terminal falls back to Cascadia Mono / Consolas / Segoe UI
Symbol (box drawing is drawn by the renderer). UI 13 px (names, body), 12 px (second lines),
11 px semibold uppercase (group headers); mono 13.5 px.

## R14 — Demo workspace

**Decision**: `--demo` builds the roster from a fixed 30-session fixture across This computer,
vps, build-box and Ubuntu (WSL) — 2 needs you, 9 working, 1 done, 1 error, 1 exited, 16 idle —
ages relative to start, and opens panes fed by canned ANSI screens (a permission prompt, test
output, a diff, a shell). No network. One action each (F-keys, demo only): F2 night/dawn, F3
glass/solid, F4 empty state, Ctrl K palette.

## R15 — Settings persistence

**Decision**: the slider value persists in `desktop.json` (one field, clamped to 70–100 on read;
an unreadable file means the default). Written on slider release.

## R16 — Reduced motion

**Decision**: Windows `SPI_GETCLIENTAREAANIMATION` (Settings → Accessibility → Animation effects);
off → the tracking arc is static. Other platforms: motion on.

## R17 — gpui-kit theme

**Decision**: `Theme::change` for the mode, then one `Theme::update` closure sets background
transparent (the Root surface and dock groups must not paint over the glass), title bar/tab bar
transparent, popover = raised 97 %, list/hover/selection tints from text, ring = text, primary =
text on ink (neutral; no accent hue), Geist / Geist Mono families. Dialogs set their own 97 % fill.

## Decisions taken during implementation

The owner is reachable only through the integrator; these were decided conservatively.

1. **Dawn ANSI hues.** Dawn red moved from 20° to 5° and dawn cyan from 205° to 180°: at dawn
   lightness they sat within ΔE_ok 0.04/0.02 of the darkened red-light and of done, which the
   separation test (≥ 0.06) rejected. Night hues are unchanged.
2. **Glass dialog instead of a popover.** The slider lives in a gpui-kit dialog opened from the
   title-bar gear and from the palette ("Glass opacity…"): one overlay type, keyboard-reachable.
3. **Status line tinted like the title bar (18 %).** On bare glass its text would sit on a
   surface the contrast tests do not cover; with the title tint it is covered.
4. **Closing panes.** With the dock's title bar declined (R10) its tab menu is gone, so the
   active title-bar tab carries a close button; closing detaches and the session keeps running.
5. **Errors stay in Idle** with the × mark, as in the approved mock, not in Needs you.
6. **Only the sidebar animates.** Marks in tabs, the palette, the pane header and the status line
   are static; the sidebar re-renders at 24 frames/s only while it shows working rows.
7. **Demo is offline.** The demo palette leaves out the Hosts group (reading `~/.ssh/config` and
   `wsl.exe -l` is not needed for captures); the F2/F3/F4 bindings exist only with `--demo`; the
   demo never writes `desktop.json`. Host split: This computer 7, vps 12, build-box 7, Ubuntu (WSL) 4.
8. **Benchmark.** `--bench` forces reduced motion and starts no watchers, so the spec 001 gates
   measure the panes plus a static sidebar and header.
9. **Theme background transparent.** gpui-kit's Root surface and dock groups paint
   `theme.background`; it is transparent so the glass shows, and every dialog (palette, hosts,
   glass, SSH prompts) sets its own 97 % fill through `theme::overlay_dialog`.
10. **Group-header tracking.** The mock's 0.7 px letter-spacing is not available in GPUI; headers
    rely on uppercase and SemiBold.
11. **Sidebar width 300 px** as in the approved mock (the contract said 292).
12. **Done → seen.** Remote panes report focus (focused pane of the active window) to the daemon
    through `Attachment::set_focused`, so a viewed done agent fades to idle (US1 AS4). A pane's
    row is matched once its session id is known (after attach); a newly created session's row
    appears with the next list (≤ 5 s).
13. **Solid base.** In the solid fallback the window gaps get the opaque ink so no black shows
    between cards.
