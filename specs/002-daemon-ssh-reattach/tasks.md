# Tasks: Daemon, SSH Bootstrap and Reattach Spike

**Input**: Design documents from `specs/002-daemon-ssh-reattach/`

**Prerequisites**: plan.md, spec.md, research.md, data-model.md, contracts/, quickstart.md

**Tests**: required by constitution V (protocol, PTY lifecycle, reconnect without gaps/duplicates,
SSH bootstrap) and by the spec's independent tests; test tasks are included per story.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: can run in parallel (different files, no dependency on an unfinished task)
- **[Story]**: user story from spec.md (US1–US5)

## Phase 1: Setup

- [X] T001 Create the crates `crates/divider-proto`, `crates/divider-core`, `crates/divider-client`, `crates/divider-cli` with their own `Cargo.toml` (no root edits; dependencies per research.md R9)
- [X] T002 Pin `ghostty-vt = "=0.9.0+ghostty-vt.1.0.1"` in `crates/divider-core/Cargo.toml` and confirm the Zig source build on the VPS (research.md R2)

## Phase 2: Foundational (blocks every story)

- [X] T003 [P] Frame codec with 1 MiB cap, 7 kinds, big-endian header and `SendQueue` priority drain in `crates/divider-proto/src/frame.rs` with tests (contracts/protocol.md)
- [X] T004 [P] JSON-RPC 2.0 `Message`, error codes, method names and param/result types in `crates/divider-proto/src/rpc.rs` with tests (contracts/rpc-methods.md; data-model.md Session.name, Session.cols/rows, Attachment.channel)
- [X] T005 [P] Resume ring indexed by output position in `crates/divider-core/src/ring.rs` with tests (data-model.md Session.seq, Session ring 4 MiB)
- [X] T006 [P] Daemon paths, instance id and `sun_path` check in `crates/divider-core/src/paths.rs` with tests (data-model.md Host files, Daemon.instance)
- [X] T007 VT snapshot (`vt_snapshot`, `new_terminal` with 10,000 lines / 24 MiB / continuation) in `crates/divider-core/src/vt.rs` (research.md R1; data-model.md Session emulator)
- [X] T008 Test kit: workloads, comparable terminal state, `assert_same` in `crates/divider-core/src/testkit.rs` (feature `testkit`)
- [X] T009 Snapshot fidelity tests (blank, alternate screen + primary history, mid-sequence cuts, 10,000 lines, random cuts; long variant) in `crates/divider-core/src/vt/tests.rs`

**Checkpoint**: protocol and snapshot proven; stories can start.

## Phase 3: User Story 1 — Work survives disconnect (P1) 🎯 MVP

**Goal**: sessions run in a detached daemon that survives the SSH connection and logout.

**Independent test**: start a long program, kill the client's `ssh`, the program keeps running and
finishes correctly; two simultaneous first connects start one daemon.

- [X] T010 [US1] Session owner thread, PTY reader gate, writer, waiter, exit/kill handling in `crates/divider-core/src/session.rs` (data-model.md Session.state, Session.exit_code, Session.last_activity_ms)
- [X] T011 [US1] Daemon server: connections, send queue, JSON-RPC dispatch, hello with protocol check and lost/other daemons in `crates/divider-core/src/server.rs` (data-model.md Daemon.lost_sessions, Daemon.other_daemons)
- [X] T012 [US1] Detach (double fork, setsid, SIGHUP ignored, log), `flock`, pid, socket bind in `crates/divider-core/src/daemon.rs` with lock tests (data-model.md Daemon.instance)
- [X] T013 [US1] Stdio proxy: connect or start the daemon (systemd-run scope when lingering), `DIVIDER1 PROXY` marker, unbuffered copy in `crates/divider-core/src/proxy.rs`
- [X] T014 [US1] Client link: framed I/O over any byte stream, request map, channel routing, ping (5 s / 5 s / 5) in `crates/divider-client/src/link.rs`, with a paused-clock test that 5 missed pongs close the link (FR-012)
- [X] T015 [US1] `Client` with supervisor: connect, reconnect with backoff, re-attach from last position, `ConnectionState` in `crates/divider-client/src/lib.rs` (contracts/client-api.md)
- [X] T016 [US1] Throwaway sshd harness (config, host key, authorized_keys with per-test HOME, ssh_config) in `crates/divider-cli/tests/sshd/mod.rs`
- [X] T017 [US1] E2E: kill `ssh` while a program runs → it keeps running and the client reconnects; concurrent first connects → one install, one daemon; daemon killed with `SIGKILL` → next connect reports the lost sessions (spec edge case: host reboot), in `crates/divider-cli/tests/e2e.rs`

**Checkpoint**: MVP — sessions survive disconnects.

## Phase 4: User Story 2 — Reattach with a perfect screen (P1)

**Goal**: attach shows the exact screen + 10,000 lines, then live output without gaps or duplicates.

**Independent test**: random disconnects over recorded workloads, final screen and history equal to
a reference emulator, 100 times.

- [X] T018 [US2] Attach with replay-or-snapshot, credit window and lagged catch-up, size policy and resize notices in `crates/divider-core/src/session.rs` (data-model.md Attachment.sent, Attachment.acked, Attachment.size, Attachment.visible)
- [X] T019 [US2] Session tests: query answering while detached, exited session, size policy, stalled client, reattach exactness (fast + long), kill, in `crates/divider-core/src/session/tests.rs`
- [X] T020 [US2] Client attach: snapshot reassembly, contiguity check (gap → reconnect, overlap trimmed), acks every 64 KiB, `AttachEvent` stream in `crates/divider-client/src/link.rs` and `crates/divider-client/src/lib.rs` (data-model.md Attachment.last_seq)
- [X] T021 [US2] E2E reattach exactness through sshd with killed connections at random points (fast subset + `--ignored` 100 cycles) stalled client (program not slowed, catch-up by snapshot), daemon RSS ≤ idle + 32 MiB per flooded session (FR-009, SC-006, SC-008), reattach < 1 s and connect < 2 s on localhost (SC-003, SC-004) in `crates/divider-cli/tests/e2e.rs`

## Phase 5: User Story 3 — Zero-install first connect (P2)

**Goal**: the client installs its exact version over the same connection and opens a session.

**Independent test**: empty home → one connect → one installed version.

- [X] T022 [US3] Bootstrap script (`HELLO`, install with temp file, sha256, atomic rename, linger question, `exec proxy`) in `crates/divider-client/src/bootstrap.sh` (contracts/bootstrap.md; data-model.md Host.platform, Host.kill_user_processes, Host.linger)
- [X] T023 [US3] Bootstrap driver: platform mapping, host binary lookup, sha256, lockstep conversation, linger prompt in `crates/divider-client/src/bootstrap.rs` with parser tests
- [X] T024 [US3] Spawn `ssh` (args, env, Windows `CREATE_NO_WINDOW`, stderr tail) in `crates/divider-client/src/ssh.rs`
- [X] T025 [US3] E2E: fresh install, no re-transfer, interrupted transfer recovers, keep-alive question asked and respected with a fake `loginctl` on the test PATH (FR-005), unsupported platform message, in `crates/divider-cli/tests/e2e.rs`

## Phase 6: User Story 4 — Authentication without friction (P2)

**Goal**: prompts shown by the client; password kept in memory only.

**Independent test**: password-only account, reconnect without a second prompt.

- [X] T026 [US4] Askpass server (loopback TCP + token, classification, in-memory password cache with wrong-password eviction) and helper (`askpass_main`) in `crates/divider-client/src/askpass.rs` with tests
- [X] T027 [US4] E2E: askpass helper round trip through a real `ssh` prompt (passphrase-protected key) in `crates/divider-cli/tests/e2e.rs`

## Phase 7: User Story 5 — Session management (P3)

**Goal**: CLI to connect, list, create, attach, detach, rename, kill.

**Independent test**: create three, list, kill one, detach another, list again.

- [X] T028 [US5] CLI commands and output in `crates/divider-cli/src/main.rs`
- [X] T029 [US5] Detach key filter (`Ctrl+\` once detaches, twice sends one) in `crates/divider-cli/src/detach.rs` with tests
- [X] T030 [US5] Local terminal: raw mode, Windows VT input, size polling, prompts while attached in `crates/divider-cli/src/term.rs` and attach loop in `crates/divider-cli/src/attach.rs`
- [X] T031 [US5] E2E: CLI list/new/rename/kill/detach and the detach key through a PTY in `crates/divider-cli/tests/e2e.rs`

## Phase 8: Polish & cross-cutting

- [ ] T032 `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` for the four crates
- [ ] T033 `cargo xwin clippy --target x86_64-pc-windows-msvc -p divider-client -p divider-cli -- -D warnings`
- [ ] T034 Release builds: static musl aarch64/x86_64 (`cargo zigbuild`), `divider.exe` (`cargo xwin`), macOS attempt; copy to `$DIVIDER_ARTIFACTS/002/` with `divider-hosts/` layout and `SHA256SUMS`
- [ ] T035 Update `quickstart.md` (macOS build result, verified commands) and `research.md` (results, open risks)

## Dependencies & execution order

- Phase 1 → Phase 2 → stories. US1 needs T014–T015 (client) and T022–T024 (bootstrap) for its e2e
  test, so in practice: T014/T015 → T022–T024 → T016 → T017, T021, T025, T027, T031.
- US2 core work (T018–T019) is independent of the client; T020 depends on T014.
- US5 (T028–T031) depends on the client API (T015, T020).
- Polish after all stories.

## Parallel opportunities

- T003–T006 (different files). T022 (shell script) ‖ T026 (askpass) ‖ T029 (detach filter).
- E2E tests share one file and run after the client and CLI exist.

## Implementation strategy

MVP = US1 + US2 (both P1: survive and reattach). Then US3 (bootstrap is already needed by the e2e
path), US4, US5. Commit at each phase boundary.

## Analysis (/speckit-analyze, 2026-11-30)

| ID | Category | Severity | Finding | Resolution |
|---|---|---|---|---|
| A1 | Coverage | HIGH | FR-005 (keep-alive offer) had no test; the VPS has `KillUserProcesses=no`. | T025 adds a fake `loginctl` on the test PATH. |
| A2 | Coverage | HIGH | FR-012 (dead link ≤ 45 s) had no test. | T014 adds a paused-clock ping test. |
| A3 | Coverage | MEDIUM | SC-003/004/006/008 (timing, memory) unmeasured. | T021 measures them on localhost (indicative; the owner's link is in quickstart). |
| A4 | Coverage | MEDIUM | Edge case "host reboot → previous sessions reported lost" untested. | T017 kills the daemon with SIGKILL and checks `lost_sessions`. |
| A5 | Consistency | MEDIUM | ADR-002 names `~/.divider/run/d.sock`; the plan uses a per-instance run dir. | Recorded as owner-away decision 1 in research.md; contracts and data model use the per-instance path. |
| A6 | Ambiguity | LOW | "Detach" in FR-006 vs the `Ctrl+\` key: both exist. | `divider detach HOST S` detaches every client (rpc `session.detach {session}`); the key detaches the local client. |
| A7 | Coverage | LOW | "Disk full during install" not automated. | The script checks every step and removes the temp file; left to manual review (no safe way to fill a disk on the VPS). |
| A8 | Constitution | — | No violations; dependency list justified (research.md R9). | — |

No CRITICAL findings; HIGH findings are resolved in the tasks above.
