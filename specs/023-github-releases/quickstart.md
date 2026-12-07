# Quickstart: GitHub Releases and Updates (spec 023)

Validation guide for the owner and the integrator. Contracts: [workflow](contracts/workflow.md),
[release](contracts/github-release.md), [clients](contracts/client-github.md),
[install scripts](contracts/install-scripts.md), [panel](contracts/desktop-ui.md). Repository:
`OpenWave-AppWave/Divider`. Commands run from the main checkout on the VPS unless marked "Windows" or
"Mac".

## §1 One-time repository setup (integrator, with the owner's approval)

Never print the key; every command below reads it from the file.

```sh
R=OpenWave-AppWave/Divider
# Environment "release", deployable only from tags v*
gh api -X PUT "repos/$R/environments/release" \
  -F 'deployment_branch_policy[protected_branches]=false' \
  -F 'deployment_branch_policy[custom_branch_policies]=true'
gh api -X POST "repos/$R/environments/release/deployment-branch-policies" -f name='v*' -f type=tag

# The primary signing key as an environment secret (contents of the file, read from stdin)
gh secret set DIVIDER_RELEASE_KEY --env release --repo "$R" < ~/.config/divider-release/primary.key

# Recommended: immutable releases, and v* tags only by admins
gh api -X PUT "repos/$R/immutable-releases"
gh api -X POST "repos/$R/rulesets" --input - <<'JSON'
{"name":"release tags","target":"tag","enforcement":"active",
 "conditions":{"ref_name":{"include":["refs/tags/v*"],"exclude":[]}},
 "rules":[{"type":"creation"},{"type":"update"},{"type":"deletion"}],
 "bypass_actors":[{"actor_id":5,"actor_type":"RepositoryRole","bypass_mode":"always"}]}
JSON
```

Check: `gh secret list --env release --repo "$R"` shows `DIVIDER_RELEASE_KEY` (no value);
`gh api "repos/$R/environments/release" --jq .deployment_branch_policy` shows custom policies;
`gh api "repos/$R/actions/permissions/workflow"` still says `"default_workflow_permissions":"read"`.

Owner reminder (risk 5 in plan.md): `~/.config/divider-release/backup.key` and
`BACKUP-PASSWORD.txt` are still on the VPS. Move both to offline storage and delete them here; the
backup key never goes to GitHub.

## §2 Dry run (after T001–T008 are on `main`)

```sh
gh workflow run release.yml --repo "$R" --ref main
gh run watch --repo "$R" "$(gh run list --repo "$R" --workflow release.yml --limit 1 --json databaseId --jq '.[0].databaseId')"
```

Expected: `version` prints a preview version for `main`; all build jobs green; `publish` skipped
(not a tag); `macos-desktop` green or red without failing the run. Download one artifact to look at
the tree: `gh run download <id> --repo "$R" -n pkg-host-linux-x86_64 -D .dev/tmp/dry`.

## §3 First tag and the gate (T009)

```sh
git fetch origin main
scripts/release.sh tag-version --head          # on an up-to-date main checkout: version=0.0.1-preview.<N>
V=0.0.1-preview.<N>                           # from the line above
git tag "v$V" origin/main && git push origin "v$V"
gh run watch --repo "$R" "$(gh run list --repo "$R" --workflow release.yml --limit 1 --json databaseId --jq '.[0].databaseId')"
```

Verify from the VPS (nothing here needs the secret key):

```sh
G=artifacts/023-gate/$V; mkdir -p "$G"
gh release view "v$V" --repo "$R" --json isPrerelease,isDraft,assets --jq '{isPrerelease,isDraft,n:(.assets|length)}'
#   → {"isPrerelease":true,"isDraft":false,"n":19}
gh release download "v$V" --repo "$R" -D "$G"
PUB=$(sed -n 2p ~/.config/divider-release/primary.pub)
rsign verify -P "$PUB" -x "$G/manifest.json.minisig" "$G/manifest.json"
#   → Signature and comment signature verified / Trusted comment: divider preview <V> <published>
python3 - "$G" "$V" <<'PY'
import hashlib, json, os, sys
d, v = sys.argv[1:]
m = json.load(open(os.path.join(d, "manifest.json")))
assert m["version"] == v and m["channel"] == "preview" and m["format"] == 1
base = f"https://github.com/OpenWave-AppWave/Divider/releases/download/v{v}/"
n = 0
for p in m["packages"]:
    for f in p["files"]:
        assert f["url"].startswith(base), f["url"]
        a = os.path.join(d, f["url"][len(base):])
        b = open(a, "rb").read()
        assert len(b) == f["size"] and hashlib.sha256(b).hexdigest() == f["sha256"], a
        n += 1
old = json.load(open("artifacts/feed/preview/manifest.json"))
shape = lambda m: sorted((p["kind"], p["platform"], tuple(sorted(f["path"] for f in p["files"]))) for p in m["packages"])
assert shape(m) == shape(old), "packages/paths differ from release.sh"
print("ok:", n, "files verified; packages and paths equal the 288 feed")
PY
unzip -l "$G/Divider-$V-windows-x86_64.zip" | grep -E ' current$|\.complete$'
```

Then record in `specs/023-github-releases/tasks.md` (T009): run time, asset count/size, macOS desktop
result (built? size), anything fixed.

## §3b Bridge for installs of 288 and older (owner's Windows desktop)

```sh
cp "$G/manifest.json" "$G/manifest.json.minisig" artifacts/feed/preview/
```

Windows (installed 288, source = the owner's feed folder): Updates → Check now → "Downloading …" →
"Restart to update" → restart: the app reports version `<V>`; the source still shows the folder. Then
select "GitHub" (after US5 lands) and Check now: "Up to date".

## §4 Windows install (owner; Windows 11, fresh user or VM)

```powershell
irm https://raw.githubusercontent.com/OpenWave-AppWave/Divider/main/scripts/install.ps1 | iex
```

| # | Check | Expected |
|---|---|---|
| 1 | Output | `Divider <V> installed in C:\Users\<you>\AppData\Local\Divider. Start it from the Start menu (Divider).` |
| 2 | Start menu → Divider | App starts; Updates panel shows "Source (•) GitHub" and channel Preview |
| 3 | Run the line again | "Divider is already installed …; it updates itself"; nothing changes |
| 4 | Windows PowerShell 5.1 and PowerShell 7 | both work |
| 5 | `$env:DIVIDER_CHANNEL='stable'` (no stable release yet) | `divider install: No stable release on GitHub yet`, nothing installed |
| 6 | A folder `%LOCALAPPDATA%\Divider` with an unrelated file | stops, folder untouched |
| 7 | Uninstall per README | folder and shortcut gone |
| 8 | Tamper test (SC-007): `gh release download v<V> -D C:\t\download\v<V>`, `Set-Content C:\t\latest v<V>`, change one byte of `C:\t\download\v<V>\host-windows-x86_64-conpty.dll`, then `$env:DIVIDER_INSTALL_BASE='file:///C:/t'` and run the line again on a machine without Divider | `divider install: conpty.dll does not match its fingerprint`; `%LOCALAPPDATA%\Divider` does not exist |

## §5 Updates from GitHub (after US2 + US5)

| # | Where | Check | Expected |
|---|---|---|---|
| 1 | Windows, installed by §4 | publish a newer preview tag; Check now | downloads, "Restart to update", restarts into it |
| 2 | Windows | Updates → Folder → empty → close panel | source still GitHub |
| 3 | Windows | Folder with a path, then GitHub | check reads GitHub; desktop.json has no `source` |
| 4 | VPS | `divider update --check --channel preview` with no `[update]` settings | reports the newest preview from GitHub |
| 5 | VPS | `divider update --check --channel stable` | `No stable release on GitHub yet`, exit 1 |
| 6 | VPS | count API calls of one preview check: `curl -sI https://api.github.com/rate_limit` before/after (`x-ratelimit-used`) | +1 (stable check: +0) |

## §6 Linux and macOS install

```sh
# VPS containers (x86_64 needs an x86_64 host or emulation; aarch64 runs natively here)
docker run --rm alpine sh -c 'apk add -q curl && curl -fsSL https://raw.githubusercontent.com/OpenWave-AppWave/Divider/main/scripts/install.sh | sh && ~/.local/bin/divider --version'
docker run --rm ubuntu:24.04 sh -c 'apt-get -qq update && apt-get -qq install -y curl >/dev/null && curl -fsSL https://raw.githubusercontent.com/OpenWave-AppWave/Divider/main/scripts/install.sh | sh && ~/.local/bin/divider --version'
```

Mac (owner, Apple Silicon and, if available, Intel): the same `curl … | sh` line in Terminal →
`~/.local/bin/divider --version` prints `<V>`; `divider update --check` works.

Expected text when `~/.local/bin` is not on `PATH`: the `Add ~/.local/bin to PATH …` hint.

## §7 Automated checks (integrator, when no other build runs on the shared target dir)

```sh
. scripts/dev-env.sh
cargo test -p divider-proto -p divider-client -p divider-core -p divider-cli
cargo test -p divider-desktop --no-default-features
scripts/xwin.sh clippy -p divider-desktop -- -D warnings
cargo fmt --check && cargo clippy --all-targets -- -D warnings
scripts/release-test.sh && scripts/install-test.sh
command -v pwsh && pwsh -NoProfile -Command '$e=$null; [void][System.Management.Automation.Language.Parser]::ParseFile("scripts/install.ps1",[ref]$null,[ref]$e); if ($e) { $e; exit 1 }'
```
