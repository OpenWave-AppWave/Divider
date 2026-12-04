# Contract: `scripts/release.sh`

Implements FR-030–FR-033. Runs on the dev VPS (AGENTS.md toolchain). Produces the feed of
feed.md. Bash, `set -euo pipefail`, sources `scripts/dev-env.sh`.

## Synopsis

```text
scripts/release.sh [all|build|publish] --channel stable|preview
                   [--feed DIR] [--keys DIR] [--dist DIR] [--desktop-exe FILE]
scripts/release.sh keygen [--keys DIR]
```

| Option | Default | Meaning |
|---|---|---|
| `--feed DIR` | `$DIVIDER_ARTIFACTS/feed` (`artifacts/feed`) | feed root |
| `--keys DIR` | `$DIVIDER_RELEASE_KEYS`, else `~/.config/divider-release` | secret keys; refused when inside the repository (`git rev-parse --show-toplevel` prefix) |
| `--dist DIR` | `$DIVIDER_ARTIFACTS/release/<version>` | build output / publish input |
| `--desktop-exe FILE` | — | use FILE as `divider-desktop.exe` in the desktop package (rollback tests only; printed as a warning) |

Exit 0 on success; 1 with `release: <reason>` on stderr otherwise. Nothing is written to the feed
unless every check passed and the dist tree is complete.

## Version

- Stable: `version` = `[workspace.package] version` from `Cargo.toml`.
- Preview: `<that version>-preview.<git rev-list --count HEAD>`.
- Refused when not newer (SemVer, via `python3`) than the version in `<feed>/<channel>/manifest.json`
  ("release: 0.3.0 is not newer than 0.3.0 on stable; bump [workspace.package] version").
- `DIVIDER_VERSION=<version>` is exported for every build.

## `build`

Preconditions (checked first, in order): clean tree (`git status --porcelain` empty, else
"release: uncommitted changes"); tools present — `cargo`, `cargo-zigbuild`, `cargo-xwin`, Zig
(`dev-env.sh`), `python3`, and a signer for `publish` (below).

Builds, strictly one after another (shared target dir):

| Package dir | Command | Files |
|---|---|---|
| `host-linux-x86_64` | `cargo zigbuild --release -p divider-cli --target x86_64-unknown-linux-musl` | `divider` |
| `host-linux-aarch64` | same, `aarch64-unknown-linux-musl` | `divider` |
| `host-macos-aarch64` | `MACOSX_DEPLOYMENT_TARGET=13.0 cargo zigbuild --release -p divider-cli --target aarch64-apple-darwin` | `divider` |
| `host-macos-x86_64` | same, `x86_64-apple-darwin` | `divider` |
| `host-windows-x86_64` | `scripts/xwin.sh build --release -p divider-cli` + `scripts/conpty.sh <dir> x64` | `divider.exe`, `conpty.dll`, `OpenConsole.exe`, `CONPTY-LICENSE.txt` |
| `host-windows-aarch64` | only with `XWIN_ARM64=1`: `XWIN_TARGET=aarch64-pc-windows-msvc scripts/xwin.sh build --release -p divider-cli` + `scripts/conpty.sh <dir> arm64` | as above |
| `desktop-windows-x86_64` | `scripts/xwin.sh build --release -p divider-desktop -p divider-launcher` | `divider-desktop.exe`, `Divider.exe` (renamed from `divider-launcher.exe`); plus, by reference in the manifest, the `host-windows-x86_64` files and `divider-hosts/<platform>/…` from every other `host-*` dir |

`build` writes `<dist>/BUILD` (`version`, `commit`, `channel`) and `<dist>/SHA256SUMS`.

## `publish`

1. Read `<dist>/BUILD`; check every expected file exists (the package table above; arm64 only if
   built).
2. Copy `<dist>/<package dir>/*` to `<feed>/files/<version>/<package dir>/` (temp name, then rename
   the version dir).
3. Write the manifest with `python3` (feed.md example): sizes and SHA-256 computed from the copied
   files, URLs `../files/<version>/<package dir>/<file>`, `protocol`/`min_protocol` read from
   `crates/divider-proto/src/rpc.rs` constants (`PROTOCOL_VERSION`, `MIN_PROTOCOL`), `published` =
   now (UTC), `notes` = `git log --format=%s <previous manifest's commit>..HEAD` (all subjects when
   the previous commit is unknown), newest first, joined by `\n`, cut to 2,000 characters at a line
   boundary.
4. Sign: `rsign sign -s <keys>/primary.key -t "divider <channel> <version> <published>" -x
   <manifest>.minisig.tmp <manifest>.tmp` (or `minisign -S -s … -t … -x … -m …`). Then verify with
   the primary public key extracted from `crates/divider-client/src/update/keys.rs` (`rsign verify
   -P <key>` / `minisign -V -P <key>`); a mismatch (key not built in) fails: "release: the primary key
   is not the one built into this commit".
5. Rename `<manifest>.minisig.tmp` → `manifest.json.minisig`, then `<manifest>.tmp` →
   `manifest.json` in `<feed>/<channel>/`.
6. Stable only: when `<feed>/preview/manifest.json` is absent or older, write the same manifest with
   `"channel": "preview"` there and sign it (steps 3–5 with channel `preview`).
7. First-install zip: `python3 -m zipfile` equivalent script writing
   `<feed>/Divider-<version>-windows-x86_64.zip` with `Divider.exe`, `current`
   (`app-<version>-<sha16 of divider-desktop.exe>`), and `app-<id>/…` (desktop package files with
   their install paths, plus an empty `.complete`).
8. Prune the feed: keep `files/<v>/` and zips for versions referenced by `stable/` or `preview/`
   manifests plus the two newest other versions; delete the rest.
9. Print: version, channel(s), number of files and bytes added, removed versions, the feed path.

## `keygen`

- Refuses when `<keys>/primary.key` or `<keys>/backup.key` exists, or `<keys>` is inside the repo.
- `rsign generate -W -p <keys>/primary.pub -s <keys>/primary.key` (no password; mode 0600; keys dir
  0700); `rsign generate -p <keys>/backup.pub -s <keys>/backup.key` (asks a password).
- Prints both public keys and the snippet for `keys.rs`, and: "Move backup.key to offline storage
  and delete it from this machine."

## Signer

`rsign` from `.dev/cargo-home/bin` (`cargo install --root .dev/cargo-home rsign2`) or `minisign` on
`PATH`; missing both: "release: install rsign2 (cargo install --root .dev/cargo-home rsign2)".

## Tests (`scripts/release-test.sh`, no cargo)

Fake dist tree with tiny files for every package, a temporary keys dir from `keygen`-equivalent
`rsign generate -W` twice, a temporary feed: `publish --channel preview` then `--channel stable`
(newer) → both manifests verify with the test public key (passed through `DIVIDER_RELEASE_PUBKEY`
instead of `keys.rs` for the test only), preview mirrors stable, every listed file's SHA-256 and
size match, the zip opens and holds `current` + `.complete`; a second `publish` of the same version is
refused; a dirty-tree `build` is refused; `--keys` inside the repo is refused; `git ls-files` holds
no file whose first line is `untrusted comment: … secret key`. The same manifests are fed to the
`divider-client` feed tests (feed fixtures).
