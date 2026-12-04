# Implementation Plan: Usage and Subscription Limits Counter

**Branch**: `014-usage-limits` | **Date**: 2026-12-01 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/014-usage-limits/spec.md`

## Summary

A new daemon module `divider-core/src/usage/` collects what the agents themselves expose: Claude
Code's status line input (limits, cost) through a status line command added to the spec 003
session-only settings that chains the owner's own status line; Claude transcripts, Codex rollouts,
omp logs and Gemini chats tailed incrementally for tokens (deduplicated per request); Codex limits
from rollouts; and, only while someone watches, `codex app-server` and per-provider `omp usage`
probes (≤ 1 per 5 min per account home) plus `claude auth status --json` for non-secret Claude
identity. Never an Anthropic endpoint (omp's Anthropic figures come from omp's local history),
never a credential file. Accounts get a hashed non-secret key; dollars come from the agent's cost
or a shipped, overridable price table and are always marked as estimates. Readings ride on
`status.subscribe {usage: true}` (capability `usage`) as `usage.snapshot` / `usage.changed`, plus
`usage.get` and `usage.report`; account readings are stored in `state/usage.json` and survive
restarts and handover. `divider-client` merges accounts across hosts (freshest window wins, never
summed); the desktop shows a colourless Limits block and per-row usage text, the TUI a sidebar
footer and pane-title suffix, the CLI `divider usage`. No alerts.

## Technical Context

**Language/Version**: Rust stable (≥ 1.96), edition 2024.

**Primary Dependencies**: existing only — `serde`/`serde_json` (JSONL and probe output), `toml`
(price table, settings), `sha2` 0.10 (account key; already a `divider-core` dependency), price
`match` = exact id or a prefix ending in `*` (`starts_with`, no glob crate), `tokio`
(process spawning for probes, timers), `gpui`/`gpui-kit` (desktop), `ratatui` (TUI), `clap` (CLI).
No new crate.

**Storage**: host `~/.divider/state/usage.json` (0600; accounts + session file pointers, no
secrets); per instance `run/<instance>/claude-settings-hooks.json` (new) next to the existing
`claude-settings.json` (now with `statusLine`); optional owner file `<config>/divider/prices.toml`.

**Testing**: `cargo test`. Unit: transcript/rollout/omp/Gemini parsers on fixtures (dedupe,
subagents, premium skip, window classification, cumulative Codex tokens), account key derivation,
window update rule, 8-day expiry, price matching and cost, path allow-list (SC-006), probe due
logic and throttle (SC-005 with a fake clock), `usage.report` validation, stored file round trip
and lineage filter, status line owner-command lookup and loop guard, coalescing ≤ 1/s, client
merge (SC-004), formatters. Integration: daemon + fake `claude`/`codex`/`omp` scripts on `PATH`
under a private HOME (`tests/usage.rs`): status line chain byte-identical and latency (SC-003),
report → snapshot within 5 s (SC-001 automated part), `divider usage` table/JSON/older daemon
(SC-007), relay of session usage through an instance. UI: TUI `insta` snapshots; desktop GPUI
headless test of the Limits block and row text. Live (sparingly, owner's accounts, quickstart):
Claude Code on the VPS and on Windows.

**Target Platform**: daemon on Linux x86_64/aarch64, macOS, Windows (spec 007); `/proc` rollout
discovery only on Linux, the cwd/time rule elsewhere. Desktop Windows (primary), macOS, Linux.

**Project Type**: Rust workspace (proto, core daemon, client library, CLI/TUI binary, desktop).

**Performance Goals**: chip updated ≤ 5 s after a Claude response (status line runs after the
message; report + coalescing ≤ 1 s); status line chain overhead ≤ 50 ms p95; `divider usage` ≤ 6 s
with probes (probe limit 10 s, answer cut at 5 s).

**Constraints**: idle daemon does no usage work beyond status-change-driven tail reads; no probes
without a usage subscriber; no network of its own; no credential file opened; protocol additions
only behind `usage`; spec 003/009 ordering guarantees kept (usage published under the status lock).

**Scale/Scope**: tens of agent sessions per host; transcripts up to tens of MB; ≤ a handful of
accounts.

## Constitution Check

*GATE: passed before Phase 0, re-checked after Phase 1.*

| Principle | How this plan complies |
|---|---|
| I. Server owns the workspace | Readings, file tails, probes and the stored state live in the daemon on the host where the agents run; clients only merge and render. A client never reads agent files or runs probes. |
| II. One protocol, many clients | `usage.*` and `status.subscribe {usage}` are `divider-proto` additions behind capability `usage`; desktop, TUI and CLI use `divider-client`; agents read usage through `divider usage` (in the manual). Compatibility in contracts/rpc.md. |
| III. Smallest complete change | No new crate; reuses the spec 003 settings/hook pipeline, the status subscription and lock, spec 009 relay and capability rule; one module; prices in a data file; probes only where the owner allowed them; no history, alerts or estimates beyond dollars. Validation at the trust boundary (`usage.report`, transcript path, file allow-list) kept. |
| IV. Agent-agnostic, standards-first; no OAuth tokens | Uses only what agents publish (status line API, their own files and commands). Divider never reads, proxies or stores provider tokens; no undocumented endpoint (FR-007/FR-008). Agent-specific parsing sits in one module per agent. |
| V. Test what can break | Parsers, dedupe, merge, key derivation, validation, path allow-list, throttling, persistence and the status line chain are all tested (Testing above). |
| VI. Lightweight | Work only for subscribed connections and live agent sessions; incremental tails; probes ≤ 1/5 min/home; notifications coalesced to 1/s. |
| VII. Every machine is a host | Same module on Linux, macOS and Windows; platform differences limited to rollout discovery (`/proc` vs cwd/time rule) and the shell used for the owner's status line command, each in one function. |

No violations; Complexity Tracking is empty.

## Dependencies (contract points)

| Spec | Exact point | Use | If not final |
|---|---|---|---|
| 009 | `contracts/protocol-v2.md` "Version and capability negotiation" (`HelloParams/HelloResult.capabilities`) and "Versioning rule" | capability `usage` | — (009 implemented on its branch; must be merged first) |
| 009 | `contracts/handover.md` step 8.4 (ids and `lineage` kept) and `HelloResult.lineage` | filter of stored session pointers (research R11) | — |
| 009 | `contracts/instances.md` "Forwarding" (status notifications republished with mapped ids) | usage relay rows (contracts/rpc.md "Relay") | — |
| 010 | `data-model.md` "Key badge" `SessionInfo.keys[].env` | API billing classification | Absent → spawn environment only (research R4); a later merge adds one check |
| 011 | `contracts/hosts.md` "Startup policy" and desktop `HostState` / cached rows (`contracts/desktop.md`) | which hosts the desktop subscribes with usage; offline records kept | Until merged: the hosts the desktop already watches |
| 011 | host links reuse the 009 relay (`research.md` R9) | session usage of remote helpers | Without 011: instances relay only |
| 003 | `contracts/claude-hooks.md` (settings file, wrapper, `divider hook claude`), `contracts/status-rpc.md` (subscribe ordering, `SessionStatus.agent`) | status line injection, delivery | on main |
| 004 | `contracts/cli.md` "Target host", errors, exit codes; `contracts/skill.md` size/parse tests | `divider usage`, manual | on main |
| 005 | `contracts/tui.md` "Regions" | footer and pane title | on main |
| 007 | `contracts/sessions.md` Windows argv injection and PowerShell function | settings path per session | on main |
| 008 | `contracts/desktop-ui.md` "Sidebar", DESIGN.md tokens | Limits block, row line | on main |

Order: implement after 009 is merged (capability names, relay); 010/011 points are optional
branches inside one function each.

## Project Structure

### Documentation (this feature)

```text
specs/014-usage-limits/
├── spec.md
├── plan.md                 # this file
├── research.md             # R1–R16, decisions taken while the owner was away
├── data-model.md
├── quickstart.md           # owner test steps (Windows + VPS)
├── contracts/
│   ├── rpc.md              # capability usage, status.subscribe {usage}, usage.get/report, notifications, relay
│   ├── claude-statusline.md# settings variants, hook claude-statusline, hook claude additions
│   ├── sources.md          # file formats, discovery, allow-list, probes, price table
│   ├── client-api.md       # StatusOptions, StatusEvent::Usage, UsageBoard, formatters
│   ├── cli.md              # divider usage, manual section
│   └── ui.md               # desktop Limits block, row line, palette; TUI footer, pane title
├── checklists/requirements.md
├── tasks.md
└── analysis.md
```

### Source Code (repository root)

```text
crates/
├── divider-proto/src/rpc.rs              # capability USAGE, usage types, params, methods, code 60
├── divider-proto/src/skill.md            # "Usage and limits" section
├── divider-core/src/
│   ├── settings.rs                       # [usage] claude_statusline
│   ├── status/hooks.rs                   # two settings files, statusLine entry, DIVIDER_CLAUDE_SETTINGS, wrapper var, hook claude usage.report
│   ├── status/statusline.rs              # `divider hook claude-statusline` (lookup, chain, report)
│   ├── usage/mod.rs                      # UsageHub: accounts, sessions, publish/coalesce, report handling, expiry
│   ├── usage/files.rs                    # allow-list, TrackedFile tail reader, discovery (/proc, cwd/time)
│   ├── usage/claude.rs                   # transcript parser + dedupe; claude auth status probe
│   ├── usage/codex.rs                    # rollout parser; app-server probe
│   ├── usage/omp.rs                      # log parser; omp usage / history probes
│   ├── usage/gemini.rs                   # chat file parser (only if T002 confirms the format)
│   ├── usage/account.rs                  # key derivation, labels, window update rule
│   ├── usage/prices.rs + prices.toml     # price table, override, cost
│   ├── usage/store.rs                    # state/usage.json load/save
│   ├── usage/testdata/                   # fixtures (claude, codex, codex-app-server, omp, gemini)
│   ├── server.rs                         # dispatch usage.get/report, subscribe flag, spawn env choice
│   └── relay.rs (009)                    # forward usage when the other daemon offers it
├── divider-client/src/
│   ├── lib.rs                            # StatusOptions, subscribe_status_with, usage(), StatusEvent::Usage
│   └── usage.rs                          # UsageBoard, MergedAccount, usage_fmt
├── divider-cli/src/
│   ├── main.rs                           # `usage` verb, hidden `hook claude-statusline`
│   ├── usage.rs                          # table + JSON
│   └── tui/{app.rs,view.rs}              # board, sidebar footer, pane title
├── divider-cli/tests/usage.rs            # end-to-end with fake agents
└── divider-desktop/src/
    ├── roster.rs                         # board, AccountChip, Row.usage
    ├── ui/sidebar.rs                     # Limits block, row usage text
    ├── ui/palette_view.rs                # "Show usage" overlay
    └── glass.rs                          # meter contrast test
```

**Structure Decision**: one daemon module `usage/` with a file per agent (each owns its parser and
probe) — agent-specific knowledge stays together and is replaceable; the status line command lives
next to the existing hook code in `status/` because it shares its settings files and connection
code. No new crate.

## Complexity Tracking

None.
