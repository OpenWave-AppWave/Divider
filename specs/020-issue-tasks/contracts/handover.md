# Contract: Tasks across a daemon handover, restarts and side-by-side daemons

Spec 009 owns the handover (`specs/009-protocol-v2-handover/contracts/handover.md`, merged). This
file lists what 020 adds and how every long-lived task thing behaves. Research R12, R13.

## What lives where

| Thing | Where | Handover | Host restart / crash |
|---|---|---|---|
| Task record (incl. prompt, queue, `in_flight`) | `~/.divider/state/tasks/<id>.json` | flushed after the freeze, before the state is written; B re-reads | kept; adopted by the next daemon (`session_state: lost`) |
| Held write-back token | daemon memory | header field `tasks` (memory file only) | lost → `needs_credential`; clients re-arm (FR-026) |
| Prompt delivery waiting for readiness | in-process waiter (009 "queued send") | not moved; B re-creates it from `prompt_state: waiting` | session gone → `failed` "session ended before the prompt was delivered" |
| Paste of the prompt in progress | session writer | completed during the freeze (009 guarantee); the `delivered` it sets is written by the post-freeze flush | — |
| Settle candidate timer | memory | rebuilt by B from the moved `SessionStatus` (`state`, `turn`, `changed_ms`) | session lost → settles at once (outcome `lost`) |
| Write-back HTTP request in flight | write-back worker | aborted (≤ 1 s); entry keeps `in_flight` → marker check on retry (R10) | same |
| Retry schedule | `next_ms` in records | B's worker resumes from records | same |
| `task.create` in progress | request handler + git | prepare waits ≤ 10 s, else `HANDOVER_REFUSED` "a task is being created" | partial worktree possible after a crash: shown by `git worktree list`; no record → not a task (the owner removes it with git) |
| `git` state cache | memory | dropped | dropped |

## 009 contract points used

| # | 009 provides | 020 adds |
|---|---|---|
| P1 | `capabilities` in `hello` | `capability::TASKS = "tasks"` |
| P2 | prepare: `vault.drain()`, `changes.quiesce()`, `freeze_all()`, header, memory file; failure → resume | `task::prepare()` after `changes.quiesce()` and before `freeze_all()`: stop worker, abort in-flight requests, wait for creates (10 s); `task::flush()` after `freeze_all()` and before the header is built (a prompt paste may complete during the freeze); failure path → `task::resume()` |
| P3 | header JSON in the memory file, optional fields with `#[serde(default)]` | field `tasks` (data-model.md), absent when no token is held |
| P4 | `--check-handover` decodes the header | decodes `tasks` (format 1, every `auth` valid per data-model rules) |
| P5 | B: `restore_all` → `adopt` → `vault.restore` → `links.restore` → `ports.restore`, then serves | after `ports.restore`: load records, restore held tokens, rebuild waiters and settle timers, start the worker |
| P6 | "queued sends answered `HANDOVER`, not moved"; "paste with pending Enter completed before the freeze" | delivery is an internal queued send; exactly-once comes from the flushed `prompt_state` |
| P7 | instances relay forwarding table | `task.*` mutations forwarded (contracts/rpc.md "Relay") |
| P8 | handover only to `version ≥ current` | no `tasks` veto needed: a build with `tasks` never hands over to one without |

No new file descriptors are inherited (tasks hold none between requests).

## Side-by-side daemons (Windows, refused handover, pre-009)

- Each record names its owning `instance`. Only the owner writes it and runs its worker.
- `task.list` on any daemon reads every record; foreign rows carry `instance`.
- Mutations for a foreign record go through the relay (the owner created the record, so it
  negotiates `tasks`).
- Owner not running (`run/<instance>/daemon.pid` not live) → the daemon handling the request (or
  starting up) adopts: `instance` = self, session `lost`, settle → final write-back enqueued,
  token `needs`.

## Acceptance (tests T034, T037)

- Handover while the prompt waits for a blocked agent: after the owner answers, the prompt appears
  once in the session history.
- Handover with a held token and a pending write-back: the comment is posted once by B; no file
  modified during the test contains the token (byte search).
- Handover during an in-flight post (fake tracker delays the response): exactly one comment exists
  afterwards (marker check).
- Kill -9 of the daemon with a pending write-back and a `gh` account: the restarted daemon posts
  it; with a vault account it shows `needs_credential` until `task.arm`.
