# Research: Automatic Updates

Base research: `docs/research-extras.md` "Auto-update" (options, signing costs, recommended v1).
Owner decisions: round 11 #9–11, round 9 #7, round 4 #8 (docs/decisions.md). This file records the
design decisions on top of it. `[inference]` marks claims not verified by running code.

## What exists today

- Install of host builds: `~/.divider/bin/<version>-<sha16>/divider` (spec 002 bootstrap.md;
  `<sha16>` = first 16 hex digits of the binary's SHA-256, `bootstrap.rs:103`), Windows
  `%USERPROFILE%\.divider\bin\<id>\{divider.exe,conpty.dll,OpenConsole.exe}` (spec 007
  bootstrap-windows.md). Host binaries travel with the client: `divider-hosts/<platform>/` next to
  the client executable (`bootstrap.rs` `find_in`), own platform from the sibling `divider[.exe]`.
- Per-instance run directories `~/.divider/run/<instance>/` with `daemon.pid`, `sessions`,
  `d.sock`, `bin/{divider,dv}` symlinks first on sessions' `PATH` (spec 004 data-model) and
  `claude-settings.json` whose hooks call the **absolute** path of the daemon's binary (spec 003
  claude-hooks.md). Outside sessions: `~/.local/bin/{divider,dv}` links (spec 004 FR-012).
- Spec 009 (merged to `main`, `c6f1881`): the new build's proxy hands sessions over when
  it starts and finds an older daemon with `handover` (handover.md steps 1–9); after the exec the new
  daemon keeps serving the old build's endpoint `run/a/d.sock` while `run/a/daemon.pid` is removed
  (step 7.3, FR-007). Windows and non-handover cases: the new daemon relays the other daemon's
  sessions (instances.md). Relayed daemons are never stopped (009 Clarifications, recorded risk).
  009's `may_hand_over` compares only the `major.minor.patch` core (pre-release ignored).
- Version: one workspace version `0.0.1` (`Cargo.toml`), read through `env!("CARGO_PKG_VERSION")`
  in `bootstrap.rs` (install id), `paths.rs` `instance_id()` (the install directory name counts as
  the instance only when it starts with `<version>-`, else `<version>-dev`), `lib.rs`, `proxy.rs`,
  `relay.rs`, `status/hooks.rs` (hello `client_version`), `server.rs` (`daemon_version`),
  `skill.rs` and the desktop title. Consequence: a host package's directory name, the manifest
  version and the version compiled into the binary must be identical.
- Desktop settings: `%APPDATA%\Divider\desktop.json` (`settings.rs`); vault (spec 010)
  `%APPDATA%\Divider\vault.json`. Host settings: `$XDG_CONFIG_HOME/divider/settings.toml`
  (`divider-core/src/settings.rs`: `[status]`, `[helpers]`).
- No release or packaging script; builds are produced by hand into `artifacts/NNN/` (spec 002/007
  quickstarts: `cargo zigbuild` for musl and macOS, `scripts/xwin.sh` for Windows,
  `scripts/conpty.sh` for the ConPTY pair).
- Tools on the VPS: `python3`, `curl`, `sha256sum`, `unzip`; no `zip`, `jq`, `minisign`.

## R1 — Own small updater, not a framework

**Decision**: a small updater inside the existing crates (`divider-client::update`), a tiny
launcher crate, and a shell release script.

**Rationale**: the decisions fix the shape (signed static manifest, side-by-side folders,
launcher with rollback, background download, prompt). Velopack needs the .NET `vpk` tool and a Mac
for macOS packages and carries only hashes (projects add their own signatures); `self_update` fits a
single binary, not a GUI with a bundle of files; the Tauri updater is tied to Tauri;
`gpui-updater` replaces the exe in place (`.old.exe`), which is the opposite of side-by-side
rollback, and is young. Zed's helper-after-quit model shows the failure mode of in-place apply
(zed#42620) that side-by-side folders avoid.

**Alternatives rejected**: Velopack (deltas and installer later, if ever: the manifest format is
ours and stays); MSIX/Store (re-signs, takes over updates — research Q5).

## R2 — Feed: static files, one signed manifest per channel, per-file packages

**Decision**:

```text
<feed>/stable/manifest.json  + manifest.json.minisig
<feed>/preview/manifest.json + manifest.json.minisig
<feed>/files/<version>/<package dir>/<file>
<feed>/Divider-<version>-windows-x86_64.zip           (first install only)
```

Manifest = JSON, format 1 (contracts/feed.md): product, channel, version, commit, published,
`protocol`/`min_protocol`, notes, `packages[]` of `{kind: desktop|host, platform, files[]}`, each
file `{path, url, size, sha256}`. `url` is a URI reference resolved against the manifest's own
location (RFC 3986), so a folder, a `file://` tree, an HTTP server and later GitHub Releases
(absolute URLs) all use the same format.

**Per-file, not archives**: packages list individual files. No zip/tar dependency in the
clients, a fingerprint per file, and the same file (a Linux host binary) is listed by the Windows
desktop package and by the Linux host package without being stored twice. Cost: no compression
(~100 MB per desktop update uncompressed [inference from current artifact sizes]); irrelevant for
folder sources, and the HTTPS server can compress transparently later (`curl --compressed`). The
single archive is the first-install zip, produced by `python3 -m zipfile` on the VPS and extracted
by Windows Explorer.

**Alternatives rejected**: one zip per package (needs a zip crate on clients, one hash for
everything, duplicate host binaries); absolute URLs only (folder sources would need rewriting).

## R3 — Signing: minisign (Ed25519, prehashed), two built-in keys

**Decision**: the manifest is signed with minisign's default prehashed Ed25519 (algorithm `ED`);
the signature file is `manifest.json.minisig` with a trusted comment
`divider <channel> <version> <published>`. Clients verify with the `minisign-verify` crate
(0.3, MIT, zero dependencies) against two public keys compiled into `divider-client`
(`update/keys.rs`): **primary** (signs releases) and **backup** (offline, signs only a rotation
release). The signature's key id selects the key; an unknown id is rejected.

- Signing tool on the VPS: `rsign` (rsign2, pure Rust, MIT, installed into `.dev/cargo-home/bin`
  like `cargo-xwin`) or `minisign` if present; both produce identical formats (rsign2 README).
- Key storage: `${DIVIDER_RELEASE_KEYS:-$HOME/.config/divider-release}/primary.key` (mode 0600,
  generated with `-W`, no password, so releases run unattended — the VPS account that holds the
  repository is already a full compromise if taken) and `backup.key` (password-protected, generated
  by the owner, copied offline, deleted from the VPS). `scripts/release.sh keygen` creates both and
  prints the public keys to paste into `keys.rs`.
- Rotation: a release signed by either key may ship a new `keys.rs` pair; builds trust only their
  own pair (contracts/feed.md "Key rotation").
- Tests: a throwaway test key pair under `crates/divider-client/src/update/testdata/`; debug
  builds additionally trust a key given in `DIVIDER_UPDATE_TEST_KEY` (compiled out of release
  builds by `cfg(debug_assertions)`), used by the CLI end-to-end test.

**Rationale**: owner decision (#9, #11); minisign is the Tauri model; the backup key gives a
recovery path without a revocation service. Freeze attacks (serving an old manifest forever) are
mitigated only by showing the release date and last check in the Updates panel — acceptable for a
single-owner feed (R16).

## R4 — Transport: filesystem or the system `curl`

**Decision**: a source that is a path or `file://` URL is read with `std::fs`; `http(s)://` is
fetched by running the system `curl` (`%SystemRoot%\System32\curl.exe` on Windows 10 1803+,
`curl` on `PATH` elsewhere) with `--fail --location --proto =http,https --max-filesize`,
resuming with `-C -`, and `CREATE_NO_WINDOW` on Windows.

**Rationale**: trust comes from the signature, not TLS, so the HTTP client needs no
certificate policy of its own. `curl` gives proxies, resume and HTTPS without adding a TLS stack to
the static server binary. The desktop links GPUI's reqwest already, but using it would mean two
download paths. Like the system OpenSSH (constitution), the platform tool is the transport.

**Alternatives rejected**: `ureq`/`reqwest` in `divider-client` (rustls + webpki roots in every
musl binary for a rarely used path); daemons downloading (servers may lack egress; the client stays
the source of trust — research).

## R5 — Versions: one build-time version, SemVer precedence, preview numbering

**Decision**:

- `divider_proto::VERSION`: `option_env!("DIVIDER_VERSION")` else `CARGO_PKG_VERSION`; every use of
  `env!("CARGO_PKG_VERSION")` for the product version moves to it (install id, `hello`
  `client_version`, relay hello, `--version`). Cargo rebuilds when the variable changes (env
  dependencies are tracked).
- Stable version = the workspace version in `Cargo.toml` (bumped by a commit). Preview version =
  `<workspace version>-preview.<N>`, `N` = `git rev-list --count HEAD`, so previews of the next
  stable rise with every commit and sort below that stable.
- Update ordering uses SemVer 2.0 precedence via the `semver` crate (already in `Cargo.lock`
  transitively; MIT/Apache). 009's handover keeps comparing the core only: a preview and the
  stable of the same core hand over in both directions, which is what an update and a rollback
  between them need (no change to 009).
- A stable release newer than preview's current is also written to `preview/` (preview ⊇ stable).
  Switching channel never installs an older version.

## R6 — Desktop install layout

**Decision** (contracts/desktop-install.md):

```text
<root>\Divider.exe            launcher (stable path for shortcuts)
<root>\current                one line: app-<version>-<sha16>
<root>\previous               one line (absent on a first install)
<root>\trial                  folder name + one "started" line per unconfirmed start (probation)
<root>\failed                 folder names rolled back from, one per line
<root>\app-<version>-<sha16>\ divider-desktop.exe, divider.exe, conpty.dll, OpenConsole.exe,
                              CONPTY-LICENSE.txt, divider-hosts\<platform>\…
<root>\staging\               downloads in progress (app-<id>.partial\)
```

`<root>` is the launcher's directory: `%LOCALAPPDATA%\Divider` by recommendation (per user, no
admin rights, not roaming, separate from `%APPDATA%\Divider` where `desktop.json` and the vault
live), but any folder works (portable). `<sha16>` = first 16 hex of the desktop executable's
SHA-256, so rebuilt same-version builds (0.0.1 test artifacts) do not collide.

State files are one-line text written by temp file + rename (crash-safe, parseable by a
dependency-free launcher). The app is "managed" when its executable sits in `<root>\app-*\` and
`<root>\current` plus the launcher exist; otherwise updates are only reported (FR-015).

The local Windows daemon runs from its own copy in `%USERPROFILE%\.divider\bin\<id>\` (spec 007
"Native local install" step 2), so old app folders are never locked by daemons and can be deleted.

Files written by our process carry no Mark-of-the-Web, so SmartScreen does not prompt for updates
[inference]; the first zip downloaded with a browser does (quickstart step).

## R7 — Launcher and health check

**Decision**: `divider-launcher` crate, std only (plus a 5-line `MessageBoxW` declaration on
Windows for fatal errors), `#![windows_subsystem = "windows"]`, released as `Divider.exe`.

```text
read current (missing → start the newest complete app-* folder, write current)
if --previous: switch to previous (current ⇄ previous), add the old current to failed, drop trial
if trial == current:
    if trial has two "started" lines → two starts never confirmed while the launcher itself died
       (power loss, killed launcher): rollback, start previous with --rolled-back <version>
    else append "started", start current, wait ≤ 30 s:
        trial file gone (app confirmed)          → exit
        child exited before confirming           → rollback, start previous --rolled-back
        30 s elapsed, child alive, not confirmed → kill child, rollback, start previous --rolled-back
else: remove a stale trial, start current, exit
```

Rollback = `current ← previous`, `previous ← (unchanged)`, add the failed folder to `failed`,
remove `trial`. The app confirms by removing `trial` (only when it names its own folder) right after
its main window presented its first frame. The 30 s budget covers spec 001's start-up shader
compilation [inference: start-up measured well under 10 s in spec 001 runs]. Arguments other than
launcher options pass through to the app.

**Alternatives rejected**: launcher exits immediately and rolls back on the *next* launch (the
owner faces a dead app first); app-side self-test (a crashed app cannot roll itself back).

## R8 — Apply, prompt, restart, panes

**Decision**:

- Staging: `staging\app-<id>.partial\` with files downloaded one by one, each checked against its
  size and SHA-256; on success rename to `<root>\app-<id>\`. A partial folder of another id is
  deleted.
- Apply (immediately after staging, no owner action): write `trial = app-<id>`, then
  `previous = <running folder>`, then `current = app-<id>` (each atomic). A crash between steps
  leaves either the old state or a `trial` that does not match `current` (ignored and removed by the
  launcher). If the package's `Divider.exe` differs from `<root>\Divider.exe`: write
  `Divider.exe.new`, rename `Divider.exe` → `Divider.exe.old` (allowed while it runs), rename the new
  one into place; `.old` is deleted after the next confirmed start.
- Prompt: one gpui-kit notification per version per run ("Divider 0.3.0 is ready — agents keep
  running" + "Restart"), a status-line item "Restart to update" (muted, never red-light: DESIGN.md
  one-warm-hue rule) and the Updates panel. Never modal, never automatic.
- Restart: optional confirm (vault open; breaking protocol, R9), write `restart.json` next to
  `desktop.json` (panes in tab order: host address, lineage, id, instance, name, created, focused),
  spawn the launcher detached, quit. The new version reads and deletes `restart.json` (ignored when
  older than 10 minutes), reopens each pane when its session is found — same lineage and id, or, for
  sessions now relayed (spec 009 instances), the session whose `instance` equals the old daemon's
  instance with the same name and creation time — and reports how many ended. Split arrangement is
  not restored (no dock serialisation in the desktop today; panes come back as tabs).
- A ready update not taken now is used at the next normal start (it is already `current`).
- A newer release while one is ready: download it, apply it (the staged older folder is removed,
  `previous` stays the running folder).

## R9 — Hosts on connect, skew and rollback

**Decision**: no new mechanism to push builds. The updated desktop carries the new
`divider-hosts\` bundles; every connection bootstraps the client's exact build (spec 002/007),
whose proxy hands over (009) or whose daemon relays (009 instances). Restarting the desktop
reconnects this computer, pinned and recent hosts (spec 011 startup policy), so they update at
once; other hosts on their next use. Daemons on other hosts reached through 011 links install the
linking daemon's build there (011 FR-017).

- **Breaking update warning**: the manifest's `min_protocol` is the new build's `MIN_PROTOCOL`.
  When it exceeds the running app's `PROTOCOL_VERSION`, the new build cannot talk to today's
  daemons; on hosts whose daemon lacks `handover` (Windows, pre-009, or with sessions whose handover
  will be refused) those sessions would keep running but be invisible to the new build. The restart
  confirm lists those hosts with their session counts (from `Client::capabilities()` and the session
  lists the desktop already holds). No protocol change is needed. 009's rule "always support N‑1"
  makes this rare.
- **Old clients**: a client meeting `PROTOCOL_MISMATCH` from a daemon reports "the daemon on HOST
  runs a newer Divider (<daemon version>); update this computer" (FR-023).
- **Rollback / downgrade**: an older client reconnecting to a host after a handover reaches the new
  daemon through its own build's endpoint, which the new daemon still serves (009 FR-007) — fully
  usable. Where that endpoint is gone (fresh newer daemon), the older proxy starts its own daemon,
  which relays the newer one's sessions (009 instances, "a newer build than the client"). Hosts are
  never downgraded.
- No "Update hosts" button and no per-host opt-out (decided, see "Decisions").

## R10 — Host cleanup

**Decision** (contracts/host-cleanup.md): `divider_core::prune` run by the daemon 60 s after start
or `--resume`, then every 24 h, and by `divider update` at its end; guarded by
`~/.divider/bin/.prune.lock` (`File::try_lock`, skip when held).

A build `bin/<id>` is **in use** when any of:
1. it is the caller's own instance;
2. `run/<id>/daemon.pid` or `run/<id>-admin/daemon.pid` names a live process (009 `alive`);
3. its endpoint accepts a connection within 1 s (Unix `run/<id>/d.sock`; Windows
   `\\.\pipe\divider-<SID>-<id>[-admin]`) — this catches builds whose daemon handed over: the new
   daemon serves their endpoint and sessions started under them still run `run/<id>/bin/divider`
   and hooks with the absolute path `bin/<id>/divider` (spec 003);
4. `bin/<id>` was modified less than 10 minutes ago (a client may be between "PRESENT" and the
   exec of its proxy).

Keep = in use ∪ the two newest valid builds (SemVer precedence, then mtime). Remove the rest:
first repoint `~/.local/bin/{divider,dv}` symlinks that resolve into a removed build to the newest
kept build (temp link + rename); then rename `bin/<id>` → `bin/.trash-<id>-<pid>` and delete it;
delete `run/<id>[-admin]/` (stale) and `log/daemon-<id>[-admin].log`. Leftover `.trash-*` entries
(Windows locks) are retried next time. Names that are not valid instances (009 `valid_instance`) —
`.tmp.*`, user files — are never touched.

**Why endpoint liveness and not session bookkeeping**: the daemon does not record which build
started a session, and hook paths are baked into files Claude Code already read. The conservative
rule keeps a handed-over build until its successor daemon restarts fresh, which on long-running
servers can keep several builds (risk 4).

## R11 — Retiring older daemons (resolves 009's "relayed daemons never stop")

**Decision** (contracts/rpc.md): capability `retire`, method `daemon.retire {}` →
`{retired: bool, reason?: string}`. A daemon's relay connections (009 instances.md) announce
`["instances", "retire"]`. For a relayed instance that negotiated `retire`, whose version is
strictly older (SemVer precedence) than the relaying daemon's, and that listed zero own sessions for
60 s continuously, the relay calls `daemon.retire` (then every 60 s while the conditions hold).

The callee retires only if: it has no sessions at all (running or exited — an exited session's
final screen is still the owner's), every open connection negotiated `retire` (only daemons do;
clients never announce it), and the caller's `client_version` is strictly newer. Then, under the
daemon state lock, it stops accepting, answers `{retired: true}`, flushes, removes `daemon.pid`,
releases its lock and exits 0. Otherwise `{retired: false, reason}`.

**Loop safety**: a daemon never asks an equal or newer one, and a daemon with a client attached
refuses, so the client's own daemon (even after a rollback) is never stopped under it. A client
that connects during the exit window sees a closed connection and its proxy restarts that build's
daemon (rare, harmless). Pre-013 daemons lack the capability and stay until logoff/reboot.

## R12 — `divider update`, TUI notice, settings

**Decision** (contracts/cli.md):

- `divider update [--check] [--channel stable|preview] [--from SOURCE] [--json]`. Source and
  channel default from `settings.toml` `[update] source`, `channel` (default `stable`).
- Install: download the `host` package for this machine's platform into
  `bin/.tmp.<pid>-update/`, verify, rename to `bin/<version>-<sha16 of divider>/` — the same id
  the bootstrap computes, so clients find it "PRESENT". Then run
  `<new>/divider connect local` (spec 006) so the new build's proxy hands over (Unix) or starts and
  relays (Windows); then `session.list` to report sessions on the new build vs older builds; then
  repoint links and run cleanup.
- Refusal when `current_exe()` is inside a managed desktop install (`<root>\app-*\` with
  `<root>\current`).
- Exit codes: 0 updated or up to date, 1 failure (no source, unreachable, install error), **50**
  `untrusted` (signature, channel, product, format or fingerprint check failed; 013's range 50–59).
- TUI: on start reads `~/.divider/update/check.json` (`{checked_ms, channel, current, latest}`);
  when `latest` is newer than the running version, the hint bar ends with
  `update <version>: divider update`. When a source is configured and the cache is older than 6 h,
  a background task refreshes it (verifying the signature; never downloading packages).
- Desktop settings: `desktop.json` gains `updates: {source?, channel, auto_check}` (defaults: none,
  `stable`, `true`).

## R13 — `scripts/release.sh`

**Decision** (contracts/release.md): bash, `set -euo pipefail`, sources `scripts/dev-env.sh`.

- `release.sh [build|publish|all] --channel stable|preview [--feed DIR] [--keys DIR]
  [--desktop-exe FILE]`, `keygen [--keys DIR]`. Default `all`, feed `$DIVIDER_ARTIFACTS/feed`.
- `build`: refuses a dirty tree; computes the version (R5); with `DIVIDER_VERSION` exported runs
  `cargo zigbuild --release -p divider-cli` for the four musl/macOS targets, `scripts/xwin.sh build
  --release -p divider-cli -p divider-desktop -p divider-launcher` (x64; arm64 CLI when
  `XWIN_ARM64=1`), `scripts/conpty.sh` for the ConPTY pair, and assembles
  `artifacts/release/<version>/{host-<platform>,desktop-windows-x86_64}/`. Builds run one after
  another (shared target dir, AGENTS.md).
- `publish`: copies files to `<feed>/files/<version>/…`, writes the manifest with `python3`
  (sizes, SHA-256, relative URLs, notes from `git log --format=%s <previous commit>..HEAD`, capped at
  2,000 characters), signs it with `rsign sign`/`minisign -S` and the primary key, verifies the
  signature with the public key printed by `keygen` (stored in `keys.rs`, extracted by the
  script), writes the first-install zip, mirrors a newer stable into `preview/`, and prunes
  unreferenced versions except the two newest earlier ones. Manifest and signature are written to
  temporary names; once both exist the signature is renamed into place, then the manifest. A
  client reading between the two renames fails verification and simply retries at its next check.
- `--desktop-exe FILE` replaces `divider-desktop.exe` in the package (rollback tests only).
- `keygen`: refuses to overwrite; creates `primary.key` (no password) and `backup.key` (password
  prompt) under the keys directory (default `~/.config/divider-release`, refused when inside the
  repository), prints both public keys.

## R14 — OS code signing: none yet

Owner decision #11. Recorded options for later (research-extras "Signing"): Azure Artifact
Signing (~$9.99/month, individuals only in US/Canada), OV certificate with HSM (€150–300/year),
SignPath Foundation (free for public OSS), Apple Developer Program ($99/year, `rcodesign` from
Linux). The design adds signing as a release step without changing the feed.

## R15 — Spec 009/010/011 contract points (assumed)

| # | Spec point | Used by 013 | If it lands differently |
|---|---|---|---|
| D1 | 009 handover.md step 3: proxy of the new build hands over when the running daemon has `handover` and `version(b) ≥ version(a)` | "hosts updated on connect", `divider update` (connect local) | none: 013 only connects |
| D2 | 009 handover.md step 7.3 + FR-007: old `daemon.pid` removed, old endpoint served by B | cleanup liveness rule 3 | if B stops serving old endpoints, rule 3 still holds (no endpoint → not in use) but old sessions' tools break — 009's problem, not 013's |
| D3 | 009 instances.md: discovery (`other_daemons`, live `daemon.pid`), relay hello `capabilities: ["instances"]`, relay ends when the other daemon stops | retire (relay announces `retire`, calls `daemon.retire`) | T036 adapts the hook point in `relay.rs` |
| D4 | 009 protocol-v2.md "Versioning rule": additions behind a capability | capability `retire` | — |
| D5 | 009 `PROTOCOL_VERSION`/`MIN_PROTOCOL` constants | manifest `protocol`/`min_protocol`, breaking-update warning | — |
| D6 | 009 `SessionInfo.instance` | Hosts view "N on <version>", restart pane matching | — |
| D7 | 009 `valid_instance`, `may_hand_over` (`handover.rs`, `pub`), `alive` (`daemon.rs`, private) helpers | cleanup candidate filter, liveness | `alive` made `pub(crate)` for `prune.rs` |
| D8 | 010 vault-file.md: `%APPDATA%\Divider\vault.json`; FR-007 vault decrypted only in program memory | install root separate; restart warns "vault will lock" | if 010 not merged, the warning is omitted (no vault state) |
| D9 | 010 handover.md P2 (merged `handover.rs`): with live grants a handover is refused (a) to a build that does not announce `vault`, and (b) when it is asked for from inside one of the daemon's sessions (the caller's pid descends from the daemon) → the new build's daemon starts and relays | sessions stay in the old daemon; retire waits for them to end. `divider update` typed in a Divider terminal on that host while keys are live therefore reports "sessions keep running on <old>" (cli.md "Output", second form), not a failure | — |
| D10 | 011 hosts.md "Startup policy" (local + pinned + recent) | which hosts update at restart | if 011 not merged: the existing startup (local + open panes' hosts) |
| D11 | 011 desktop.md Hosts view row line 2; `Client::capabilities()` | build label, breaking-update host list | if absent, label goes into the existing Hosts dialog |
| D12 | 011 FR-017 daemon installs its build on B | B updated through links; B's daemon prunes B | — |

### Re-check against the merged code (2026-12-04, before implementation)

Specs 009–012 are merged into this branch. Checked in the code, not the specs:

| Point | Found | 013 change |
|---|---|---|
| D1/D2 handover | `proxy.rs` `try_handover` asks every `other_daemons` instance that `may_hand_over` (core version, equal allowed); the new daemon inherits the old endpoints (`handover.rs` `Header.endpoints`) and the old `daemon.pid` is gone | none |
| D3 relay hello | `relay.rs` `Relay::hello` (instance mode) announces `instances, vault, streams, paste`; link mode (spec 011) announces `instances, hosts, streams, paste` and prefixes `client_version` with `LINK_CLIENT` | `retire` is added to the instance mode only (a host link is not a local older daemon); the caller's version check strips nothing because instance-mode relays send the plain version |
| D4/D5 constants | `PROTOCOL_VERSION = 2`, `MIN_PROTOCOL = 1` are defined in `divider-proto/src/rpc.rs` and re-exported from `lib.rs` | release.md step 3 reads them from `rpc.rs` |
| `instance_id()` | `paths.rs`: the install directory counts only when it starts with `<CARGO_PKG_VERSION>-`, else `<version>-dev` | T004 switches it to `VERSION` (unchanged rule) |
| D6 `SessionInfo.instance` | `Option<String>`, set on relayed sessions only | none |
| D8 vault state | desktop `vault_flow::Keeper::is_unlocked()`; vault file under `%APPDATA%\Divider` | T026 uses `is_unlocked()` |
| D10/D11 | `hosts_flow::startup_hosts` (local + pinned + recent), `PromptPolicy::Initial` for owner actions, `ui/hosts_view.rs`, `Client::capabilities()` | T027 goes into `hosts_view.rs` |
| Error codes | RPC codes 10–12 (009), 20–22 (010), 30–32 (011), 40 (012); CLI exits 1–12, 124 | CLI exit 50 `untrusted`; no RPC code added |

## R16 — Security notes

- Trust anchor: two Ed25519 public keys in the binary. Everything else (source, transport, file
  names) is untrusted input: size limits before parsing (manifest ≤ 1 MiB, signature ≤ 4 KiB,
  notes ≤ 2,000 chars), strict JSON schema (unknown `format` → reject; unknown fields ignored),
  install paths restricted to `[A-Za-z0-9._-]` components with no `.`/`..`, downloads capped at the
  manifest size and hashed before rename, nothing executed before verification.
- Channel swap and rollback attacks: manifest `channel` must equal the requested one; version must
  be newer than the running one and not in `failed`. Freeze attacks: visible "published" date and
  last check; no expiry (single-owner feed).
- Secret keys never inside the repository (`keygen` refuses repository paths; a test asserts no
  `*.key`/minisign secret header is tracked). Test keys are labelled and trusted only by debug builds.
- Hosts never fetch from the network; a compromised feed reaches hosts only through a client that
  accepted it (same trust as today's manual copy).
- `curl` runs with fixed arguments; the URL is passed after `--` and validated as http/https.

## Decisions taken during implementation

| # | Question | Decision | Basis |
|---|---|---|---|
| 1 | Install id of a Windows host package | `Release.id` is `None` for Windows host packages: the bootstrap's id hashes the concatenated bundle (spec 007), known only after the download; `install_host` computes it from the downloaded files | the host id must equal the bootstrap's |
| 2 | Telling disk-full apart | `UpdateError::DiskFull { needs_mb }` (text "Not enough disk space for the update (needs N MB)") instead of `Io` | the desktop deletes the partial folder only for this error |
| 3 | Stub `curl` in tests | A test-only thread-local overrides the `curl` program instead of changing `PATH` | changing `PATH` in a parallel test binary raced other tests that spawn programs |
| 4 | Temp folder of `install_host` | `bin/.tmp.<pid>-<n>-update` | two installs in one process (test of the concurrent winner) must not share it |
| 5 | Test secret keys | Never stored: `testdata/make.sh` generates the three test key pairs, signs the fixtures and drops the secrets; `scripts/release-test.sh --fixtures` writes `testdata/release-feed/` | contracts/release.md "no secret key tracked" holds for test keys too |
| 6 | Callee's version in `daemon.retire` | The caller must be newer than the version part of the callee's instance (equal to `VERSION` for installed builds) | lets two in-process test daemons of one binary act as old and new; same rule in production |
| 7 | Relay hello | `retire` is announced on instance relays only, not on spec 011 host links | a host link's far daemon is another machine's, never an older local one |
| 8 | How a retired daemon exits | `serve` returns `Ok` after the connections closed and the pid file is gone; `daemon run`/`--resume` then exit 0 | no `process::exit` inside the server, so in-process tests survive |
| 9 | Backup key password | Generated by the integrator, stored next to the keys as `BACKUP-PASSWORD.txt` (0600) for the owner to move offline with `backup.key` | keygen needs a terminal; the owner is not reachable |
| 10 | `cargo deny` | Not installed on the VPS; licences reviewed from `cargo metadata` at closeout: the only new third-party crate is minisign-verify 0.3.0 (MIT); semver 1.0.28 (MIT OR Apache-2.0) was already in the lock file and is now a direct dependency; both fit Apache-2.0 | — |
| 11 | Zip order in `publish` | The first-install zip is written before the manifests are renamed into place | a manifest never names a version whose zip is missing |
| 12 | `release.sh --clean` | Optional flag deleting each target's release dir after its files are copied | the VPS disk cannot hold every target's release build |
| 13 | TUI check failures | Silent (the TUI owns the terminal and has no log file) | cli.md "failures are silent" |
| 14 | Folder feed URLs | Absolute paths (`/x`), query or fragment in a folder feed's file URL are refused (`BadManifest`); a file path that is also a folder of another file is `BadPath` | conservative reading of FileEntry rules |
| 15 | `CheckOutcome::Available` size | Boxes the `Release` instead of allowing `clippy::large_enum_variant` | the lint was right: the variant dwarfs the others |
| 16 | Foreground agent after exec | The daemon re-reads the foreground leader's names when they change, not only when the process group changes (Unix keeps the pid across exec); Windows still caches per process | a poll between a job's fork and its exec cached the shell for the agent's whole life (found as a flaky status test) |
| 17 | Flaky tests at closeout | Fake executables in tests are written by `cp` (a child forked by a parallel test kept the write descriptor: ETXTBSY); flock tests run in their own binary (`divider-core/tests/file_locks.rs`); `retire_refusals` polls until the daemon caught up | deterministic, assertions unchanged |
| 18 | Test releases D and C (T042) | Built once less each: D reuses B's binaries and C reuses E's, relabelled with their own version and commit in `BUILD`, then published normally | D's desktop file is corrupted and never runs; C's desktop is replaced by `exits-at-once.exe`; their other files are never started in quickstart §3–§4 |
| 19 | GPUI headless tests (T022, T023, T026) | Not written: the VPS cannot build GPUI for Linux; panel states, restart confirm and pane matching are tested as logic in `updater/tests.rs`; the UI is checked by the Windows clippy build and the owner (quickstart §3–§4) | AGENTS.md toolchain |
| 20 | Secret-key check in `release-test.sh` | Recognises a minisign secret key by structure (base64 of 158 bytes starting with `Ed`), not by its comment | the comment check flagged every tracked signature ("signature from rsign secret key") and missed keys made by `keygen`, whose comment is custom |

## Decisions taken while the owner was away

| # | Question | Decision | Basis |
|---|---|---|---|
| 1 | Default source | None; nothing is checked until the owner sets one | round 11 #9 "on a folder / manual for now" |
| 2 | Which source kinds now | Folder path, `file://`, `http(s)://` (system curl) | brief; R4 |
| 3 | When a downloaded update applies | Restart now from the prompt, or at the next normal start; never automatically | round 11 #10 |
| 4 | Channel switch to an older stable | Not installed; stays on the newer build | conservative, no downgrade through the feed |
| 5 | Stable on preview | Published to both | research "preview: every merge" + common practice |
| 6 | Preview numbering | `<next stable>-preview.<commit count>` | monotonic without tags |
| 7 | Package form | Per-file lists; one zip only for first installs | R2 |
| 8 | HTTP client | System `curl` | R4 |
| 9 | Key storage | Primary unencrypted (0600) outside the repo on the VPS, backup password-protected and offline | unattended releases; rotation path |
| 10 | Restart keeps | All sessions; panes as tabs in order + focus; not splits | owner priority "never lose work"; no dock serialisation today |
| 11 | Health check | 30 s to first frame, launcher waits, kills on hang | research "30 s first-run-ok" |
| 12 | Kept desktop versions | Current + previous | research |
| 13 | "Update hosts" button, per-host opt-out | Not added: restart reconnects auto-connected hosts; client brings its exact build (round 4 #8) | ponytail |
| 14 | Version in use on hosts | Running pid, answering endpoint, touched < 10 min; plus two newest | brief + R10 |
| 15 | Old Windows daemons | Retired by the newer daemon when empty and unattended | resolves 009 risk; needed for cleanup |
| 16 | Desktop platforms | Windows only (the only desktop build); format/launcher neutral | AGENTS.md toolchain |
| 17 | CLI on the owner's PC | `divider update` refuses inside the app's install | one updater per install |
| 18 | Exit code for verification failures | 50 `untrusted` | distinct for scripts; the integrator allocated codes 50–59 to spec 013 (009: 10–19, 010: 20–29, 011: 30–39, 012: 40–49) |
| 19 | TUI notice | From a cached check, refreshed ≤ every 6 h | research "notice when TUI starts" |
| 20 | Release notes | Commit subjects since the previous release on the channel | no changelog file exists |
