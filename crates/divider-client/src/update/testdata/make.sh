#!/usr/bin/env bash
# Regenerates the update test keys and signed fixtures (see README).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
. "$here/../../../../../scripts/dev-env.sh"
command -v rsign >/dev/null || { echo "make.sh: install rsign2 (cargo install --root .dev/cargo-home rsign2)" >&2; exit 1; }
secret="$(mktemp -d)"
trap 'rm -rf "$secret"' EXIT
rm -rf "$here/keys" "$here/feed" "$here/variants"
mkdir -p "$here/keys"
for k in test-primary test-backup test-foreign; do
  rsign generate -W -f -p "$here/keys/$k.pub" -s "$secret/$k.key" >/dev/null
done
python3 - "$here" <<'PY'
import hashlib, json, os, sys
here = sys.argv[1]
feed = os.path.join(here, "feed")
COMMIT = "0123456789abcdef0123456789abcdef01234567"
PUBLISHED = "2026-12-01T12:00:00Z"

def put(version, pkg, name, body):
    path = os.path.join(feed, "files", version, pkg, name)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    data = body.encode()
    with open(path, "wb") as f:
        f.write(data)
    return {"path": None, "url": f"../files/{version}/{pkg}/{name}",
            "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}

def release(version):
    def entry(pkg, name, path=None):
        e = put(version, pkg, name, f"fake {name} {pkg} {version}\n")
        e["path"] = path or name
        return e
    win = [entry("host-windows-x86_64", n) for n in ["divider.exe", "conpty.dll", "OpenConsole.exe"]]
    lin = entry("host-linux-x86_64", "divider")
    desktop = [entry("desktop-windows-x86_64", "Divider.exe"),
               entry("desktop-windows-x86_64", "divider-desktop.exe")] + win + [
               dict(lin, path="divider-hosts/linux-x86_64/divider")]
    # A desktop package for Linux (the updater tests run on Linux).
    ldesk = [entry("desktop-linux-x86_64", "Divider"),
             entry("desktop-linux-x86_64", "divider-desktop"),
             dict(lin)]
    return [
        {"kind": "desktop", "platform": "windows-x86_64", "files": desktop},
        {"kind": "desktop", "platform": "linux-x86_64", "files": ldesk},
        {"kind": "host", "platform": "linux-x86_64", "files": [lin]},
        {"kind": "host", "platform": "windows-x86_64", "files": win},
        {"kind": "plugin", "platform": "linux-x86_64", "files": [{"future": True}]},
        {"kind": "host", "platform": "plan9-mips", "files": [dict(lin)]},
    ]

def manifest(channel, version, **over):
    m = {"format": 1, "product": "divider", "channel": channel, "version": version,
         "commit": COMMIT, "published": PUBLISHED, "protocol": 2, "min_protocol": 1,
         "notes": f"feat: release {version}\nfix: something", "packages": release(version)}
    m.update(over)
    return m

def write(path, m):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        json.dump(m, f, indent=2)
        f.write("\n")

write(os.path.join(feed, "stable", "manifest.json"), manifest("stable", "9.0.0"))
write(os.path.join(feed, "preview", "manifest.json"), manifest("preview", "9.1.0-preview.3"))
var = os.path.join(here, "variants")
write(os.path.join(var, "format2", "stable", "manifest.json"), manifest("stable", "9.0.0", format=2))
write(os.path.join(var, "product", "stable", "manifest.json"), manifest("stable", "9.0.0", product="other"))
for name, bad in [("dotdot", "../x"), ("backslash", "a\\divider")]:
    m = manifest("stable", "9.0.0")
    m["packages"][2]["files"][0]["path"] = bad
    write(os.path.join(var, name, "stable", "manifest.json"), m)
write(os.path.join(var, "comment", "stable", "manifest.json"), manifest("stable", "9.0.0"))
PY
sign() { # key file comment out
  rsign sign -W -s "$secret/$1.key" -t "$3" -x "$4" "$2" >/dev/null
}
c="2026-12-01T12:00:00Z"
sign test-primary "$here/feed/stable/manifest.json" "divider stable 9.0.0 $c" "$here/feed/stable/manifest.json.minisig"
sign test-backup "$here/feed/stable/manifest.json" "divider stable 9.0.0 $c" "$here/feed/stable/manifest.json.minisig.test-backup"
sign test-foreign "$here/feed/stable/manifest.json" "divider stable 9.0.0 $c" "$here/feed/stable/manifest.json.minisig.test-foreign"
sign test-primary "$here/feed/preview/manifest.json" "divider preview 9.1.0-preview.3 $c" "$here/feed/preview/manifest.json.minisig"
for v in format2 product dotdot backslash; do
  sign test-primary "$here/variants/$v/stable/manifest.json" "divider stable 9.0.0 $c" "$here/variants/$v/stable/manifest.json.minisig"
done
sign test-primary "$here/variants/comment/stable/manifest.json" "divider stable 8.0.0 $c" "$here/variants/comment/stable/manifest.json.minisig"
echo "make.sh: fixtures written to $here"
