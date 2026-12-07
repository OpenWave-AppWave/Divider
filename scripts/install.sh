#!/bin/sh
# Installs the Divider CLI and TUI from GitHub Releases on Linux or macOS
# (specs/023-github-releases/contracts/install-scripts.md):
#
#   curl -fsSL https://raw.githubusercontent.com/OpenWave-AppWave/Divider/main/scripts/install.sh | sh
#
# DIVIDER_CHANNEL=stable|preview picks the channel; unset = the newest stable release, else the
# newest preview. The release list is verified with Divider's release key (a pinned minisign
# does the check) and the binary with its SHA-256 from that list; nothing is installed otherwise.
# Test-only: DIVIDER_INSTALL_BASE=file:///dir (a local copy of the release layout) and, only
# together with it, DIVIDER_INSTALL_MINISIGN=<program with minisign's -V -P -m -x interface>.
set -eu

REPO=OpenWave-AppWave/Divider
# The keys of crates/divider-client/src/update/keys.rs (release.sh github refuses otherwise).
KEY_PRIMARY=RWQjQmKL5oMu+WCp0X3DjE1w3A1wxCxbFHFH2ZL2GweW6qCbE1oypywV
KEY_BACKUP=RWQelUK2d0Joabq7scibGrBWiIoq07u49oKQJLWv7SJDte+x2RZBffGD
MINISIGN_LINUX_URL=https://github.com/jedisct1/minisign/releases/download/0.12/minisign-0.12-linux.tar.gz
MINISIGN_LINUX_SHA256=9a599b48ba6eb7b1e80f12f36b94ceca7c00b7a5173c95c3efc88d9822957e73
MINISIGN_MACOS_URL=https://github.com/jedisct1/minisign/releases/download/2.0.0/minisign-2.0.0-macos.zip
MINISIGN_MACOS_SHA256=011dbff0f96b630907b0e2b21f82219eeeff535c0798073384f61e1541922c86
DOWNLOAD="https://github.com/$REPO/releases/download/"
TAG_RE='^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-preview\.[1-9][0-9]*)?$'

die() {
  echo "divider install: $*" >&2
  exit 1
}

need() {
  command -v "$1" >/dev/null 2>&1 || die "$1 is required; install it and run this again"
}

sha256() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{ print $1 }'
  else
    shasum -a 256 "$1" | awk '{ print $1 }'
  fi
}

# HH:MM of Unix time $1 (GNU or BSD date), or "later".
clock() {
  date -d "@$1" +%H:%M 2>/dev/null || date -r "$1" +%H:%M 2>/dev/null || echo later
}

# fetch URL OUT MAX: https only; release files come from DIVIDER_INSTALL_BASE in tests.
fetch() {
  case "$1" in
    "$DOWNLOAD"*)
      if [ -n "$base" ]; then
        src="$base/download/${1#"$DOWNLOAD"}"
        [ -f "$src" ] || die "cannot download $1"
        [ "$(wc -c <"$src")" -le "$3" ] || die "$1 is larger than expected"
        cp "$src" "$2"
        return
      fi
      ;;
  esac
  status=0
  curl -fsSL --proto '=https' --proto-redir '=https' --max-filesize "$3" -o "$2" -- "$1" || status=$?
  case "$status" in
    0) ;;
    63) die "$1 is larger than expected" ;;
    *) die "cannot download $1" ;;
  esac
}

# The newest stable tag, or empty when GitHub has no stable release.
stable_tag() {
  if [ -n "$base" ]; then
    tr -d ' \r\n' <"$base/latest"
    return
  fi
  out=$(curl -sS --proto '=https' --max-time 60 -o /dev/null -w '%{http_code} %{redirect_url}' \
    "https://github.com/$REPO/releases/latest") || die "cannot reach github.com"
  code=${out%% *}
  location=${out#* }
  case "$code" in
    302) ;;
    403 | 429) die "GitHub's limit for anonymous requests from this network is reached; try again later" ;;
    *) die "github.com answered $code" ;;
  esac
  case "$location" in
    "https://github.com/$REPO/releases/tag/"*) echo "${location#"https://github.com/$REPO/releases/tag/"}" ;;
    "https://github.com/$REPO/releases") echo "" ;;
    *) die "github.com answered an unexpected address" ;;
  esac
}

# The highest-version published release that carries a signed list, or empty.
preview_tag() {
  list="$tmp/releases.json"
  if [ -n "$base" ]; then
    cp "$base/releases.json" "$list"
  else
    code=$(curl -sS --proto '=https' --proto-redir '=https' -L --max-time 60 --max-filesize 4194304 \
      -D "$tmp/headers" -o "$list" -w '%{http_code}' \
      -H 'Accept: application/vnd.github+json' -H 'X-GitHub-Api-Version: 2022-11-28' \
      "https://api.github.com/repos/$REPO/releases?per_page=10") || die "cannot reach api.github.com"
    case "$code" in
      200) ;;
      403 | 429)
        reset=$(tr -d '\r' <"$tmp/headers" | awk -F': *' 'tolower($1) == "x-ratelimit-reset" { v = $2 } END { print v }')
        when=later
        [ -z "$reset" ] || when=$(clock "$reset")
        [ "$when" = later ] || when="after $when"
        die "GitHub's limit for anonymous requests from this network is reached; try again $when"
        ;;
      *) die "api.github.com answered $code" ;;
    esac
  fi
  tr -d '\r\n' <"$list" | awk '{ sub(/^[ \t]*/, ""); print substr($0, 1, 1) }' | grep -q '^\[' ||
    die "GitHub returned an unexpected release list"
  # One line per "tag_name", "draft" and "name" key (keys inside strings are escaped and
  # never match), then: tags of non-draft releases with both list assets, highest first.
  tr -d '\r\n' <"$list" |
    awk '{ s = $0; gsub(/"(tag_name|draft|name)"[ \t]*:/, "\n&", s); print s }' |
    awk -v re="$TAG_RE" '
      function str(l) { sub(/^"[a-z_]+"[ \t]*:[ \t]*"/, "", l); sub(/".*/, "", l); return l }
      function flush() {
        if (tag ~ re && draft == "false" && m && s) {
          split(substr(tag, 2), p, /[.-]/)
          key = sprintf("%09d%09d%09d%d%09d", p[1], p[2], p[3], (p[5] == "") ? 1 : 0, p[5] + 0)
          if (key > best) { best = key; out = tag }
        }
        tag = ""; draft = ""; m = 0; s = 0
      }
      /^"tag_name"/ { flush(); tag = str($0); next }
      /^"draft"/ { draft = ($0 ~ /^"draft"[ \t]*:[ \t]*true/) ? "true" : "false"; next }
      /^"name"/ { v = str($0); if (v == "manifest.json") m = 1; if (v == "manifest.json.minisig") s = 1 }
      END { flush(); print out }'
}

# A top-level field of the canonical (two-space indented) release list.
field() {
  awk -v k="$1" 'index($0, "  \"" k "\": ") == 1 {
    v = substr($0, length(k) + 7); sub(/,$/, "", v); gsub(/^"|"$/, "", v); print v; exit }' "$tmp/manifest.json"
}

# url, size and sha256 of the host package's `divider` for platform $1.
host_file() {
  awk -v want="$1" '
    function val(l) { sub(/^ *"[a-z0-9_]+": */, "", l); sub(/,$/, "", l); gsub(/^"|"$/, "", l); return l }
    /^      "kind": / { kind = val($0) }
    /^      "platform": / { plat = val($0) }
    /^          "path": / { path = val($0); url = ""; size = "" }
    /^          "url": / { url = val($0) }
    /^          "size": / { size = val($0) }
    /^          "sha256": / {
      if (kind == "host" && plat == want && path == "divider") { print url; print size; print val($0); exit }
    }' "$tmp/manifest.json"
}

minisign_bin() {
  if [ -n "$base" ] && [ -n "${DIVIDER_INSTALL_MINISIGN:-}" ]; then
    echo "$DIVIDER_INSTALL_MINISIGN"
    return
  fi
  case "$os" in
    Linux)
      curl -fsSL --proto '=https' --proto-redir '=https' -o "$tmp/minisign.tar.gz" "$MINISIGN_LINUX_URL" ||
        die "cannot download minisign"
      [ "$(sha256 "$tmp/minisign.tar.gz")" = "$MINISIGN_LINUX_SHA256" ] || die "minisign does not match its fingerprint"
      tar -xzf "$tmp/minisign.tar.gz" -C "$tmp" "minisign-linux/$arch/minisign" || die "cannot unpack minisign"
      echo "$tmp/minisign-linux/$arch/minisign"
      ;;
    Darwin)
      curl -fsSL --proto '=https' --proto-redir '=https' -o "$tmp/minisign.zip" "$MINISIGN_MACOS_URL" ||
        die "cannot download minisign"
      [ "$(sha256 "$tmp/minisign.zip")" = "$MINISIGN_MACOS_SHA256" ] || die "minisign does not match its fingerprint"
      unzip -q -o "$tmp/minisign.zip" minisign -d "$tmp/minisign-macos" || die "cannot unpack minisign"
      chmod 755 "$tmp/minisign-macos/minisign"
      echo "$tmp/minisign-macos/minisign"
      ;;
  esac
}

link() { # name target id
  l="$HOME/.local/bin/$1"
  if [ -L "$l" ]; then
    case "$(readlink "$l")" in
      "$HOME/.divider/"*)
        ln -s "$2" "$l.tmp.$$" && mv -f "$l.tmp.$$" "$l"
        return
        ;;
    esac
  fi
  if [ -e "$l" ] || [ -L "$l" ]; then
    # shellcheck disable=SC2088 # literal text
    echo "~/.local/bin/$1 is not Divider's; run ~/.divider/bin/$3/divider or remove that file"
    return
  fi
  if [ "$1" = dv ] && command -v dv >/dev/null 2>&1; then
    return
  fi
  ln -s "$2" "$l"
}

main() {
  need curl
  need uname
  need mktemp
  need awk
  command -v sha256sum >/dev/null 2>&1 || command -v shasum >/dev/null 2>&1 || die "sha256sum or shasum is required"
  base=""
  if [ -n "${DIVIDER_INSTALL_BASE:-}" ]; then
    case "$DIVIDER_INSTALL_BASE" in
      file://*) base=${DIVIDER_INSTALL_BASE#file://} ;;
      *) die "DIVIDER_INSTALL_BASE must be a file:// address" ;;
    esac
  fi
  os=$(uname -s)
  arch=$(uname -m)
  case "$os $arch" in
    "Linux x86_64") platform=linux-x86_64 arch=x86_64 ;;
    "Linux aarch64" | "Linux arm64") platform=linux-aarch64 arch=aarch64 ;;
    "Darwin x86_64") platform=macos-x86_64 ;;
    "Darwin arm64") platform=macos-aarch64 ;;
    *) die "no Divider build for $os $arch" ;;
  esac
  case "$os" in
    Linux) need tar ;;
    Darwin) need unzip ;;
  esac
  case "${DIVIDER_CHANNEL:-}" in
    "" | stable | preview) ;;
    *) die "DIVIDER_CHANNEL must be stable or preview" ;;
  esac

  tmp=$(mktemp -d)
  staging=""
  trap 'rm -rf "$tmp"; [ -z "$staging" ] || rm -rf "$staging"' EXIT
  trap 'exit 1' INT TERM

  tag=""
  if [ "${DIVIDER_CHANNEL:-}" != preview ]; then
    tag=$(stable_tag)
    if [ -z "$tag" ] && [ "${DIVIDER_CHANNEL:-}" = stable ]; then
      die "No stable release on GitHub yet"
    fi
  fi
  if [ -z "$tag" ]; then
    tag=$(preview_tag)
    [ -n "$tag" ] || die "No release on GitHub yet"
  fi
  printf '%s\n' "$tag" | grep -Eq "$TAG_RE" || die "release tag $tag is not a Divider version"
  version=${tag#v}
  case "$version" in
    *-preview.*) channel=preview ;;
    *) channel=stable ;;
  esac

  fetch "$DOWNLOAD$tag/manifest.json" "$tmp/manifest.json" 1048576
  fetch "$DOWNLOAD$tag/manifest.json.minisig" "$tmp/manifest.json.minisig" 4096
  minisign=$(minisign_bin)
  verified=$("$minisign" -V -P "$KEY_PRIMARY" -m "$tmp/manifest.json" -x "$tmp/manifest.json.minisig" 2>&1) ||
    verified=$("$minisign" -V -P "$KEY_BACKUP" -m "$tmp/manifest.json" -x "$tmp/manifest.json.minisig" 2>&1) ||
    die "the release list is not signed by Divider"
  comment=$(printf '%s\n' "$verified" | sed -n 's/^Trusted comment: //p')

  [ "$(field format)" = 1 ] || die "the release list has an unknown format"
  [ "$(field product)" = divider ] || die "the release list is not for Divider (product)"
  [ "$(field channel)" = "$channel" ] || die "the release list is for another channel (channel)"
  [ "$(field version)" = "$version" ] || die "release $tag carries the list of another version (version)"
  [ "$comment" = "divider $channel $version $(field published)" ] ||
    die "the signature belongs to another release list (trusted comment)"

  # shellcheck disable=SC2046 # three words: url, size, sha256
  set -- $(host_file "$platform")
  [ $# -eq 3 ] || die "release $version has no package for $platform"
  url=$1 size=$2 sum=$3
  case "$url" in
    "$DOWNLOAD$tag/"*) ;;
    *) die "the release list names a file outside the release: $url" ;;
  esac
  fetch "$url" "$tmp/divider" "$size"
  if [ "$(wc -c <"$tmp/divider" | tr -d ' ')" != "$size" ] || [ "$(sha256 "$tmp/divider")" != "$sum" ]; then
    rm -f "$tmp/divider"
    die "divider does not match its fingerprint"
  fi

  id="$version-$(printf '%s' "$sum" | cut -c1-16)"
  bin="$HOME/.divider/bin"
  [ -d "$HOME/.divider" ] || mkdir -m 700 "$HOME/.divider"
  [ -d "$bin" ] || mkdir -m 700 "$bin"
  dest="$bin/$id"
  if ! { [ -f "$dest/divider" ] && [ "$(sha256 "$dest/divider")" = "$sum" ]; }; then
    staging="$bin/.tmp.$$-install"
    rm -rf "$staging"
    mkdir "$staging"
    cp "$tmp/divider" "$staging/divider"
    chmod 755 "$staging/divider"
    if [ -e "$dest" ]; then
      rm -rf "$staging" # another installer won: use theirs
    else
      mv "$staging" "$dest"
    fi
    staging=""
  fi
  out=$("$dest/divider" --version 2>&1) || out="$out (failed)"
  case "$out" in
    *"$version"*) ;;
    *) die "the downloaded divider does not run on this machine: $out" ;;
  esac

  mkdir -p "$HOME/.local/bin"
  link divider "$dest/divider" "$id"
  link dv "$dest/divider" "$id"
  case ":$PATH:" in
    *":$HOME/.local/bin:"*) ;;
    *) echo "Add ~/.local/bin to PATH, e.g. echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.profile" ;;
  esac
  echo "Divider $version installed: ~/.local/bin/divider"
  echo "Updates: $channel channel from GitHub; divider update keeps it current."
}

main "$@"
