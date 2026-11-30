# Implementation Plan: Agent-Native CLI (run, send, wait, read, helper trees, skill)

**Branch**: `004-agent-cli` | **Date**: 2026-11-30 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/004-agent-cli/spec.md`

## Summary

`divider` (alias `dv`) becomes the tool agents use to delegate. Four new JSON-RPC methods
(`session.send`, `session.keys`, `session.read`, `session.wait`) are answered by each session's
owner thread, which already holds the emulator, the status tracker and the output stream: sends are
framed with libghostty's paste and key encoders (bracketed paste only in mode 2004, Enter kitty-
aware), queued until the program is ready and the owner's draft is gone, refused while blocked;
waits resolve on status changes, exit or output without polling; reads are one consistent
plain-text snapshot. `session.create` gains `parent`/`outlive`/`report`: `run` inside a session
records a helper, the daemon ends the helper subtree with its parent, and helper state changes
are typed into the parent agent's input as framed `<divider from=…>` reports, through the same
send queue. The CLI adds `run`, `send`, `keys`, `interrupt`, `wait`, `read`, `--skill`,
`skill install`, JSON when piped and stable exit codes. The manual (`skill.md`, < 8 KB) ships in
the binary; inside sessions Claude Code gets it as a session-only plugin through the spec 003
wrapper, and `divider`/`dv` are on every session's `PATH`. Protocol changes are additive.

## Technical Context

**Language/Version**: Rust stable (≥ 1.96), edition 2024.

**Primary Dependencies**: existing only — `ghostty-vt =0.9.0` (`paste::encode`,
`key::Encoder::set_options_from_terminal`, Plain formatter, `Mode::BRACKETED_PASTE`,
`active_screen`), `tokio` (unbounded channel for the daemon's subtree reaper), `serde`/`serde_json`,
`toml` (settings), `memchr` (`memmem` for output waits), `clap` (CLI), `crossterm` (terminal
check already used). No new crate.

**Storage**: none persistent. Daemon-written per instance under `~/.divider/run/<instance>/`:
`bin/{divider,dv}`, `claude-plugin/`. CLI-written: `~/.local/bin/{divider,dv}` (only when on
`PATH`), `~/.divider/path-hint`, skill files on `divider skill install` (data-model.md).

**Testing**: `cargo test`. Unit: paste/Enter framing and key encoding against a real `Terminal`
in each mode, draft counter, plain-text window for output waits, report text framing and limits,
wait resolution rules, subtree selection, command-string splitting, skill size and command
parsing, AGENTS.md section upsert, link decisions under a fake HOME. Session tests (real PTYs):
send to a fake agent that enables bracketed paste late (50 runs, SC-003), draft wait, blocked
refusal, readiness timeout, wait reasons within 1 s (SC-002), read with history/alternate screen,
reports from a helper owner into a parent owner. CLI end to end (`tests/local.rs`, real binary and
daemon under a private HOME): `run` foreground/background/timeout, `send`/`keys`/`read`/`wait`,
exit codes, JSON shapes, helper tree in `list`, subtree end within 3 s with an outliving helper
(SC-005), `--skill`, `skill install`. Live (owner-approved, sparingly): SC-001 delegation trials
with `claude` and `omp`.

**Target Platform**: daemon on Linux x86_64/aarch64 and macOS; CLI everywhere (`--host` from
Windows/macOS/Linux clients; session-local verbs need a Unix host).

**Project Type**: Rust workspace (proto, core daemon, client library, CLI binary).

**Performance Goals**: wait returns < 1 s after the status change or exit (SC-002: owner wakes on
the change itself; status publishing is coalesced only for subscribers, not for waits); subtree
end < 3 s (SC-005: immediate kill on the parent's exit event, SIGKILL after 2 s grace).

**Constraints**: protocol version stays 1; `divider-client` API only grows; exact resume
(spec 002) untouched — the owner's output path only gains a per-chunk scan for pending output
waits; no owner file written by the daemon; manual < 8 KB.

**Scale/Scope**: tens of sessions and helpers per host; a handful of pending sends/waits per session.

## Constitution Check

*GATE: passed before Phase 0, re-checked after Phase 1.*

| Principle | How this plan complies |
|---|---|
| I. Server owns the workspace | Send queue, draft, readiness, waits, reports and the helper tree live in the daemon; a CLI that disconnects does not lose a queued send or a report; subtree ending is daemon-side. |
| II. One protocol, many clients | Every verb is a `divider-proto` method first (contracts/rpc.md) and reaches the daemon only through `divider-client`; agents use the same CLI as humans. Additive change, compatibility note R13. |
| III. Smallest complete change | No new crate or dependency; libghostty's paste/key encoders and formatter reused; `interrupt` is a pseudo-key; `wait --children` composed client-side from `session.wait`; one manual for `--skill`, install and the session plugin. |
| IV. Agent-agnostic, standards-first | Readiness from terminal modes (2004) and OSC 7501 states; agent-specific knowledge limited to "agents stop with Esc"; skill installed in the open SKILL.md format for Claude Code, Codex and omp. |
| V. Test what can break | Framing, draft, readiness, waits, reports, tree ending, skill validity and PATH links all have tests; resume suites rerun because the owner loop changed. |
| VI. Lightweight | Waits are event-driven (no polling); output-wait scanning runs only while a wait with a pattern is pending; reports bounded to one pending per helper. |
| VII. Every machine is a host | `--host` uses the spec 006 client for local, WSL and SSH hosts; Unix-only parts (socket, symlinks) stay behind the existing `cfg(unix)` boundaries in the CLI. |

No violations; Complexity Tracking is empty.

## Project Structure

### Documentation (this feature)

```text
specs/004-agent-cli/
├── spec.md
├── plan.md              # this file
├── research.md          # R1–R13, decisions taken during implementation
├── data-model.md        # helper relation, draft, pending send/wait, report, read snapshot
├── quickstart.md        # validation guide
├── contracts/
│   ├── rpc.md           # session.send/keys/read/wait, create options, error codes
│   ├── cli.md           # verbs, flags, JSON shapes, exit codes, environment
│   ├── report.md        # report trigger, delivery, text
│   └── skill.md         # manual requirements, --skill, skill install, session plugin
├── tasks.md
└── analysis.md
```

### Source Code (repository root)

```text
crates/
├── divider-proto/src/rpc.rs          # + methods, Send/Keys/Read/Wait params+results, create options, SessionInfo.parent/outlive, error codes
├── divider-core/src/
│   ├── skill.md                      # the agent manual (shipped text)
│   ├── skill.rs                      # SKILL.md with frontmatter, plugin files
│   ├── settings.rs                   # settings.toml: [status] claude_hooks, [helpers] reports
│   ├── session.rs                    # Spawn.helper/ended, new Cmd variants, owner loop hooks
│   ├── session/agent.rs              # send queue, draft, readiness, keys, read, waits, reports
│   ├── session/tests/agent.rs        # session-level tests of the above
│   ├── server.rs                     # dispatch, parent validation, subtree reaper, session PATH/bin
│   ├── status/hooks.rs               # wrapper/argv add --plugin-dir; settings moved out
│   └── vt.rs                         # + plain_text(lines) for read
├── divider-client/src/lib.rs         # + send, keys, read, wait, create options passthrough
└── divider-cli/
    ├── src/main.rs                   # verbs, --skill, JSON/exit-code mapping, list tree/JSON
    ├── src/agent.rs                  # run/send/keys/interrupt/wait/read implementations
    ├── src/skill.rs                  # skill install, AGENTS.md section, manual command test
    ├── src/links.rs                  # ~/.local/bin links and one-time hint
    └── tests/local.rs                # end-to-end tests of the verbs
```

**Structure Decision**: the owner-side logic goes into a child module `session/agent.rs` (it needs
the owner's private state but would double `session.rs`); CLI verbs get their own module like
`status.rs` and `attach.rs`. No new crate.

## Complexity Tracking

None.
