# Research: Divider TUI (spec 005)

Prior art: herdr's TUI (docs/research-m1.md §4: pane rendering from ghostty-vt render state,
input routing, prefix keymap and its UX complaints), tmux (prefix, `prefix prefix`, OSC 52), the
desktop client (spec 001/008: client-side ghostty-vt per pane, Obserwatorium palette). Owner
answers: docs/decisions.md rounds 5–8, ADR-005/013/016, the spec's Clarifications. Builds on
spec 002 (client, attach, resume), 003 (status feed, focus/seen), 004 (CLI conventions), 006
(host addresses).

## R1 — Where the TUI lives

- **Decision**: a module tree `crates/divider-cli/src/tui/`, run by `divider tui`.
- **Rationale**: the TUI must ship inside the single static `divider` binary on servers (ADR-010:
  "binarka `divider` (daemon | proxy | tui | dv-komendy)") and on every client platform; it shares
  the CLI's connector, prompts and error mapping. One consumer does not justify a crate
  (constitution III); the module boundary keeps a later extraction mechanical.
- **Alternatives**: `crates/divider-tui` (ADR-010's eventual layout) — an extra crate, manifest
  and public API for one caller.

## R2 — Rendering live panes

- **Decision**: ratatui 0.30 with the crossterm backend. Each visible pane owns a client-side
  `ghostty_vt::Terminal` (10,000 lines of history, like the daemon), fed by `AttachEvent::Snapshot`
  and `Output` in order. A frame walks `RenderState` rows and cells (herdr's approach) and writes
  them into the ratatui buffer: grapheme text, wide cells (spacer cells left to ratatui's
  wide-symbol skip), bold/italic/faint/underline/strikethrough/inverse/invisible.
  - Colours: *default* fg/bg → `Color::Reset` (nothing painted: the terminal's background and blur
    show through); palette indices stay indices (the host terminal's own ANSI palette — "ANSI
    output untouched"); RGB stays RGB in truecolor, else the nearest xterm-256 index.
  - A pane's rendered cells are cached and rebuilt only when its emulator changed; while the
    program holds synchronized output (mode 2026) the previous cache is shown.
  - Replies the emulator produces (DA, cursor position, colour queries: `Event::PtyWrite`) are sent
    back as input, as the desktop does; the daemon forwards only the most recently active client's
    answer (spec 002/003). Replies are not sent while a snapshot is replayed.
  - The emulator's default colours are the night tokens (terminal fg `#C9D1E3`, content
    `#0F1526`), so colour queries get Divider's answer.
  - A cell whose width per libghostty differs from `unicode-width`'s (emoji presentation, ambiguous
    widths) is drawn as `?` of the expected width, so borders never shift.
- **Rationale**: same engine as daemon and desktop (FR-003, SC-006); ratatui's diffing keeps output
  minimal; the cache keeps idle panes free.
- **Alternatives**: `tui-term`/`vt100` (a second emulator, rejected in research-m1 §4); drawing the
  daemon's snapshot text (no live updates).

## R3 — Input routing

- **Decision**: one reader thread calls `crossterm::event::read` and forwards events. Keys are
  re-encoded by `ghostty_vt::key::Encoder::set_options_from_terminal(pane)` from crossterm's
  `KeyEvent` (key code, modifiers, text, press/repeat/release), so a program gets legacy bytes,
  application cursor keys, modifyOtherKeys or kitty sequences exactly as it requested. When the
  host terminal supports the kitty keyboard protocol, the TUI asks for *disambiguate + event types
  + alternate keys* (and pops them on exit); without it crossterm's legacy parsing is used.
  Releases are handed to the encoder, which emits them only under kitty "report events".
  Paste arrives as one event (the TUI enables bracketed paste on the host terminal) and is encoded
  with `ghostty_vt::paste::encode`, bracketed only when the pane enabled mode 2004.
  Mouse: when the pane's program tracks the mouse (`is_mouse_tracking`) the event is encoded by
  `ghostty_vt::mouse::Encoder` with pane-relative cell coordinates (cell size 1×1); otherwise the
  TUI handles it (focus, scroll history, select, drag dividers).
- **Rationale**: the encoders already own every mode rule (herdr does the same).
- **Alternatives**: forwarding raw stdin bytes (impossible to route clicks, prefix and resize
  correctly; wrong for kitty-mode panes when the host terminal differs).

## R4 — Prefix, key map, hint bar

- **Decision**: prefix `Ctrl+B` by default, configurable with `prefix = "ctrl+a"` in `tui.toml` or
  `--prefix`. After the prefix one key selects an action; the prefix pressed twice sends it to the
  pane; `Esc` cancels; no timeout. Bindings follow tmux/herdr where they agree:
  `c` new tab, `C` new tab running a command, `v`/`%` split right, `-`/`"` split down,
  `h j k l`/arrows move focus, `o` next pane, `z` zoom, `x` close pane (detach), `H J K L` resize,
  `n`/`p`/`1`–`9` tabs, `(`/`)` spaces, `r` rename space, `g` goto picker, `i` inbox, `b` sidebar,
  `[` scroll/copy mode, `?` key map, `q`/`d` quit (detach everything).
  One bindings table feeds the dispatcher, the hint bar and the `?` overlay, so they cannot drift.
  The hint bar (bottom row) shows, per mode, the prefix and the most useful next keys; items are
  clickable; when space runs out items are dropped from the end but "quit" is always kept.
- **Rationale**: herdr's top complaint (could not find how to leave, prefix keys unknown — research
  m1 §4) is addressed by an always-visible, clickable hint bar and tmux-familiar keys.
- **Alternatives**: prefix-free `Ctrl+Alt` chords (collide with programs; optional in herdr).

## R5 — Layout persistence per host

- **Decision**: two additive methods: `layout.get {key}` → `{layout: <json>|null}` and
  `layout.set {key, layout}`. The daemon stores the value opaquely in
  `~/.divider/state/layout-<key>.json` (dir 0700, file 0600, write-then-rename), validates the key
  (`[a-z0-9_-]{1,32}`) and the size (≤ 256 KiB serialized). The TUI uses key `tui` with its own
  schema (`version: 1`). Panes refer to sessions by `(id, created_ms)`, so a pane never reattaches
  to a different session that reused an id after a daemon restart; panes whose session is gone are
  pruned on restore. Saved 500 ms after the last change and on quit. Last writer wins when two
  TUIs share a host.
- **Compatibility**: protocol stays 1; an older daemon answers `METHOD_NOT_FOUND`, and the TUI then
  runs without persistence (the client always installs the matching daemon, so this only happens
  with `--host-binaries` mismatches).
- **Rationale**: FR-010 ("from any machine") requires host-side storage; an opaque blob keeps the
  daemon free of TUI concepts and lets the desktop use another key later.
- **Alternatives**: client-side file (not from another machine); daemon-modelled layout (couples
  the daemon to one client's UI).

## R6 — Spaces per project

- **Decision**: `SessionInfo.project` (additive, string, omitted when empty): the nearest ancestor
  of the session's start directory (its `cwd`, or `$HOME`) that contains `.git` (directory or file,
  so worktrees count), else that directory. Computed by the daemon at spawn. The TUI groups
  sessions by `project` (fallback `cwd`); the space's display name is the last path component
  (`~` for the home directory), renamable (stored in the layout). Spaces appear in layout order,
  new ones after, in order of first session. A space's rolled-up mark is its most urgent session's
  (blocked > error > done-unseen > working > idle > exited). A new tab in a space starts its shell
  in the space's directory.
- **Rationale**: constitution I — the client must not read its own filesystem for host paths;
  start directory is what the session was opened for (FR-002).
- **Alternatives**: following the live cwd (OSC 7) — spaces would reshuffle as shells `cd`.

## R7 — Only visible panes stream

- **Decision**: after every layout or size change the App reconciles attachments with the set of
  panes drawn (active tab; with zoom or the small-screen collapse, only the focused pane). Newly
  visible panes attach (snapshot), hidden ones detach. The sidebar gets status for all sessions
  from `status.subscribe`; names, cwd, exit and new sessions come from `session.list`, refreshed
  every 2 s and immediately when an unknown session id appears.
- **Rationale**: FR-004 / constitution VI; the status feed carries no create or rename events.
- **Alternatives**: keeping hidden tabs attached (streams everything); a daemon event for session
  creation (a protocol change for a 2 s improvement in the sidebar's names).

## R8 — Focus counts as viewing

- **Decision**: the focused visible pane's attachment is `set_focused(true)`, every other one
  `false`; when the host terminal reports focus lost (focus reporting is enabled) all are `false`
  until focus returns.
- **Rationale**: FR-006, same rule as the desktop ("focused pane of a visible window").

## R9 — Small screens

- **Decision**: below 100 columns the sidebar is hidden (prefix `b` or a click on `≡` in the tab
  bar shows it over the panes), the active tab shows only its focused pane (prefix `o`/arrows or a
  click on the `n/m` chip switch), and an inbox chip (`◆ n` / `✓ n`) in the tab bar opens the inbox
  with one click (prefix `i` from the keyboard).
- **Rationale**: spec Clarifications (phone, 80×24).

## R10 — Look in a terminal

- **Decision**: DESIGN.md TUI rules. Tokens night/dawn from DESIGN.md (values tested against it);
  `theme = "auto" | "night" | "dawn"` (auto: dawn when `COLORFGBG` says a light background, else
  night). Truecolor when `COLORTERM` is `truecolor`/`24bit`, `WT_SESSION` is set, or
  `TERM_PROGRAM` is a known truecolor terminal (`ghostty`, `WezTerm`, `iTerm.app`, `vscode`); else
  the nearest xterm-256 colour. Marks: `◆` blocked (red-light), `◔` working (default text), `✓`
  done-unseen (done), `×` error (error), `○` idle (muted), `◌` exited (faint). Text uses the
  terminal's default foreground; secondary text muted. Rounded borders (faint); the focused pane's
  top edge is the catch-light: a muted → text → muted gradient across the border in truecolor,
  bold text colour in 256 colours. Selection highlight: reversed video (no painted fill outside
  it). No background is ever set by the chrome.
- **Rationale**: FR-008; shape is the primary signal, colour secondary (accessibility).

## R11 — Scrollback and copy

- **Decision**: the client emulator holds the history the attach snapshot carries (up to 10,000
  lines). Wheel over a pane whose program does not track the mouse scrolls its history (3 lines),
  in the alternate screen with mode 1007 it sends arrow keys like other terminals; any key returns
  to live view and is delivered. Prefix `[` enters copy mode: arrows/`hjkl`/PgUp/PgDn move a
  cursor through history, `v` starts a selection, `y`/Enter copies, `q`/Esc leaves. Mouse drag
  selects too (released → copied). Copy writes OSC 52 (`ESC ] 52 ; c ; base64 BEL`) to the host
  terminal — the local clipboard even over SSH (Windows Terminal, Ghostty, WezTerm honour it).
  Programs' own clipboard writes (OSC 52 inside a pane) are forwarded the same way.
- **Rationale**: FR-011; tmux's approach.

## R12 — Prompts while the TUI owns the terminal

- **Decision**: the TUI reads stdin only through crossterm. SSH prompts (host key, password, 2FA,
  linger) — during the first connect and any reconnect — are shown as an input line in the TUI
  (secret input masked) and answered from there.
- **Rationale**: two stdin readers would steal each other's bytes; the CLI's line prompter reads
  stdin through its own thread.

## R13 — Terminal colour schemes

- **Decision**: `assets/themes/` holds `windows-terminal.json` (two schemes for the `schemes`
  array), `ghostty/obserwatorium-{night,dawn}` and `wezterm/obserwatorium-{night,dawn}.toml`,
  plus a README. Values: background = content, foreground = terminal fg, cursor = text, selection =
  content mixed 22 % toward text (OKLab), ANSI 0–15 = `palette::ansi16`. A desktop host test
  regenerates the expected files from `palette.rs` and compares (`DIVIDER_WRITE_THEMES=1` rewrites
  them), so the palette has one source.
- **Rationale**: FR-009 without a second copy of the palette; the desktop UI is not touched.

## R14 — `--host` on every host-taking command

- **Decision**: `list`, `connect`, `new`, `attach`, `detach`, `rename`, `kill`, `status` and `tui`
  accept `--host <HOST>`; the positional form of the older commands keeps working; giving both is
  an error (`give the host once: --host or the first argument`). With `--host`, the positionals are
  exactly the command's own.
- **Rationale**: context note (older commands positional, new verbs `--host`); owner docs use the
  positional form.

## R15 — Measuring SC-001 / SC-002

- **Decision**: ignored tests in `tests/tui.rs` start the real binary in a pty (`portable-pty`)
  against a private daemon; latency = time from writing a key to the pty until the TUI's output
  contains the echoed character (median and p95 over 50 keys), once on the host and once through
  the throwaway sshd (`--host`), compared with the network round trip of a bare `session.list`.
  CPU = utime+stime of the TUI process from `/proc/<pid>/stat` over 10 s with 20 sessions and 6
  visible panes printing continuously.

## R16 — Dependencies

- **ratatui 0.30** (crossterm feature only): constitution's TUI library; buffer diffing, layout,
  widgets, `TestBackend` for snapshots. Uses the crossterm 0.29 already in the CLI.
- **insta** (dev): constitution V names it for TUI snapshots.
- `ghostty-vt`, `toml`, `unicode-width`: already in the build graph; the CLI now depends on them
  directly (ghostty-vt on Windows too, linked from the official prebuilt library via
  `scripts/xwin.sh`).
- **OSC 52 base64**: 20 lines in the TUI rather than a crate.

## Decisions taken during implementation

(Owner reachable only through the integrator; conservative choices, listed for review.)

1. **Opening a session** switches to the session's own space and shows it in that space's focused
   pane (a new tab when the space has none); a session already visible is jumped to, so each
   session appears in at most one pane (contracts/tui.md).
2. **Default host** of `divider tui` outside a session is `local` (the server's own daemon, US1);
   inside a session it is that session's daemon.
3. **Session names**: sessions the TUI creates are unnamed; the TUI shows the program (`shell`
   for the login shell, the command line for `sh -c`) instead of the numeric id.
4. **New command tab** runs `sh -c <line>` on the host (pipes and quotes work; Unix hosts only, as
   are all hosts today).
5. **Releases are not forwarded**: the TUI asks the host terminal only for kitty "disambiguate";
   panes still get kitty/modifyOtherKeys/legacy encodings as they request, but no key releases.
6. **Shift+Enter** sends `\n` to programs without kitty keyboard flags, as the desktop does.
7. **Width mismatches** (libghostty vs `unicode-width`) draw `?`/space stand-ins so borders never
   shift.
8. **Session list** is refreshed every 2 s (status is live): the status feed has no create/rename
   events and adding one was not worth a protocol change.
9. **Frame pacing**: output-driven frames at most every 16 ms, 4 ms for 100 ms after a key press;
   every frame is wrapped in synchronized output (mode 2026) against tearing.
10. **Theme**: `theme = auto` picks dawn only when `COLORFGBG` says the background is light; the
    TUI cannot read the host terminal's background otherwise.
11. **Tests**: end-to-end TUI tests live in `tests/local.rs` (`tui_*`, sharing its private-HOME
    harness, file `tests/local/tui.rs`) and `tests/e2e.rs` (`tui_over_ssh`); App-level tests
    against an in-process daemon live in `src/tui/app.rs` (`live`), snapshots in
    `src/tui/view/snapshots`.
12. **Layout key** `tui`; last writer wins when two TUIs share a host.

## Measurements (VPS, aarch64, release build, 2026-11-30)

- SC-001 on the host (`--host local`): typing echo median 6.0 ms, p95 6.5 ms (50 keys, `cat` in a
  pane, measured from the key written to the TUI's pty until the echo is on its screen).
- SC-001 over SSH (`--host` through the throwaway sshd on localhost): median 5.6 ms, p95 6.8 ms;
  link round trip (`session.list`) 0.7 ms — so the TUI adds well under 10 ms to the round trip.
- SC-002: 20 sessions, 6 visible panes printing 50 lines/s each, 200×50 terminal: 13.2 % of one
  core over 10 s (debug build: 44 %).
- SC-004: sidebar shows `blocked` < 200 ms after another subscriber got the event (App test).
