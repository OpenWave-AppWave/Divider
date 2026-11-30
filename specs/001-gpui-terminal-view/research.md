# Phase 0 research (pre-plan, 2026-11-30)

Source: scout research before /speckit-plan. Owner answers: docs/decisions.md (round 4).


The spike can be built, but not as-is. GPUI's Windows backend can't be cross-compiled from Linux without a patch, so we have to vendor `gpui-pre-windows`. We already planned to vendor it for the Acrylic fix, so both patches can share one vendored crate. For the terminal engine, `ghostty-vt` is the only crate with a documented Linux→MSVC cross-build. **gpui-cn** already ships a GPUI terminal on libghostty, and we should port from it. I read sources and docs only; I ran no builds and no probes.

## 1. libghostty-vt bindings

| | `libghostty-vt` 0.2.2 (uzaaft) | `ghostty-vt` 0.9.0+ghostty-vt.1.0.1 (gpui-cn) |
|---|---|---|
| Build | Always compiles from source with Zig (0.17 on HEAD; the version 0.2.2 needs is [unverified]). Fetches the Ghostty git commit. Maps `x86_64-pc-windows-msvc` to Zig's `x86_64-windows-msvc`. | Prebuilt static libs from the official `vt-1.0.1` release, sha-checked, for macOS, iOS and windows-gnu. Linux and MSVC build from source with Zig 0.17. **`GHOSTTY_VT_PREBUILT_MSVC=1` plus lld (cargo-xwin) links the GNU-ABI Windows zip into an MSVC binary without Zig.** |
| Linux musl | Source build; the target list includes it | x86_64 and aarch64 musl, built in CI |
| Cross to Windows MSVC from Linux | Not documented. Zig would need the MSVC CRT and SDK headers [unverified, likely fails] | Documented path ([README](https://github.com/prabirshrestha/gpui-cn/blob/main/crates/ghostty-vt-sys/README.md), [targets.rs](https://github.com/prabirshrestha/gpui-cn/blob/main/crates/ghostty-vt-sys/build/targets.rs)) |
| Effects API | Callbacks: `on_pty_write`, `on_title_changed`, `on_pwd_changed`, `on_bell`, etc. ([docs](https://docs.rs/libghostty-vt/0.2.2/libghostty_vt/terminal/struct.Terminal.html)) | A queue drained with `events()`. Events include `TitleChanged`, `PwdChanged`, `ProgressReport` (OSC 9;4), `DesktopNotification`, and `RenderHold` (mode 2026). There are also scrollback byte/line limits and `continuation()`, a replay-safe VT continuation that could help with reattach ([docs](https://docs.rs/ghostty-vt/latest/ghostty_vt/terminal/struct.Terminal.html)) |
| OSC 7501 | **Not in 0.2.2.** Unreleased HEAD adds `on_unknown_sequence` and `set_unknown_max_bytes`. These can answer the probe in order with other replies ([guide](https://github.com/uzaaft/libghostty-rs/blob/HEAD/book-src/guides/custom-sequences.md)) | **No event for unknown OSC.** We would need our own pre-scan, using `vt_write_until_ground` |
| Licence | MIT OR Apache-2.0 | Apache-2.0, with Ghostty's code under MIT |

Both crates share the rest of the API, since `ghostty-vt` is "adapted from libghostty-vt 0.2.2":
- `vt_write`, `resize(cols, rows, cell_px)` and `scroll_viewport`.
- `render::{RenderState, RowIterator, CellIterator, Dirty, RowId, Cursor, Colors}`.
- `key::Encoder` with `set_options_from_terminal`, plus `kitty_keyboard_flags`, mouse, focus and paste encoders.
- Selection, search and Kitty graphics.

Caveat: ghostty-vt-sys says "macOS is the only supported runtime in this release; the others build in CI".

Claude Code turns OSC 7501 on only if the terminal answers `ESC]7501;?` **before** its DA1 reply ([claude-code#103022](https://github.com/anthropics/claude-code/issues/103022)). Whatever runs libghostty-vt has to answer that probe. That belongs in spec 002 / M1, not the GUI spike.

## 2. gpui-cn, and Zed's terminal

- **gpui-cn** ([repo](https://github.com/prabirshrestha/gpui-cn)) is a set of shadcn-style GPUI components (2★, Apache-2.0). Its `ghostty` feature adds `gpui_cn::terminal`, which is close to what we need:
  - The engine parses on an owner thread and passes frames to the UI through a latest-wins slot.
  - Synchronized output (mode 2026) holds a frame for at most one second.
  - Input goes through a bounded queue that Ctrl-C can jump.
  - Idle terminals are parked; at most 1 MB of output waits for the parser before the pty pushes back on the program.
  - `StreamSource` takes any byte stream, which is our remote case. `FrameSource` lets a server push frames it built itself.
  - Also included: IME, links, selection, Kitty images, Windows job objects, and Windows pty tests ([mod.rs](https://github.com/prabirshrestha/gpui-cn/blob/main/crates/gpui-cn/src/terminal/mod.rs)).
- Its renderer ([element.rs](https://github.com/prabirshrestha/gpui-cn/blob/main/crates/gpui-cn/src/terminal/element.rs)) paints one canvas and builds everything in prepaint. Background quads are merged. Each row is shaped once as a `ShapedLine` with style runs, separated by ZWNJ so ligatures can't form across styles. A **row cache keyed by `(RowId, revision, selection)`** means rows that haven't changed are not rebuilt.
- **We can't depend on it directly.** It is built on `gpui-kit 0.8.1` and defaults to the `gpui-fast` backend. We use gpui-kit 0.11, which pins `gpui-pre =0.3.14`, and two GPUI versions in one dependency graph won't work. Recommendation: port the terminal module (about 30 files) into `divider-desktop`, keeping attribution. It is derived from Herdr (Apache-2.0) and Muxy (MIT), both compatible with our licence.
- **Zed's `terminal_view`** uses alacritty_terminal. [PR #33345](https://github.com/zed-industries/zed/pull/33345) does four things:
  - Batches neighbouring cells with the same style into one text run.
  - Merges background rects.
  - Throttles hyperlink scans to 100 ms.
  - Keeps glyphs on the grid even with fallback or proportional fonts, and disables ligatures.

  On neovim this took the GPUI HUD from 60 to 120 fps. Later PRs removed allocations ([#46600](https://github.com/zed-industries/zed/pull/46600), #67013).

## 3. Cross-compiling GPUI with cargo-xwin

- **The Windows platform code is in `gpui-pre-windows` =0.3.14** (Zed's `gpui_windows`). The chain is gpui-kit 0.11 → `gpui-pre-platform` =0.3.14 → `gpui-pre-windows` (Windows targets only). If we turn on the `gpui-fast` feature, `gpui-fast-windows` would need the same patch.
- **This blocks the build as-is** ([gpui-component#3902](https://github.com/longbridge/gpui-component/issues/3902), [build.rs](https://docs.rs/crate/gpui-pre-windows/0.3.14/source/build.rs)):
  - The build script compiles shaders under `#[cfg(target_os="windows")]`, which tests the **host**, not the target.
  - **Release** cross-builds then fail with `couldn't find .../shaders_bytes.rs`.
  - **Debug** cross-builds compile, but at runtime they call `D3DCompileFromFile` on the build machine's `CARGO_MANIFEST_DIR/src/shaders.hlsl`. That Linux path doesn't exist on Windows, so the renderer fails.
  - Using Wine with x86 `fxc.exe` would need box64 or FEX on our aarch64 VPS, which isn't practical.
- **Fix in the vendored crate. Pick one:**
  - **(a) Recommended:** in every profile, call `D3DCompile` on `include_str!("shaders.hlsl")` at runtime. `d3dcompiler_47.dll` ships with Windows 10 and 11. Any `#include` must be inlined or handled by our own include handler [unverified whether `alpha_correction.hlsl` is included].
  - **(b)** Compile `shaders_bytes.rs` once with fxc on the owner's Windows PC and commit it.

  In both cases, gate on `CARGO_CFG_TARGET_OS`.
- The manifest is fine: `gpui-pre` 0.3.14 already uses `CARGO_CFG_TARGET_OS`, and xwin's `llvm-rc` path was fixed ([#62525](https://github.com/zed-industries/zed/pull/62525)).
- **Acrylic:** in `window.rs`, `set_background_appearance` handles `Blurred` with `set_window_composition_attribute(hwnd, Some((0,0,0,0)), 4)`. Change it to `dwm_set_window_composition_attribute(hwnd, 3)` (DWMSBT_TRANSIENTWINDOW); the Mica variants already use 2 and 4. Wiring:
  ```toml
  [patch.crates-io]
  gpui-pre-windows = { path = "vendor/gpui-pre-windows" }  # copy of 0.3.14, version kept =0.3.14
  ```

## 4. PTY on Windows

- portable-pty uses ConPTY, and it loads a `conpty.dll` placed next to the exe in preference to the system one. ConPTY is itself a terminal emulator, and it changes the stream:
  - It re-renders CSI output.
  - It **drops APC** sequences, which includes Kitty graphics.
  - It drops unrecognised DCS sequences and can reorder OSC.
  - The built-in conhost answers DA itself, so the Claude Code 7501 probe fails.
  - The constant `PSEUDOCONSOLE_PASSTHROUGH_MODE` in portable-pty does nothing useful; `0x8` actually means grapheme width mode.
  - The OpenConsole build from Microsoft's ConPTY NuGet package, placed next to the exe, does fix probe replies.

  Sources: [ratty#67](https://github.com/orhun/ratty/issues/67), [terminal#17313](https://github.com/microsoft/terminal/issues/17313), [claude-code#103022](https://github.com/anthropics/claude-code/issues/103022).
- **Running `ssh.exe` inside ConPTY is not a fair test.** It measures conhost's rendering and adds its distortions. Divider's real data path is raw bytes from the single `ssh` process (ADR-002), with no ConPTY involved. For the spike, run `ssh.exe` with plain pipes to a small relay on the VPS: it opens a Linux PTY and carries resize messages in a simple framing (possibly the spec 002 proxy). Also build a **replay source**: record byte streams on the VPS and feed them through `StreamSource` so runs are repeatable. Keep a local ConPTY shell only as a secondary smoke test.

## 5. Benchmarks

- **Tools:**
  - [vtebench](https://github.com/alacritty/vtebench) measures only how fast the terminal reads from the pty. Use its payloads (dense_cells, scrolling, unicode, sync_medium_cells) as replay files.
  - The **gpui-fps HUD** ([doc](https://gpui-kit.com/versions/main/docs/fps)) shows FRAME (draw time), P95, DROP, INV, CPU and MEM; on Windows MEM is private bytes. For logs, use `profiler::FrameTimingCollector`, which emits Draw and Present events.
  - **PresentMon** for real present intervals [unverified with DComp].
  - `Get-Process` WS/PM samples, plus wall-clock time for `cat` of a 100 MB file.
  - For comparison, run the same workloads in Windows Terminal and WezTerm on the same machine.
- **Proposed thresholds (release build, 1440p, 120 Hz):**

| Test | Threshold |
|---|---|
| Single 200×50 pane, flood | FRAME mean ≤ 8.3 ms, P95 ≤ 16.7 ms |
| `cat` of 100 MB | ≤ 1.5× Windows Terminal's time; keystroke echo under load ≤ 50 ms |
| Claude Code TUI | DROP < 5% |
| 20 panes of about 100×30, 4 streaming | P95 ≤ 16.7 ms |
| Idle | CPU ≈ 0% |
| Memory | RSS ≤ 300 MB with 10k scrollback per pane |
| Engine parse speed | ≥ 100 MB/s [estimate] |

  Published numbers are mostly macOS/Linux and not comparable to ours. Kitty's method is a useful reference ([kitty perf](https://sw.kovidgoyal.net/kitty/performance)).

## 6. Fonts

- **Instrument Sans:** OFL, with `latin-ext` coverage, which includes Polish ą ć ę ł ń ó ś ź ż ([METADATA](https://raw.githubusercontent.com/google/fonts/main/ofl/instrumentsans/METADATA.pb)). Only a variable font: width 75–100, weight 400–700.
- **Monaspace Neon:** OFL-1.1 ([repo](https://github.com/githubnext/monaspace)), available as static, variable, NF and Frozen families. Polish (Latin Extended-A) coverage [unverified]; check with `fc-query`.
- **Loading:** `cx.text_system().add_fonts(vec![Cow::Borrowed(include_bytes!(..))])` ([docs](https://docs.rs/gpui-pre/0.3.14/gpui/struct.TextSystem.html)). Use **static** Monaspace TTFs in the terminal, because variable-axis handling in DirectWrite through GPUI is [unverified]. Turn off `liga` in the terminal; texture healing (`calt`) is optional.

## Risks, highest first

1. Shader build and runtime path in `gpui-pre-windows`: no release or working debug Windows build until we patch it.
2. libghostty-vt on Windows is not an officially supported runtime, and the prebuilt MSVC path links a GNU-ABI library through lld.
3. Porting gpui-cn from gpui-kit 0.8.1 to 0.11 will hit API drift.
4. ConPTY distorts output and probe replies, so we avoid it in the benchmark path.
5. Neither crate exposes unknown OSC sequences in a released version, which affects OSC 7501.
6. Our aarch64 VPS can't run fxc or Windows tests, so every measurement depends on the owner's machine.

## Questions for the owner

1. Will Divider need **local** Windows shells (ConPTY) at all, or only remote terminals? This decides whether ConPTY is in scope for spec 001.
2. What are your PC's specs: GPU, display resolution and refresh rate, scaling? Your monitor's refresh rate sets the frame budget.
3. Are you OK with shaders compiled at runtime (fix a), or would you rather run fxc once on Windows and commit the output (fix b)?
4. Choose `ghostty-vt` (works for the MSVC cross-build, single maintainer with 2★) or `libghostty-vt` (more popular, but needs Zig for MSVC and 7501 support is unreleased)?
5. Should the spike also measure gpui-kit's `gpui-fast` backend? That would mean patching `gpui-fast-windows` too.
6. Is a relative bar ("no worse than 1.5× Windows Terminal") acceptable for the gate, or do you want fixed numbers?


## Owner answers (round 4)

1. Local Windows shells: in scope as a secondary smoke test, outside the performance gate.
2. PC specs: not provided; the owner fixed the frame budget at 144 Hz (6.9 ms / 13.9 ms), superseding the 120 Hz proposal above.
3. Shaders: compile at runtime with `D3DCompile` (fix a); everything builds on the VPS.
4. Engine: `ghostty-vt` 0.9 (GUI and daemon).
5. `gpui-fast`: not measured (not asked; ponytail — one backend).
6. Gate: fixed thresholds plus ≤ 1.5× Windows Terminal for the 100 MB dump.


# Phase 0 decisions (/speckit-plan, 2026-11-30)

Verified on the VPS while planning (builds and probes actually run, unlike the pre-plan scout).

## R1. Cross-building GPUI for Windows

- **Decision**: vendor `gpui-pre-windows` =0.3.14 into `vendor/gpui-pre-windows`, wired with
  `[patch.crates-io]`; compile shaders at runtime with `D3DCompile` from `include_str!` HLSL in
  every profile; drop the build script (it only ran fxc). `shaders.hlsl` `#include`s
  `alpha_correction.hlsl` — verified — so the vendored copy removes the directive and the Rust
  side prepends the file with `concat!(include_str!(..))`; no include handler is needed.
- **Rationale**: the only path that builds release *and* debug from Linux and runs on Windows.
- **Alternatives**: fxc output committed (needs a Windows SDK per shader change); upstream PR
  (excluded by the owner).
- **Verified**: `scripts/xwin.sh check -p divider-desktop` succeeds against the patched crate.
- **Cost**: 16 shader compilations at window creation (optimisation level 3); measured by the
  owner as part of start-up. Caching the blobs on disk is the fallback if start-up is slow.

## R2. Windows manifest resource (new finding)

- gpui-pre's default feature `windows-manifest` embeds `gpui.manifest.xml` through
  `embed-resource`, which on Linux needs `llvm-rc` plus a target C preprocessor (clang-cl).
  Neither exists on the VPS and installing LLVM (~1 GB) is not possible on the full root disk.
- **Decision**: `scripts/zig-windres`, a GNU-windres-compatible front end over `zig rc`
  (Zig is already required), selected through `RC_x86_64_pc_windows_msvc` by `scripts/xwin.sh`.
  embed-resource's windres path skips the C preprocessor; `zig rc` preprocesses itself. The
  resulting `.res` is linked by `lld-link`, which detects resource files by content.
- **Alternative**: disable `windows-manifest` (needs patching gpui-kit and gpui-pre too, and the
  manifest carries DPI awareness and common-controls v6).

## R3. libghostty-vt for MSVC

- **Decision**: `GHOSTTY_VT_PREBUILT_MSVC=1` (official GNU-ABI zip, sha-checked, linked by
  lld through cargo-xwin). On the Linux host the crate builds from source with Zig 0.17 for
  tests. `ghostty-vt` declares `rust-version = 1.96`; the integrator updated stable to 1.100.1.
- **Static CRT**: `.cargo/config.toml` sets `+crt-static` for `x86_64-pc-windows-msvc` so the
  exe needs no VC++ redistributable (FR-013).

## R4. gpui-cn port to gpui-kit 0.11

- **Decision**: copy gpui-cn 0.9.0 `src/terminal/` (+ `shell.rs`) into
  `crates/divider-desktop/src/terminal/` with attribution (NOTICE, file headers kept).
  Changes: `gpui_kit::base::async_util` → `smol::channel` (it is a re-export of it, which makes
  the engine side GPUI-free and host-testable); gpui-cn theme tokens → Pryzmat constants;
  right-click context-menu passthrough → PuTTY routing; a fixed-grid option for the benchmark.
- **Finding**: the GPUI APIs the module uses did not drift between gpui-kit 0.8.1 and 0.11 —
  the copied module type-checked for Windows after only the import changes above.
- Kitty graphics, links, IME and park logic are kept as ported (removing them costs more than
  keeping them; ConPTY drops APC anyway, the future remote path does not).

## R5. Frame timing source

- **Decision**: gpui-kit feature `profiler` → `gpui::profiler::FrameTimingCollector`, enabled with
  `set_trace_enabled(true)` only in benchmark mode. Each frame yields a `Draw` event
  (`draw_start..draw_end`, display `refresh_interval`) followed by a `Present` event.
  **Frame time** = draw duration + present (submission) duration, i.e. main-thread work per
  frame. **Dropped frames** = Σ max(0, ⌈frame time / budget⌉ − 1) at the 144 Hz budget
  (6.944 ms), reported as a share of (frames + dropped); the real refresh rate is recorded too.
- **Alternatives**: PresentMon (external tool, unverified with DirectComposition); timing from
  inside an element (misses layout and present).

## R6. CPU and memory

- CPU % = Δ(kernel + user time from `GetProcessTimes`) / (Δ wall × logical processors) × 100:
  the Task Manager convention (share of the whole machine). The report also gives % of one core.
- Memory = `PROCESS_MEMORY_COUNTERS_EX.PrivateUsage` (private bytes), as the gpui-fps HUD.

## R7. Workloads

- **Decision**: deterministic generators in `src/workloads.rs`, written to files on the VPS by
  `divider-workloads` together with `manifest.json` (size, sha256, expected final-screen digest
  at the benchmark grid). The benchmark verifies the sha256, replays each file and compares the
  final-screen digest with the VPS reference → automated cross-platform correctness check
  (SC-008 part 1) and determinism (US2-2). The 100 MB dump is not shipped (disk); the desktop
  regenerates it from the same generator and checks it against the manifest sha256.
- vtebench-style payloads (dense_cells, scrolling, unicode, sync_medium_cells equivalents) are
  re-implemented as generators (vtebench is Apache-2.0 but its payloads are shell scripts run
  in a terminal; we need byte files without a pty in between).
- Recorded agent TUI session: no interactive agent can be recorded unattended on the VPS, so
  the shipped `agent_tui.cast` is a synthetic, timed asciicast v2 imitating Claude Code's
  inline TUI (synchronized-output redraws of a status box, a spinner at 10 Hz, streamed
  markdown, coloured diffs). Real sessions recorded with `asciinema rec` can be dropped into the
  workloads directory and run with `--replay`.

## R8. Fonts

- Instrument Sans static Regular/Medium/SemiBold from the upstream repo (OFL 1.1, `OFL.txt`
  kept as `LICENSE-InstrumentSans.txt`); Monaspace Neon static Regular/Bold/Italic/BoldItalic
  v1.400 (OFL 1.1, `LICENSE-MonaspaceNeon.txt`). Checked with fontTools: all four Monaspace
  faces and all three Instrument Sans faces cover ą ć ę ł ń ó ś ź ż and capitals; Monaspace
  also covers box drawing and block elements, but not U+23BF `⎿` (used by Claude Code) →
  system fallback (`Segoe UI Symbol`). Ligatures are disabled in the terminal font.

## R9. Title bar and Snap Layouts

- gpui-component's `TitleBar` already maps its window buttons to `WindowControlArea::{Min,Max,
  Close}` (→ `HTMAXBUTTON` in `WM_NCHITTEST`, which is what Snap Layouts needs), drag areas
  to `WindowControlArea::Drag`, and double-click to `zoom_window`. We use it with
  `TitleBar::window_options()` and put our own content (workspace tabs, new-pane menu) inside.

## R10. Transparency fallback

- Glass is used when Windows "Transparency effects" is on (`HKCU\...\Themes\Personalize\
  EnableTransparency` ≠ 0), the session is not Remote Desktop (`GetSystemMetrics(SM_REMOTESESSION)`)
  and `--opaque` is not given. Otherwise the window is `Opaque` and every glass level uses the
  opaque tint (DESIGN.md). Re-evaluated when the OS appearance changes and when the window is
  activated (Windows broadcasts both settings through `WM_SETTINGCHANGE`).

# Decisions taken while the owner was away

The owner said "go and code"; these are the conservative choices made without asking:

1. **Title-bar tabs are workspace tabs.** Each title-bar tab owns one gpui-kit `DockArea`
   (with its own tab groups and splits). Hoisting dock tab groups into the title bar is not
   supported by the dock skin; workspace tabs keep the glass reaching the top edge with tabs
   and window buttons in it (US3-5).
2. **Right-click pastes, no context menu;** middle click does nothing; Shift+Insert also pastes
   (PuTTY). With mouse reporting on, Shift bypasses it (FR-005, edge case).
3. **Frame time = main-thread draw + present per frame** from GPUI's profiler (R5); drops are
   judged against the 144 Hz budget the owner fixed, whatever the monitor's real rate.
4. **CPU uses the Task Manager convention** (share of the whole machine); memory is private bytes.
5. **SC-001 gates every single-pane flood workload** (dense cells, scrolling, unicode,
   synchronized output), not only one, so a slow shaping path cannot hide.
6. **Manual items in the report**: SC-002 (needs the Windows Terminal time; the owner may pass
   it with `--wt-dump-secs` to have it evaluated), SC-003 (needs spec 002), the visual part of
   SC-008, SC-009 and SC-010. The verdict line is "automated gates PASS/FAIL" plus the list of
   pending manual items; the ADR-004 verdict is the owner's to record.
7. **Synthetic agent TUI session** (R7) instead of a real recording.
8. **Default window content**: one workspace with one local shell pane (pwsh if on PATH, else
   Windows PowerShell — herdr's rule from the port); the "+" menu adds local shells or replay
   panes (file picker). No remote pane until spec 002's client lands.
9. **Kitty graphics kept** from the port (storage limit 10 MB per screen, default).
10. **Scrollback**: the engine's byte-based limit is raised so a pane holds ≥ 10,000 lines of
    200-column text (FR-002); the memory scenario checks the 300 MB budget with it.
11. **Pinning syntax**: `ghostty-vt = "=0.9.0"` — Cargo ignores build metadata in requirements
    and warns about it; the resolved package is `0.9.0+ghostty-vt.1.0.1` (same as spec 002).
12. **Shared target dir housekeeping**: deleted stale rustc-1.93 artifacts (old cargo layout:
    `debug/deps`, `debug/.fingerprint`, `debug/build/*-<hash>`) and unused-platform crate
    sources from the cargo registry (re-extracted from the cache when needed) to keep the
    volume above 1.5 GB free.

## Remote source (after spec 002 merged, 2026-11-30)

13. **Remote pane = new session.** Opening a remote pane creates a new login-shell session on
    the host and attaches; closing the pane only detaches (the session keeps running —
    constitution I). Attaching to an existing session from the desktop is left to M2's
    session list. One `Client` (one `ssh`) per host is shared by all panes on it (ADR-002).
14. **Snapshot handling.** Spec 002's snapshot bytes start with RIS + erase scrollback, so the
    adapter feeds them as they are: that is the "reset the terminal" step. No engine reset API
    was added.
15. **Client runtime.** One background thread drives a current-thread tokio runtime for all
    clients; the GPUI thread only exchanges channel messages with it. Backpressure: the pump
    waits on the engine's 1 MB read queue (off the runtime thread) before taking the next
    event, which pauses the daemon's credit for that attachment only.
16. **Status pill.** Connecting (muted), reconnecting n (amber), disconnected (red), detached
    (muted); nothing while connected. Input typed while reconnecting is dropped by the client
    (contract).
17. **SC-003 measurement.** With `--bench --remote <host>`, scenario `echo_latency` starts
    `sh -c 'while :; do seq 1 200; sleep 0.02; done & exec cat'` on the host (output load +
    PTY echo), types 50 tokens 100 ms apart and times each from typing to the first appearance
    of its echo in the attachment's byte stream (before rendering; rendering cost is covered by
    the frame gates). Gate: P95 ≤ 50 ms; fewer than half the echoes → invalid. The session is
    killed afterwards (benchmark sessions only). Without `--remote`, SC-003 stays manual.
18. **Host picker.** "Remote…" lists the `Host` names of `%USERPROFILE%\.ssh\config` (patterns
    skipped) as buttons and accepts any typed `host` or `user@host`.
19. **Host binaries.** `divider-hosts\` from spec 002 is shipped next to the exe in the 001
    delivery (ConnectOptions default), so the owner copies one folder.
20. **Delivered exe built without LTO.** The second delivery (with remote panes) was built with
    `CARGO_PROFILE_RELEASE_LTO=off`: thin LTO makes every dependency rlib carry LLVM bitcode
    and the volume had too little free space. Same `opt-level = 3`, `codegen-units = 1`; the
    workspace profile still says `lto = "thin"`. Frame-time effect expected to be small
    [inference]; rebuild with LTO before the final ADR-004 verdict if disk allows.
