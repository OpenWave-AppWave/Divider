# Feature Specification: Automatic Updates

**Feature Branch**: `013-auto-update`

**Created**: 2026-12-01

**Status**: Draft

**Input**: Integrator brief: "Feature 013 automatic updates. Decisions: round 11 #9–11 (source for
now = a local folder / manual path or file:// or any static URL configured by the owner — design
the final feed format now: channel manifest signed with ed25519/minisign, two built-in public keys,
sha256 per artifact, min_protocol; HTTPS server later; background download, 'Restart to update'
prompt, never forced; channels stable + preview; no paid code signing yet). Desktop install layout
with versioned side-by-side folders + tiny launcher + health-check rollback; CLI `divider update`;
host daemons updated by the client on connect + spec 009 handover (Windows: relay old instance),
cleanup keeping 2 versions per host never deleting one with a live run dir; a `scripts/release.sh`
that builds all targets and writes + signs the manifest (key kept outside the repo)."

## Context

Today every new Divider build reaches the owner by hand: the integrator builds on the VPS, the
owner copies a folder to Windows and replaces the old one, and old daemon builds pile up on every
host (the VPS disk is nearly full). M2 ships many builds (specs 009–020), so updating has to become
routine and safe. Owner decisions, round 11: #9 (source: a folder or manual for now, the final
signed feed format now, an HTTPS server later), #10 (download in the background, ask to restart,
never force; channels stable and preview), #11 (only our own signature for now; OS code signing
when Divider is shared with others). Round 9 #7: updates never interrupt agents (spec 009 moves
sessions to the new daemon). Research: `docs/research-extras.md`, section "Auto-update".

## Clarifications

### Session 2026-12-01

Owner reachable only through the integrator; answers come from docs/decisions.md (rounds 4, 9, 10,
11), docs/research-extras.md "Auto-update" and conservative defaults. Reasoning: research.md
"Decisions taken while the owner was away".

- Q: Where do updates come from until the HTTPS server exists? → A: An update source the owner sets: a folder on this computer (e.g. a copy of the VPS's release folder), a `file://` address or any `http://`/`https://` address serving the same files. No source is preset; with none set, nothing is checked.
- Q: What is trusted? → A: Only a release list signed with one of two Divider signing keys built into the app; every file must match the size and fingerprint the signed list gives. The transport (folder, plain HTTP, HTTPS) is never trusted on its own.
- Q: When is a downloaded update used? → A: Never by force. The app says "Restart to update"; restarting now uses it, and otherwise it is used the next time the owner starts Divider.
- Q: Can switching from preview back to stable install an older build? → A: No. A channel never installs a version older than the running one; the owner stays on the newer build until stable catches up (or uses "previous version" by hand).
- Q: What does a restart for an update keep? → A: Every agent keeps running (they live in the daemons), and the panes that were open come back as tabs in the same order, focused as before. The split arrangement is not kept.
- Q: How are hosts updated? → A: As today, the client brings its exact build when it connects; spec 009 moves the sessions into it on Linux/macOS, and on Windows (or whenever sessions cannot move) the new daemon shows the older daemon's sessions. Hosts never download anything themselves. After a desktop restart, the hosts it reconnects to automatically (this computer, pinned and recent, spec 011) are updated at once; others when the owner next uses them. No separate "Update hosts" button.
- Q: Can the owner opt a host out? → A: No. A client always brings exactly its own build (round 4 #8); a host's sessions are never stopped by it.
- Q: Which desktop platforms? → A: The Windows desktop app, the only desktop build produced today. The release list, install layout and launcher are platform-neutral, so macOS and Linux desktop builds join without a format change once they are built. Server and CLI builds: Linux x86_64/aarch64, macOS x86_64/aarch64, Windows x64 (and arm64 when built).
- Q: What counts as "a version still in use" on a host? → A: The build a running daemon was started from, any build whose daemon endpoint is still answering (after a handover the new daemon keeps serving the old build's endpoint, and sessions started under the old build still call its program), and anything installed or touched in the last 10 minutes. Besides those, the two newest builds are kept.
- Q: Old daemons on Windows never stop today (spec 009 risk) — do they now? → A: Yes: an older daemon that has no sessions left and no client of its own is asked to stop by the newer daemon showing it, so its build can be cleaned up. Daemons from before this feature cannot be asked; they stop at logoff or reboot.
- Q: Where is the signing key? → A: Outside the repository, in the release user's private configuration on the VPS (primary key, used by the release script) and offline with the owner (backup key, used only to rotate). Only public keys are in the repository.
- Q: What if a new version fails to start? → A: The launcher waits up to 30 s for the new version to show its window; if it exits, hangs or crashes first, the previous version starts instead, the owner is told, and that build is not offered again.
- Q: What about the key vault on restart? → A: The vault on the owner's computer is open only while the app runs (spec 010), so a restart locks it; the restart prompt says so. Keys already given to sessions keep working (they live in the daemons and move with handover).

## User Scenarios & Testing *(mandatory)*

### User Story 1 - The desktop app updates itself without interrupting work (Priority: P1)

The owner has set an update source and a channel. While they work, Divider finds a newer release,
downloads it in the background and checks it. A quiet "Restart to update" appears. The owner
finishes what they are doing and restarts when it suits them (or simply the next time they start
Divider). The new version opens with the same panes, every agent still running; this computer and
the pinned hosts are reconnected with the new build, and their sessions moved into it (or, where
they cannot move, still shown and usable).

**Why this priority**: This is the feature. Every M2 spec ships through it; today each build costs
the owner a manual copy and a restart that loses the open panes.

**Independent Test**: Install release A on Windows from its folder, set the source to a folder
holding release B, start agents on this computer and on the VPS, press "Check now", keep typing
in a terminal during the download, restart from the prompt: B runs, the panes are back, no agent
restarted, the VPS sessions are in B's daemon with the same ids, this computer's sessions are
listed as running on A's daemon.

**Acceptance Scenarios**:

1. **Given** a source with a newer release on the chosen channel, **When** the app starts or 6 hours pass since the last check or the owner presses "Check now", **Then** the app downloads it in the background, verifies it, and shows "Restart to update" with the version and its notes, without any modal interruption.
2. **Given** an update is downloading, **When** the owner keeps working, **Then** typing and terminal output are as responsive as without the download, and the download can be interrupted by quitting the app and resumes later.
3. **Given** an update is ready, **When** the owner chooses "Restart to update", **Then** the app closes, the new version opens within 10 seconds, reopens the panes that were open in their previous order with the same focus, and every session that was running is still running.
4. **Given** an update is ready and the owner ignores the prompt, **When** they later quit and start Divider normally, **Then** the new version starts; the app never restarts or closes by itself.
5. **Given** the new version reconnects to a Linux or macOS host, **When** it connects, **Then** the host's sessions are moved to the new build without interruption (spec 009), and the host's entry shows the new build.
6. **Given** this computer is Windows (sessions cannot move), **When** the new version connects to it, **Then** the sessions of the old build stay running, are listed and usable, and are marked as running on the old build.
7. **Given** the key vault is open, **When** the owner restarts to update, **Then** the prompt has said the vault will lock, and after the restart keys given to running sessions still work.
8. **Given** no update source is set, **When** the app runs, **Then** it never checks, and the Updates panel explains how to set a source.
9. **Given** the app was not installed with the Divider launcher (for example a copied folder), **When** an update is found, **Then** the app says which version is available and how to install it, and installs nothing.

---

### User Story 2 - Only genuine Divider builds are ever installed (Priority: P1)

Whatever the source — a folder copied by hand, plain HTTP on a LAN, later HTTPS — Divider installs
a release only when its release list is signed by a Divider key and every file matches what the
list says. A changed byte, a list for another channel, an older version or an unknown key is
rejected with a clear reason, and nothing from it is ever run.

**Why this priority**: An updater that can be fed a fake build turns every machine with Divider
into one an attacker controls (risk #1 of the research). It must hold from the first release.

**Independent Test**: Run the check against a matrix of tampered feeds (list byte changed,
signature from a foreign key, signature removed, file byte changed, file size changed, preview list
served as stable, older version, newer list format, oversized list) and an untouched feed; only
the untouched one is installed, each rejection names its reason, and no rejected file is left
executable on disk.

**Acceptance Scenarios**:

1. **Given** a release list that is not signed by one of the built-in keys, or whose signature does not match it, **When** the app or the CLI checks, **Then** the update is rejected as "not signed by Divider" and nothing is downloaded.
2. **Given** a signed list, **When** a downloaded file's size or fingerprint differs from the list, **Then** the file is deleted, the update is not offered for restart, and the reason names the file.
3. **Given** a signed list naming another channel than the one asked for, or a version not newer than the running one, **When** the app checks, **Then** it is ignored (no downgrade, no channel swap).
4. **Given** a signed list whose file names try to leave the install folder, **When** it is read, **Then** it is rejected.
5. **Given** the primary signing key must be replaced, **When** a release signed with the backup key carries a new pair of built-in keys, **Then** existing installs accept it and later releases signed with the new key.

---

### User Story 3 - A bad update never leaves the owner without a working app (Priority: P1)

If a new version cannot start — it crashes, exits or never shows its window — Divider goes back to
the version that worked, tells the owner, and does not offer that build again. The owner can also
go back to the previous version by hand.

**Why this priority**: The owner runs Divider all day; an update that bricks it would be worse than
no updater (research risk #2).

**Independent Test**: Publish a release whose desktop program exits immediately, update to it,
restart: within 35 seconds the previous version is running with a notice, the broken build is not
offered again, and a later good release installs normally. Separately, use "Use previous version":
the app restarts on the previous build.

**Acceptance Scenarios**:

1. **Given** a new version that exits, crashes or does not show its window within 30 seconds of its first start, **When** it is started, **Then** the previous version starts instead and shows "Divider X did not start, so Y was restored".
2. **Given** a build was rolled back, **When** the app checks again, **Then** that build is not downloaded or offered again; a newer one is.
3. **Given** a working update, **When** it has started successfully, **Then** the current and the previous version are kept and older ones are removed.
4. **Given** the owner chooses "Use previous version" (or starts the launcher with its "previous" option because the new version is unusable), **When** they confirm, **Then** the previous version runs after the restart and the newer one is not offered again until a newer release appears.
5. **Given** an update is half applied when the computer loses power, **When** Divider is started again, **Then** either the old or the new version starts, never neither.

---

### User Story 4 - The owner publishes a release with one command (Priority: P1)

On the VPS, one command builds Divider for every platform, places the files in the release folder,
writes the release list for the chosen channel and signs it with the key kept outside the
repository. A stable release also reaches preview users. The folder can be copied to the owner's
computer or served as static files.

**Why this priority**: Without a release, nothing can be updated; releases must not depend on
remembering a dozen build steps.

**Independent Test**: Run the publish step with a test key over a small set of prepared builds:
the folder holds both channel lists, the signatures verify with the matching public key, every
file's fingerprint matches, the stable release appears on preview too, and no secret key file is
inside the repository.

**Acceptance Scenarios**:

1. **Given** a clean checkout and the signing key, **When** the owner runs the release command for a channel, **Then** it builds every target, writes the files, the channel's release list and its signature, and prints the version and what changed in the folder.
2. **Given** uncommitted changes, a missing tool or a missing key, **When** the command runs, **Then** it stops before publishing anything and says why.
3. **Given** a stable release newer than the current preview, **When** it is published, **Then** preview users are offered it too.
4. **Given** a version not newer than the one already published on that channel, **When** the command runs, **Then** it refuses.
5. **Given** the release folder grows, **When** a release is published, **Then** files no channel list refers to are removed except those of the two newest earlier versions.
6. **Given** a first install on a new computer, **When** the owner downloads the release's Windows archive, **Then** extracting it into a folder and starting the launcher gives a working, updatable install without administrator rights.

---

### User Story 5 - Updating Divider on a server from its own terminal (Priority: P2)

On a server (or any machine without the desktop app), `divider update` fetches the newest release
for that machine, checks it like the app does, installs it next to the current build, moves the
running sessions to it (Linux/macOS) and points the `divider` command at it. The TUI mentions when
an update is available.

**Why this priority**: The desktop already updates every host it connects to; this covers hosts
used only through the TUI or CLI (round 5 #8) and machines without the app.

**Independent Test**: On the VPS with a session running and a folder feed with a newer release,
run `divider update`: it installs, reports the sessions moved, `divider --version` prints the new
version, the session's program kept its process id; `divider update --check` then reports "up to
date".

**Acceptance Scenarios**:

1. **Given** a newer release, **When** the owner runs `divider update`, **Then** the build is installed beside the current one, sessions are moved to it on Linux/macOS (shown as still running on the old build on Windows), the `divider` and `dv` links outside sessions point at it, and the result says which version was installed and where the sessions are.
2. **Given** `--check`, **When** it runs, **Then** it reports the newest version and installs nothing.
3. **Given** no source configured and none given, **When** it runs, **Then** it fails with how to set one.
4. **Given** a feed that fails verification, **When** it runs, **Then** it exits with a distinct code and installs nothing.
5. **Given** the `divider` that runs belongs to the desktop app's install, **When** `divider update` runs, **Then** it says the app updates itself and changes nothing.
6. **Given** a source is configured, **When** the TUI starts and the last check found a newer release, **Then** its hint bar mentions the version and `divider update`; checking happens at most every 6 hours, in the background.

---

### User Story 6 - Old builds do not pile up on hosts (Priority: P2)

Each host keeps the builds that are still in use plus the two newest; everything else is removed
automatically. An older daemon that no longer runs any session and serves no client stops when a
newer daemon is showing it, so its build can go too. Nothing still in use is ever removed.

**Why this priority**: Every update installs a new build on every host; the VPS disk is nearly
full and preview releases are frequent.

**Independent Test**: On a test host home, install five builds, run daemons from two of them (one
handed over, one still running), touch one in the last minute, run the cleanup: exactly the
running ones, the handed-over one whose endpoint still answers, the recent one and the two newest
remain. On Windows, end the last session of an old daemon while a newer one shows it: the old
daemon exits within 2 minutes and its build is removed by the next cleanup.

**Acceptance Scenarios**:

1. **Given** a host with more than two builds, **When** cleanup runs, **Then** builds that are not the two newest, not in use and not touched in the last 10 minutes are removed together with their leftover run folders and logs.
2. **Given** a build whose daemon handed its sessions to a newer one, **When** cleanup runs while the newer daemon still serves the old build's endpoint, **Then** that build is kept (programs in old sessions still call it).
3. **Given** the `divider` links outside sessions point at a build about to be removed, **When** cleanup runs, **Then** they are pointed at the newest kept build first.
4. **Given** an older daemon with no sessions and no client of its own, shown by a newer daemon, **When** 60 seconds pass, **Then** it stops; a daemon with any session or client, or one that is not older, never stops this way.
5. **Given** a file cannot be removed (locked on Windows), **When** cleanup runs, **Then** it is retried at the next cleanup and nothing else fails.

### Edge Cases

- The source is unreachable, slow or returns garbage: the check fails quietly (shown in the Updates panel with the time and reason), retried at the next interval; never a modal error.
- The disk fills during a download: the partial download is deleted, the current install is untouched, the panel says there is not enough space.
- The app is quit during a download: the next check resumes the partial file; a partial file of a different release is discarded.
- Two releases appear while one is downloading: the download is completed or replaced by the newest; only one update is ever "ready".
- A ready update is superseded by a newer release before restart: the newer one is downloaded and becomes the one used at restart; the older staged copy is removed.
- The owner switches channel: the next check uses the new channel; nothing older than the running version is installed.
- A release drops support for the protocol the running version speaks: before restarting, the prompt lists the hosts whose current sessions would stay running but not be visible from the new version (hosts where sessions cannot move) and lets the owner wait.
- A client on another machine is older than an updated host's daemon and too old to talk to it: it says the host runs a newer Divider and this computer needs updating.
- The owner rolls back while hosts already run the newer daemon: hosts are not downgraded; the older client keeps working with them (through the endpoint the newer daemon still serves, or by showing the newer daemon's sessions).
- A session's pane cannot be reopened after the restart because the session ended meanwhile: the other panes open and one notice says how many ended.
- Two copies of Divider check at the same time on one computer (app and CLI): each verifies independently; installs into different places never collide.
- A host build is being installed by a connecting client while cleanup runs: builds touched in the last 10 minutes are never removed; a client that still loses the race reinstalls on its automatic retry.
- Launcher update: a release with a new launcher replaces it while it is not running; shortcuts keep working.
- Power loss or crash while switching versions: the switch records are replaced atomically; the launcher always finds a complete version.
- The release list is valid but has no build for this platform: the check reports "no build for <platform> in <version>" and offers nothing.

## Requirements *(mandatory)*

### Functional Requirements

**Feed and trust**

- **FR-001**: Divider MUST read updates from an owner-set source that is a folder path, a `file://` address or an `http://`/`https://` address, laid out as one release list per channel (stable, preview) plus the files it names; with no source set it MUST NOT check.
- **FR-002**: Each channel's release list MUST state the format, product, channel, version, source commit, publication time, the protocol range the build speaks (lowest and highest), release notes, and for every package (desktop app or host build, per platform) every file with its install name, location, size and SHA-256 fingerprint.
- **FR-003**: A release list MUST be accepted only with a valid minisign (Ed25519) signature by one of the public keys built into the running build (two keys); any other list MUST be rejected before any file is fetched.
- **FR-004**: Every fetched file MUST match the size and fingerprint in the accepted list before it is kept; a mismatch MUST discard it.
- **FR-005**: A list MUST be ignored when its channel differs from the requested one, its product is not Divider, its format is unknown, or its version is not newer (semantic version precedence) than the running version; a version the owner rolled back from MUST NOT be offered again.
- **FR-006**: Install names in a list MUST be relative paths of plain name components inside the install folder; any other name MUST reject the whole list.
- **FR-007**: The two built-in keys MUST allow replacing a compromised or lost key: a release signed with either key may carry a different pair for later releases.
- **FR-008**: Release lists over 1 MiB and signatures over 4 KiB MUST be rejected unread; downloads MUST stop at the size the list states.

**Desktop app**

- **FR-009**: The desktop app MUST check at start (after its window is shown), every 6 hours while running, and on "Check now", when a source is set and automatic checks are on (default on).
- **FR-010**: A newer release MUST be downloaded in the background into a staging area, resumable after interruption, without affecting terminal responsiveness, and verified before it is offered.
- **FR-011**: A verified release MUST be installed side by side with the running version (never overwriting it) and become the version the next start uses; the app MUST show "Restart to update" with the version and notes, once as a notification and persistently in the status line and the Updates panel, and MUST NEVER restart, close or interrupt the owner by itself.
- **FR-012**: "Restart to update" MUST close the app and start the new version, which MUST reopen the panes that were open (as tabs, in order, with the same focus) and leave every session running; panes whose sessions ended MUST be skipped with one notice.
- **FR-013**: Before restarting, the app MUST warn (and offer "Later") when the vault is open (it will lock) and when the new version cannot speak the protocol of the running daemons on hosts where sessions cannot move (listing those hosts with their session counts).
- **FR-014**: The Updates panel MUST show the running version and channel, the update state (up to date with the last check time, checking, downloading with progress, ready, failed with reason and time, not installed with the launcher, no source), and let the owner set the source (typing it or choosing a folder), choose the channel, turn automatic checks on or off, check now, restart to update, and use the previous version.
- **FR-015**: A copy of the app not installed with the launcher MUST check and report available versions but MUST NOT install them.
- **FR-016**: The desktop install MUST be per user, need no administrator rights, consist of a small launcher plus one folder per installed version, and keep the current and the previous version; older version folders, leftover staging files and a replaced launcher MUST be removed after a successful start.

**Health check and rollback**

- **FR-017**: The launcher MUST start the current version; for a version's first start it MUST wait up to 30 seconds for the app to confirm that its window is shown, and if the app exits, crashes or does not confirm in time, MUST stop it, switch back to the previous version, start that one, and have it tell the owner which version failed.
- **FR-018**: A rolled-back version MUST be recorded and never offered again; the owner MUST be able to switch to the previous version from the Updates panel or with a launcher option.
- **FR-019**: Switching versions MUST be crash-safe: at every moment the launcher MUST find one complete version to start.
- **FR-020**: A release whose launcher differs from the installed one MUST replace the launcher in place (same path, so shortcuts keep working) without disturbing a launcher that is running; a failed replacement MUST keep the old launcher working.

**Hosts**

- **FR-021**: Hosts MUST be updated only by clients bringing their own build when they connect (spec 002/007 bootstrap) — never by downloading from the source — and sessions MUST move to the new build where spec 009 handover applies, or remain running and visible through the new daemon where it does not.
- **FR-022**: The desktop's host entries MUST show the build of the daemon serving each connected host and how many sessions still run on an older build.
- **FR-023**: A client too old to speak a host daemon's protocol MUST report that the host runs a newer Divider and this computer needs updating.

**CLI and TUI**

- **FR-024**: `divider update` MUST check the source (from `--from`, else the settings file), verify like the app, install the host build for its own machine beside the current one atomically, move the sessions to it by connecting once with it (spec 009), repoint the `divider`/`dv` links outside sessions that Divider created, run the host cleanup and report the result in human or JSON form; `--check` MUST only report; `--channel` MUST override the configured channel.
- **FR-025**: `divider update` MUST refuse to run from the desktop app's install, MUST exit with a distinct code when verification fails, and MUST fail with a hint when no source is known.
- **FR-026**: The TUI MUST show an available update in its hint bar from the last check result, refreshing that result in the background at most every 6 hours when a source is configured.

**Host cleanup and retiring old daemons**

- **FR-027**: Each host MUST keep: the build of every running daemon, every build whose daemon endpoint still answers, every build installed or touched in the last 10 minutes, and the two newest builds; it MUST remove all other installed builds with their leftover run folders and logs, after repointing Divider's `divider`/`dv` links that target them.
- **FR-028**: Cleanup MUST run on the host after a daemon starts or takes over sessions (after a short delay), once a day while it runs, and at the end of `divider update`; concurrent cleanups MUST NOT run; a removal that fails MUST be retried at the next cleanup.
- **FR-029**: A daemon showing the sessions of an older daemon (spec 009) MUST ask it to stop after it has had no sessions for 60 seconds; the older daemon MUST stop only if it has no sessions and no connection other than such newer daemons, and MUST refuse otherwise; a daemon MUST NEVER ask a daemon of an equal or newer version.

**Release**

- **FR-030**: `scripts/release.sh` MUST build every target (Windows desktop and host bundles, Linux musl x86_64/aarch64, macOS x86_64/aarch64), place the files in a release folder, write the channel's release list with fingerprints and protocol range, sign it with a key file outside the repository, and refuse to publish with uncommitted changes, a missing tool, a missing key, or a version not newer than that channel's current one.
- **FR-031**: Preview versions MUST be numbered as pre-releases of the next stable version, increasing with every published commit; a stable release MUST also be published to preview when it is newer than preview's current release.
- **FR-032**: The release folder MUST also get a Windows archive for first installs (launcher plus one version folder), and MUST drop files that no channel list refers to, except those of the two newest earlier versions.
- **FR-033**: The release script MUST be able to create the two signing key pairs outside the repository and print the public keys to be built in; no secret key MUST ever be written inside the repository.

### Key Entities

- **Update source**: where releases come from — folder, `file://` or `http(s)://` address; set per program (desktop panel, CLI settings).
- **Channel**: stable or preview; one release list each.
- **Release list (manifest)**: the signed description of one release on one channel: version, commit, time, protocol range, notes, packages.
- **Package**: the files of the desktop app or of a host build for one platform, each with install name, location, size and fingerprint.
- **Signing key**: two Ed25519 key pairs (primary, backup); public halves built into every build; secret halves outside the repository.
- **Desktop install**: launcher, one folder per version, the current/previous/trial/failed records, a staging area.
- **Update state**: what the app shows — up to date, checking, downloading, ready, failed, not installed with the launcher, no source.
- **Restart record**: the panes to reopen after an update restart.
- **Host build**: one installed build on a host; in use (running daemon, answering endpoint, recently touched) or removable.
- **Retire request**: a newer daemon asking an older, empty daemon to stop.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: On the owner's Windows computer, from "Check now" with a folder source to the new version running takes under 1 minute of wall time and one owner action (the restart), with zero agents restarted and 100% of open panes reopened (sessions still alive).
- **SC-002**: In an automated matrix of at least 10 tampered feeds, 100% are rejected with a named reason, no rejected file remains on disk, and the untouched feed installs.
- **SC-003**: A release whose desktop program cannot start is replaced by the previous version within 35 seconds of the start, without owner action, in 100% of runs of the test (exit, crash, hang).
- **SC-004**: During a background download at full speed, keystroke echo in a terminal stays within the spec 001 frame budgets (P95 13.9 ms at 144 Hz).
- **SC-005**: After an update with 10 busy sessions on a Linux host, 100% of sessions are present in the new build with unchanged ids and program process ids (spec 009 SC-001), and the host shows the new build within 5 seconds of the connection.
- **SC-006**: After 5 consecutive updates on a test host, it holds at most the two newest builds plus builds in use, and in 100% of cleanup tests no build that is in use is removed.
- **SC-007**: On Windows, an older daemon whose last session ended and which serves no client exits within 2 minutes while a newer daemon shows it.
- **SC-008**: One release command produces a complete signed feed for every target; verifying it with the built-in public key succeeds, and a scan of the repository finds no secret key material.
- **SC-009**: A power cut simulated at each step of switching versions (8 steps) leaves an install that starts a complete version in 100% of cases.

## Assumptions

- Spec 009 (protocol v2, handover, instances relay) is merged before this feature is implemented; spec 010's vault and spec 011's host states and startup policy are used where present (plan.md "Dependencies" lists the exact contract points and what changes if they land differently).
- No OS code signing (round 11 #11): the first download of the Windows archive meets SmartScreen once; files the updater writes itself do not carry the "downloaded from the internet" mark, so updates start without that warning [inference, verified by the owner in quickstart].
- The HTTPS feed server is later (round 11 #9); the feed format and the client already support it, and file locations in a release list may be relative or absolute so the files can move (e.g. to GitHub Releases) without a format change.
- The desktop app is built only for Windows today; macOS/Linux desktop packages, macOS `.app` bundles and delta updates are out of scope until those builds exist.
- Release notes are plain text written by the release command from the commit subjects since the previous release on that channel.
- Releases are run on the dev VPS by the integrator or the owner; preview after merges to main, stable when the owner decides.
- The owner's computer reaches the source (a folder copied from the VPS, or a static HTTP(S) address on the VPS); downloading from the internet needs the system `curl` (present on Windows 10 1803+, macOS and common Linux distributions); folder sources need nothing.
