# Implementation Plan: Automatic Updates

**Branch**: `013-auto-update` | **Date**: 2026-12-01 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/013-auto-update/spec.md`

## Summary

A release is a static **feed**: per channel (`stable`, `preview`) one JSON manifest signed with
minisign (Ed25519, prehashed), listing per platform a `desktop` and a `host` package as individual
files with size and SHA-256 and URLs relative to the manifest (contracts/feed.md). Clients trust
only two public keys compiled into `divider-client` (primary + offline backup for rotation) and
read the feed from a folder, `file://` or `http(s)://` (system `curl`), so the owner's folder copy
today and the HTTPS server later use the same format.

`divider-client::update` checks, verifies and downloads (resumable, hashed, nothing run before
verification). The Windows desktop installs side by side under the launcher's folder
(`%LOCALAPPDATA%\Divider\app-<version>-<sha16>\`), switches the one-line `current`/`previous`/`trial`
records atomically and shows "Restart to update" — never restarting by itself. A dependency-free
launcher (`divider-launcher`, released as `Divider.exe`) starts the current version and, on a first
start, waits up to 30 s for the app to confirm its first frame; crash, exit or hang roll back to the
previous version, which reports it, and the failed build is never offered again. A restart writes
`restart.json` so the panes come back as tabs; agents never stop (they live in the daemons).

Hosts get no new update path: the updated desktop carries new host bundles and every connection
bootstraps its exact build; spec 009 hands sessions over (Unix) or relays the old daemon
(Windows). New on hosts: `divider_core::prune` keeps builds in use (live pid, answering endpoint —
including handed-over endpoints — or touched within 10 min) plus the two newest; and capability
`retire` lets a newer daemon stop an older, empty, unattended daemon so Windows hosts can be
cleaned (resolving spec 009's "relayed daemons never stop" risk). `divider update` does the same
for a server from its own terminal (install beside, connect once to hand over, relink
`~/.local/bin`, prune); the TUI shows a cached notice. `scripts/release.sh` builds every target,
writes and signs the manifests (key outside the repo), mirrors stable into preview, writes the
first-install zip and prunes the feed. One build-time `VERSION` (`DIVIDER_VERSION` override) feeds
install ids, `hello` and the update comparison.

## Technical Context

**Language/Version**: Rust stable (workspace toolchain), edition 2024; bash + `python3` for the
release script.

**Primary Dependencies**: existing — serde/serde_json, sha2, tokio, gpui-kit 0.11 (dialog,
notification, radio, checkbox, input), toml. New: `minisign-verify` 0.3 (MIT, zero dependencies;
signature verification has no std alternative and no crate in the tree implements minisign) in
`divider-client`; `semver` 1 (MIT/Apache, already in `Cargo.lock` transitively; SemVer precedence
with pre-releases is easy to get wrong by hand) in `divider-proto`. Release-only tool: `rsign2`
(installed into `.dev/cargo-home`, not a crate dependency). No HTTP crate (system `curl`, research
R4), no archive crate (per-file packages, research R2).

**Storage**: desktop install folder (launcher, version folders, one-line state files, staging);
`desktop.json` `updates` + `restart.json` in `%APPDATA%\Divider\`; host `settings.toml` `[update]`
and `~/.divider/update/check.json`; host build folders `~/.divider/bin/<id>/` (unchanged layout).

**Testing**: `cargo test` — proto: version precedence table; client: manifest/path validation,
signature with test keys (good, foreign key, tampered byte, comment mismatch), source parsing and
URL resolution (Windows/Unix paths, `file://`, http), download resume + checksum/size failure over a
folder source and over HTTP through a stub `curl` script on `PATH` that records its arguments and
serves fixture files, tampered-feed matrix (SC-002); core: prune decisions on temp homes with a live socket and a
live pid (SC-006), retire with two in-process daemons (SC-007 logic); launcher: pure state machine
tests + crash-at-each-write test (SC-009) + a child-process test with a fake app that exits / hangs
/ confirms (SC-003 logic, runs on Linux with the non-Windows build of the launcher); desktop: GPUI
headless tests of the Updates panel states, status-line item, restart confirm, pane restore matching;
CLI e2e: `divider update` against a folder feed signed with a test key (`DIVIDER_UPDATE_TEST_KEY`,
debug builds only) with a running session — install, handover, pid unchanged, relink, prune;
release: `scripts/release-test.sh` (no cargo). Windows: `scripts/xwin.sh` clippy for desktop,
launcher, client, core. Owner: quickstart on Windows + VPS.

**Target Platform**: desktop updates on Windows 11 x64 (the only desktop build); host builds for
Linux x86_64/aarch64 (musl), macOS x86_64/aarch64, Windows x64 (arm64 optional).

**Project Type**: Rust workspace (proto, core, client, cli incl. TUI, desktop) + one new tiny crate
(launcher) + a release script.

**Performance Goals**: background download without UI impact (SC-004: I/O and `curl` off the UI
thread, progress ≤ 4 Hz); restart to window < 10 s (SC-001); rollback < 35 s (SC-003); prune runs
off the serving path.

**Constraints**: nothing from the feed executed before signature + hash checks; secret keys never
in the repository; daemons never download; never a forced restart; no admin rights; old version
folders and host builds in use never deleted; constitution VI — no updater process left running
(the launcher exits ≤ 30 s after start).

**Scale/Scope**: one owner, a handful of machines, ~100 MB per desktop release, releases daily on
preview.

## Constitution Check

| Principle | Gate | Status |
|---|---|---|
| I. Server owns the workspace | Updates restart only clients; sessions move by 009 handover or stay in the old daemon (relay); retire only empties daemons with no session and no client; prune never removes a build in use | ✅ |
| II. One protocol | One addition, capability `retire` + `daemon.retire`, per 009's capability rule (contracts/rpc.md, compatibility table); all clients use the same `divider-client::update` | ✅ |
| III. Smallest complete change | No framework (R1); no HTTP/zip crates (R2, R4); launcher std-only; no Update-hosts button, no opt-out, no split-layout restore; two justified small deps | ✅ |
| IV. Agent-agnostic | No agent-specific logic; `divider update` is an owner command (manual unchanged) | ✅ |
| V. Test what can break | Parsers (manifest, source, version), security (signature, paths, tamper matrix), persistence/crash safety (state files), concurrency (prune lock, retire races), reconnect after handover (e2e) | ✅ |
| VI. Lightweight | No resident updater; checks every 6 h; launcher exits; per-file downloads reuse unchanged files in staging | ✅ |
| VII. Every machine is a host | Host install/prune logic in one place (`divider-core::prune`, `divider-client::update::install_host`) for Unix, WSL and Windows; Windows differences (pipe liveness, no links, launcher rename) local to those functions | ✅ |

Post-design re-check: unchanged. Constitution workflow "ask the owner ≥ 3 questions": the owner is
reachable only through the integrator; round 11 #9–11 answer the main questions, the rest are in
spec Clarifications and research "Decisions taken while the owner was away".

## Dependencies

### Spec 009 (protocol v2, handover, instances relay) — contract

`specs/009-protocol-v2-handover/` on `main` (merged 2026-12-01, `c6f1881`; this branch forked
before the merge and is rebased onto it before implementation).

| Contract point | 013 relies on it in | If 009 lands differently |
|---|---|---|
| handover.md step 3: the new build's proxy hands over when the running daemon announces `handover` and `version(b) ≥ version(a)` | US1/US5 "update on connect", `divider update` step 5 (T037, T038) | none: 013 only connects |
| handover.md step 7.3 + FR-007: `run/a/daemon.pid` removed, `run/a/d.sock` served by B | prune liveness by endpoint (T033) | rule still safe (no endpoint → not in use) |
| instances.md: `other_daemons` (live pid), relay `hello {capabilities: ["instances"]}`, refresh every 2 s, "Ending" | retire caller hook (T036) | T036 moves the hook to wherever the relay keeps the session list |
| protocol-v2.md "Versioning rule" | capability `retire` (T005) | — |
| `PROTOCOL_VERSION`, `MIN_PROTOCOL` in `divider_proto` | manifest `protocol`/`min_protocol` (T030), breaking warning (T026) | T030 reads the renamed constants |
| `SessionInfo.instance` | Hosts view suffix (T027), pane restore match (T025) | — |
| `valid_instance`, `may_hand_over` (`handover.rs`, `pub`), `alive` (`daemon.rs`, private) | prune (T033) | `alive` made `pub(crate)` |
| relay and client hello use `env!("CARGO_PKG_VERSION")` | replaced by `VERSION` (T004) | — |

009's handover keeps comparing the version core only (pre-release ignored); 013's update ordering
uses full SemVer. Both orders agree on everything 013 relies on (research R5); no change to 009.

### Spec 010 (key vault)

Used, nothing changed: vault file `%APPDATA%\Divider\vault.json` (contracts/vault-file.md) is
outside the install root; the vault is decrypted only in the app's memory (FR-007), so the restart
confirm warns that it will lock (T026 checks the vault's open state when 010 is merged; omitted
otherwise); with live grants a handover is refused when the new build does not announce `vault`
and when it is asked for from inside one of the daemon's sessions (handover.md P2, merged
`handover.rs`) → sessions stay in the old daemon, which retires only after they end. The updater
never reads or writes vault files.

### Spec 011 (hosts)

Used: startup policy (local + pinned + recent, contracts/hosts.md) decides which hosts update at
restart; Hosts view row line 2 (desktop.md) gets the build suffix (T027); `Client::capabilities()`
lists hosts without `handover` for the breaking warning (T026); problem classes for the
"client too old" error (T028); first retry 250 ms covers handover reconnects and the prune race.
If 011 is not merged: suffix goes into the existing Hosts dialog rows; restart restores panes of the
hosts they belong to as owner actions (T025 uses `Client::connect` directly).

## Project Structure

### Documentation (this feature)

```text
specs/013-auto-update/
├── spec.md, plan.md, research.md, data-model.md, quickstart.md, tasks.md, analysis.md
├── checklists/requirements.md
└── contracts/ feed.md, client-api.md, desktop-install.md, desktop-ui.md, cli.md,
               host-cleanup.md, rpc.md, release.md
```

### Source Code (repository root)

```text
crates/divider-proto/src/
├── version.rs        # NEW: VERSION, cmp, newer (semver)
├── lib.rs            # re-export; PROTOCOL_VERSION/MIN_PROTOCOL unchanged
└── rpc.rs            # capability RETIRE, method DAEMON_RETIRE, RetireResult
crates/divider-client/src/
├── update/           # NEW
│   ├── mod.rs        # Channel, Kind, UpdateSource, CheckRequest, check, UpdateError
│   ├── feed.rs       # Manifest, Package, FileEntry, validation, URL resolution
│   ├── verify.rs     # minisign verification, trusted comment
│   ├── keys.rs       # TRUSTED_KEYS (+ debug-only test key env)
│   ├── fetch.rs      # folder/file read, curl runner
│   ├── download.rs   # staging, resume, hashing; install_host
│   └── testdata/     # test key pair (labelled), feed fixtures
├── bootstrap.rs      # install_id(), local_platform() pub; VERSION
└── lib.rs            # Error::TooOld; hello client_version = VERSION
crates/divider-core/src/
├── prune.rs          # NEW: host cleanup
├── daemon.rs         # prune schedule after start/resume
├── relay.rs          # hello announces retire; empty_since; retire call
├── server.rs         # daemon.retire handler; retiring flag in accept loop
└── settings.rs       # [update] source, channel
crates/divider-cli/src/
├── update.rs         # NEW: `divider update`, check cache
├── main.rs           # subcommand wiring; TooOld message
└── tui/              # hint-bar notice + background cache refresh
crates/divider-desktop/src/
├── updater.rs        # NEW: State machine, schedule, apply, launcher replacement, cleanup,
│                     #   restart, restart.json, use-previous
├── settings.rs       # updates {source, channel, auto_check}
└── ui/
    ├── updates_view.rs  # NEW: Updates panel, restart confirm
    ├── workspace.rs     # status-line item, notifications, confirm on first frame, pane restore
    └── palette_view.rs  # commands
crates/divider-launcher/   # NEW crate, std only: src/main.rs (Divider.exe), src/state.rs (pure)
scripts/release.sh         # NEW
scripts/release-test.sh    # NEW
docs/decisions.md          # ADR-024
```

**Structure Decision**: feed and verification live in `divider-client` (desktop and CLI both link
it); host cleanup in `divider-core` (the daemon runs it; the CLI links core). The launcher is a
separate crate because it must be a separate, tiny executable without GPUI or tokio.

## Complexity Tracking

| Item | Why needed | Simpler alternative rejected because |
|---|---|---|
| New crate `divider-launcher` | A process outside the app must survive the app's crash to roll back, and keep a stable path while version folders change | Launcher as a `divider-cli` bin (pulls tokio/ratatui into a 30-s helper; still a second exe); in-place exe swap (no rollback, Zed's failure mode) |
| Capability `retire` (protocol addition) | Without it old Windows daemons never stop, so their builds can never be cleaned and their processes accumulate per update | Old daemons exiting on a timer by themselves (cannot know whether a newer daemon shows their sessions; would also stop the only daemon of a rolled-back client) |
| Endpoint liveness probe in prune | Handed-over builds have no pid file but their programs are still called by old sessions | pid-only check (would break hooks/CLI in old sessions); never deleting handed-over builds by name (no safe rule when they stop being served) |
| Two signing keys | Recovery from a lost or leaked primary key without reinstalling every machine | One key (a leak or loss strands every install) |

## Risks

1. **Key compromise** (research risk 1): the primary key sits unencrypted on the VPS for
   unattended releases. Mitigation: 0600 outside the repo, backup key offline for rotation; the VPS
   account is already the repository's trust root.
2. **Launcher false rollback**: a slow first start (> 30 s, e.g. a cold disk) rolls back a good
   version and marks it failed. Mitigation: confirmation at the first frame, not at full load; the
   next release is offered normally; the owner can install the same build by hand from the zip.
3. **Windows quirks** (rename of a running launcher, `TerminateProcess` of a hung app, Defender
   scanning new executables) are verified only by the owner (quickstart); the VPS checks compile and
   test the platform-neutral logic.
4. **Build accumulation on long-running Unix hosts**: handed-over builds stay while the new daemon
   serves their endpoints (until it restarts fresh). Expected a few builds (~10–15 MB each); the
   prune report shows them.
5. **Pre-013 daemons** on Windows never retire; they end at logoff/reboot.
6. **Freeze attack**: a feed that stops changing is not detected beyond the shown dates.
7. **009 drift**: dependency table above names the affected tasks.
8. **macOS host builds** are cross-built ad-hoc signed (spec 002); Gatekeeper behaviour on
   `divider update` downloads on a Mac is unverified (no quarantine attribute is set by `curl`
   [inference]).
