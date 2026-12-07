#!/usr/bin/env bash
# Tests scripts/install.sh against a local fake release, offline and without cargo
# (specs/023-github-releases/contracts/install-scripts.md "Tests"); parses scripts/install.ps1
# when pwsh exists.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/dev-env.sh"
repo="$(git -C "$here/.." rev-parse --show-toplevel)"
command -v rsign >/dev/null || { echo "install-test: install rsign2" >&2; exit 1; }

work="$(mktemp -d)"
keys="${XDG_RUNTIME_DIR:-$HOME/.cache}/divider-install-test.$$"
trap 'rm -rf "$work" "$keys"' EXIT
mkdir -p "$keys"
fail() { echo "install-test: FAIL: $*" >&2; exit 1; }
ok() { echo "install-test: ok: $*"; }

rsign generate -W -p "$keys/primary.pub" -s "$keys/primary.key" >/dev/null
pub="$(sed -n 2p "$keys/primary.pub")"
export DIVIDER_RELEASE_PUBKEY="$pub"
commit="$(git -C "$repo" rev-parse HEAD)"
v=0.0.1-preview.7
tag="v$v"

# A dist tree whose host files are shell stubs printing the version.
dist="$work/dist"
for p in linux-x86_64 linux-aarch64 macos-aarch64 macos-x86_64; do
  mkdir -p "$dist/host-$p"
  printf '#!/bin/sh\necho "divider %s"\n' "$v" >"$dist/host-$p/divider"
done
for a in x86_64 aarch64; do
  mkdir -p "$dist/host-windows-$a"
  for f in divider.exe conpty.dll OpenConsole.exe CONPTY-LICENSE.txt; do
    printf 'fake %s\n' "$f" >"$dist/host-windows-$a/$f"
  done
done
mkdir -p "$dist/desktop-windows-x86_64"
printf 'fake launcher\n' >"$dist/desktop-windows-x86_64/Divider.exe"
printf 'fake desktop\n' >"$dist/desktop-windows-x86_64/divider-desktop.exe"
printf 'version=%s\ncommit=%s\nchannel=preview\n' "$v" "$commit" >"$dist/BUILD"
"$here/release.sh" github --dist "$dist" --out "$work/out" --repo OpenWave-AppWave/Divider \
  --tag "$tag" --keys "$keys" >/dev/null

# The release layout DIVIDER_INSTALL_BASE reads.
base="$work/base"
mkdir -p "$base/download"
cp -R "$work/out/assets" "$base/download/$tag"
: >"$base/latest"
python3 - "$base/releases.json" "$tag" <<'PY'
import json, sys
out, tag = sys.argv[1:]
signed = [{"name": "manifest.json"}, {"name": "manifest.json.minisig"}]
releases = [
    {"tag_name": "v0.0.9-preview.99", "name": "draft", "draft": True, "prerelease": True, "assets": signed},
    {"tag_name": "v0.0.8-preview.1", "name": "no list", "draft": False, "prerelease": True,
     "assets": [{"name": "manifest.json"}]},
    {"tag_name": "nightly", "name": "x", "draft": False, "prerelease": True, "assets": signed},
    {"tag_name": tag, "name": "Divider " + tag[1:], "draft": False, "prerelease": True,
     "author": {"login": "x"}, "assets": signed + [{"name": "host-linux-x86_64-divider"}],
     "body": "says \"name\": \"manifest.json\" and \"draft\": false"},
    {"tag_name": "v0.0.1-preview.3", "name": "old", "draft": False, "prerelease": True, "assets": signed},
]
json.dump(releases, open(out, "w"))
PY

# install.sh with the test key, and minisign played by rsign.
script="$work/install.sh"
sed "s|^KEY_PRIMARY=.*|KEY_PRIMARY=$pub|" "$repo/scripts/install.sh" >"$script"
grep -q "^KEY_PRIMARY=$pub$" "$script" || fail "key substitution"
cat >"$work/minisign" <<'SH'
#!/bin/sh
# minisign -V -P KEY -m FILE -x SIG  ->  rsign verify -P KEY -x SIG FILE
while [ $# -gt 0 ]; do
  case "$1" in
    -P) k="$2"; shift ;;
    -m) m="$2"; shift ;;
    -x) x="$2"; shift ;;
  esac
  shift
done
exec rsign verify -P "$k" -x "$x" "$m"
SH
chmod 755 "$work/minisign"
rsign_dir="$(dirname "$(command -v rsign)")"

run() { # home path-prefix [env…]: runs the copy, output in $work/log
  local h="$1" prefix="$2"; shift 2
  env -i HOME="$h" TMPDIR="$TMPDIR" PATH="$prefix:/usr/bin:/bin:$rsign_dir" "$@" \
    DIVIDER_INSTALL_BASE="file://$base" DIVIDER_INSTALL_MINISIGN="$work/minisign" \
    sh "$script" >"$work/log" 2>&1
}
snapshot() { (cd "$1" && find .divider/bin .local/bin 2>/dev/null | sort; for l in .local/bin/*; do [ -L "$l" ] && readlink "$l"; done) || true; }

h="$work/h1"
mkdir -p "$h"
run "$h" "$h/.local/bin" || fail "fresh install: $(cat "$work/log")"
sum="$(sha256sum "$dist/host-linux-aarch64/divider" "$dist/host-linux-x86_64/divider" | awk '{ print $1 }')"
id=""
for s in $sum; do
  [ -x "$h/.divider/bin/$v-${s:0:16}/divider" ] && id="$v-${s:0:16}"
done
[ -n "$id" ] || fail "no install dir: $(ls -R "$h/.divider" 2>&1)"
for n in divider dv; do
  [ "$(readlink "$h/.local/bin/$n")" = "$h/.divider/bin/$id/divider" ] || fail "link $n"
done
[ "$("$h/.local/bin/divider" --version)" = "divider $v" ] || fail "linked divider"
grep -q "Divider $v installed: ~/.local/bin/divider" "$work/log" || fail "output: $(cat "$work/log")"
! grep -q "Add ~/.local/bin to PATH" "$work/log" || fail "PATH hint while on PATH"
ok "fresh install: ~/.divider/bin/<id>/divider, divider and dv links (preview picked from the list)"

before="$(snapshot "$h")"
run "$h" "$h/.local/bin" || fail "second run: $(cat "$work/log")"
[ "$before" = "$(snapshot "$h")" ] || fail "second run changed files"
ok "second run reuses the install and keeps the links"

h="$work/h2"
mkdir -p "$h/.local/bin" "$work/otherbin"
echo foreign >"$h/.local/bin/divider"
printf '#!/bin/sh\n' >"$work/otherbin/dv"
chmod 755 "$work/otherbin/dv"
run "$h" "$h/.local/bin:$work/otherbin" || fail "foreign: $(cat "$work/log")"
[ "$(cat "$h/.local/bin/divider")" = foreign ] || fail "foreign file replaced"
# shellcheck disable=SC2088 # literal text
grep -q "~/.local/bin/divider is not Divider's" "$work/log" || fail "foreign message: $(cat "$work/log")"
[ ! -e "$h/.local/bin/dv" ] || fail "dv linked although another dv is on PATH"
ok "a foreign ~/.local/bin/divider is left alone; no dv link when another dv exists"

h="$work/h3"
mkdir -p "$h"
run "$h" "/nonexistent" || fail "no PATH: $(cat "$work/log")"
grep -q "Add ~/.local/bin to PATH" "$work/log" || fail "no PATH hint: $(cat "$work/log")"
ok "PATH without ~/.local/bin prints the hint"

h="$work/h4"
mkdir -p "$h"
if run "$h" "$h/.local/bin" DIVIDER_CHANNEL=stable; then fail "stable without a stable release"; fi
grep -q "divider install: No stable release on GitHub yet" "$work/log" || fail "stable: $(cat "$work/log")"
[ ! -e "$h/.divider" ] || fail "stable failure wrote ~/.divider"
ok "DIVIDER_CHANNEL=stable without a stable release stops"

# Tamper cases: each in a fresh base copy and home; nothing may be installed.
good="$base"
resign() { # manifest comment
  rsign sign -W -s "$keys/primary.key" -t "$2" -x "$1.minisig" "$1" >/dev/null
}
published="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["published"])' "$good/download/$tag/manifest.json")"
tamper() { # name expected-text latest-tag edit-commands
  local name="$1" want="$2" latest="$3" t="$work/t-$1"
  shift 3
  cp -R "$good" "$t"
  printf '%s\n' "$latest" >"$t/latest"
  (cd "$t/download" && eval "$*")
  base="$t"
  h="$work/home-$name"
  mkdir -p "$h"
  if run "$h" "$h/.local/bin"; then fail "tamper $name was installed"; fi
  base="$good"
  grep -q "$want" "$work/log" || fail "tamper $name: $(cat "$work/log")"
  [ -z "$(snapshot "$h")" ] || fail "tamper $name wrote: $(snapshot "$h")"
}
m="$tag/manifest.json"
f="$tag/host-linux-aarch64-divider"
[ "$(uname -m)" = x86_64 ] && f="$tag/host-linux-x86_64-divider"
tamper signature "not signed by Divider" "$tag" "sed -i 's/\"notes\": \"/\"notes\": \"x/' $m"
tamper sha256 "does not match its fingerprint" "$tag" "sed -i 's/divider/DIVIDER/' $f"
tamper size "is larger than expected" "$tag" "echo extra >> $f"
tamper version "carries the list of another version" "v0.0.1-preview.9" "cp -r $tag v0.0.1-preview.9"
tamper comment "another release list" "$tag" "resign $m 'divider preview 9.9.9 $published'"
tamper url "outside the release" "$tag" \
  "sed -i 's|releases/download/$tag/host-linux|releases/download/v0.0.1-preview.3/host-linux|' $m && resign $m 'divider preview $v $published'"
ok "tampered list, hash, size, version, comment and URL stop with nothing installed"

if command -v pwsh >/dev/null; then
  pwsh -NoProfile -Command "\$e=\$null; [void][System.Management.Automation.Language.Parser]::ParseFile('$repo/scripts/install.ps1',[ref]\$null,[ref]\$e); if (\$e) { \$e; exit 1 }" ||
    fail "install.ps1 does not parse"
  ok "install.ps1 parses"
else
  echo "install-test: pwsh not found; install.ps1 not parsed"
fi
echo "install-test: all passed"
