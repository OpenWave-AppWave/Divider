# Implementation Plan: Desktop UI Redesign — "Obserwatorium"

**Branch**: `008-ui-observatory` | **Date**: 2026-11-30 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/008-ui-observatory/spec.md`, the direction contract
`.impeccable/surfaces/crates-divider-desktop-src-ui-mod-rs.md`, the owner-approved mocks
`.impeccable/mocks/008/{night-main,dawn-main,night-palette}.svg`.

## Summary

The desktop keeps its engine, dock, panes, hosts and benchmark, and gets a new face built in two
layers. **Plain Rust, tested on the Linux host** (no `gui` feature): the night and dawn token sets
(OKLCH-documented hex values from the approved mocks, with secondary text lifted where the
worst-case model demanded it), the glass model (levels per surface, the transparency slider
mapping, a worst-case composite over a white and a black wallpaper behind the system material, and
a per-surface usage table every text token is tested against), a dedicated ANSI-16 palette
(lightness 0.72–0.85, chroma ≤ 0.13 on night; the mirror on dawn), a minimum-contrast safeguard
for terminal cells, the **roster** (sessions of every host grouped Needs you / Working / Done /
Idle, status marks by shape, two-line row text, right-aligned ages, recency dimming inside the
contrast floor, status-line counts, the window-title badge, palette ordering), the 30-session
**demo workspace** fixture, and the small settings file holding the slider value. **GPUI code,
checked with xwin clippy**: the look (`ui/theme.rs`, pushed into gpui-kit through
`Theme::update`), hairline glass cards with an inner catch-light (inset shadow), drawn status
marks (`canvas` + `PathBuilder`), the sidebar view, the title-bar tab strip, the pane card header,
the status line, the command palette (gpui-kit `Command` in a 97 %-opaque dialog), the settings
popover with the slider, the empty state, live host status watchers (spec 003
`subscribe_status` + `list_sessions` on the shared per-host client), and `--demo`.
Fonts change to Geist and Geist Mono (OFL 1.1, bundled).

## Technical Context

**Language/Version**: Rust 1.100.1 stable, edition 2024.

**Primary Dependencies**: existing only — `gpui-kit =0.11.0` (GPUI `gpui-pre 0.3.14` + vendored
Windows patch), `divider-client` (status feed, host list), `serde`/`serde_json` (settings),
`windows-sys` (reduced-motion query; `Win32_UI_WindowsAndMessaging` already enabled). No new
crates: OKLCH ↔ sRGB and WCAG contrast are ~60 lines of arithmetic (research R2).

**Storage**: one JSON file for the slider value: `%APPDATA%\Divider\desktop.json` on Windows,
`$XDG_CONFIG_HOME/divider/desktop.json` (else `~/.config/divider/desktop.json`) elsewhere.

**Testing**: `cargo test -p divider-desktop --no-default-features` on the Linux host: token
OKLCH documentation, worst-case contrast of every (text token, surface) pair at slider 70 %,
85 % and 100 % and in the solid fallback, ANSI lightness/chroma bounds, ANSI vs status-colour
separation, cell minimum-contrast, slider mapping and clamping, roster grouping/sorting/marks,
row text, ages, recency curve monotonic and above the floor, counts and title badge, demo fixture
shape (30 sessions, 4 hosts, every state), settings parse/clamp. GPUI code: `scripts/xwin.sh
clippy -p divider-desktop -- -D warnings`. Visual verification: approved mocks before code, owner
captures of `--demo` on Windows after (quickstart), impeccable finish review by the integrator.

**Target Platform**: Windows 11 (primary, Acrylic), macOS and Linux builds compile the same code
(opaque fallback where glass is unavailable).

**Project Type**: desktop crate inside the Rust workspace; no protocol change.

**Performance Goals**: spec 001 frame budget gates unchanged (SC-005). The sidebar animates only
working marks, at ≤ 24 frames/s, and only re-renders the sidebar view; reduced motion stops it.
The cell contrast safeguard skips default-coloured runs (the common case).

**Constraints**: GPUI window-level blur only; 2-stop gradients; no per-element blur; no headless
rendering on the dev server; theme edits through `Theme::update`; status colours never used for
row fills; ellipsis truncation, no alpha fade masks.

**Scale/Scope**: up to ~100 sessions across a handful of hosts; 30 in the demo.

## Constitution Check

*GATE: passed before Phase 0, re-checked after Phase 1.*

| Principle | How this plan complies |
|---|---|
| I. Server owns the workspace | Status and session lists come from each host's `dividerd` (spec 003); the desktop only views them. Opening a row attaches to the existing session; closing a pane detaches. |
| II. One protocol, many clients | Uses the existing `session.list` and `status.subscribe` through `divider-client`; no new RPC, no side channel. |
| III. Smallest complete change | No new dependency; gpui-kit `Command`, `Slider`, `Dialog`, `TitleBar`, dock reused; one roster module drives sidebar, tabs, palette, status line and badge; settings file holds one value. |
| IV. Agent-agnostic | Agent names and states come from the daemon's status (OSC 7501 / hooks / screen), not from per-agent desktop code. |
| V. Test what can break | Every colour, contrast, grouping, ordering, dimming, fixture and settings rule is plain Rust with unit tests; UI glue is compiled by clippy and verified by owner captures (the dev server cannot render GPUI; owner declined headless packages — spec Clarifications). |
| VI. Lightweight | One window blur; tinted layers; sidebar animation throttled and confined to its view; no offscreen rendering; full output still streamed only for open panes. |
| VII. Every machine is a host | Platform specifics (glass availability, reduced motion, settings path) stay in `ui/platform.rs` and `settings.rs`. |

Principle V names "GPUI headless integration tests" for UI. The dev server cannot run GPUI's Linux
backend (missing system libraries, owner declined installing them), so GPUI-level tests are
replaced by host-testable logic + owner captures; recorded in Complexity Tracking.

## Project Structure

### Documentation (this feature)

```text
specs/008-ui-observatory/
├── spec.md
├── plan.md              # this file
├── research.md          # R1–R12, decisions taken during implementation
├── data-model.md        # tokens, glass levels, roster, status marks, demo workspace, settings
├── quickstart.md        # host checks, owner's capture procedure in --demo
├── contracts/
│   └── desktop-ui.md    # CLI (--demo), keys, demo toggles, settings file, title badge, layout
└── tasks.md
```

### Source Code (repository root)

```text
crates/divider-desktop/
├── assets/fonts/                # Geist Regular/Medium/SemiBold, Geist Mono R/B/I/BI, LICENSE-Geist.txt
└── src/
    ├── palette.rs               # night/dawn tokens, OKLCH, contrast, ANSI-16, cell safeguard
    ├── glass.rs                 # glass levels, slider mapping, worst-case composites, usage table
    ├── roster.rs                # sessions → groups, marks, row text, ages, recency, counts, badge
    ├── demo.rs                  # 30-session demo workspace and canned terminal screens
    ├── settings.rs              # desktop.json (terminal opacity)
    ├── cli.rs                   # + --demo
    ├── remote.rs                # + session id slot, host status watcher
    ├── terminal/colors.rs       # cell minimum-contrast safeguard
    └── ui/
        ├── mod.rs               # fonts, window, demo/live start
        ├── theme.rs             # Look: GPUI colours, cards, gpui-kit theme via Theme::update
        ├── marks.rs             # drawn status marks
        ├── sidebar.rs           # sidebar view (jump field, groups, rows, animation timer)
        ├── palette_view.rs      # command palette dialog
        ├── workspace.rs         # title-bar tabs, layout, status line, empty state, actions, watchers
        ├── pane.rs              # pane card header, no dock title
        ├── platform.rs          # + reduced motion
        └── prompt.rs            # unchanged
DESIGN.md                        # rewritten from the built world
```

**Structure Decision**: logic goes into new plain modules beside the existing `palette.rs`, so the
Linux host tests all of it; GPUI files only map those results to elements.

## Complexity Tracking

| Violation | Why Needed | Simpler Alternative Rejected Because |
|-----------|------------|-------------------------------------|
| Principle V: no GPUI headless tests for the new views | GPUI's Linux backend cannot build on the dev server and the owner declined system packages (spec Clarifications Q4) | Installing the packages is refused; instead all decision logic is host-tested and the views are verified from owner captures of `--demo` |
