#!/usr/bin/env bash
# Writes text stubs (.tbd) of the macOS frameworks the daemon links for
# `cargo zigbuild --target *-apple-darwin` on Linux, which has no Apple SDK: Security and
# CoreFoundation since spec 010 (rustls-native-certs → security-framework), CoreServices and more
# of CoreFoundation since spec 015 (notify's FSEvents backend → objc2-core-services,
# objc2-core-foundation). The stubs only name the exported symbols; the real frameworks are bound
# by dyld on the Mac.
# Symbols = every extern item those crates in the lockfile declare: `pub fn`/`pub static` of the
# -sys crates and the objc2 crates' inner `fn Name`/`static kName` (C names start with a capital
# or `k`, so Rust method names stay out; unused names in a stub are harmless).
# Usage: SDKROOT="$(scripts/macos-sdk-stubs.sh)" MACOSX_DEPLOYMENT_TARGET=13.0 \
#          cargo zigbuild --release -p divider-cli --target aarch64-apple-darwin
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/dev-env.sh"
cd "$here/.."
cargo fetch --quiet
src="$CARGO_HOME/registry/src"
crate_dir() {
  local v
  v="$(cargo metadata --format-version 1 --locked 2>/dev/null |
    jq -r --arg n "$1" '[.packages[] | select(.name == $n) | .version] | max_by(split(".") | map(tonumber))')"
  [ -n "$v" ] && [ "$v" != null ] || { echo "macos-sdk-stubs.sh: $1 not in the lockfile" >&2; exit 1; }
  ls -d "$src"/*/"$1-$v" | head -1
}
sdk="$DIVIDER_ROOT/.dev/cache/macos-sdk-stubs"
# cargo-zigbuild adds -I/-L for these under $SDKROOT; empty, they only silence a linker warning.
mkdir -p "$sdk/usr/include" "$sdk/usr/lib"
stub() { # <framework> <crate>…
  local fw="$1" crate syms=""
  shift
  for crate in "$@"; do
    syms+="$(grep -rhoE 'pub (fn|static( mut)?) [A-Za-z_][A-Za-z0-9_]*|(^|[^A-Za-z0-9_])(fn [A-Z]|static (mut )?k)[A-Za-z0-9_]*' \
      "$(crate_dir "$crate")/src" | awk '{print "_" $NF}')"$'\n'
  done
  syms="$(printf '%s' "$syms" | grep . | sort -u | paste -sd, - | sed 's/,/, /g')"
  mkdir -p "$sdk/System/Library/Frameworks/$fw.framework"
  cat > "$sdk/System/Library/Frameworks/$fw.framework/$fw.tbd" <<EOF
--- !tapi-tbd
tbd-version:     4
targets:         [ x86_64-macos, arm64-macos, arm64e-macos ]
install-name:    '/System/Library/Frameworks/$fw.framework/Versions/A/$fw'
current-version: 1
exports:
  - targets:         [ x86_64-macos, arm64-macos, arm64e-macos ]
    symbols:         [ $syms ]
...
EOF
}
stub Security security-framework-sys
stub CoreFoundation core-foundation-sys objc2-core-foundation
stub CoreServices objc2-core-services
echo "$sdk"
