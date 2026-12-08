# Tasks: Smart File Tabs

**Input**: `specs/024-smart-tabs/` — plan.md, spec.md, research.md, data-model.md,
contracts/desktop.md, quickstart.md. **Tests**: required for pure logic (constitution V); they run
with `cargo test -p divider-desktop --no-default-features`. GPUI views are checked by
`scripts/xwin.sh clippy`; behaviour by the owner (quickstart.md) on Windows.

Format: `- [ ] T### [P?] [US?] description — file(s)`. MVP order (brief), one commit per story:
US1 MRU → US2 search → US3 names → US4 auto-close → US5 path links → US6 groups → US7 agent files →
US8 tab sets.

## Phase 1: Setup

- [x] T001 Dependency `nucleo-matcher = "0.3"` (non-optional) for divider-desktop; `Cargo.lock` adds
  no new package — `crates/divider-desktop/Cargo.toml`.
- [x] T002 Pure module skeleton `editor::tabs` registered in `editor/mod.rs` — `crates/divider-desktop/src/editor/tabs.rs`.

## Phase 2: Foundational

- [x] T003 `Tabs` gains `recent` and `pinned`; `pin` renamed `keep`; `open/focus/close/cycle` maintain
  recency; `select(id)`, `toggle_pinned(id)`, `recent_order()`; tests: recency after open/focus/close,
  replaced preview leaves recency and pins, toggle pin keeps a preview — `src/editor/model.rs`,
  callers in `src/ui/editor.rs`. *Done without `recent_order()`: `recent` is a public field.*

## Phase 3: US1 — Recency switcher (P1) 🎯 MVP

- [x] T004 [US1] `Switcher::new/step/target`; tests: < 2 → None, forward starts at 1, backward at last,
  wrap both ways — `src/editor/tabs.rs`.
- [x] T005 [US1] Keys: `EditorKey::SwitchNext/SwitchPrevious` on Ctrl+Tab/Ctrl+Shift+Tab, positional
  keys unchanged; tests: distinct, not workspace keys — `src/keys.rs`.
- [x] T006 [US1] Card: actions `SwitchNext/SwitchPrevious`, switcher state, `on_modifiers_changed`
  commit on Ctrl release, `capture_key_down` Esc/Enter/↑/↓, 150 ms delayed overlay, click commit,
  render-time commit when Ctrl is up; `focus_active` after commit — `src/ui/editor.rs`.

## Phase 4: US2 — Search open tabs (P1)

- [x] T007 [US2] `search(query, entries)` over nucleo (path-aware, smart case) returning ranked hits
  and char positions in the shown path; empty query keeps order; tests: ranking prefers name hits,
  positions inside the string, no match → empty — `src/editor/tabs.rs`.
- [x] T008 [US2] Key `SearchTabs` Ctrl+E / Cmd+E in `Editor` and `Preview`; tests: not a workspace key,
  not an editor-table duplicate — `src/keys.rs`, `src/ui/editor.rs`.
- [x] T009 [US2] Search overlay (Command, `filterable(false)`, `on_query`, quick-open rows), palette
  command "Search open tabs…" — `src/ui/editor.rs`, `src/ui/files.rs` (row helper `pub(crate)`).

## Phase 5: US3 — Disambiguation (P2)

- [x] T010 [US3] `suffixes(entries)`; tests: unique → None, `a/x/mod.rs` vs `b/x/mod.rs` → `a/x`/`b/x`,
  mixed depths, case-insensitive names, same path on two hosts → host, Windows separators — `src/editor/tabs.rs`.
- [x] T011 [US3] Strip and switcher show the muted suffix — `src/ui/editor.rs`.

## Phase 6: US4 — Pins and auto-close (P2)

- [x] T012 [US4] `evict(recent, count, limit, closable)`; tests: limit 0 off, LRU order, skips
  unclosable, stops at limit, cannot go below — `src/editor/tabs.rs`.
- [x] T013 [US4] Setting `editor.tab_limit` (default 12, clamp 64); tests: default when absent,
  round trip, clamp — `src/settings.rs`.
- [x] T014 [US4] Key `TogglePin` (Ctrl+K Shift+Enter), palette command, tab context menu (Pin/Unpin,
  Close), pin icon instead of ×, eviction after each new tab — `src/keys.rs`, `src/ui/editor.rs`.

## Phase 7: US5 — Path links (P2)

- [x] T015 [US5] `PathRef` parsing and row detection (absolute, relative with separator, bare name
  with `:line`, `:l`, `:l:c`, `(l)`, `(l,c)`, trailing punctuation, versions refused); `file_link`
  with `:l[:c]` and `#Ll[Cc]`; tests per form, URL precedence, columns — `src/terminal/links.rs`.
- [x] T016 [US5] Terminal emits `OpenPath`; workspace resolves relative paths against the session's
  `cwd`, opens with `Goto` (existing tab focused) — `src/terminal/state.rs`, `src/ui/workspace.rs`.

## Phase 8: US6 — Groups (P3)

- [x] T017 [US6] `GroupKey`, `group_of`, `groups`, labels, colour index; `Tabs::regroup`; tests:
  longest root wins, separator boundary, root-level file, Other per host, agent override, labels drop
  shared repo, stable order — `src/editor/tabs.rs`, `src/editor/model.rs`. *`groups` became `labels` + `runs`.*
- [x] T018 [US6] Registry `roots` fed by the workspace (session projects + explorer root); strip
  draws labels, dots (ANSI cool hues), collapse — `src/ui/editor.rs`, `src/ui/workspace.rs`.

## Phase 9: US7 — Agent files (P3)

- [x] T019 [US7] `AgentTurn`, `newest_turn(namespaces, session)`, counter text; tests: picks the
  session's namespace, skips running/empty turns, newest first, singular/plural — `src/editor/tabs.rs`.
- [x] T020 [US7] Workspace: fetch turns on focused-session change/state change, status-line counter
  with dismiss, open (list → kept tabs with group override → diff card), palette command — `src/ui/workspace.rs`, `src/ui/editor.rs`.

## Phase 10: US8 — Tab sets (P3)

- [x] T021 [US8] `SetKey`, `TabStash`, `Sets::switch_plan`, stash cap 8; tests: first resolution
  adopts, stash/restore round trip, modified docs kept, cap — `src/editor/tabs.rs`. *`switch_plan` became
  `Sets::switch`, which stashes and returns `SwitchPlan { close, open }`.*
- [x] T022 [US8] Card: `switch_set` (stash, close unmodified, open stash fresh, restore pins/recency/
  active, empty state with Back), set chip + Back button — `src/ui/editor.rs`. *As `leave_set` +
  `restore_tabs`.*
- [x] T023 [US8] Workspace: resolve key with `task.repo` on focus change (cached), switch all cards,
  remember previous key, Back — `src/ui/workspace.rs`. *No cache map and no stored previous key:
  the last asked folder is kept, re-asked on terminal focus; Back = the set stashed last (research.md).*
- [x] T024 [US8] Persistence: `CardRef::Editor` optional `pinned/recent/set/sets`, normalisation, card
  kept with stashes only; restore applies them; tests: old record loads, round trip, out-of-range
  indices dropped — `src/windowing/layout.rs`, `src/windowing/tests.rs`, `src/ui/workspace/persist.rs`.

## Phase 11: Polish

- [x] T025 ADR-036 (Polish) after ADR-035; research "Decisions taken during implementation" — `docs/decisions.md`, `specs/024-smart-tabs/research.md`.
- [x] T026 Gates: `scripts/xwin.sh clippy -p divider-desktop -p divider-client -p divider-core -- -D warnings`,
  `cargo fmt --all --check`, `cargo clippy -p divider-desktop --no-default-features --all-targets -- -D warnings`,
  `cargo test -p divider-desktop --no-default-features`. *2026-12-08 at 9933e7f: all clean; 405 tests
  pass. GUI behaviour is compile-checked only (owner: quickstart.md on Windows).*

## Dependencies

T001–T003 before every story. US1 → US2 → … → US8 in order (one commit each); US6 needs T003's
`regroup`; US7 needs US6's group override; US8 needs US4's pins and T024 for persistence.
