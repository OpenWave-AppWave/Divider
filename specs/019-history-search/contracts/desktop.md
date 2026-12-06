# Contract: Desktop (Obserwatorium, spec 008)

Extends spec 008 `contracts/desktop-ui.md` and `DESIGN.md`; gpui-kit 0.11 components themed as in
spec 008. Module `crates/divider-desktop/src/ui/history.rs` (search overlay, viewer card),
additions in `ui/palette_view.rs`, `ui/pane.rs`, `ui/workspace.rs`, `keys.rs`. No new colour
token: matches use the terminal selection mix (text 22 % into content) plus SemiBold; status uses
existing marks.

## Entry points

| Where | What |
|---|---|
| Palette, Commands group, first item | "Search history…" (keywords: find, grep, transcript) |
| Global key | Ctrl+Shift+H (⌘⇧H on macOS) — added to `keys::WORKSPACE` (test: not a terminal binding, not shadowing the palette or spec 015's Ctrl+Shift+F search in files, which keeps that key; research.md "Implementation notes") |
| Pane header menu | "Search this session's history…" (prefills `filters.source`) |

## Search overlay

Overlay dialog like the palette (raised 97 %, shadow `0 18 36` black 35 % + `0 2 6` black 25 %,
scrim black 28 %, radius 14), 760 px wide, height up to 70 % of the window.

1. **Query** — gpui-kit `Input`, placeholder "Search history on connected hosts…"; search starts
   250 ms after typing stops; under 3 characters the result area shows "Type at least 3
   characters" (muted) and nothing is sent. Changing the query cancels the running search
   (`MultiSearch::cancel`) before starting the next.
2. **Filters** (one row, 12 px): segmented "All · Sessions · Transcripts" (Tab cycles); `Select`
   "Any time / Last 24 hours / Last 7 days / Last 30 days"; toggle "This project" (only when the
   focused pane has a project; sets `filters.project`); when opened from a pane menu, a removable
   chip "In NAME".
3. **Host strip** — one chip per host in the sidebar (connected or not): host label · state text
   from data-model.md "HostSearch" ("12 hits", "searching…", "indexing 42 %", "paused: disk almost
   full", "not connected", "older Divider: no history", error text). Text only — no spinner, no
   colour; a chip in error shows the error × mark. Tooltip / focus text: "History 1.2 GB of 2.0 GB
   · disk free 1.6 GB · kept 30 days · recording" (from `history.state`, fetched once per opening
   per connected host).
4. **Results** — `v_virtual_list`, keyboard-selectable rows, newest first (data-model.md "Result
   list"):
   - Host header (11 px SemiBold uppercase, muted) when more than one host has hits.
   - Source row (two lines, 46 px like a sidebar row): mark — the live session's status mark from
     the roster when `live_session` is set, dashed ring (exited) for ended journals, gpui-kit
     "file-text" icon for transcripts · name (13 px SemiBold, recency colour rule) · project
     (muted) · age (right, muted); line 2: host · agent · "live" / "ended 2h ago" / "transcript"
     / "sub-agent transcript" (muted).
   - Hit rows under their source (Geist Mono 12.5 px): gutter with line number (`1234`) or
     message number + role (`#57 you` / `agent` / `tool`), muted; the text with every range
     highlighted (selection mix + SemiBold); "on screen" hits show "on screen" in the gutter;
     after a source's 20th hit, a muted row "more in this session — open to see all".
   - Footer: "N hits · M hosts" or "N+ hits (limit reached)"; key hint "↑↓ select · ↵ open ·
     Alt ↵ open in viewer · Ctrl ↵ resume · Esc close" (⌘ on macOS).
5. **Empty** — "No matches on N hosts" plus the host strip's states; when every host is
   "not connected" or "older Divider": "No host can search right now" with the reason per host.

Esc closes and cancels. The overlay keeps no state on disk; reopening shows the last query
(in-memory, this app run only) with fresh results.

## Opening a hit

| Hit | Enter | Alt+Enter | Ctrl+Enter |
|---|---|---|---|
| live session, recorded line | open the session (spec 008 "open session"), `history_locate`, scroll so the row is centred, highlight the match (selection mix, cleared by the next key or click in that pane, or after 10 s); `LINE_GONE` or `nearest_row` = None → viewer | viewer | — |
| live session, on screen | open the session | viewer | — |
| ended session | viewer | viewer | "Resume" of the linked transcript when `transcript` has `resume` |
| transcript | viewer | viewer | Resume (when `resume` present; otherwise disabled with tooltip "cannot resume: sub-agent transcript" / "folder no longer exists") |

Resume: `create_session_with` on the hit's host with `command = resume.argv`, `cwd = resume.cwd`;
the new session opens in a pane like any new session; errors appear as a gpui-kit notification
("Could not resume on vps: <message>").

## Viewer card

A dock card (same frame as a terminal card: content tint at the slider opacity, hairlines,
catch-light when focused), tab label "History · NAME".

- **Header** (42 px): mark (as the source row) · name · project · host · "ended 2h ago" /
  "transcript · omp" / "live"; right: buttons "Resume" (primary, transcripts with `resume`),
  "Open session" (live journals), "Forget…" (journals), and a muted position text
  "line 1234 of 5678" / "message 57 of 210".
- **Body**: gpui-kit `Editor`, `readonly(true)`, Geist Mono 13.5 px, soft wrap on, no syntax
  highlighting; content = a window of `history.read` results around the target (1,000 lines or
  messages before and after), extended by 1,000 when the scroll reaches an edge (`more_before`/
  `more_after`). Gaps render as their own muted line (`──── not recorded ────`,
  `──── disk almost full ────`, `──── earlier lines removed (size limit) ────`,
  `──── lines lost ────`). Transcript messages render as a header line `#57 · agent · 14:03`
  followed by the text. The target line is scrolled to the centre with the query's matches
  highlighted; Ctrl+F (⌘F) inside the viewer finds within the loaded text (Editor's own search).
  The card keeps a map from editor rows to journal lines for the position text; copying gives the
  plain text (the gutter is not part of the text).
- Closing the card (Ctrl+Shift+W) discards it; viewer cards are not restored at the next start.

## Recording controls

- Pane header menu: "Record history" check item (checked = `SessionInfo.record`; toggling calls
  `session_record`; disabled with "Recording is turned off on HOST" when `HISTORY_OFF`), and
  "Forget recorded history…".
- Pane header: when `record` is false, a muted "not recording" text after the cwd (text, not
  colour).
- Starting without recording: a "Do not record" checkbox in spec 010's "New session in project…"
  dialog (when that dialog exists), and a palette command "New terminal on this computer (not
  recorded)" next to "New terminal on this computer". Both send `CreateOptions.record = false`.
- Forget confirmation (gpui-kit `Dialog`, overlay glass): title "Forget recorded history?", body
  "Divider deletes everything it recorded from NAME on HOST (1.4 MB). The session keeps running.
  This cannot be undone.", buttons "Forget" (primary) / "Cancel" (default focus).
- Help text (search overlay "?" button tooltip and the viewer's empty state): "History keeps the
  text sessions printed, for 30 days, on each host only. Known key values and common token
  formats are replaced; anything else a program prints is kept as shown. Agent transcripts are
  read where the agents store them and never changed."

## Tests (GPUI headless, spec 008 harness)

Overlay opens from the palette and the key; < 3 characters sends nothing; results from two fake
hosts merge newest first with host headers; host states render for each HostSearch variant;
Enter on a live hit focuses the pane and requests locate; LINE_GONE opens a viewer card; viewer
gap lines and position text; Resume disabled reasons; contrast of the match highlight on every
surface it is drawn on (glass.rs test, worst case).
