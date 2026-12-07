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

# ---------------------------------------------------------------- tag-version (spec 023)
tv="$work/tv"
git init -q -b main "$tv"
printf '[workspace.package]\nversion = "0.0.1"\n' >"$tv/Cargo.toml"
git -C "$tv" add Cargo.toml
for i in 1 2 3; do git -C "$tv" -c user.email=t@t -c user.name=t commit -q --allow-empty -m "c$i"; done
git -C "$tv" update-ref refs/remotes/origin/main HEAD
head3="$(git -C "$tv" rev-parse HEAD)"
git -C "$tv" checkout -q -b side
git -C "$tv" -c user.email=t@t -c user.name=t commit -q --allow-empty -m c4
git -C "$tv" tag v0.0.1-preview.4
git -C "$tv" checkout -q main
for t in v0.0.1-preview.3 v0.0.1 v0.0.2-preview.3 v0.0.1-preview.2 v0.0.1-rc.1 v01.0.0; do
  git -C "$tv" tag "$t"
done
tagv() { DIVIDER_RELEASE_REPO="$tv" "$release" tag-version "$@"; }
refused() { # expected-text args…
  local want="$1"; shift
  if tagv "$@" >"$work/out" 2>"$work/err"; then fail "tag-version $* was accepted"; fi
  grep -qF "$want" "$work/err" || fail "tag-version $*: $(cat "$work/err")"
}
[ "$(tagv v0.0.1-preview.3)" = "$(printf 'version=0.0.1-preview.3\nchannel=preview\nprerelease=true\ncommit=%s' "$head3")" ] ||
  fail "preview tag: $(tagv v0.0.1-preview.3)"
[ "$(tagv v0.0.1)" = "$(printf 'version=0.0.1\nchannel=stable\nprerelease=false\ncommit=%s' "$head3")" ] ||
  fail "stable tag: $(tagv v0.0.1)"
refused "is not v<x.y.z> or v<x.y.z>-preview.<n>" v0.0.1-rc.1
refused "is not v<x.y.z> or v<x.y.z>-preview.<n>" v01.0.0
refused "Cargo.toml says 0.0.1; expected v0.0.1-preview.3" v0.0.2-preview.3
refused "commit count is 3; expected v0.0.1-preview.3" v0.0.1-preview.2
refused "is not on main" v0.0.1-preview.4
printf 'v0.0.1-preview.3 true\n' >"$work/pub"
refused "0.0.1-preview.3 is not newer than v0.0.1-preview.3 already published" v0.0.1-preview.3 --published "$work/pub"
printf 'nightly true\nv0.0.1 false\n' >"$work/pub"
refused "is not newer than v0.0.1 already published" v0.0.1-preview.3 --published "$work/pub"
printf 'v0.0.2-preview.9 true\nv0.0.1-preview.2 true\n' >"$work/pub"
tagv v0.0.1 --published "$work/pub" >/dev/null || fail "a stable tag was compared with pre-releases"
printf 'v0.0.0 false\n' >"$work/pub"
tagv v0.0.1-preview.3 --published "$work/pub" >/dev/null || fail "a newer preview was refused"
[ "$(tagv --head | head -1)" = "version=0.0.1-preview.3" ] || fail "--head: $(tagv --head)"
ok "tag-version accepts valid tags and refuses malformed, wrong base/count, off-main and old ones"

# ---------------------------------------------------------------- github (spec 023)
gh_dist() { # dir version channel
  fake_dist "$1" "$2"
  mkdir -p "$1/host-windows-aarch64"
  for p in divider.exe conpty.dll OpenConsole.exe CONPTY-LICENSE.txt; do
    printf 'fake arm64 %s %s\n' "$p" "$2" >"$1/host-windows-aarch64/$p"
  done
  printf 'version=%s\ncommit=%s\nchannel=%s\n' "$2" "$commit" "$3" >"$1/BUILD"
}
ghrepo=OpenWave-AppWave/Divider
gh_dist "$work/dist-g" 0.0.1-preview.7 preview
gh_dist "$work/dist-s" 0.0.1 stable
printf 'v0.0.1-preview.5 true\nv0.0.0 false\n' >"$work/pub"
"$release" github --dist "$work/dist-g" --out "$work/gh" --repo "$ghrepo" --tag v0.0.1-preview.7 \
  --published "$work/pub" --keys "$keys" >/dev/null
"$release" github --dist "$work/dist-s" --out "$work/gh-s" --repo "$ghrepo" --tag v0.0.1 \
  --keys "$keys" >/dev/null
"$release" publish --channel preview --feed "$work/feed-g" --keys "$keys" --dist "$work/dist-g" >/dev/null
for d in gh gh-s; do
  rsign verify -q -P "$pub" -x "$work/$d/assets/manifest.json.minisig" "$work/$d/assets/manifest.json" ||
    fail "$d manifest does not verify"
done
python3 - "$work" "$ghrepo" <<'PY' || fail "github release contents"
import hashlib, json, os, sys, zipfile
work, repo = sys.argv[1:]
assets = os.path.join(work, "gh", "assets")
v = "0.0.1-preview.7"
want = {"manifest.json", "manifest.json.minisig", f"Divider-{v}-windows-x86_64.zip",
        "desktop-windows-x86_64-Divider.exe", "desktop-windows-x86_64-divider-desktop.exe"}
want |= {f"host-windows-{a}-{n}" for a in ("x86_64", "aarch64")
         for n in ("divider.exe", "conpty.dll", "OpenConsole.exe", "CONPTY-LICENSE.txt")}
want |= {f"host-{p}-divider" for p in ("linux-x86_64", "linux-aarch64", "macos-aarch64", "macos-x86_64")}
got = set(os.listdir(assets))
assert got == want and len(got) == 17, sorted(got ^ want)
m = json.load(open(os.path.join(assets, "manifest.json")))
assert m["version"] == v and m["channel"] == "preview", (m["version"], m["channel"])
base = f"https://github.com/{repo}/releases/download/v{v}/"
for p in m["packages"]:
    for f in p["files"]:
        assert f["url"].startswith(base), f["url"]
        b = open(os.path.join(assets, f["url"][len(base):]), "rb").read()
        assert len(b) == f["size"] and hashlib.sha256(b).hexdigest() == f["sha256"], f["url"]
old = json.load(open(os.path.join(work, "feed-g", "preview", "manifest.json")))
shape = lambda m: sorted((p["kind"], p["platform"], tuple(sorted(f["path"] for f in p["files"]))) for p in m["packages"])
assert shape(m) == shape(old), "packages/paths differ from publish"
names = zipfile.ZipFile(os.path.join(assets, f"Divider-{v}-windows-x86_64.zip")).namelist()
assert "current" in names and any(n.endswith("/.complete") for n in names), names
s = json.load(open(os.path.join(work, "gh-s", "assets", "manifest.json")))
assert s["channel"] == "stable" and s["version"] == "0.0.1"
notes = open(os.path.join(work, "gh", "NOTES.md")).read()
assert "manifest.json.minisig" in notes, notes
PY
ok "github: 17 assets, absolute URLs with matching sizes and hashes, packages equal publish, zip layout"

gh_refused() { # expected-text args…
  local want="$1"; shift
  if "$release" github "$@" --keys "$keys" >/dev/null 2>"$work/err"; then fail "github $* was accepted"; fi
  grep -qF "$want" "$work/err" || fail "github $*: $(cat "$work/err")"
}
gh_refused "is not v0.0.1-preview.7" --dist "$work/dist-g" --out "$work/gh2" --repo "$ghrepo" --tag v0.0.1-preview.8
gh_dist "$work/dist-n" 0.0.1-preview.7 preview
rm "$work/dist-n/host-windows-aarch64/conpty.dll"
gh_refused "host-windows-aarch64/conpty.dll is missing" --dist "$work/dist-n" --out "$work/gh2" --repo "$ghrepo" --tag v0.0.1-preview.7
fr="$work/fake-repo"
mkdir -p "$fr/scripts" "$fr/crates/divider-client/src/update" "$fr/crates/divider-proto/src"
cp "$repo/crates/divider-client/src/update/keys.rs" "$fr/crates/divider-client/src/update/"
cp "$repo/crates/divider-proto/src/rpc.rs" "$fr/crates/divider-proto/src/"
printf 'echo no keys here\n' >"$fr/scripts/install.sh"
DIVIDER_RELEASE_REPO="$fr" gh_refused "scripts/install.sh does not carry the keys of keys.rs" \
  --dist "$work/dist-g" --out "$work/gh2" --repo "$ghrepo" --tag v0.0.1-preview.7
ok "github refuses a tag that is not the version, a missing arm64 file and install scripts without the keys"

if [ "$fixtures" = 1 ]; then
  out="$repo/crates/divider-client/src/update/testdata/release-feed"
  rm -rf "$out"
  mkdir -p "$out/feed"
  cp -r "$feed/stable" "$feed/preview" "$feed/files" "$out/feed/"
  cp "$keys/primary.pub" "$out/key.pub"
  ok "fixtures written to $out"
  out="$repo/crates/divider-client/src/update/testdata/github"
  rm -rf "$out"
  mkdir -p "$out/v0.0.1" "$out/v0.0.1-preview.7" "$out/http"
  cp "$work/gh-s/assets/"* "$out/v0.0.1/"
  rm "$out/v0.0.1/Divider-0.0.1-windows-x86_64.zip"
  cp "$work/gh/assets/manifest.json"* "$out/v0.0.1-preview.7/"
  # The stable list with one http:// file URL (refused for GitHub sources).
  sed '0,/"url": "https:/s//"url": "http:/' "$work/gh-s/assets/manifest.json" >"$out/http/manifest.json"
  published="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["published"])' "$out/http/manifest.json")"
  rsign sign -W -s "$keys/primary.key" -t "divider stable 0.0.1 $published" \
    -x "$out/http/manifest.json.minisig" "$out/http/manifest.json" >/dev/null
  cp "$keys/primary.pub" "$out/key.pub"
  ok "fixtures written to $out"
fi
echo "release-test: all passed"
