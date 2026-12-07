# Research: GitHub Releases and Updates (spec 023)

Date: 2026-12-07. Sources are linked; "observed" marks what was checked on 2026-12-07 from the VPS
(public GETs only, no build). Decisions at the end (D1–D12) were taken by **integrator-proxy** (owner
unreachable for details); round 14 answers are in docs/decisions.md.

## R1. What spec 013 fixes (must not change)

Read: `specs/013-auto-update/` (spec, data-model, contracts feed/release/desktop-install/cli),
`crates/divider-client/src/update/*`, `crates/divider-launcher`, `scripts/release.sh`.

- **Release list** (`manifest.json`, format 1): `format`, `product: "divider"`, `channel`,
  `version` (SemVer), `commit` (40 hex), `published` (RFC 3339 UTC), `protocol`/`min_protocol`,
  `notes` (≤ 2,000 chars), `packages[]` of `{kind: desktop|host, platform, files[{path, url, size,
  sha256}]}`. Unknown fields ignored; anything a format-1 reader would misread needs `format: 2`.
- **`url`** is resolved against the manifest location; **absolute `http(s)://` URLs are accepted
  from any source, including folder sources** (`feed::resolve`, `feed.rs:333-338`, test
  `resolve(&http, "https://gh.example/r/a")`). This is what makes a GitHub-hosted list readable by
  already installed clients (R12).
- **Signature**: minisign "ED" (prehashed) by one of two keys in `update/keys.rs` (primary
  `RWQjQmKL…` = key id `F92E83E68B624223`, backup offline); trusted comment
  `divider <channel> <version> <published>` checked against the manifest after the signature.
- **Channel check**: `feed::parse(bytes, channel)` refuses a list whose `channel` differs from the
  requested one (`WrongChannel`); `release.sh` therefore mirrors every stable list into `preview/`
  re-signed with `"channel": "preview"`.
- **Order of checks** (feed.md "Verification"): sig ≤ 4 KiB, manifest ≤ 1 MiB → signature → parse →
  comment → newer than running → package for platform → per-file size + SHA-256 while downloading.
- **Fetching**: folder/`file://` via `std::fs`; `http(s)` via the system `curl` with
  `--fail --location --proto =http,https --proto-redir =http,https`, `--max-filesize`, 60 s for small
  files, stall detection and resume for files (`fetch.rs`). Windows uses
  `%SystemRoot%\System32\curl.exe` (Windows 10 1803+).
- **Sources**: `UpdateSource::{Folder, FileUrl, Http}`; `manifest(channel)` =
  `<source>/<channel>/manifest.json`; `zip(version, platform)` for unmanaged copies. Desktop
  `desktop.json` `updates {source?, channel = stable, auto_check = true}`; CLI `settings.toml
  [update] source?, channel`. No source → nothing is checked (`State::NoSource`, CLI "no update
  source").
- **Desktop install**: launcher `Divider.exe` + `current`/`previous`/`trial`/`failed` +
  `app-<version>-<sha16 of divider-desktop.exe>\` with `.complete`; first install from
  `Divider-<version>-windows-x86_64.zip` (`Divider.exe`, `current`, `app-<id>/…`, `.complete`; the
  app folder has no copy of `Divider.exe`, the updater's has — both work).
- **Host install** (`divider update`, `install_host`): `~/.divider/bin/<version>-<sha16>/divider`
  (the SSH bootstrap's install id, `bootstrap::install_id`), then repoint `~/.local/bin/{divider,dv}`
  links that point into `~/.divider` (`update.rs::relink`); `links.rs` creates them only when
  `~/.local/bin` is on `PATH`, never touches foreign files, never edits shell startup files.
- **Version**: `divider_proto::version::VERSION` = `DIVIDER_VERSION` at build time, else the crate
  version; preview = `<workspace version>-preview.<git rev-list --count HEAD>`; SemVer precedence via
  the `semver` crate.
- **Schedule**: first check 10 s after the first frame, then every 6 h, "Check now"; one job at a
  time; restart only by the owner. Unchanged by 023.

## R2. Today's release layout → GitHub assets

`scripts/release.sh build` makes a dist tree, `publish` copies it to
`<feed>/files/<version>/<package dir>/<file>` and writes manifests with relative URLs
(`../files/…`):

| Package dir | Files |
|---|---|
| `host-linux-x86_64`, `host-linux-aarch64`, `host-macos-aarch64`, `host-macos-x86_64` | `divider` |
| `host-windows-x86_64`, `host-windows-aarch64` (with `XWIN_ARM64=1`) | `divider.exe`, `conpty.dll`, `OpenConsole.exe`, `CONPTY-LICENSE.txt` |
| `desktop-windows-x86_64` | `divider-desktop.exe`, `Divider.exe` (renamed launcher) |

Manifest packages: one `host` package per `host-*` dir; one `desktop/windows-x86_64` package =
`Divider.exe`, `divider-desktop.exe`, the four Windows x86_64 host files, and
`divider-hosts/<platform>/<file>` for every other `host-*` dir (including `windows-aarch64`).

GitHub release assets are a flat namespace per release (≤ 1,000 assets, each < 2 GiB, names must be
unique; [About releases](https://docs.github.com/en/repositories/releasing-projects-on-github/about-releases)).
Mapping chosen: asset name = `<package dir>-<file>` (e.g. `host-linux-x86_64-divider`,
`host-windows-aarch64-conpty.dll`, `desktop-windows-x86_64-Divider.exe`), plus `manifest.json`,
`manifest.json.minisig`, `Divider-<version>-windows-x86_64.zip`. The manifest's `path` (install name)
is unchanged; only `url` differs, and it is absolute:
`https://github.com/OpenWave-AppWave/Divider/releases/download/<tag>/<asset>`. All names stay inside
`[A-Za-z0-9._-]`, which GitHub keeps as is.

## R3. GitHub Releases behaviour

- **Latest release**: `GET /repos/{o}/{r}/releases/latest` and the web URL
  `https://github.com/{o}/{r}/releases/latest` give the most recent non-draft, non-pre-release release
  by creation date, not by version
  ([REST releases](https://docs.github.com/en/rest/releases/releases),
  [community #207448](https://github.com/orgs/community/discussions/207448)). Pre-releases are never
  "latest" (`make_latest` refuses them).
- **Web redirects** (observed): `https://github.com/cli/cli/releases/latest` → `302 Location:
  https://github.com/cli/cli/releases/tag/v2.106.1`; `…/releases/latest/download/<name>` → `302` to
  `…/releases/download/<tag>/<name>` → `302` to `https://release-assets.githubusercontent.com/…`
  (signed, short-lived URL). These github.com responses carry no `x-ratelimit-*` headers: they are not
  REST API calls. With **no release** (our repository today, observed):
  `https://github.com/OpenWave-AppWave/Divider/releases/latest` → `302 Location: …/releases` (no tag).
  Documented: [Linking to releases](https://docs.github.com/en/repositories/releasing-projects-on-github/linking-to-releases).
- **Listing**: `GET /repos/{o}/{r}/releases?per_page=N` (≤ 100, newest first, drafts only for
  authorised callers); each item has `tag_name`, `draft`, `prerelease`, `assets[].name`,
  `browser_download_url`. Observed on our repository: `200`, `cache-control: public, max-age=60`,
  `etag`, `x-ratelimit-limit: 60`.
- **Rate limit**: anonymous REST requests: 60 per hour per IP address; exceeding returns `403` or
  `429` with `x-ratelimit-remaining: 0` and `x-ratelimit-reset` (epoch seconds); retrying while limited
  may get an integration banned. Conditional requests (`If-None-Match`) returning `304` are free
  **only when authenticated** — anonymous 304s still count
  ([Rate limits](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api),
  [Best practices](https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api#use-conditional-requests)).
  So ETags would not save anything for our anonymous clients.
- **Immutable releases**: when enabled, a published release's assets and tag cannot be changed or
  deleted, the tag name cannot be reused, and GitHub writes a release attestation. Recommended flow:
  create a draft, attach every asset, publish
  ([Immutable releases](https://docs.github.com/en/code-security/supply-chain-security/understanding-your-software-supply-chain/immutable-releases)).
  Observed: disabled on our repository (`GET …/immutable-releases` → `enabled: false`).
- **Repository settings** (observed): public, default branch `main`, Actions enabled (all actions
  allowed, SHA pinning not required), default `GITHUB_TOKEN` permission `read`, no environments, no
  rulesets, no secrets.

## R4. Finding the newest release within the rate limit

| Need | Request | Counted? |
|---|---|---|
| Newest stable tag | `GET https://github.com/<repo>/releases/latest` without following redirects; tag from `Location: …/releases/tag/<tag>`; `Location: …/releases` = no stable release | no (web) |
| Newest preview tag | `GET https://api.github.com/repos/<repo>/releases?per_page=10` → highest SemVer `tag_name` among non-draft items that have both `manifest.json` and `manifest.json.minisig` assets (pre-releases and releases) | 1 |
| List + signature + files | `https://github.com/<repo>/releases/download/<tag>/<asset>` (follows redirects to `release-assets.githubusercontent.com`) | no (web) |

- Fetching `releases/latest/download/manifest.json` directly would be one request shorter but can
  read the list and the signature from two different releases when one is published in between, and
  then fail as "bad signature". Resolving the tag first and addressing everything by tag avoids that.
- Budget: desktop 4 scheduled checks a day + manual; TUI ≤ 4 a day (6-hour cache); `divider update`
  on demand. Stable: 0 counted requests; preview: 1 per check → ~5/day per installation, 360
  installations behind one address before the hourly limit could bind. A `403`/`429` with
  `x-ratelimit-remaining: 0` ends the check with "GitHub's limit for anonymous update checks from this
  network is reached; next check after HH:MM" (`x-ratelimit-reset`); a `retry-after` header is used
  the same way. No retry loop.
- `per_page=10`: a release has ~20 assets, the JSON of one release with assets is ~25–40 KB, so 10
  releases stay well under the 4 MiB response limit chosen for this request. Only `tag_name`, `draft`,
  `prerelease` and `assets[].name` are read.
- The list's `version` must equal the tag's version: a release whose signed list names another
  version is refused (`BadManifest`), so a mislabelled release cannot pass as newer.
- curl: the tag probe uses no `--location` and reads `%{redirect_url}`; downloads keep 013's flags
  with `--proto =https --proto-redir =https` for GitHub addresses; the API request sends
  `Accept: application/vnd.github+json` and `X-GitHub-Api-Version: 2022-11-28`, and writes headers
  with `--dump-header` (works on Windows' curl 7.55+, unlike `%{header_json}`).

## R5. Channels on GitHub

One release = one list, so a stable release cannot carry a second, preview-labelled list without a
second signed asset and a second asset name per channel. Instead the **client rule** changes: on the
preview channel a list labelled `stable` is accepted (the trusted comment is still checked against
the list's own channel); on the stable channel a `preview` list is still refused. This is exactly
what 013's mirror achieved, without a second signature. The folder mirror in `release.sh` stays for
older clients. A preview client is never offered an older version (version comparison is
unchanged).

## R6. Versions and tags

- Tag forms: `v<base>-preview.<N>` (pre-release) and `v<base>` (release); `<base>` =
  `[workspace.package] version` at the tagged commit (`0.0.1` today); `<N>` = `git rev-list --count
  <tag commit>`. Same numbering as `release.sh`, so GitHub previews continue the folder-feed sequence:
  `main` has 293 commits today (observed), the last folder release is `0.0.1-preview.288`, so any new
  preview tag on `main` is newer.
- The tagged commit must be reachable from `origin/main` (`git merge-base --is-ancestor`): commit
  counts are only increasing along `main`, and only reviewed code is released.
- SemVer: `0.0.1-preview.N < 0.0.1`, so a stable `0.0.1` is newer than every `0.0.1` preview; after a
  stable release the base version must be bumped before the next preview (otherwise the preview tag is
  refused as not newer — FR-013 — like `release.sh`'s "bump [workspace.package] version").
- Version built in: `DIVIDER_VERSION=<tag without v>` for every build job (013's single source).
- Other `v*` tags fail the first job with the expected tag printed
  (`expected v0.0.1-preview.301 for 8f3c…`).

## R7. GitHub Actions

**Runners** (public repositories, free;
[runners reference](https://docs.github.com/en/actions/reference/runners/github-hosted-runners),
[arm64 GA](https://github.blog/changelog/2025-08-07-arm64-hosted-runners-for-public-repositories-are-now-generally-available),
images: [actions/runner-images](https://github.com/actions/runner-images)), observed 2026-12-07:

| Label | CPU / RAM / disk | Notes |
|---|---|---|
| `ubuntu-24.04` | 4 x64 / 16 GB / 14 GB | Rust 1.100.1, rustup, GitHub CLI 2.106.0 |
| `ubuntu-24.04-arm` | 4 arm64 / 16 GB / 14 GB | |
| `windows-2025` (`windows-latest`) | 4 x64 / 16 GB / 14 GB | VS 2022 Enterprise 17.14 (MSVC, Windows SDK), Rust 1.100.1 |
| `windows-11-arm` | 4 arm64 / 16 GB / 14 GB | Rust 1.100.1, rustup 1.29.3 |
| `macos-15` (`macos-latest`) | 3 M1 / 7 GB / 14 GB | Xcode 16.4 default (Metal compiler included), Rust 1.100.1 |
| `macos-15-intel` | 4 Intel / 14 GB | not needed (x86_64 is cross-built on arm64) |

**Rust**: pin `RUST_TOOLCHAIN=1.100.1` (what built 288 on the VPS; ≥ 1.96 required by `ghostty-vt`)
with `rustup toolchain install --profile minimal --target …`; no third-party toolchain action. No
`rust-toolchain.toml` (it would change local development).

**libghostty-vt** (`ghostty-vt-sys` 0.9.0 README, registry copy): macOS → prebuilt static library
from the XCFramework (no Zig); Linux (glibc, musl) and **Windows MSVC built natively** → source build
with Zig 0.17.x; Windows MSVC can instead link the prebuilt GNU-ABI zip with
`GHOSTTY_VT_PREBUILT_MSVC=1` and lld (what `xwin.sh` does on the VPS). Release files are pinned by
SHA-256 in the crate's `GHOSTTY.lock`.

- Zig 0.17.1 (the version in `.dev/tools/zig`) from `ziglang.org/download/0.17.1/` with its SHA-256
  from the official `index.json` pinned in the workflow, cached with `actions/cache` keyed by
  version+target (Zig asks CI users not to hammer ziglang.org).
- **Windows x86_64** (`windows-2025`): `cargo build --release --locked --target
  x86_64-pc-windows-msvc -p divider-cli -p divider-desktop -p divider-launcher` with MSVC `link.exe`
  and the ghostty source build (crate default on a Windows host). The vendored `gpui-pre-windows`
  compiles shaders at run time (vendor/README patch 1), so no `fxc.exe` step; `embed-resource` uses the
  SDK's `rc.exe` natively. Fallback if the first tag run fails here: `GHOSTTY_VT_PREBUILT_MSVC=1` with
  `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=rust-lld` inside the MSVC developer environment; last
  resort, today's proven cross build (`scripts/xwin.sh`) on `ubuntu-24.04`.
- **Windows arm64 host** (`windows-11-arm`): native `aarch64-pc-windows-msvc` build of `divider-cli`
  with Zig 0.17.1 `aarch64-windows`.
- **macOS hosts** (`macos-15`): `aarch64-apple-darwin` native and `x86_64-apple-darwin` cross with
  Xcode's SDK, `MACOSX_DEPLOYMENT_TARGET=13.0` (as `release.sh`); the VPS's SDK stubs
  (`macos-sdk-stubs.sh`) are not needed with a real SDK.
- **Linux musl hosts**: `cargo-zigbuild` 0.24.1 (VPS version, `cargo install --locked`) + Zig on
  `ubuntu-24.04` (x86_64) and `ubuntu-24.04-arm` (aarch64), each for its own musl target, so each
  job can run its binary.
- **Smoke check**: each job runs the built `divider --version` where the runner can execute it
  (Linux both, macOS aarch64, Windows both) and compares with the version; macOS x86_64 is checked
  with `lipo -archs` (= `x86_64`).
- **Caching**: `~/.cargo/registry` and `~/.cargo/git` only (contents verified by `Cargo.lock`
  checksums), keyed by OS+target+`Cargo.lock`; **no target-dir cache** for release builds
  (reproducibility; no cache poisoning path into signed binaries). Caches created on the default
  branch are readable by tag runs.
- **Artifacts**: `actions/upload-artifact` per job (name `pkg-<package dir>`, retention 7 days),
  `actions/download-artifact` with `pattern: pkg-*`, `merge-multiple: true` in the publish job → the
  same dist tree `release.sh build` makes. Executable bits are lost in artifact zips; irrelevant for
  assets (installers set modes).
- **Publishing**: the preinstalled GitHub CLI (`gh release create <tag> --draft --verify-tag
  --title … --notes-file … [--prerelease] <assets>`, then `gh release edit <tag> --draft=false
  [--latest]`) instead of `softprops/action-gh-release` (third-party code in the job that holds the
  release key).
- **Signing**: `rsign2` 0.6.7 (`cargo install --locked rsign2@0.6.7`, the VPS's signer; the keys were
  made by it with `-W`, no password) through `release.sh`'s existing `sign_verify` (signs, then
  verifies with the primary key read from `keys.rs` of the tagged commit). minisign 0.12 reads the same
  keys (observed: it verifies the 288 list, see R10).
- **Secrets hygiene** ([secure use](https://docs.github.com/en/actions/reference/security/secure-use),
  [environments](https://docs.github.com/en/actions/reference/workflows-and-actions/deployments-and-environments)):
  - the key is an **environment secret** `DIVIDER_RELEASE_KEY` of environment `release`, whose
    deployment rule allows only tags `v*`; environment secrets reach only jobs that name the
    environment — only `publish` does;
  - workflow `permissions: contents: read`; only `publish` gets `contents: write`;
  - triggers: `push: tags: ['v*']` and `workflow_dispatch` (build-only dry run, never publishes); no
    `pull_request`, no `pull_request_target`, no `workflow_run`;
  - only first-party actions (`actions/checkout`, `actions/cache`, `actions/upload-artifact`,
    `actions/download-artifact`), pinned to full commit SHAs; `persist-credentials: false`;
  - the key is written to `$RUNNER_TEMP/keys/primary.key` with `umask 077` in the signing step only
    and deleted in an `if: always()` step; never echoed; GitHub masks the secret value in logs;
  - `concurrency: release` (no two publishes at once, no cancellation of a running publish);
  - recommended repository settings: immutable releases on; a tag ruleset restricting creation of
    `v*` tags to admins; no required reviewer (would block the integrator's automated releases).
  - Workflow dependency lockfiles (newer GitHub feature) are noted but not adopted: SHA pinning of four
    first-party actions is enough.

**Pins** (T001, looked up 2026-12-07 with `gh api repos/actions/<name>/releases/latest` and the tag's
commit): `actions/checkout` v7.0.1 `3d3c42e5aac5ba805825da76410c181273ba90b1`, `actions/cache` v6.1.0
`55cc8345863c7cc4c66a329aec7e433d2d1c52a9`, `actions/upload-artifact` v7.0.2
`cf430e030ddbb5b0abf93d22962f4752f3646cd9`, `actions/download-artifact` v8.0.2 (`pattern` +
`merge-multiple`) `9000827ccba6bdab643e8b6fd33ac0654aef8333`. Zig 0.17.1 SHA-256 values of
contracts/workflow.md re-checked against `https://ziglang.org/download/index.json`: all four equal.

**Skills / crates**: `npx skills find "github actions release"` and `"rust cross compile ci"` return
only generic low-install skills (≤ 25 installs); none adopted. No new crate: `curl`, `serde_json`,
`semver`, `minisign-verify` are already used by `divider-client`.

## R8. ConPTY in CI

`scripts/conpty.sh <dest> <x64|arm64>` downloads `Microsoft.Windows.Console.ConPTY` 1.25.261109001
from NuGet once into `.dev/cache/conpty`, checks the package SHA-256 and both files' hashes (which
must match `divider-core/src/conpty.rs`), and writes `CONPTY-LICENSE.txt`. It needs `curl`,
`sha256sum`, `unzip` and sources `dev-env.sh` (paths under the checkout's `.dev/`). In CI it runs in
the **publish job on Linux** for both Windows host package dirs (the files do not depend on the build
machine), with `.dev/cache/conpty` cached by version. Windows build jobs do not need ConPTY
(`divider.exe --version` does not load it).

## R9. macOS desktop feasibility

- Never built. `gpui-pre-apple` compiles Metal shaders in `build.rs` with `xcrun metal` unless the
  `runtime_shaders` feature is on; Xcode 16.4 (macos-15 default) includes the Metal compiler (Xcode
  26 needs a separate Metal toolchain download — keep `macos-15`).
- The desktop code carries Windows-only parts (`windowing` quake, drag-out patch, Win32 calls) behind
  `cfg(windows)`; 7 `target_os = "macos"` sites exist; whether it links is unknown until a run.
- Shipping it needs more than a binary: an `.app` bundle (a bare executable opened from Finder starts
  Terminal), the launcher layout on macOS (013 says "the same layout without `.exe`" but nothing was
  built), and Gatekeeper: without an Apple Developer ID and notarisation, downloaded apps are
  quarantined (macOS 15 requires System Settings → Open Anyway).
- Conclusion: a non-blocking `macos-desktop` job (`continue-on-error: true`, `macos-15`, 7 GB RAM)
  builds `divider-desktop` + `divider-launcher` for `aarch64-apple-darwin` and uploads a workflow
  artifact (retention 30 days) for the owner to try; the result (builds / fails, binary size) is
  recorded at the gate (tasks T009). It is neither a release asset nor in the manifest.

## R10. Install scripts

**Hosting** (D1): `raw.githubusercontent.com/OpenWave-AppWave/Divider/main/scripts/install.{ps1,sh}`.
`releases/latest/download/…` excludes pre-releases (R3) — every release today is a pre-release — and
a per-tag URL is not a stable README link. raw content is cached about 5 minutes. The scripts verify
everything they download (below), so their trust anchor is the two public keys written in them; a
check in `release.sh github` refuses to publish when those keys differ from `keys.rs`.

**Signature verification without preinstalled tools** (D5): .NET (Windows PowerShell 5.1 on .NET
Framework 4.x, PowerShell 7 on .NET 8+) has neither Ed25519 nor BLAKE2b; macOS ships LibreSSL without
Ed25519 in `pkeyutl`; stock Linux has OpenSSL 3 but not everywhere. So both scripts download a
**pinned minisign**, check its SHA-256 written in the script, and run `minisign -V -P <key> -m
manifest.json -x manifest.json.minisig` with the primary, then the backup key. Observed on the VPS:

| Asset ([jedisct1/minisign releases](https://github.com/jedisct1/minisign/releases)) | SHA-256 | Contents |
|---|---|---|
| `0.12/minisign-0.12-win64.zip` | `37b600344e20c19314b2e82813db2bfdcc408b77b876f7727889dbd46d539479` | `minisign-win64/x86_64/minisign.exe` |
| `0.12/minisign-0.12-linux.tar.gz` | `9a599b48ba6eb7b1e80f12f36b94ceca7c00b7a5173c95c3efc88d9822957e73` | `minisign-linux/{x86_64,aarch64}/minisign` (static ELF) |
| `2.0.0/minisign-2.0.0-macos.zip` | `011dbff0f96b630907b0e2b21f82219eeeff535c0798073384f61e1541922c86` | `minisign` (universal x86_64 + arm64) |

- Each asset's `.minisig` verified with minisign's own key `RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3`
  (observed). 0.12's macOS binary is arm64-only, so Intel Macs need 2.0.0's universal build; 2.0.0
  (2026-12-05) adds SLH-DSA but verifies Ed25519 as before (release notes; observed: 2.0.0 and 0.12
  both print "Signature and comment signature verified / Trusted comment: divider preview
  0.0.1-preview.288 …" for the 288 list with our primary key; the backup key fails on key id, as
  expected).
- minisign prints `Trusted comment: <text>`; the scripts compare it with
  `divider <channel> <version> <published>` from the list.
- Windows on arm64 runs `minisign.exe` (x64) and the x64 desktop under emulation (Windows 11 only).

**Windows (`install.ps1`)**: must run under Windows PowerShell 5.1 (`irm | iex` default) — no PS7-only
syntax; `[Net.ServicePointManager]::SecurityProtocol` gets TLS 1.2 added; `$ProgressPreference =
'SilentlyContinue'` (the progress bar makes `Invoke-WebRequest` many times slower on 5.1). Parameters
come from environment variables (`iex` takes none). Files fetched by `Invoke-WebRequest` get no
Mark-of-the-Web, so SmartScreen does not stop the launcher; zips downloaded with a browser do get it
(and SmartScreen asks once). Start menu shortcut: `WScript.Shell` COM `CreateShortcut` at
`[Environment]::GetFolderPath('Programs')\Divider.lnk`. The script places the individual files of
the signed desktop package (each with size + SHA-256 in the list) instead of the zip, whose hash is
not in the list; the result is the zip's layout plus `Divider.exe` inside the app folder, as the
updater writes it. Existing install → no file changed (the app updates itself), shortcut ensured.

**Linux/macOS (`install.sh`)**: POSIX `sh`; platform from `uname -sm` mapped like the bootstrap
(`Linux x86_64|aarch64|arm64`, `Darwin x86_64|arm64`); SHA-256 with `sha256sum` or `shasum -a 256`.
There is no `jq` on stock systems and the downloaded `divider` cannot parse the list before it is
itself verified, so the script reads the few fields it needs (`format`, `product`, `channel`,
`version`, `published`, and the host package's `divider` entry: `url`, `size`, `sha256`) with `awk`
from the canonical two-space-indented JSON `release.sh` writes (one key per line) — only **after** the
signature verified, so it parses a trusted document — and fails closed when a field is missing.
Install as `install_host` does (temp dir → rename into `~/.divider/bin/<id>/`), then link like
`links.rs`. Windows reads the list with `ConvertFrom-Json` (PowerShell 5.1+).

## R11. Updates panel

`ui/updates_view.rs` today: title line, state line, notes, "Update source" input + "Choose folder…" +
hint, channel `RadioGroup`, auto-check `Checkbox`, buttons. The change reuses the same `RadioGroup`
pattern for "Source  (•) GitHub  ( ) Folder"; the field row and hint appear only for Folder; for GitHub
a 12 px muted line "Releases from github.com/OpenWave-AppWave/Divider". DESIGN.md: no status colour
for updates, muted reasons, focus ring = text colour, keyboard-complete; no new tokens.
`State::NoSource` and the CLI's "no update source" error become unreachable (absent = GitHub) and are
removed.

## R12. Existing installs

- Desktop 288 and older read a folder (the owner's). Their resolver accepts absolute https URLs from a
  folder manifest (R1), and the GitHub list has the same format, channel label, signature and comment
  rules. So copying a GitHub **pre-release's** `manifest.json` + `manifest.json.minisig` into the
  folder's `preview/` makes 288 update to the GitHub build, downloading files from GitHub through the
  system `curl` (following redirects to `release-assets.githubusercontent.com`, allowed by
  `--proto-redir =http,https`). Owner step in quickstart; no code.
- After that update the saved folder is kept (round 14 #3) until the owner picks "GitHub".
- A rollback to an older version must not break: GitHub is stored as "no source" (absent), which old
  versions read as `NoSource`, not as an invalid source.

## Decisions (integrator-proxy, 2026-12-07)

- **D1 Script hosting**: raw `main` (R10). Rejected: release asset via `latest/download` (excludes
  pre-releases), per-tag asset URL (not stable), GitHub Pages (another moving part).
- **D2 Discovery**: stable by web redirect (0 counted), preview by one API list request, everything
  else by tag (R4). Rejected: `latest/download/manifest.json` (race between list and signature),
  Atom feed (undocumented format), a moving "channel pointer" release (non-atomic asset replacement,
  incompatible with immutable releases).
- **D3 Channel rule**: preview accepts stable lists; one list per release (R5).
- **D4 Default source**: absent/empty = GitHub everywhere; GitHub saved as absent (rollback-safe);
  `--from github` and `source = "github"` accepted.
- **D5 Installer verification**: pinned minisign (0.12 Windows/Linux, 2.0.0 macOS) + per-file SHA-256;
  fail closed (R10). Rejected: C# Ed25519/BLAKE2b via `Add-Type` (~300 lines of crypto in a script),
  OpenSSL (missing on macOS), SHA-only (no authenticity).
- **D6 Windows existing install**: no file changed, shortcut ensured; the app updates itself.
  Rejected: re-implementing the updater's apply in PowerShell.
- **D7 Default channel**: follows the build when nothing is saved; installers pick stable when one
  exists, else preview; `DIVIDER_CHANNEL` overrides.
- **D8 macOS desktop**: non-blocking build, workflow artifact only (R9).
- **D9 Builds**: native runners per round 14; Windows MSVC native with ghostty source build; fallbacks
  documented (R7). Linux musl per-arch native runners with cargo-zigbuild; macOS x86_64 cross from
  arm64.
- **D10 Signing in CI**: rsign2 0.6.7 through `release.sh github`; key only in environment `release`
  (tags `v*`), only in the publish job (R7).
- **D11 Error codes**: none; 150–159 reserved for 023 and unused (no protocol change; CLI keeps 013's
  exit codes 1 and 50).
- **D12 Tag rules**: `v<base>[-preview.<count>]`, commit on `main`, newer than every published release
  of its channel; `workflow_dispatch` builds without publishing (dry run).

## Implementation notes (2026-12-07)

- **17 assets, not 19**: 3 (list, signature, zip) + 14 package files (2 desktop, 8 Windows host,
  2 Linux, 2 macOS). The contracts said 19 by a counting slip; corrected in the contracts, tasks
  and quickstart.
- `install.ps1` never calls `exit`: under `irm | iex` it would close the owner's PowerShell
  window. A failure prints `divider install: <reason>` on stderr and sets `$LASTEXITCODE = 1`.
- `install.sh` reports an oversized download as `<url> is larger than expected` (curl exit 63 or
  the test layout), a same-size change as `divider does not match its fingerprint`.
- The panel commits a typed folder on blur before a click on "GitHub" lands; if that folder
  check is still running, the GitHub selection is saved but its check waits for the next one.
- CLI test homes write `[update] source = <missing folder>` (and every `reset_home` restores it),
  the e2e TUI test gets its own `XDG_CONFIG_HOME`: no test reaches GitHub.

## Gate results (T009, 2026-12-07)

- **Dry run** `workflow_dispatch` on `main` (run 47921733688): `version`, both `linux`, both
  `windows`, `macos-desktop` green; `macos` was never given a runner ("not acquired … macOS arm64
  capacity"), `publish` skipped as designed. Fix: `macos-desktop` now waits for `macos`.
- **Tag `v0.0.1-preview.301`** (`main` at `316350dc63`, run 47930442614): green on the first run,
  24 min 51 s tag push → public release (SC-001 ≤ 60 min). Jobs: version 4 s, linux x86_64 10 min 3 s,
  linux aarch64 8 min 28 s, macos 7 min 47 s, windows-x64 23 min 40 s (native MSVC + ghostty from
  source; no R7 fallback needed), windows-arm64 10 min 59 s, macos-desktop 14 min 26 s, publish 1 min.
- **Release**: pre-release, not a draft, 17 assets, 324.3 MB; zip 90.3 MB, `divider-desktop.exe`
  72.75 MB (the cross-built 293: 72.77 MB), `Divider.exe` 387 KB. Verified from the VPS: signature
  with `primary.pub` (`Trusted comment: divider preview 0.0.1-preview.301 2026-12-07T22:31:18Z`), all
  26 list entries' URLs point at the release with matching size and SHA-256, packages and paths
  equal the folder feed's (293), the zip holds `current` and `app-…/.complete`. The run log holds
  no key material (counts 0 for `secret key` and for the key's base64 line).
- **macOS desktop** (experimental artifact, not released): builds; `divider-desktop` 63.3 MB and
  `divider-launcher` 0.5 MB (arm64), never started.
- **Clients** (T019, released 301 binary, empty `HOME`): `divider update --check --channel preview`
  → up to date, `source: github.com/OpenWave-AppWave/Divider`; `--channel stable` → `No stable release
  on GitHub yet`, exit 1; API requests counted: preview check +1, stable check +0. The 293 CLI reads
  the GitHub list from a folder copy (bridge §3b): finds 301, downloads and verifies it from GitHub.
- **install.sh** (T024): the script served from `raw.githubusercontent.com/…/main` installs 301 into
  a temp `HOME` on the VPS (pinned minisign 0.12 downloaded and checked) and in `alpine` and
  `ubuntu:24.04` containers (aarch64); `divider --version` prints `0.0.1-preview.301`.
