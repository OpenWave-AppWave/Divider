# Tasks: Agent-Native CLI (run, send, wait, read, helper trees, skill)

**Input**: `specs/004-agent-cli/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required (constitution V: parsers, queues, concurrency, security framing).

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = no dependency on an unfinished task
and a different file.

**Status (2026-11-30)**: T001–T023 implemented and tested (unit, session and `tests/local.rs`
end-to-end suites green). Not done in this run: T024 (ADR-017 and spec 002/003 contract
pointers), T025 (live SC-001 trials), the desktop xwin clippy and the long ignored resume tests
of T026, T027 (artifacts). Checkboxes below are left as the plan.

## Phase 1: Setup

- [ ] T001 Module skeletons registered: `crates/divider-proto/src/skill.rs` (in `lib.rs`),
  `crates/divider-core/src/settings.rs` (in `lib.rs`), `crates/divider-core/src/session/agent.rs`
  (child of `session.rs`), `crates/divider-cli/src/{agent.rs,skill.rs,links.rs}` (in `main.rs`).

## Phase 2: Foundational (blocks every story)

- [ ] T002 [P] Protocol in `crates/divider-proto/src/rpc.rs` (contracts/rpc.md): methods
  `session.send|keys|read|wait`; `SendParams`/`SendResult`, `KeysParams`/`KeysResult`,
  `ReadParams`/`ReadResult` (data-model.md Read snapshot), `WaitParams` (`WaitUntil`)/`WaitResult`
  (`WaitReason`) (data-model.md Pending wait); `CreateOptions.parent/outlive/report`
  (data-model.md Helper relation.parent, Helper relation.outlive); `SessionInfo.parent/outlive`
  (`serde(default)`, skipped when unset); codes `BLOCKED`=6, `EXITED`=7, `NOT_READY`=8,
  `DRAFT_PENDING`=9; round-trip/default tests incl. an older `SessionInfo` without the fields.
- [ ] T003 [P] `crates/divider-core/src/settings.rs`: `settings.toml` reader for
  `[status] claude_hooks` (moved from `status/hooks.rs`, callers updated) and `[helpers] reports`
  (data-model.md Settings); tests for defaults, both keys, a malformed file.
- [ ] T004 [P] `vt::plain_text(term, lines)` in `crates/divider-core/src/vt.rs`: screen only or
  last N lines of history + screen, unwrapped, trailing blank lines dropped, `incomplete` on the
  alternate screen or when N exceeds pruned history (research R6); tests in `vt/tests.rs`.
- [ ] T005 Owner wiring in `crates/divider-core/src/session.rs`: `Spawn.helper: Option<Helper>`
  and `Spawn.ended`; `Cmd::{Send, Keys, Read, Wait, Report}`; owner fields for the agent state;
  loop deadline includes `agent_deadline()`; `pump_agent()` after every command/tick; pending
  requests answered when the owner ends; `SessionInfo.parent/outlive` filled; existing `Spawn`
  constructions updated (`server.rs`, `session/tests.rs`, `session/tests/status.rs`).
- [ ] T006 `divider-client` in `crates/divider-client/src/lib.rs`: `send`, `keys`, `read`, `wait`
  (no client-side timeout; the daemon bounds every call), re-export the new types.

**Checkpoint**: protocol types, settings, plain text and owner plumbing compile and are tested.

## Phase 3: User Story 1 — Run, wait, read (P1) 🎯 MVP

**Goal**: start programs in sessions (foreground/background), wait for them, read them.
**Independent test**: `divider run --bg --name tests "…"`, `divider wait tests` (exit 11 with the
exit code), `divider read tests --lines 40` (plain text); foreground timeout → 124.

- [ ] T007 [US1] `session.read` in `crates/divider-core/src/session/agent.rs` (data-model.md Read
  snapshot) and dispatch in `crates/divider-core/src/server.rs`.
- [ ] T008 [US1] `session.wait` in `session/agent.rs`: resolution rules and order (research R5;
  data-model.md Pending wait.until, Pending wait.pattern, Pending wait.deadline), streaming
  plain-text window for `output`, killed/exited answers; dispatch in `server.rs` with param
  validation (`output` 1–1024 bytes, `timeout_ms` 1–86400000).
- [ ] T009 [US1] Session tests `crates/divider-core/src/session/tests/agent.rs`: read screen /
  history / alternate screen; wait `exited` with code, `output` across chunks (only after the wait
  started), `blocked`/`error`/`done` from OSC 7501 within 1 s (SC-002), no-status program waits for
  exit, `timeout`, kill answers pending waits.
- [ ] T010 [US1] CLI `run` (foreground terminal/non-terminal, `--bg`, `--timeout`, command
  splitting), `wait` (single), `read` (`--lines`, `--json`) in `crates/divider-cli/src/agent.rs`;
  verbs, `--host`, exit-code and JSON-error mapping in `crates/divider-cli/src/main.rs`
  (contracts/cli.md); unit tests for command splitting and code mapping.

## Phase 4: User Story 2 — Steer a running program (P1)

**Goal**: send text like a human, press keys, interrupt.
**Independent test**: send to a shell and to a fake agent (bracketed paste + Enter), blocked
refusal (exit 9), draft wait, keys in normal/application/kitty modes.

- [ ] T011 [US2] Draft counter (research R3; data-model.md Draft.typed) on owner input in
  `session/agent.rs`, fed from `Cmd::Input` in `session.rs`; unit tests (typing, backspace,
  Enter/Ctrl+C/Ctrl+U/Esc, kitty CSI u, pastes, terminal replies ignored).
- [ ] T012 [US2] Send queue (research R2; data-model.md Pending send.text, Pending send.force,
  Pending send.deadline): readiness, blocked/exited refusal, draft wait, `paste::encode`, Enter
  after 100 ms via the key encoder, `awaiting_turn` (data-model.md Pending send, 15 s expiry);
  `session.keys` with key-name parsing and `interrupt` (research R4) — `session/agent.rs`,
  dispatch + validation (text ≤ 64 KiB, `timeout_ms` ≤ 600000, 1–64 keys) in `server.rs`.
- [ ] T013 [US2] Session tests in `session/tests/agent.rs`: bracketed vs plain framing and
  stripped terminators, Enter kitty-aware, blocked refusal and `force`, draft wait then delivery
  after Enter, `DRAFT_PENDING`/`NOT_READY` after the limit, first task to 50 fake agents with
  random slow start-up delivered exactly once (SC-003), `wait` right after `send` waits for the
  new turn, keys encoding per mode.
- [ ] T014 [US2] CLI `send`, `keys`, `interrupt`, `run --task` (delivery result, exit 5) in
  `crates/divider-cli/src/agent.rs` and `main.rs`.

## Phase 5: User Story 3 — Helper trees and reports (P2)

**Goal**: helpers recorded, ended with their parent, reporting into the parent agent.
**Independent test**: helper under a parent in `list`; killing the parent ends the subtree within
3 s, an `--outlive-parent` helper survives; a helper's `done`/exit types one framed report into a
fake parent agent; `--no-report` types nothing.

- [ ] T015 [US3] Daemon in `crates/divider-core/src/server.rs`: validate `parent`, build
  `Helper` (reports channel unless `report: false` or settings off), subtree reaper (ended channel
  + `session.kill`) with BFS stopping at `outlive` (data-model.md Helper relation.outlive); unit
  test of subtree selection.
- [ ] T016 [US3] Reports in `session/agent.rs` (contracts/report.md; data-model.md Report.from,
  Report.text): helper-side trigger on effective-state change and exit, framing with limits and
  tag neutralising; parent-side one-pending-per-helper queue delivered through the send queue
  under the delivery conditions, dropped without an identified agent; unit tests for the text.
- [ ] T017 [US3] Session tests in `session/tests/agent.rs`: helper owner → parent owner report
  delivered once as a paste into a fake agent that is idle, held while it is working, replaced by
  a newer report, dropped for a non-agent parent.
- [ ] T018 [US3] CLI: `run` and `new` record the parent inside a session (no host), `--outlive-parent`,
  `--no-report`; `wait --children all|any`; `list` tree and JSON when piped — `agent.rs`,
  `main.rs`.

## Phase 6: User Story 4 — Teach any agent the tool (P2)

**Goal**: `divider --skill`, `divider skill install`, session-only skill for Claude Code.
**Independent test**: manual < 8 KB and every command in it parses; install idempotent; the
wrapper adds `--plugin-dir`.

- [ ] T019 [P] [US4] `crates/divider-proto/src/skill.rs`: `MANUAL` (`include_str!("skill.md")`),
  `skill_md()` with frontmatter, plugin files; `status/hooks.rs` writes `claude-plugin/` and the
  wrapper/argv injection add `--plugin-dir`; tests (frontmatter, wrapper text, argv).
- [ ] T020 [US4] CLI `--skill` (top-level flag), `skill install` with targets and the AGENTS.md
  section upsert in `crates/divider-cli/src/skill.rs`; tests: size < 8192, every `divider …` line
  in the manual's code blocks parses with `Cli::try_parse_from` (SC-006), install idempotence
  under a temp HOME, AGENTS.md section insert/replace.

## Phase 7: User Story 5 — Short name and machine-readable output (P3)

**Goal**: `dv` where free; `divider`/`dv` on every session's PATH; links in `~/.local/bin`.
**Independent test**: session `PATH` resolves `divider` and `dv` to the daemon binary; no `dv`
when another exists; links created only when `~/.local/bin` is on `PATH`, hint once otherwise.

- [ ] T021 [US5] Daemon `bin/` symlinks and session `PATH` (always first, agent-bin after it when
  hooks are on) in `server.rs` / `status/hooks.rs`; session test reading `command -v divider dv`.
- [ ] T022 [US5] `crates/divider-cli/src/links.rs`: `~/.local/bin` links / one-time hint (research
  R11), called inside sessions; tests under a temp HOME (on PATH, not on PATH, foreign file kept,
  other `dv` on PATH, stale link refreshed).

## Phase 8: Polish & cross-cutting

- [ ] T023 End-to-end tests in `crates/divider-cli/tests/local.rs` (real binary, private HOME):
  run fg/bg/timeout exit codes, send/keys/read/wait JSON and codes, helper tree in `ls`, subtree
  end ≤ 3 s with an outliving helper (SC-005), report into a fake parent agent, `--skill`.
- [ ] T024 [P] Docs: ADR-017 in `docs/decisions.md` (agent CLI and helper trees), spec 002/003
  contract pointers (`rpc-methods.md`, `status-rpc.md`, `claude-hooks.md` `--plugin-dir`), README
  CLI section.
- [ ] T025 Live SC-001 trials with `claude` and `omp` (agent reads only `divider --skill`,
  delegates a second opinion, waits, reads); results in research.md; clean up `~/.divider` test
  state.
- [ ] T026 Verification: `cargo fmt --check`; clippy `-D warnings` for proto/core/client/cli and
  desktop (host `--no-default-features`, `scripts/xwin.sh`); `cargo test` for the four crates;
  ignored long resume tests once.
- [ ] T027 Artifacts: rebuild `$DIVIDER_ARTIFACTS/002/` (all platforms, `divider-hosts/`,
  SHA256SUMS), copy `divider-hosts` into `$DIVIDER_ARTIFACTS/001/`, delete release dirs.

## Dependencies

- Phase 2 before all stories (T005 needs T002; T006 needs T002).
- US1 (T007–T010) first: read/wait are used by US2's and US3's tests.
- US2 (T011–T014) before US3 (reports are delivered through the send queue).
- US4 (T019–T020) and US5 (T021–T022) are independent of US2/US3 (T019 touches `hooks.rs`,
  coordinate with T021).
- Polish last.

## Parallel examples

- Phase 2: T002, T003, T004 together (different files).
- After T005: T019 (skill) alongside US1.
- T024 (docs) any time after the contracts are final.

## Implementation strategy

MVP = Phases 1–3 (run/wait/read). Then US2 (steering, first task), US3 (trees and reports), US4
(skill), US5 (PATH and links), polish with live trials and artifacts.
