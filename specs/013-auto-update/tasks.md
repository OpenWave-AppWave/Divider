# Tasks: Automatic Updates

**Input**: `specs/013-auto-update/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required (constitution V: parsers, security, persistence/crash safety,
concurrency, reconnect after handover; UI via GPUI headless tests and `insta`). Windows-only code:
compile + clippy via `scripts/xwin.sh`. Prerequisite: spec 009 merged (plan.md "Dependencies").

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = different file, no dependency on an
unfinished task. Field rules are cited as `data-model.md Entity.field` or the contract section.

Phase order follows dependencies, not only priority: the launcher (US3) comes before the desktop
updater (US1) that writes its records, and host cleanup (US6) before `divider update` (US5), which
calls it.

## Phase 1: Setup

- [x] T001 Confirm preconditions: spec 009 merged (`handover.rs` `valid_instance`/`may_hand_over`,
  `daemon.rs` `other_daemons`/`alive`, `relay.rs` hello, `PROTOCOL_VERSION`/`MIN_PROTOCOL`); record
  drift against plan.md "Dependencies" in research.md R15; add `minisign-verify = "0.3"` to
  `divider-client` and `semver = "1"` to `divider-proto`; confirm both pass `cargo deny` licences —
  `crates/divider-client/Cargo.toml`, `crates/divider-proto/Cargo.toml`.
- [x] T002 [P] Install `rsign2` into `.dev/cargo-home` (`cargo install --root .dev/cargo-home
  rsign2`). Key ceremony per contracts/release.md "keygen" semantics (done by hand with `rsign`;
  the script follows in T031): primary in `~/.config/divider-release/primary.key` (no password,
  0600), backup with a password typed by the owner (else the integrator sets one, hands it to the
  owner, quickstart §1). Create the labelled test key pairs `test-primary`, `test-backup`,
  `test-foreign` and the fixture script `make.sh` (signs fixture manifests with `rsign`) with a
  README "TEST KEYS — trusted only by tests and debug builds" — `crates/divider-client/src/update/testdata/`.
- [x] T003 [P] Crate skeleton: `divider-launcher` with a lib target (`state.rs`, pure) and a bin
  target named `divider-launcher` (`#![windows_subsystem = "windows"]`), no dependencies, workspace
  version/licence — `crates/divider-launcher/Cargo.toml`, `crates/divider-launcher/src/{lib.rs,main.rs}`.

## Phase 2: Foundational (blocks every story)

- [x] T004 `divider_proto::version`: `VERSION` (`DIVIDER_VERSION` override), `cmp`, `newer`
  (`data-model.md Version.cmp`, `Version.newer`), debug-only `running()` honouring
  `DIVIDER_UPDATE_TEST_RUNNING` (`data-model.md Version.running`); replace product-version uses of
  `env!("CARGO_PKG_VERSION")`: bootstrap install id, `paths.rs` `instance_id()` prefix rule, client,
  proxy, relay and hook `hello.client_version`, daemon `hello.daemon_version`, `skill.rs`, desktop
  title, `divider --version` (not the bench/workload generator names nor the terminal's
  `xtversion`); tests: precedence table (`0.3.0-preview.9 < 0.3.0-preview.10 < 0.3.0 <
  0.3.1-preview.1`, build metadata ignored, garbage → `None`), `instance_id()` with a
  `DIVIDER_VERSION` build — `crates/divider-proto/src/{version.rs,lib.rs,skill.rs}`,
  `crates/divider-client/src/{bootstrap.rs,lib.rs}`,
  `crates/divider-core/src/{paths.rs,proxy.rs,relay.rs,server.rs,status/hooks.rs}`,
  `crates/divider-cli/src/main.rs`, `crates/divider-desktop/src/main.rs`.
- [x] T005 [P] Protocol: `capability::RETIRE`, `method::DAEMON_RETIRE`, `RetireResult`
  (`data-model.md RetireResult.retired`, `RetireResult.reason`); tests: JSON round trip, `reason`
  omitted when absent, protocol-1 decoders unaffected — `crates/divider-proto/src/rpc.rs`.
- [x] T006 [P] Manifest types and validation per data-model.md "Manifest", "Package", "FileEntry"
  (every field rule incl. `FileEntry.path` components, `Package.kind`/`Package.platform` ignored
  when unknown, size and count limits, `Manifest.notes` ≤ 2,000) and URL resolution
  (`FileEntry.url` against folder / `file://` / http manifests, RFC 3986 dot segments); tests: valid
  fixture, each rule violated once, Windows drive and UNC folders — `crates/divider-client/src/update/feed.rs`.
- [x] T007 [P] Signature: `TRUSTED_KEYS` (the two T002 public keys), debug-only
  `DIVIDER_UPDATE_TEST_KEY`, verification with `minisign-verify` and the trusted-comment check of
  contracts/feed.md "Verification" steps 3 and 5; tests: good, foreign key (`UnknownKey`), one byte
  changed (`BadSignature`), comment mismatch, 4 KiB limit, env key ignored under
  `not(debug_assertions)` (compile-time test) — `crates/divider-client/src/update/{verify.rs,keys.rs}`.
- [x] T008 Sources and fetch: `UpdateSource::from_str` (`data-model.md Source`, `BadSource` text),
  manifest location per channel, folder/`file://` reads, `curl` runner with the exact arguments of
  contracts/feed.md "Fetch and download" (`CREATE_NO_WINDOW`, System32 path on Windows, missing
  curl message, size caps); tests: parsing table, a stub `curl` script on `PATH` recording argv and
  serving fixture files (resume `-C -`, `--max-filesize`, failure exit codes) —
  `crates/divider-client/src/update/{mod.rs,fetch.rs}`.
- [x] T009 `check()` per contracts/client-api.md and contracts/feed.md steps 1–7
  (`CheckOutcome`, `data-model.md Release.id`, `UntrustedReason` variants); tests: up to date,
  available, skipped (`CheckRequest.skip`), no package, unreachable — `crates/divider-client/src/update/mod.rs`.
- [x] T010 `download()` per contracts/feed.md "Fetch and download": `.part` files, re-hash after
  resume, size cap, rename, reuse of complete files, same-URL dedupe, `.complete` last, progress at
  most every 250 ms, disk-full mapping (contracts/desktop-install.md "Errors"); tests over folder and
  stub-curl sources: interrupted then resumed download, checksum mismatch deletes the file, size
  overrun stops — `crates/divider-client/src/update/download.rs`.
- [x] T011 Shared `install_id(version, sha256)` used by `bootstrap.rs` and the updater
  (`data-model.md Release.id`), `local_platform()` public, `install_host()` per contracts/cli.md
  step 4 (temp dir, verify, rename, concurrent winner accepted, `chmod 755`); tests: id equals the
  bootstrap's for the same bytes, concurrent install, Windows bundle file set —
  `crates/divider-client/src/{bootstrap.rs,update/download.rs}`.
- [x] T012 [P] Host settings `[update] source`, `channel` (`data-model.md Host`), wrong-type error
  naming the key; tests — `crates/divider-core/src/settings.rs`.
- [x] T013 [P] Desktop settings `updates {source, channel, auto_check}` (`data-model.md Desktop`
  defaults), round trip keeping `terminal_opacity`; tests — `crates/divider-desktop/src/settings.rs`.

## Phase 3: User Story 2 — Only genuine builds (P1)

**Goal**: every tampered feed is rejected before anything is kept or run. **Independent test**:
the matrix below.

- [x] T014 [US2] Tamper matrix (SC-002) over check + download with folder fixtures from T002's
  `make.sh`: manifest byte changed, foreign key, signature missing, signature > 4 KiB, manifest
  > 1 MiB, file byte changed, file size changed, preview manifest requested as stable, older
  version, `format: 2`, `product` other, path `../x`, path with `\`, trusted comment of another
  version; plus the untouched feed installs; asserts the named reason and that the staging folder
  holds no file of a rejected package — `crates/divider-client/src/update/tests.rs`.
- [x] T015 [US2] Key rotation (contracts/feed.md "Key rotation"): a manifest signed by
  `test-backup` verifies; a build trusting `[test-backup, test-foreign]` accepts a later manifest
  signed by `test-foreign` and rejects one by `test-primary` — `crates/divider-client/src/update/tests.rs`.

## Phase 4: User Story 3 — Bad updates roll back (P1, launcher part)

**Goal**: a version that cannot start is replaced by the previous one. **Independent test**: fake
app that exits / hangs / confirms.

- [x] T016 [P] [US3] Launcher state machine (`data-model.md Launcher states`): `Plain`,
  `Probation(n)` (two "started" lines → rollback), `RolledBack` with and without `previous`,
  `--previous`, `failed` capped at 50, missing/incomplete `current` fallback to the highest complete
  `app-*` (`.complete`); atomic one-line writes; tests for every transition —
  `crates/divider-launcher/src/state.rs`.
- [x] T017 [US3] Launcher executable per contracts/desktop-install.md "Launcher": start the version
  (args pass-through, `--rolled-back <v>`, cwd, no handle inheritance), poll every 250 ms for
  `trial` removal or exit up to 30 s, kill on hang, message boxes (Windows `MessageBoxW` FFI; stderr
  elsewhere), exit codes; test (Linux build, 30 s shortened by a test-only env
  `DIVIDER_LAUNCHER_WAIT_MS` honoured only in debug builds): fake app scripts that confirm, exit 1, and
  hang → expected `current`/`failed`/started process (SC-003 logic) — `crates/divider-launcher/src/main.rs`,
  `crates/divider-launcher/tests/launcher.rs`.

## Phase 5: User Story 1 — Desktop updates without interruption (P1)

**Goal**: background download, prompt, restart on the owner's terms, panes back, agents untouched.
**Independent test**: quickstart §3.

- [x] T018 [US1] Updater state machine and schedule (`data-model.md Desktop update state`): first
  check 10 s after first frame, every 6 h, Check now (ignores `auto_check`), one task at a time on a
  background thread, progress ≤ 4 Hz, `NoSource`, `Unmanaged` (managed-install test of data-model.md),
  superseding release while `Ready`; tests with a folder feed and a fake clock —
  `crates/divider-desktop/src/updater.rs`.
- [x] T019 [US1] Apply per contracts/desktop-install.md "Download and apply" steps 2–6: staging
  cleanup, rename to `app-<id>`, `trial` → `previous` → `current` writes, launcher replacement dance
  with restore on failure, removal of a superseded ready folder, disk-full handling; tests on temp
  roots — `crates/divider-desktop/src/updater.rs`.
- [x] T020 [US1] Confirmation and cleanup per contracts/desktop-install.md "Confirmation and
  cleanup": remove `trial` when it names the running folder after the first frame, cleanup of other
  `app-*`, `staging`, `Divider.exe.old` (failures ignored); `--rolled-back` flag parsing; tests —
  `crates/divider-desktop/src/updater.rs`, `crates/divider-desktop/src/cli.rs`.
- [x] T021 [US1] Crash safety (SC-009): for each of the 8 writes in "Download and apply" 4–5 and
  "Use previous version", stop after the write and run `divider_launcher::state` on the result:
  always a complete `current`, `trial` absent/probation/stale — `crates/divider-desktop/src/updater.rs`
  (dev-dependency on `divider-launcher`).
- [x] T022 [US1] Updates panel per contracts/desktop-ui.md "Updates panel": version/channel line,
  state texts, notes block, source field with commit-to-save and `BadSource` hint, "Choose
  folder…" (`prompt_for_paths`), channel radio, auto-check checkbox, buttons and their visibility,
  keyboard order, 97 % overlay, `muted` failure text; GPUI headless tests for each state —
  `crates/divider-desktop/src/ui/updates_view.rs`.
  GPUI headless tests not written (research.md implementation decision 19).
- [x] T023 [US1] Ready prompt per contracts/desktop-ui.md: notification once per version per run,
  status-line item (muted, icon, tooltip) only in `Ready`, palette commands "Updates…", "Check for
  updates", "Restart to update"; headless tests — `crates/divider-desktop/src/ui/workspace.rs`,
  `crates/divider-desktop/src/ui/palette_view.rs`.
  GPUI headless tests not written (research.md implementation decision 19).
- [x] T024 [US1] Restart and "Use previous version" per contracts/desktop-install.md: write
  `restart.json` (`data-model.md PaneRef` fields incl. `PaneRef.instance`, `PaneRef.created_ms`,
  `PaneRef.focused`), spawn the launcher detached, quit; use-previous writes (`failed`, swap,
  `trial` removed); tests of the record and the state files (spawn mocked) —
  `crates/divider-desktop/src/updater.rs`, `crates/divider-desktop/src/ui/workspace.rs`.
- [x] T025 [US1] Pane restore per contracts/desktop-install.md "Restoring panes": read once, 10-min
  age limit, match by lineage+id or instance+name+created, wait for each host's first list (60 s),
  owner-action policy for hosts outside the startup policy, focus, one notice for unmatched panes;
  headless tests with fake host session lists (handed-over ids, relayed sessions, ended sessions) —
  `crates/divider-desktop/src/ui/workspace.rs`.
  Matching tested as logic; GPUI headless tests not written (research.md implementation decision 19).
- [x] T026 [US1] Restart confirm per contracts/desktop-ui.md "Restart confirm": vault-open line
  (spec 010 state when merged), breaking-protocol host list when `Manifest.min_protocol >
  PROTOCOL_VERSION` (hosts without `handover` capability or with relayed sessions, with counts);
  immediate restart when neither applies; headless tests — `crates/divider-desktop/src/ui/updates_view.rs`.
  GPUI headless tests not written (research.md implementation decision 19).
- [x] T027 [P] [US1] Host build suffix per contracts/desktop-ui.md "Hosts view" (`hello.daemon_version`,
  sessions grouped by `SessionInfo.instance` version, at most two groups); headless test —
  `crates/divider-desktop/src/ui/hosts_view.rs` (spec 011) or the existing Hosts dialog in
  `crates/divider-desktop/src/ui/workspace.rs`.
  Tested as logic; GPUI headless test not written (research.md implementation decision 19).
- [x] T028 [US1] Client too old (FR-023): `Error::TooOld { host, version }` after the protocol-1
  fallback fails with `PROTOCOL_MISMATCH` (version parsed from the daemon's message), desktop
  problem text + "Updates…" action, CLI message and exit 1 (contracts/cli.md "Client too old");
  tests with a fake daemon that refuses both protocols — `crates/divider-client/src/lib.rs`,
  `crates/divider-desktop/src/remote.rs`, `crates/divider-cli/src/main.rs`.

## Phase 6: User Story 4 — One-command releases (P1)

**Goal**: build + signed feed + zip in one command. **Independent test**: T032.

- [x] T029 [US4] `release.sh build` per contracts/release.md "Version" and "build": clean-tree and
  tool checks, version computation and refusal, `DIVIDER_VERSION` export, the build table in order,
  dist tree, `BUILD`, `SHA256SUMS` — `scripts/release.sh`.
- [x] T030 [US4] `release.sh publish` per contracts/release.md steps 1–9: copy, manifest via
  `python3` (`Manifest.protocol`/`Manifest.min_protocol` from proto constants, notes from git log),
  sign, verify against `keys.rs`, rename order, stable → preview mirror, first-install zip with
  `current` and `.complete`, feed prune, summary; `--desktop-exe` override — `scripts/release.sh`.
- [x] T031 [US4] `release.sh keygen` per contracts/release.md "keygen" (refusals, modes, printed
  snippet) and the signer lookup message — `scripts/release.sh`.
- [x] T032 [US4] `scripts/release-test.sh` per contracts/release.md "Tests" (fake dist, temp keys,
  both channels, mirror, hashes, zip contents, refusals, no secret key tracked in git); and a client
  test that parses and verifies a feed produced by it (`DIVIDER_UPDATE_TEST_KEY`) —
  `scripts/release-test.sh`, `crates/divider-client/src/update/tests.rs`.

## Phase 7: User Story 6 — Old builds do not pile up (P2)

**Goal**: hosts keep builds in use + two newest; empty old daemons retire. **Independent test**:
host-cleanup.md and rpc.md tests.

- [x] T033 [P] [US6] `prune()` per contracts/host-cleanup.md "Algorithm" (`data-model.md Host
  builds` rules: candidates via `valid_instance`, in use by own/pid/endpoint/mtime, two newest by
  `version::cmp`, link repointing, trash rename, run/log removal, lock, `PruneReport`); Windows pipe
  existence check behind `cfg(windows)`; tests of contracts/host-cleanup.md "Tests" —
  `crates/divider-core/src/prune.rs`.
- [x] T034 [US6] Schedule: prune 60 s after a fresh start and after `--resume`, then every 24 h,
  on a blocking thread, logging the report; test with a short test delay —
  `crates/divider-core/src/daemon.rs`.
- [x] T035 [US6] `daemon.retire` callee per contracts/rpc.md "Callee" (`data-model.md
  Connection.retire`, `Daemon.retiring`): checks under the state lock, refusal reasons, accept loop
  closing new connections, flush, pid removal, endpoints closed, exit; announce `retire` in
  `hello`; tests — `crates/divider-core/src/server.rs`.
- [x] T036 [US6] Retire caller per contracts/rpc.md "Caller" (`data-model.md Relay.empty_since`,
  `Relay.retire`): relay hello announces `retire`, strictly-older check, 60 s emptiness (test delay
  1 s), retry every 60 s; two in-process daemons tests of contracts/rpc.md "Tests" (SC-007 logic) —
  `crates/divider-core/src/relay.rs`.

## Phase 8: User Story 5 — `divider update` on servers (P2)

**Goal**: update a host from its own terminal. **Independent test**: T038.

- [x] T037 [US5] `divider update` per contracts/cli.md "Steps" 1–8, "Output" (human/JSON),
  "Exit codes" (0/1/50), managed-install refusal, links repointing and the unmanaged-`divider`
  hint, check cache write (`data-model.md CLI check cache`); unit tests for argument handling,
  output formatting and refusal — `crates/divider-cli/src/update.rs`, `crates/divider-cli/src/main.rs`.
- [x] T038 [US5] End-to-end (debug build, `DIVIDER_UPDATE_TEST_KEY`), no second cargo build. The
  version compiled into the test binary is `0.0.1` and an install directory counts as an instance
  only with that prefix (`paths.rs` `instance_id()`), so build B is the test binary copied with bytes
  appended (new SHA-256 → install id `0.0.1-<new sha16>`), published in a temp folder feed by a
  `0.0.1` manifest signed with `test-primary`, and the CLI runs with `DIVIDER_UPDATE_TEST_RUNNING=0.0.0`
  so `0.0.1` counts as newer (equal versions hand over, spec 009). A temp home runs build A (the
  unmodified binary, installed by the bootstrap) with a counting session and an extra old build in
  `bin/`. `divider update --check --from <feed>` → reports `0.0.1` available, installs nothing. Then
  `divider update --from <feed>` → exit 0, `bin/0.0.1-<new sha16>/` exists, B's daemon lists the
  session with unchanged id and program pid, `~/.local/bin/divider` repointed, builds outside the
  keep rules pruned. A tampered feed → exit 50, nothing installed — `crates/divider-cli/tests/local.rs`.
- [x] T039 [P] [US5] TUI notice per contracts/cli.md "TUI notice": hint-bar suffix from
  `check.json`, background refresh when older than 6 h and a source is set, silent failures;
  `insta` snapshots (with/without notice, narrow bar) — `crates/divider-cli/src/tui/`.

## Phase 9: Polish

- [x] T040 Update ADR-024 if the implementation diverged; M2 status line in docs/decisions.md;
  this quickstart's numbers — `docs/decisions.md`, `specs/013-auto-update/quickstart.md`.
- [x] T041 Checks: `cargo fmt --check`; `cargo clippy --all-targets -- -D warnings` for proto,
  core, client, cli, launcher, desktop (`--no-default-features`); `scripts/xwin.sh clippy -p
  divider-client -p divider-core -p divider-cli -p divider-desktop -p divider-launcher -- -D
  warnings`; tests of the touched crates; `scripts/release-test.sh`; `cargo deny check licenses`.
  `cargo deny` is not installed: licences reviewed from `cargo metadata` (research.md implementation decision 10).
- [x] T042 Owner artifacts per quickstart §1: preview releases in the order A < B < D < E < C — D
  with a file corrupted after signing, C with `--desktop-exe` = a program that exits at once;
  versions from successive commits (empty commits on a throwaway branch are fine; `release.sh`
  needs a clean tree); each feed folder
  a copy of the previous plus its release, and A's first-install zip — `artifacts/013/` (gitignored).
  D and C reuse B's and E's binaries (research.md implementation decision 18).

## Dependencies

- Setup T001–T003 → Foundational T004–T013.
- US2 (T014–T015) needs T006–T010. US3 launcher (T016–T017) needs T003 only.
- US1 (T018–T028) needs T009–T011, T013, T016 (T021 needs T019); T027 needs spec 011's Hosts view
  when merged; T026's vault line needs spec 010.
- US4 (T029–T032) needs T004 (version), T007 (keys.rs format); T032 needs T009.
- US6 (T033–T036) needs T004, T005; T036 needs T035.
- US5 (T037–T039) needs T009–T012, T033.
- Polish after all.

## Parallel opportunities

T002 ‖ T003; T005 ‖ T006 ‖ T007 ‖ T012 ‖ T013; T016 ‖ T014; T027 ‖ T022; T033 ‖ T029–T031;
T039 ‖ T037. The shared target dir forbids parallel *builds* of two checkouts, not parallel editing.

## MVP

US2 + US3 + US1 (Windows desktop updating from a folder) with US4's `publish` step: that alone
replaces the owner's manual copy. US5/US6 follow.
