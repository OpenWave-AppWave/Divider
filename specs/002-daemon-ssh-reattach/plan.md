# Implementation Plan: Daemon, SSH Bootstrap and Reattach Spike

**Branch**: `002-daemon-ssh-reattach` | **Date**: 2026-11-30 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/002-daemon-ssh-reattach/spec.md`

## Summary

A single static `divider` binary is both the host side (`divider daemon`, `divider proxy --stdio`)
and the command-line client (`divider connect|list|new|attach|detach|rename|kill`). The client runs
the system `ssh` once per host (`ssh -T host sh -s`), feeds it a POSIX bootstrap script that reports
the platform, receives the exact matching binary over the same connection when it is missing,
verifies and installs it atomically under `~/.divider/bin/<version>-<sha16>/`, and `exec`s the
stdio proxy. The proxy starts (double fork + `setsid`, `flock`) or reaches the per-user daemon on
`~/.divider/run/<instance>/d.sock` and copies bytes. Client and daemon speak the ADR-003 binary
framing with JSON-RPC 2.0 control. Each session is a PTY whose output feeds a `ghostty-vt` terminal
(10,000 lines) and a 4 MiB byte ring indexed by output position; attach replays from the ring or
sends a VT snapshot tagged with its position, so the stream has no gap or duplicate. The phase 0
spike proved the snapshot exact over 900 random cut points of three workload shapes, including the
alternate screen with intact primary history (see research.md R1).

## Technical Context

**Language/Version**: Rust 1.100.1 stable, edition 2024 (ghostty-vt needs ≥ 1.96)

**Primary Dependencies**: `ghostty-vt =0.9.0+ghostty-vt.1.0.1` (daemon emulator; Zig 0.17 source
build on Linux), `portable-pty 0.9` (PTY), `tokio 1` (daemon server, client runtime), `serde` +
`serde_json` (JSON-RPC), `libc` (fork, setsid, flock, kill), `sha2` (host binary checksum),
`getrandom 0.2` (askpass token), `thiserror 2` (client errors), `clap 4` (CLI), `crossterm 0.29`
(raw mode, terminal size), `crossterm_winapi` (Windows VT input mode). Justifications in
research.md R9.

**Storage**: Files only, under the host user's `~/.divider` (binaries, run dir with lock, socket,
pid and live-session count, log). Nothing on the client's disk; passwords stay in memory.

**Testing**: `cargo test` (unit tests per crate; session and snapshot tests drive real PTYs and
`ghostty-vt`); end-to-end tests in `crates/divider-cli/tests/` through a throwaway `sshd`
(`/usr/sbin/sshd -D -f <tmp config>` on a high localhost port, own host key and authorized_keys in
`$TMPDIR`). Long variants (`--ignored`) run 100+ reattach cycles.

**Target Platform**: Hosts: Linux x86_64/aarch64 (static musl binary), macOS aarch64/x86_64.
Clients: Windows 11 (Win32-OpenSSH ≥ 8.6), Linux, macOS.

**Project Type**: Rust workspace: protocol library, daemon library, client library, one CLI binary.

**Performance Goals**: reattach (screen + 10,000 lines) shown < 1 s at ≤ 100 ms RTT (SC-003);
connect with an installed binary < 2 s after auth (SC-004); a 60 s stalled client slows a 1 GB
producer < 10 % (SC-006).

**Constraints**: ≤ 32 MiB per session (4 MiB ring + emulator capped at 24 MiB of scrollback,
10,000 lines); idle daemon < 30 MiB RSS; frames ≤ 1 MiB payload, data chunks ≤ 64 KiB; dead link
detected ≤ 45 s (app ping 5 s × 5 misses; `ServerAliveInterval=15`, `ServerAliveCountMax=3`).

**Scale/Scope**: one user, a handful of hosts, tens of sessions per host; no root, no open ports.

## Constitution Check

*GATE: passed before Phase 0, re-checked after Phase 1.*

| Principle | How this plan complies |
|---|---|
| I. Server owns the workspace | Sessions, PTYs, history and screen state live only in the daemon; killing `ssh` kills only the proxy. |
| II. One protocol, many clients | All client↔daemon traffic is `divider-proto` frames + JSON-RPC (contracts/). The CLI uses the same `divider-client` API the desktop will use; protocol version is negotiated in `hello`. |
| III. Smallest complete change | Four crates, each needed (proto shared by both sides; daemon unix-only; client cross-platform; one binary). No framework for JSON-RPC (≈150 lines), no extra logging/IPC crates (stderr → log file; askpass over loopback TCP with a token). Every dependency justified in research.md R9. |
| IV. Agent-agnostic | Sessions run any program; nothing agent-specific. No credentials leave the host or touch disk on the client. (Spec 010's encrypted key vault on the client is the owner-accepted exception: ADR-021.) |
| V. Test what can break | Unit tests: framing, JSON-RPC, priority queue, ring, snapshot fidelity, session lifecycle, credit/lag, size policy, query answering, lock, paths, bootstrap parsing, askpass classification, detach key. E2E through sshd: fresh install, no re-transfer, interrupted transfer, concurrent connects, kill-ssh survival, reattach exactness, stalled client, memory bound, detach key. |
| VI. Lightweight | Static musl `divider`; daemon threads only per session; output only flows to attached clients; window-limited queues. |
| VII. Cross-platform clients, Linux-first servers | Platform differences in one place each: `divider-core` is `cfg(unix)`; Windows specifics (ssh window flags, console VT input) are confined to `divider-client::ssh` and `divider-cli::term`. |

No violations; Complexity Tracking is empty.

## Project Structure

### Documentation (this feature)

```text
specs/002-daemon-ssh-reattach/
├── plan.md              # this file
├── research.md          # phase 0 research, owner answers, decisions taken while the owner was away
├── data-model.md        # entities, fields, states
├── quickstart.md        # owner's validation guide (Windows client, Linux/Mac hosts)
├── contracts/
│   ├── protocol.md      # frame layout, kinds, priorities, credit, ping
│   ├── rpc-methods.md   # JSON-RPC methods and notifications
│   ├── bootstrap.md     # the ssh bootstrap conversation and host layout
│   └── client-api.md    # divider-client Rust API for the CLI and the desktop
└── tasks.md             # /speckit-tasks output
```

### Source Code (repository root)

```text
crates/
├── divider-proto/       # frames (encode/decode, cap, SendQueue) + JSON-RPC types
│   └── src/{lib,frame,rpc}.rs
├── divider-core/        # cfg(unix): daemon, sessions, snapshot, proxy
│   └── src/{lib,paths,daemon,server,session,ring,vt,proxy,testkit}.rs
├── divider-client/      # cross-platform client runtime
│   └── src/{lib,error,ssh,bootstrap,askpass,link}.rs
└── divider-cli/         # the `divider` binary
    ├── src/{main,attach,term,detach}.rs
    └── tests/{sshd/mod.rs,e2e.rs}
```

**Structure Decision**: ADR-010 crate names. The daemon lives in `divider-core` (ADR-010 "dividerd"),
the binary in `divider-cli`. No `divider-vt` crate: `ghostty-vt` is used directly by one module
(`divider-core::vt`). The desktop (spec 001) will depend on `divider-client` only.

## Complexity Tracking

None.
