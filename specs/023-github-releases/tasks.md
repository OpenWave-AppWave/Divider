# Tasks: GitHub Releases and Updates

**Input**: `specs/023-github-releases/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required where constitution V applies (tag parsing, discovery parsing,
verification, settings defaults, installer verification and link rules, manifest/asset writing).
Rust crates are tested on the VPS (`cargo test`), the desktop's pure logic with
`cargo test -p divider-desktop --no-default-features`, its views with `scripts/xwin.sh clippy`; the
workflow by the gate run T009; Windows behaviour by the owner (quickstart §4–§5). **Never build two
checkouts at once on the shared target dir.** Prerequisites: `main` with spec 013 (merged).

Format: `- [ ] T### [P?] [US?] description — file(s)`. `[P]` = different file, no dependency on an
unfinished task. MVP order (brief): workflow builds + publishes a pre-release (US1) → clients read
GitHub Releases (US2) → install scripts (US3, US4) → Updates panel source switch (US5) → README and
docs (Polish).

## Phase 1: Setup

- [x] T001 Pin the workflow's external inputs: look up the current full commit SHAs (and version
  comments) of `actions/checkout`, `actions/cache`, `actions/upload-artifact` (≥ v4,
  `merge-multiple` support in download), `actions/download-artifact`; re-check the Zig 0.17.1
  SHA-256 values in contracts/workflow.md against `https://ziglang.org/download/index.json`; record
  both in research.md R7 ("Pins") — `specs/023-github-releases/research.md`.

## Phase 2: Foundational (blocks the stories noted)

- [x] T002 `release.sh` refactor without behaviour change (blocks US1): turn the manifest writer and
  the zip writer into functions taking the dist/feed root and a URL function (folder feed: today's
  relative `../files/<v>/<pkg>/<file>`); move the new subcommand names into the first `case` and skip
  the `--channel` requirement for them; `scripts/release-test.sh` stays green unchanged —
  `scripts/release.sh`.
- [x] T003 [P] `Channel::of(version)` and `default_channel()` (data-model.md `Settings` →
  "`Channel::of(version)`"); tests: `0.0.1-preview.300` → Preview, `0.1.0` → Stable,
  `1.0.0-rc.1` → Preview, `garbage` → Stable (blocks US2, US5) — `crates/divider-proto/src/version.rs`.

**Checkpoint**: `scripts/release-test.sh` green; `cargo test -p divider-proto` green.

## Phase 3: User Story 1 — A tag builds, signs and publishes a release (P1) 🎯 MVP

**Goal**: a pushed `v*` tag yields a signed GitHub (pre-)release in the 013 format. **Independent
test**: quickstart §3 (download from the public release, verify signature, sizes, SHA-256, package
shape equal to the 288 feed).

- [x] T004 [US1] `release.sh tag-version <tag> [--published FILE]` and `--head` per
  contracts/github-release.md "tag-version", enforcing data-model.md `ReleaseTag.name`,
  `ReleaseTag.base`, `ReleaseTag.count`, `ReleaseTag.commit`, `ReleaseTag.channel`,
  `ReleaseTag.prerelease` and the `ReleaseTag` "Newer rule" (existing `newer` helper); output lines for
  `$GITHUB_OUTPUT` — `scripts/release.sh`.
- [x] T005 [US1] `release.sh github --dist --out --repo --tag [--published] [--keys]` per
  contracts/github-release.md "github": required files incl. `host-windows-aarch64`; asset copies named
  per data-model.md `AssetName`; manifest via the T002 writer with `Manifest.url` absolute and
  `Manifest.channel`/`Manifest.version`/`Manifest.commit` from `BUILD` (data-model.md "Manifest (format
  1) — differences for GitHub"); zip via the T002 writer; `sign_verify`; install-script key check for
  scripts that exist; notes + `NOTES.md` (Install paragraph only when both scripts exist) — `scripts/release.sh`.
- [x] T006 [US1] Tests per contracts/github-release.md "Tests": temporary git repo for
  `tag-version` (valid preview/stable, malformed, wrong base, wrong count, not on main, not newer
  incl. preview vs newer stable, stable vs stable only, `--head`); `github` on the fake dist tree
  (17 assets, names, absolute URLs resolving to assets with matching size/SHA-256, packages and paths
  equal to `publish` on the same dist, zip with `current` + `.complete`, `TAG ≠ v<version>` refused,
  missing arm64 file refused, install-script copy without keys refused); copy the produced manifest +
  signature into `crates/divider-client/src/update/testdata/` as `github-stable` fixtures (test key) —
  `scripts/release-test.sh`, `crates/divider-client/src/update/testdata/`.
- [x] T007 [US1] Workflow skeleton, `version` job and build jobs per contracts/workflow.md (triggers,
  `permissions: contents: read`, `concurrency`, env pins, pinned actions from T001,
  `persist-credentials: false`, registry-only cache, Zig download + SHA-256 check, `linux` matrix with
  cargo-zigbuild 0.24.1, `macos` both targets, `windows-x64` (MSVC, three packages), `windows-arm64`,
  smoke checks, `pkg-<package dir>` artifacts) — `.github/workflows/release.yml`.
- [x] T008 [US1] `publish` job (needs, tag-only `if`, `environment: release`, `contents: write`,
  artifact merge, `BUILD`, ConPTY via `scripts/conpty.sh` with cache, rsign2 0.6.7, key file only in the
  signing step and removed `if: always()` per data-model.md "Workflow secrets and settings"
  (`Environment`, `Secret`, `Key file in CI`, `Token`), `gh release create --draft` → `edit
  --draft=false` with `--prerelease`/`--latest` per data-model.md `GitHubRelease.prerelease`,
  `GitHubRelease.make_latest`, `GitHubRelease.draft`, `GitHubRelease.name`, `GitHubRelease.tag_name`,
  `GitHubRelease.body` (`NOTES.md` from T005), `GitHubRelease.assets` (exactly `out/assets/*`), public check, draft cleanup
  on failure) and the non-blocking `macos-desktop` job (artifact only) — `.github/workflows/release.yml`.
- [x] T009 [US1] **GATE — first tag run on GitHub, verified from the VPS**: integrator applies
  quickstart §1 (environment `release` with tag rule `v*`, `gh secret set DIVIDER_RELEASE_KEY --env
  release < ~/.config/divider-release/primary.key` without printing it, immutable releases and tag
  ruleset if the owner agrees), runs the §2 dry run, pushes the first preview tag (§3) and runs the §3
  verification: 17 assets, pre-release, signature verifies with the primary key, every file's size and
  SHA-256, all URLs point at the release, package shape equals `artifacts/feed/preview/manifest.json`
  (288), zip layout; the run logs hold no key material (`gh run view --log` piped to `grep -c` for
  `secret key` and for the secret key's base64 line read from the file — counts only, never printed). On a Windows
  build failure apply research R7 fallbacks in order. Record run time (SC-001), asset sizes, macOS
  desktop result (built or error, binary size) and any fix in this file and research.md ("Gate
  results") — `.github/workflows/release.yml` (fixes only), `specs/023-github-releases/research.md`.

**Checkpoint**: a public, signed pre-release exists; the folder bridge (quickstart §3b) can already
move the owner's 288 install onto it.

## Phase 4: User Story 2 — The app and the CLI update from GitHub (P1)

**Goal**: GitHub is the default source; checks stay within the rate limit; verification as 013 plus
tag check and channel rule. **Independent test**: quickstart §5 rows 1, 4–6; §3b.

- [x] T010 [P] [US2] Channel rule in `feed::parse` (preview accepts `stable`, stable refuses
  `preview`; `Manifest.channel` = the list's own channel) per data-model.md "Verification additions"
  step 4; tests incl. trusted comment of a stable list read on preview — `crates/divider-client/src/update/feed.rs`.
- [x] T011 [P] [US2] `fetch.rs`: `https_only` for `small`/`file`/`curl_args` (`--proto =https
  --proto-redir =https`), `redirect_probe(url) -> (code, redirect)` (no `--location`, `--write-out
  '%{http_code} %{redirect_url}'`, null output per OS), `api_get(url, limit) -> (code, headers, body
  path)` with `--dump-header` and the two GitHub headers; tests of the argument lists — `crates/divider-client/src/update/fetch.rs`.
- [x] T012 [US2] `update/github.rs`: `GITHUB_REPO`, `locate_stable`, `locate_preview` (list parsing,
  candidate filter, highest version) and response-error mapping exactly per data-model.md `ReleaseRef.tag`,
  `ReleaseRef.manifest`, "Locating rules" and "GitHub response errors"; register the module —
  `crates/divider-client/src/update/github.rs`, `crates/divider-client/src/update/mod.rs`.
- [x] T013 [US2] `mod.rs`/`download.rs`: `UpdateSource::GitHub` with data-model.md `UpdateSource`
  rules (`FromStr` "github", `source_or_github` for absent/empty, `SOURCE_FORMS`, `Display`,
  `zip()`), `locate()` as step 1 of `check_with`, tag check (data-model.md "Verification additions"
  step 5b), https-only flag carried in `Release` to `download`, `UpdateError::NoRelease` /
  `UpdateError::RateLimited` with the texts of data-model.md "UpdateError additions" (not `untrusted()`) —
  `crates/divider-client/src/update/mod.rs`, `crates/divider-client/src/update/download.rs`.
- [x] T014 [US2] Tests per contracts/client-github.md "Tests" with the stub curl (`fetch::TEST_CURL`)
  scripting `--write-out`, headers and bodies per URL: stable/preview locate cases, rate limits
  (remaining 0 + reset, retry-after), oversize and non-JSON lists, full checks with the T006
  `github-stable` fixtures on both channels, list version ≠ tag, `http://` file URL in a GitHub list,
  source parsing and `zip()` — `crates/divider-client/src/update/tests.rs`, `crates/divider-client/src/update/testdata.rs`.
- [x] T015 [P] [US2] CLI settings: data-model.md CLI `[update]` `source` (absent = GitHub, `"github"`
  accepted) and `channel` default `default_channel()`; tests for a missing `[update]` table and an
  explicit `channel = "stable"` — `crates/divider-core/src/settings.rs`.
- [x] T016 [US2] `divider update`: `source_or_github`, `--from github` and new help text, remove the
  "no update source" branch, `source` in JSON and human output, `NoRelease`/`RateLimited` exit 1 with
  their text; TUI `refresh_cache_if_stale` uses `source_or_github`; test harnesses whose test `HOME`
  can start the TUI write `[update] source` = a missing folder so no test reaches GitHub; update
  existing CLI tests that pinned the removed message — `crates/divider-cli/src/update.rs`,
  `crates/divider-cli/tests/local.rs`, `crates/divider-cli/tests/e2e.rs`.
- [x] T017 [US2] Desktop logic: data-model.md Desktop `updates` `source` (absent/empty = GitHub) and
  `channel` (serde default `default_channel()`); `updater`: remove `State::NoSource`, add
  `Outcome::NoRelease(Channel)` and the `Check.result` no-release line, rate-limit failure text,
  `Unmanaged` zip from `UpdateSource::zip`, `Job.source` from `source_or_github`; update
  `updater/tests.rs` (drop `NoSource` asserts, add texts and defaults; a `desktop.json` without
  `channel` gets `default_channel()`, with `"stable"` keeps it) — `crates/divider-desktop/src/settings.rs`,
  `crates/divider-desktop/src/updater.rs`, `crates/divider-desktop/src/updater/tests.rs`.
- [x] T018 [US2] Desktop wiring: shell start and `set_update_source` use `source_or_github`;
  empty text saves an absent source and starts a check when the source changed (no `NoSource`
  state); palette "Check for updates" always offered; the panel's `NoSource` focus rule removed;
  `scripts/xwin.sh clippy -p divider-desktop -- -D warnings` clean — `crates/divider-desktop/src/ui/shell.rs`,
  `crates/divider-desktop/src/ui/workspace.rs`, `crates/divider-desktop/src/ui/updates_view.rs`.
- [ ] T019 [US2] Live check against the T009 release from the VPS with a debug CLI: `divider update
  --check --channel preview` (no `[update]`), `--channel stable` (→ "No stable release on GitHub
  yet"), and the request count of quickstart §5 row 6; owner runs §3b (bridge) and §5 row 1 on Windows;
  record results here — `specs/023-github-releases/tasks.md`.

**Checkpoint**: desktop, TUI and CLI read GitHub by default; folder sources unchanged.

## Phase 5: User Story 3 — Install the desktop on Windows with one command (P2)

**Goal**: `irm …/install.ps1 | iex` installs a verified release. **Independent test**: quickstart §4.

- [x] T020 [US3] `scripts/install.ps1` per contracts/install-scripts.md (shared constants incl. the two
  keys of `keys.rs` and the pinned minisign 0.12 win64; common algorithm; PowerShell 5.1-compatible
  preamble; platform rule; data-model.md Windows install layout fields "Fresh install", "Existing
  install", "Foreign folder", "Staging", "Layout written", "Shortcut"; test-only variables honoured
  only together) and a `pwsh` parse check in `scripts/install-test.sh` when `pwsh` exists —
  `scripts/install.ps1`, `scripts/install-test.sh`.
- [ ] T021 [US3] Owner validation quickstart §4 rows 1–8 (row 8 = tamper test, SC-007) on Windows 11 (and Windows PowerShell 5.1);
  record results here — `specs/023-github-releases/tasks.md`.

## Phase 6: User Story 4 — Install the CLI and TUI on Linux or macOS with one command (P2)

**Goal**: `curl …/install.sh | sh` installs a verified host build like `divider update`.
**Independent test**: quickstart §6.

- [x] T022 [P] [US4] `scripts/install.sh` per contracts/install-scripts.md (POSIX `sh`, shared
  constants with the pinned minisign 0.12 Linux / 2.0.0 macOS, common algorithm with `awk` field
  extraction after verification, data-model.md Linux/macOS install layout fields "Platform", "Install
  dir", "Links", "PATH hint", `--version` check, test-only variables) — `scripts/install.sh`.
- [x] T023 [US4] `scripts/install-test.sh` per contracts/install-scripts.md "Tests" (fake release
  tree, temporary rsign key substituted into a copy, rsign wrapper as minisign, temp `HOME`: fresh,
  reuse, foreign link, `dv` elsewhere, PATH hint, six tamper cases leaving `~/.divider/bin` and
  `~/.local/bin` unchanged, stable without stable release) — `scripts/install-test.sh`.
- [ ] T024 [US4] Validation quickstart §6: alpine and ubuntu containers on the VPS against the live
  release (after the scripts are on `main`); owner on a Mac (Apple Silicon, Intel if available);
  record results here — `specs/023-github-releases/tasks.md`.

## Phase 7: User Story 5 — Choose between GitHub and a folder in the Updates panel (P3)

**Goal**: a "GitHub / Folder" choice replaces the bare source field. **Independent test**: quickstart
§5 rows 2–3.

- [x] T025 [US5] `updater`: `SourceKind` and `kind_of` per data-model.md "Panel source choice"
  (`SourceKind`, "Select GitHub", "Select Folder"), the source line text, the `Unmanaged` GitHub text
  of contracts/desktop-ui.md "Texts"; tests for absent / `""` / `"github"` / folder / URL — `crates/divider-desktop/src/updater.rs`,
  `crates/divider-desktop/src/updater/tests.rs`.
- [x] T026 [US5] Updates panel per contracts/desktop-ui.md: Source `RadioGroup` (GitHub / Folder) in
  the Channel row style, field row and hint only for Folder (text kept for the panel session, focus on
  switch to Folder), muted GitHub source line, typing `github` flips to GitHub, empty commit saves
  nothing, tab order; `scripts/xwin.sh clippy -p divider-desktop -- -D warnings` clean —
  `crates/divider-desktop/src/ui/updates_view.rs`, `crates/divider-desktop/src/ui/workspace.rs`.
- [ ] T027 [US5] Owner validation quickstart §5 rows 2–3 on Windows; record here —
  `specs/023-github-releases/tasks.md`.

## Phase 8: Polish & cross-cutting

- [x] T028 [P] README "Install" section (Windows one-liner, Linux/macOS one-liner, zip from Releases,
  how releases are verified, SmartScreen note for browser downloads, uninstall for both) and
  "Building" note that releases are built by `.github/workflows/release.yml` on a `v*` tag — `README.md`.
- [x] T029 [P] ADR-035: replace "szkic" with the final state after the gate and the stories (what
  shipped, gate results, macOS desktop outcome) and add a "Plan" status line — `docs/decisions.md`.
- [x] T030 Full checks of quickstart §7 (fmt, clippy all targets, tests of touched crates, desktop
  `--no-default-features` tests, xwin clippy, `release-test.sh`, `install-test.sh`, `pwsh` parse) when
  no other build uses the shared target dir; record in this file — `specs/023-github-releases/tasks.md`.

## Results (2026-12-07)

- **T009**: tag `v0.0.1-preview.301` (`main` `316350dc63`) green on the first run, 24 min 51 s;
  public pre-release with 17 assets (324.3 MB), signature, sizes, SHA-256, URLs, package shape and
  zip layout verified from the VPS; no key material in the log; macOS desktop builds (63.3 MB,
  artifact only). Dry run before it: `macos` never got a runner (capacity) → `macos-desktop` now
  waits for `macos`. Details: research.md "Gate results". Repository: environment `release`
  (tags `v*`) and secret `DIVIDER_RELEASE_KEY` set; immutable releases and the tag ruleset **not**
  enabled (owner decides).
- **T019** (VPS part done): preview check → up to date from GitHub, stable → `No stable release on
  GitHub yet` (exit 1), API +1 per preview check, +0 per stable check; the 293 CLI accepts the
  GitHub list through a folder copy. **Owner**: §3b bridge (copy `manifest.json` +
  `manifest.json.minisig` of the release into the feed's `preview/` — not done by the integrator)
  and §5 row 1 on Windows.
- **T021, T027**: owner on Windows (quickstart §4, §5 rows 2–3).
- **T024** (VPS part done): install.sh from `main` installs 301 on the VPS (temp `HOME`) and in
  `alpine` / `ubuntu:24.04` containers (aarch64). **Owner**: Mac (Apple Silicon, Intel if any).
- **T030**: `cargo fmt --all --check`; clippy `-D warnings` for proto, tracker, core, client, cli,
  launcher (all targets) and desktop `--no-default-features`; `cargo test` of those crates plus desktop
  `--no-default-features` (all green); `scripts/xwin.sh clippy -p divider-core -p divider-client
  -p divider-cli -p divider-desktop -p divider-launcher -p divider-tracker -- -D warnings` clean;
  `scripts/release-test.sh`, `scripts/install-test.sh` green; `install.ps1` parses (pwsh 7.7);
  shellcheck clean except the usual `dev-env.sh` source notes.

## Dependencies & Execution Order

- T001 → T007/T008. T002 → T004–T006. T003 → T015, T017, T025.
- US1: T004 → T005 → T006 (one script); T007 → T008; T009 needs T001–T008 merged to `main` (the
  workflow runs from the tagged commit) and the owner's OK for §1.
- US2 needs T003 and the T006 fixtures for T014; T010 ∥ T011 → T012 → T013 → T014; T015 ∥ T010;
  T016 after T013/T015; T017 after T013; T018 after T017; T019 after T009 and T016.
- US3 and US4 need a published release (T009) for their live validation only; T020 ∥ T022 (different
  files); T023 after T022; the install-script key check (T005) then covers them.
- US5 after T017/T018 (same files).
- Polish after the stories; T029 after T009; T030 last.

### Parallel opportunities

- T002 ∥ T003 ∥ T001.
- While US1's workflow is reviewed: T010 ∥ T011 ∥ T015 (different crates/files).
- T020 (PowerShell) ∥ T022 (sh) ∥ US2 Rust work — no shared files, no cargo needed for scripts.
- T028 ∥ T029.

## Implementation Strategy

1. **MVP** = Phases 1–3: releases build and publish themselves on a tag; stop at the gate T009 and
   verify from the VPS. The folder bridge (§3b) already delivers the GitHub build to the owner.
2. US2: clients read GitHub by default (merge before announcing the install scripts, so fresh installs
   update themselves).
3. US3 + US4 in parallel; then US5 (panel) and the README.
4. Each phase ends with its checks; Windows behaviour waits for the owner (quickstart §3b, §4, §5).
