# Implementation Plan: GPUI Terminal View Spike (Windows-first)

**Branch**: `001-gpui-terminal-view` | **Date**: 2026-11-30 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/001-gpui-terminal-view/spec.md`

## Summary

Build `divider-desktop`, a GPUI (gpui-kit 0.11) window that renders terminals driven by
`ghostty-vt` 0.9 on Windows 11, cross-compiled on the Linux VPS, plus an unattended benchmark
mode whose report decides ADR-004. The terminal view is a port of gpui-cn's terminal module
(owner-thread parsing, latest-wins frame slot, one-canvas renderer with a row cache). Panes take
bytes from one small interface (`ByteSource`): deterministic replay files and a local ConPTY
shell now, spec 002's `divider-client` later. The window uses the Pryzmat look: Acrylic backdrop
through a locally patched, vendored `gpui-pre-windows`, glass levels, the spectral edge on the
focused pane, bundled fonts, live dark/light switching, and its own title bar with Snap Layouts.

## Technical Context

**Language/Version**: Rust stable 1.100.1 (edition 2024); `ghostty-vt` requires ≥ 1.96.

**Primary Dependencies**: `gpui-kit` =0.11.0 (feature `profiler` for frame timings; pins
`gpui-pre` =0.3.14), vendored `gpui-pre-windows` =0.3.14 (two local patches), `ghostty-vt`
=0.9.0+ghostty-vt.1.0.1 (feature `png` for Kitty graphics, kept from the port), `portable-pty` 0.9
(local shell, ConPTY), `smol` 2 (channels the engine already used through gpui-base), `serde` +
`serde_json` (report, workload manifest, asciicast parsing), `windows-sys` 0.61 (job objects
from the port, process metrics, transparency detection). Build: `cargo-xwin` 0.24.2 with
`GHOSTTY_VT_PREBUILT_MSVC=1`, Zig 0.17 (`zig rc` for the Windows manifest resource).

**Storage**: none (no persistence in the spike). Workload files and reports on disk.

**Testing**: `cargo test -p divider-desktop --no-default-features` on the Linux host for the
platform-independent logic (engine/core ported tests, replay determinism, palette derivation,
workload generation, report statistics and threshold evaluation, clipboard routing, selection,
links); `scripts/xwin.sh clippy -p divider-desktop -- -D warnings` for the Windows build. GPUI
cannot build for Linux on the VPS (no X11/Wayland/fontconfig development libraries), so GUI
behaviour is verified by the owner on Windows through `quickstart.md`.

**Target Platform**: Windows 11 x64 (primary; `x86_64-pc-windows-msvc`), built on Linux aarch64.
macOS/Linux GUI builds are not part of this spike.

**Project Type**: desktop application (single crate with a library and two binaries).

**Performance Goals**: 144 Hz budget — single 200×50 pane under flood: frame mean ≤ 6.9 ms and
P95 ≤ 13.9 ms; agent TUI replay < 5% dropped frames; 20 panes with 4 streaming P95 ≤ 13.9 ms;
100 MB dump ≤ 1.5× Windows Terminal.

**Constraints**: idle 20-pane window < 1% CPU; ≤ 300 MB private bytes with 10 panes × 10,000
lines of scrollback; runs on a clean Windows 11: the C runtime is linked statically
(`+crt-static` in `.cargo/config.toml`, no VC++ redistributable) and `d3dcompiler_47.dll` ships
with Windows; build host disk is scarce.

**Scale/Scope**: ≥ 20 panes in one window; ≥ 10,000 lines of scrollback per pane.

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Principle | Status | Notes |
|---|---|---|
| I. Server owns the workspace | Pass | No client-side state of record; the remote source comes from spec 002's daemon. Local shell is a smoke test only (owner, round 4). |
| II. One protocol, many clients | Pass | No private relay: the remote pane waits for `divider-client` (spec clarification). `ByteSource` is the seam where it plugs in. |
| III. Smallest complete change | Pass with justification | New crate and dependencies are justified below and in research.md; vendored backend is the minimum to cross-build (Complexity Tracking). |
| IV. Agent-agnostic, standards-first | Pass | Nothing agent-specific; the agent workload is a replay. |
| V. Test what can break | Pass | Parsers (asciicast, manifest), replay determinism, statistics/threshold evaluation, palette derivation, clipboard routing get host tests; ported engine tests kept. UI verified manually on Windows (GPUI headless tests need a Windows test runner — recorded as a risk). |
| VI. Lightweight by design | Pass | Native GPUI; hidden panes stop publishing frames (ported park/credit logic); benchmark measures CPU/memory. Spec budget (144 Hz) is stricter than the constitution's initial 120 Hz. |
| VII. Cross-platform clients | Pass | Windows-specific code lives in `ui/platform.rs` (transparency, process metrics) and the vendored backend; ConPTY specifics stay inside the ported `pty`/`process_windows` modules. |

Post-design re-check (after Phase 1): unchanged — the contracts add no client-private channel
and no persistence; all Windows specifics remain in the two places above.

## Project Structure

### Documentation (this feature)

```text
specs/001-gpui-terminal-view/
├── plan.md              # This file
├── research.md          # Phase 0: prior research + plan decisions + decisions taken while the owner was away
├── data-model.md        # Phase 1: panes, byte sources, workloads, report
├── quickstart.md        # Phase 1: owner's Windows test + benchmark procedure
├── contracts/
│   ├── cli.md           # divider-desktop / divider-workloads command lines and exit codes
│   ├── byte-source.md   # the ByteSource seam for spec 002's remote adapter
│   ├── workloads.md     # workload files and manifest.json
│   └── bench-report.md  # benchmark JSON + summary format, thresholds
└── tasks.md             # Phase 2 (/speckit-tasks)
```

### Source Code (repository root)

```text
Cargo.toml                         # workspace; [patch.crates-io] gpui-pre-windows → vendor/
scripts/
├── xwin.sh                        # cargo xwin wrapper: prebuilt libghostty-vt, zig rc
└── zig-windres                    # windres-compatible front end over `zig rc`
vendor/
├── README.md                      # what is vendored, the two patches, how to refresh
└── gpui-pre-windows/              # =0.3.14, Apache-2.0, patched
crates/divider-desktop/
├── Cargo.toml                     # feature `gui` (default); bins divider-desktop, divider-workloads
├── NOTICE                         # attribution: gpui-cn, Herdr, Muxy, Ghostty, fonts
├── assets/fonts/                  # Instrument Sans (R/M/SB), Monaspace Neon (R/B/I/BI) + OFL texts
└── src/
    ├── lib.rs
    ├── main.rs                    # desktop entry (gui): CLI, app/bench dispatch
    ├── bin/divider-workloads.rs   # VPS tool: writes workload files + manifest
    ├── palette.rs                 # Pryzmat colours → terminal 16-colour palette (dark/light)
    ├── replay.rs                  # ReplaySource (raw .vt / timed asciicast .cast), parsers
    ├── workloads.rs               # deterministic workload generators, manifest, screen digest
    ├── bench/
    │   ├── mod.rs                 # scenario list, thresholds (SC mapping)
    │   ├── stats.rs               # mean / P95 / drops / CPU % maths
    │   ├── report.rs              # evaluation, verdict, JSON + human summary
    │   └── runner.rs  (gui)       # drives scenarios in the window, collects GPUI frame timings
    ├── terminal/                  # port of gpui-cn terminal (engine side always, GPUI side with `gui`)
    │   └── clipboard.rs           # PuTTY-style mouse routing policy
    └── ui/ (gui)
        ├── mod.rs                 # app bootstrap: fonts, theme, key bindings, window
        ├── theme.rs               # Pryzmat → GPUI colours, glass levels, gpui-kit theme
        ├── platform.rs            # Windows: transparency/RDP detection, process metrics, machine info
        ├── title_bar.rs           # glass title bar: workspace tabs, new-pane menu, window buttons
        ├── workspace.rs           # workspaces (title-bar tabs), each a gpui-kit DockArea
        └── pane.rs                # TerminalPane: dock Panel hosting a TerminalState, spectral edge
```

**Structure Decision**: one crate, `crates/divider-desktop` (ADR-010 name), with a `gui`
feature that gates every GPUI module. The engine side, replay, palette, workloads and report
compile without GPUI so the Linux host can test them; the Windows build uses default features.
A separate engine crate (`divider-vt`, ADR-010) is deferred: spec 002 also embeds `ghostty-vt`
and the integrator decides on sharing after both specs merge (avoids a cross-branch conflict).

## Complexity Tracking

| Violation | Why Needed | Simpler Alternative Rejected Because |
|-----------|------------|-------------------------------------|
| Vendored, patched `gpui-pre-windows` | Upstream cannot be cross-compiled from Linux (shaders via fxc.exe in build.rs; debug path reads the build machine's source path) and its Acrylic disappears after the first frame (zed#67282) | Committing fxc output needs a Windows SDK machine for every shader change; an upstream PR is excluded by the owner |
| `gui` cargo feature in one crate | Host tests must build without GPUI's Linux system libraries | A second crate splits one feature across two crates and adds an ADR-010 decision that belongs to the integrator |
| `scripts/zig-windres` wrapper | gpui-pre's default `windows-manifest` feature embeds the app manifest via embed-resource, which needs llvm-rc + clang-cl on Linux; neither is installed and the root disk is full | Disabling the feature requires patching gpui-kit/gpui-pre as well; installing LLVM costs ~1 GB |
| No GPUI headless UI tests (Constitution V: "UI is verified by GPUI headless integration tests") | GPUI's Linux platform crate links libxkbcommon, X11/xcb, wayland and fontconfig development libraries; the VPS has only some runtime `.so` files, no xkbcommon, no pkg-config, and installing packages on the full root disk is not allowed. The VPS cannot run Windows binaries, so Windows headless tests cannot run either | Manual verification through quickstart.md on the owner's PC; all UI-independent logic (routing, palette, replay, stats, report) is extracted into pure modules with host tests. Headless UI tests are added when a Linux GUI build host or Windows CI exists |
