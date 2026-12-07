# Implementation Plan: GitHub Releases and Updates

**Branch**: `023-github-releases` | **Date**: 2026-12-07 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/023-github-releases/spec.md`

## Summary

A tag `v<base>[-preview.<count>]` starts `.github/workflows/release.yml`. A `version` job checks the
tag against the commit (base version, commit count, on `main`, newer than published releases). Build
jobs on native GitHub runners make the spec 013 package dirs (`host-linux-{x86_64,aarch64}` with
cargo-zigbuild + Zig, `host-macos-{aarch64,x86_64}` with Xcode, `host-windows-{x86_64,aarch64}` and
`desktop-windows-x86_64` with MSVC + Zig) and upload them as artifacts; a non-blocking job tries the
macOS desktop. The `publish` job (environment `release`, the only holder of the minisign key) merges
the artifacts into the dist tree `release.sh build` makes, adds ConPTY, and runs a new
`scripts/release.sh github` subcommand that writes the format-1 manifest with **absolute GitHub
asset URLs**, the first-install zip, flat asset names `<package dir>-<file>`, signs with rsign2 and
verifies against `keys.rs`; `gh` creates a draft, uploads, publishes (pre-release / latest).

Clients get a new `UpdateSource::GitHub`, the default when nothing is saved. Stable resolves the tag
from the `releases/latest` web redirect (no API request); preview makes one REST list request and
takes the highest version; the list, signature and files are then fetched by tag and verified
exactly as in 013, plus "list version = tag version". Preview accepts stable-labelled lists. Rate
limits end a check with the reset time. The default channel follows the build. The Updates panel gets
a "GitHub / Folder" choice; `NoSource` and the CLI's "no source" error disappear.
`scripts/install.ps1` (Windows, PowerShell 5.1+) and `scripts/install.sh` (Linux/macOS) are served
from `main`, verify the list with a pinned minisign and every file by SHA-256, and install into the
013 layouts. No protocol change; no error codes (150–159 reserved). ADR-035.

## Technical Context

**Language/Version**: Rust stable ≥ 1.96 (edition 2024; CI pins 1.100.1, the VPS toolchain); Bash
(`scripts/release.sh`), POSIX `sh` (`install.sh`), Windows PowerShell 5.1 / PowerShell 7
(`install.ps1`), GitHub Actions workflow YAML.

**Primary Dependencies**: existing only in Rust (`minisign-verify`, `serde_json`, `semver`, system
`curl`, gpui-kit 0.11). CI tools: rustup (preinstalled), Zig 0.17.1 (ziglang.org, SHA-256 pinned),
cargo-zigbuild 0.24.1, rsign2 0.6.7, GitHub CLI (preinstalled), first-party actions pinned by SHA.
Install scripts: minisign 0.12 (Windows, Linux) / 2.0.0 (macOS universal), SHA-256 pinned
(research R10).

**Storage**: `desktop.json` `updates` and `settings.toml [update]` (no new fields; absent source =
GitHub, default channel from the build); `~/.divider/update/check.json` unchanged.

**Testing**: `cargo test -p divider-proto -p divider-client -p divider-core -p divider-cli` on the VPS
(GitHub discovery with the existing stub-`curl` mechanism `fetch::TEST_CURL`, parsing, channel rule,
rate-limit text, settings defaults); `cargo test -p divider-desktop --no-default-features` for
`updater` logic; `scripts/xwin.sh clippy -p divider-desktop` for the panel; `scripts/release-test.sh`
extended for `release.sh github` and `tag-version`; new `scripts/install-test.sh` runs `install.sh`
against a local fake release (`file://` base, test-only variable); `install.ps1` by the owner on
Windows (quickstart §4) plus a PowerShell parse check when `pwsh` is available. The workflow itself
is verified by the gate run (tasks T009).

**Target Platform**: release builds for windows-x86_64 (desktop + host), windows-aarch64 (host),
macos-{aarch64,x86_64} (host), linux-{x86_64,aarch64} musl (host); clients on all of them; macOS
desktop build attempted only.

**Project Type**: desktop app + CLI/daemon + release infrastructure.

**Performance Goals**: release run ≤ 60 min (SC-001); Windows install ≤ 3 min, Unix ≤ 1 min on
50 Mbit/s (SC-005/006); ≤ 1 counted GitHub API request per check (SC-004).

**Constraints**: GitHub anonymous REST limit 60/h/IP; only `https` for GitHub; signed-list trust model
of 013 unchanged; the release key only in the `publish` job; no cargo/xwin builds on the VPS while the
integrator builds (shared target dir); runners: 14 GB disk, macOS 7 GB RAM.

**Scale/Scope**: releases a few times a week; ~20 assets (~150 MB) per release; installations in the
tens to hundreds.

## Constitution Check

| Principle | Gate | Status |
|---|---|---|
| I. Server owns the workspace | Hosts never contact GitHub: daemons still come from the client over SSH (ADR-002/024); nothing about sessions changes | ✅ |
| II. One protocol | No protocol change, no capability; release/update logic stays client-side (`divider-client::update`) shared by desktop, CLI and TUI | ✅ |
| III. Smallest complete change | Reuses 013's format, verifier, downloader, launcher and `release.sh` (one new subcommand); no GitHub SDK, no new crate; GitHub is one more `UpdateSource` variant; installers reuse 013 layouts; rejected: winget/MSI, channel-pointer releases, C# crypto in PowerShell, macOS desktop shipping (Complexity Tracking for the two justified additions) | ✅ |
| IV. Agent-agnostic, standards-first | minisign (open format, already used), GitHub REST v2022-11-28, SemVer; agents unaffected | ✅ |
| V. Test what can break | Tag parsing/validation, discovery (redirect parsing, list selection, rate-limit, no-release, size limits, https-only), channel rule, version-equals-tag check, settings defaults/migration, manifest URL writing and asset names, installer verification failures (bad signature/hash/size) and link rules — all tested; UI logic in `updater` tested without GPUI | ✅ |
| VI. Lightweight by design | No new runtime dependency or background work; checks stay at 6 h; stable checks cost one redirect | ✅ |
| VII. Every machine is a host | Platform differences in one place each: build per runner in the workflow matrix, platform mapping in the installers mirrors `bootstrap::local_platform`; daemons unchanged | ✅ |

Security (never cut): trust stays "signed by a built-in key + per-file SHA-256"; installers fail closed;
release key isolated (environment, tag-only, publish job only, no third-party actions there).
Re-checked after design: no change. "Ask the owner ≥ 3 questions": round 14 answered six; the rest are
spec Clarifications and research D1–D12, decided by integrator-proxy.

## Project Structure

### Documentation (this feature)

```text
specs/023-github-releases/
├── spec.md, plan.md, research.md, data-model.md, quickstart.md, tasks.md, analysis.md
├── checklists/requirements.md
└── contracts/ workflow.md, github-release.md, client-github.md, install-scripts.md, desktop-ui.md
```

### Source Code (repository root)

```text
.github/workflows/release.yml           new: version → builds (matrix) → publish
scripts/release.sh                      + `tag-version <tag>` and `github` subcommands (shared manifest/zip/sign code)
scripts/release-test.sh                 + github mode, tag-version cases, install-script key check
scripts/install.ps1                     new: Windows desktop installer (PowerShell 5.1+)
scripts/install.sh                      new: Linux/macOS CLI/TUI installer (POSIX sh)
scripts/install-test.sh                 new: install.sh against a fake local release
crates/divider-proto/src/version.rs     + Channel::of(version)
crates/divider-client/src/update/
  mod.rs                                UpdateSource::GitHub, parsing "github"/absent, check_with via locate()
  github.rs                             new: tag resolution (redirect), release list selection, rate limit
  feed.rs                               channel rule (preview accepts stable), version = tag check helper
  fetch.rs                              https-only args for GitHub, redirect probe, API request with headers
  tests.rs                              discovery and verification cases with the stub curl
crates/divider-core/src/settings.rs     [update] channel default from the build; absent source = GitHub
crates/divider-cli/src/update.rs        --from github; "no update source" branch removed; source in output
crates/divider-desktop/src/
  settings.rs                           updates.channel default from the build
  updater.rs                            NoSource removed; texts for NoRelease / RateLimited; zip URL for GitHub
  ui/updates_view.rs                    Source radio GitHub / Folder
  ui/workspace.rs, ui/shell.rs          set_update_source("") = GitHub; palette "Check for updates" always
README.md                               Install section
docs/decisions.md                       ADR-035
```

**Structure Decision**: no new crate or module tree; one new file in `divider-client::update`
(`github.rs`) keeps GitHub specifics in one place (constitution VII); everything else extends 013's
files.

## Complexity Tracking

| Addition | Why Needed | Simpler Alternative Rejected Because |
|---|---|---|
| Pinned minisign binary downloaded by the install scripts | Windows/.NET and macOS have no Ed25519 + BLAKE2b; signature verification is required (round 14 #4) | SHA-only gives no authenticity; Ed25519/BLAKE2b in PowerShell/C# is ~300 lines of crypto in a script; OpenSSL is missing or too old on macOS |
| One counted GitHub API request for the preview channel | GitHub offers no stable URL for the newest pre-release | A moving "channel pointer" release needs non-atomic asset replacement and breaks with immutable releases; the Atom feed is undocumented |

## Risks

1. **Native Windows build path is new** (MSVC `link.exe` + ghostty source build with Zig on
   `windows-2025`; today's binaries are cross-built with lld + the prebuilt GNU-ABI library).
   Mitigation: `workflow_dispatch` dry run before the first tag; fallbacks in research R7
   (prebuilt + rust-lld, then `xwin.sh` on Linux). Owner re-tests the desktop from the first GitHub
   release (quickstart §4).
2. **macOS desktop** may not build at all; it never blocks a release (continue-on-error).
3. **Rate limit behind shared addresses** (offices, CGNAT): preview checks share 60/h; reported with
   the reset time, retried at the next 6-hour check.
4. **GitHub as a dependency**: an outage stops updates and installs (not running work). The folder/URL
   source stays.
5. **Release key in GitHub**: compromise of the repository admin account or a malicious change to the
   workflow on `main` could sign a release. Mitigations: environment limited to `v*` tags, tag
   ruleset (admins only), first-party pinned actions, immutable releases; rotation via the offline
   backup key (013 feed.md "Key rotation"). The backup key must not stay on the VPS (it does today —
   quickstart §1 reminds the owner).
6. **Installer scripts on `main`** change without a release; a bad commit affects new installs at once.
   They are covered by `install-test.sh` and reviewed like code; the signature check bounds the damage
   to "install fails", not "installs something unsigned".
7. **Third-party minisign download** in the installers: pinned by SHA-256; if the author removes the
   assets, installs fail until the pin is updated.
8. **Commit-count versions** need the tagged commit on `main` and full history in CI
   (`fetch-depth: 0`); a force-push to `main` rewriting history could repeat counts (refused by the
   "newer than published" check).
9. **SmartScreen / Gatekeeper**: unsigned binaries; browser-downloaded zips trigger SmartScreen once;
   documented in the README.
