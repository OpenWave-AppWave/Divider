# Implementation Plan: Port Forwarding

**Branch**: `018-port-forwarding` | **Date**: 2026-12-01 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/018-port-forwarding/spec.md`

## Summary

The daemon watches its host's TCP listeners while a client asks (Linux `/proc/net/tcp{,6}` at
1 s; macOS `listeners` at 2 s; Windows `GetExtendedTcpTable` at 1 s), attributes new ones to
Divider sessions (session leader, parent chain, the `DIVIDER_SESSION`/`DIVIDER_SOCKET`
environment marker on Linux, job objects on Windows), scans session output for local URLs, and
publishes a port list with per-port eligibility (capability `ports`). Clients forward through a
spec 009 stream per TCP connection (`port.connect`, Bulk priority, 1 MiB windows); a shared
`divider-client::ports::Forwarder` owns loopback listeners with the same or next free local port,
applies the automatic policy (no first-snapshot noise, cap 20, stopped marks) and keeps forwards
across reconnects and handovers. The desktop adds notifications with "Open" (never automatic), a
Ports overlay, pane header links and a status-line count; the CLI adds `divider ports` and
`divider forward [--auto]`; the TUI adds a ports list (research R1–R14).

## Technical Context

**Language/Version**: Rust stable ≥ 1.96 (edition 2024)

**Primary Dependencies**: existing — tokio, serde/serde_json, memchr (URL scan), libc (Unix
`getsid`, `proc_pidinfo`), windows-sys 0.61 (+ features `Win32_NetworkManagement_IpHelper`,
`Win32_Networking_WinSock`), gpui-kit 0.11 (`Notification`, dialog, `Switch`, buttons), ratatui
0.30. New direct dependencies: `listeners = "0.6"` (macOS only, `divider-core`; MIT; depends only
on `byteorder` there) and `socket2` in `divider-client` (already in Cargo.lock via tokio; needed
for `SO_EXCLUSIVEADDRUSE` / `SO_REUSEADDR` control and the wildcard probe).

**Storage**: none new on the host except the desktop's manual forwards in the existing layout
store (`~/.divider/state/`, key `desktop-ports`); the setting `ports_auto_forward` in
`desktop.json`. Handover state gains an optional `ports` header field (memory file, 009).

**Testing**: cargo test — proto (serde round trips, defaults), core (procfs parser fixtures,
attribution with real child processes, URL scanner table and chunk splits, eligibility with a fake
clock, back-off, `port.connect` against a real TCP server incl. half-close and refusals, handover
state round trip with `ports`), client (bind rules, forwarder reconcile and reconnect against the
in-process daemon), desktop (headless: notification texts, grouping, Open-only-on-click, Ports
view rows, settings/layout round trips), TUI (`insta`), e2e (`divider ports`/`forward` through the
throwaway sshd and locally; a real handover with a forward open; an ignored long test for SC-006).

**Target Platform**: hosts Linux x86_64/aarch64, macOS, Windows 11; clients Windows 11 (primary),
macOS, Linux. Windows code compiled and linted through `scripts/xwin.sh`; macOS compiled only on
the VPS (`cargo check --target aarch64-apple-darwin` for `divider-core` as far as the toolchain
allows) and verified by the owner.

**Project Type**: Rust workspace (proto, core, client, cli incl. TUI, desktop).

**Performance Goals**: SC-001 (3 s from listen, 1 s from URL), SC-003 (< 1 % CPU, < 2 MB with 200
listeners / 1,000 connections), SC-006 (terminal echo within +10 % during a 100 MB transfer).

**Constraints**: never open a browser without a click; loopback-only client listeners; daemon
dials only loopback or listener addresses; no polling without watchers; nothing from other
processes' environments kept beyond the two markers; protocol-1 and capability-less clients
unaffected; the dev VPS disk is nearly full (no extra release builds).

**Scale/Scope**: ≤ 4,096 ports per host table, ≤ 256 forwarded connections per client connection,
≤ 20 automatic forwards per host per client, ≤ 100 sessions per daemon (as today).

## Constitution Check

| Principle | Gate | Status |
|---|---|---|
| I. Server owns the workspace | Detection, attribution and eligibility live in the daemon; clients hold only their own local listeners; forwards survive disconnects and handovers | ✅ |
| II. One protocol | Capability `ports` (methods, notifications, stream kind) in `divider-proto` before any client uses it; desktop, TUI and CLI use only it; no version bump (009 rule); compatibility rules in contracts/protocol.md | ✅ |
| III. Smallest complete change | Reuses 009 streams/priorities, 003 subscription pattern, 005 layout store, 011-style overlay, gpui-kit notification; one policy implementation for desktop and CLI; one new crate (macOS only) justified in R3; no HTTP rewriting, no settings beyond one switch | ✅ |
| IV. Agent-agnostic | Works for any program in a session (process and URL detection); no agent-specific code | ✅ |
| V. Test what can break | Parsers (procfs, URL), attribution, eligibility, bind rules, stream half-close, reconcile, reconnect, handover state, security refusals all tested | ✅ |
| VI. Lightweight | Polling only while watched with back-off; costly lookups only for new sockets; Bulk priority below terminals; bounded tables | ✅ |
| VII. Every machine is a host | Platform differences in `ports/scan/*` and `ports/attribution.rs` only (daemon) and `ports/local.rs` (client sockets); Local and WSL handled in the forwarder's `HostKind` | ✅ |

Re-checked after Phase 1 design: unchanged.

## Project Structure

### Documentation (this feature)

```text
specs/018-port-forwarding/
├── spec.md, plan.md, research.md, data-model.md, quickstart.md, tasks.md, analysis.md
├── checklists/requirements.md
└── contracts/ protocol.md, detection.md, client-api.md, cli.md, desktop.md, tui.md
```

### Source Code (repository root)

```text
crates/divider-proto/src/
├── rpc.rs                  # capability PORTS, method/notification names, codes 80–82
└── ports.rs                # NEW: PortInfo & params, stream kind, limits (015–017 module convention)
crates/divider-core/src/
├── ports/mod.rs            # NEW: table, eligibility, hints, subscribers, poller, publication, handover state
├── ports/scan/linux.rs     # NEW: /proc/net/tcp{,6} parser, inode → pid walk, ephemeral range
├── ports/scan/macos.rs     # NEW: listeners crate adapter, sysctl ephemeral range
├── ports/scan/windows.rs   # NEW: GetExtendedTcpTable v4/v6
├── ports/attribution.rs    # NEW: leader / parent chain / environment marker (Linux), job objects (Windows)
├── ports/url.rs            # NEW: escape-stripping line scanner, URL parser, normaliser
├── ports/connect.rs        # NEW: `port.connect` opener (targets, pumps, half-close)
├── server.rs               # ports.* methods, subscription registry, stream kind registration
├── session.rs              # per-session UrlScanner on output; hints dropped on removal
├── handover.rs             # Header.ports (serde default), check/restore
└── relay.rs                # endpoint path → relay lookup for environment attribution
crates/divider-client/src/
├── ports/mod.rs            # NEW: list_ports, subscribe_ports (PortFeed), connect_port
├── ports/local.rs          # NEW: bind_local (candidates, probe, both loopback families)
└── ports/forward.rs        # NEW: Forwarder (policy, accept loops, pumps, reconnect waits)
crates/divider-cli/src/
├── ports.rs                # NEW: `divider ports`, `divider forward`
├── main.rs                 # subcommands
└── tui/{app.rs,view.rs,keys.rs}  # ports list, chip, prefix P
crates/divider-desktop/src/
├── ui/ports_view.rs        # NEW: Ports overlay
├── ui/workspace.rs         # forwarders per host, notifications, palette commands, status line
├── ui/pane.rs              # header port links
├── remote.rs               # Forwarder lifecycle with the host Client
└── settings.rs             # ports_auto_forward
crates/divider-cli/tests/   # e2e.rs / local.rs: ports, forward, handover with a forward open
```

**Structure Decision**: daemon logic in `divider-core::ports` with one file per platform concern
(constitution VII); forwarding policy and sockets in `divider-client` so the desktop and CLI share
them; UI in the existing desktop and TUI modules.

## Complexity Tracking

| Item | Why needed | Simpler alternative rejected because |
|---|---|---|
| `listeners` crate (macOS only) | Listener → pid on macOS needs libproc socket fd decoding | Own FFI duplicates ~150 lines of unsafe structs; `lsof` spawns a process per tick |
| Environment-marker attribution (Linux) | Dev servers daemonise and leave the session's process tree | Leader + parent chain alone misattributes `nohup`/`setsid`/compose daemons as "outside" |
| Wildcard probe before binding (client) | Windows/macOS may let a loopback bind shadow another program's wildcard listener | Plain bind silently hijacks or misroutes `localhost` [INFERENCE, research R8] |

## Risks

1. Windows bind semantics (probe/exclusive flags) are inferred, not tested on the VPS — quickstart
   §2 row 7 checks them on the owner's PC.
2. macOS detection (the crate, `proc_pidinfo`) compiles only on the VPS; the owner's Mac run is
   quickstart §4.
3. Loopback forwards are reachable by other local users of the owner's computer (same as `ssh -L`).
4. Ports of a Windows host's older daemon (009 relay) stay unattributed until those sessions end.
5. Bulk priority puts forwarded traffic below background terminal output: a page may load slowly
   while many agents stream output (by design, SC-006).
6. Servers that check `Host` or OAuth callback ports break when the local port differs; the
   mapping is shown, nothing is rewritten.
7. Docker with `userland-proxy: false` publishes ports without a listener: invisible to detection
   unless a session prints the URL; dialing 127.0.0.1 may not reach it.
