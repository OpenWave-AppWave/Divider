# Tasks: This Computer as a Host (local macOS/Linux, WSL)

**Input**: `specs/006-local-host/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required (constitution V: parsers, transport/bootstrap, concurrency,
reconnect/resume).

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = no dependency on an unfinished task
and a different file.

## Phase 1: Setup

- [x] T001 Register new modules `hosts`, `local`, `wsl` in `crates/divider-client/src/lib.rs`;
  `crates/divider-cli/src/{target,keep}.rs` in `main.rs`; `[[test]] name = "local", harness =
  false` in `crates/divider-cli/Cargo.toml`.

## Phase 2: Foundational (blocks every story)

- [x] T002 [P] `HostAddress` (parse, Display, label), `HostEntry`, `hosts()`, `ssh_config_hosts` +
  `user_ssh_hosts` moved from the desktop with their test; parse tests for every row of
  contracts/hosts.md (`local`, `wsl:X`, `ssh:local`, `user@h`, empty/`-` names) —
  `crates/divider-client/src/hosts.rs`.
- [x] T003 [P] Shared stderr tail: move the reader loop into `StderrTail::capture(child)` used by
  every transport — `crates/divider-client/src/ssh.rs`.
- [x] T004 Generalise `Dialer::Ssh` into `Dialer::Host { transport, … }`; `Client::connect`
  dispatches on `HostAddress`; SSH path byte-for-byte unchanged (spec 002 e2e suite green) —
  `crates/divider-client/src/lib.rs`.
- [x] T005 Bootstrap: `HostBinary.path`; candidate `<client dir>/divider` for the local platform;
  `converse` gains `copy: bool` (fourth field `copy` + path line) and accepts `INSTALLED` right
  after the request; `hello_timeout: Option<Duration>`; unit tests for both and for the unchanged
  three-field request — `crates/divider-client/src/bootstrap.rs`.
- [x] T006 Bootstrap script: optional copy through `wslpath -u` + size + sha256 before `SEND`,
  fallback to `SEND` on any failure — `crates/divider-client/src/bootstrap.sh`.

**Checkpoint**: SSH behaviour unchanged; transports pluggable.

## Phase 3: User Story 1 — Local sessions on macOS and Linux (P1) 🎯 MVP

**Goal**: `divider new local …` starts a local daemon of the exact version without SSH; sessions
survive the client, terminal and app; reattach and status exact.
**Independent test**: quickstart §2 `tests/local.rs` local cases; quickstart §3 on the Mac.

- [x] T007 [US1] Local transport: `sh -s` in `$HOME`, `DIVIDER_LOCAL_HOST=1`, killed on drop, 30 s
  hello timeout, linger answered `no`; `local` on Windows → explanatory `Error::Io` naming WSL
  distros — `crates/divider-client/src/local.rs`, `crates/divider-client/src/lib.rs`.
- [x] T008 [US1] Proxy: user scope when `DIVIDER_LOCAL_HOST=1` and `XDG_RUNTIME_DIR` set (pure
  decision fn + unit test); daemon started without the terminal/session variables of
  contracts/transports.md — `crates/divider-core/src/proxy.rs`.
- [x] T009 [US1] `tests/local.rs` harness (`main` sets HOME/TMPDIR, runs tests in order, `--ignored`
  for long ones, kills daemons at the end) and cases: CLI `new local -d` returns, daemon survives
  in a session other than the caller's and in a `run-*.scope` cgroup when systemd is reachable;
  concurrent first connects → one install, one daemon; killed transport → exact resume (6 cycles;
  100 cycles ignored); killed daemon → lost sessions; status feed snapshot after reconnect and a
  hook report on the local host; SC-002 timing (session open with the daemon running < 500 ms,
  with a cold start < 2 s) — `crates/divider-cli/tests/local.rs`.

**Checkpoint**: US1 complete on Linux; macOS by the owner (quickstart §3).

## Phase 4: User Story 2 — WSL distros as hosts (P1)

**Goal**: `wsl:<name>` hosts through `wsl.exe`, installed via `/mnt` copy, kept awake by a keeper.
**Independent test**: fake-`wsl.exe` cases in `tests/local.rs`; quickstart §4 on Windows.

- [x] T010 [P] [US2] Distro listing: `wsl.exe --list --quiet` with `WSL_UTF8=1`, UTF-16LE/UTF-8
  decoding, helper distros hidden, `DIVIDER_WSL` override; unit tests (BOM, no BOM, UTF-8, CRLF,
  non-ASCII, docker/rancher/podman hidden, empty) — `crates/divider-client/src/wsl.rs`.
- [x] T011 [US2] WSL transport: command, `WSL_UTF8=1`, `CREATE_NO_WINDOW`, 60 s hello timeout with
  the contract message, stderr explanation decoded, copy step on; off Windows without
  `DIVIDER_WSL` → clear error — `crates/divider-client/src/wsl.rs`, `lib.rs`.
- [x] T012 [US2] Keeper spawn: detached, null stdio, Windows flags with breakaway retry; called after
  connect and after `create_session*` on WSL hosts — `crates/divider-client/src/wsl.rs`, `lib.rs`.
- [x] T013 [US2] `divider keep [--grace]`: lock, connect, 2 s polls, idle rule as a pure fn with unit
  tests — `crates/divider-cli/src/keep.rs`, `main.rs`.
- [x] T014 [US2] Fake bridge e2e: `divider hosts` decodes a UTF-16 list (non-ASCII, docker hidden);
  `connect wsl:Fake` installs through the copy (fake `wslpath` log) and, with `wslpath` failing,
  through SEND; a session runs; the keeper process is started and alive; `divider keep --grace 1`
  exits after its last session ends and holds the lock against a second keeper —
  `crates/divider-cli/tests/local.rs`.
- [x] T015 [P] [US2] Desktop job object allows breakaway (keeper survives a Divider PowerShell
  pane) — `crates/divider-desktop/src/terminal/process_windows.rs`.

## Phase 5: User Story 4 — Same CLI everywhere (P2)

**Goal**: host argument optional; `local`, `wsl:<name>`, SSH names; default to the session's host.
**Independent test**: unit tests of the resolution; e2e: `divider list` inside a local session.

- [x] T016 [US4] Host resolution (count rule, `DIVIDER_SOCKET` default, errors) as a pure fn with
  unit tests — `crates/divider-cli/src/target.rs`.
- [x] T017 [US4] Wire every command through it; `divider hosts` (+ `list` without host outside a
  session, JSON when piped); WSL progress note after 1 s — `crates/divider-cli/src/main.rs`.
- [x] T018 [US4] e2e: inside a local session `divider list` lists that host's sessions; outside, it
  prints the host list; `attach`-style commands without a host fail with the contract message —
  `crates/divider-cli/tests/local.rs`.

## Phase 6: User Story 3 — "This computer" in the desktop (P2)

**Goal**: host list order, local panes persistent on macOS/Linux, reopen, labels.
**Independent test**: xwin clippy + host clippy; quickstart §3.9 and §4.9 by the owner.

- [x] T019 [US3] `RemoteSource::attach_to(session)`; `detached_sessions(host)` helper; host labels;
  the host list from `divider_client::hosts()` — `crates/divider-desktop/src/remote.rs`.
- [x] T020 [US3] Host dialog (This computer, WSL, SSH, free text; New terminal / Reopen), "+ Shell"
  and start behaviour per contracts/desktop.md, notifications on errors —
  `crates/divider-desktop/src/ui/workspace.rs`, `crates/divider-desktop/src/ui/mod.rs`.
- [x] T021 [US3] Pane labels and the WSL "Starting WSL distro…" pill —
  `crates/divider-desktop/src/ui/pane.rs`.

## Phase 7: Polish

- [x] T022 Docs: ADR-015 in `docs/decisions.md`; CLI help text; research decisions taken during
  implementation (the `AGENTS.md` plan pointer is left to the integrator: agent-context update
  skipped).
- [x] T023 Verification: fmt; clippy -D warnings (proto/core/client/cli; desktop host + xwin);
  `cargo test` for those crates; `tests/local.rs -- --ignored` and the spec 002 long suite once.
- [x] T024 Artifacts: `artifacts/002` (all platforms, `divider-hosts`, `SHA256SUMS`), copy
  `divider-hosts` into `artifacts/001`, rebuild `artifacts/001/divider-desktop.exe`; delete
  release dirs.

## Dependencies

T001 → T002–T006 → T007–T009 (US1) → T010–T015 (US2, reuses the transport) ; T016–T018 (US4)
after T004; T019–T021 (US3) after T002 and T007; T022–T024 last. US1 is the MVP.

## Parallel opportunities

T002/T003, T010/T015, and the desktop phase (T019–T021) against the CLI phase (T016–T018).
