# Tasks: Agent Changes

**Input**: `specs/017-agent-changes/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required (constitution V: git/worktree operations, parsers,
persistence/data loss, concurrency, protocol encoding). Windows-only code: compile + clippy via
`scripts/xwin.sh`. Prerequisites: spec 009 merged (streams, capabilities, handover, instances);
spec 015 merged (watch hub, replacement core, `RpcError.data`, explorer card, file-open entry);
spec 016 optional (its editor is reached through 015's file-open entry); git ≥ 2.20 on the dev
VPS.

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = different file, no dependency on an
unfinished task.

## Phase 1: Setup

- [x] T001 Prerequisites: confirm 015's `WatchHub`, replacement core (`upload.rs` commit /
  `fs/platform.rs` replace), `RpcError.data`, explorer card header and file-open entry exist on
  the integration branch; if any is missing, stop and report to the integrator (plan Risk 1);
  record the dev VPS git version and the musl `divider` size before the change in research.md
  R12/R20 — `specs/017-agent-changes/research.md`.

## Phase 2: Foundational (blocks every story)

- [x] T002 [P] Protocol: `changes.rs` with every type of data-model.md "Protocol" (Scope tagged
  enum with `ns`/`turn`/`backup` validation helpers, `ToSide`, `DiffHeader`, `Restorable`,
  constants); `rpc.rs`: `capability::CHANGES`, method names `changes.list/turns/restore/watch/
  unwatch`, notification `changes.changed`, kind `changes.diff`, codes 110–117 (`code::CHANGES_*`);
  tests: round trips, skip rules, unknown fields ignored, invalid `ns`/`backup` rejected by the
  helpers — `crates/divider-proto/src/changes.rs`, `crates/divider-proto/src/rpc.rs`, `crates/divider-proto/src/lib.rs`.
- [x] T003 [P] Git runner: spawn with `-C`, fixed `-c` flags, sanitised environment (contracts/
  git.md "Process runner"), optional scratch `GIT_INDEX_FILE`, stdin feeding, bounded stdout,
  stderr capture (64 KiB, 1 KiB for errors), per-kind timeouts with child kill, version probe
  (≥ 2.20) cached per daemon, `Semaphore(4)` slots, Windows `CREATE_NO_WINDOW`; error mapping to
  112/113/117 with `data`; tests: removed variables absent in the child (`git var -l` / `env`
  probe), timeout kills (`sleep` stand-in via a fake git script on `PATH`), version table
  (`2.17.1` refused, `2.20.0`, `2.43.0.windows.1` accepted) — `crates/divider-core/src/changes/git.rs`.
- [x] T004 [P] Paths: root resolution (`rev-parse --show-toplevel --absolute-git-dir
  --git-common-dir`, `extensions.objectFormat`), 10 s cache, 015 path rules for `root`,
  repo-relative path validation, `abs` building (Unix / Windows forms through a `Platform`
  parameter), C-quoting for header paths, lossy names; tests: subfolder → root, linked worktree
  (`git worktree add`) → its own root and the shared common dir, non-repo → 111, `..`/absolute
  `path` refused, Windows `abs` table — `crates/divider-core/src/changes/paths.rs`.
- [x] T005 015 extension: `WatchHub::subscribe_internal(paths) -> WatchSubscription` (shares
  ref-counted OS watches with connections, delivers the same 100 ms batched path sets and rescan,
  dropped with the handle); tests: shared watch counts with a connection, rescan delivery, drop
  releases OS watches — `crates/divider-core/src/fs/watch.rs` (depends on 015).
- [x] T006 003 extension: in-daemon status observer (`StatusHub::observe() -> Receiver` of every
  roll-up change with the underlying state and turn, registered and published under the same lock
  as `status.subscribe`, not throttled by the 50 ms client coalescing); tests: order equals
  publication order, no change missed during registration — `crates/divider-core/src/status/mod.rs`.
- [x] T007 Service wiring: `ChangesService` in `Server` (state dir 0700 creation with the
  ownership/symlink checks used for `~/.divider/state`, empty `no-hooks` folder 0500 for
  `core.hooksPath`), capability `changes` announced with `streams`, RPC dispatch for `changes.*`,
  stream kind `changes.diff` registration, per-connection watch sets removed at disconnect,
  protocol-1 / no-capability connections never get `changes.changed`; tests: capability in
  `hello`, a v1 connection that watches gets no notification, disconnect drops its watches —
  `crates/divider-core/src/changes/mod.rs`, `crates/divider-core/src/server.rs` (depends on T002, T003).
- [x] T008 Client: `has_changes`, typed calls, `changes_diff` stream reader (header line across
  frames, exact `patch_len`), watch list re-sent after reconnect + synthetic events, one retry on
  `HANDOVER` (restore included), `RpcError.data` kept; tests per contracts/client-api.md —
  `crates/divider-client/src/changes.rs`, `crates/divider-client/src/lib.rs` (depends on T002).

## Phase 3: User Story 1 — Changes since the last commit (P1)

- [x] T009 [US1] Invariant harness (test-only): fixture repository builder over the real `git`
  in `.dev/tmp`; `OwnerState::snapshot()` (bytes of `.git/index`, `HEAD`, `config`, every file
  under `refs/heads`, `refs/tags`, `refs/stash`, `packed-refs` minus `refs/divider/` lines) and
  `assert_unchanged`; a background loop running `git add -A && git commit -q` in the same
  repository that fails the test on any `index.lock` error — `crates/divider-core/src/changes/testkit.rs`.
- [x] T010 [US1] Head list: `diff HEAD --raw --numstat -z -M` + `status --porcelain=v2 -z`
  parsers (raw letters → kinds, rename pairs, binary `-`, gitlink → submodule, `u` → conflicted,
  `?` → untracked + `lstat` size), unborn via empty tree, HEAD info, ordering, 5,000 cap with
  `total`, lossy names, fingerprint; tests on fixtures for every kind, unborn, conflict in a merge,
  submodule, non-UTF-8 name (Unix), 6,000 untracked files (cap), and `assert_unchanged` after each —
  `crates/divider-core/src/changes/list.rs` (depends on T003, T004, T009).
- [x] T011 [US1] Diff engine: blob resolution per side (commit path, `hash-object -w --path`,
  modes from `ls-tree`/`lstat`), `git diff --histogram -U3` of blob pairs (empty blob for absent
  sides), header writer (new/deleted/mode/rename/index lines, `/dev/null`, C-quoting), hunk
  parsing, binary marker + sizes, submodule lines, 4 MiB cap, `restore` flags (file/hunks with
  reasons except the conversion check, which T022 adds); tests: for every kind the produced patch
  applies cleanly with `git apply --check` to the older content and yields the newer, histogram
  output stable, `too_large` at 4 MiB + 1, binary — `crates/divider-core/src/changes/diff.rs` (depends on T003, T004).
- [x] T012 [US1] `changes.list` (head) RPC and the `changes.diff` stream kind: param validation,
  header line + `patch_len` bytes + END, ≤ 4 concurrent diffs (refusal JSON), errors after accept
  → ERROR with JSON; in-process stream tests (header split, cancel mid-patch, refusal codes) —
  `crates/divider-core/src/changes/mod.rs` (depends on T007, T010, T011).
- [x] T013 [US1] `TreeWatch`: subscription set (root, git dir, branch ref folder, ≤ 256 entry
  folders), status-event trigger, poll `max(2 s, 10 × list time)` while a session of the tree is
  in a turn, else `max(10 s, 10 × list time)`, ≤ 60 s, 300 ms debounce, single-flight list, fingerprint compare, ≤ 1 notification
  per second per connection, `changes.watch/unwatch` (≤ 16 per connection); tests with injected
  clock and hub/status events: no notification without a change, one after a change, poll gating,
  back-off, rescan → recompute — `crates/divider-core/src/changes/watch.rs` (depends on T005, T006, T012).
- [x] T014 [US1] Desktop Changes mode: explorer header third item + Ctrl+Shift+G + palette
  commands; `ChangesModel` (root resolution through `changes.list head`, states: unsupported /
  not a repository / git message / disconnected), Tree items for groups and file rows (letters,
  counts, sizes, capped row, accessible names), context menu, selection/expansion kept, watch while
  visible, `seq` dropping; headless tests per contracts/desktop.md "Tests" (list parts) —
  `crates/divider-desktop/src/changes/{mod,model,view}.rs`, `crates/divider-desktop/src/files/explorer.rs`, `crates/divider-desktop/src/keys.rs` (depends on T008).
- [x] T015 [US1] Desktop diff card: gpui-kit `Diff`/`DiffState` (`DiffFile::parse` off the UI
  thread, `with_language` by extension), Unified/Split `ButtonGroup` + `changes.diff_mode` setting,
  F7/Shift+F7, states (binary, too large, not captured, submodule, no longer changed, error, not
  connected), "Open file" + double-click → 015/016 file-open entry with Original→Modified line
  mapping, reuse / to the side, live re-fetch keeping the scroll line; `theme.success` = ANSI
  green; `glass.rs` tint contrast test; headless tests (view choice, toggle without refetch, line
  mapping, settings round trip) — `crates/divider-desktop/src/changes/diff_card.rs`, `crates/divider-desktop/src/ui/theme.rs`, `crates/divider-desktop/src/glass.rs`, `crates/divider-desktop/src/settings.rs`, `crates/divider-desktop/src/ui/workspace.rs` (depends on T014).

## Phase 4: User Story 2 — Per-turn changes (P1)

- [x] T016 [US2] Capture: scratch index path/`meta.json`, seeding (copy unless split index; else
  `read-tree`), candidates via `ls-files --others --modified`, 16 MiB exclusions + force-remove,
  100-exclusion and 10,000-new-file skip (commit with `Divider-Error`), `add -A --ignore-errors`,
  `write-tree`, equal-tree reuse, `commit-tree --no-gpg-sign` with Divider identity and the
  trailer message (contracts/git.md), `Divider-Stats` for end edges, create-only `update-ref`,
  live-tree variant; tests: `assert_unchanged` with the parallel commit loop over 200 captures,
  `commit.gpgSign=true` + a failing `gpg.program` still captures, owner hooks
  (`reference-transaction`, `post-index-change`, `pre-commit`) that write a marker never run,
  existing ref not overwritten, large file not captured and
  listed in trailers, 10,001 new files → skipped, split-index repository seeds by `read-tree`,
  unborn repository, trailer round trip through `for-each-ref` — `crates/divider-core/src/changes/capture.rs` (depends on T003, T004, T009).
- [x] T017 [US2] Turn tracking: `TurnTrack` state machine (counter rise → end(N)+start(N+1);
  working/blocked → idle/done/error/unknown, exit, removal → end), project → working tree cache,
  own sessions only, capture queue per tree with coalescing, overlap sets, rebuild from restored
  status + refs (open turn = start without end), late captures; tests with injected status
  sequences: blocked mid-turn stays one turn, counter jump without an observed end, exit while
  working, relayed session ignored, two sessions overlapping, rebuild cases — `crates/divider-core/src/changes/turns.rs` (depends on T006, T016).
- [x] T018 [US2] Hook wait: `status.report {state: working}` that raises the turn of a session
  with a working tree applies the status at once (subscribers see it immediately) and answers
  after the start capture or 2 s, on a spawned task so no other request waits; tests with a slowed
  capture (response time ≥ capture, ≤ 2 s cap, capture continues after the cap, status.changed
  sent before the response, other reports and connections unaffected)
  — `crates/divider-core/src/server.rs`, `crates/divider-core/src/changes/turns.rs` (depends on T017).
- [x] T019 [US2] Turns listing: `changes.turns` (one `for-each-ref`, trailer parsing, states
  running/ended/interrupted, stats, late, overlap, skipped, error, worktree filter, live session
  mapping incl. relayed lineages), turn `changes.list` (diff-tree ended/next/live, skipped paths
  reported as `skipped`, LRU 64), turn scope in `changes.diff`; tests: fixture namespaces with
  every state, two worktrees sharing refs see only their own, unknown/expired → 114 —
  `crates/divider-core/src/changes/list.rs`, `crates/divider-core/src/changes/mod.rs` (depends on T012, T016).
- [x] T020 [US2] Desktop timeline: TURNS group, session rows (marks, ended), turn rows (state,
  age, counts, suffixes), lazy turn files on expand, focused namespace first/expanded, running
  turn re-list on `list`, `turns` routing, "Copy turn diff command"; headless tests — `crates/divider-desktop/src/changes/{model,view}.rs` (depends on T014, T008).
- [x] T021 [US2] E2E (throwaway sshd): scripted agent session reporting `working`/`done` by OSC
  7501, three turns editing/creating/deleting files → `changes.turns` and turn lists/patches match;
  the same through `divider hook claude` with the script writing immediately after the hook
  returns → nothing of turn N+1 in turn N (SC-005 base); owner state unchanged; session exit keeps
  turns — `crates/divider-cli/tests/e2e.rs` (depends on T018, T019).

## Phase 5: User Story 3 — Revert (P2)

- [x] T022 [US3] Restore: check order of contracts/protocol.md, current blob precondition,
  whole file via `cat-file --filters` + mode (exec bit, symlink on Unix, delete when absent,
  recreate with parent folders), hunk splice with conversion check (`--no-filters` hash) and
  header match, backup live-tree commit + `refs/divider/reverts/<id>/<ms>`, write through 015's
  replacement core with a re-check before rename, undo from `backup`, reason words and 015 error
  classification; tests: modified/added/deleted × head/turn/backup, hunk in the middle/first/last
  incl. "No newline at end of file", `core.autocrlf=true` fixture → hunks refused, file restored
  with CRLF, a fake clean/smudge filter, change between diff and restore → 115 and file untouched,
  change injected between the re-check hook and rename point → 115, submodule/skipped/other
  worktree refusals, index unchanged (staged version stays) — `crates/divider-core/src/changes/restore.rs`, `crates/divider-core/src/changes/diff.rs` (depends on T011, T016, T019).
- [x] T023 [US3] Desktop revert flow: gutter markers for restorable hunks (side/line rules),
  "Revert file…" button and menu item, Alt+R on the current hunk, dialog wording (modified, added,
  deleted, later changes, hunk lines), notification with Undo, `CHANGED_SINCE`/`NOT_RESTORABLE`
  handling + re-fetch; headless tests — `crates/divider-desktop/src/changes/diff_card.rs`, `crates/divider-desktop/src/keys.rs` (depends on T015, T022).

## Phase 6: User Story 4 — CLI for agents (P2)

- [x] T024 [US4] `divider changes`: clap args (`--turn N|last` vs `--turns`, `--path`, `--patch`,
  `--color`, `--json`, `--root`, `--session`, `--host`), root/session defaults, table/JSON output,
  patch concatenation (4 concurrent streams, comment lines), colours (green/magenta, never
  red/yellow), exit codes; unit tests (parser, formatting) — `crates/divider-cli/src/changes.rs`, `crates/divider-cli/src/main.rs` (depends on T008).
- [x] T025 [P] [US4] Agent manual "Review changes" section (≤ 450 bytes); existing tests (size <
  8192 with the other specs' sections, every `divider …` line parses) — `crates/divider-proto/src/skill.md` (depends on T024 for the parser).
- [x] T026 [US4] E2E CLI: `changes` in a fixture repo (table on a pty, JSON piped),
  `--turns`/`--turn 1 --patch` against T021's scripted turns, `--host` + `--root` from outside a
  session, exit 3 for a swept turn, exit 1 outside a repository and against a daemon without the
  capability — `crates/divider-cli/tests/e2e.rs` (depends on T021, T024). *Done in the local
  e2e (`tests/local.rs`) and `changes_over_ssh` (`tests/e2e.rs`); the "daemon without the
  capability" case is not exercised end to end (the client's refusal has a unit test).*

## Phase 7: User Story 5 — TUI summary (P3)

- [x] T027 [US5] TUI overlay `^B D`: root from the space, Changed/Untracked rows, focused
  session's turns, drill-down, diff tab command (`sh -c … | ${PAGER:-less -R}`, Windows `more`,
  quoting), watch while open, hint rows; insta snapshots and quoting unit test per contracts/tui.md
  — `crates/divider-cli/src/tui/changes.rs`, `crates/divider-cli/src/tui/keys.rs`, `crates/divider-cli/src/tui/view.rs` (depends on T008, T024).

## Phase 8: Retention, handover, platforms, polish

- [x] T028 [P] Sweep: registry walk, vanished worktree → delete its namespaces + state folder,
  200 newest turns per live namespace, 7 days for ended namespaces and backups, one `update-ref
  --stdin` transaction with old ids, schedule (60 s after start, hourly, after end captures when
  > 1 h); tests with an injected clock, a ref recreated between listing and deletion survives, owner
  refs untouched — `crates/divider-core/src/changes/sweep.rs` (depends on T016).
- [x] T029 Handover: changes service quiesce at the freeze (stop starting captures/restores, wait
  ≤ 2 s, kill the git child after, answer queued restores `HANDOVER`), B start: remove stale
  scratch `index.lock` before any capture, rebuild `TurnTrack` (T017) and capture missing edges
  as late; in-process freeze/thaw tests (capture running at freeze, restore running at freeze,
  hook wait pending) and an e2e handover mid-turn (start kept, end recorded, no duplicate ref) —
  `crates/divider-core/src/handover.rs`, `crates/divider-core/src/changes/turns.rs`, `crates/divider-cli/tests/e2e.rs` (depends on T017, T022).
- [ ] T030 [P] Relay/link boundary: the 009 instances relay and 011 host links do not forward
  `changes.*` or `changes.diff`; protocol-1 connections never receive `changes.changed`; relayed
  sessions are not captured by the relaying daemon — `crates/divider-core/src/relay.rs` tests (depends on T007, T017).
  *Open: the boundary holds by construction (`changes.*` are served by the local service, the
  relay forwards session methods only, relayed sessions have no local status), but no dedicated
  relay test was written.*
- [x] T031 [P] Windows host: `git.exe` spawning flags, `abs` with `\`, symlink restore refusal,
  sharing-violation reason via 015's classification; `scripts/xwin.sh clippy` clean —
  `crates/divider-core/src/changes/{git,paths,restore}.rs` (depends on T003, T004, T022).
- [x] T032 [P] Worktrees: two linked worktrees with sessions in each — separate lists and scratch
  indexes, turns filtered, list/diff/restore of a turn from the other worktree → 114, sweep after
  `git worktree remove` — `crates/divider-core/src/changes/tests.rs` (depends on T019, T022, T028).
- [x] T033 [P] Logging review: no file contents, patch text or git stdout in daemon logs (grep
  the e2e log) — `crates/divider-cli/tests/e2e.rs` (depends on T021).
- [x] T034 [P] Docs: DESIGN.md "Diffs" paragraph (green/magenta tints from existing palette
  values, signs and gutters, no warm hue, `theme.warning` unused); check ADR-030 text against the
  final contracts; AGENTS.md pointer update left to the integrator — `DESIGN.md`, `docs/decisions.md`.
- [x] T035 Ignored long tests: 100,000-file fixture — head list ≤ 1 s and a 2,000-line diff
  ≤ 500 ms daemon-side (SC-001), capture ≤ 300 ms at 10,000 / ≤ 2 s at 100,000 files warm
  (SC-003), 1,000 interleaved captures/restores/lists with the owner loop running `add`,
  `commit`, `rebase`, `checkout` (SC-004), 50 hook-path turns with immediate writes (SC-005),
  20 handovers at random points of a turn (SC-007), 50 namespaces × 200 turns timeline ≤ 1 s
  and sweep (SC-008), daemon RSS with three watched trees < 20 MB extra and back after unwatch
  (SC-009); record numbers in research.md R12/R21 — `crates/divider-core/src/changes/tests.rs`, `specs/017-agent-changes/research.md`.
  *Status: run at the 020 release gate (2026-12-06), all budgets met; numbers in research.md
  "Long runs (T035)". The owner loop runs `add` + `commit` (no `rebase`/`checkout`).*
- [ ] T036 Desktop measurement (owner build, quickstart §2 rows 3–5): parse + first paint of a
  4 MiB diff off the UI thread without a dropped frame over 2× budget; record in research.md R15
  — `specs/017-agent-changes/research.md` (depends on T015). *Owner, with the next build.*
- [ ] T037 `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, tests of the touched
  crates (quickstart §1), `scripts/xwin.sh clippy`; musl `divider` size after the change in
  research.md R20 — (no file).
- [ ] T038 Artifacts for the owner: Windows desktop and CLI (`scripts/xwin.sh build --release -p
  divider-desktop -p divider-cli`), Linux musl `divider` (aarch64, x86_64) into `artifacts/017/`;
  hand quickstart §2–§5 to the owner — `artifacts/017/`. *Not this round (no release before
  020).*

## Dependencies & order

- Phase 1 → Phase 2. In Phase 2: T002, T003, T004 in parallel; T005 and T006 in parallel (015/003
  files); T007 after T002, T003; T008 after T002.
- US1: T009 any time after T003; T010 after T003, T004, T009; T011 after T003, T004; T012 after
  T007, T010, T011; T013 after T005, T006, T012; T014 after T008; T015 after T014.
- US2: T016 after T003, T004, T009; T017 after T006, T016; T018 after T017; T019 after T012, T016;
  T020 after T014; T021 after T018, T019.
- US3: T022 after T011, T016, T019; T023 after T015, T022.
- US4: T024 after T008; T025 after T024; T026 after T021, T024.
- US5: T027 after T008, T024.
- Phase 8: T028 after T016; T029 after T017, T022; T030 after T007, T017; T031 after T022; T032
  after T019, T022, T028; T033 after T021; T035–T036 after the stories they measure; T037, T038
  last.

## Parallel examples

- Phase 2 start: T002 (proto), T003 (git runner), T004 (paths), T005 (015 hub), T006 (003
  observer).
- After Phase 2: T009 + T011 + T014 + T024 (different files).
- After T016: T017 + T019 + T028.

## MVP

Phases 1–4 (since-HEAD list and diffs, per-turn checkpoints and timeline in the desktop) deliver
round 9 #3. US3 (revert) follows; US4 (CLI, also the VPS-testable surface used by T026) can run in
parallel with US3; US5 last.
