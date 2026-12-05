# Vendored crates

Third-party crates copied into the repository and patched locally. They are not workspace
members (`exclude = ["vendor"]`); `[patch.crates-io]` in the root `Cargo.toml` points Cargo at
them. Upstream licence files are kept in each directory.

## `gpui-pre-windows` 0.3.14

Zed's `gpui_windows` crate as published by gpui-pre (snapshot of zed@f126950), Apache-2.0
(`LICENSE-APACHE`). gpui-kit 0.11 pins `gpui-pre` =0.3.14, so the version stays `0.3.14`.
Spec 001 decided (owner, rounds 3–4) to keep these patches local, without an upstream PR.

Local patches (search for `Divider patch`):

1. **Runtime shader compilation** (`src/directx_renderer.rs`, `src/shaders.hlsl`, `Cargo.toml`).
   Upstream compiles the HLSL with `fxc.exe` from `build.rs` in release builds and reads
   `CARGO_MANIFEST_DIR/src/shaders.hlsl` from disk in debug builds; the build script also tests
   `cfg(target_os)` of the *host*. Neither works for a Linux → Windows cross build. The patch
   embeds the HLSL with `include_str!` and calls `D3DCompile` at renderer creation in every
   profile (`d3dcompiler_47.dll` ships with Windows 10/11). `shaders.hlsl`'s only
   `#include "alpha_correction.hlsl"` is removed and the file is prepended with `concat!`
   instead, so no include handler is needed. The build script and its `windows-registry`
   build-dependency are removed (`build = false`).
2. **Windows 11 Acrylic** (`src/window.rs`). `WindowBackgroundAppearance::Blurred` used the
   undocumented `SetWindowCompositionAttribute` accent policy, which disappears after the first
   frame (zed#67282). On Windows 11 build ≥ 22621 it now sets the official system backdrop
   `DWMWA_SYSTEMBACKDROP_TYPE = DWMSBT_TRANSIENTWINDOW (3)`; older builds keep the legacy path.
   `Opaque` and `Transparent` reset the system backdrop (`DWMSBT_AUTO`) so switching back to the
   opaque fallback at runtime does not leave Acrylic behind.
3. **Drag-out to Explorer** (`src/drag_source.rs` new; hooks in `src/window.rs`,
   `src/events.rs`, `src/gpui_windows.rs`; `Cargo.toml` adds `Win32_System_Com_Marshal`; spec 015
   contracts/drag-out-windows.md). gpui-pre 0.3.14 can promote an internal drag to a native
   one (`external_drag_payload`), but its Windows backend does not implement
   `start_external_drag`. The patch returns `true` from `can_start_external_drag`, stores the
   paths and posts `WM_DIVIDER_DRAG_OUT` (OLE's modal loop must not start inside GPUI's event
   dispatch); the window procedure runs `SHDoDragDrop` with a data object offering `CF_HDROP`
   and "Preferred DropEffect" = copy, keeping the shell's private `HGLOBAL` formats (drag
   image), then sends `FileDropEvent::Ended`. The data object supports
   `IDataObjectAsyncCapability` and forwards `IMarshal` to the free-threaded marshaler.
   Files may still be downloading: the application writes `.pending` beside each path
   (`.failed` with the reason on failure); `GetData(CF_HDROP)` waits up to 30 min in an async
   operation (pumping messages when it runs on the UI thread) and at most 1 s otherwise, then
   refuses; a drag that ended without a drop after such a refusal writes `.late` beside the
   paths for the application to report. The window's own drop target uses the known paths
   instead of asking the data object. Debug logging (`log::debug!`, prefix `drag-out:`) records
   the path Explorer takes until the owner spike (spec 015 T028–T029) confirms it.

`publish = false` was set and the packaging leftovers (`Cargo.toml.orig`, `Cargo.lock`,
`.cargo-ok`) were dropped.

### Refreshing

When gpui-kit moves to a new `gpui-pre`: copy the new `gpui-pre-windows` from the cargo
registry over this directory, re-apply the three patches (they are marked; patch 3 is mostly the
new `drag_source.rs`), keep the version equal to the one gpui-kit pins, then run
`scripts/xwin.sh clippy -p gpui-pre-windows -p divider-desktop`.
