# Implementation Plan: This Computer as a Host (local macOS/Linux, WSL)

**Branch**: `006-local-host` | **Date**: 2026-11-30 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/006-local-host/spec.md`

## Summary

Every host is reached the same way: the client starts one child process whose stdio runs `sh -s`,
pipes spec 002's `bootstrap.sh` into it, and after `DIVIDER1 PROXY` speaks the frame protocol. Spec
002 only had one such command (`ssh … host sh -s`); this feature generalises it into a *command
transport* with three kinds: SSH (unchanged), **local** (`sh -s` on this machine, macOS/Linux) and
**WSL** (`wsl.exe --distribution <D> --cd ~ --exec sh -s`, Windows). Reusing the bootstrap locally
gives the local host spec 002's exact-version install (`~/.divider/bin/<version>-<sha16>`),
per-version instance, `flock` locking and lost-session report for free; the daemon and proxy are
unchanged except that a locally started daemon goes into its own `systemd-run --user --scope` when
the user manager is reachable (FR-002) and does not inherit the starting terminal's identity
variables. The WSL transport copies the host binary through `/mnt/<drive>` (`wslpath -u`) when it
can and streams it otherwise (one additive bootstrap step), waits for a cold distro with a timeout,
and starts a hidden keeper (`wsl.exe … divider keep`, created with breakaway flags) that holds the
distro awake while it has running sessions. Host addresses `local`, `wsl:<name>` and SSH names
(`ssh:<name>` forces SSH) are parsed by `divider-client`, so `Client::connect` serves all three and
the CLI and desktop gain them without new connect calls. The CLI gets an optional host (defaulting
to the session's daemon through `DIVIDER_SOCKET` inside a session), `divider hosts`, and the hidden
`divider keep`. The desktop lists "This computer" first, then WSL distros, then SSH hosts; on
macOS/Linux local panes become daemon sessions (reopened at start), on Windows the PowerShell pane
stays, labelled not persistent.

## Technical Context

**Language/Version**: Rust 1.100.1 stable, edition 2024.

**Primary Dependencies**: existing only — `tokio` (process, io), `sha2`, `libc` (core), `clap`,
`windows-sys` (desktop, already has `Win32_System_JobObjects`). No new crates: UTF-16 decoding with
`String::from_utf16_lossy`, process creation flags via `std::os::windows::process::CommandExt`
(research R7).

**Storage**: files only, under the host's `~/.divider` as in spec 002, plus
`~/.divider/run/<instance>/keeper.lock` inside a WSL distro. Nothing is written on the Windows side;
`.wslconfig` is never touched (SC-006).

**Testing**: `cargo test`. Unit: host address parsing, `wsl -l -q` decoding (UTF-16LE with/without
BOM, UTF-8, CRLF, non-ASCII, helper distros hidden), bootstrap conversation with the copy step and
the hello timeout, CLI host resolution, keeper idle rule, proxy scope decision, ssh-config parser
(moved). End to end on the Linux VPS in a new `tests/local.rs` (own HOME, own harness so `HOME` is
set before any thread): local daemon started without SSH and surviving the CLI, systemd scope,
concurrent first connects, transport kill → exact resume (6 cycles; 100 cycles ignored), killed
daemon → lost sessions, status feed resume and hook reports on the local host, the CLI default
host inside a session, and the WSL transport against a fake `wsl.exe` (distro list, install via the
`/mnt` copy, stdin fallback, keeper started and alive). Windows-only code compiles under
`scripts/xwin.sh clippy`.

**Target Platform**: local host on macOS (aarch64/x86_64) and Linux (x86_64/aarch64); WSL
distros (x86_64, aarch64 on Windows on ARM) from a Windows 11 client; desktop on Windows (built
here) and macOS/Linux (built on the owner's machine).

**Project Type**: Rust workspace (proto unchanged, core daemon, client library, CLI, desktop).

**Performance Goals**: local session open < 500 ms with the daemon running, < 2 s cold (SC-002:
two process spawns, one sha256 of the ~10 MB binary); warm WSL connect < 2 s, cold < 15 s (SC-004,
owner-measured); WSL bridge ≥ 50 MB/s (SC-005, owner-measured).

**Constraints**: protocol unchanged (version 1); bootstrap change additive (the client always sends
the script, so script and client match); `divider-client` public API only grows (no new
`ConnectOptions`/`ConnectReport` fields, no new `Error`/`ConnectionState` variants); exact resume
and status identical on every host kind; desktop: minimal functional change.

**Scale/Scope**: one local host, a handful of WSL distros, tens of sessions each.

## Constitution Check

*GATE: passed before Phase 0, re-checked after Phase 1.*

| Principle | How this plan complies |
|---|---|
| I. Server owns the workspace | Local and WSL sessions live in the same `dividerd`; closing the CLI, terminal or app never stops them (detached daemon, own systemd scope, WSL keeper). |
| II. One protocol, many clients | No protocol change; local and WSL hosts speak the same frames through the same proxy. The keeper is an ordinary protocol client (`session.list`). |
| III. Smallest complete change | One generalised transport instead of a second connection path; bootstrap reused locally instead of a new local-start protocol; no new dependency; desktop change limited to host list, labels and reopen. |
| IV. Agent-agnostic | Untouched: status and hooks come from the daemon as before. |
| V. Test what can break | Parsers (addresses, UTF-16 list), bootstrap copy/fallback, keeper rule, host resolution unit-tested; local e2e reruns the spec 002/003 suites that apply; WSL transport tested against a fake `wsl.exe`. |
| VI. Lightweight | No new processes on local hosts; one sleeping `wsl.exe` per WSL distro with sessions; keeper polls once per 2 s. |
| VII. Every machine is a host | Platform differences in one place each: transports in `divider-client` (`local.rs`, `wsl.rs`, `ssh.rs`), daemon start in `divider-core::proxy`, Windows process flags in `wsl.rs`. |

No violations; Complexity Tracking is empty.

## Project Structure

### Documentation (this feature)

```text
specs/006-local-host/
├── spec.md
├── plan.md              # this file
├── research.md          # decisions R1–R12, decisions taken during implementation
├── data-model.md        # host address, host entry, transport, keeper
├── quickstart.md        # VPS checks, owner's Mac, owner's Windows + WSL
├── contracts/
│   ├── hosts.md         # host addresses, host list, CLI host arguments and default host
│   ├── transports.md    # local and WSL transport commands, bootstrap copy step, daemon start
│   ├── keeper.md        # WSL keeper lifecycle and `divider keep`
│   ├── client-api.md    # divider-client additions
│   └── desktop.md       # host list, local panes, labels, reopen
└── tasks.md
```

### Source Code (repository root)

```text
crates/
├── divider-client/src/
│   ├── lib.rs           # Dialer::Host { transport }, connect dispatch, keeper after create
│   ├── hosts.rs         # HostAddress, HostEntry, hosts(), ssh_config_hosts (moved from desktop)
│   ├── local.rs         # local transport: `sh -s` with DIVIDER_LOCAL_HOST=1
│   ├── wsl.rs           # wsl.exe transport, distro list (UTF-16), keeper spawn (Windows flags)
│   ├── ssh.rs           # unchanged command; stderr tail shared with the other transports
│   ├── bootstrap.rs     # copy step, hello timeout, host binary path, sibling `divider`
│   └── bootstrap.sh     # optional copy through `wslpath -u` before SEND
├── divider-core/src/proxy.rs   # local start: user scope when reachable, clean daemon env
├── divider-cli/
│   ├── src/main.rs      # optional host, `hosts`, `keep`, progress for WSL cold start
│   ├── src/target.rs    # host resolution (args → address or session socket)
│   ├── src/keep.rs      # `divider keep`: lock, poll session.list, idle rule
│   └── tests/local.rs   # local + fake-WSL end to end (harness = false)
└── divider-desktop/src/
    ├── remote.rs        # attach to an existing session, list detached sessions, host labels
    ├── ui/workspace.rs  # host dialog (This computer, WSL, SSH), reopen, local start
    ├── ui/pane.rs       # labels: This computer / WSL / not persistent
    └── terminal/process_windows.rs  # job allows breakaway (keeper survives a Divider tab)
```

**Structure Decision**: all transport code stays in `divider-client` (the only crate that starts
connections, already cross-platform); the daemon side changes only in `proxy.rs`. No new crate.

## Complexity Tracking

None.
