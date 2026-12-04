#!/usr/bin/env bash
# Tests scripts/release.sh without cargo (spec 013 contracts/release.md "Tests").
# --fixtures also copies the produced feed and its public key into
# crates/divider-client/src/update/testdata/release-feed/ for the client tests.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$here/dev-env.sh"
repo="$(git -C "$here/.." rev-parse --show-toplevel)"
release="$here/release.sh"
fixtures=0
[ "${1:-}" = --fixtures ] && fixtures=1
command -v rsign >/dev/null || { echo "release-test: install rsign2" >&2; exit 1; }

work="$(mktemp -d)"
# Keys must live outside the repository (release.sh refuses otherwise).
keys="${XDG_RUNTIME_DIR:-$HOME/.cache}/divider-release-test.$$"
trap 'rm -rf "$work" "$keys"' EXIT
mkdir -p "$keys"
fail() { echo "release-test: FAIL: $*" >&2; exit 1; }
ok() { echo "release-test: ok: $*"; }

rsign generate -W -p "$keys/primary.pub" -s "$keys/primary.key" >/dev/null
rsign generate -W -p "$keys/backup.pub" -s "$keys/backup.key" >/dev/null
pub="$(sed -n 2p "$keys/primary.pub")"
export DIVIDER_RELEASE_PUBKEY="$pub"
commit="$(git -C "$repo" rev-parse HEAD)"

fake_dist() { # dir version
  local d="$1" v="$2" p
  for p in linux-x86_64 linux-aarch64 macos-aarch64 macos-x86_64; do
    mkdir -p "$d/host-$p"
    printf 'fake divider %s %s\n' "$p" "$v" >"$d/host-$p/divider"
  done
  mkdir -p "$d/host-windows-x86_64" "$d/desktop-windows-x86_64"
  for p in divider.exe conpty.dll OpenConsole.exe CONPTY-LICENSE.txt; do
    printf 'fake %s %s\n' "$p" "$v" >"$d/host-windows-x86_64/$p"
  done
  printf 'fake launcher %s\n' "$v" >"$d/desktop-windows-x86_64/Divider.exe"
  printf 'fake desktop %s\n' "$v" >"$d/desktop-windows-x86_64/divider-desktop.exe"
  printf 'version=%s\ncommit=%s\nchannel=x\n' "$v" "$commit" >"$d/BUILD"
}

feed="$work/feed"
fake_dist "$work/dist-a" 0.0.1-preview.5
fake_dist "$work/dist-b" 0.0.1
"$release" publish --channel preview --feed "$feed" --keys "$keys" --dist "$work/dist-a" >/dev/null
"$release" publish --channel stable --feed "$feed" --keys "$keys" --dist "$work/dist-b" >/dev/null

for ch in stable preview; do
  rsign verify -q -P "$pub" -x "$feed/$ch/manifest.json.minisig" "$feed/$ch/manifest.json" ||
    fail "$ch manifest does not verify"
done
ok "both manifests verify with the release key"

python3 - "$feed" <<'PY' || fail "manifest contents"
import hashlib, json, os, sys, zipfile
feed = sys.argv[1]
s = json.load(open(os.path.join(feed, "stable/manifest.json")))
p = json.load(open(os.path.join(feed, "preview/manifest.json")))
assert s["version"] == "0.0.1" and s["channel"] == "stable", s["version"]
assert p["version"] == "0.0.1" and p["channel"] == "preview", "preview mirrors stable"
assert s["format"] == 1 and s["product"] == "divider" and s["protocol"] >= s["min_protocol"]
assert len(s["commit"]) == 40
kinds = {(x["kind"], x["platform"]) for x in s["packages"]}
assert ("desktop", "windows-x86_64") in kinds and ("host", "linux-aarch64") in kinds, kinds
for m in (s, p):
    base = os.path.join(feed, m["channel"])
    for pkg in m["packages"]:
        for f in pkg["files"]:
            full = os.path.normpath(os.path.join(base, f["url"]))
            data = open(full, "rb").read()
            assert len(data) == f["size"], f
            assert hashlib.sha256(data).hexdigest() == f["sha256"], f
desk = next(x for x in s["packages"] if x["kind"] == "desktop")
paths = {f["path"] for f in desk["files"]}
assert {"Divider.exe", "divider-desktop.exe", "divider.exe", "conpty.dll",
        "divider-hosts/macos-x86_64/divider"} <= paths, paths
for v in ("0.0.1", "0.0.1-preview.5"):
    z = zipfile.ZipFile(os.path.join(feed, f"Divider-{v}-windows-x86_64.zip"))
    names = set(z.namelist())
    cur = z.read("current").decode().strip()
    assert cur.startswith(f"app-{v}-"), cur
    assert {"Divider.exe", f"{cur}/.complete", f"{cur}/divider-desktop.exe", f"{cur}/divider.exe",
            f"{cur}/divider-hosts/linux-x86_64/divider"} <= names, names
PY
ok "files match their sizes and hashes; preview mirrors stable; zips hold current and .complete"

before="$(find "$feed" -type f | sort | xargs sha256sum)"
if "$release" publish --channel stable --feed "$feed" --keys "$keys" --dist "$work/dist-b" 2>"$work/err"; then
  fail "a second publish of the same version was accepted"
fi
grep -q "not newer" "$work/err" || fail "refusal message: $(cat "$work/err")"
[ "$before" = "$(find "$feed" -type f | sort | xargs sha256sum)" ] || fail "the refused publish changed the feed"
ok "a second publish of 0.0.1 is refused and writes nothing"

git init -q "$work/dirty"
cp "$repo/Cargo.toml" "$work/dirty/"
git -C "$work/dirty" add Cargo.toml
git -C "$work/dirty" -c user.email=t@t -c user.name=t commit -qm init
touch "$work/dirty/new-file"
if DIVIDER_RELEASE_REPO="$work/dirty" "$release" build --channel preview --feed "$work/f2" 2>"$work/err"; then
  fail "a dirty-tree build was accepted"
fi
grep -q "uncommitted changes" "$work/err" || fail "dirty message: $(cat "$work/err")"
ok "a dirty-tree build is refused"

if "$release" publish --channel preview --feed "$work/f3" --keys "$repo/.dev/keys-in-repo" --dist "$work/dist-a" 2>"$work/err"; then
  fail "--keys inside the repository was accepted"
fi
grep -q "inside the repository" "$work/err" || fail "keys message: $(cat "$work/err")"
ok "--keys inside the repository is refused"

# A minisign secret key: a comment line, then base64 of 158 bytes starting with "Ed" (public
# keys are 42 bytes, signatures 74). The comment is free text (keygen sets its own), so it
# cannot be what tells them apart.
secret="$(git -C "$repo" ls-files -z | python3 -c '
import base64, binascii, os, sys
repo = sys.argv[1]
for name in sys.stdin.buffer.read().decode().split("\0"):
    try:
        with open(os.path.join(repo, name), "rb") as f:
            lines = f.read(4096).split(b"\n")
        blob = base64.b64decode(lines[1].strip(), validate=True)
    except (OSError, IndexError, binascii.Error, ValueError):
        continue
    if lines[0].startswith(b"untrusted comment:") and len(blob) == 158 and blob[:2] == b"Ed":
        print(name)
' "$repo")"
[ -z "$secret" ] || fail "secret key material is tracked: $secret"
ok "no tracked file holds a secret key"

if [ "$fixtures" = 1 ]; then
  out="$repo/crates/divider-client/src/update/testdata/release-feed"
  rm -rf "$out"
  mkdir -p "$out/feed"
  cp -r "$feed/stable" "$feed/preview" "$feed/files" "$out/feed/"
  cp "$keys/primary.pub" "$out/key.pub"
  ok "fixtures written to $out"
fi
echo "release-test: all passed"
