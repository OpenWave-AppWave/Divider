# Implementation Plan: Protocol v2 and Session Handover

**Branch**: `009-protocol-v2-handover` | **Date**: 2026-12-01 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/009-protocol-v2-handover/spec.md`

## Summary

Protocol v2 adds byte streams (four frame kinds, per-stream credit, a `Bulk` priority below
background output, cancellation) and capability negotiation, while the daemon keeps serving
protocol-1 clients. Updating Divider stops hiding agents: on Linux/macOS the old daemon process
re-executes itself as the new build, keeping the programs as its children and passing PTY masters,
endpoints and locks by inheritance and the session state through an anonymous memory file
(research R1); on Windows, and for any daemon that cannot hand over, the new daemon relays the
older daemon's sessions through its own protocol (R7).

## Technical Context

**Language/Version**: Rust stable ≥ 1.96 (edition 2024)

**Primary Dependencies**: existing only — tokio, serde/serde_json, portable-pty 0.9 (public
`MasterPty` trait for adopted masters), libc (Unix syscalls), sha2, ghostty-vt 0.9 (snapshot and
restore). No new crate.

**Storage**: none persistent; the handover state lives in a memory file for the duration of the
exec.

**Testing**: cargo test — proto unit tests (frames, priorities, negotiation), core unit tests
(stream credit, state round trip, freeze/restore of a live session in-process, relay between two
in-process daemons, version rule), client tests (hello fallback, lineage), e2e through the
throwaway sshd and on the local host (real handover between two builds: the second build is a
copy of the binary with bytes appended, so it installs as another instance), ignored long tests.

**Target Platform**: Linux x86_64/aarch64, macOS (handover + relay), Windows 11 x64/arm64 (relay
only; compile + clippy via xwin).

**Project Type**: Rust workspace (proto, core, client, cli, desktop).

**Performance Goals**: handover of 10 busy sessions < 3 s (SC-002); stream data never ahead of
terminal frames (SC-004).

**Constraints**: no output lost/duplicated, no signal to programs, all-or-nothing up to the exec,
old endpoints keep working; protocol-1 clients unaffected; dev VPS disk ~1.8 GB (no release
builds kept around).

**Scale/Scope**: ≤ 100 sessions per daemon (memory bound as today), streams per connection
unbounded by protocol, bounded by credit.

## Constitution Check

| Principle | Gate | Status |
|---|---|---|
| I. Server owns the workspace | Updating the daemon never stops or hides work | ✅ handover keeps programs, relay shows what cannot move |
| II. One protocol | New features behind capabilities; v1 compatibility rule documented (contracts/protocol-v2.md); version bumped to 2 | ✅ |
| III. Smallest complete change | No new dependency; no production stream kinds; relay reuses the session RPCs; exec avoids a fd-passing protocol | ✅ |
| IV. Agent-agnostic | Agent operations survive (`HANDOVER` retry) | ✅ |
| V. Test what can break | Frame codec, negotiation, credit, freeze/restore, relay, e2e handover with pids/exactness, chains | ✅ |
| VI. Lightweight | No extra process per session; relay holds no output; Bulk below terminals | ✅ |
| VII. Every machine is a host | Platform difference in one place: handover (`handover.rs`, Unix), relay (all), reader/waiter per OS in `session.rs`/`session/pty.rs` | ✅ |

## Project Structure

### Documentation (this feature)

```text
specs/009-protocol-v2-handover/
├── spec.md, plan.md, research.md, data-model.md, quickstart.md, tasks.md, analysis.md
├── checklists/requirements.md
└── contracts/ protocol-v2.md, streams.md, handover.md, instances.md
```

### Source Code (repository root)

```text
crates/divider-proto/src/
├── frame.rs        # kinds 8–11, Priority::Bulk, 5-level SendQueue
├── rpc.rs          # v2 hello fields, capabilities, SessionInfo.instance, HandoverParams, codes
└── stream.rs       # NEW: limits, close codes, SendCredit / RecvWindow accounting
crates/divider-core/src/
├── server.rs       # negotiation, routes (local/relayed), stream frames, handover request, multi-listener serve
├── streams.rs      # NEW: per-connection stream table, StreamIo for kind handlers
├── relay.rs        # NEW: client connection to another daemon, id/channel mapping
├── handover.rs     # NEW (Unix): state codec, freeze/commit orchestration, exec, resume, check
├── session.rs      # Freeze/Thaw/Release, stoppable reader, WNOWAIT waiter, restore
├── session/pty.rs  # NEW (Unix): adopted master (MasterPty impl), poll reader, waiter helpers
├── status/*.rs     # serde derives for Tracker/Records/Scanner
├── daemon.rs       # resume entry, start lock helper, version rule, other_daemons reuse
├── ipc.rs          # Listener from inherited fd, blocking call helper (moved from hooks)
└── proxy.rs        # start lock + handover attempt before starting a daemon
crates/divider-client/src/
├── lib.rs          # hello negotiation + v1 fallback, lineage continuity, HANDOVER retry, open_stream
├── link.rs         # stream frame dispatch
└── stream.rs       # NEW: Stream API
crates/divider-cli/src/main.rs   # `daemon --resume <fd>`, `daemon --check-handover <fd>` (hidden)
crates/divider-cli/tests/        # e2e.rs + local.rs handover tests, stream tests, relay test
```

**Structure Decision**: all daemon logic in divider-core (one place per concern, constitution VII);
the client gets streams and negotiation; desktop/TUI need no change (relayed sessions are ordinary
list entries).

## Complexity Tracking

| Item | Why needed | Simpler alternative rejected because |
|---|---|---|
| Relay of other daemons (≈500 lines) | Windows cannot hand over; pre-009 Unix daemons cannot either | Client-side second connection needs a second SSH login per host (ADR-002) |
| Stoppable PTY reader (poll + wake pipe) | A blocked `read` cannot be interrupted without losing the bytes it returns | Reading with a timeout adds wakeups to every idle session |

## Risks

1. Exec semantics on macOS are untested on the VPS (compiled only); the owner's Mac run is in
   quickstart §4.
2. Relayed older daemons keep running after their sessions end (one idle process per Windows
   update) until logoff/reboot.
3. SSH clients reconnect through SSH after a handover; hosts with 2FA prompt again.
4. Input a program does not read within 1 s at the freeze can be lost (logged).
5. A program writing heavily blocks for the handover duration (< 3 s), visible as a stall.
