# Specification Analysis Report (/speckit-analyze, 2026-12-07)

Artifacts: spec.md, plan.md, tasks.md (+ research.md, data-model.md, contracts/, quickstart.md),
constitution v1.1.0, DESIGN.md, spec 013 (data-model, contracts feed/release/desktop-install/
desktop-ui/cli), `crates/divider-client/src/update/*`, `scripts/release.sh`, `scripts/conpty.sh`,
`crates/divider-desktop/src/{settings,updater}.rs`, `ui/updates_view.rs`, `crates/divider-cli/src/
{update,links}.rs`, `crates/divider-core/src/settings.rs`. No CRITICAL findings. HIGH and MEDIUM
findings were resolved in the artifacts (owner unreachable: integrator-proxy); the table lists the
resolution.

| ID | Category | Severity | Location(s) | Summary | Resolution |
|----|----------|----------|-------------|---------|------------|
| H1 | Inconsistency | HIGH | research R1, 013 `feed::parse` vs one list per GitHub release | 013 refuses a list whose channel differs from the requested one and relies on a re-signed preview mirror; a GitHub stable release carries one `stable` list, so preview clients would refuse every stable release | Client rule: preview accepts `stable` lists, stable refuses `preview` (FR-021, data-model "Verification additions", client-github "Channel rule", T010); trusted comment checked against the list's own channel |
| H2 | Underspecification | HIGH | FR-019, research R4 | Fetching `releases/latest/download/manifest.json` and `.minisig` separately can mix two releases when one is published in between → spurious "bad signature" | Tag resolved first (redirect or API), everything fetched by tag (FR-019, ReleaseRef, T012) |
| H3 | Security | HIGH | FR-030, research R10 | .NET (PS 5.1/7) has no Ed25519/BLAKE2b and macOS has no usable OpenSSL, so "verify the signature" had no implementable path in the installers | Pinned minisign with SHA-256 in the script (0.12 Windows/Linux; 2.0.0 macOS because 0.12's macOS build is arm64-only — observed), verified against our 288 list on the VPS; fail closed (D5, install-scripts contract, T020/T022) |
| H4 | Coverage | HIGH | FR-015, T016 | GitHub as the default source makes every test `HOME` without `[update]` reach GitHub when the TUI starts (background refresh) | T016: test harnesses write `[update] source` = a missing folder; no production test seam |
| H5 | Inconsistency | HIGH | 013 `NoSource`, FR-015 | With absent = GitHub, `State::NoSource`, its focus rule and the CLI "no update source" error become unreachable; leaving them would be dead code and a contradictory panel | Removed (data-model "Desktop update state", client-github "Parsing", T016–T018); rollback safety kept by storing GitHub as absent |
| H6 | Underspecification | HIGH | FR-014, US2 #7 | Existing installs (288) cannot read a GitHub source; without a path they never get GitHub builds except by reinstall | Absolute asset URLs in the list (accepted by 013's resolver, `feed.rs:333-338`) make a folder bridge possible: copy the pre-release list + signature into `preview/` (research R12, github-release "Bridge", quickstart §3b) |
| M1 | Ordering | MEDIUM | T005 (install-script key check) vs US3/US4 | The publish-time check that installers carry `keys.rs` keys would fail the gate run before the scripts exist | Check applies to scripts that exist; NOTES' install paragraph only when both exist (github-release step 3, "Notes") |
| M2 | Coverage | MEDIUM | SC-007 for Windows | No automated tamper test for `install.ps1` (no PowerShell on the VPS) | `DIVIDER_INSTALL_BASE` maps GitHub download URLs to a local tree, so real release lists work offline; quickstart §4 row 8 tamper test on Windows (T021); `pwsh` parse check when available |
| M3 | Underspecification | MEDIUM | FR-025, US3 #5 | A fresh install of a pre-release with the default `stable` channel would never see updates while no stable release exists | Default channel follows the build when nothing is saved (`Channel::of`, T003, T015, T017) |
| M4 | Dependency | MEDIUM | FR-002, research R7 | Native MSVC + ghostty source build on `windows-2025` has never been run; today's binaries are cross-built with lld + prebuilt library | `workflow_dispatch` dry run before the first tag (quickstart §2), ordered fallbacks (prebuilt + rust-lld, then `xwin.sh` on Linux), owner re-tests the desktop from the first GitHub release (plan Risk 1) |
| M5 | Performance | MEDIUM | SC-001 | ≤ 60 min per release is unmeasured (thin LTO, codegen-units 1, 4-vCPU Windows, 3-CPU macOS) | Measured at the gate T009; jobs run in parallel; no target cache by design (reproducibility) — revisit only if the gate misses the budget |
| M6 | Security | MEDIUM | plan Risk 5 | The backup signing key and its password file are still on the VPS (observed), against 013's rule | Quickstart §1 owner reminder; ADR-035 "Czeka na właściciela" |
| M7 | Coverage | MEDIUM | FR-008 notes | Notes needed the previous release, which the publish job did not have | `--published FILE` for `github` too; publish job writes it with `gh release list` (workflow step 5) |
| M8 | Inconsistency | MEDIUM | data-model vs desktop-ui | "No release" was modelled as a failure in one place and an `Idle` line in another | `Check.result` gains `NoRelease(Channel)` shown as an `Idle` line; rate limit stays a failure (data-model, client-github, desktop-ui aligned) |
| M9 | Coverage | MEDIUM | tasks constrained-field citations | T008 did not cite `GitHubRelease.tag_name`, `.body`, `.assets` | Added to T008 |
| L1 | Terminology | LOW | spec "release list", plan/contracts "manifest" | Two names for one file | Spec defines "Release list (manifest)" in Key Entities; contracts use `manifest.json` |
| L2 | Edge case | LOW | install scripts with `DIVIDER_CHANNEL=preview` | When the newest release overall is stable, a "preview" request installs that stable build, whose app then follows stable | Accepted: same result as 013's "stable reaches preview"; the panel switches channel in one click |
| L3 | Concurrency | LOW | workflow `concurrency: release` | A dry run holds the group and delays a tag run | Accepted (dry runs are rare and manual) |
| L4 | Constitution | LOW | AGENTS.md "ask the owner ≥ 3 questions" | Owner unreachable for details | Round 14 answered six questions; five Clarifications + D1–D12 recorded as integrator-proxy decisions |
| L5 | Scope | LOW | FR-003, round 14 #3 "macOS desktop if feasible" | Feasibility unknown until a run | Non-blocking job + artifact; outcome recorded at the gate (T009) and in ADR-035 (T029) |
| L6 | Error codes | LOW | brief "150–159" | No protocol change needs codes | Reserved and unused (D11, spec Assumptions, ADR-035) |

## Coverage summary

| Requirement | Tasks | Notes |
|---|---|---|
| FR-001 | T007 | triggers |
| FR-002 | T007, T009 | builds + smoke |
| FR-003 | T008, T009 | macOS desktop artifact |
| FR-004 | T007, T008 | smoke, `needs` |
| FR-005 | T005, T006 | absolute URLs, same packages |
| FR-006 | T005, T006 | zip |
| FR-007 | T005, T008 | sign + verify against `keys.rs` |
| FR-008 | T005, T008 | draft → publish, flags, notes |
| FR-009 | T005 | channel from version |
| FR-010 | T008, T009 | environment secret, log check |
| FR-011 | T002 | `release-test.sh` unchanged and green |
| FR-012 | T004, T006 | tag rules |
| FR-013 | T004, T006 | newer rule |
| FR-014 | T004, T009, T019 | > 288; bridge |
| FR-015 | T013, T015–T018 | GitHub source, defaults |
| FR-016 | T013, T017 | saved sources kept |
| FR-017 | T012, T019 | 0 / 1 counted requests |
| FR-018 | T012, T014 | selection |
| FR-019 | T012, T013 | by tag |
| FR-020 | T013, T014 | tag check |
| FR-021 | T010, T014 | channel rule |
| FR-022 | T011, T012, T014 | https, limits |
| FR-023 | T012, T013, T016, T017 | rate limit text, no retry |
| FR-024 | T013, T016, T017 | no-release texts |
| FR-025 | T003, T015, T017 | default channel |
| FR-026 | — | unchanged 013 behaviour; regression by existing tests (T030) |
| FR-027 | T013, T017, T025 | zip URL |
| FR-028–FR-033 | T020, T021 | Windows installer |
| FR-034–FR-037 | T022–T024 | Unix installer |
| FR-038–FR-040 | T025–T027 | panel |
| FR-041 | T028 | README |
| FR-042 | T029 (+ quickstart, ADR-035 drafted) | docs |
| SC-001 | T009 | measured |
| SC-002 | T006, T009 | verified |
| SC-003 | T019, T021, T027 | update offered |
| SC-004 | T012, T019 | request count |
| SC-005 | T021 | Windows timing |
| SC-006 | T024 | Unix timing |
| SC-007 | T014, T023, T021 | tamper cases |
| SC-008 | T008, T009 | key isolation, log check |

## Constrained-field coverage

| Field (`Entity.field`) | Implementing tasks | Notes |
|---|---|---|
| `ReleaseTag.name`, `.base`, `.count`, `.commit`, `.channel`, `.prerelease`, Newer rule | T004 | tested in T006 |
| `AssetName` | T005 | |
| `Manifest.channel`, `.version`, `.commit`, `.url` (GitHub differences) | T005 | |
| `GitHubRelease.tag_name`, `.name`, `.prerelease`, `.make_latest`, `.draft`, `.body`, `.assets` | T008 (body from T005) | |
| `UpdateSource` rules (variants, `GITHUB_REPO`, saving, `Display`, `zip`) | T013 | T012 owns `GITHUB_REPO` |
| `ReleaseRef.tag`, `.manifest`, Locating rules, GitHub response errors | T012 | |
| `UpdateError` additions | T013 | |
| Verification additions (step 4, 5b, URLs) | T010, T013 | |
| `Channel::of(version)` | T003 | |
| Desktop `updates.source`, `.channel` | T017 | |
| CLI `[update].source`, `.channel` | T015 | |
| Desktop update state (`NoSource`, `Check.result`, `Unmanaged`) | T017 | |
| Panel source choice (`SourceKind`, select rules) | T025, T026 | |
| Windows install layout (6 fields) | T020 | |
| Linux/macOS install layout (4 fields) | T022 | |
| Workflow secrets and settings (`Environment`, `Secret`, `Key file in CI`, `Token`) | T008, T009 | |

All constrained fields have an implementing task with an explicit data-model.md citation; no task
restates a constraint that contradicts data-model.md.

## Constitution alignment

No violations. II: no protocol change (update logic stays in `divider-client`, shared by all
clients). III: no new crate; two justified additions (pinned minisign download, one API request) in
plan Complexity Tracking. V: every parser, the tag rules, verification and installer failure paths
have tests; the workflow is verified by the gate. VII: one place per platform concern (workflow
matrix; installer platform maps mirror `bootstrap::local_platform`).

## Metrics

- Functional requirements: 42; success criteria: 8 (all buildable or measurable through tasks)
- Tasks: 30 (Setup 1, Foundational 2, US1 6, US2 10, US3 2, US4 3, US5 3, Polish 3)
- Coverage: 41/42 FR with ≥ 1 task (FR-026 is "unchanged" by design); 8/8 SC
- Ambiguities open: 0; duplications: 0; CRITICAL: 0; HIGH open: 0 (6 resolved); MEDIUM open: 0 (9
  resolved or mitigated with a gate measurement)

## Next actions

- Proceed to `/speckit-implement` in MVP order: Phases 1–3, stop at the gate T009 (needs the owner's
  OK for quickstart §1: environment, secret, recommended immutable releases and tag ruleset).
- After the gate: record the macOS desktop outcome and run time; continue with US2, then US3/US4, US5,
  Polish.
