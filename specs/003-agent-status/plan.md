# Implementation Plan: Agent Status (OSC 7501, hooks, screen fallback)

**Branch**: `003-agent-status` | **Date**: 2026-11-30 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/003-agent-status/spec.md`

## Summary

The daemon becomes the single owner of agent status. Every session's PTY output passes through a
small streaming scanner (own code, `divider-core::status::scan`) before the resume ring and the
emulator: it removes OSC 7501 capability probes from the stream and answers them on the PTY at once
(before any DA1 reply, whoever is attached), and reports OSC 7501 program status, OSC 133 `A`
prompts and RIS to a per-session tracker. The tracker keeps the 7501 records (rev 0.4 rules and
limits), merges them with Claude Code hook events and, for agents that do not report, with status
inferred from per-agent TOML screen rules, and rolls everything up into one summary (state, kind,
message, progress, source, agent, turn, seen). The summary is part of `SessionInfo`, readable in
full through `status.get`, and streamed to any client through `status.subscribe`
(`status.snapshot` first, then `status.changed`/`status.removed` in order). Claude Code gets
session-only hooks through `--settings`: a `claude` wrapper first on the session's `PATH`, an
exported bash function of the same name (survives startup files that reorder `PATH`), and argv
injection when the session program is Claude Code itself. Hooks report back through the installed
`divider hook claude` command over the daemon socket. The CLI shows status in `divider list` and
gets `divider status [session] [--follow] [--json]`. All protocol changes are additive.

## Technical Context

**Language/Version**: Rust 1.100.1 stable, edition 2024.

**Primary Dependencies**: existing `ghostty-vt =0.9.0` (screen text for rules), `portable-pty 0.9`
(foreground process group via `tcgetpgrp`), `tokio`, `serde`, `serde_json`, `libc`; new: `memchr 2`
(already in the tree through `serde_json`, used directly by the scanner) and `toml 1` (no default features: `std`, `parse`, `serde`; already locked for the desktop build)
(screen-rule and settings files, ADR-007's config format). No OSC 7501 crate (research R2), no regex
(rules use case-insensitive substring matchers, R6), own 25-line base64 decoder (R2).

**Storage**: files only. Daemon-written, per instance: `~/.divider/run/<instance>/agent-bin/claude`
(wrapper) and `~/.divider/run/<instance>/claude-settings.json`. Owner-written, optional:
`$XDG_CONFIG_HOME/divider/settings.toml` (`[status] claude_hooks`) and
`$XDG_CONFIG_HOME/divider/agent-detection/<agent>.toml`. No owner file is ever written.

**Testing**: `cargo test`. Unit tests: scanner (split chunks, probe removal, holdback flush, limits,
flood), OSC 7501 parser (every key and limit), record store (ids, clear subtree, LRU, lifetime),
tracker (source ranking, freshness, turn, seen, exit/prompt/RIS), screen rules (shipped files,
override, reload, recorded Gemini/Cursor screens), hook event mapping, wrapper + bash function +
argv injection in real PTY sessions with a fake `claude`, settings files untouched under a fake
HOME. Session tests: probe answered once and before DA1 with and without clients, recorded streams
(Claude Code and omp recorded live, Codex/Pi/OpenCode synthesized), exact resume with status and
probe traffic. E2E through the spec 002 sshd harness: subscribe/reconnect, `divider list/status`,
hook command, 100-cycle exact resume with probes (ignored test). Live runs (ignored test, manual):
`claude` and `omp` on the owner's accounts.

**Target Platform**: daemon on Linux x86_64/aarch64 and macOS (foreground process name on macOS
from `proc_pidpath` only); clients unchanged (Windows, Linux, macOS).

**Project Type**: Rust workspace (proto, core daemon, client library, CLI binary).

**Performance Goals**: status change reaches a subscriber < 200 ms (SC-003; published within one
50 ms coalescing window); scanner ≥ 20× faster than the emulator on the same bytes so it adds < 5 %
(SC-006, R8).

**Constraints**: ≤ 256 records per session, 4096-byte sequences, ≤ 1 MiB status memory per session;
probe holdback ≤ 10 bytes for ≤ 20 ms; exact resume (spec 002 SC-001) unchanged; protocol version
stays 1 (additive, R10); `divider-client` public API only grows.

**Scale/Scope**: tens of sessions per host, a handful of subscribers.

## Constitution Check

*GATE: passed before Phase 0, re-checked after Phase 1.*

| Principle | How this plan complies |
|---|---|
| I. Server owns the workspace | Probe answering, records, hooks, inference and the seen flag all live in the daemon; status survives client disconnects and is independent of the client terminal. |
| II. One protocol, many clients | New capability exposed first as JSON-RPC methods/notifications in `divider-proto` (contracts/status-rpc.md); the CLI uses `divider-client` only; the hook command uses the same socket protocol. Additive change, compatibility note in R10. |
| III. Smallest complete change | One new module tree in `divider-core` (`status/`), two dependencies (`memchr` already compiled in, `toml` for the ADR-007 config format), no regex, no OSC crate, no file watcher (mtime polling on use). |
| IV. Agent-agnostic, standards-first | OSC 7501 first; Claude Code hooks second (session-only `--settings`, never owner files, no tokens touched); screen rules last and marked `screen` (inferred). |
| V. Test what can break | Parser, scanner, record store, tracker, rules, hook mapping, wrapper and probe ordering all get tests; exact-resume suites rerun with status traffic. |
| VI. Lightweight | Scanner skips to `ESC` with `memchr`; screen rules run only for identified non-reporting agents, debounced; status notifications coalesced per session. |
| VII. Cross-platform clients, Linux-first servers | Platform-specific foreground lookup isolated in `status/fg.rs`; client changes are platform-neutral. |

No violations; Complexity Tracking is empty.

## Project Structure

### Documentation (this feature)

```text
specs/003-agent-status/
├── spec.md
├── plan.md              # this file
├── research.md          # decisions R1–R12, live-run records, decisions taken during implementation
├── data-model.md        # records, session status, sources, rules, subscription
├── quickstart.md        # validation guide
├── contracts/
│   ├── status-rpc.md    # status.* methods/notifications, SessionInfo.status, session.focus, create options
│   ├── pty-stream.md    # what the daemon scans, removes and answers in PTY output; session environment
│   ├── claude-hooks.md  # wrapper, bash function, argv injection, settings file, `divider hook claude`
│   ├── screen-rules.md  # rule file format, shipped rules, override directory, reload
│   └── cli.md           # `divider list` status column, `divider status`, `divider new --no-hooks`
└── tasks.md
```

### Source Code (repository root)

```text
crates/
├── divider-proto/src/rpc.rs          # + status types, methods, CreateOptions, FocusParams
├── divider-core/src/
│   ├── status/mod.rs                 # tracker: sources, rollup, turn, seen, agent name
│   ├── status/scan.rs                # streaming scanner: probe removal + answer, 7501/133/RIS events
│   ├── status/osc7501.rs             # report parser (rev 0.4), base64
│   ├── status/records.rs             # record store: ids, clear, LRU, lifetime
│   ├── status/rules.rs               # screen rules: TOML, shipped + override, reload, matching
│   ├── status/rules/{gemini,cursor}.toml
│   ├── status/hooks.rs               # wrapper/settings install, session env, hook event mapping, hook client
│   ├── status/hub.rs                 # subscriptions: snapshot + ordered changes
│   ├── status/fg.rs                  # foreground process name (Linux /proc, macOS proc_pidpath)
│   ├── session.rs                    # scanner + tracker in the owner thread, focus, status.get
│   ├── server.rs                     # status.* dispatch, hub, create options, session env
│   ├── vt.rs                         # + screen_text()
│   └── testkit.rs                    # + status traffic in workloads, probe helpers
├── divider-client/src/lib.rs         # + subscribe_status, session_status, set_focused, create_session_with
└── divider-cli/
    ├── src/main.rs, src/status.rs    # list column, `status`, `new --no-hooks`, hidden `hook claude`
    └── tests/{e2e.rs,live.rs}        # e2e status tests; ignored live claude/omp runs
```

**Structure Decision**: everything daemon-side goes into a new `divider-core::status` module tree
next to the session owner that feeds it; no new crate (the parser is ~200 lines and only the daemon
uses it).

## Complexity Tracking

None.
