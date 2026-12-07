# Contract: `scripts/install.ps1` and `scripts/install.sh`

Implements FR-028–FR-037, SC-005–SC-007. Research R10, decisions D1, D5–D7. Layouts: data-model.md
"Install layouts". Both scripts live on `main` and are served as
`https://raw.githubusercontent.com/OpenWave-AppWave/Divider/main/scripts/install.ps1` / `install.sh`.
English output; every failure prints `divider install: <reason>` and exits 1; nothing is written to
the install location before every check passed.

## Shared constants (both scripts, kept equal to the code)

| Constant | Value | Kept equal by |
|---|---|---|
| Repository | `OpenWave-AppWave/Divider` | `update/github.rs` `GITHUB_REPO` (review) |
| Trusted keys | the two `RW…` keys of `crates/divider-client/src/update/keys.rs` (primary, backup) | `release.sh github` refuses to publish otherwise |
| minisign Windows | `https://github.com/jedisct1/minisign/releases/download/0.12/minisign-0.12-win64.zip`, SHA-256 `37b600344e20c19314b2e82813db2bfdcc408b77b876f7727889dbd46d539479`, member `minisign-win64/x86_64/minisign.exe` | research R10 |
| minisign Linux | `…/0.12/minisign-0.12-linux.tar.gz`, SHA-256 `9a599b48ba6eb7b1e80f12f36b94ceca7c00b7a5173c95c3efc88d9822957e73`, member `minisign-linux/{x86_64,aarch64}/minisign` | research R10 |
| minisign macOS | `…/2.0.0/minisign-2.0.0-macos.zip`, SHA-256 `011dbff0f96b630907b0e2b21f82219eeeff535c0798073384f61e1541922c86`, member `minisign` (universal) | research R10 |

Test-only variables (both scripts): `DIVIDER_INSTALL_BASE` (a `file://` directory) replaces GitHub:
the stable lookup reads `<base>/latest` (a tag, or empty for "no stable release"), the preview lookup
reads `<base>/releases.json` (API shape), and every download whose URL starts with
`https://github.com/<repo>/releases/download/<tag>/` is read from `<base>/download/<tag>/<asset>`
instead — so real release lists (as `release.sh github` writes them) work offline unchanged, and the
URL-prefix check of step 8 is the same in both modes. `DIVIDER_INSTALL_MINISIGN` (a local program
with minisign's `-V -P -m -x` interface) replaces the minisign download, honoured only together with
`DIVIDER_INSTALL_BASE`; without it the pinned download is used.

## Common algorithm

1. **Channel**: `DIVIDER_CHANNEL` = `stable` | `preview` | unset (anything else → stop: "DIVIDER_CHANNEL
   must be stable or preview").
2. **Tag**:
   - `stable` or unset: `GET https://github.com/<repo>/releases/latest` without following redirects;
     `Location: …/releases/tag/<tag>` → tag. No stable release: unset → go to the preview lookup;
     `stable` → stop "No stable release on GitHub yet".
   - `preview` (or the fallback): `GET https://api.github.com/repos/<repo>/releases?per_page=10`, pick
     the highest-version non-draft tag having `manifest.json` and `manifest.json.minisig` (same rule
     as client-github.md; Windows with `ConvertFrom-Json`, `sh` with `awk` over the JSON's
     `"tag_name"`, `"draft"`, `"name"` lines — fail closed if not parseable). None → "No release on
     GitHub yet". `403`/`429` → "GitHub's limit for anonymous requests from this network is reached;
     try again after <time>".
   - `<channel>` used below = the channel of the chosen tag (`-preview.` → preview).
3. **Temp dir**: Windows `%TEMP%\divider-install-<random>`, Unix `mktemp -d`; removed at exit.
4. **Download** `https://github.com/<repo>/releases/download/<tag>/manifest.json` and `.minisig`
   (≤ 1 MiB / 4 KiB; https only; redirects followed).
5. **minisign**: download the platform's pinned archive, check its SHA-256, extract the member.
6. **Verify**: `minisign -V -P <primary> -m manifest.json -x manifest.json.minisig`; on failure retry
   with the backup key; both fail → stop "the release list is not signed by Divider". From minisign's
   output take the `Trusted comment: ` line.
7. **Check the list**: `format` = 1, `product` = `divider`, `channel` = `<channel>`, `version` = tag
   without `v`, trusted comment = `divider <channel> <version> <published>`; else stop with the field
   name.
8. **Files**: download each needed file by its `url` (must start with
   `https://github.com/<repo>/releases/download/<tag>/`, else stop), check size and SHA-256; mismatch →
   stop "<path> does not match its fingerprint" (temp file deleted).
9. **Install** (per script, below), then print `Divider <version> installed` and next steps.

## `install.ps1` (Windows)

Runs as `irm https://raw.githubusercontent.com/OpenWave-AppWave/Divider/main/scripts/install.ps1 | iex`
under Windows PowerShell 5.1 or PowerShell 7. The whole script is one function call at the end
(`Install-Divider`), so a truncated download does nothing.

- Preamble: `$ErrorActionPreference = 'Stop'`; add TLS 1.2 to
  `[Net.ServicePointManager]::SecurityProtocol`; `$ProgressPreference = 'SilentlyContinue'`; downloads
  with `Invoke-WebRequest -UseBasicParsing`; the redirect probe with
  `[Net.HttpWebRequest]` (`AllowAutoRedirect = $false`).
- Platform: `PROCESSOR_ARCHITECTURE` (or `PROCESSOR_ARCHITEW6432`) `AMD64` → ok; `ARM64` → ok when
  `[Environment]::OSVersion.Version.Build -ge 22000` (Windows 11, x64 emulation) with a note "the x64
  app runs under emulation"; else stop.
- `<root>` = `$env:LOCALAPPDATA\Divider`:
  - existing install (`current` and `Divider.exe` present) → print "Divider is already installed in
    <root>; it updates itself (Updates… in the app)", ensure the shortcut, exit 0 — **before**
    any download;
  - non-empty folder that is not an install → stop "<root> exists and is not a Divider install;
    move it away first";
  - absent or empty → fresh install.
- Fresh install: package = `desktop/windows-x86_64`; `id` = `app-<version>-<first 16 hex of the SHA-256
  of divider-desktop.exe>`; staging `$env:LOCALAPPDATA\Divider.install-<pid>`: every package file at
  `app-<id>\<path with / → \>`, `Divider.exe` also at the staging root, `app-<id>\.complete` (empty)
  last, `current` (`app-<id>` + LF, written as `current.tmp` then renamed); remove an empty `<root>`;
  `Move-Item` staging → `<root>`. Failure at any point → staging removed, `<root>` untouched.
- Shortcut: `(New-Object -ComObject WScript.Shell).CreateShortcut("$([Environment]::GetFolderPath('Programs'))\Divider.lnk")`,
  `TargetPath` `<root>\Divider.exe`, `WorkingDirectory` `<root>`, `Description` "Divider"; replaced if
  it exists.
- Output: `Divider <version> installed in <root>. Start it from the Start menu (Divider).`; channel line
  `Updates: <channel> channel from GitHub.`
- No admin, no registry, no PATH change, no autostart; Divider is not started by the script.
- Uninstall (README): close Divider, delete `%LOCALAPPDATA%\Divider` and the Start menu shortcut;
  settings stay in `%APPDATA%\Divider`.

## `install.sh` (Linux, macOS)

Runs as `curl -fsSL https://raw.githubusercontent.com/OpenWave-AppWave/Divider/main/scripts/install.sh | sh`.
POSIX `sh` (`set -eu`), no bashisms; the body is a `main` function called on the last line. Needs
`curl`, `tar` (Linux) or `unzip` (macOS), `uname`, `mktemp`, `awk`, and `sha256sum` or
`shasum -a 256`; missing → stop naming the tool. Never uses `sudo`.

- Platform → data-model.md "Install layouts" (Linux/macOS); package `host/<platform>`, file `divider`.
- Install: `id` = `<version>-<first 16 hex of the SHA-256>`; if `~/.divider/bin/<id>/divider` exists
  with that hash → reuse; else write `~/.divider/bin/.tmp.<pid>-install/divider`, `chmod 755`, rename
  the dir to `~/.divider/bin/<id>` (another installer won → use theirs). `~/.divider` and
  `~/.divider/bin` created with mode 0700 when missing.
- Run `~/.divider/bin/<id>/divider --version`; it must print the version (else stop "the downloaded
  divider does not run on this machine: <output>").
- Links (as `links.rs`): for `divider` and `dv` in `~/.local/bin` (created when missing):
  - absent → symlink, except `dv` when `command -v dv` finds another program (left alone);
  - a symlink whose target is inside `~/.divider/` → replaced (temp link + `mv -f`);
  - anything else → left alone, message "~/.local/bin/divider is not Divider's; run
    ~/.divider/bin/<id>/divider or remove that file".
- `~/.local/bin` not in `$PATH` → message `Add ~/.local/bin to PATH, e.g. echo 'export
  PATH="$HOME/.local/bin:$PATH"' >> ~/.profile` (printed, not run).
- Output: `Divider <version> installed: ~/.local/bin/divider`; `divider update` keeps it current.
- macOS: files fetched by `curl` carry no quarantine attribute, so Gatekeeper does not block the binary.
- Uninstall (README): `rm -rf ~/.divider/bin ~/.local/bin/divider ~/.local/bin/dv` (sessions' state in
  `~/.divider` stays unless removed).

## Tests

- `scripts/install-test.sh` (VPS, no cargo, no network): makes a release with `release.sh github` from
  the fake dist tree of `release-test.sh` (host files are shell stubs printing the version), signed by
  a temporary rsign key whose public key is substituted into a temporary copy of `install.sh`; lays it
  out under `$TMPDIR` as `DIVIDER_INSTALL_BASE`; passes a small wrapper that maps
  `minisign -V -P K -m F -x S` to `rsign verify -P K -x S F` (same output lines) as
  `DIVIDER_INSTALL_MINISIGN`; and runs the copy with `HOME` set to a temp dir:
  - fresh install → `~/.divider/bin/<id>/divider` (a shell stub printing the version) and both links;
  - second run → reuse, links unchanged;
  - foreign `~/.local/bin/divider` file → left alone with the message;
  - `dv` present elsewhere on `PATH` → no `dv` link;
  - `PATH` without `~/.local/bin` → hint printed;
  - tampered manifest (signature fails), wrong SHA-256, wrong size, version ≠ tag, comment mismatch,
    file URL outside the release → exit 1 and `~/.divider/bin`, `~/.local/bin` unchanged;
  - `DIVIDER_CHANNEL=stable` with no stable release → "No stable release on GitHub yet".
- `install.ps1`: `pwsh -NoProfile -Command "[System.Management.Automation.Language.Parser]::ParseFile(...)"`
  when `pwsh` is available (parse errors fail); behaviour by the owner on Windows (quickstart §4).
