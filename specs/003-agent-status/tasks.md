# Tasks: Agent Status (OSC 7501, hooks, screen fallback)

**Input**: `specs/003-agent-status/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required (constitution V: parsers, state machines, concurrency, security).

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = no dependency on an unfinished task
and a different file.

**Status (2026-11-30)**: T001–T030 implemented and verified (see research.md "Live runs" and the
final report); T031 (artifacts) done after verification. Checkboxes below are left as the plan.

## Phase 1: Setup

- [ ] T001 Add `memchr = "2"` and `toml = { version = "1", default-features = false, features = ["std", "parse", "serde"] }` to `crates/divider-core/Cargo.toml`; create the
  module tree `crates/divider-core/src/status/{mod,scan,osc7501,records,rules,hooks,hub,fg}.rs`
  registered in `crates/divider-core/src/lib.rs`.

## Phase 2: Foundational (blocks every story)

- [ ] T002 [P] Wire types in `crates/divider-proto/src/rpc.rs`: `AgentState`, `BlockedKind`,
  `StatusSource`, `SessionStatus` (data-model.md Session status: every field, `Default` =
  unknown), `StatusRecord` (data-model.md Status record), `StatusDetail`, `StatusEntry`,
  `StatusSnapshot`, `RemovedNotice`, `ReportParams` + `ReportState`, `FocusParams`,
  `CreateOptions` (`#[non_exhaustive]`, default `hooks: true`), method names `status.*`,
  `session.focus`; `SessionInfo.status` with `#[serde(default)]`; round-trip and default tests.
- [ ] T003 [P] OSC 7501 report parser + base64 in `crates/divider-core/src/status/osc7501.rs`:
  rev 0.4 grammar, whitespace trim, malformed pairs skipped, last key wins, `state` required,
  `kind`/`progress` only where valid, `app` charset, id grammar (data-model.md Status record.id:
  segments, 8 levels, 128 bytes), `msg` 2732/2048 and `title` 256/192 limits, control characters
  → discard; tests for each rule.
- [ ] T004 [P] Record store in `crates/divider-core/src/status/records.rs`: replace per id, clear
  subtree / all, `app` inheritance, 256-record LRU eviction, drop working/blocked, roll-up
  blocked > error > working > done > idle with the most recent record of the top state; tests,
  including a memory bound: 256 maximum-size records stay under 1 MiB (SC-006).
- [ ] T005 Streaming scanner in `crates/divider-core/src/status/scan.rs` (contracts/pty-stream.md):
  in-place probe removal, holdback of ≤ 10-byte probe prefixes started in ground state, `flush`,
  events `Probe`, `Report(body)`, `Prompt`, `Reset`; DCS/SOS/PM/APC skipped; 4096-byte OSC cap;
  `memchr` in ground; tests: every split point of probe + DA1, probe inside other sequences not
  removed, oversized/flooded OSC, RIS, 133;A variants, throughput next to `vt_write`.
- [ ] T006 Tracker in `crates/divider-core/src/status/mod.rs`: program records + hook state +
  inferred state, freshness ranking (R5), turn (decision 1), seen/focus (R11), agent name (R7),
  exit/prompt/agent-end/RIS lifetimes, `summary()` → `SessionStatus`, `detail()` →
  `[StatusRecord]`, change detection; unit tests for each rule in data-model.md.
- [ ] T007 Status hub in `crates/divider-core/src/status/hub.rs`: publish/remove/subscribe/
  unsubscribe under one lock, snapshot notification before the subscribe response, per-connection
  dedup; test ordering with concurrent publishers.

**Checkpoint**: protocol types, parser, store, scanner, tracker and hub tested in isolation.

## Phase 3: User Story 1 — See which agent needs me (P1) 🎯 MVP

**Goal**: every session knows its agent's status from OSC 7501, answered probe, listed by the CLI.
**Independent test**: recorded Claude Code / omp / Codex / Pi / OpenCode streams through a real
session give working → blocked → working → done; probe answered once before DA1 with 0/1/2
clients; `divider list` shows status.

- [ ] T008 [US1] Session environment (R12) and `DIVIDER_SESSION`/`DIVIDER_SOCKET`; `Spawn` gains
  `env` and `exec` override; session test reads the environment back (FR-013) —
  `crates/divider-core/src/session.rs`, `crates/divider-core/src/server.rs`.
- [ ] T009 [US1] Owner thread: scanner before ring/emulator (gate accounting on the raw length),
  probe answer before `vt_write`, holdback flush timer and EOF flush, tracker updates from events,
  exit → lifetime, meta `status` update, coalesced publish to the hub (50 ms) —
  `crates/divider-core/src/session.rs`.
- [ ] T010 [US1] Foreground process name in `crates/divider-core/src/status/fg.rs` (Linux /proc,
  macOS `proc_pidpath`), polled by the owner (250 ms on output, 1 s tick); agent end clears
  working/blocked; tests: a foreground agent that exits clears working; a session program killed
  by a signal mid-turn clears working and shows the exit (spec edge case).
- [ ] T011 [US1] `status.get` answered by the owner (`Cmd::StatusGet`), `session.focus`
  (`Cmd::Focus`) → seen — `crates/divider-core/src/session.rs`, `crates/divider-core/src/server.rs`.
- [ ] T012 [P] [US1] Recorded streams in `crates/divider-core/src/status/testdata/` (claude,
  omp reduced from live recordings; codex, pi, opencode synthesized) and session tests replaying
  them through `printf`/`cat` sessions — `crates/divider-core/src/session/tests.rs`.
- [ ] T013 [US1] Probe session tests: answered once and before DA1 with no client (daemon emulator
  answers DA1), with one and two attached clients that answer DA1 and 7501 like a terminal; split
  across chunks; clients never see the probe — `crates/divider-core/src/session/tests.rs`.
- [ ] T014 [US1] Exact resume with status traffic: 7501 reports in testkit workloads, probes in the
  ssh e2e workload with `visible()` expectation — `crates/divider-core/src/testkit.rs`,
  `crates/divider-core/src/session/tests.rs`, `crates/divider-cli/tests/e2e.rs`.
- [ ] T015 [US1] CLI: `STATUS`/`AGENT` columns in `divider list`, `divider status [session]
  [--json]` (contracts/cli.md), `Band::Amber`; client `session_status` —
  `crates/divider-cli/src/main.rs`, `crates/divider-cli/src/status.rs`,
  `crates/divider-cli/src/term.rs`, `crates/divider-client/src/lib.rs`.
- [ ] T016 [US1] `divider attach` sets focus; client `Attachment::set_focused` re-sent after
  reattach — `crates/divider-client/src/lib.rs`, `crates/divider-cli/src/attach.rs`.

**Checkpoint**: US1 independently testable (session tests + `divider list/status`).

## Phase 4: User Story 2 — Live status for every client (P1)

**Goal**: subscribe without attaching; snapshot then ordered changes; re-snapshot after reconnect.
**Independent test**: e2e through sshd — subscriber sees each transition of three sessions in order
within 200 ms; after `kill_ssh` it receives a snapshot, then changes; turn increases per task.

- [ ] T017 [US2] Server: `status.subscribe`/`unsubscribe` via the hub, `status.removed` on kill,
  unsubscribe on disconnect — `crates/divider-core/src/server.rs`.
- [ ] T018 [US2] Client: `subscribe_status` → `StatusFeed`, `StatusEvent`, fan-out, first event a
  snapshot, re-subscribe after reconnect, unsubscribe when the last feed drops —
  `crates/divider-client/src/lib.rs`.
- [ ] T019 [US2] `divider status --follow` (JSON lines when piped) — `crates/divider-cli/src/status.rs`.
- [ ] T020 [US2] E2E: ordering, latency < 200 ms, reconnect snapshot, turn counter —
  `crates/divider-cli/tests/e2e.rs`.

## Phase 5: User Story 3 — Claude Code gaps filled by hooks (P2)

**Goal**: session-only hooks for Claude Code started as the program or from a shell; owner files
untouched; disableable globally and per session.
**Independent test**: fake `claude` sees `--settings <file>` via PATH, bash function (PATH
reordered) and absolute path; not with hooks off; hook command drives status; fake HOME tree
unchanged.

- [ ] T021 [US3] `crates/divider-core/src/status/hooks.rs`: install wrapper + settings at daemon
  start (`crates/divider-core/src/daemon.rs`), session env (PATH, `BASH_FUNC_claude%%`), argv
  injection, global `settings.toml` switch, hook JSON → `ReportParams` mapping (contracts/claude-hooks.md)
  with tests.
- [ ] T022 [US3] Server: `session.create` `hooks` option, `status.report` → `Cmd::Hook` with
  validation (message length, control chars, agent charset) — `crates/divider-core/src/server.rs`.
- [ ] T023 [US3] `divider hook claude` hidden command: stdin ≤ 1 MiB, blocking socket client,
  failures logged to the daemon log, exit 0 — `crates/divider-core/src/status/hooks.rs`,
  `crates/divider-cli/src/main.rs`.
- [ ] T024 [US3] `divider new --no-hooks`; client `create_session_with` —
  `crates/divider-cli/src/main.rs`, `crates/divider-client/src/lib.rs`.
- [ ] T025 [US3] Tests: wrapper/function/argv/no-hooks in real PTY sessions with a fake `claude`;
  fake HOME tree hash unchanged; e2e hook command → status with source hook —
  `crates/divider-core/src/session/tests.rs`, `crates/divider-cli/tests/e2e.rs`.

## Phase 6: User Story 4 — Inferred status for agents that do not report (P3)

**Goal**: Gemini CLI / Cursor agent status from screen rules, marked inferred, overridable live.
**Independent test**: annotated synthetic Gemini screens ≥ 90 % correct; a 7501 report stops
inference; an override file replaces the shipped rules without restart.

- [ ] T026 [US4] `crates/divider-core/src/status/rules.rs` + `rules/{gemini,cursor}.toml`:
  parse, validate, shipped + override dir (data-model.md Screen rule set: every field), 2 s mtime
  reload, matching; tests incl. annotated Gemini/Cursor screens and override reload.
- [ ] T027 [US4] `vt::screen_text` (plain text of the live screen) in `crates/divider-core/src/vt.rs`;
  owner: debounced inference (250 ms) for identified agents without reports —
  `crates/divider-core/src/session.rs`; session test: fake agent named `gemini` drawing screens,
  then a 7501 report stops inference.

## Phase 7: Polish & cross-cutting

- [ ] T028 [P] Update spec 002 contracts (`rpc-methods.md` seq meaning + pointer to 003,
  `client-api.md` pointer) and `docs/decisions.md` (ADR-014 status ownership) — docs only.
- [ ] T029 Live runs (ignored, `DIVIDER_LIVE=1`): claude and omp, no client and a terminal-like
  client attached; settings sha256 before/after — `crates/divider-cli/tests/live.rs`; results in
  research.md.
- [ ] T030 Verification: `cargo fmt --check`; clippy `-D warnings` for proto/core/client/cli;
  desktop clippy host `--no-default-features` and `scripts/xwin.sh`; `cargo test` for the four
  crates; ignored long tests once; measurements in research.md.
- [ ] T031 Artifacts: static musl aarch64/x86_64, macOS, `divider.exe`, `divider-hosts/`,
  SHA256SUMS into `$DIVIDER_ARTIFACTS/002/`, `divider-hosts` also into `$DIVIDER_ARTIFACTS/001/`;
  delete release dirs.

## Dependencies

- Phase 2 before all stories; T005–T007 depend on T002–T004.
- US1 (T008–T016) before US2 (needs publishing from T009) and US3/US4 (need the owner wiring).
- US3 and US4 are independent of each other and of US2.
- Polish last.

## Parallel examples

- Phase 2: T002, T003, T004 together (different files).
- US1: T012 (recordings) alongside T010/T011.
- After US1: US3 (hooks.rs, server create/report) and US4 (rules.rs, vt.rs) in parallel.

## Implementation strategy

MVP = Phases 1–3 (status from OSC 7501 with the daemon-owned probe, visible in `divider list`).
Then US2 (live feed, needed by 004/005), US3 (Claude Code hooks), US4 (inferred), polish.
