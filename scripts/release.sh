#!/usr/bin/env bash
# Builds every target, writes and signs the update feed (spec 013 contracts/release.md), or a
# GitHub release from a dist tree (spec 023 contracts/github-release.md).
#
#   scripts/release.sh [all|build|publish] --channel stable|preview
#                      [--feed DIR] [--keys DIR] [--dist DIR] [--desktop-exe FILE] [--clean]
#   scripts/release.sh keygen [--keys DIR]
#   scripts/release.sh tag-version <tag> [--published FILE]
#   scripts/release.sh tag-version --head
#   scripts/release.sh github --dist DIR --out DIR --repo OWNER/NAME --tag TAG
#                      [--published FILE] [--keys DIR]
#
# --clean deletes each target's release dir after copying its files (small disks).
# --published FILE: lines "<tag> <true|false>" (tag and pre-release flag of published releases).
# XWIN_ARM64=1 also builds the Windows arm64 host. Test-only variables: DIVIDER_RELEASE_PUBKEY
# (verify with this key instead of keys.rs), DIVIDER_RELEASE_REPO (another git checkout),
# DIVIDER_BACKUP_PASSWORD (keygen without a terminal).
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/dev-env.sh"
repo="${DIVIDER_RELEASE_REPO:-$(git -C "$here/.." rev-parse --show-toplevel)}"
die() { echo "release: $*" >&2; exit 1; }

cmd=all
case "${1:-}" in all|build|publish|keygen|tag-version|github) cmd="$1"; shift ;; esac
channel=""
feed="$DIVIDER_ARTIFACTS/feed"
keys="${DIVIDER_RELEASE_KEYS:-$HOME/.config/divider-release}"
dist=""
desktop_exe=""
clean=0
out=""
gh_repo=""
tag=""
tag_arg=""
published_file=""
head=0
while [ $# -gt 0 ]; do
  case "$1" in
    --channel) channel="${2:?}"; shift 2 ;;
    --feed) feed="${2:?}"; shift 2 ;;
    --keys) keys="${2:?}"; shift 2 ;;
    --dist) dist="${2:?}"; shift 2 ;;
    --desktop-exe) desktop_exe="${2:?}"; shift 2 ;;
    --clean) clean=1; shift ;;
    --out) out="${2:?}"; shift 2 ;;
    --repo) gh_repo="${2:?}"; shift 2 ;;
    --tag) tag="${2:?}"; shift 2 ;;
    --published) published_file="${2:?}"; shift 2 ;;
    --head) head=1; shift ;;
    *)
      if [ "$cmd" = tag-version ] && [ -z "$tag_arg" ] && [ "${1#-}" = "$1" ]; then
        tag_arg="$1"; shift
      else
        die "unknown option $1 (see the header of scripts/release.sh)"
      fi
      ;;
  esac
done
feed="$(realpath -m "$feed")"
keys="$(realpath -m "$keys")"

inside_repo() { # path → true when inside this checkout or the main one
  local p="$1" top
  for top in "$(realpath -m "$repo")" "$(realpath -m "$DIVIDER_ROOT")"; do
    case "$p/" in "$top"/*) return 0 ;; esac
  done
  return 1
}

signer() {
  if command -v rsign >/dev/null; then echo rsign
  elif command -v minisign >/dev/null; then echo minisign
  else die "install rsign2 (cargo install --root .dev/cargo-home rsign2)"
  fi
}

# ---------------------------------------------------------------- keygen
if [ "$cmd" = keygen ]; then
  inside_repo "$keys" && die "$keys is inside the repository; keys must live outside it"
  [ -e "$keys/primary.key" ] || [ -e "$keys/backup.key" ] && die "keys already exist in $keys (never overwritten; rotate with --keys <new dir>)"
  [ "$(signer)" = rsign ] || die "keygen needs rsign (cargo install --root .dev/cargo-home rsign2)"
  mkdir -p "$keys" && chmod 700 "$keys"
  rsign generate -W -p "$keys/primary.pub" -s "$keys/primary.key" -c "divider release primary" >/dev/null
  if [ -n "${DIVIDER_BACKUP_PASSWORD:-}" ]; then
    # rsign reads passwords from a terminal only: give it one.
    python3 - "$keys" <<'PY'
import os, pty, sys, time
keys = sys.argv[1]
pw = os.environ["DIVIDER_BACKUP_PASSWORD"].encode() + b"\n"
pid, fd = pty.fork()
if pid == 0:
    os.execvp("rsign", ["rsign", "generate", "-c", "divider release backup",
                        "-p", keys + "/backup.pub", "-s", keys + "/backup.key"])
for _ in range(2):
    time.sleep(0.7)
    os.write(fd, pw)
while True:
    try:
        if not os.read(fd, 4096):
            break
    except OSError:
        break
_, status = os.waitpid(pid, 0)
sys.exit(os.waitstatus_to_exitcode(status))
PY
  else
    echo "Type a password for the backup key (it signs only a key rotation release):"
    rsign generate -p "$keys/backup.pub" -s "$keys/backup.key" -c "divider release backup"
  fi
  chmod 600 "$keys"/*.key
  p="$(sed -n 2p "$keys/primary.pub")"; b="$(sed -n 2p "$keys/backup.pub")"
  cat <<EOF
Keys written to $keys.
Paste into crates/divider-client/src/update/keys.rs:

pub(crate) const TRUSTED_KEYS: [&str; 2] = [
    "$p",
    "$b",
];

Move backup.key to offline storage and delete it from this machine.
EOF
  exit 0
fi

case "$cmd" in
  tag-version|github) ;;
  *) [ "$channel" = stable ] || [ "$channel" = preview ] || die "--channel stable|preview is required" ;;
esac

# Semantic-version precedence: `newer A B` succeeds when A > B.
newer() {
  python3 - "$1" "$2" <<'PY'
import re, sys
def key(v):
    m = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?", v)
    if not m:
        sys.exit(2)
    core = tuple(int(x) for x in m.group(1, 2, 3))
    pre = m.group(4)
    if pre is None:
        return (core, 1, ())
    ids = tuple((0, int(p), "") if p.isdigit() else (1, 0, p) for p in pre.split("."))
    return (core, 0, ids)
sys.exit(0 if key(sys.argv[1]) > key(sys.argv[2]) else 1)
PY
}

feed_version() { # channel → version in the feed's manifest, or empty
  local m="$feed/$1/manifest.json"
  [ -f "$m" ] && python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$m" || true
}

refuse_old() { # version
  local cur
  cur="$(feed_version "$channel")"
  if [ -n "$cur" ] && ! newer "$1" "$cur"; then
    die "$1 is not newer than $cur on $channel; bump [workspace.package] version"
  fi
}

# A Divider release tag (data-model.md ReleaseTag.name).
tag_re='^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-preview\.([1-9][0-9]*))?$'

published_versions() { # file channel → versions of the channel set (preview: all; stable: releases)
  local t pre
  while read -r t pre _; do
    [[ $t =~ $tag_re ]] || continue
    [ "$2" = preview ] || [ "$pre" = false ] || continue
    echo "${t#v}"
  done <"$1"
}

# ---------------------------------------------------------------- shared release writing
check_dist() { # require-arm64 (1|0): the files of every package dir
  local p
  for p in host-linux-x86_64/divider host-linux-aarch64/divider host-macos-aarch64/divider \
           host-macos-x86_64/divider host-windows-x86_64/divider.exe host-windows-x86_64/conpty.dll \
           host-windows-x86_64/OpenConsole.exe host-windows-x86_64/CONPTY-LICENSE.txt \
           desktop-windows-x86_64/divider-desktop.exe desktop-windows-x86_64/Divider.exe; do
    [ -f "$dist/$p" ] || die "$dist/$p is missing"
  done
  if [ "$1" = 1 ] || [ -d "$dist/host-windows-aarch64" ]; then
    for p in divider.exe conpty.dll OpenConsole.exe CONPTY-LICENSE.txt; do
      [ -f "$dist/host-windows-aarch64/$p" ] || die "$dist/host-windows-aarch64/$p is missing"
    done
  fi
}

trusted_keys() { # the two keys of keys.rs, one per line
  grep -A3 'TRUSTED_KEYS' "$repo/crates/divider-client/src/update/keys.rs" | grep -oE '"RW[A-Za-z0-9+/=]+"' | tr -d '"'
}

signing_setup() { # sets s (signer) and pub (the key signatures must verify with)
  inside_repo "$keys" && die "$keys is inside the repository; keys must live outside it"
  [ -f "$keys/primary.key" ] || die "no signing key in $keys (scripts/release.sh keygen)"
  s="$(signer)"
  if [ -n "${DIVIDER_RELEASE_PUBKEY:-}" ]; then
    pub="$DIVIDER_RELEASE_PUBKEY"
  else
    pub="$(trusted_keys | head -1)"
  fi
  [ -n "$pub" ] || die "no primary public key found in keys.rs"
}

sign_verify() { # manifest sig comment
  if [ "$s" = rsign ]; then
    rsign sign -W -s "$keys/primary.key" -t "$3" -x "$2" "$1" >/dev/null
    rsign verify -q -P "$pub" -x "$2" "$1" >/dev/null 2>&1 || die "the primary key is not the one built into this commit"
  else
    minisign -S -s "$keys/primary.key" -t "$3" -x "$2" -m "$1" >/dev/null
    minisign -V -q -P "$pub" -x "$2" -m "$1" >/dev/null 2>&1 || die "the primary key is not the one built into this commit"
  fi
}

protocols() { # sets protocol and min_protocol from rpc.rs
  local rpc="$repo/crates/divider-proto/src/rpc.rs"
  protocol="$(sed -nE 's/^pub const PROTOCOL_VERSION: u32 = ([0-9]+);/\1/p' "$rpc")"
  min_protocol="$(sed -nE 's/^pub const MIN_PROTOCOL: u32 = ([0-9]+);/\1/p' "$rpc")"
  [ -n "$protocol" ] && [ -n "$min_protocol" ] || die "cannot read PROTOCOL_VERSION/MIN_PROTOCOL from $rpc"
}

# The format-1 manifest of the package dirs under `root`; each file's url is `url_template`
# with {pkg} and {name} replaced. Notes come from $NOTES (cut to 2,000 chars).
write_manifest() { # root version channel commit published out url_template
  python3 - "$1" "$2" "$3" "$4" "$5" "$protocol" "$min_protocol" "$6" "$7" <<'PY'
import hashlib, json, os, sys
files, version, channel, commit, published, protocol, min_protocol, out, url = sys.argv[1:]
def entry(pkg, name, path=None):
    full = os.path.join(files, pkg, name)
    h = hashlib.sha256()
    with open(full, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return {"path": path or name, "url": url.format(pkg=pkg, name=name),
            "size": os.path.getsize(full), "sha256": h.hexdigest()}
hosts = sorted(d[5:] for d in os.listdir(files) if d.startswith("host-"))
host_pkgs = []
for platform in hosts:
    pkg = "host-" + platform
    names = sorted(os.listdir(os.path.join(files, pkg)))
    host_pkgs.append({"kind": "host", "platform": platform,
                      "files": [entry(pkg, n) for n in names]})
desk = [entry("desktop-windows-x86_64", "Divider.exe"),
        entry("desktop-windows-x86_64", "divider-desktop.exe")]
desk += [entry("host-windows-x86_64", n) for n in
         ["divider.exe", "conpty.dll", "OpenConsole.exe", "CONPTY-LICENSE.txt"]]
for platform in hosts:
    if platform == "windows-x86_64":
        continue
    pkg = "host-" + platform
    for n in sorted(os.listdir(os.path.join(files, pkg))):
        desk.append(entry(pkg, n, f"divider-hosts/{platform}/{n}"))
notes = os.environ.get("NOTES", "")
if len(notes) > 2000:
    cut = notes[:2000]
    notes = cut[:cut.rfind("\n")] if "\n" in cut else cut
manifest = {
    "format": 1, "product": "divider", "channel": channel, "version": version,
    "commit": commit, "published": published, "protocol": int(protocol),
    "min_protocol": int(min_protocol), "notes": notes,
    "packages": [{"kind": "desktop", "platform": "windows-x86_64", "files": desk}] + host_pkgs,
}
with open(out, "w") as f:
    json.dump(manifest, f, indent=2)
    f.write("\n")
PY
}

# The first-install zip (013 layout) of the package dirs under `root`.
write_zip() { # root version out
  python3 - "$1" "$2" "$3" <<'PY'
import hashlib, os, sys, zipfile
files, version, out = sys.argv[1:]
d = os.path.join(files, "desktop-windows-x86_64")
sha = hashlib.sha256(open(os.path.join(d, "divider-desktop.exe"), "rb").read()).hexdigest()
app = f"app-{version}-{sha[:16]}"
tmp = out + ".tmp"
with zipfile.ZipFile(tmp, "w", zipfile.ZIP_DEFLATED) as z:
    z.write(os.path.join(d, "Divider.exe"), "Divider.exe")
    z.writestr("current", app + "\n")
    z.write(os.path.join(d, "divider-desktop.exe"), f"{app}/divider-desktop.exe")
    w = os.path.join(files, "host-windows-x86_64")
    for n in ["divider.exe", "conpty.dll", "OpenConsole.exe", "CONPTY-LICENSE.txt"]:
        z.write(os.path.join(w, n), f"{app}/{n}")
    for pkg in sorted(os.listdir(files)):
        if pkg.startswith("host-") and pkg != "host-windows-x86_64":
            for n in sorted(os.listdir(os.path.join(files, pkg))):
                z.write(os.path.join(files, pkg, n), f"{app}/divider-hosts/{pkg[5:]}/{n}")
    z.writestr(f"{app}/.complete", "")
os.replace(tmp, out)
PY
}

# ---------------------------------------------------------------- build
build() {
  [ -z "$(git -C "$repo" status --porcelain)" ] || die "uncommitted changes"
  local t
  for t in cargo cargo-zigbuild cargo-xwin zig python3; do
    command -v "$t" >/dev/null || die "$t not found (source scripts/dev-env.sh; see AGENTS.md toolchain)"
  done
  signer >/dev/null
  local base count version commit
  base="$(python3 -c 'import tomllib,sys; print(tomllib.load(open(sys.argv[1],"rb"))["workspace"]["package"]["version"])' "$repo/Cargo.toml")"
  if [ "$channel" = preview ]; then
    count="$(git -C "$repo" rev-list --count HEAD)"
    version="$base-preview.$count"
  else
    version="$base"
  fi
  refuse_old "$version"
  commit="$(git -C "$repo" rev-parse HEAD)"
  export DIVIDER_VERSION="$version"
  dist="${dist:-$DIVIDER_ARTIFACTS/release/$version}"
  rm -rf "$dist"
  mkdir -p "$dist"
  cd "$repo"
  local target_root="$CARGO_TARGET_DIR"
  done_target() { [ "$clean" = 1 ] && rm -rf "$target_root/$1/release" || true; }
  zig_host() { # platform target [env…]
    local platform="$1" target="$2"; shift 2
    echo "release: building host-$platform ($version)"
    env "$@" cargo zigbuild --release --locked -p divider-cli --target "$target"
    mkdir -p "$dist/host-$platform"
    cp "$target_root/$target/release/divider" "$dist/host-$platform/divider"
    done_target "$target"
  }
  zig_host linux-x86_64 x86_64-unknown-linux-musl
  zig_host linux-aarch64 aarch64-unknown-linux-musl
  local sdk
  sdk="$("$here/macos-sdk-stubs.sh")"
  zig_host macos-aarch64 aarch64-apple-darwin SDKROOT="$sdk" MACOSX_DEPLOYMENT_TARGET=13.0
  zig_host macos-x86_64 x86_64-apple-darwin SDKROOT="$sdk" MACOSX_DEPLOYMENT_TARGET=13.0
  echo "release: building host-windows-x86_64 and desktop-windows-x86_64 ($version)"
  "$here/xwin.sh" build --release --locked -p divider-cli -p divider-desktop -p divider-launcher
  local w="$target_root/x86_64-pc-windows-msvc/release"
  mkdir -p "$dist/host-windows-x86_64" "$dist/desktop-windows-x86_64"
  cp "$w/divider.exe" "$dist/host-windows-x86_64/"
  "$here/conpty.sh" "$dist/host-windows-x86_64" x64
  cp "$w/divider-desktop.exe" "$dist/desktop-windows-x86_64/"
  cp "$w/divider-launcher.exe" "$dist/desktop-windows-x86_64/Divider.exe"
  done_target x86_64-pc-windows-msvc
  if [ "${XWIN_ARM64:-0}" = 1 ]; then
    echo "release: building host-windows-aarch64 ($version)"
    XWIN_TARGET=aarch64-pc-windows-msvc "$here/xwin.sh" build --release --locked -p divider-cli
    mkdir -p "$dist/host-windows-aarch64"
    cp "$target_root/aarch64-pc-windows-msvc/release/divider.exe" "$dist/host-windows-aarch64/"
    "$here/conpty.sh" "$dist/host-windows-aarch64" arm64
    done_target aarch64-pc-windows-msvc
  fi
  printf 'version=%s\ncommit=%s\nchannel=%s\n' "$version" "$commit" "$channel" >"$dist/BUILD"
  (cd "$dist" && find . -type f ! -name SHA256SUMS ! -name BUILD | sort | sed 's|^\./||' | xargs sha256sum >SHA256SUMS)
  echo "release: built $version in $dist"
}

# ---------------------------------------------------------------- publish
publish() {
  [ -n "$dist" ] || die "--dist DIR is required for publish (default after build: \$DIVIDER_ARTIFACTS/release/<version>)"
  [ -f "$dist/BUILD" ] || die "$dist/BUILD is missing; run build first"
  local version commit
  version="$(sed -n 's/^version=//p' "$dist/BUILD")"
  commit="$(sed -n 's/^commit=//p' "$dist/BUILD")"
  [ -n "$version" ] && [ -n "$commit" ] || die "$dist/BUILD lacks version or commit"
  signing_setup
  refuse_old "$version"
  check_dist 0
  [ -z "$desktop_exe" ] || [ -f "$desktop_exe" ] || die "$desktop_exe does not exist"
  [ -z "$desktop_exe" ] || echo "release: WARNING: divider-desktop.exe replaced by $desktop_exe (rollback tests only)" >&2

  # 2. Files, under a temp name, then the version dir.
  mkdir -p "$feed/files"
  local files="$feed/files/$version" p
  if [ -e "$files" ]; then
    die "$files already exists; a version is published once"
  fi
  local tmp="$feed/files/.tmp.$version.$$"
  rm -rf "$tmp"
  mkdir -p "$tmp"
  for p in "$dist"/host-* "$dist"/desktop-*; do
    cp -r "$p" "$tmp/"
  done
  [ -z "$desktop_exe" ] || cp "$desktop_exe" "$tmp/desktop-windows-x86_64/divider-desktop.exe"
  mv "$tmp" "$files"

  # 3, 7, 8: manifests, zip, prune; signing in between.
  local prev_commit
  prev_commit="$(python3 -c 'import json,sys
try: print(json.load(open(sys.argv[1]))["commit"])
except Exception: pass' "$feed/$channel/manifest.json" 2>/dev/null || true)"
  if [ -n "$prev_commit" ] && git -C "$repo" cat-file -e "$prev_commit^{commit}" 2>/dev/null; then
    NOTES="$(git -C "$repo" log --format=%s "$prev_commit..$commit")"
  else
    NOTES="$(git -C "$repo" log --format=%s "$commit" 2>/dev/null || true)"
  fi
  export NOTES
  local published
  published="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  protocols

  put_channel() { # channel
    local dir="$feed/$1"
    mkdir -p "$dir"
    write_manifest "$files" "$version" "$1" "$commit" "$published" "$dir/manifest.json.tmp" \
      "../files/$version/{pkg}/{name}"
    sign_verify "$dir/manifest.json.tmp" "$dir/manifest.json.minisig.tmp" "divider $1 $version $published"
    mv "$dir/manifest.json.minisig.tmp" "$dir/manifest.json.minisig"
    mv "$dir/manifest.json.tmp" "$dir/manifest.json"
  }
  # 7 first: the zip exists before any manifest names the version.
  write_zip "$files" "$version" "$feed/Divider-$version-windows-x86_64.zip"
  put_channel "$channel"
  local channels="$channel"
  if [ "$channel" = stable ]; then
    local pv
    pv="$(feed_version preview)"
    if [ -z "$pv" ] || newer "$version" "$pv"; then
      put_channel preview
      channels="stable, preview"
    fi
  fi

  # 8. Prune the feed; 9. summary.
  python3 - "$feed" "$version" "$channels" <<'PY'
import json, os, re, shutil, sys
feed, version, channels = sys.argv[1:]
def key(v):
    m = re.fullmatch(r"(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?", v)
    if not m:
        return ((-1,), 0, ())
    pre = m.group(4)
    ids = () if pre is None else tuple((0, int(p), "") if p.isdigit() else (1, 0, p) for p in pre.split("."))
    return (tuple(int(x) for x in m.group(1, 2, 3)), 1 if pre is None else 0, ids)
referenced = set()
for ch in ("stable", "preview"):
    try:
        referenced.add(json.load(open(os.path.join(feed, ch, "manifest.json")))["version"])
    except Exception:
        pass
root = os.path.join(feed, "files")
others = sorted((v for v in os.listdir(root) if not v.startswith(".") and v not in referenced),
                key=key, reverse=True)
removed = others[2:]
for v in removed:
    shutil.rmtree(os.path.join(root, v), ignore_errors=True)
    try:
        os.remove(os.path.join(feed, f"Divider-{v}-windows-x86_64.zip"))
    except FileNotFoundError:
        pass
added = os.path.join(root, version)
n = sum(len(fs) for _, _, fs in os.walk(added))
size = sum(os.path.getsize(os.path.join(d, f)) for d, _, fs in os.walk(added) for f in fs)
print(f"release: published {version} on {channels}: {n} files, {size / 1e6:.1f} MB")
print(f"release: removed versions: {', '.join(removed) if removed else 'none'}")
print(f"release: feed {feed}")
PY
}

# ---------------------------------------------------------------- tag-version (spec 023)
workspace_version() { # commit → [workspace.package] version at that commit
  git -C "$repo" show "$1:Cargo.toml" |
    python3 -c 'import tomllib,sys; print(tomllib.load(sys.stdin.buffer)["workspace"]["package"]["version"])'
}

tag_version() {
  local commit base count version ch
  if [ "$head" = 1 ]; then
    commit="$(git -C "$repo" rev-parse HEAD)"
    base="$(workspace_version "$commit")"
    count="$(git -C "$repo" rev-list --count "$commit")"
    printf 'version=%s\nchannel=preview\nprerelease=true\ncommit=%s\n' "$base-preview.$count" "$commit"
    return
  fi
  local t="$tag_arg"
  [ -n "$t" ] || die "tag-version needs <tag> or --head"
  [[ $t =~ $tag_re ]] || die "tag $t is not v<x.y.z> or v<x.y.z>-preview.<n>"
  local want_base="${BASH_REMATCH[1]}.${BASH_REMATCH[2]}.${BASH_REMATCH[3]}" want_count="${BASH_REMATCH[5]}"
  version="${t#v}"
  commit="$(git -C "$repo" rev-parse --verify --quiet "$t^{commit}")" || die "tag $t does not exist"
  git -C "$repo" merge-base --is-ancestor "$commit" origin/main 2>/dev/null || die "tag $t: $commit is not on main"
  base="$(workspace_version "$commit")"
  count="$(git -C "$repo" rev-list --count "$commit")"
  local expected="v$base"
  [ -z "$want_count" ] || expected="v$base-preview.$count"
  [ "$base" = "$want_base" ] || die "tag $t: Cargo.toml says $base; expected $expected"
  if [ -n "$want_count" ]; then
    [ "$count" = "$want_count" ] || die "tag $t: commit count is $count; expected $expected"
    ch=preview
  else
    ch=stable
  fi
  if [ -n "$published_file" ]; then
    [ -f "$published_file" ] || die "$published_file does not exist"
    local v
    for v in $(published_versions "$published_file" "$ch"); do
      newer "$version" "$v" || die "$version is not newer than v$v already published"
    done
  fi
  printf 'version=%s\nchannel=%s\nprerelease=%s\ncommit=%s\n' "$version" "$ch" \
    "$([ "$ch" = preview ] && echo true || echo false)" "$commit"
}

# ---------------------------------------------------------------- github (spec 023)
github() {
  [ -n "$dist" ] && [ -n "$out" ] && [ -n "$gh_repo" ] && [ -n "$tag" ] ||
    die "github needs --dist DIR --out DIR --repo OWNER/NAME --tag TAG"
  [[ $gh_repo =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]] || die "--repo $gh_repo is not OWNER/NAME"
  [ -f "$dist/BUILD" ] || die "$dist/BUILD is missing"
  local version commit
  version="$(sed -n 's/^version=//p' "$dist/BUILD")"
  commit="$(sed -n 's/^commit=//p' "$dist/BUILD")"
  channel="$(sed -n 's/^channel=//p' "$dist/BUILD")"
  [ -n "$version" ] && [ -n "$commit" ] && [ -n "$channel" ] || die "$dist/BUILD lacks version, commit or channel"
  [ "$channel" = stable ] || [ "$channel" = preview ] || die "$dist/BUILD: channel $channel is not stable or preview"
  [ "$tag" = "v$version" ] || die "--tag $tag is not v$version (the version in $dist/BUILD)"
  check_dist 1
  signing_setup
  local k f
  for f in install.sh install.ps1; do
    [ -f "$repo/scripts/$f" ] || continue
    for k in $(trusted_keys); do
      grep -qF "$k" "$repo/scripts/$f" || die "scripts/$f does not carry the keys of keys.rs"
    done
  done

  out="$(realpath -m "$out")"
  rm -rf "$out"
  mkdir -p "$out/assets"
  local d name
  for d in "$dist"/host-* "$dist"/desktop-*; do
    for f in "$d"/*; do
      name="$(basename "$d")-$(basename "$f")"
      [[ $name =~ ^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$ ]] || die "asset name $name is not allowed"
      cp "$f" "$out/assets/$name"
    done
  done

  local prev="" v
  if [ -n "$published_file" ]; then
    [ -f "$published_file" ] || die "$published_file does not exist"
    for v in $(published_versions "$published_file" "$channel"); do
      newer "$version" "$v" || continue
      [ -z "$prev" ] || newer "$v" "$prev" || continue
      prev="$v"
    done
  fi
  if [ -n "$prev" ] && git -C "$repo" cat-file -e "v$prev^{commit}" 2>/dev/null; then
    NOTES="$(git -C "$repo" log --format=%s "v$prev..$commit")"
  else
    NOTES="$(git -C "$repo" log -n 50 --format=%s "$commit" 2>/dev/null || true)"
  fi
  export NOTES
  local published m="$out/assets/manifest.json"
  published="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  protocols
  write_manifest "$dist" "$version" "$channel" "$commit" "$published" "$m" \
    "https://github.com/$gh_repo/releases/download/$tag/{pkg}-{name}"
  write_zip "$dist" "$version" "$out/assets/Divider-$version-windows-x86_64.zip"
  sign_verify "$m" "$m.minisig" "divider $channel $version $published"

  local raw="https://raw.githubusercontent.com/$gh_repo/main/scripts"
  {
    python3 -c 'import json,sys
for s in json.load(open(sys.argv[1]))["notes"].splitlines(): print("- " + s)' "$m"
    echo
    if [ -f "$repo/scripts/install.sh" ] && [ -f "$repo/scripts/install.ps1" ]; then
      echo "**Install**: Windows \`irm $raw/install.ps1 | iex\` ·"
      echo "Linux/macOS \`curl -fsSL $raw/install.sh | sh\` ·"
      echo "or the zip below. Every file is listed with its SHA-256 in \`manifest.json\`, signed with the Divider"
    else
      echo "**Install**: the zip below (Windows desktop). Every file is listed with its SHA-256 in \`manifest.json\`, signed with the Divider"
    fi
    echo "release key (\`manifest.json.minisig\`)."
  } >"$out/NOTES.md"
  local n size
  n="$(find "$out/assets" -type f | wc -l)"
  size="$(du -cb "$out/assets"/* | tail -1 | cut -f1)"
  echo "release: $tag: $n assets, $((size / 1000000)) MB in $out/assets"
}

case "$cmd" in
  build) build ;;
  publish) publish ;;
  all) build; publish ;;
  tag-version) tag_version ;;
  github) github ;;
esac
