# Implementation Plan: Task from Issue, Worktree per Task

**Branch**: `020-issue-tasks` | **Date**: 2026-12-01 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/020-issue-tasks/spec.md`

## Summary

A new sans-I/O crate `divider-tracker` holds the Jira Cloud REST v3 and GitHub REST providers
(request builders, response parsers, ADF → markdown, write-back bodies), the issue-reference parser,
the branch slug and the prompt renderer with its external-text frame and sanitising. The daemon of
the task's host runs every tracker call (research R1) with spec 010's hyper/rustls client, using a
`TrackerAuth` the client sends per request — a token from the vault of the client's machine (only
to the vault key's allowed domains) or `gh auth token` on the host. Behind the capability `tasks`
the daemon adds `tracker.check/search/issue` and `task.repo/create/list/show/finish/retry/arm/
deliver/write_back/remove/cleanup`: `task.create` validates the repository, runs `git worktree add`
for branch `<KEY>-<slug>` next to the repository, writes a task record under
`~/.divider/state/tasks/`, spawns the agent session (with 010 grants) and delivers the prompt once
through the internal form of spec 004's `send_text`. A per-daemon worker settles tasks (done/error
quiet for 5 min, exit, or "Finish now"), enqueues fixed-format comments and configured Jira
transitions, retries with backoff for 72 h, avoids duplicates by a marker check, and keeps the
write-back token only in memory (handover header field `tasks`). Clients: desktop "New task from
issue…" dialog, Tasks overlay and Tracker accounts settings; TUI `^B t` picker and `^B T` tasks
view; CLI `divider task …`. Shared account config `trackers.toml` per machine. Error codes 120–129,
ADR-031.

## Technical Context

**Language/Version**: Rust stable ≥ 1.96 (edition 2024)

**Primary Dependencies**: existing — tokio (gains feature `process`), serde/serde_json, spec 010's
`hyper` 1 (client, http1), `hyper-util`, `http-body-util`, `tokio-rustls` 0.26, `rustls-native-certs`
0.8, `zeroize`, `base64` 0.22, `getrandom`; gpui-kit 0.11 (Tabs, Input incl. code mode, Select,
Checkbox, Switch, Form, Dialog/AlertDialog, Notification, virtual list); ratatui (TUI). New to the
workspace member list: crate `divider-tracker` (deps `divider-proto`, `serde`, `serde_json`,
`base64`, `percent-encoding` 2 — all already in `Cargo.lock`). **No new third-party crate.**

**Storage**: host — `~/.divider/state/tasks/<id>.json` (0700/0600, atomic writes); git worktrees
next to repositories; audit events in spec 010's logs. Client machine — `trackers.toml` in the
Divider config folder (no secrets). Tokens: memory only (host), vault (client).

**Testing**: cargo test — `divider-tracker` unit + golden tests (reference parser table, slug
table incl. Polish, ADF fixtures captured from Jira docs examples → markdown goldens, JQL escaping,
search/issue/comment parsers on recorded JSON, response classification table, write-back bodies,
prompt goldens of contracts/prompt.md); `divider-proto` serde round trips (`TrackerAuth` never
`Debug`-prints the token, `SessionInfo.task` absent/present, v1 decoding); `divider-core` unit
(settle state machine with a fake clock, queue/backoff/72 h, idempotency with `in_flight`, record
format and adoption, domain gate, git operations in temp repos — contracts/worktree.md "Tests");
`divider-core` integration `tests/tasks_e2e.rs` (in-process daemon, fake tracker = local HTTPS
server with a test CA injected through a test-only root store, real `git`, a scripted fake agent
that reports OSC 7501 states: create → deliver once → settle → comment → retry after 503 →
duplicate check after a cut response → handover via 009's in-process handover test harness);
`divider-client` (`trackers.toml` parsing, `auth_for`, `arm_pending`); `divider-cli` e2e (`task new`
confirm/edit/`--yes`, JSON output, exit codes); TUI insta snapshots; desktop headless tests
(contracts/desktop.md). Windows code: `scripts/xwin.sh clippy`. Owner steps: quickstart §1–9.

**Target Platform**: hosts Linux x86_64/aarch64, macOS, Windows 11 (git/gh via `PATH`; `gh` through
the login shell on Unix); desktop Windows (primary), macOS, Linux; TUI/CLI everywhere.

**Project Type**: Rust workspace (proto, tracker [new], core, client, cli, desktop).

**Performance Goals**: assigned-issues list ≤ 3 s p95 (SC-008: one Jira request + render);
`task.create` dominated by `git worktree add` (seconds for large repos, 60 s limit); write-back
within settle + 60 s.

**Constraints**: tokens never on disk/logs/agent env (FR-005); prompt ≤ 48 KiB rendered, 64 KiB
accepted; no git network operations; no automatic deletion; daemon idle cost: one sleeping worker,
no timers when no task is settling or pending.

**Scale/Scope**: tens of tasks per host; ≤ 50 search results; ≤ 20 comments per prompt; ≤ 50
history entries per record.

## Constitution Check

*GATE: passed before Phase 0; re-checked after Phase 1 design — still passes.*

| Principle | How the plan complies |
|---|---|
| I. Server owns the workspace | Worktrees, branches, task records, prompt delivery, settle detection and write-back live in the host daemon; closing every client changes nothing (US2, US6). Clients hold only account config and their own vault. |
| II. One protocol | Everything through new `tracker.*`/`task.*` methods behind capability `tasks`; desktop, TUI and CLI use the same `divider-client` calls; additive fields only (`SessionInfo.task`), no version bump. |
| III. Smallest complete change | No new third-party crate; HTTP stack from 010; providers sans-I/O; no Linear, no PR flow, no setup script, no webhooks, no "my team" comment filter, no automatic removal. Validation, data-loss checks (remove/clean-up refusals, rollback) and security (domain gate, memory-only tokens, injection notes) kept. |
| IV. Agent-agnostic | The prompt is delivered by spec 004's readiness path for any agent; Divider stores no provider OAuth tokens for agents (tracker tokens are the owner's API tokens from the vault, used only by Divider itself, never given to the agent). |
| V. Test what can break | Parsers (ADF, refs, responses), persistence (records, queue), concurrency (settle, handover, worker), security (domain gate, sanitising, no token leakage byte-search), git operations — each has tests (Technical Context, tasks.md). |
| VI. Lightweight | One idle worker; git checks only on request with a 10 s cache; no polling of trackers; desktop refreshes the Tasks overlay only while open. |
| VII. Every machine is a host | Same daemon code on Linux, macOS, Windows hosts; platform differences only in `task::git` (exe name) and `task::gh` (login shell vs `PATH`); records use 009/010 path and permission helpers. |

## Project Structure

### Documentation (this feature)

```text
specs/020-issue-tasks/
├── spec.md, checklists/requirements.md
├── plan.md            # this file
├── research.md        # R1–R15, decisions, dependencies, risks
├── data-model.md
├── contracts/
│   ├── rpc.md         # methods, codes 120–129, client API
│   ├── tracker.md     # Jira/GitHub requests, classification, write-back bodies
│   ├── prompt.md      # prompt layout, sanitising, size
│   ├── worktree.md    # git operations, removal, clean-up
│   ├── handover.md    # handover, restart, side-by-side daemons
│   ├── config.md      # trackers.toml
│   ├── cli.md, tui.md, desktop.md
├── quickstart.md      # owner test plan (Windows + VPS)
├── tasks.md
└── analysis.md
```

### Source Code (repository root)

```text
crates/divider-tracker/            # NEW crate (sans-I/O)
├── Cargo.toml
└── src/
    ├── lib.rs                     # HttpRequest/HttpResponse, TrackerError, classify()
    ├── refs.rs                    # reference parser
    ├── slug.rs                    # branch slug
    ├── adf.rs                     # ADF → markdown
    ├── jira.rs                    # Jira provider
    ├── github.rs                  # GitHub provider
    ├── prompt.rs                  # prompt renderer + sanitiser
    └── writeback.rs               # CommentFacts → Jira ADF / GitHub markdown
    tests/{adf,prompt,parsers}/    # fixtures and goldens

crates/divider-proto/src/task.rs   # wire types; rpc.rs: capability TASKS, methods, codes 120–129,
                                   # SessionInfo.task, RpcError.data (if 015 not merged)

crates/divider-core/src/task/
├── mod.rs                         # Tasks service: records, create, list, remove, cleanup, adoption
├── record.rs                      # record format, atomic store, ownership
├── git.rs                         # git runner + operations (contracts/worktree.md)
├── http.rs                        # executes HttpRequest with 010's client; domain gate; audit
├── gh.rs                          # gh auth token
├── deliver.rs                     # internal send waiter (exactly once)
├── settle.rs                      # settle state machine
├── worker.rs                      # write-back queue, backoff, idempotency, held tokens
└── handover.rs                    # header field `tasks`, prepare/resume/restore
crates/divider-core/src/server.rs  # dispatch of tracker.*/task.*; session.create task link;
                                   # internal send waiter hook
crates/divider-core/src/relay.rs   # forwarding table entries
crates/divider-core/src/handover.rs# call task prepare/resume/restore; header field
crates/divider-core/tests/tasks_e2e.rs

crates/divider-client/src/
├── lib.rs                         # task_*/tracker_* calls
└── trackers.rs                    # trackers.toml, auth_for, arm_pending

crates/divider-cli/src/task.rs     # divider task …
crates/divider-cli/src/tui/        # task picker (task_picker.rs), tasks view (tasks_view.rs), keys

crates/divider-desktop/src/ui/task/
├── mod.rs                         # New task dialog
├── tasks_view.rs                  # Tasks overlay
└── accounts.rs                    # Tracker accounts settings
crates/divider-desktop/src/ui/{sidebar,pane,palette_view}.rs  # KEY on rows, chip, commands
```

**Structure Decision**: one new library crate (assignment: shared tracker crate; sans-I/O makes it
testable offline); everything stateful in `divider-core::task` next to the session code it drives;
client config in `divider-client` because desktop, TUI and CLI all read it.

## Phases

0. **Research** — done (research.md R1–R15, decisions D1–D15).
1. **Design** — done (data-model.md, contracts/, quickstart.md); ADR-031 in `docs/decisions.md`.
2. **Tasks** — tasks.md: Setup → Foundational (proto, tracker crate core, record store, git, http,
   internal delivery) → US1 (Jira desktop flow) → US2 (write-back) → US3 (GitHub/gh) → US4
   (CLI/TUI) → US5 (lifecycle) → US6 (handover/restart/relay) → Polish.

## Risks

1. **010 not merged when 020 starts**: vault-token paths need 010's `Secret`, client vault API and
   audit log. Mitigation: 020 is scheduled last (round 11); tasks re-read 010 at T001; the `gh` path
   and everything daemon-side work without the vault.
2. **Internal delivery hook in `send_text`**: the current code answers a connection. Mitigation:
   T010 refactors the waiter to an enum target (connection request | internal task), reusing 009's
   internal pending idea; spec 004 tests must stay green.
3. **Tracker API drift** (Jira `search/jql`, scoped-token scopes, GitHub search changes):
   provider code is isolated and fixture-tested; quickstart §1 verifies against real services.
4. **Spec 017 may add its own git runner**: if it lands first, `task::git` reuses it (T008 checks).
5. **`RpcError.data`** may already exist from 015: reuse it (T002).

## Complexity Tracking

| Violation | Why Needed | Simpler Alternative Rejected Because |
|-----------|------------|-------------------------------------|
| New crate `divider-tracker` | Assignment requires a shared tracker crate; ~1.5 k lines of provider/ADF/prompt code tested offline in seconds; Linear later | A module in `divider-core` would work but recompiles and retests the daemon for every provider change and was explicitly not requested |
| Tracker tokens reach host daemon memory | Automatic write-back (round 11 #7) must work with no client open | Client-only posting is not automatic (vault idle lock, closed desktop) |
