# Implementation Plan: Divider TUI (server and over SSH)

**Branch**: `005-server-tui` | **Date**: 2026-11-30 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/005-server-tui/spec.md`

## Summary

`divider tui [--host HOST]` is a full-screen ratatui client of one host's daemon, inside the
existing `divider` binary. It reuses the spec 002 client (connect, attach with exact resume,
reconnect), the spec 003 status feed and focus/seen, and the daemon's terminal engine
(`ghostty-vt =0.9.0`): one client-side emulator per *visible* pane, fed by attach snapshot and
output events, its cells copied into the ratatui buffer with default colours left unset so the
terminal's own background (and blur) shows through. Keys, mouse and paste are re-encoded per pane
with libghostty's encoders, so each program gets the keyboard and mouse modes it asked for.
Sessions are grouped into spaces by project — the daemon now reports each session's repository
root (`SessionInfo.project`, computed host-side) — with tabs of split panes per space, a sidebar
grouped by space with drawn status marks, a goto picker and an inbox. A Ctrl+B prefix
(configurable) drives everything from the keyboard; every action is also a click (tabs, `+`,
sidebar rows, dividers, hint-bar items), and the hint bar always shows the prefix, the next keys
and how to quit. The layout is stored per host by the daemon through two additive methods
(`layout.get`/`layout.set`, opaque JSON per key), so it is restored from any machine. Small
terminals (< 100 columns) hide the sidebar and collapse splits to one switchable pane.
Scrollback is browsed in the pane's client-side history; selections are copied with OSC 52, so
they reach the local clipboard over SSH. Terminal colour schemes (Windows Terminal, Ghostty,
WezTerm; night and dawn) are generated from the desktop palette and checked by a test. While in
the CLI, every host-taking command gains `--host` (positional form kept).

## Technical Context

**Language/Version**: Rust stable (≥ 1.96), edition 2024.

**Primary Dependencies**: new — `ratatui 0.30` (crossterm backend only; the TUI library the
constitution names), `insta` (dev, TUI snapshot tests, named by constitution V). Existing, newly
used by the CLI on every platform — `ghostty-vt =0.9.0` (was a Unix dev-dependency; Windows links
the prebuilt library through `scripts/xwin.sh` like the desktop), `crossterm 0.29`, `toml 1`
(already in the graph through `divider-core`), `unicode-width 0.2` (already in the graph through
ratatui). No new crate in the workspace.

**Storage**: daemon — `~/.divider/state/layout-<key>.json` (0600, atomic replace, ≤ 256 KiB,
shared by every daemon instance of the user). Client — optional
`$XDG_CONFIG_HOME/divider/tui.toml` (`%APPDATA%\divider\tui.toml` on Windows): `prefix`,
`theme`. Shipped assets — `assets/themes/`.

**Testing**: `cargo test`. Unit: split tree (split, close, focus by direction, resize, geometry,
divider hit-testing), layout restore/prune and JSON round trip, space grouping and roll-up,
status mark ordering, key encoding through real pane emulators (legacy, application cursor,
kitty), prefix state machine, config parsing, colour fallback (RGB → xterm-256), OSC 52 encoding,
hint bar truncation keeping "quit", host-flag parsing. Snapshot (`insta` + ratatui `TestBackend`):
wide layout with sidebar, two splits and a live pane fed with known bytes; 80×24 collapsed; prefix
hint bar; help; goto picker; inbox; empty state. Daemon: `layout.get/set` validation, persistence
across a daemon restart, `project` detection. End to end (`tests/tui.rs`, real binary and daemon
under a private HOME, `portable-pty`): start the TUI in a pty, create/split/quit, restart and see
the restored layout, sessions still running; status change reaches the sidebar; SC-001/SC-002
measurements (ignored tests printing numbers) on the host and through the throwaway sshd.

**Target Platform**: TUI runs wherever the CLI runs (Linux, macOS, Windows clients — Windows
Terminal, conhost with VT); the daemon side runs on Linux x86_64/aarch64 and macOS hosts.

**Project Type**: Rust workspace (proto, core daemon, client library, CLI binary; desktop untouched
except a test that keeps the shipped terminal schemes equal to its palette).

**Performance Goals**: typing echo < 30 ms on the host (SC-001), < 10 ms over the network round
trip; < 15 % of one core with 20 sessions and 6 streaming visible panes (SC-002); sidebar update
< 200 ms after the status event (SC-004).

**Constraints**: protocol version stays 1 (additive); exact resume (spec 002) untouched; one
stdin reader (crossterm) for the whole TUI, prompts included; no background painted; only visible
panes attached (constitution VI); desktop UI unchanged and still compiling (host and xwin).

**Scale/Scope**: one host per TUI (M1); 50+ sessions in the sidebar; up to ~8 visible panes.

## Constitution Check

*GATE: passed before Phase 0, re-checked after Phase 1.*

| Principle | How this plan complies |
|---|---|
| I. Server owns the workspace | Sessions, status, seen state, project detection and the layout live on the host; closing a pane detaches, quitting the TUI detaches everything; the project root is computed by the daemon, never from the client's filesystem. |
| II. One protocol, many clients | The TUI uses only `divider-client`; the layout and `project` are protocol additions first (contracts/layout-rpc.md), compatibility noted (R5). |
| III. Smallest complete change | A module of the existing CLI, not a new crate; libghostty's encoders, formatter and render iterators reused; layout stored as an opaque blob (the daemon does not model TUI state); two dependencies justified in R16. |
| IV. Agent-agnostic, standards-first | Status comes from the spec 003 feed; copy uses OSC 52; key encoding follows each program's requested protocol (legacy / modifyOtherKeys / kitty). |
| V. Test what can break | Tree, persistence, encoding, prefix, colour fallback, layout RPC and the TUI end to end are tested; UI by `insta` snapshots as the constitution names. |
| VI. Lightweight | Only visible panes are attached; frames are drawn on change at ≤ 60 fps with per-pane cell caches; no background polling except a 2 s session-list refresh (R7). |
| VII. Every machine is a host | `--host` takes any spec 006 address (`local`, `wsl:<name>`, SSH); the Windows-specific parts stay in `term.rs` and crossterm. |

No violations; Complexity Tracking is empty.

## Project Structure

### Documentation (this feature)

```text
specs/005-server-tui/
├── spec.md
├── plan.md              # this file
├── research.md          # R1–R16, decisions taken during implementation
├── data-model.md        # layout, space, tab, split tree, pane view, key map, config, theme
├── quickstart.md        # owner validation (SSH from Windows Terminal; --host from Windows)
├── contracts/
│   ├── layout-rpc.md    # layout.get / layout.set, SessionInfo.project
│   ├── cli.md           # `divider tui`, `--host` on every host-taking command
│   ├── tui.md           # screen regions, key map, mouse, hint bar, marks and colours
│   └── themes.md        # shipped terminal colour schemes
├── tasks.md
└── analysis.md
```

### Source Code (repository root)

```text
crates/
├── divider-proto/src/rpc.rs          # + layout.get/set methods and params, SessionInfo.project
├── divider-core/src/
│   ├── paths.rs                      # + state dir
│   ├── layout.rs                     # layout blob store (validate, atomic write, read)
│   ├── session.rs                    # project detection at spawn
│   └── server.rs                     # dispatch layout.get/set
├── divider-client/src/lib.rs         # + get_layout / set_layout
├── divider-cli/
│   ├── Cargo.toml                    # + ratatui, toml, unicode-width, ghostty-vt (all targets), insta (dev)
│   ├── src/main.rs                   # `tui` command, --host on every host-taking command
│   ├── src/tui/mod.rs                # terminal setup/teardown, event thread, main loop
│   ├── src/tui/app.rs                # App state machine: messages, actions, reconcile, persistence
│   ├── src/tui/layout.rs             # spaces, tabs, split tree, geometry, saved schema
│   ├── src/tui/pane.rs               # client-side emulator per visible pane: feed, render, encode
│   ├── src/tui/keys.rs               # prefix, bindings table, crossterm → ghostty keys
│   ├── src/tui/view.rs               # tab bar, sidebar, hint bar, overlays (help, picker, prompt)
│   ├── src/tui/theme.rs              # tokens, marks, truecolor / 256 fallback
│   ├── src/tui/config.rs             # tui.toml
│   ├── src/tui/snapshots/            # insta snapshots
│   └── tests/tui.rs                  # end to end in a pty; SC-001/SC-002 measurements (ignored)
└── divider-desktop/src/palette.rs    # + test: assets/themes match the palette (no UI change)
assets/themes/                        # Windows Terminal, Ghostty, WezTerm schemes (night, dawn) + README
```

**Structure Decision**: the TUI is a module tree of `divider-cli` (it ships in the single static
`divider` binary, shares the connector and error handling, and has one consumer); ADR-010's
`divider-tui` crate is not created until a second consumer exists. Layout storage is a small
daemon module beside `settings.rs`.

## Complexity Tracking

None.
