#!/usr/bin/env bash
# Builds every target, writes and signs the update feed (spec 013 contracts/release.md).
#
#   scripts/release.sh [all|build|publish] --channel stable|preview
#                      [--feed DIR] [--keys DIR] [--dist DIR] [--desktop-exe FILE] [--clean]
#   scripts/release.sh keygen [--keys DIR]
#
# --clean deletes each target's release dir after copying its files (small disks).
# XWIN_ARM64=1 also builds the Windows arm64 host. Test-only variables: DIVIDER_RELEASE_PUBKEY
# (verify with this key instead of keys.rs), DIVIDER_RELEASE_REPO (another git checkout),
# DIVIDER_BACKUP_PASSWORD (keygen without a terminal).
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/dev-env.sh"
repo="${DIVIDER_RELEASE_REPO:-$(git -C "$here/.." rev-parse --show-toplevel)}"
die() { echo "release: $*" >&2; exit 1; }

cmd=all
case "${1:-}" in all|build|publish|keygen) cmd="$1"; shift ;; esac
channel=""
feed="$DIVIDER_ARTIFACTS/feed"
keys="${DIVIDER_RELEASE_KEYS:-$HOME/.config/divider-release}"
dist=""
desktop_exe=""
clean=0
while [ $# -gt 0 ]; do
  case "$1" in
    --channel) channel="${2:?}"; shift 2 ;;
    --feed) feed="${2:?}"; shift 2 ;;
    --keys) keys="${2:?}"; shift 2 ;;
    --dist) dist="${2:?}"; shift 2 ;;
    --desktop-exe) desktop_exe="${2:?}"; shift 2 ;;
    --clean) clean=1; shift ;;
    *) die "unknown option $1 (see the header of scripts/release.sh)" ;;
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

[ "$channel" = stable ] || [ "$channel" = preview ] || die "--channel stable|preview is required"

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
  inside_repo "$keys" && die "$keys is inside the repository; keys must live outside it"
  [ -f "$keys/primary.key" ] || die "no signing key in $keys (scripts/release.sh keygen)"
  local version commit s pub
  version="$(sed -n 's/^version=//p' "$dist/BUILD")"
  commit="$(sed -n 's/^commit=//p' "$dist/BUILD")"
  [ -n "$version" ] && [ -n "$commit" ] || die "$dist/BUILD lacks version or commit"
  refuse_old "$version"
  s="$(signer)"
  if [ -n "${DIVIDER_RELEASE_PUBKEY:-}" ]; then
    pub="$DIVIDER_RELEASE_PUBKEY"
  else
    pub="$(grep -A3 'TRUSTED_KEYS' "$repo/crates/divider-client/src/update/keys.rs" | grep -oE '"RW[A-Za-z0-9+/=]+"' | head -1 | tr -d '"')"
  fi
  [ -n "$pub" ] || die "no primary public key found in keys.rs"
  local p
  for p in host-linux-x86_64/divider host-linux-aarch64/divider host-macos-aarch64/divider \
           host-macos-x86_64/divider host-windows-x86_64/divider.exe host-windows-x86_64/conpty.dll \
           host-windows-x86_64/OpenConsole.exe host-windows-x86_64/CONPTY-LICENSE.txt \
           desktop-windows-x86_64/divider-desktop.exe desktop-windows-x86_64/Divider.exe; do
    [ -f "$dist/$p" ] || die "$dist/$p is missing"
  done
  if [ -d "$dist/host-windows-aarch64" ]; then
    for p in divider.exe conpty.dll OpenConsole.exe CONPTY-LICENSE.txt; do
      [ -f "$dist/host-windows-aarch64/$p" ] || die "$dist/host-windows-aarch64/$p is missing"
    done
  fi
  [ -z "$desktop_exe" ] || [ -f "$desktop_exe" ] || die "$desktop_exe does not exist"
  [ -z "$desktop_exe" ] || echo "release: WARNING: divider-desktop.exe replaced by $desktop_exe (rollback tests only)" >&2

  # 2. Files, under a temp name, then the version dir.
  mkdir -p "$feed/files"
  local files="$feed/files/$version"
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

  # 3, 7, 8 in Python: manifests, zip, prune; signing in between by this script.
  local prev_commit notes
  prev_commit="$(python3 -c 'import json,sys
try: print(json.load(open(sys.argv[1]))["commit"])
except Exception: pass' "$feed/$channel/manifest.json" 2>/dev/null || true)"
  if [ -n "$prev_commit" ] && git -C "$repo" cat-file -e "$prev_commit^{commit}" 2>/dev/null; then
    notes="$(git -C "$repo" log --format=%s "$prev_commit..$commit")"
  else
    notes="$(git -C "$repo" log --format=%s "$commit" 2>/dev/null || true)"
  fi
  local published
  published="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  local rpc="$repo/crates/divider-proto/src/rpc.rs" protocol min_protocol
  protocol="$(sed -nE 's/^pub const PROTOCOL_VERSION: u32 = ([0-9]+);/\1/p' "$rpc")"
  min_protocol="$(sed -nE 's/^pub const MIN_PROTOCOL: u32 = ([0-9]+);/\1/p' "$rpc")"
  [ -n "$protocol" ] && [ -n "$min_protocol" ] || die "cannot read PROTOCOL_VERSION/MIN_PROTOCOL from $rpc"

  write_manifest() { # channel out
    NOTES="$notes" python3 - "$feed" "$version" "$1" "$commit" "$published" "$protocol" "$min_protocol" "$2" <<'PY'
import hashlib, json, os, sys
feed, version, channel, commit, published, protocol, min_protocol, out = sys.argv[1:]
files = os.path.join(feed, "files", version)
def entry(pkg, name, path=None):
    full = os.path.join(files, pkg, name)
    h = hashlib.sha256()
    with open(full, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return {"path": path or name, "url": f"../files/{version}/{pkg}/{name}",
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
  sign_verify() { # manifest sig comment
    if [ "$s" = rsign ]; then
      rsign sign -W -s "$keys/primary.key" -t "$3" -x "$2" "$1" >/dev/null
      rsign verify -q -P "$pub" -x "$2" "$1" >/dev/null 2>&1 || die "the primary key is not the one built into this commit"
    else
      minisign -S -s "$keys/primary.key" -t "$3" -x "$2" -m "$1" >/dev/null
      minisign -V -q -P "$pub" -x "$2" -m "$1" >/dev/null 2>&1 || die "the primary key is not the one built into this commit"
    fi
  }
  put_channel() { # channel
    local dir="$feed/$1"
    mkdir -p "$dir"
    write_manifest "$1" "$dir/manifest.json.tmp"
    sign_verify "$dir/manifest.json.tmp" "$dir/manifest.json.minisig.tmp" "divider $1 $version $published"
    mv "$dir/manifest.json.minisig.tmp" "$dir/manifest.json.minisig"
    mv "$dir/manifest.json.tmp" "$dir/manifest.json"
  }
  # 7 first: the zip exists before any manifest names the version.
  python3 - "$feed" "$version" <<'PY'
import hashlib, os, sys, zipfile
feed, version = sys.argv[1:]
files = os.path.join(feed, "files", version)
d = os.path.join(files, "desktop-windows-x86_64")
sha = hashlib.sha256(open(os.path.join(d, "divider-desktop.exe"), "rb").read()).hexdigest()
app = f"app-{version}-{sha[:16]}"
out = os.path.join(feed, f"Divider-{version}-windows-x86_64.zip")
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

case "$cmd" in
  build) build ;;
  publish) publish ;;
  all) build; publish ;;
esac
