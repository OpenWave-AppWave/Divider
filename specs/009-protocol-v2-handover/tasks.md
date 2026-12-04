# Tasks: Protocol v2 and Session Handover

**Input**: `specs/009-protocol-v2-handover/` — plan.md, spec.md, research.md, data-model.md,
contracts/, quickstart.md. **Tests**: required (constitution V: protocol encoding and version
negotiation, PTY lifecycle, reconnect/resume without gaps or duplicates). Windows-only code:
compile + clippy via `scripts/xwin.sh`.

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = different file, no dependency on an
unfinished task.

## Phase 1: Setup

- [ ] T001 Nothing to install: no new dependency (research R10). Confirm `libc` features cover
  `memfd_create`, `waitid`, `poll`, `execv` on Linux and macOS targets (compile check in T040).

## Phase 2: Foundational — protocol v2 (blocks every story)

- [ ] T002 [P] Frame kinds 8–11 (`StreamOpen`, `StreamData`, `StreamCredit`, `StreamClose`),
  encode/decode with truncation checks; `Priority::Bulk`; 5-level `SendQueue`; tests: round trip
  of every kind, truncated payloads, unknown kind 12, Bulk drains last — `crates/divider-proto/src/frame.rs`.
- [ ] T003 [P] `stream.rs`: limits, close codes, `SendCredit`, `RecvWindow` (received beyond
  credit → error; grants ≥ 64 KiB or when drained; outstanding ≤ window); tests —
  `crates/divider-proto/src/stream.rs`.
- [ ] T004 `rpc.rs`: `PROTOCOL_VERSION = 2`, `MIN_PROTOCOL = 1`, `negotiate(client) ->
  Option<u32>`, `capability` constants, `HelloParams.capabilities`, `HelloResult.{capabilities,
  lineage}`, `SessionInfo.instance`, `HandoverParams`, method `daemon.handover`, codes 10–12;
  tests: v1 JSON decodes into v2 types and back without new fields — `crates/divider-proto/src/rpc.rs`.
- [ ] T005 Daemon negotiation: per-connection `protocol` and `caps`; accept 1..=2; answer
  capabilities and lineage; never send kinds ≥ 8 to protocol-1 connections; refuse stream frames
  without `streams`; tests (in-process daemon): protocol-1 hello works, v2 hello lists
  capabilities — `crates/divider-core/src/server.rs`.
- [ ] T006 Client negotiation: send protocol 2 + capabilities; on `PROTOCOL_MISMATCH` repeat
  with protocol 1; keep attachments across reconnect when `lineage` matches (else spec 002 rule);
  test with a fake protocol-1 daemon — `crates/divider-client/src/lib.rs`.

## Phase 3: US3 — Streams (P2, infrastructure for the rest of M2)

- [ ] T007 [US3] Daemon stream table per connection: open (refuse unknown kind / bad window →
  REFUSED), route data/credit/close, credit checks (ERROR on violation), forget on both END or
  abort, cancel all on disconnect; `StreamIo` (`send` waits for credit, `recv` grants credit,
  `finish`, `abort`); kinds registry, test-only registration behind `testkit` —
  `crates/divider-core/src/streams.rs`, `crates/divider-core/src/server.rs`.
- [ ] T008 [US3] Client streams: ids from 1, `open_stream`, `Stream::{send, recv, finish,
  cancel}`, Bulk/Control priorities, credit grants, failure on disconnect —
  `crates/divider-client/src/stream.rs`, `crates/divider-client/src/link.rs`, `crates/divider-client/src/lib.rs`.
- [ ] T009 [US3] Test kinds `test.echo`, `test.source`, `test.sink` in testkit; tests against an
  in-process daemon: echo round trip, 64 MiB source with credit (receiver pauses → sender stops),
  cancel from each side, 1,000 open/cancel cycles leave the table empty, terminal echo latency
  with a running source (SC-004), oversized/over-credit data → ERROR and the daemon lives —
  `crates/divider-core/src/testkit.rs`, `crates/divider-cli/tests/local.rs`.

## Phase 4: US1 — Handover on Linux/macOS (P1) 🎯

- [ ] T010 [US1] serde for `Tracker`, `Records`, `Record`, `Fields`, `Simple`, `Scanner`;
  round-trip test of a tracker with records, hook state, turn — `crates/divider-core/src/status/*.rs`.
- [ ] T011 [US1] Unix PTY helpers: `AdoptedMaster` (MasterPty: resize, size, reader/writer dups,
  `process_group_leader`, raw fd), stoppable poll reader (wake pipe), `wait_exit(pid)` with
  `WNOWAIT`, `reap(pid)` — `crates/divider-core/src/session/pty.rs`.
- [ ] T012 [US1] Session owner: input channel with flush marker; reader stop → `ReaderStopped`;
  waiter via T011 (owner reaps); `Freeze` (finish pending Enter, answer queued sends and waits
  with `HANDOVER`, flush input, stop reader, take `SessionState`), `Thaw`, `Release`;
  `Session::restore(state, master, …)`; tests: freeze → restore in-process from a dup of the
  master keeps ring, screen (testkit `assert_same`), status, exit status of a program that exits
  while frozen; thaw continues output with no gap — `crates/divider-core/src/session.rs`,
  `crates/divider-core/src/session/agent.rs`, `crates/divider-core/src/session/tests/handover.rs`.
- [ ] T013 [US1] Handover state codec (header JSON + byte sections, format 1), memory file
  (memfd / unlinked file), `check(fd)`; tests: round trip, truncated/garbled → error —
  `crates/divider-core/src/handover.rs`.
- [ ] T014 [US1] Orchestration in the daemon: `daemon.handover` validation (instance format, exe
  path, version rule, one at a time), pause accept and frames, freeze all (incl. dying sessions),
  write state, run `--check-handover`, commit (reply, drain connections, pid/sessions files,
  clear CLOEXEC, exec) or roll back (thaw, resume); `--resume`: restore, lock retry, log, bind +
  inherited listeners, lineage; `Daemon::serve` over several listeners —
  `crates/divider-core/src/handover.rs`, `crates/divider-core/src/server.rs`,
  `crates/divider-core/src/daemon.rs`, `crates/divider-core/src/ipc.rs`.
- [ ] T015 [US1] CLI: hidden `daemon --resume <fd>` and `daemon --check-handover <fd>` —
  `crates/divider-cli/src/main.rs`.
- [ ] T016 [US1] Proxy: start lock, handover attempt over the other running instances (blocking
  hello + `daemon.handover`), wait for own endpoint, else start daemon; move the blocking `call`
  helper from hooks to ipc — `crates/divider-core/src/proxy.rs`, `crates/divider-core/src/ipc.rs`,
  `crates/divider-core/src/status/hooks.rs`.
- [ ] T017 [US1] Client: `HANDOVER` retry for `send_text` and `wait_session` once a new link is up —
  `crates/divider-client/src/lib.rs`.
- [ ] T018 [US1] Version rule unit tests (`0.0.1` vs `0.0.1`, `0.1.0` > `0.0.9`, garbage refused) —
  `crates/divider-core/src/daemon.rs`.
- [ ] T019 [US1] E2E over sshd: build 2 = binary + appended bytes; sessions (counter via fifo
  workload, OSC 7501 fake agent, helper, signal trap); attached client; connect build 2; assert
  ids, pids, no signal, screens, status/turn, helper parent, attached client exact vs reference,
  daemon pid runs build 2, build 1 not in `other_daemons`, CLI inside a session works, new session
  works; handover time with 10 busy sessions printed and asserted < 3 s in optimised builds
  (SC-002); ignored: 5 chained handovers (SC-003) — `crates/divider-cli/tests/e2e.rs`.
- [ ] T020 [US1] E2E on the local host (same checks, local transport) —
  `crates/divider-cli/tests/local.rs`.
- [ ] T021 [US1] E2E: concurrent first connects of build 2 (one handover, one daemon) and a
  failed check (state rejected) leaving build 1 serving — `crates/divider-cli/tests/e2e.rs`.

## Phase 5: US2 — Sessions of daemons that cannot hand over (P1)

- [ ] T022 [US2] Relay connection: async client (hello with fallback, request ids, pending map,
  frame pump), id mapping, own-session filter, list refresh (debounced on status, every 2 s),
  status republish, route table for channels, removal on disconnect —
  `crates/divider-core/src/relay.rs`.
- [ ] T023 [US2] Server integration: `list` merges relayed sessions; session requests on relayed
  sessions forwarded; `Route::{Local, Relayed}` for channels (input, ack, resize, focus, detach);
  `create` with a relayed parent refused; discovery task (start + 5 s, same elevation) —
  `crates/divider-core/src/server.rs`.
- [ ] T024 [US2] Tests: two in-process daemons — relayed list (marked, mapped ids, no duplicates
  in mutual relay), attach + input + exact resume through the relay, status through the relay,
  kill through the relay, relay connection lost → sessions removed —
  `crates/divider-core/src/relay/tests.rs`.
- [ ] T025 [US2] Ignored e2e: a protocol-1 daemon binary (`DIVIDER_V1_BIN`) is relayed —
  `crates/divider-cli/tests/local.rs`.

## Phase 6: US4 — Compatibility (P2)

- [ ] T026 [US4] Tests: protocol-1 client against the v2 daemon (list, create, attach with
  replay, status subscribe, send/read, layout) — never receives kinds ≥ 8; unknown capability
  ignored — `crates/divider-core/src/server.rs` tests or `crates/divider-cli/tests/local.rs`.

## Phase 7: Polish

- [ ] T027 Spec 002 protocol contract: pointer to protocol v2; AGENTS.md agent context points at
  009 plan — `specs/002-daemon-ssh-reattach/contracts/protocol.md`, `AGENTS.md`.
- [ ] T028 ADR-020 and M2 status in `docs/decisions.md`.
- [ ] T029 Verification: fmt, clippy -D warnings (proto/core/client/cli; desktop host
  `--no-default-features`; xwin for Windows), cargo test all crates, long ignored tests once
  (local + ssh 100 cycles, concurrent installs, chained handovers).
- [ ] T030 Artifacts: rebuild `artifacts/002` (Linux/macOS/Windows x64+arm64 with ConPTY,
  divider-hosts, SHA256SUMS), copy divider-hosts into `artifacts/001`, delete release dirs.

## Dependencies

Phase 2 before all. US3 (T007–T009) independent of US1/US2. US1: T010–T013 → T014 → T015–T016 →
T019–T021; T017 any time after T006. US2: T022 → T023 → T024–T025 (needs T005 negotiation).
US4 after T005/T006. Polish last.

## Implementation strategy

Protocol first (it fixes the wire), then handover (P1, highest risk, needs the e2e harness), then
relay (P1, Windows path), then streams' client side and polish. Commit at phase boundaries.
