#!/usr/bin/env bash
# Cross-builds for Windows (x86_64-pc-windows-msvc, or $XWIN_TARGET such as
# aarch64-pc-windows-msvc) from Linux with cargo-xwin.
# Usage: scripts/xwin.sh <cargo subcommand> [args...]
#   e.g. scripts/xwin.sh clippy -p divider-desktop -- -D warnings
#        scripts/xwin.sh build --release -p divider-desktop
#        XWIN_TARGET=aarch64-pc-windows-msvc scripts/xwin.sh build --release -p divider-cli
# Needs: cargo-xwin, Zig 0.17 on PATH (or $ZIG).
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# libghostty-vt: link the official prebuilt Windows (GNU-ABI) library with lld instead of a
# Zig source build against the MSVC SDK (ghostty-vt-sys README, "MSVC targets").
export GHOSTTY_VT_PREBUILT_MSVC=1
# gpui-pre embeds its Windows manifest through embed-resource; see scripts/zig-windres.
export RC_x86_64_pc_windows_msvc="$here/zig-windres"
export RC_aarch64_pc_windows_msvc="$here/zig-windres"
# C dependencies (ring for rustls/rcgen, spec 010) build with zig cc; see scripts/zig-cc-msvc.
# cargo-xwin sets CC_<target_with_underscores>=clang-cl, which this VPS lacks; cc-rs reads the
# dashed form first, which bash cannot export, hence `env`.
cc=()
for t in x86_64-pc-windows-msvc aarch64-pc-windows-msvc; do
  cc+=("CC_$t=$here/zig-cc-msvc" "AR_$t=$here/zig-ar")
done
cmd="$1"; shift
exec env "${cc[@]}" cargo xwin "$cmd" --target "${XWIN_TARGET:-x86_64-pc-windows-msvc}" "$@"
