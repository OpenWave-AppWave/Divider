# Feature Specification: Desktop UI Redesign — "Obserwatorium"

**Feature Branch**: `008-ui-observatory`

**Created**: 2026-11-30

**Status**: Draft

**Input**: User description: "Plan and build a stunning UI with a unique colour scheme and a glass effect. The owner chose the 'Obserwatorium' (night observatory) direction with more glass and transparency. Rebuild the desktop window in that direction, with a way to actually see every render before it reaches the owner."

## Context

The first desktop build was functional but the owner found it ugly; nobody had seen it render before
it shipped, because the dev server cannot show a GPUI window. This spec rebuilds the desktop's look
in the chosen direction and adds a visual verification loop so every change is seen and reviewed
before delivery. The direction contract (thesis, world, first viewport, signature) lives in
`.impeccable/surfaces/crates-divider-desktop-src-ui-mod-rs.md`; product truth in `PRODUCT.md`;
research in `docs/research-ui.md`; owner decisions in `docs/decisions.md` round 8.

## Clarifications

### Session 2026-11-30

- Q: Which fonts for UI and terminal? → A: Geist for the UI and Geist Mono for terminals and code, bundled.
- Q: How does the light ("dawn") variant look? → A: Cool, milky dawn glass (pale blue-grey), navy text, the same warm red-light signal darkened for contrast.
- Q: Default transparency and slider range? → A: Clear glass by default — chrome and sidebar about 30% tint so the desktop shows through clearly, terminal layer 85%; slider range 70–100% for the terminal layer.
- Q: May the dev server get system packages for headless rendering? → A: No. The owner verifies on Windows; before code, every key screen is reviewed as a mock (SVG) and approved, and the app gets a demo workspace mode that puts the window into each key state for quick screenshots.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Who needs me, at a glance (Priority: P1)

The owner opens Divider and the sidebar answers "who needs me" before anything else: agents waiting
for a decision are at the top with the warm red-light mark and their question; working agents are
quiet with a tracking arc; done agents carry a cool check until seen; idle names fade with time;
exited and failed sessions are clearly distinct. Clicking a row opens that agent's terminal.

**Why this priority**: This is the product's first promise and the heart of the direction.

**Independent Test**: With 30 sessions across three hosts (2 blocked, 1 done, 1 error, the rest
working or idle), a first-time viewer names the two agents that need attention within 3 seconds and
none of the screen reads as a rainbow.

**Acceptance Scenarios**:

1. **Given** sessions in every state, **When** the window opens, **Then** the sidebar groups them as Needs you, Working, Done, Idle, each state recognisable by its shape as well as its colour.
2. **Given** a blocked agent, **When** it is shown, **Then** its row carries the only warm colour on screen and its question as the second line; the window title/taskbar badge shows the count.
3. **Given** agents idle for different times, **When** shown, **Then** their names dim progressively with time since last activity.
4. **Given** a done agent, **When** its terminal is viewed, **Then** the done mark fades to idle.

---

### User Story 2 - Clear glass that stays readable (Priority: P1)

The window is visibly glass — the desktop glows through the title bar, sidebar and gaps between
panes — while terminal and editor text stays crisp. The owner can tune transparency, and the window
falls back to a solid look when glass is unavailable.

**Why this priority**: The owner explicitly asked for more glass and transparency; muddy or
unreadable glass is the top failure to avoid.

**Independent Test**: Over a busy, bright wallpaper and over a dark one, in dark and light mode,
every text passes the contrast floor and the glass is visibly present; toggling Windows transparency
effects off gives a clean solid window.

**Acceptance Scenarios**:

1. **Given** Windows 11 with transparency on, **When** the window shows, **Then** the desktop is visible and blurred behind chrome, sidebar and pane gaps; terminal text sits on a near-opaque layer.
2. **Given** the transparency setting in Divider, **When** the owner moves it, **Then** chrome and content opacity change live within safe bounds that keep text above the contrast floor.
3. **Given** transparency effects off, battery saver or remote desktop, **When** the window shows, **Then** it renders solid with the same layout and colours.
4. **Given** overlays (command palette, menus, dialogs), **When** opened, **Then** they are thicker than the chrome beneath them and fully readable.

---

### User Story 3 - A calm, precise shell (Priority: P1)

The whole window — title bar with space/tab strip, sidebar, pane cards, status line, buttons, inputs,
menus — reads as one quiet, precise product at the craft level of the owner's references (Tern, the
herdr app): thin edges, consistent spacing, one UI type size family with rank by weight, standard
controls, no heavy chrome.

**Why this priority**: The owner's verdict on v0 was about overall quality, not one widget.

**Independent Test**: A side-by-side review of screenshots against the direction contract and the
references by the impeccable finish reviewer passes with no material findings.

**Acceptance Scenarios**:

1. **Given** any screen, **When** reviewed, **Then** spacing follows one rhythm, edges are hairlines with a catch-light, and controls are standard ones in all their states (hover, focus, active, disabled).
2. **Given** keyboard use, **When** focus moves, **Then** a visible focus ring always shows where focus is.
3. **Given** dark and light OS mode, **When** switched, **Then** the window follows live in both a night and a "dawn" variant of the direction.

---

### User Story 4 - Every render seen before delivery (Priority: P2)

Before code, each key screen is drawn as a mock from the direction contract and approved by the
owner. The app offers a demo workspace mode that fills the window with realistic sessions in every
state, so the owner can screenshot the real build on Windows in each key state in a minute and send
the captures back for review.

**Why this priority**: The process gap that let v0 ship unseen must close; the dev server cannot
render the window (owner declined system packages), so verification moves to approved mocks plus
fast captures on the owner's machine.

**Independent Test**: `divider-desktop.exe --demo` opens a workspace with 30 sessions in all states
across three hosts; switching dark/light, glass/solid, empty state and overlay takes one action each.

**Acceptance Scenarios**:

1. **Given** the mocks for the key screens, **When** the owner approves them, **Then** the build implements them and differences are listed in the review.
2. **Given** `--demo`, **When** the app starts, **Then** it shows the realistic demo workspace without any host connection, and each key state is reachable in one action.

---

### Edge Cases

- 50+ sessions: sidebar scrolls; Needs you stays pinned at the top.
- Very long agent questions or project names: truncated with ellipsis, never alpha fade masks; full text on hover.
- Agent output that paints explicit background colours in the terminal: stays readable on glass (minimum contrast applied to terminal cells).
- ANSI colours used by programs never collide with status meaning (status colours are UI-only).
- Wallpaper is pure white or pure black: glass still reads and text stays above the floor.
- Reduced motion: tracking arc static, no fades.
- Colour-blind owners: every state is distinguishable by shape.
- No hosts connected: an empty state that teaches how to add a host or open a local session.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: The desktop MUST implement the "Obserwatorium" direction contract: night-ink glass, starlight text, one warm red-light hue reserved for "needs you", cool done, distinct error, colourless working, status by shape, brightness-as-recency.
- **FR-002**: The sidebar MUST group sessions by state (Needs you, Working, Done, Idle) across hosts, with two-line rows (agent + project; host + last message), right-aligned age, and status marks that differ in shape.
- **FR-003**: The window MUST use the platform glass material with visibly more transparency than v0: chrome and sidebar about 30% tint by default so the desktop shows through clearly, terminal and editor layers 85%; text layers stay above the contrast floor; overlays MUST be thicker than chrome.
- **FR-004**: The owner MUST be able to adjust the terminal layer's opacity in settings (70–100%), live, with chrome following proportionally within bounds that keep text readable; a solid fallback MUST apply automatically when glass is unavailable.
- **FR-005**: The title bar, tabs, sidebar, pane cards, status line, buttons, inputs, menus, dialogs and command palette MUST share one component language with all interactive states, following gpui-kit's guides.
- **FR-006**: Dark ("night") and light ("dawn") variants MUST follow the OS setting live.
- **FR-007**: Terminal colours MUST be a dedicated ANSI palette tuned for glass, separate from status colours, with a minimum-contrast safeguard for cells.
- **FR-008**: UI text MUST use Geist and terminals/code MUST use Geist Mono, both bundled with their licences.
- **FR-009**: Key screens MUST be mocked from the direction contract and approved before implementation, and the app MUST provide a demo workspace mode (`--demo`) that reaches every key state for screenshots on the owner's machine.
- **FR-010**: `DESIGN.md` MUST be rewritten from the finished build (tokens, components, rules), replacing the v0 document.
- **FR-011**: The taskbar/window badge MUST show the number of sessions that need the owner.

### Key Entities

- **Theme**: night and dawn token sets (colours, glass levels, edges, radii, spacing, type).
- **Status mark**: per state shape + colour + motion.
- **Capture set**: named screenshots of key states, kept per change.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: In a 30-session screen, 4 of 5 viewers identify the agents needing attention within 3 seconds.
- **SC-002**: All text meets WCAG AA (4.5:1 body, 3:1 large) against the worst-case composite (glass over white and over black wallpaper) at default and at maximum transparency.
- **SC-003**: The impeccable finish review returns "ship" against the direction contract.
- **SC-004**: The owner rates the new build as matching or exceeding his references (Tern, herdr app).
- **SC-005**: Frame budget unchanged: spec 001 gates still pass with the new look.
- **SC-006**: In demo mode, all key states can be captured on Windows in under 2 minutes.

## Assumptions

- Applies after spec 006 merges (it touches the same desktop crate); the TUI adopts the same palette in spec 005.
- The dev server does not render the window (owner declined system packages); verification relies on approved mocks, demo-mode captures from the owner's Windows machine, and the impeccable finish review on those captures.
- Desktop functionality stays as it is (dock, panes, remote/local hosts, benchmark); this spec changes look and the sidebar's information design, not features.
- Fonts decided: Geist and Geist Mono (SIL OFL), replacing Instrument Sans and Monaspace Neon from v0.
