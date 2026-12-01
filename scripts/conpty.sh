#!/usr/bin/env bash
# Puts Microsoft's ConPTY build (conpty.dll + OpenConsole.exe, MIT) next to a Windows divider.exe
# (specs/007-windows-host research R9). Downloads the pinned NuGet package once into
# $DIVIDER_ROOT/.dev/cache/conpty, verifies the package and both files, copies them with the licence.
# Usage: scripts/conpty.sh <dest-dir> <x64|arm64>
# The file hashes must match divider-core/src/conpty.rs (the daemon refuses any other pair).
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/dev-env.sh"
dest="${1:?usage: conpty.sh <dest-dir> <x64|arm64>}"
arch="${2:?usage: conpty.sh <dest-dir> <x64|arm64>}"

version=1.25.261109001
pkg_sha=3d77f535df848e44225c2a8912ac844fecb23f3057732b639f3034b587496f09
case "$arch" in
  x64)
    dll_sha=e971856f89748dc3b458125e9afdd79b5e9574a7c937676116d3cbbd3b71f492
    host_sha=b17e48b07ef153b420f0a6e178bacd31fb4c3390e21ae746586213fc0719a775
    ;;
  arm64)
    dll_sha=3608cef830a1c4fbbf3981594ad3f64ebe2df6db98fe43a48a4ca7d2875d8959
    host_sha=c04334f450b5731930b63a28ac4da8a058367242dbcf2fb9b323ea25e5a23252
    ;;
  *) echo "conpty.sh: arch must be x64 or arm64" >&2; exit 2 ;;
esac

cache="$DIVIDER_ROOT/.dev/cache/conpty"
nupkg="$cache/conpty.$version.nupkg"
mkdir -p "$cache"
if [ ! -f "$nupkg" ]; then
  curl -fsSL -o "$nupkg.part" \
    "https://www.nuget.org/api/v2/package/Microsoft.Windows.Console.ConPTY/$version"
  mv "$nupkg.part" "$nupkg"
fi
echo "$pkg_sha  $nupkg" | sha256sum -c --quiet -
if [ ! -f "$cache/LICENSE" ]; then
  curl -fsSL -o "$cache/LICENSE.part" https://raw.githubusercontent.com/microsoft/terminal/main/LICENSE
  mv "$cache/LICENSE.part" "$cache/LICENSE"
fi

mkdir -p "$dest"
unzip -p "$nupkg" "runtimes/win-$arch/native/conpty.dll" > "$dest/conpty.dll"
unzip -p "$nupkg" "build/native/runtimes/$arch/OpenConsole.exe" > "$dest/OpenConsole.exe"
echo "$dll_sha  $dest/conpty.dll" | sha256sum -c --quiet -
echo "$host_sha  $dest/OpenConsole.exe" | sha256sum -c --quiet -
{
  echo "conpty.dll and OpenConsole.exe: Microsoft.Windows.Console.ConPTY $version"
  echo "(https://github.com/microsoft/terminal), redistributed under the MIT licence:"
  echo
  cat "$cache/LICENSE"
} > "$dest/CONPTY-LICENSE.txt"
echo "ConPTY $version ($arch) -> $dest"
