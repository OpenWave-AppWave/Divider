# Tasks: Usage and Subscription Limits Counter

**Input**: `specs/014-usage-limits/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required (constitution V: parsers, protocol, persistence, security
boundary, UI via headless GPUI tests and `insta`). Windows-only code: compile + clippy via
`scripts/xwin.sh`. Prerequisite: spec 009 merged (plan.md "Dependencies").

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = different file, no dependency on an
unfinished task. Field rules are cited as `data-model.md Entity.field`.

## Phase 1: Setup

- [x] T001 Confirm preconditions: spec 009 merged (`capability::{STREAMS,HANDOVER,INSTANCES}`,
  `HelloResult.lineage`, `relay.rs` forwarding); note whether 010 (`SessionInfo.keys`) and 011
  (desktop watch set, host links) are merged; record drift in research.md R16 — read only.
- [x] T002 [P] Fixtures in `crates/divider-core/src/usage/testdata/`: (a) Claude transcript with
  repeated `message.id:requestId` lines and a `subagents/` file, from a VPS transcript with all
  text replaced by `x` (keep `type`, ids, `model`, `usage`); (b) omp session log likewise; (c)
  `omp usage --json --redact`, `omp usage --history --json --redact`, `omp usage accounts --json`
  with identity keys replaced; (d) Codex rollout (`session_meta`, `turn_context`, `token_count`
  with 5h+weekly, weekly-only in `primary`, `premium` with null windows) and `codex app-server`
  responses for `initialize`, `account/read` (chatgpt, apiKey, none), `account/rateLimits/read`,
  written from upstream `codex-rs/app-server-protocol` v2 and `codex-rs/protocol` types at a pinned
  commit noted in each file's header; (e) a Gemini CLI chat file from upstream source — if the
  `tokens` fields do not exist, record that in research.md R7 and mark T024 dropped. Confirm the
  Codex cached-input semantics (research R9) from the same upstream types.

## Phase 2: Foundational (blocks every story)

- [x] T003 [P] Protocol: `capability::USAGE = "usage"`; types `UsageSnapshot`, `AccountUsage`
  (`data-model.md AccountUsage.key` pattern, `AccountUsage.label` ≤ 80, `AccountUsage.windows` ≤ 16),
  `LimitWindow` (`data-model.md LimitWindow.minutes` 1–525600, `LimitWindow.scope` pattern,
  `LimitWindow.used_pct` clamped), `SessionUsage`, `Tokens`, enums `Billing`, `CostSource`,
  `UsageSource`; params `StatusSubscribeParams.usage`, `UsageGetParams.refresh`, `UsageChanged`,
  `UsageReportParams`, `ClaudeReport` (data-model limits); methods/notifications
  `usage.get`/`usage.report`/`usage.snapshot`/`usage.changed`; code 60 `USAGE_UNSUPPORTED`; tests:
  round trip, optional fields omitted, a spec 003 `status.subscribe {}` still decodes —
  `crates/divider-proto/src/rpc.rs`.
- [x] T004 [P] Settings `[usage] claude_statusline` (default true); tests: missing section, false,
  malformed file → defaults — `crates/divider-core/src/settings.rs`.
- [x] T005 [P] Accounts: key derivation per research R8 rows (incl. email-only and host fallback),
  label with masked email, `data-model.md AccountState` update rule (newer-or-equal
  `LimitWindow.observed_ms` replaces; omitted window kept), email-only fold into org account,
  provisional host account rekeyed when identity arrives, 8-day expiry; tests for each rule —
  `crates/divider-core/src/usage/account.rs`.
- [x] T006 [P] Price table: parse `data-model.md PriceTable` (exact or trailing-`*` prefix
  `match`), override file first, invalid override ignored with a log line, cost per record; fill
  `prices.toml` with current Anthropic, OpenAI (Codex) and Google (Gemini) model families from the
  providers' public price pages, each with `source` URL and `as_of`; tests: matching order, cost
  math, every shipped entry has `source` and `as_of` — `crates/divider-core/src/usage/prices.rs`,
  `crates/divider-core/src/usage/prices.toml`.
- [x] T007 [P] Files: allow-list per contracts/sources.md "Allowed paths" (canonicalise, then
  match; refuse before open), `data-model.md TrackedFile` tail reader (`TrackedFile.offset`,
  `TrackedFile.partial` ≤ 4 MiB with skip-to-newline, shrink or `TrackedFile.file_id` change →
  reset to 0 and signal dedupe reset); every open in the module goes through `files::open`; tests:
  allowed and refused paths (symlink escaping the home, `..`, decoy `auth.json`), partial lines,
  oversized line, truncation — `crates/divider-core/src/usage/files.rs`.
- [x] T008 [P] Store: `~/.divider/state/usage.json` per data-model.md "Stored file" (0600,
  atomic write, ≤ 1 write / 10 s, `version`), load keeps accounts, keeps session entries only with
  the current `lineage`; tests: round trip, lineage filter, unknown version ignored, no token
  counts written — `crates/divider-core/src/usage/store.rs`.
- [x] T009 UsageHub: `data-model.md UsageHub.accounts`, `UsageHub.sessions`, `UsageHub.dirty`;
  publish under the status hub lock; `status.subscribe {usage}` flag per connection (only when
  negotiated) queues `status.snapshot`, `usage.snapshot`, response; `usage.changed` coalesced ≤ 1/s
  per connection with latest values; nothing computed for connections without the flag;
  `usage.get` with refresh (start due probes, answer at completion or 5 s); session record dropped
  with `status.removed`; tests: ordering (snapshot before changes, none lost), coalescing, no
  notification on a connection without the flag or without the capability —
  `crates/divider-core/src/usage/mod.rs`, `crates/divider-core/src/server.rs`.
- [x] T010 Client: `StatusOptions`, `subscribe_status_with`, `StatusEvent::Usage(UsageEvent)`,
  re-subscribe with `usage: true` after reconnect, `Client::usage(refresh)` with
  `USAGE_UNSUPPORTED` without a request when not negotiated; capability listed in `hello`; update
  every `StatusEvent` match (desktop roster, TUI, `divider status`); tests with an in-process
  daemon: snapshot after reconnect, older daemon — `crates/divider-client/src/lib.rs`, callers.
- [x] T011 [P] `UsageBoard`, `MergedAccount`, `MergedWindow`, `usage_fmt` per
  contracts/client-api.md (`data-model.md UsageBoard.hosts`; freshest `LimitWindow.observed_ms`
  per `(minutes, scope)`, ties to the first host, never summed; ages from host `now_ms`); tests:
  two hosts same key, different windows, reset/stale flags, snapshot replace, session removal,
  formatter outputs (SC-004) — `crates/divider-client/src/usage.rs`.

## Phase 3: User Story 1 — Subscription limits at a glance (P1)

- [x] T012 [US1] `usage.report` handling per contracts/rpc.md "validation" (16 KiB, ranges,
  ±1 year, `ClaudeReport.session_id` pattern, transcript path rule, `NO_SUCH_SESSION`):
  `rate_limits` → account windows (`five_hour` → 300, `seven_day` → 10080, source
  `claude_statusline`, `observed_ms` = arrival) of the session's Claude account (provisional host
  account until T013 identity), session billing `subscription`; tests per rule —
  `crates/divider-core/src/usage/mod.rs`.
- [x] T013 [P] [US1] `claude auth status --json` probe per contracts/sources.md (fields kept,
  others dropped at parse, `loggedIn: false`, billing mapping, due rule: first session per home then
  30 min while sessions exist); tests with a fake `claude` script on `PATH` —
  `crates/divider-core/src/usage/claude.rs`.
- [x] T014 [P] [US1] Codex rollout limits: `token_count.rate_limits` → windows by `window_minutes`,
  skip `premium`/null, `plan_type` → plan + billing; windows go to the `CODEX_HOME`'s provisional
  `merge: host` account until `account/read` (T015) gives the identity, then are rekeyed; tests on
  T002 (d) fixtures incl. weekly-only in `primary` — `crates/divider-core/src/usage/codex.rs`.
- [x] T015 [US1] `codex app-server` probe: exchange of contracts/sources.md, binary resolution,
  10 s limit and tree kill, back off 1 h on error/no account; tests with a fake `codex` script
  replaying T002 responses (signed in, API key, not signed in, hang) —
  `crates/divider-core/src/usage/codex.rs`.
- [x] T016 [P] [US1] omp probes: `omp usage accounts --json` → providers; live per non-Anthropic
  provider; Anthropic only via `--history` with the identity join and email-only fold; tests with a
  fake `omp` script that records its argv: never bare `omp usage --json`, never `--provider
  anthropic` (FR-007), windows/scope/percent mapping — `crates/divider-core/src/usage/omp.rs`.
- [x] T017 [US1] Probe scheduler: `data-model.md ProbeState.last_run_ms`,
  `ProbeState.running`, `ProbeState.backoff_until_ms`; due only with a usage subscriber or a pending
  `usage.get`; ≤ 1 per 5 min per home; one at a time per home; tests with a fake clock simulating
  24 h with and without subscribers (SC-005) — `crates/divider-core/src/usage/mod.rs`.
- [x] T018 [US1] Desktop data: watched hosts' feeds opened with `usage: true`; one `UsageBoard`
  in the roster model; `remove_session` on removal; `data-model.md AccountChip.windows_shown`,
  `AccountChip.reset_text`, `AccountChip.stale_text`, `AccountChip.meter` view model; tests —
  `crates/divider-desktop/src/roster.rs`.
- [x] T019 [US1] Desktop Limits block per contracts/ui.md (position, 30 px lines, ≤ 3 visible,
  meter, truncation order, tooltip text, `*` legend line, no colour thresholds); GPUI headless test (1 and 4
  accounts, reset, stale); meter fill contrast ≥ 3:1 test — `crates/divider-desktop/src/ui/sidebar.rs`,
  `crates/divider-desktop/src/glass.rs`.
- [x] T020 [US1] Palette command "Show usage" with the read-only overlay (accounts with reading
  host, sessions) — `crates/divider-desktop/src/ui/palette_view.rs`.

## Phase 4: User Story 2 — What each session spends (P1)

- [x] T021 [US2] Claude transcripts per contracts/sources.md: dedupe key (fallback `uuid`), last
  wins, subagent files, model, conversation set from reports; tests on T002 (a) — totals equal the
  hand-computed fixture totals (SC-002) — `crates/divider-core/src/usage/claude.rs`.
- [x] T022 [US2] Codex tokens (cumulative mapping, input minus cached) and rollout discovery
  (`/proc` fd scan on Linux; cwd/time rule; `ambiguous` → none; 5 s retry for 2 min); tests with
  temp homes and two simultaneous candidates — `crates/divider-core/src/usage/codex.rs`,
  `crates/divider-core/src/usage/files.rs`.
- [x] T023 [US2] omp logs: parser (each line once, agent cost), discovery in the cwd slug
  folder, single-account link rule; tests on T002 (b) — `crates/divider-core/src/usage/omp.rs`.
- [x] T024 [P] [US2] Gemini chats (only if T002 (e) confirmed the format): parser and discovery per
  contracts/sources.md; tests; otherwise remove `gemini` from the tracked agents and note it in
  research.md R7 — `crates/divider-core/src/usage/gemini.rs`.
- [x] T025 [US2] Session tracking: `data-model.md SessionTracker.agent` from `SessionStatus.agent`,
  `SessionTracker.home` from the spawn environment, `SessionTracker.api_env` (spawn env names; 010
  `SessionInfo.keys[].env` when merged), tail scheduling (status change + every 5 s while
  `working`), `SessionUsage.cost_source` selection (agent → table → none with
  `SessionUsage.no_price_model`), `SessionUsage.billing`; tests — `crates/divider-core/src/usage/mod.rs`.
- [x] T026 [US2] Desktop row usage text and tooltip per contracts/ui.md "Session row"
  (`data-model.md Row.usage` with the `*` API-price mark, `Row.usage_tooltip`; none on needs-you rows); headless test —
  `crates/divider-desktop/src/roster.rs`, `crates/divider-desktop/src/ui/sidebar.rs`.

## Phase 5: User Story 3 — The owner's status line keeps working (P2)

- [x] T027 [US3] Settings files per contracts/claude-statusline.md: `claude-settings.json` with
  `statusLine` (Unix quoted absolute path, Windows bare name), `claude-settings-hooks.json`;
  per-session choice from `[usage] claude_statusline`; `DIVIDER_CLAUDE_SETTINGS` in the session
  environment; wrapper uses `${DIVIDER_CLAUDE_SETTINGS:-…}`; Windows argv/PowerShell/`BASH_FUNC`
  use the chosen path; update existing hooks tests — `crates/divider-core/src/status/hooks.rs`,
  `crates/divider-core/src/server.rs`.
- [x] T028 [US3] `divider hook claude-statusline`: lookup order and loop guard, platform shell
  choice, stdin passthrough, stdout copy, 5 s kill (process group / job object), concurrent report
  with 500 ms budget, log once; hidden subcommand; unit tests for lookup (local > project > user,
  `CLAUDE_CONFIG_DIR`, invalid JSON skipped, guard) — `crates/divider-core/src/status/statusline.rs`,
  `crates/divider-cli/src/main.rs`.
- [x] T029 [US3] `divider hook claude` sends `usage.report {session_id, transcript_path}` on
  `UserPromptSubmit`/`Stop` when `usage` is negotiated; test with the in-process daemon —
  `crates/divider-core/src/status/hooks.rs`.
- [x] T030 [US3] End to end: a fake `claude` that runs the configured status line with recorded
  input; owner command = a script printing ANSI bytes; output byte-identical to running the script
  directly, overhead p95 ≤ 50 ms over 100 runs (SC-003); the report shows up in `usage.get` within
  5 s (SC-001 automated part); switch off → settings file without `statusLine` —
  `crates/divider-cli/tests/usage.rs`.

## Phase 6: User Story 4 — Agents and scripts read usage (P2)

- [x] T031 [US4] `divider usage [--json] [--host] [--no-refresh]` per contracts/cli.md (target
  rule, table, JSON, older daemon exit 1 `usage_unsupported`); e2e tests: table and JSON shapes,
  answer ≤ 6 s with a slow fake probe (SC-007), outside a session without `--host` →
  exit 1 — `crates/divider-cli/src/usage.rs`, `crates/divider-cli/src/main.rs`,
  `crates/divider-cli/tests/usage.rs`.
- [x] T032 [P] [US4] Manual section "Usage and limits" (contracts/cli.md); existing size and
  command-parse tests pass (SC-008) — `crates/divider-proto/src/skill.md`.

## Phase 7: User Story 5 — Usage in the TUI (P3)

- [x] T033 [US5] TUI: feed with `usage: true` when offered; sidebar footer rows, legend row, pane
  title suffix per contracts/ui.md "TUI"; `insta` snapshots (1 and 3 accounts, reset, stale, narrow,
  title with/without `*`) — `crates/divider-cli/src/tui/app.rs`, `crates/divider-cli/src/tui/view.rs`.

## Phase 8: Polish and cross-cutting

- [x] T034 Relay per contracts/rpc.md "Relay": subscribe with `usage: true` when the other daemon
  offers it; session records with mapped ids; accounts merged only from same-host instances (and
  from 011 host links: session records only, when 011 is merged); test with two daemon instances
  under one HOME (FR-020) — `crates/divider-core/src/relay.rs`.
- [x] T035 Restart and handover: store loaded at start and on `--resume`; session files re-read
  from 0; test: after a 009 handover the snapshot shows the same session totals and accounts;
  after a fresh daemon only accounts remain (FR-019) — `crates/divider-core/src/usage/store.rs`,
  `crates/divider-core/tests/` (009 handover test harness).
- [x] T036 Security boundary (SC-006): fixture HOME with decoy `~/.claude/.credentials.json`,
  `~/.claude.json`, `~/.codex/auth.json`, `~/.gemini/oauth_creds.json`; run every parser, probe
  (fake tools) and discovery; assert `files::open` never saw a decoy and the module created no
  socket other than the daemon's own IPC — `crates/divider-core/src/usage/files.rs` tests.
- [x] T037 [P] Docs: DESIGN.md "Components" gains "Limits block" and the row usage text;
  docs/decisions.md ADR-025 (already written with the spec; update if implementation changed it) —
  `DESIGN.md`, `docs/decisions.md`.
- [x] T038 Gates: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` (Linux +
  `scripts/xwin.sh` Windows), tests of touched crates; build `artifacts/014/` (Windows desktop + CLI,
  VPS `divider`) — repository. Done 2026-12-04; the long runs passed once that day, later long runs
  and the `artifacts/014` build are deferred to the 016 release gate per owner. Done at the 016
  gate (2026-12-05): the long runs passed again on `main` with 009–016, and the `0.0.1-preview.207`
  release (`artifacts/001`, `artifacts/002`) replaces a separate `artifacts/014`.
- [x] T039 Live run on the VPS (owner's accounts, sparingly): Claude Code + omp in Divider sessions
  with a subscribed client for 30 min; compare chip with `/usage` (SC-001, 10 prompts); count probe
  runs through a wrapper on `PATH` (≤ 1 per 5 min per home; 0 after unsubscribing); record in
  research.md "Live runs" — research.md.
- [ ] T040 Owner verification on Windows (quickstart §2–§6, especially §3.4 Windows status line
  shell and §5.3 Codex); record answers and fix findings — research.md "Live runs".

## Dependencies

- T001 → everything. T002 → T014–T016, T021–T024.
- Phase 2: T003 → T009, T010, T012; T005 + T008 → T009; T010 → T011 consumers (T018, T033, T031);
  T007 → T021–T024.
- US1: T012 → T013 (rekey); T009 → T017; T011 + T010 → T018 → T019 → T020.
- US2: T021–T024 → T025 → T026.
- US3: T004 → T027 → T028 → T030; T029 after T012.
- US4: T009 → T031. US5: T010 + T011 → T033.
- Polish: T034 after T009 and T025; T035 after T008 and T025; T036 after T013–T024; T038 → T039 → T040.

## Parallel opportunities

- Phase 2: T003, T004, T005, T006, T007, T008 in parallel; then T009 and T011.
- After T009: one worker per agent file — `claude.rs` (T013 → T021), `codex.rs` (T014 → T015 →
  T022), `omp.rs` (T016 → T023), `gemini.rs` (T024) — the four chains run in parallel.
- Desktop (T018–T020, T026), TUI (T033) and CLI (T031–T032) in parallel once T010/T011 land.

## Implementation strategy

MVP = Phase 2 + US1 (Claude status line report + chip) + US3 T027–T028 (the status line is the
only Claude limit source, so it ships with the MVP) + US2 T021/T025/T026 for Claude. Then Codex and
omp sources, the CLI, the TUI, relay and handover.
