# Implementation Plan: Agent Changes

**Branch**: `017-agent-changes` | **Date**: 2026-12-01 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/017-agent-changes/spec.md`

## Summary

Each host's daemon gains a git module behind the capability `changes`. It lists a working tree's
changes since HEAD (tracked + untracked, read-only git commands without optional locks), records
per-turn checkpoints when spec 003's turn counter rises and when the turn ends — a persistent
per-working-tree scratch index, `add -A` (16 MiB untracked cap), `write-tree`,
`commit-tree --no-gpg-sign`, create-only refs `refs/divider/checkpoints/<lineage>-<sid>/<turn>/
{start,end}` with trailer metadata — and lists and diffs turns. Diffs are git hunks of blob pairs
with a Divider-written header, sent over a spec 009 stream (`changes.diff`, Bulk). Restores put a
file or one hunk back to the older side with a current-version precondition, a backup ref for
undo, and spec 015's atomic replacement. Refresh is daemon-side (015 watch hub subscriber + status
events + adaptive poll) with fingerprinted `changes.changed` notifications. Retention keeps 200
turns per live session, 7 days after a session ended, 7 days of backups. Claude Code's prompt hook
waits ≤ 2 s for the start checkpoint so hook-reported turns are exact. Clients: a "Changes" mode in
015's explorer card plus a reusable gpui-kit `Diff` card (Unified/Split, hunk reverts, undo), a
TUI `^B D` overview with diffs in a pager tab, and `divider changes` for agents (manual section).
Error codes 110–117, ADR-030.

## Technical Context

**Language/Version**: Rust stable ≥ 1.96 (edition 2024)

**Primary Dependencies**: existing — tokio (`process`), serde/serde_json, sha2, gpui-kit 0.11
(`diff::{Diff, DiffState, DiffFile, DiffMode, DiffGutterMarker, …}`, `Tree`, `ButtonGroup`,
dialogs, notifications, `context_menu`), ratatui (TUI), clap (CLI). From spec 015: `WatchHub`
(extended with an in-daemon subscriber), the atomic replacement core, `RpcError.data`, the
explorer card and file-open entry. **New crates: none.** Host prerequisite: git ≥ 2.20.

**Storage**: repository: `refs/divider/checkpoints/…`, `refs/divider/reverts/…` + their objects.
Host: `~/.divider/state/changes/<id>/{index,meta.json}` (0700). Desktop: `desktop.json`
`changes.diff_mode`. Nothing in the 009 handover state.

**Testing**: cargo test — proto (serde round trips, scope validation, header line), core unit
tests on fixture repositories created by `git` in a temp dir under `.dev/tmp` (list parsing incl.
renames/conflicts/unborn/submodule/non-UTF-8 names, capture invariants: owner's index/HEAD/refs
byte-identical, create-only refs, large-file exclusion, 10,000-file skip, equal-tree reuse,
trailer round trip, turn tracking state machine with injected status events incl. blocked and
counter jumps, hook wait ≤ 2 s, overlap, diff header writer vs `git diff` for every kind, histogram
stability, 4 MiB cap, restore whole/hunk/delete/recreate/mode/symlink, preconditions and
re-check, filters (autocrlf fixture) refusing hunks, backup + undo, sweep rules with an injected
clock, watch triggers and fingerprints, concurrency with a parallel owner `git commit` loop),
client tests (diff stream framing, re-watch), desktop headless tests (contracts/desktop.md),
TUI insta snapshots, CLI e2e through the throwaway sshd (scripted agent with OSC 7501 and with the
hook path, handover mid-turn), ignored long tests (100,000-file repository timings, SC-001/003/
008/009). Windows code: compile + clippy via `scripts/xwin.sh`; Windows host behaviour is an owner
step (quickstart §4).

**Target Platform**: hosts Linux x86_64/aarch64, macOS, Windows 11 (Git for Windows), WSL;
desktop Windows (primary), macOS, Linux; TUI/CLI everywhere.

**Project Type**: Rust workspace (proto, core, client, cli, desktop).

**Performance Goals**: SC-001 (list 1 s + RTT, diff 500 ms + RTT at 100,000 files), SC-002
(3 s refresh while agents work / 10 s otherwise, 95 %), SC-003 (capture ≤ 300 ms at 10,000 files, ≤ 2 s at 100,000, warm), SC-008
(timeline 1 s at 10,000 refs), SC-009 (< 20 MB).

**Constraints**: never write the owner's index/HEAD/branches/stash/config; never take
`index.lock`; never run hooks, signing, gc; create-only refs; Bulk priority for diff content;
diff ≤ 4 MiB; one capture/restore per working tree at a time; ≤ 4 diff git processes; 009
compatibility rules; shared cargo target dir (no parallel builds).

**Scale/Scope**: repositories to ~300,000 files; ≤ 5,000 listed entries; ≤ 200 turns × sessions
per working tree; ≤ 16 watched trees per connection.

## Constitution Check

| Principle | Gate | Status |
|---|---|---|
| I. Server owns the workspace | git runs in the host's daemon; checkpoints live in the host's repository; clients get lists, headers and patches only and never compose host paths | ✅ |
| II. One protocol | Capability `changes` (methods, notification, stream kind); compatibility rules in contracts/protocol.md; desktop, TUI and CLI share `divider-client`; agents use the same `divider changes`; the only behaviour change to an existing method (`status.report` answering after the checkpoint) keeps its wire format | ✅ |
| III. Smallest complete change | No new crate; shell out to git; reuse 015's watch hub, replacement core, `RpcError.data`, explorer card and file card; one list method for both scopes; no staging UI, no TUI revert, no gc, no per-process write attribution | ✅ |
| IV. Agent-agnostic | Turns come from spec 003 (OSC 7501 → hooks → screen); the hook wait only improves exactness for Claude Code; every agent gets checkpoints | ✅ |
| V. Test what can break | Git output parsers, header writer, persistence/data loss (restore preconditions, atomic writes, backups, retention), concurrency (owner git commands in parallel, capture queue, hook wait), handover (turn rebuild, late captures) all tested; UI headless + insta | ✅ |
| VI. Lightweight | Persistent scratch index (stat cache), adaptive poll only while agents work, notifications only on fingerprint change, diffs on demand at Bulk priority, bounded caches (SC-009) | ✅ |
| VII. Every machine is a host | One git runner (`changes/git.rs`) handles platform spawning; path conversion only in `changes/paths.rs`; restore writes through 015's `fs/platform.rs`; Windows rules (no symlink restore, autocrlf) tested via fixtures and xwin clippy | ✅ |

Re-checked after design: no change. AGENTS.md's "ask the owner ≥ 3 questions": round 9 #3
answered the research's change question (per-turn now); remaining choices are in spec
Clarifications and research "Decisions" (owner reachable only through the integrator).

## Project Structure

### Documentation (this feature)

```text
specs/017-agent-changes/
├── spec.md, plan.md, research.md, data-model.md, quickstart.md, tasks.md, analysis.md
├── checklists/requirements.md
└── contracts/ protocol.md, git.md, client-api.md, desktop.md, tui.md, cli.md
```

### Source Code (repository root)

```text
crates/divider-proto/src/
├── changes.rs             # NEW: Scope, HeadInfo, ChangeEntry, ListResult, TurnsResult, DiffHeader, Restore*, constants
├── rpc.rs                 # capability CHANGES, methods changes.*, notification, codes 110–117
└── skill.md               # "Review changes" section
crates/divider-core/src/
├── changes/mod.rs         # NEW: ChangesService, RPC dispatch, error mapping, diff stream kind
├── changes/git.rs         # NEW: git runner (env, -c flags, timeouts, version probe, slots)
├── changes/paths.rs       # NEW: root resolution cache, repo-relative ↔ abs, path validation
├── changes/list.rs        # NEW: head list (diff --raw --numstat + status), turn lists (diff-tree), parsers
├── changes/capture.rs     # NEW: scratch index, seeding, add -A with exclusions, write-tree, commit-tree, refs, trailers
├── changes/turns.rs       # NEW: TurnTrack state machine, status observer, hook wait, overlap, rebuild from refs
├── changes/diff.rs        # NEW: blob-pair diff, header writer, hunk parse, restorability
├── changes/restore.rs     # NEW: preconditions, whole-file/hunk restore, backup, undo
├── changes/watch.rs       # NEW: TreeWatch (015 hub subscriber, status triggers, adaptive poll, fingerprints)
├── changes/sweep.rs       # NEW: retention
├── fs/watch.rs            # 015: WatchHub::subscribe_internal (in-daemon subscriber)
├── status/mod.rs          # 003: in-daemon observer registration (same publication lock)
├── server.rs              # capability, dispatch, stream kind registration, status.report hook wait, connection cleanup
└── handover.rs            # freeze: wait ≤ 2 s for captures/restores (changes service quiesce hook)
crates/divider-client/src/
└── changes.rs             # NEW: typed calls, diff stream reader, re-watch, events
crates/divider-cli/src/
├── changes.rs             # NEW: divider changes
├── main.rs                # subcommand wiring
└── tui/changes.rs         # NEW: ^B D overlay (+ keys.rs, view hint rows)
crates/divider-desktop/src/
├── changes/mod.rs         # NEW: wiring, actions, palette commands
├── changes/model.rs       # NEW: ChangesModel (tree items, refresh routing)
├── changes/view.rs        # NEW: Changes mode body in the explorer card
├── changes/diff_card.rs   # NEW: DiffCard panel (gpui-kit Diff, gutter markers, states, revert flow)
├── files/explorer.rs      # 015: header switch third item, mode routing
├── ui/theme.rs, glass.rs  # theme.success = ANSI green; tint contrast test
├── keys.rs, settings.rs   # keys + collision tests; changes.diff_mode
└── ui/workspace.rs        # diff cards in the split tree
DESIGN.md                  # "Diffs" note: tints, signs, no warm hue
docs/decisions.md          # ADR-030
```

**Structure Decision**: daemon git logic in `divider-core/src/changes/`, one module per concern;
the only platform code is process spawning in `changes/git.rs` and path forms in
`changes/paths.rs` (writes go through 015's `fs/platform.rs`); desktop UI in a new `changes/`
module next to 015's `files/`; no new crate.

## Complexity Tracking

| Item | Why needed | Simpler alternative rejected because |
|---|---|---|
| Persistent scratch index per working tree | Captures must be fast on large repositories (SC-003) and never touch the owner's index | Temporary index per capture: re-hashes every untracked file and loses stat cache each time; copying the owner's index each time: misses untracked stat info and races the owner's writes |
| Divider-written diff header over git blob-pair hunks | One diff path for every scope, exact hunks for restore, paths as gpui-kit expects | `git diff <commit> -- path` / `--no-index`: different code paths for head/turn/untracked, working-tree vs index semantics leak in, headers vary |
| Daemon-side refresh (`TreeWatch`) | Notifies TUI/CLI/desktop alike, combines status events, and keeps watch scope bounded | Client-side `fs.watch`: non-recursive, client would need git knowledge; pure polling: slow or expensive |
| Hook acknowledgement wait (≤ 2 s) | Exact per-turn diffs for Claude Code (US2 #4, SC-005) | Capture asynchronously: the agent's first writes race the snapshot |
| Revert backups as refs | Undo for a destructive action (constitution III: never cut data-loss handling) | No undo: one misclick loses agent work |
| Extending 015 `WatchHub` with an in-daemon subscriber | Reuse OS watches, overflow handling and limits | A second `notify` watcher would double inotify usage and duplicate overflow logic |

## Risks

1. **Spec 015 not merged when 017 starts**: watch hub, replacement core, explorer card, file card
   and `RpcError.data` would be missing. Mitigation: 017 is ordered after 015 (round 11); if
   needed T005/T014 add the minimal pieces with 015's documented interfaces.
2. **Race for non-hook turn starts**: OSC 7501/screen-reported turns can let an agent's first
   write land before the start checkpoint (documented edge case; hooks are exact).
3. **Overlapping sessions in one working tree** mix their changes in both turns; marked, not
   solved (spec 020 worktrees per task).
4. **Repository growth**: unreferenced blobs from live trees and expired checkpoints stay until the
   owner's git auto-gc prunes them (2 weeks); large changing untracked files are capped at 16 MiB.
   Measured in T040.
5. **Ref visibility**: checkpoints show in `git log --all` and graph views (ADR-008 accepted);
   `git push --mirror` would push them.
6. **Concurrent agents writing during a restore** can lose a write that lands between the last
   precondition check and the rename (same window as any editor save; 015 Risk).
7. **Git differences across versions/platforms** (2.20 baseline, Git for Windows, autocrlf, LFS):
   fixtures cover autocrlf and a fake clean/smudge filter; LFS itself is an owner check.
8. **Sibling branches change shared files** (`rpc.rs` codes/capabilities, `server.rs`,
   `status/mod.rs`, `skill.md`, desktop `keys.rs`, `theme.rs`, 015's explorer header):
   additive changes; merge conflicts at integration.
9. **gpui-kit `Diff` on very long diffs**: virtualized, but parsing 4 MiB on the UI thread may
   stall; parse off the UI thread (`DiffFile::parse` is plain data) and measure in T041.
