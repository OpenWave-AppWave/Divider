# Contract: `scripts/release.sh` for GitHub, and the published release

Implements FR-005–FR-009, FR-011–FR-014, FR-042 (bridge). Types: data-model.md "ReleaseTag",
"GitHubRelease", "AssetName", "Manifest". Existing subcommands (`all`, `build`, `publish`, `keygen`)
and their folder feed are unchanged (013 contracts/release.md).

## Synopsis (additions)

```text
scripts/release.sh tag-version <tag> [--published FILE]
scripts/release.sh tag-version --head
scripts/release.sh github --dist DIR --out DIR --repo OWNER/NAME --tag TAG [--published FILE] [--keys DIR]
```

Both new subcommands run on CI (`ubuntu-24.04`) and on the VPS; neither builds anything nor needs
`cargo`. Exit 0 on success; 1 with `release: <reason>` on stderr.

## `tag-version`

1. `<tag>` must match data-model.md `ReleaseTag.name`, else `release: tag <tag> is not v<x.y.z> or
   v<x.y.z>-preview.<n>`.
2. `commit` = `git rev-parse <tag>^{commit}`; must satisfy `git merge-base --is-ancestor <commit>
   origin/main`, else `release: tag <tag>: <commit> is not on main`.
3. `base` = `[workspace.package] version` read from `git show <commit>:Cargo.toml` (`python3
   tomllib`, as `build` does); mismatch → `release: tag <tag>: Cargo.toml says <base>; expected
   v<base>…`.
4. Preview: `count` = `git rev-list --count <commit>`; mismatch → `release: tag <tag>: commit count is
   <count>; expected v<base>-preview.<count>`.
5. `--published FILE` (lines `<tag> <true|false>` = tag and pre-release flag, as the workflow writes
   them): the version must be newer (the existing `newer` helper) than every listed tag of its
   channel set (preview: all lines; stable: lines with `false`); else `release: <version> is not newer
   than <tag> already published`. Lines whose tag is not a Divider version are ignored.
6. Print `version=…`, `channel=…`, `prerelease=…`, `commit=…`.

`--head`: `version=<base>-preview.<count of HEAD>`, `channel=preview`, `prerelease=true`,
`commit=<HEAD>`; no ancestry or newer check (dry runs only).

## `github`

Input: `<dist>` = a dist tree as `build` makes it (package dirs of 013 contracts/release.md "build",
including both Windows host dirs with ConPTY files) plus `<dist>/BUILD`.

1. Read `BUILD`; `version`, `commit`, `channel` must be present; `TAG` must be `v<version>`.
2. Check every expected file (the `publish` list of `release.sh`, plus `host-windows-aarch64/*`, which
   is required here) exists; refuse keys inside the repository; `<keys>/primary.key` must exist
   (`--keys` default as `publish`).
3. Each of `scripts/install.sh` and `scripts/install.ps1` that exists (they land after US1, in US3/US4)
   must contain both public keys of `crates/divider-client/src/update/keys.rs` (string match of the
   two `RW…` values), else `release: scripts/install.sh does not carry the keys of keys.rs`.
4. `<out>/assets/`: copy every `<dist>/<package dir>/<file>` to `<out>/assets/<package dir>-<file>`.
5. Write `<out>/assets/manifest.json` with the **same writer** as `publish` (one Python function, now
   taking a URL function): packages and paths unchanged; `url` =
   `https://github.com/<repo>/releases/download/<tag>/<package dir>-<file>`; sizes and SHA-256 from the
   copied files; `channel` = `BUILD` channel; `published` = now (UTC); `protocol`/`min_protocol` from
   `rpc.rs`; notes below.
6. Write `<out>/assets/Divider-<version>-windows-x86_64.zip` with the **same zip writer** as
   `publish` (013 layout: `Divider.exe`, `current`, `app-<id>/…`, `.complete`).
7. Sign and verify with the existing `sign_verify` (comment `divider <channel> <version>
   <published>`; verification with the primary key read from `keys.rs`): writes
   `<out>/assets/manifest.json.minisig`.
8. Write `<out>/NOTES.md` (below) and print the asset count and total size.

No preview mirror (one list per release; client rule in client-github.md). Nothing is written outside
`<out>`.

### Notes

`notes` (in the manifest) = `git log --format=%s <prev>..<commit>`, newest first, cut to 2,000 chars at
a line boundary (as `publish`), where `<prev>` = the highest-version tag in `--published FILE` (same
format as `tag-version`) of the channel set that is below this version; without such a tag, the
subjects of the last 50 commits. `NOTES.md` (the **Install** paragraph only when both install
scripts exist in the tagged commit; otherwise only the zip sentence):

```markdown
<one line per commit subject, "- " prefixed>

**Install**: Windows `irm https://raw.githubusercontent.com/OpenWave-AppWave/Divider/main/scripts/install.ps1 | iex` ·
Linux/macOS `curl -fsSL https://raw.githubusercontent.com/OpenWave-AppWave/Divider/main/scripts/install.sh | sh` ·
or the zip below. Every file is listed with its SHA-256 in `manifest.json`, signed with the Divider
release key (`manifest.json.minisig`).
```

## The published release

| Item | Value |
|---|---|
| Tag / name | `v<version>` / `Divider <version>` |
| Pre-release | preview versions; stable versions are normal releases marked latest |
| Assets | `manifest.json`, `manifest.json.minisig`, `Divider-<version>-windows-x86_64.zip`, and 14 package files: `desktop-windows-x86_64-{Divider.exe,divider-desktop.exe}`, `host-windows-{x86_64,aarch64}-{divider.exe,conpty.dll,OpenConsole.exe,CONPTY-LICENSE.txt}`, `host-linux-{x86_64,aarch64}-divider`, `host-macos-{aarch64,x86_64}-divider` (17 assets; earlier drafts said 19, a counting slip) |
| Manifest packages | `desktop/windows-x86_64` (launcher, desktop, 4 Windows x86_64 host files, `divider-hosts/<p>/…` for linux-x86_64, linux-aarch64, macos-aarch64, macos-x86_64, windows-aarch64), and `host/<p>` for the 6 host platforms — as `release.sh publish` writes |

Example file entry:

```json
{
  "path": "divider-hosts/linux-x86_64/divider",
  "url": "https://github.com/OpenWave-AppWave/Divider/releases/download/v0.0.1-preview.301/host-linux-x86_64-divider",
  "size": 11534336,
  "sha256": "…64 hex…"
}
```

## Bridge for installs that predate 023 (quickstart §3)

For a **pre-release**: copy its `manifest.json` and `manifest.json.minisig` unchanged into
`<feed>/preview/` of a folder feed. Clients of 013 verify them (same key, same comment rule, channel
`preview`) and download the files from the absolute GitHub URLs with `curl`. Stable releases cannot be
bridged into `<feed>/preview/` this way (their channel is `stable`); into `<feed>/stable/` they can.
`release.sh publish` keeps working afterwards (it compares versions with the copied manifest and
prunes only `files/` dirs).

## Tests (`scripts/release-test.sh`, no cargo)

- `tag-version` in a temporary git repo with a fake `Cargo.toml` and a fake `origin/main`: valid
  preview and stable tags print the four lines; refused: malformed tag, wrong base, wrong count, commit
  not on `main`, version not newer than a `--published` entry (preview against a newer stable too),
  stable compared only with stable lines; `--head` prints the commit count.
- `github` on the fake dist tree of the existing test (plus `host-windows-aarch64`): 17 assets with the
  expected names; the manifest verifies with the test key; every `url` is
  `https://github.com/<repo>/releases/download/<tag>/<asset>` naming an existing asset whose size and
  SHA-256 match; packages and paths equal those of a `publish` run on the same dist; the zip holds
  `current` + `.complete`; `TAG` ≠ `v<version>` refused; missing arm64 file refused; install scripts
  without the keys refused (temporary copies).
- The `github` manifest is added to the `divider-client` feed fixtures (absolute URLs, channel
  stable read on the preview channel).
