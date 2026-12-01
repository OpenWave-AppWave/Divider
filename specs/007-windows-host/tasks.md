# Tasks: Native Windows Host

**Status (2026-12-01)**: T001–T029 implemented; T030–T032 (verification, artifacts, decisions)
per the final report. Checkboxes are left as the plan.

**Input**: `specs/007-windows-host/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required (constitution V: protocol, PTY lifecycle, bootstrap, security
boundary, parsers). Windows-only code: compile + clippy via `scripts/xwin.sh`; behaviour per
quickstart §3.

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = no dependency on an unfinished task
and a different file.

## Phase 1: Setup

- [ ] T001 Pin ConPTY: `scripts/conpty.sh <dest> <x64|arm64>` (download
  Microsoft.Windows.Console.ConPTY 1.25.261109001 into `$DIVIDER_ROOT/.dev/cache/conpty`, verify
  nupkg + file SHA-256, copy `conpty.dll`, `OpenConsole.exe`, `CONPTY-LICENSE.txt`) —
  `scripts/conpty.sh`.
- [ ] T002 Dependencies: `windows-sys` (Windows only) in `crates/divider-core/Cargo.toml` and
  `crates/divider-client/Cargo.toml` with the features of plan.md; `divider-core` for every
  platform in `crates/divider-cli/Cargo.toml` (dev-dependency with `testkit` too).

## Phase 2: Foundational (blocks every story)

- [ ] T003 `HelloResult.elevated` (`#[serde(default)]`), round-trip test with and without the
  field (data-model.md `HelloResult.elevated`) — `crates/divider-proto/src/rpc.rs`.
- [ ] T004 Drop `#![cfg(unix)]`; `paths::home_dir()` (`HOME` / `USERPROFILE`); `config_dir()` uses
  it — `crates/divider-core/src/lib.rs`, `crates/divider-core/src/paths.rs`.
- [ ] T005 [P] `Paths`: field `elevated`, `Paths::windows(sid, elevated)` giving the Windows layout
  (data-model.md `Paths.run`, `Paths.log`, `Paths.socket`, `Paths.elevated`), `from_env` per OS,
  `create` without modes on Windows, socket-length check Unix-only, `on_path` per OS; unit tests
  for both layouts — `crates/divider-core/src/paths.rs`.
- [ ] T006 `ipc.rs`: `Listener::bind/accept`, `split`, `connect` (async), `connect_blocking`; Unix =
  the current socket code; Windows = named pipe server/client per contracts/endpoint.md (SDDL,
  label, first instance, reject remote, busy retry, server identity check), token helpers
  (`user_sid`, `elevated`), `no_inherit_std_handles`; platform-independent `pipe_name` and
  `pipe_sddl` with unit tests (data-model.md "Local endpoint") — `crates/divider-core/src/ipc.rs`.
- [ ] T007 `daemon.rs`: `std::fs::File::try_lock`, detach per OS (contracts/endpoint.md), `alive`
  per OS, `ipc::Listener`; `other_daemons` hides `-admin` from unelevated daemons; tests adapted
  (lock exclusivity, others) — `crates/divider-core/src/daemon.rs`.
- [ ] T008 `server.rs`: serve any `ipc` stream (`ipc::split`), PATH joined with
  `std::env::join_paths`, Windows bin dir with hard links (copy fallback), `elevated` in hello —
  `crates/divider-core/src/server.rs`.
- [ ] T009 `Client::connect_with(Dial)` replaces `connect_unix`; export `BoxRead`, `BoxWrite`,
  `Dial`; migrate every caller to a closure over `divider_core::ipc::connect` — 
  `crates/divider-client/src/{lib,link}.rs`, `crates/divider-cli/src/{main,target,keep}.rs`,
  `crates/divider-cli/src/tui/{mod,app}.rs`, `crates/divider-cli/tests/{e2e,live}.rs`.
- [ ] T010 Unix regression gate: full `cargo test` for proto/core/client/cli green before any
  story (no behaviour change on Unix).

**Checkpoint**: `divider-core` compiles for `x86_64-pc-windows-msvc`; Unix unchanged.

## Phase 3: User Story 1 — Persistent native Windows sessions (P1) 🎯 MVP

**Goal**: `divider new local …` on Windows starts the exact-version daemon in the background;
sessions survive every window closing; reattach exact; the desktop opens daemon sessions only.
**Independent test**: quickstart §3.1.

- [ ] T011 [P] [US1] `conpty.rs`: pinned table (data-model.md "ConPTY bundle"), `verify(dir,
  expected)` with the two messages of contracts/sessions.md, `ensure()` cached (Windows); tests:
  ok, missing, damaged — `crates/divider-core/src/conpty.rs`.
- [ ] T012 [P] [US1] `session/terminator.rs`: `Terminator::new(pid)`, `hangup`, `kill` (Unix
  killpg; Windows job ported from the desktop with `KILL_ON_JOB_CLOSE | BREAKAWAY_OK`)
  (data-model.md "Session process tree") — `crates/divider-core/src/session/terminator.rs`.
- [ ] T013 [US1] `session.rs`: `SESSION_UMASK`/`umask` Unix-only, cwd from `home_dir()`, default
  shell `pwsh` → `powershell` on Windows (ported `windows_shell` with test), ConPTY `ensure()`
  before spawning on Windows, terminator replaces `signal`, `master: Option` so hangup can close
  the pseudo console — `crates/divider-core/src/session.rs`.
- [ ] T014 [US1] `proxy.rs`: shared `connect_or_start` over `ipc`; Unix pump unchanged; Windows
  async pump (tokio, explicit flush); timeout message with the Defender hint —
  `crates/divider-core/src/proxy.rs`.
- [ ] T015 [US1] `hooks.rs` compiles on Windows: `write_atomic` modes Unix-only, `run_hook` over
  `ipc::connect_blocking` — `crates/divider-core/src/status/hooks.rs`.
- [ ] T016 [P] [US1] Client bundles: `platform()` Windows rows, `local_platform()` on Windows,
  `HostBinary.parts`, `find_host_binary` for `windows-*` (three files, sibling/self, arm64 → x64
  fallback), install request `files` field (data-model.md `HostBinary.bytes`, `HostBinary.parts`,
  `HostBinary.id`); tests with temp dirs — `crates/divider-client/src/bootstrap.rs`.
- [ ] T017 [US1] Native local install: platform-independent `install(root, bin)` (temp dir +
  rename, concurrent winner accepted) with tests; Windows `dial` (spawn `proxy --stdio` with
  `CREATE_NO_WINDOW`, wait for `PROXY` 30 s) per contracts/bootstrap-windows.md; remove the
  interim Windows error — `crates/divider-client/src/local.rs`, `crates/divider-client/src/lib.rs`.
- [ ] T018 [US1] CLI: `daemon`, `proxy`, `hook` on every platform; `session_socket()` on every
  platform; `print_hosts` without the interim text (FR-009) — `crates/divider-cli/src/main.rs`,
  `crates/divider-cli/src/target.rs`.
- [ ] T019 [US1] Desktop: remove the local pane and its stack per contracts/desktop.md; adapt
  roster/workspace tests — `crates/divider-desktop/src/{ui,terminal,roster.rs}`,
  `crates/divider-desktop/Cargo.toml`.

**Checkpoint**: xwin clippy clean for core/client/cli/desktop; Linux suites green.

## Phase 4: User Story 2 — Faithful terminal stream on Windows (P1)

**Goal**: no start-up stall; interrupts reach the program; Claude Code reports status.
**Independent test**: quickstart §3.2, §3.3.

- [ ] T020 [P] [US2] Test: a session with no client gets answers to DA1 (`ESC[c`) and CPR
  (`ESC[6n`) written to its input (FR-004) — `crates/divider-core/src/session/tests.rs`.
- [ ] T021 [P] [US2] `ctrl+break` per contracts/sessions.md (Windows sequence; Unix refusal) with
  tests — `crates/divider-core/src/session/agent.rs`.
- [ ] T022 [P] [US2] Windows foreground: `leader` per OS, Toolhelp snapshot, ported
  `newest_descendant` + test, `.exe` stripped — `crates/divider-core/src/status/fg.rs`,
  `crates/divider-core/src/session.rs`.
- [ ] T023 [US2] Hooks on Windows per contracts/sessions.md (`windows` parameter so Linux tests
  cover it): bare `divider hook claude`, argv for `claude[.exe]`, PowerShell function for
  `pwsh`/`powershell`/default shell, bash function with `/` paths, no wrapper dir; tests for each
  case and for single quotes in paths — `crates/divider-core/src/status/hooks.rs`,
  `crates/divider-core/src/server.rs`.

## Phase 5: User Story 3 — Windows as a host over SSH (P2)

**Goal**: first connect from the Mac installs the Windows bundle over the same SSH connection with
cmd or PowerShell as the default shell; reconnect exact.
**Independent test**: quickstart §3.4; Linux: fake-`ssh` test.

- [ ] T024 [P] [US3] `bootstrap.ps1` per contracts/bootstrap-windows.md —
  `crates/divider-client/src/bootstrap.ps1`.
- [ ] T025 [US3] PowerShell command: strip + UTF-16LE + base64 (in-house encoder with RFC 4648
  vectors), remote command ≤ 8000 characters test; `converse` without writing a script for
  Windows; `HELLO` split so the dialer can see "ended before HELLO"; MINGW/MSYS/CYGWIN detection —
  `crates/divider-client/src/bootstrap.rs`.
- [ ] T026 [US3] `ssh::spawn` takes the remote command; dialer fallback `sh -s` → Windows per
  contracts/bootstrap-windows.md, remembered per client; tests against a fake `ssh` script:
  fallback after "not recognized", no fallback on exit 255, MINGW HELLO, Windows install
  conversation (request with `files`, payload bytes) — `crates/divider-client/src/{ssh,lib}.rs`.

## Phase 6: User Story 4 — Elevated sessions kept apart (P3)

**Goal**: an unelevated client never reaches an elevated daemon; elevated hosts are marked.
**Independent test**: quickstart §3.5.

- [ ] T027 [P] [US4] Elevation in `Paths::from_env` and the endpoint (done in T005/T006): test that
  elevated and normal layouts never share a pipe, run dir, lock or log — `crates/divider-core/src/paths.rs`.
- [ ] T028 [US4] `HostAddress::Local` label "This computer (administrator)" when elevated
  (`windows-sys` token check in the client); `divider hosts` and `divider connect` mark it; the
  desktop takes the label from `HostAddress` — `crates/divider-client/src/hosts.rs`,
  `crates/divider-cli/src/main.rs`, `crates/divider-desktop/src/remote.rs`.

## Phase 7: Polish & cross-cutting

- [ ] T029 ADR-019 (native Windows host) and roadmap note in `docs/decisions.md`; README/AGENTS
  only where they say Windows is not a host — `docs/decisions.md`.
- [ ] T030 Verification: fmt; clippy host (proto/core/client/cli, desktop `--no-default-features`);
  `scripts/xwin.sh clippy -p divider-core -p divider-client -p divider-cli -p divider-desktop -- -D
  warnings`; `cargo test` all crates; ignored 100-cycle tests (local, e2e) once.
- [ ] T031 Artifacts: `artifacts/002` (all platforms, `divider.exe` + ConPTY + licence,
  `divider-hosts` incl. `windows-x86_64` [+ `windows-aarch64` if disk allows], `SHA256SUMS`);
  `artifacts/001/divider-desktop.exe` + ConPTY + `divider-hosts`; delete release dirs.
- [ ] T032 Record decisions taken during implementation in research.md; mark tasks.

## Dependencies

Setup → Foundational (T003–T010) → US1 (T011–T019) → US2, US3, US4 (independent of each other;
US3's T026 needs T016) → Polish. Within US1: T011, T012 before T013; T016 before T017.

## Parallel examples

- After T006: T011, T012, T016 together (different files).
- US2: T020, T021, T022 together; T023 after T013.
- US3 T024 in parallel with US2.

## Implementation strategy

MVP = Phases 1–3 (local native sessions on Windows, desktop without the throw-away pane). Then
US2 (fidelity and hooks), US3 (SSH host), US4 (elevation marks; the separation itself lands with
the foundational endpoint). Commit at each phase boundary.
