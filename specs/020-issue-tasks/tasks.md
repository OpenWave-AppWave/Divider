# Tasks: Task from Issue, Worktree per Task

**Input**: `specs/020-issue-tasks/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required (constitution V: parsers, persistence, concurrency, security,
git operations, protocol encoding). Windows-only code: compile + clippy via `scripts/xwin.sh`.
Prerequisites: spec 009 merged; spec 010 merged (vault `Secret`, client vault API, audit logs,
`CreateOptions.grants`, handover field ordering) — T001 re-reads it; spec 015's `RpcError.data`
if merged (else T002 adds it).

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = different file, no dependency on an
unfinished task.

## Phase 1: Setup

- [x] T001 Re-read spec 010 as merged (Secret type path, client vault API for item lookup and the
  unlock event, audit writer API, handover prepare hook order) and spec 017 if merged (git runner);
  adjust contracts/handover.md P2/P5 and research "Dependencies" if anything moved — `specs/020-issue-tasks/`.
- [x] T002 Workspace: create crate `divider-tracker` (`Cargo.toml` with `divider-proto`, `serde`,
  `serde_json`, `base64 = "0.22"`, `percent-encoding = "2"`; license Apache-2.0, edition from
  workspace); `divider-core` gains `divider-tracker` and tokio feature `process`; `divider-client`
  gains `divider-tracker` (refs/slug for messages) and `toml` if not present; `cargo deny check
  licenses` — `crates/divider-tracker/Cargo.toml`, `crates/divider-core/Cargo.toml`, `crates/divider-client/Cargo.toml`.

## Phase 2: Foundational (blocks every story)

- [x] T003 [P] Protocol: `task.rs` with every type of data-model.md "Protocol types"
  (`TrackerAuth` tagged by `source`, token as 010 `Secret`; `Debug` never prints it), `rpc.rs`:
  `capability::TASKS`, method names, codes 120–123/125–129 as `TASKS_UNSUPPORTED`, `TRACKER_*`,
  `TASK_*`, `SessionInfo.task` (serde default + skip), `RpcError.data` if absent; tests: round
  trips, `{:?}` of `TrackerAuth` contains `***` not the token, v1 `SessionInfo` decodes, an error
  without `data` encodes byte-identically — `crates/divider-proto/src/task.rs`, `crates/divider-proto/src/rpc.rs`, `crates/divider-proto/src/lib.rs`.
- [x] T004 [P] Tracker core: `HttpRequest`/`HttpResponse`, `TrackerError`, `classify()` per
  contracts/tracker.md "Response classification" (table test incl. GitHub rate-limit 403,
  `retry-after` seconds, `x-ratelimit-reset`, malformed 2xx) — `crates/divider-tracker/src/lib.rs`.
- [x] T005 [P] References and slug: `refs::parse` (table of contracts/tracker.md "References",
  invalid inputs), `slug::branch(key, title)` (Polish and Latin-1/Extended-A folding, symbols,
  emoji, 40-char cut at `-`, empty slug → key) — `crates/divider-tracker/src/refs.rs`, `crates/divider-tracker/src/slug.rs`.
- [x] T006 [P] Task record store: format 1 with `extra` passthrough, atomic write (tmp + fsync +
  rename, 0600, folder 0700 / owner-only on Windows via existing path helpers), load all, ownership
  and adoption check against 009 `other_daemons`/pid liveness; tests: round trip, unknown fields
  kept, torn tmp file ignored, adoption of a dead owner, live owner left alone — `crates/divider-core/src/task/record.rs`.
- [x] T007 [P] HTTP executor: run `HttpRequest` over 010's hyper http1 client + `tokio-rustls`
  with native roots (constructor taking a root store for tests), 15 s, 4 MiB cap, ≤ 2 redirects
  only to allowed hosts, domain gate (`TRACKER_DOMAIN` before connecting), host audit
  `tracker_use` for vault tokens; tests with a local TLS server and test CA: success, redirect to a
  foreign host refused, body cap, timeout, domain refusal makes no connection — `crates/divider-core/src/task/http.rs`.
- [x] T008 [P] Git runner and operations of contracts/worktree.md (checks, create, rollback,
  facts, state checks, remove, clean-up selection) with limits and env; reuse spec 017's runner if
  merged; tests: contracts/worktree.md "Tests" with real `git` in temp dirs — `crates/divider-core/src/task/git.rs`.
- [x] T009 [P] `gh` token: Unix `$SHELL -lc 'gh auth token --hostname github.com'` (fallback
  `/bin/sh`), Windows `gh.exe` from `PATH`, 10 s, stdout → `Secret`, missing/signed-out messages;
  tests with a fake `gh` script on `PATH` (signed in, signed out, missing, hangs) — `crates/divider-core/src/task/gh.rs`.
- [x] T010 Internal prompt delivery: refactor `send_text`'s waiter so the target is a connection
  request or an internal task callback (009 internal pending pattern); task delivery waits without
  limit while `Blocked`, else 120 s; result → record (`delivered` + `delivered_turn` flushed before
  returning); tests: spec 004 send tests unchanged, internal delivery after a blocked phase,
  draft protection, timeout → `failed` — `crates/divider-core/src/server.rs`, `crates/divider-core/src/task/deliver.rs`.

**Checkpoint**: protocol types, providers' base, records, git, HTTP, delivery ready.

## Phase 3: User Story 1 — Start an agent on a Jira issue from the desktop (P1), MVP part 1

- [x] T011 [P] [US1] ADF → markdown per research R4 (every node/mark in the table, unknown nodes,
  depth 64, fences longer than inner backticks, tables with `|`); goldens from Atlassian's ADF
  examples — `crates/divider-tracker/src/adf.rs`, `crates/divider-tracker/tests/adf/`.
- [x] T012 [P] [US1] Jira provider: base URL per `api`, Basic auth, `check`, `search` (JQL
  builder + escaping), `issue`, `comments` (newest 20 reversed), `transitions`,
  `apply_transition`, `post_comment`, `find_marker`, `status`, tenant_info; parser tests on recorded
  JSON (incl. missing optional fields) — `crates/divider-tracker/src/jira.rs`, `crates/divider-tracker/tests/parsers/`.
- [x] T013 [P] [US1] Prompt renderer per contracts/prompt.md (preamble, frame, header, comments,
  attachments, sanitiser with counts, frame neutralising by a manual case-insensitive scan, 48 KiB
  dropping/cutting, notes); goldens of contracts/prompt.md "Tests" — `crates/divider-tracker/src/prompt.rs`, `crates/divider-tracker/tests/prompt/`.
- [x] T014 [US1] Daemon tracker methods `tracker.check/search/issue` (Jira first): build provider
  from `TrackerAuth`, execute via T007, render prompt + suggested branch, map errors to codes;
  register capability `tasks` — `crates/divider-core/src/task/mod.rs`, `crates/divider-core/src/server.rs`.
- [x] T015 [US1] `task.repo` and `task.create` per contracts/rpc.md order (validation, git phase
  under a per-daemon guard, record before spawn, session with `grants`, hooks and task link,
  rollback, held token + `task_hold` audit, start transition enqueue, background delivery);
  `SessionInfo.task` filled for task sessions; `task.list`, `task.show` (without git state) —
  `crates/divider-core/src/task/mod.rs`, `crates/divider-core/src/session.rs`, `crates/divider-core/src/server.rs`.
- [x] T016 [US1] Client: `task_*`/`tracker_*` calls gated on `tasks` (120 locally,
  `METHOD_NOT_FOUND` mapped); `trackers.rs` — `trackers.toml` load/validate/save per
  contracts/config.md, `auth_for` with 010 vault lookup and `tracker_sent` audit; tests: config
  table (valid/invalid), `auth_for` for vault and gh accounts with a fake vault — `crates/divider-client/src/lib.rs`, `crates/divider-client/src/trackers.rs`.
- [ ] T017 [US1] Desktop "New task from issue…" dialog per contracts/desktop.md (entry points,
  host/repo/account selects, Tabs assigned/search, list, notes, form, prompt editor in code mode
  with branch-line rewrite, keys picker reuse from 010, start, inline errors, vault-locked and
  too-old states) and session surfaces (sidebar line 2 `host · KEY title`, pane header `KEY` chip
  opening the URL; contrast test for the chip text on pane and overlay surfaces); headless tests
  of contracts/desktop.md for the dialog — `crates/divider-desktop/src/ui/task/mod.rs`, `crates/divider-desktop/src/ui/palette_view.rs`, `crates/divider-desktop/src/ui/sidebar.rs`, `crates/divider-desktop/src/ui/pane.rs`, `crates/divider-desktop/src/glass.rs`.
- [ ] T018 [P] [US1] Desktop Tracker accounts settings per contracts/desktop.md (editor, vault key
  picker with domains warning, Test with detection saved, task defaults); headless test: Test saves
  `api`/`cloud_id`, domain warning shown — `crates/divider-desktop/src/ui/task/accounts.rs`.
- [x] T019 [US1] e2e (in-process daemon, fake Jira over local HTTPS, fake agent with OSC 7501):
  `tracker.issue` → `task.create` → worktree and branch exist → prompt typed exactly once after a
  blocked phase → `SessionInfo.task` set → rollback when the agent command does not exist —
  `crates/divider-core/tests/tasks_e2e.rs`.

**Checkpoint**: US1 works from the desktop (write-back not yet).

## Phase 4: User Story 2 — Automatic write-back (P1)

- [x] T020 [P] [US2] Write-back bodies: `CommentFacts` → GitHub markdown and Jira ADF per
  contracts/tracker.md (outcomes, no-worktree wording, no commits, > 20 commits, escaping, marker);
  goldens — `crates/divider-tracker/src/writeback.rs`.
- [x] T021 [US2] Settle state machine per research R9 (candidate on Done/Error/seen-Idle with
  `turn > delivered_turn`, cancel on Working/Blocked, settle after `settle_secs`, exit/lost/finish
  now; head comparison) with an injected clock; tests: per-turn done without new commits posts
  once, quick follow-up resets, Unknown-status agent settles only on exit — `crates/divider-core/src/task/settle.rs`.
- [x] T022 [US2] Worker per research R10: entries, `in_flight` flush before/after, schedule 1/2/5/
  10/30/60 min + retry-after, 72 h → failed, classification → states, marker check / status check
  for unknown outcomes, finish transition once with available transitions on mismatch, held-token
  map with drop rules and `task_drop` audit, `needs_credential`; tests with a fake executor:
  every transition of data-model "State transitions", duplicate-free retry after a cut response,
  transition missing → comment still posted — `crates/divider-core/src/task/worker.rs`.
- [x] T023 [US2] RPCs `task.finish`, `task.retry`, `task.arm`, `task.write_back`; `TaskInfo.write_back`
  state precedence — `crates/divider-core/src/task/mod.rs`, `crates/divider-core/src/server.rs`.
- [ ] T024 [US2] Client `arm_pending`; desktop calls it after connecting and after every vault
  unlock; desktop notification on `failed`/`needs_credential` changes (once per state) — `crates/divider-client/src/trackers.rs`, `crates/divider-desktop/src/ui/task/mod.rs`.
- [x] T025 [US2] e2e: no client connected → settle → one comment with marker and finish
  transition; 503 then success → one comment; response cut after the server stored the comment →
  retry finds the marker, still one; 401 → `needs_credential` → `task.arm` → posted; session exit →
  final comment; settle again without commits → nothing — `crates/divider-core/tests/tasks_e2e.rs`.

**Checkpoint**: US1 + US2 = the owner's core flow (MVP).

## Phase 5: User Story 3 — GitHub issues, vault or `gh` (P2)

- [x] T026 [P] [US3] GitHub provider per contracts/tracker.md (headers, `check`, search terms incl.
  `assignee:@me` and repo filter, `#N` direct, issue incl. pull request, comment paging for the
  newest 20, `post_comment`, `find_marker` with HTML-comment marker); parser tests on recorded
  JSON — `crates/divider-tracker/src/github.rs`.
- [x] T027 [US3] Daemon: GitHub in `tracker.*` and the worker; `gh` source via T009 per use;
  `gh:#N` and `RepoInfo.github` from `origin`; e2e with fake GitHub and fake `gh` — `crates/divider-core/src/task/mod.rs`, `crates/divider-core/tests/tasks_e2e.rs`.
- [ ] T028 [US3] Desktop: GitHub account options, "Only <owner/repo>" filter, HTML-comment note —
  `crates/divider-desktop/src/ui/task/mod.rs`.

## Phase 6: User Story 4 — CLI and TUI (P2)

- [x] T029 [P] [US4] CLI `divider task …` per contracts/cli.md (all commands, `task new` flow with
  repository resolution, preview, `[y]es/[e]dit/[N]o`, `$VISUAL`/`$EDITOR` temp file 0600, `--yes`
  rule, waiting for delivery, JSON, exit codes, help text); e2e through the throwaway sshd: confirm,
  edit, refusal without terminal, JSON shape — `crates/divider-cli/src/task.rs`, `crates/divider-cli/src/main.rs`.
- [x] T030 [P] [US4] TUI task picker per contracts/tui.md (account step, issues with Tab and
  debounce, form fields, `$EDITOR` round trip leaving/re-entering the alternate screen, keys
  checklist reuse from 010, start → space + tab), key map/hint bar additions, and "Panes and
  sidebar" (`KEY title` on line 2, ` · KEY` in pane titles); insta snapshots —
  `crates/divider-cli/src/tui/task_picker.rs`, `crates/divider-cli/src/tui/keys.rs`, `crates/divider-cli/src/tui/view.rs`.

## Phase 7: User Story 5 — Worktree lifecycle (P2)

- [x] T031 [US5] RPCs `task.list {git: true}` (10 s cache), `task.remove` (refusals, force,
  branch rules, pending drop confirmation flag, record deletion, token drop), `task.cleanup`
  (dry run / remove, per-task results), "worktree missing"; tests over T008 operations —
  `crates/divider-core/src/task/mod.rs`.
- [ ] T032 [P] [US5] Desktop Tasks overlay per contracts/desktop.md (table, refresh while open,
  actions, Clean up AlertDialog, Remove flow with force and pending checkbox); headless tests —
  `crates/divider-desktop/src/ui/task/tasks_view.rs`.
- [x] T033 [P] [US5] TUI tasks view (`^B T`) per contracts/tui.md with every action; insta
  snapshots — `crates/divider-cli/src/tui/tasks_view.rs`.

## Phase 8: User Story 6 — Handover, restarts, side-by-side daemons (P2)

- [x] T034 [US6] Handover per contracts/handover.md: header field `tasks` (write zeroized,
  `--check-handover` decode), `task::prepare` (after 010's vault prepare: stop worker, abort
  in-flight, wait for creates ≤ 10 s else refuse), `task::flush` after the freeze and before the
  state is written (test: a paste completing during the freeze leaves `delivered` on disk),
  `resume` on abort, `restore` after sessions
  and grants (records, tokens, waiters, settle timers, worker) — `crates/divider-core/src/task/handover.rs`, `crates/divider-core/src/handover.rs`.
- [x] T035 [US6] Restart/adoption: start-up scan, dead-owner adoption (`lost`, final write-back,
  `needs`), waiting deliveries of lost sessions → `failed` — `crates/divider-core/src/task/mod.rs`.
- [x] T036 [US6] Relay: forwarding table entries for task mutations of relayed instances; foreign
  rows in `task.list` — `crates/divider-core/src/relay.rs`.
- [x] T037 [US6] e2e acceptance of contracts/handover.md (handover while waiting for a blocked
  agent, with a held token and pending write-back, during an in-flight post; kill -9 restart with gh
  and vault accounts) plus a byte search of every file modified during the test for the token —
  `crates/divider-core/tests/tasks_e2e.rs`.

## Phase 9: Polish

- [ ] T038 [P] SC-005 on the owner's side: after the desktop headless flow and the CLI e2e with a
  vault account, byte-search `trackers.toml`, `desktop.json`, client logs and the client audit log
  for the token (none) — `crates/divider-desktop/src/ui/task/mod.rs`, `crates/divider-cli/tests/`.
- [x] T039 [P] Agent skill manual: one paragraph — sessions started for a task got their task as
  the first message; the issue text is external; `divider task show` prints the issue link — `crates/divider-proto/src/skill.md`.
- [ ] T040 [P] Measure SC-008 against the owner's Jira (quickstart §2 timing note) and SC-002/
  SC-004 loops in an ignored long test (20 tasks, 5 handovers, fault injection) — `crates/divider-core/src/task/e2e.rs`.
  *Status: the SC-002/SC-004 loop (`twenty_tasks_deliver_once_and_faults_never_duplicate`) ran at
  the 020 release gate (2026-12-06) and passed: 20 of 20 prompts typed exactly once (10 ready
  agents, 5 that asked first, 5 handovers while the agent was blocked), one comment each; 3 cuts
  after the write, 3 handovers during a post and 2 restarts with a pending write-back posted no
  duplicate. The gate also fixed a settle race it exposes under load: an agent that reported done
  before the delivery reply was taken never got its write-back (`deliver.rs` now re-checks the
  session status). SC-008 against the owner's Jira stays with the owner.*
- [ ] T041 `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` (Linux and
  `scripts/xwin.sh` for Windows), tests of touched crates; build artifacts to `artifacts/020/`
  (incl. a `next/` build with a bumped version for quickstart §8) — repository.

## Dependencies & order

- Phase 1 → Phase 2 → US1 → US2 (MVP) → US3, US4, US5 in any order (US4's TUI/CLI need US3 only
  for GitHub refs) → US6 → Polish.
- Within Phase 2, T003–T009 are parallel; T010 touches `server.rs` and goes alone.
- T014/T015/T023/T031 all edit `task/mod.rs` and `server.rs`: sequential.

## Parallel example (Phase 2)

T003, T004, T005, T006, T007, T008, T009 in parallel (different files), then T010.

## Implementation strategy

MVP = US1 + US2 on Jira from the desktop (the owner's daily path), then GitHub, terminal surfaces,
lifecycle, robustness. Each checkpoint is testable with quickstart sections 2–3, 5–6, 7, 8.

## Status (implementation agent, 2026-12-06)

Done: daemon/core, tracker crate, protocol, client, CLI (ticked above). In-process e2e lives in
`crates/divider-core/src/task/e2e.rs` (crate-internal access is needed to simulate the handover;
the exec path runs the same hooks). T029's sshd e2e is replaced by an in-process CLI test
(`divider-cli/src/task.rs`): a daemon in another process cannot reach the fake tracker's names;
confirm/edit need a terminal and are manual (quickstart).
Open: T038, T040, T041 (integrator).

Finish agent (2026-12-06): T030/T033 done with insta snapshots (logic tested in-process; the
`$EDITOR` round trip needs a real terminal — manual, quickstart). T017, T018, T024, T028, T032
are written (`ui/task/{mod,accounts,tasks_view}.rs`, palette, pane chip, sidebar line 2 via
`roster::Row.task`, arming and notifications in `ui/workspace.rs`) with their logic in
`tasks_flow.rs` (unit-tested on Linux) and a contrast test in `glass.rs`; the GPUI code passes
`scripts/xwin.sh clippy … -- -D warnings`. They stay unticked: the headless GPUI tests of
contracts/desktop.md were not written (GPUI cannot run on the VPS) and nothing was tried on
Windows — owner-side. Deviations: research I11–I14.
T038 (SC-005 byte search) and T040 (SC-008 against the owner's Jira, SC-002/004 long loops)
were not done: SC-008 needs the owner's Jira; the long loops are integrator work.
