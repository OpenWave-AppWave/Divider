# Implementation Plan: Window Management

**Branch**: `021-window-management` | **Date**: 2026-12-06 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/021-window-management/spec.md`

## Summary

Desktop-only. A new GPUI-free module `windowing` holds everything with branches: the window-state
file (`windows.json`, versioned, atomic, single writer by `windows.lock`), placement resolution
and clamping per monitor (uuid → bounds → primary; size ≤ work area; inside the work area; min
400 × 300; logical pixels relative to the monitor), the layout tree of cards, the tear-off drop
decision, the quake frame / toggle / reveal logic, the quake key parser and the pass-through
match; it is unit-tested on Linux. The GPUI layer opens each remembered window hidden with clamped
`WindowOptions` and shows it already in place; observes bounds to keep the record current; keeps
gpui-kit's `TitleBar` but makes tabs and buttons occlude so only empty title-bar space is the
Windows caption (native Aero Snap, double-click, system menu, `HTMAXBUTTON` → snap layouts with no
fork patch); lets Alt+Space through the terminal; adds F11 full screen and a per-window focus mode.
For several windows, app-wide state moves out of `Workspace` into one `Shell` global (roster, host
watchers, forwarders, host prefs, updates, vault, editor registry, window registry, item index,
state store, quake controller); `Workspace` stays per window. Tear-off records the dragged card at
drag start and, on a release outside the source viewport, asks Win32 which top-level window is
under the cursor: the card moves there (terminal entities move live and rebind their window hooks;
editor documents move and get a fresh `InputState`; diff cards are rebuilt; the explorer transfers
its state) or into a new window. Quake: a dedicated `divider-hotkey` thread with
`RegisterHotKey` and a foreground WinEvent hook that releases Ctrl+` while VS Code is in front;
a quake window kind framed on the mouse's monitor and revealed with `SetWindowRgn` over 200 ms.
spec 013's restart record is replaced by window restore (legacy file read once). Pane management
inside a window (round 13) is a baseline delivered before this spec.

## Technical Context

**Language/Version**: Rust stable ≥ 1.96, edition 2024.

**Primary Dependencies**: existing — `gpui-kit` 0.11 (`TitleBar`, `DockArea::dump`, `DockLayout`),
gpui-pre 0.3.14 with the vendored Windows backend (no new patch), `serde`/`serde_json`, `smol`
(channels), `divider-launcher` (`write_atomic`), `windows-sys` 0.61 (+ features
`Win32_Graphics_Gdi`, `Win32_UI_Input_KeyboardAndMouse`, `Win32_UI_Accessibility`). **New direct
dependency**: `raw-window-handle` 0.6, `gui` feature only — already in the graph through gpui; the
only way to reach a GPUI window's `HWND` (research R1). No other crate: std `File::try_lock` for
the lock, no hotkey crate (`global-hotkey` would add its own event loop and still need the
pass-through hook).

**Storage**: `windows.json` and `windows.lock` beside `desktop.json`; `desktop.json` gains
`quake { hotkey, pass_through }`. Nothing on hosts.

**Testing**: `cargo test -p divider-desktop --no-default-features` on Linux for `windowing`
(placement matrix ≥ 40 cases incl. negative origins, portrait, scales, taskbar sides, monitor gone
or renumbered; file load/save/version/corruption/limits; lock exclusivity across two handles;
layout normalisation and leaf limits; `classify_drop`; quake frame, toggle, reveal timing, hotkey
parsing, pass-through matching; settings defaults). The gui layer cannot be built or run on the
VPS: `scripts/xwin.sh clippy -p divider-desktop` (Windows target, all features) is the build
gate; GPUI headless tests are not runnable here (constitution V's UI tests move to the owner's
quickstart, as in specs 011–019). Owner verification: quickstart.md on Windows 10 (and 11 for snap
layouts).

**Target Platform**: Windows 11 x64 primary, Windows 10 19045 (owner today); macOS and Linux
compile with fallbacks (unverified on the VPS).

**Project Type**: Rust workspace; only `crates/divider-desktop` changes.

**Performance Goals**: SC-005 (new window ≤ 1 s, no extra connection), SC-006 (tear-off ≤ 1 s,
0 lost lines), SC-007 (quake ≤ 300 ms), FR-001 (state saved ≤ 2 s after a change; the save is one
small JSON write off the frame path, debounced 1 s).

**Constraints**: no protocol or daemon change (constitution II untouched); no new error codes
(130–139 stay reserved); round 13 keys not reused; the shared target dir forbids parallel builds;
the VPS cannot run Windows binaries.

**Scale/Scope**: ≤ 16 normal windows + 1 quake window remembered; ≤ 32 cards per window; one
hotkey.

## Constitution Check

| Principle | Gate | Status |
|---|---|---|
| I. Server owns the workspace | Closing windows or quitting never touches sessions; windows only reference sessions (013 `PaneRef`); moving a terminal card keeps the same attachment | ✅ |
| II. One protocol | No protocol change; client-only behaviour | ✅ |
| III. Smallest complete change | Keep gpui-kit `TitleBar` (occlusion instead of a new title bar), no fork patch, one tiny direct dependency already in the graph, std lock, Win32 calls instead of a hotkey crate; reuse 013 `PaneRef`/`Restore`, `write_atomic`, `DockLayout`; no settings UI, no tray, no single-instance IPC, no group tear-off. Never cut: atomic writes and corrupt-file handling, unsaved-documents question on close, keyboard paths for tear-off (palette), accessible names | ✅ |
| IV. Agent-agnostic | Not affected | ✅ |
| V. Test what can break | Branching logic (placement, persistence, layout, drop decision, quake state, parsers) lives in `windowing` with unit tests; persistence and the lock tested; UI verified by the owner (quickstart) since GPUI cannot run on the VPS — same arrangement as earlier desktop specs | ✅ (UI tests deferred to the owner, see Complexity Tracking) |
| VI. Lightweight | Shared `Shell` removes per-window duplicates (watchers, forwarders, LSP hubs); the hotkey thread sleeps in `GetMessageW`; the reveal animation runs only for 200 ms | ✅ |
| VII. Every machine is a host | Win32 in two modules (`windowing::hotkey`, `ui::platform`) with fallbacks; macOS/Linux compile | ✅ |

Post-design re-check (after data-model.md and contracts/): unchanged, all gates pass.

## Project Structure

### Documentation (this feature)

```text
specs/021-window-management/
├── spec.md
├── research.md
├── plan.md
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── desktop.md
│   ├── storage.md
│   └── platform.md
├── checklists/requirements.md
├── tasks.md
└── analysis.md
```

### Source Code (repository root)

```text
crates/divider-desktop/
├── Cargo.toml                 # windows-sys features, raw-window-handle (gui)
└── src/
    ├── lib.rs                 # pub mod windowing
    ├── keys.rs                # NEW_WINDOW, FULL_SCREEN, FOCUS_MODE
    ├── settings.rs            # QuakeSettings
    ├── updater.rs             # restart.json writer removed, reader kept (legacy)
    ├── windowing/             # GPUI-free, tested on Linux
    │   ├── mod.rs             # Rect/Point/Size, Monitor, re-exports
    │   ├── placement.rs       # Placement, resolve, cascade, torn-off bounds, capture
    │   ├── state.rs           # WindowsFile, WindowRecord, load/save, WindowLock
    │   ├── layout.rs          # LayoutNode, CardRef, normalisation
    │   ├── tearoff.rs         # classify_drop
    │   ├── quake.rs           # QuakeState, toggle, quake_frame, reveal_height, Hotkey parse, passes_through
    │   ├── hotkey.rs          # hotkey thread (Win32), Unsupported elsewhere
    │   └── tests.rs
    └── ui/
        ├── mod.rs             # run(): lock, read state, open windows through Shell
        ├── shell.rs           # Shell global: app-wide state, window registry, item index, store, quake
        ├── window.rs          # open/restore one window, bounds observer, close semantics, full screen, focus mode
        ├── tearoff.rs         # drag recording, release handling, card transfer
        ├── quake.rs           # quake window: open, frame, reveal, toggle
        ├── workspace.rs       # per-window: title bar occlusion, focus mode, app-wide state moved out
        ├── pane.rs            # rebind(window), header drag records tear-off
        ├── editor.rs          # registry app-wide, card rebuild from documents
        ├── files.rs           # explorer state export/import
        ├── platform.rs        # window helpers (contracts/platform.md)
        └── ...                # terminal/state.rs rebind, terminal key: Alt+Space on Windows
```

**Structure Decision**: one crate, as today. The GPUI-free `windowing` module follows the crate's
existing split (`lib.rs`: platform-independent modules build without `gui`, so the Linux host
tests them). No new crate: the capability has one owner (the desktop app) and no second consumer
(Coding Guides: "Extract a shared crate only after the capability … has more than one real
owner").

## Implementation order (MVP)

1. **US1 restore and clamp** (single window): `windowing::{placement, state}`, lock, open hidden →
   activate, bounds observer, 013 migration.
2. **US2 title bar and snap**: occluding children, 44 px, Alt+Space pass-through.
3. **US3 F11 and focus mode**.
4. **US4 several windows**: `Shell` extraction (largest refactor; behaviour-preserving first with
   one window, then the second window), item index, close semantics, layout persistence.
5. **US5 tear-off**: drag recording, Win32 hit, card transfer, palette commands.
6. **US6 quake**: hotkey thread, quake window, reveal.

Each step ends green on `cargo test -p divider-desktop --no-default-features`,
`cargo clippy -p divider-desktop --no-default-features --all-targets -- -D warnings`,
`scripts/xwin.sh clippy -p divider-desktop` and `cargo fmt --check`, and is usable by the owner.

## Complexity Tracking

| Violation | Why Needed | Simpler Alternative Rejected Because |
|---|---|---|
| UI behaviour verified by the owner, not by GPUI headless tests (constitution V names them) | GPUI's Linux backend cannot be built on the VPS and Windows binaries cannot run there; window placement, hit testing, snap layouts and global hotkeys need the real window system anyway | Headless `TestAppContext` does not implement window moves (`start_window_move` is `unimplemented!`), displays, `WM_NCHITTEST` or hotkeys; the testable logic is pulled into `windowing` instead |
| `Shell` refactor touches most of `ui/workspace.rs` | FR-024 (one connection per host, one forwarder per port, one vault) is impossible with per-window state | Per-window duplicates would open second watchers, bind local ports twice and ask for passwords again |
