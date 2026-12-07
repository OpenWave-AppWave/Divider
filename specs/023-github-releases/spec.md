# Feature Specification: GitHub Releases and Updates

**Feature Branch**: `023-github-releases`

**Created**: 2026-12-07

**Status**: Draft

**Input**: Integrator brief from owner round 14 (docs/decisions.md, "runda 14 — GitHub, wydania,
aktualizacje; spec 023"): the repository is public at `https://github.com/OpenWave-AppWave/Divider`
(Apache-2.0). (1) Updates come from GitHub Releases: each release carries the zips, binaries and the
signed `manifest.json` (+ `.minisig`) of spec 013; preview = GitHub pre-release, stable = release; the
folder/URL feed stays as an option. (2) GitHub Actions builds on a `v*` tag on native runners (Windows
x86_64 desktop + host, Windows arm64 host, macOS aarch64 + x86_64 host, the macOS desktop if feasible,
Linux musl hosts for aarch64 + x86_64); the minisign key lives in GitHub Secrets; the published layout
is the one `scripts/release.sh` produces, so existing installs accept it. (3) Checks at start and
every 6 h, background download, restart prompt (as 013); GitHub is the default source for new
installs; installs whose source is a folder keep it. (4) Install: zip in Releases; `irm …/install.ps1 |
iex` on Windows (`%LOCALAPPDATA%\Divider`, Start menu shortcut, signature/SHA checked before anything
is installed); `curl -fsSL …/install.sh | sh` for the CLI/TUI on Linux and macOS (`divider` in
`~/.local/bin`, SHA/minisign checked); script hosting decided conservatively. (5) Host daemons
unchanged: the client brings its daemon over SSH. Error codes, if any: 150–159. ADR-035 draft.

## Context

Until now every release was built on the owner's VPS by `scripts/release.sh` and published as a
signed folder feed (spec 013, ADR-024) that the owner's own installs read from a folder. Nobody else
can install Divider, and a release depends on one machine with a cross-compilation toolchain. With the
repository public, releases move to GitHub: a tag builds every target on GitHub's own Windows, macOS
and Linux machines, signs the release list with the same key, and publishes a GitHub release. The app
and the CLI read that release directly, and two one-line scripts install Divider from it. Trust does
not change: only a release list signed by a key built into Divider is accepted, and every file is
checked against it before use. Daemons on hosts keep coming from the client over SSH (ADR-002,
ADR-024), so a server never needs to reach GitHub.

## Clarifications

### Session 2026-12-07

Owner unreachable for details: every answer below was **decided by integrator-proxy**, conservatively,
from round 14, the constitution, spec 013 and the research in research.md ("Decisions" D1–D12).

- Q: Where are the install scripts hosted — on the `main` branch (raw.githubusercontent.com) or as a release asset? → A: On `main` (`https://raw.githubusercontent.com/OpenWave-AppWave/Divider/main/scripts/install.ps1` and `…/install.sh`). A "latest release" asset link skips pre-releases, and today every release is a pre-release, so that link would not exist; a per-tag link changes with every release. The scripts trust nothing they download: they carry Divider's two public keys and refuse any release whose list is not signed by one of them. (decided by integrator-proxy)
- Q: How does a client find the newest pre-release and the newest release without exhausting GitHub's 60 requests per hour per address for anonymous clients? → A: The stable channel uses GitHub's "latest release" web redirect, which is not counted against that limit (0 counted requests per check). The preview channel makes one counted request per check (the newest releases, one page), takes the highest version among pre-releases and releases, and then fetches that release's signed list by its fixed download address. With the 6-hour schedule that is at most about 5 counted requests a day per installation. A reached limit is reported with the time it resets and retried at the next scheduled check. (decided by integrator-proxy)
- Q: Is the macOS desktop app built and published? → A: It is built by the workflow as a non-blocking job whose result is kept only as a workflow artifact for the owner to try on a Mac; it is not attached to the release and not listed in the release list (so nothing offers it as an update) until a later decision covers an app bundle, the launcher on macOS and Gatekeeper. A failure of that job never blocks a release. (decided by integrator-proxy)
- Q: Which channel does a fresh install follow when nothing has been chosen? → A: The channel of the build itself: a preview build follows preview, a stable build follows stable. The install scripts install the newest stable release when one exists, otherwise the newest pre-release; `DIVIDER_CHANNEL=preview|stable` overrides that. Saved settings are never rewritten. (decided by integrator-proxy)
- Q: How do the install scripts check the signature on machines that have no minisign tool? → A: They download one pinned minisign release (0.12, from its author's GitHub releases) whose SHA-256 is written in the script, check that hash, and use it to verify the release list with Divider's keys; every installed file is then checked against the list's size and SHA-256. Any failure stops the script before anything is written to the install location. (decided by integrator-proxy)

## User Scenarios & Testing *(mandatory)*

### User Story 1 - A tag builds, signs and publishes a release (Priority: P1) 🎯 MVP

The owner (or the integrator on the owner's behalf) pushes a version tag such as
`v0.0.1-preview.301`. Without anything else to do, GitHub builds every package on its own machines,
writes and signs the release list with the Divider release key, and publishes a GitHub pre-release
holding the release list, its signature, the first-install zip and every package file. A stable tag
(`v0.1.0`) produces a normal release marked as the latest one.

**Why this priority**: Everything else (updates from GitHub, install scripts) needs a published,
signed release. It also removes the dependency on one VPS for building.

**Independent Test**: Push a preview tag; when the run finishes, download the release list and
signature from the public release page on another machine, verify the signature with the public key
built into Divider, and check every listed file's size and SHA-256.

**Acceptance Scenarios**:

1. **Given** a tag `v<version>-preview.<N>` on a commit of `main` whose `[workspace.package] version`
   is `<version>` and whose commit count is `<N>`, **When** it is pushed, **Then** a GitHub
   pre-release named "Divider <version>-preview.<N>" is published with the release list, its signature,
   the Windows zip and every package file, and nothing else is changed in the repository.
2. **Given** a tag `v<version>` matching `[workspace.package] version`, **When** it is pushed, **Then** a
   normal release is published and marked as the latest release.
3. **Given** a tag whose version does not match the commit (wrong base version, wrong commit count,
   not on `main`, malformed), or a version not newer than an already published release of its
   channel, **When** it is pushed, **Then** the run fails before building with a message naming the
   expected tag, and no release is created.
4. **Given** any required package fails to build or its built version does not print the tag's
   version, **When** the run continues, **Then** nothing is published (no release, no draft left behind
   visible to users).
5. **Given** the release list was signed, **When** it is checked against the primary public key built
   into the tagged commit, **Then** a mismatch fails the run before publishing.
6. **Given** the release is published, **When** anyone downloads its release list, **Then** it has the
   spec 013 format (format 1, the same packages and install paths `scripts/release.sh` writes) and
   every file address points at an asset of the same release.

---

### User Story 2 - The app and the CLI update from GitHub (Priority: P1)

A desktop install, the TUI and `divider update` check GitHub for a newer release of their channel,
verify it exactly as in spec 013, download it in the background and offer "Restart to update" (desktop)
or install it (CLI). New installs need no setup; installs that read a folder keep reading it. The
owner's existing installs (preview 288 and later, reading a folder) can move to GitHub-built releases.

**Why this priority**: Updates are the reason releases exist; without this the published release
reaches nobody automatically.

**Independent Test**: With a published preview release newer than the running build, start a desktop
install with no update source saved; within the first check it downloads and shows "Restart to
update". Run `divider update --check` on Linux with no `[update]` settings; it reports the new
version.

**Acceptance Scenarios**:

1. **Given** a desktop install with no saved update source, **When** it checks, **Then** it reads GitHub
   Releases of its channel, and the Updates panel shows the source as "GitHub".
2. **Given** a desktop install whose saved source is a folder, `file://` or `http(s)://` address,
   **When** it checks after updating to this version, **Then** it keeps reading that source.
3. **Given** the preview channel and a stable release newer than every pre-release, **When** a check
   runs, **Then** the stable release is offered (stable releases reach preview, as in spec 013).
4. **Given** the stable channel and only pre-releases on GitHub, **When** a check runs, **Then** the
   result reads "No stable release on GitHub yet" and nothing is downloaded.
5. **Given** a release list that is unsigned, signed by an unknown key, for another product, or
   whose version differs from its tag, **When** a check runs, **Then** it is refused with the spec 013
   reason and nothing is downloaded.
6. **Given** GitHub refuses a check because the anonymous request limit is reached, **When** the check
   ends, **Then** the reason names the time the limit resets, and the next scheduled check runs
   normally.
7. **Given** an install of preview 288 reading the owner's folder, **When** the owner copies the
   release list and signature of a GitHub pre-release into that folder's `preview/` directory,
   **Then** that install verifies it, downloads the files from GitHub and updates to it with no change
   to the installed version.
8. **Given** `divider update` on Linux or macOS with no `[update] source`, **When** it runs, **Then** it
   installs the newest host build of its channel from GitHub beside the others and hands sessions over
   (spec 013 behaviour).

---

### User Story 3 - Install the desktop on Windows with one command (Priority: P2)

A Windows user opens PowerShell and runs one line from the README. The script finds the newest
release, checks its signature and every file, installs Divider for the current user into
`%LOCALAPPDATA%\Divider` in the launcher layout of spec 013, and adds "Divider" to the Start menu.

**Why this priority**: The zip works for the owner; anyone else needs an install that takes one step
and cannot be tampered with silently.

**Independent Test**: On a Windows 11 machine without Divider, run the documented line; Divider
appears in the Start menu, starts, and its Updates panel shows "GitHub" and the installed version.

**Acceptance Scenarios**:

1. **Given** no `%LOCALAPPDATA%\Divider`, **When** the line runs, **Then** the folder holds the launcher,
   `current` and one complete version folder, a Start menu shortcut "Divider" points at the launcher,
   and the script prints the installed version.
2. **Given** a release list with a bad signature or a file whose SHA-256 or size differs from the list,
   **When** the line runs, **Then** it stops with the reason and `%LOCALAPPDATA%\Divider` does not exist
   afterwards.
3. **Given** an existing Divider install in `%LOCALAPPDATA%\Divider`, **When** the line runs, **Then** it
   changes no installed file, makes sure the Start menu shortcut exists, and says the app updates
   itself.
4. **Given** `%LOCALAPPDATA%\Divider` exists but is not a Divider install, **When** the line runs,
   **Then** it stops without touching it.
5. **Given** no stable release exists yet, **When** the line runs without `DIVIDER_CHANNEL`, **Then** the
   newest pre-release is installed and the installed app follows the preview channel.

---

### User Story 4 - Install the CLI and TUI on Linux or macOS with one command (Priority: P2)

A user on a Linux server or a Mac runs one `curl … | sh` line. The script checks the release list's
signature and the binary's SHA-256, installs `divider` the way `divider update` does, and links it
from `~/.local/bin`.

**Why this priority**: Servers are where agents run; the CLI/TUI is the first thing a new user needs
there, and the desktop installs daemons itself, so this is mainly for servers used without the desktop.

**Independent Test**: In a clean Linux container (x86_64 and aarch64) and on a Mac, run the line;
`~/.local/bin/divider --version` prints the release version, and `divider update --check` works
afterwards.

**Acceptance Scenarios**:

1. **Given** Linux x86_64/aarch64 or macOS x86_64/aarch64, **When** the line runs, **Then** the host
   build for that platform is installed under `~/.divider/bin/<version>-<sha16>/divider` and
   `~/.local/bin/divider` links to it (`dv` too when no other `dv` is on `PATH`).
2. **Given** `~/.local/bin` is not on `PATH`, **When** the script finishes, **Then** it says how to add it
   and does not edit any shell startup file.
3. **Given** `~/.local/bin/divider` exists and is not Divider's link, **When** the line runs, **Then** it
   installs the binary but leaves that file alone and says so.
4. **Given** a bad signature, wrong SHA-256 or wrong size, **When** the line runs, **Then** it stops with
   the reason and leaves `~/.divider/bin` and `~/.local/bin` unchanged.
5. **Given** an unsupported system (another OS or CPU), **When** the line runs, **Then** it stops with
   the list of supported platforms.

---

### User Story 5 - Choose between GitHub and a folder in the Updates panel (Priority: P3)

The Updates panel shows where updates come from as a choice between "GitHub" and "Folder". Choosing
"Folder" shows the existing folder/address field; choosing "GitHub" forgets the folder and checks
GitHub.

**Why this priority**: Without it a folder install can only move to GitHub by editing `desktop.json`;
with GitHub as the default, most users never open this choice.

**Independent Test**: In the Updates panel switch from Folder to GitHub: the field disappears, a check
starts and reads GitHub; switch back to Folder and enter a folder: the next check reads the folder.

**Acceptance Scenarios**:

1. **Given** the source is GitHub, **When** the panel opens, **Then** "GitHub" is selected and a muted line
   names `github.com/OpenWave-AppWave/Divider`.
2. **Given** the source is a folder, **When** the owner selects "GitHub", **Then** the saved source is
   cleared and a check starts.
3. **Given** "Folder" is selected with an empty field, **When** the panel closes, **Then** the saved source
   is still GitHub (nothing is saved until a valid folder or address is committed).
4. **Given** keyboard only, **When** the owner tabs through the panel, **Then** the source choice, the
   field (when shown), the channel, the checkbox and the buttons are reachable in that order.

### Edge Cases

- A tag is pushed while an earlier release run is still going: runs never publish at the same time;
  the later one waits.
- A tag is deleted and pushed again after a failed run: allowed while no release was published for it;
  once published with immutable releases on, the tag cannot be reused (spec 013: a version is
  published once).
- GitHub has no release at all: stable reads "No stable release on GitHub yet", preview reads "No
  release on GitHub yet"; install scripts stop with the same message.
- A pre-release is published while a client is between reading the list and downloading files: files
  are addressed by the release's own tag, never by "latest", so a check never mixes two releases.
- GitHub or its download host is unreachable, slow or behind a proxy: the check fails as
  "cannot read the update source" with the reason (spec 013 behaviour), and resumes at the next check.
- A release list larger than its limit, a list page of releases larger than its limit, or a redirect
  to an address that is not `https://`: refused.
- A newer release lacks the package for this platform (for example Windows arm64 host in a run that
  skipped it): spec 013 `NoPackage`; other platforms still update.
- The installed launcher is a version without GitHub support (preview 288): it can only use the folder
  bridge (US2 #7) or a fresh install.
- The owner rolls back to an older version that does not know "GitHub": the saved source is empty
  (GitHub is stored as "no source"), so the old version shows "Set an update source" instead of an
  error.
- A Windows install script runs under Windows PowerShell 5.1 (the default `irm | iex` host): it works
  there and under PowerShell 7.
- A corporate network blocks `raw.githubusercontent.com` but not `github.com`: the README also links
  the zip and the script file on the release page.
- The minisign download for the install scripts fails or its hash differs: the script stops; it never
  installs without a verified signature.

## Requirements *(mandatory)*

### Functional Requirements

**Building and publishing**

- **FR-001**: A pushed tag `v<version>` or `v<version>-preview.<N>` MUST start a release run; no other
  event (pull requests, branch pushes) publishes anything.
- **FR-002**: The run MUST build, on GitHub-hosted machines of the target system: the Windows x86_64
  desktop package (launcher, desktop, Windows host files), the Windows x86_64 and arm64 host packages,
  the macOS aarch64 and x86_64 host builds, and the Linux musl aarch64 and x86_64 host builds, every
  one with the release version built in.
- **FR-003**: The run MUST also attempt the macOS aarch64 desktop build as a non-blocking job whose
  result is kept only as a workflow artifact; it MUST NOT be attached to the release or listed in the
  release list.
- **FR-004**: The run MUST check each built program prints the release version (on machines that can
  run it) and MUST NOT publish when any required package is missing.
- **FR-005**: The run MUST write the release list in spec 013 format 1 with the same packages, file
  sets and install paths `scripts/release.sh` writes today, with every file address an absolute
  `https://github.com/<repo>/releases/download/<tag>/<asset>` address.
- **FR-006**: The run MUST produce the first-install zip with the spec 013 layout
  (`Divider-<version>-windows-x86_64.zip`).
- **FR-007**: The run MUST sign the release list with the primary release key, with the trusted
  comment `divider <channel> <version> <published>`, and verify the signature with the primary public
  key built into the tagged commit before publishing.
- **FR-008**: The release MUST be published only after every asset is attached (draft first, then
  published), as a pre-release for preview versions and as a normal release marked latest for stable
  versions, with notes listing the commit subjects since the previous release of its channel.
- **FR-009**: Each release list MUST name its own channel: `preview` for versions with a pre-release
  part, `stable` otherwise.
- **FR-010**: The secret release key MUST be readable only by the publishing step of a tag run; build
  steps, other workflows and pull requests MUST NOT get it, and it MUST NOT appear in logs or
  artifacts.
- **FR-011**: `scripts/release.sh` (folder feed) MUST keep working unchanged for local releases.

**Versions and tags**

- **FR-012**: A preview tag MUST be `v<base>-preview.<N>` where `<base>` is `[workspace.package]
  version` and `<N>` is the commit count of the tagged commit, and the commit MUST be on `main`; a
  stable tag MUST be `v<base>`. Other tags matching `v*` MUST fail the run before building.
- **FR-013**: A tag MUST be refused when its version is not newer (SemVer precedence) than every
  published release of its channel (for preview: every release; for stable: every stable release).
- **FR-014**: Versions MUST stay comparable with spec 013's: the first GitHub preview MUST be newer
  than `0.0.1-preview.288`, the last folder-feed release.

**Finding and verifying updates**

- **FR-015**: Clients MUST accept a new update source "GitHub" (the Divider repository) beside folder,
  `file://` and `http(s)://` sources; an absent or empty saved source MUST mean GitHub, in the desktop
  and in `[update]` of `settings.toml`; `divider update --from github` MUST select it.
- **FR-016**: A saved folder, `file://` or `http(s)://` source MUST keep being used after updating to
  this version.
- **FR-017**: For the stable channel a GitHub check MUST use no counted API request; for the preview
  channel it MUST use at most one counted API request.
- **FR-018**: The preview channel MUST consider pre-releases and releases and take the highest version;
  the stable channel MUST consider only releases.
- **FR-019**: A client MUST fetch the release list, its signature and every file by the chosen
  release's own tag, never by a "latest" address, so one check never mixes releases.
- **FR-020**: Verification MUST be spec 013's (signature by a built-in key, trusted comment, format,
  product, every file's size and SHA-256 before use), plus: the list's version MUST equal its tag's
  version.
- **FR-021**: A client on the preview channel MUST accept a release list whose channel is `stable`; a
  client on the stable channel MUST refuse a list whose channel is `preview`.
- **FR-022**: Only `https://` addresses MUST be followed for GitHub checks and downloads, and each
  response MUST respect a size limit.
- **FR-023**: A refused request because of GitHub's rate limit MUST end the check with a reason that
  names the reset time; the client MUST NOT retry before the next scheduled or manual check.
- **FR-024**: "No release" situations MUST read "No stable release on GitHub yet" (stable) or "No
  release on GitHub yet" (preview), not as errors of the source.
- **FR-025**: When nothing is saved, the update channel MUST follow the running build (pre-release
  version → preview, otherwise stable); saved channels MUST NOT change.
- **FR-026**: The check schedule (10 s after the first frame, every 6 h, "Check now"), background
  download, restart prompt, rollback and `divider update` behaviour MUST stay as in spec 013.
- **FR-027**: Unmanaged desktop copies MUST point at the release's zip on GitHub when the source is
  GitHub.

**Windows install script**

- **FR-028**: `install.ps1` MUST run under Windows PowerShell 5.1 and PowerShell 7 via `irm <url> |
  iex`, need no administrator rights and no tools beyond Windows 10/11.
- **FR-029**: It MUST pick the newest stable release, or the newest pre-release when no stable one
  exists; `DIVIDER_CHANNEL=stable|preview` MUST override that.
- **FR-030**: It MUST verify the release list's signature with Divider's two public keys (using a
  pinned minisign whose SHA-256 is in the script), check the list (format, product, channel, version
  equals tag), and check every downloaded file's size and SHA-256 against the list before anything is
  placed in `%LOCALAPPDATA%\Divider`.
- **FR-031**: On a machine without `%LOCALAPPDATA%\Divider` it MUST create the spec 013 launcher layout
  (launcher, `current`, one complete version folder with `.complete`) atomically (built beside, then
  renamed into place) and a Start menu shortcut "Divider" to the launcher.
- **FR-032**: On an existing Divider install it MUST change no installed file, only ensure the
  shortcut; on a folder that is not a Divider install it MUST stop.
- **FR-033**: It MUST support Windows x64, and Windows 11 on arm64 (x64 desktop under emulation), and
  stop with a message elsewhere.

**Linux/macOS install script**

- **FR-034**: `install.sh` MUST run under a POSIX `sh` with `curl`, `tar`/`unzip` as found on stock
  Linux distributions and macOS, without root.
- **FR-035**: It MUST choose the release as FR-029, verify as FR-030 (host package of this platform),
  install to `~/.divider/bin/<version>-<sha16>/divider` (the install id `divider update` and the SSH
  bootstrap use), and link `~/.local/bin/divider` (and `dv` when free) to it.
- **FR-036**: It MUST NOT overwrite a `~/.local/bin/divider` or `dv` that is not Divider's link, MUST NOT
  edit shell startup files, and MUST say how to put `~/.local/bin` on `PATH` when it is missing.
- **FR-037**: It MUST support linux-x86_64, linux-aarch64, macos-x86_64 and macos-aarch64 and stop with
  the list elsewhere.

**Updates panel**

- **FR-038**: The Updates panel MUST show the source as a choice "GitHub" / "Folder"; "Folder" shows the
  existing field, "Choose folder…" and hint; "GitHub" shows the repository as a muted line.
- **FR-039**: Selecting "GitHub" MUST clear the saved source and start a check; selecting "Folder" MUST
  save nothing until a valid folder or address is committed.
- **FR-040**: The panel MUST stay keyboard-complete and follow DESIGN.md (no status colour for updates,
  muted reasons, focus ring = text colour).

**Documentation**

- **FR-041**: The README MUST have an install section with the Windows and Linux/macOS one-liners, the
  zip, how releases are verified, and how to uninstall.
- **FR-042**: The owner's steps (repository settings, release secret, first tag, bridge for existing
  installs) MUST be documented in quickstart.md and ADR-035.

### Key Entities

- **Release tag**: `v<version>`; decides the version built in, the channel and the GitHub pre-release
  flag.
- **GitHub release**: a published release with assets: release list, signature, zip, package files
  (flat names), tied to one tag and commit.
- **Release list (manifest)**: spec 013 format 1, signed; file addresses point at the release's assets.
- **Update source**: GitHub (default), folder, `file://`, `http(s)://`.
- **Release secret**: the primary minisign secret key, stored only in a GitHub environment readable by
  the publishing step.
- **Install layouts**: Windows launcher layout (spec 013); Unix `~/.divider/bin/<id>/divider` +
  `~/.local/bin` links.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: A valid tag push yields a published release with every required asset in ≤ 60 minutes
  with no manual step.
- **SC-002**: 100 % of files of a published release verify from a clean machine: signature by the built-in
  key, and size and SHA-256 of every file listed.
- **SC-003**: An installation one release behind is offered the new release at its next check (≤ 6 h,
  immediately with "Check now"), for both GitHub installs and the folder bridge from preview 288.
- **SC-004**: Update checks cost ≤ 1 counted GitHub API request each (0 on stable), so ≤ 5 per day per
  installation on the default schedule.
- **SC-005**: A fresh Windows install with the one-liner completes in ≤ 3 minutes on a 50 Mbit/s
  connection, and Divider then starts from the Start menu.
- **SC-006**: A fresh Linux or macOS install with the one-liner completes in ≤ 1 minute on a 50 Mbit/s
  connection, and `divider --version` prints the release version.
- **SC-007**: With any tampered or corrupted release file, both install scripts and all clients refuse
  and leave the install location unchanged (0 files written there).
- **SC-008**: The release key appears in no log, artifact or release asset, and no job other than the
  publishing step of a tag run can read it.

## Assumptions

- Repository `OpenWave-AppWave/Divider` stays public; anonymous clients need no GitHub account.
- GitHub-hosted runners for public repositories (including Windows and Linux arm64) stay free; a
  release run takes a few runner-hours.
- The primary release key stays the one in `~/.config/divider-release/primary.key` (no rotation in
  this spec); the backup key never goes to GitHub.
- No code signing certificates (round 11 #11): Windows SmartScreen and macOS Gatekeeper may warn for
  files downloaded with a browser; the install scripts' downloads carry no browser download mark.
- `curl` exists on Windows 10 1803+ (spec 013 already relies on it), Linux distributions and macOS.
- Existing installs whose launcher predates this spec are moved by the folder bridge or a fresh
  install; nothing installed is migrated automatically.
- Out of scope: winget, MSI, Homebrew, package repositories, the macOS desktop as a release asset,
  Linux desktop builds, automatic tag creation, release-key rotation, code signing.
- Error codes: none needed (no protocol change; CLI exit codes of spec 013 are reused); 150–159 stay
  reserved for this spec.
