# Implementation Plan: Smart File Tabs

**Branch**: `024-smart-tabs` | **Date**: 2026-12-08 | **Spec**: [spec.md](spec.md)
**Input**: Feature specification from `specs/024-smart-tabs/spec.md`

## Summary

Desktop-only: the editor card's tabs gain a recency list (Ctrl+Tab switcher held with Ctrl), a fuzzy
search over open tabs (Ctrl+E), name disambiguation, explicit pins and an LRU limit, automatic groups
(repository → top-level folder) with labels, colour dots and collapse, an agent-turn counter that
opens the turn's files as a group with its diff, and tab sets per worktree+branch that follow the
focused session. Terminal output gets `path:line[:col]` links. All rules live in pure modules tested on
Linux; views compile with `scripts/xwin.sh clippy`. No protocol, daemon, CLI or TUI change.

## Technical Context

**Language/Version**: Rust stable ≥ 1.96 (workspace)
**Primary Dependencies**: gpui-pre 0.3.14 + gpui-kit 0.11 (existing); `nucleo-matcher` 0.3 (new for
divider-desktop, already in Cargo.lock via divider-core — research R3)
**Storage**: `windows.json` (spec 021 records, optional new fields), `desktop.json` `editor.
tab_limit`
**Testing**: `cargo test -p divider-desktop --no-default-features` (pure modules); views by
`scripts/xwin.sh clippy`; behaviour by the owner (quickstart.md)
**Target Platform**: Windows 11 (primary), macOS, Linux desktop
**Project Type**: desktop client feature inside `crates/divider-desktop`
**Performance Goals**: tab-strip derivations O(n log n) for n ≤ 64 per draw; no RPC on draw; one
`changes.turns` per focused-session state change, one `task.repo` per focus change (cached)
**Constraints**: GPUI re-entrancy (never read/update an entity inside its own update: workspace →
card calls go through `cx.defer` where the card may call back), DESIGN.md (quiet chrome, no warm hue,
colour only in marks), keys never shadow terminal keys
**Scale/Scope**: ≤ 64 files per card, ≤ 8 stashed sets per card

## Constitution Check

| Principle | Check |
|---|---|
| I Server owns the workspace | Files stay on hosts; sets and recency are client view state; reopen reads fresh from the host |
| II One protocol | Only existing RPCs (`fs.*`, `changes.turns/list`, `task.repo`) — no client side channel |
| III Smallest complete change | One pure module `editor/tabs.rs` + extensions of `editor/model.rs`, `terminal/links.rs`, `windowing/layout.rs`; one existing dependency reused |
| IV Agent-agnostic | Turn data from spec 017 (daemon), not from agent-specific parsing |
| V Test what can break | Parsers (paths), ordering (recency, groups), eviction, disambiguation, persistence round trip: unit tests |
| VI Lightweight | No RPC per draw; derivations over ≤ 64 tabs |
| VII Every machine a host | Paths with Windows drives, `\` separators; `local` host same rules |

No violations.

## Project Structure

### Documentation (this feature)

```text
specs/024-smart-tabs/
├── spec.md  research.md  plan.md  data-model.md  quickstart.md  tasks.md  analysis.md
├── contracts/desktop.md
└── checklists/requirements.md
```

### Source Code (repository root)

```text
crates/divider-desktop/
├── Cargo.toml                      # + nucleo-matcher
└── src/
    ├── editor/
    │   ├── model.rs                # Tabs: recency, pins, keep (renamed pin), select, regroup
    │   └── tabs.rs                 # NEW pure: Switcher, search, labels, evict, groups, sets, agent turn
    ├── terminal/links.rs           # path:line links, file:// line suffixes
    ├── windowing/layout.rs         # CardRef::Editor optional pinned/recent/set/sets
    ├── settings.rs                 # editor.tab_limit
    ├── keys.rs                     # SwitchNext/Previous, SearchTabs, TogglePin keys
    └── ui/
        ├── editor.rs               # switcher overlay, search overlay, strip labels/groups/pins, eviction, sets
        ├── workspace.rs            # path links, agent counter (status line), set resolution & switching
        └── workspace/persist.rs    # records ↔ cards
```

**Structure Decision**: extend the existing editor model and card; one new pure module. No new crate.

## Complexity Tracking

None.

## Risks

- R-1 `ModifiersChangedEvent` on Windows when Ctrl is released after focus left the window: covered by
  the render-time check and Esc (research R1). Owner test on Windows.
- R-2 Set switches reopen files (one `fs.read` each) — slow hosts show loading tabs briefly.
- R-3 Agent counter depends on the agent state changing at turn end; agents without status (plain
  shells) never refresh it except on refocus.
- R-4 Views are compile-verified only on the VPS.
