# Data Model: GitHub Releases and Updates

Spec 013's types stay as they are (`specs/013-auto-update/data-model.md`); this file lists only what
023 adds or changes. Rules are tested where they are defined.

## ReleaseTag (`scripts/release.sh tag-version`, workflow `version` job)

| Field | Rule |
|---|---|
| `name` | `^v(0\|[1-9][0-9]*)\.(0\|[1-9][0-9]*)\.(0\|[1-9][0-9]*)(-preview\.([1-9][0-9]*))?$`; anything else → refused before building. |
| `version` | `name` without the leading `v`; exported as `DIVIDER_VERSION` to every build. |
| `base` | The `<major>.<minor>.<patch>` part; MUST equal `[workspace.package] version` of the tagged commit. |
| `count` | Preview only: MUST equal `git rev-list --count <tagged commit>`. |
| `commit` | The tagged commit; MUST be an ancestor of (or equal to) `origin/main`. |
| `channel` | `preview` when `count` is present, else `stable`. |
| `prerelease` | `channel == preview` (GitHub pre-release flag). |
| Newer rule | `version` MUST be SemVer-newer than every published release tag of its channel set: preview → all releases; stable → releases without `prerelease`. |

`tag-version` prints `version=…`, `channel=…`, `prerelease=true|false`, `commit=…` (one per line, for
`$GITHUB_OUTPUT`) or exits 1 with `release: tag <name>: <reason>; expected <tag>` on stderr.

## GitHubRelease (published by the `publish` job)

| Field | Rule |
|---|---|
| `tag_name` | `ReleaseTag.name`. |
| `name` | `Divider <version>`. |
| `prerelease` | `ReleaseTag.prerelease`. |
| `make_latest` | `true` for stable, `false` for preview. |
| `draft` | `true` while assets upload; `false` when published (never published with a missing asset). |
| `body` | Release notes (contracts/github-release.md "Notes"). |
| `assets` | Exactly the files of `AssetName` below; no other files. |

### AssetName

| Asset | From |
|---|---|
| `manifest.json`, `manifest.json.minisig` | `release.sh github` |
| `Divider-<version>-windows-x86_64.zip` | first-install zip (013 layout) |
| `<package dir>-<file>` | every file of every package dir of the dist tree, e.g. `host-linux-x86_64-divider`, `host-windows-x86_64-conpty.dll`, `desktop-windows-x86_64-divider-desktop.exe` |

Each name matches `^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$` and is unique in the release.

## Manifest (format 1) — differences for GitHub

| Field | Rule (in addition to 013) |
|---|---|
| `channel` | `ReleaseTag.channel`; one list per release (no preview mirror on GitHub). |
| `version` | `ReleaseTag.version`. |
| `commit` | `ReleaseTag.commit`. |
| `packages[].files[].path` | Unchanged from `release.sh` (same packages, same install paths). |
| `packages[].files[].url` | Absolute: `https://github.com/<repo>/releases/download/<tag>/<AssetName>`; `<repo>` = `OpenWave-AppWave/Divider` (from `GITHUB_REPOSITORY`). |

## UpdateSource (`divider_client::update`)

| Variant | From (settings text / `--from`) | Release location |
|---|---|---|
| `GitHub` | absent, empty, or `github` (ASCII case-insensitive, trimmed) | contracts/client-github.md "Locate" |
| `Folder(PathBuf)` | unchanged (013) | `<path>/<channel>/manifest.json` |
| `FileUrl(PathBuf)` | unchanged | same as Folder |
| `Http(String)` | unchanged | `<url>/<channel>/manifest.json` |

| Item | Rule |
|---|---|
| `GITHUB_REPO` | `"OpenWave-AppWave/Divider"` (const in `update/github.rs`). |
| Saving GitHub | The desktop stores GitHub as an **absent** `source`; the CLI never writes settings. |
| `Display` | `GitHub` → `github.com/OpenWave-AppWave/Divider`; others unchanged. |
| `zip(version, platform)` | `GitHub` → `https://github.com/<repo>/releases/download/v<version>/Divider-<version>-<platform>.zip`. |

## ReleaseRef (result of locating, `update/github.rs`)

| Field | Rule |
|---|---|
| `tag` | A `ReleaseTag.name`-shaped string (`v` + SemVer); anything else from GitHub is skipped (preview) or an error (stable: `BadManifest("latest release tag … is not a Divider version")`). |
| `manifest` | `Location::Http("https://github.com/<repo>/releases/download/<tag>/manifest.json")`; the signature is `manifest` + `.minisig` (013 `with_suffix`). |

### Locating rules

| Channel | Request | Selection |
|---|---|---|
| stable | `GET https://github.com/<repo>/releases/latest`, redirects not followed | `Location` = `https://github.com/<repo>/releases/tag/<tag>` → `tag` (percent-decoded); `Location` ending in `/releases` → `NoRelease { channel: Stable }`; any other status/location → `Unreachable`. |
| preview | `GET https://api.github.com/repos/<repo>/releases?per_page=10` (≤ 4 MiB) | Items with `draft == false`, a valid `tag_name`, and assets named `manifest.json` and `manifest.json.minisig`; highest SemVer wins (pre-releases and releases); none → `NoRelease { channel: Preview }`. |

### GitHub response errors

| Condition | Result |
|---|---|
| HTTP `403`/`429` with `x-ratelimit-remaining: 0` | `RateLimited { reset_epoch: Some(x-ratelimit-reset) }` |
| HTTP `403`/`429` with `retry-after: N` | `RateLimited { reset_epoch: Some(now + N) }` |
| HTTP `403`/`429` otherwise | `RateLimited { reset_epoch: None }` |
| Other non-2xx/3xx, curl failure, non-JSON | `Unreachable(reason)` (013) |
| Body over the limit | `Untrusted(TooLarge)` (013) |

## UpdateError additions (`divider_client::update`)

| Variant | Display | Notes |
|---|---|---|
| `NoRelease { channel }` | `No stable release on GitHub yet` / `No release on GitHub yet` | Not `untrusted()`; CLI exit 1. |
| `RateLimited { reset_epoch: Option<u64> }` | `GitHub's limit for anonymous update checks from this network is reached; try again after HH:MM` (local time; without reset: `…; try again later`) | Not `untrusted()`; CLI exit 1; desktop shows it as the failure reason. |

## Verification additions (013 feed.md "Verification")

| Step | Rule |
|---|---|
| 4 (channel) | Requested `preview` accepts `channel ∈ {preview, stable}`; requested `stable` accepts only `stable`. `Manifest.channel` holds the list's own channel (used by the trusted-comment check). |
| 5b (tag) | GitHub source only: `manifest.version == tag` without `v`, else `Untrusted(BadManifest("release <tag> carries the list of <version>"))`. |
| URLs | For GitHub sources, every resolved file URL MUST be `https://`; the downloader passes `--proto =https --proto-redir =https`. |

## Settings

### `Channel::of(version)` (`divider_proto::version`)

`Preview` when `version` parses as SemVer with a non-empty pre-release part, else `Stable`;
unparsable → `Stable`.

### Desktop (`desktop.json`, `updates`)

| Field | Change |
|---|---|
| `source` | Absent or `""` = GitHub. Folder/`file://`/`http(s)://` kept as saved. `"github"` accepted when read (written as absent). |
| `channel` | Default when the key is missing: `Channel::of(VERSION)` (was `Stable`). Saved values unchanged. |
| `auto_check` | Unchanged (default `true`). |

### CLI (`settings.toml`, `[update]`)

| Key | Change |
|---|---|
| `source` | Absent = GitHub; `"github"` accepted. |
| `channel` | Default `Channel::of(VERSION)`. |

## Desktop update state (`updater::State`)

| Change | Rule |
|---|---|
| `NoSource` | Removed (a source always exists). |
| `Check.result` | Gains `NoRelease(Channel)` (shown as an `Idle` line "No stable release on GitHub yet · checked HH:MM" / "No release on GitHub yet · checked HH:MM"); `RateLimited` is a `Failed(reason)` like other failures. `updater::Outcome` gains `NoRelease(Channel)`. |
| `Unmanaged { latest, zip }` | `zip` from `UpdateSource::zip` (GitHub URL for GitHub). |

## Panel source choice (`ui/updates_view.rs`, logic in `updater`)

| Item | Rule |
|---|---|
| `SourceKind` | `GitHub` \| `Folder`; `kind_of(settings.source)` = `GitHub` when the parsed source is GitHub, else `Folder`. |
| Select GitHub | `set_update_source("")` → saved source cleared → check starts when the source changed. |
| Select Folder | Shows the field with the last saved folder text (if any); saves nothing until a non-empty, valid commit. |

## Install layouts

### Windows (`install.ps1`) — `<root>` = `%LOCALAPPDATA%\Divider`

| Item | Rule |
|---|---|
| Fresh install | `<root>` absent, or an empty directory. |
| Existing install | `<root>\current` and `<root>\Divider.exe` exist (013 managed-install test) → no file changed. |
| Foreign folder | anything else → stop. |
| Staging | `%LOCALAPPDATA%\Divider.install-<pid>\` (same volume), removed on failure. |
| Layout written | `Divider.exe` (desktop package `Divider.exe`), `app-<version>-<sha16(divider-desktop.exe)>\<path>` for every desktop package file (including `Divider.exe`, as the updater writes it), `app-<id>\.complete` (empty, last), `current` = `app-<id>\n` (written via `current.tmp` + rename). |
| Shortcut | `[Environment]::GetFolderPath('Programs')\Divider.lnk` → `<root>\Divider.exe`, working directory `<root>`, description "Divider". |

### Linux/macOS (`install.sh`)

| Item | Rule |
|---|---|
| Platform | `uname -s`/`-m`: `Linux x86_64`→`linux-x86_64`; `Linux aarch64` or `arm64`→`linux-aarch64`; `Darwin x86_64`→`macos-x86_64`; `Darwin arm64`→`macos-aarch64`; else stop. |
| Install dir | `~/.divider/bin/<version>-<sha16>/divider` (mode 0755), written through `~/.divider/bin/.tmp.<pid>-install/` + rename; existing complete dir reused. |
| Links | `~/.local/bin/divider` → install dir binary; `~/.local/bin/dv` likewise when `command -v dv` finds nothing else; an existing link into `~/.divider/` is replaced (temp link + rename); any other existing file is left alone with a message. |
| PATH hint | `~/.local/bin` not in `$PATH` → print the line to add; no shell file edited. |

## Workflow secrets and settings

| Item | Rule |
|---|---|
| Environment | `release`; deployment rule: tags matching `v*` only; no required reviewers. |
| Secret | `DIVIDER_RELEASE_KEY` (environment secret) = exact contents of `~/.config/divider-release/primary.key` (rsign2, unencrypted). |
| Key file in CI | `$RUNNER_TEMP/keys/primary.key`, mode 0600, created in the signing step, deleted `if: always()`. |
| Token | Workflow `permissions: contents: read`; `publish` job `contents: write`. |
