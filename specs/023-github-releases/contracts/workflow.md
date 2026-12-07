# Contract: `.github/workflows/release.yml`

Implements FR-001–FR-010, FR-012–FR-013. Research R6–R9. Produces the release of
github-release.md through `scripts/release.sh tag-version` and `scripts/release.sh github`.

## Triggers, permissions, concurrency

```yaml
name: release
on:
  push:
    tags: ['v*']
  workflow_dispatch: {}          # dry run: builds everything, never publishes
permissions:
  contents: read
concurrency:
  group: release
  cancel-in-progress: false
env:
  RUST_TOOLCHAIN: "1.100.1"
  ZIG_VERSION: "0.17.1"
  CARGO_TERM_COLOR: never
  CARGO_INCREMENTAL: "0"
```

No `pull_request`, `pull_request_target`, `workflow_run` or `schedule` trigger. Every action is a
first-party action pinned to a full commit SHA with the version in a comment
(`actions/checkout@<sha> # v5.x`): `actions/checkout`, `actions/cache`, `actions/upload-artifact`,
`actions/download-artifact`. Every checkout sets `persist-credentials: false`.

## Jobs

```text
version ──┬── linux (x86_64, aarch64) ─┐
          ├── macos ───────────────────┤
          ├── windows-x64 ─────────────┼── publish (tags only, environment release)
          ├── windows-arm64 ───────────┘
          └── macos-desktop (continue-on-error; artifact only)
```

### `version` (`ubuntu-24.04`)

1. Checkout with `fetch-depth: 0` (commit count, `origin/main` ancestry).
2. Tag runs: `gh release list --repo "$GITHUB_REPOSITORY" --limit 100 --json tagName,isPrerelease,isDraft
   --jq '.[] | select(.isDraft | not) | "\(.tagName) \(.isPrerelease)"' > published.txt`
   (`GH_TOKEN: ${{ github.token }}`), then
   `scripts/release.sh tag-version "$GITHUB_REF_NAME" --published published.txt >> "$GITHUB_OUTPUT"`.
   Dispatch runs: `scripts/release.sh tag-version --head >> "$GITHUB_OUTPUT"` (preview version of
   `HEAD`, no newer check).
3. Outputs: `version`, `channel`, `prerelease`, `commit`.

A refused tag fails here; no build starts.

### Common build steps

Every build job: `needs: version`; checkout (`fetch-depth: 1`); `rustup toolchain install
"$RUST_TOOLCHAIN" --profile minimal --target <targets>` and `rustup default "$RUST_TOOLCHAIN"`;
`actions/cache` of `~/.cargo/registry/index`, `~/.cargo/registry/cache`, `~/.cargo/git/db`, key
`cargo-<runner.os>-<runner.arch>-<hashFiles('Cargo.lock')>` (restore key without the hash); **no
target-dir cache**; `DIVIDER_VERSION=${{ needs.version.outputs.version }}` in the build step's env;
`cargo … --release --locked`; smoke check; copy the outputs into `dist/<package dir>/`; upload
`actions/upload-artifact` name `pkg-<package dir>`, path `dist/`, `retention-days: 7`,
`if-no-files-found: error`.

**Zig** (jobs marked "Zig"): `actions/cache` of `${{ runner.temp }}/zig-$ZIG_VERSION` keyed by
version+platform; on a miss download from `https://ziglang.org/download/0.17.1/` and check SHA-256
before extracting; add to `PATH`. Pinned (from the official `index.json`, 2026-12-07):

| Platform | File | SHA-256 |
|---|---|---|
| x86_64-linux | `zig-x86_64-linux-0.17.1.tar.xz` | `3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a` |
| aarch64-linux | `zig-aarch64-linux-0.17.1.tar.xz` | `a1546d5646eb184437918d6635ca6b762a0e889eac09cef720ee7a1ed3fe7795` |
| x86_64-windows | `zig-x86_64-windows-0.17.1.zip` | `b03f477a1943673e02aca0f570e8030dffd536ce1f45cbc4d3326ec31159562e` |
| aarch64-windows | `zig-aarch64-windows-0.17.1.zip` | `4789895bdb1e312a2ea73b2a7c0a0cc8d2ab62ba6976e834a7c54cf443377c15` |

**Smoke check**: `out=$(<binary> --version)`; the output MUST contain the version, else the job fails
("built version <out> is not <version>").

### `linux` (matrix; Zig)

| `arch` | `runs-on` | Target |
|---|---|---|
| `x86_64` | `ubuntu-24.04` | `x86_64-unknown-linux-musl` |
| `aarch64` | `ubuntu-24.04-arm` | `aarch64-unknown-linux-musl` |

`cargo install --locked cargo-zigbuild --version 0.24.1` (its binary cached with the registry cache
key + `-zigbuild-0.24.1`); `cargo zigbuild --release --locked -p divider-cli --target <target>`;
smoke; `dist/host-linux-<arch>/divider`.

### `macos` (`macos-15`)

Targets `aarch64-apple-darwin`, `x86_64-apple-darwin`; env `MACOSX_DEPLOYMENT_TARGET=13.0`;
`cargo build --release --locked -p divider-cli --target <t>` for both (one after the other); smoke for
aarch64; `lipo -archs` = `x86_64` for x86_64; `dist/host-macos-aarch64/divider`,
`dist/host-macos-x86_64/divider`; two artifacts.

### `windows-x64` (`windows-2025`; Zig; `shell: bash`)

`cargo build --release --locked --target x86_64-pc-windows-msvc -p divider-cli -p divider-desktop
-p divider-launcher` (MSVC `link.exe`, ghostty source build with Zig — research R7); smoke
`divider.exe --version`; `dist/host-windows-x86_64/divider.exe`,
`dist/desktop-windows-x86_64/divider-desktop.exe`, `dist/desktop-windows-x86_64/Divider.exe` (renamed
from `divider-launcher.exe`); artifacts `pkg-host-windows-x86_64`, `pkg-desktop-windows-x86_64`.
ConPTY files are added by `publish`.

### `windows-arm64` (`windows-11-arm`; Zig; `shell: bash`)

`cargo build --release --locked --target aarch64-pc-windows-msvc -p divider-cli`; smoke;
`dist/host-windows-aarch64/divider.exe`; artifact `pkg-host-windows-aarch64`.

### `macos-desktop` (`macos-15`, `continue-on-error: true`)

`cargo build --release --locked --target aarch64-apple-darwin -p divider-desktop -p
divider-launcher`; on success uploads artifact `macos-desktop-aarch64-experimental` (both binaries
and a `BUILD` file with version and commit, `retention-days: 30`). Not in `publish.needs`; never a
release asset.

### `publish` (`ubuntu-24.04`)

```yaml
needs: [version, linux, macos, windows-x64, windows-arm64]
if: startsWith(github.ref, 'refs/tags/v')
environment: release
permissions:
  contents: write
```

1. Checkout `fetch-depth: 0` (notes).
2. `actions/download-artifact` `pattern: pkg-*`, `merge-multiple: true`, `path: dist`.
3. Write `dist/BUILD` (`version=`, `commit=`, `channel=` from `version` outputs).
4. `actions/cache` of `.dev/cache/conpty` (key `conpty-1.25.261109001`); `scripts/conpty.sh
   dist/host-windows-x86_64 x64` and `scripts/conpty.sh dist/host-windows-aarch64 arm64`.
5. `cargo install --locked rsign2 --version 0.6.7` (binary cached, key `rsign2-0.6.7`); write
   `published.txt` as in `version` step 2 (for the notes).
6. Signing step only:
   ```bash
   mkdir -p "$RUNNER_TEMP/keys"
   (umask 077; printf '%s\n' "$DIVIDER_RELEASE_KEY" > "$RUNNER_TEMP/keys/primary.key")
   scripts/release.sh github --dist dist --out out --repo "$GITHUB_REPOSITORY" \
     --tag "$GITHUB_REF_NAME" --published published.txt --keys "$RUNNER_TEMP/keys"
   ```
   with `env: DIVIDER_RELEASE_KEY: ${{ secrets.DIVIDER_RELEASE_KEY }}` on this step only.
7. `if: always()`: `rm -rf "$RUNNER_TEMP/keys"`.
8. `gh release create "$GITHUB_REF_NAME" --repo "$GITHUB_REPOSITORY" --draft --verify-tag --title
   "Divider $VERSION" --notes-file out/NOTES.md $([ "$PRERELEASE" = true ] && echo --prerelease)
   out/assets/*` (`GH_TOKEN: ${{ github.token }}`).
9. `gh release edit "$GITHUB_REF_NAME" --draft=false` plus `--latest` (stable) or `--latest=false`
   (preview).
10. Public check: `curl -fsSL` of `https://github.com/$GITHUB_REPOSITORY/releases/download/$TAG/manifest.json`
    and `.minisig`; their SHA-256 MUST equal `out/assets/`'s; then `rsign verify -P <primary from
    keys.rs>` on the downloaded pair.
11. `if: failure()` after step 8: `gh release delete "$GITHUB_REF_NAME" --yes` only when the release
    is still a draft (`gh release view --json isDraft`); the tag is kept.

## Failure behaviour

| Failure | Result |
|---|---|
| `version` refuses the tag | Run fails; no build, no release. |
| A required build fails or its smoke check fails | `publish` is skipped; no release. |
| `macos-desktop` fails | Ignored (annotation only). |
| `release.sh github` fails (missing file, key mismatch, install-script keys ≠ `keys.rs`) | No release created. |
| Upload or publish fails | Draft deleted; no public release. |
| Public check fails | Run fails after publishing; the integrator investigates (the release is already immutable when that setting is on). |

## Secrets and settings the workflow expects

| Item | Where | Value |
|---|---|---|
| Environment `release` | repository settings | deployment branches and tags: "Selected", tag pattern `v*` only |
| `DIVIDER_RELEASE_KEY` | environment secret of `release` | contents of `~/.config/divider-release/primary.key` |
| Default `GITHUB_TOKEN` permission | repository settings | `read` (observed) |
| Immutable releases | repository settings | recommended on |
| Tag ruleset `v*` | repository settings | recommended: restrict creations/updates/deletions to admins |
