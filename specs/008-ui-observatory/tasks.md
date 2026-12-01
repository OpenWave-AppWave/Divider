# Tasks: Desktop UI Redesign — "Obserwatorium"

**Input**: plan.md, research.md, data-model.md, contracts/desktop-ui.md, quickstart.md

**Tests**: required by constitution V for every plain-Rust rule (host tests); GPUI views are
verified by xwin clippy and owner captures (plan Complexity Tracking).

## Format: `[ID] [P?] [Story] Description`

## Phase 1: Setup

- [x] T001 Replace Instrument Sans / Monaspace Neon with Geist 1.9.2 (Regular, Medium, SemiBold) and Geist Mono 1.9.2 (Regular, Bold, Italic, Bold Italic) + `LICENSE-Geist.txt` in `crates/divider-desktop/assets/fonts/`; verify Polish glyphs (research R13); update `FONTS`, `UI_FAMILY`, `MONO_FAMILY`, `MONO_SIZE` 13.5
- [x] T002 `--demo` flag in `crates/divider-desktop/src/cli.rs` (conflicts with `--bench`/`--remote`/`--replay`), USAGE, tests

## Phase 2: Foundational (blocks every story)

- [x] T003 `crates/divider-desktop/src/palette.rs`: night/dawn `Tokens` (data-model table), OKLab/OKLCH ↔ sRGB, WCAG contrast, `mix`, `lerp_oklch`, tests that the documented OKLCH matches each token
- [x] T004 `crates/divider-desktop/src/glass.rs`: `Glass` levels + slider mapping (R4), system-material worst-case composites (R3), `Surface`, text-usage table; tests: every (token, surface) pair ≥ 4.5:1 (text) / ≥ 3:1 (marks, non-text) at 70/85/100 % and solid, levels clamp, overlays ≥ 0.95 and thicker than chrome
- [x] T005 `crates/divider-desktop/src/ui/theme.rs`: `Look` (tokens → `Hsla`, levels, `card()`, edges with inset catch-light, overlay shadow), install through `Theme::change` + `Theme::update` (R17); rename every `Pryzmat` use (`terminal/element.rs`, `ui/pane.rs`, `ui/workspace.rs`, `bench/runner.rs`)
- [x] T006 `crates/divider-desktop/src/ui/platform.rs`: `reduced_motion()` (Windows `SPI_GETCLIENTAREAANIMATION`, else false)

## Phase 3: User Story 1 — Who needs me, at a glance (P1)

- [x] T007 [US1] `crates/divider-desktop/src/roster.rs`: `Row`, `RowKey`, `Group`, `Mark`, `Roster` (apply sessions/status/removed, local pane rows), grouping + ordering, row text (agent, project, second line, age), recency curve + floor colour, counts, status-line text, window title, palette order, `mark_seen`; tests for each
- [x] T008 [US1] `crates/divider-desktop/src/remote.rs`: session-id slot and focus sender on `RemoteSource` (pump calls `Attachment::set_focused`, so viewing a done agent marks it seen — US1 AS4); `watch_host` (list every 5 s + status feed + connection state → `HostEvent`s on a channel)
- [x] T009 [US1] `crates/divider-desktop/src/ui/marks.rs`: drawn marks (diamond, arc with sweep angle, check on disc, cross, ring, dashed ring)
- [x] T010 [US1] `crates/divider-desktop/src/ui/sidebar.rs`: sidebar view — jump field, pinned Needs you, scrolling groups, two-line rows, ages, selection + red-light tick, tooltips, recency colour, click → select; animation timer (≤ 24 fps, only with working rows, off with reduced motion) and 30 s age refresh
- [x] T011 [US1] `crates/divider-desktop/src/ui/workspace.rs`: roster ownership, host watchers (R9), title-bar tab strip with marks, single-pane centre + "Show all panes" grid (R10), row click → select or attach, status line with drawn marks, window title badge (R12); in `--bench` no watchers and no animation (replay rows only), so the spec 001 frame gates measure the same work plus a static sidebar
- [x] T012 [US1] `crates/divider-desktop/src/ui/pane.rs`: card header (agent, project · host · cwd, status phrase / connection state), `title_bar → false`, `inner_padding → false`, row summary setter, session id reader, focus reported to the session (focused pane of the active window)

## Phase 4: User Story 2 — Clear glass that stays readable (P1)

- [x] T013 [US2] ANSI-16 night/dawn in `palette.rs` (R5) + `terminal_colors`; tests: L/C bounds, every text index ≥ 4.5:1 on the content worst case, ANSI vs status OKLab distance ≥ 0.06, bright ordering
- [x] T014 [US2] Cell minimum contrast (R6): `palette::ensure_contrast` + use in `terminal/colors.rs` `Palette::style` (skip default/faint/invisible); tests
- [x] T015 [US2] `crates/divider-desktop/src/settings.rs`: load/save `desktop.json`, clamp, path per OS; tests
- [x] T016 [US2] Glass dialog (title-bar gear and palette) with gpui-kit `Slider` 70–100 (live look update, save on release, disabled when glass unavailable); solid fallback stays automatic (transparency off / RDP) and `--opaque`

## Phase 5: User Story 3 — A calm, precise shell (P1)

- [x] T017 [US3] Command palette `crates/divider-desktop/src/ui/palette_view.rs` (Ctrl K, gpui-kit `Command` in a 97 % dialog, groups Agents/Hosts/Commands, custom two-line agent rows, footer hint)
- [x] T018 [US3] Empty state in the content card (contract) and the host dialog restyled on raised glass; focus ring = text colour on every custom control; live OS night/dawn switch re-applies look + terminal colours

## Phase 6: User Story 4 — Every render seen before delivery (P2)

- [x] T019 [US4] `crates/divider-desktop/src/demo.rs`: 30-session fixture across 4 hosts and canned ANSI screens; tests (counts per state/host, unique keys, every mark present, screens non-empty)
- [x] T020 [US4] `--demo` start in `crates/divider-desktop/src/ui/mod.rs` + workspace demo mode: demo roster, demo panes per row on click (replay of the canned screen), F2/F3/F4 toggles, no watchers, no settings write

## Phase 7: Polish

- [x] T021 Rewrite `DESIGN.md` from the built world (tokens, glass, components, marks, rules, TUI mapping note); update `AGENTS.md` (DESIGN line, SPECKIT plan pointer), `docs/decisions.md` (ADR-016 Obserwatorium replaces ADR-013's Pryzmat palette)
- [x] T022 Fill research "Decisions taken during implementation"; mark tasks done
- [x] T023 Verification: `cargo fmt --check`; host clippy `-p divider-desktop --no-default-features --all-targets -D warnings`; `scripts/xwin.sh clippy -p divider-desktop -- -D warnings`; `cargo test -p divider-desktop --no-default-features`
- [ ] T024 Release `divider-desktop.exe` → `artifacts/001/`, delete release dirs, report disk

## Dependencies

- T001–T002 → T003–T006 → stories. T007 before T010/T011/T017/T019. T013 needs T003. T016 needs T004/T005/T015. T020 needs T019 and T011. T021–T024 last.
- US1 and US2 share `workspace.rs`/`theme.rs`; one implementer, sequential.
