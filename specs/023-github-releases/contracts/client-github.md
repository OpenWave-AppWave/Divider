# Contract: Clients reading GitHub Releases

Implements FR-015–FR-027. Types: data-model.md "UpdateSource", "ReleaseRef", "UpdateError
additions", "Verification additions", "Settings". Code: `crates/divider-client/src/update/`
(`github.rs` new; `mod.rs`, `feed.rs`, `fetch.rs`), `divider-proto::version`, desktop `updater`,
`divider-cli::update`, `divider-core::settings`. Blocking API on a background thread, as in 013.

## Parsing a source

```rust
impl FromStr for UpdateSource      // "github" (any case, trimmed) → GitHub; others as 013
pub fn source_or_github(saved: Option<&str>) -> Result<UpdateSource, UpdateError>
                                    // None or "" (after trim) → GitHub; otherwise parse
```

`SOURCE_FORMS` becomes "use github, an absolute folder path, a file:/// address, or an http:// or
https:// address". Callers (desktop shell/workspace, `divider update`, TUI refresh) use
`source_or_github`; the CLI's "no update source" branch and desktop `NoSource` are removed.

## Locate (new step 1 of 013 "Verification")

```rust
/// Where the release list of `channel` is: a path or URL, plus the tag for GitHub.
pub(crate) fn locate(source: &UpdateSource, channel: Channel) -> Result<(Location, Option<String>), UpdateError>
```

Folder/`file://`/`http(s)://`: `(source.manifest(channel), None)` as today. GitHub:

### Stable — no API request

```text
curl --silent --show-error --proto =https --max-time 60 --max-filesize 1048576 \
     --output <null> --write-out '%{http_code} %{redirect_url}' \
     -- https://github.com/OpenWave-AppWave/Divider/releases/latest
```

(no `--location`, no `--fail`; `<null>` = `NUL` on Windows, `/dev/null` elsewhere.)

| Response | Result |
|---|---|
| `302` and redirect = `https://github.com/OpenWave-AppWave/Divider/releases/tag/<t>` | tag = percent-decoded `<t>`; must be a Divider tag (`v` + SemVer) else `Untrusted(BadManifest("latest release tag <t> is not a Divider version"))` |
| `302` and redirect = `https://github.com/OpenWave-AppWave/Divider/releases` | `NoRelease { channel: Stable }` |
| `403`/`429` | `RateLimited { reset_epoch: None }` |
| anything else | `Unreachable("github.com answered <code>")` |

### Preview — one API request

```text
curl --silent --show-error --proto =https --proto-redir =https --location --max-time 60 \
     --max-filesize 4194304 --dump-header <tmp>.h --output <tmp> --write-out '%{http_code}' \
     -H 'Accept: application/vnd.github+json' -H 'X-GitHub-Api-Version: 2022-11-28' \
     -- 'https://api.github.com/repos/OpenWave-AppWave/Divider/releases?per_page=10'
```

- `200`: parse JSON as `[{tag_name: String, draft: bool, prerelease: bool, assets: [{name: String}]}]`
  (other fields ignored; not an array → `Unreachable("GitHub returned an unexpected release list")`).
  Candidates: `!draft`, `tag_name` a Divider tag, assets include `manifest.json` and
  `manifest.json.minisig`. Highest `version::cmp` wins; none → `NoRelease { channel: Preview }`.
- `403`/`429`: headers (case-insensitive) → data-model.md "GitHub response errors".
- Other codes → `Unreachable("api.github.com answered <code>")`. Temp files are always removed.

### Result

`(Location::Http("https://github.com/OpenWave-AppWave/Divider/releases/download/<tag>/manifest.json"), Some(tag))`.

## Check (013 steps 2–8 with additions)

`check_with` = locate → fetch `.minisig` and manifest (013 limits) → signature → `feed::parse(bytes,
channel)` with the new channel rule → comment check against the list's own channel → **tag check**
(GitHub: `manifest.version == tag[1..]`) → newer/skip/package as 013. For a GitHub source,
`fetch::small` and `fetch::file` get `https_only: true` and pass `--proto =https --proto-redir =https`
instead of 013's `=http,https` (`Release` keeps the flag for the later download). Every file URL of a
GitHub list must resolve to `https://` (else `Untrusted(BadManifest("url … is not https"))`).

## Channel rule (`feed::parse`)

```rust
let accepted = got == channel.as_str() || (channel == Channel::Preview && got == "stable");
// WrongChannel otherwise; Manifest.channel = the list's own channel
```

`verify::expected_comment` already uses `Manifest.channel`, so the trusted comment of a stable list
read on the preview channel is `divider stable …` and matches.

## Errors shown

| Error | Desktop state line (`Idle { last }`) | CLI (`divider update`) | TUI |
|---|---|---|---|
| `NoRelease { Stable }` | "No stable release on GitHub yet · checked HH:MM" | `No stable release on GitHub yet`, exit 1 | silent (013) |
| `NoRelease { Preview }` | "No release on GitHub yet · checked HH:MM" | same text, exit 1 | silent |
| `RateLimited { Some(t) }` | "Update check failed · HH:MM · GitHub's limit for anonymous update checks from this network is reached; try again after 15:42" | same text, exit 1 | silent |
| others | as 013 | as 013 (exit 50 when untrusted) | silent |

No retry is scheduled earlier than the normal next check (6 h) or "Check now".

## Defaults

- `divider_proto::version::Channel::of(version)`; `divider_proto::version::default_channel()` =
  `Channel::of(VERSION)`.
- Desktop `UpdateSettings::default().channel` and serde default of `channel` = `default_channel()`;
  `source` default `None` (= GitHub).
- `divider-core::settings::UpdateSettings` `channel` default = `default_channel()`.

## Desktop specifics

- `Job.source` is `source_or_github(settings.source)`; invalid saved text → `Failed(BadSource)` as 013.
- `Unmanaged { zip }` = `UpdateSource::zip(version, platform)`; for GitHub the release asset URL.
- Palette "Check for updates" is always shown (a source always exists).
- First check after the first frame, 6-hour timer, "Check now", one job at a time: unchanged.

## CLI specifics

- `--from github` accepted; `--from` help: "Release source: github, a folder, file:// or http(s)://
  address (default: `[update] source`, else github)".
- JSON output gains `"source": "<display of the source>"` (e.g. `github.com/OpenWave-AppWave/Divider`);
  human output prints `from <source>` after the version line.
- The TUI refresh (`refresh_cache_if_stale`) uses `source_or_github` and stays silent on errors.

## Tests (`crates/divider-client/src/update/tests.rs`, stub `curl` via `fetch::TEST_CURL`)

The stub prints scripted `--write-out` values and writes scripted files/headers per URL.

- Stable: `302 …/releases/tag/v1.2.3` → manifest location by tag; `302 …/releases` → `NoRelease`;
  `302` to another host's tag URL → `Unreachable`; tag `latest-build` → `BadManifest`; `429` →
  `RateLimited`.
- Preview: list with drafts, a release without `manifest.json.minisig`, non-version tags, a stable
  `v1.3.0` and pre-releases `v1.3.0-preview.9` / `v1.4.0-preview.2` → `v1.4.0-preview.2`; only a newer
  stable → the stable tag; empty array → `NoRelease`; `403` with `x-ratelimit-remaining: 0` and reset
  → `RateLimited{Some(reset)}`; `retry-after: 30` → now + 30; body > 4 MiB → `TooLarge`; non-JSON →
  `Unreachable`.
- Full checks with fixture lists signed by the test key: preview channel accepts a stable list and
  verifies its comment; stable channel refuses a preview list (`WrongChannel`); list version ≠ tag →
  `BadManifest`; an `http://` file URL in a GitHub list → refused; curl argument lists for GitHub
  fetches contain `=https` for both `--proto` and `--proto-redir`.
- Parsing: `github`, ` GitHub `, `GITHUB` → GitHub; `source_or_github(None|Some(""))` → GitHub;
  folder/URL forms unchanged; `zip()` for GitHub.
- `Channel::of`: `0.0.1-preview.300` → Preview, `0.1.0` → Stable, `garbage` → Stable.
- Desktop settings: a `desktop.json` without `updates.channel` gets `default_channel()`; one with
  `"channel": "stable"` keeps it; `"source": ""` reads as GitHub. CLI settings likewise.
