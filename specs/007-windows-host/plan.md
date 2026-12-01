# Implementation Plan: Native Windows Host

**Branch**: `007-windows-host` | **Date**: 2026-12-01 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/007-windows-host/spec.md`

## Summary

`dividerd` and `divider proxy` become cross-platform: `divider-core` drops `#![cfg(unix)]` and gets
exactly one place per platform concern (constitution VII): `ipc.rs` (the local endpoint — Unix
socket, or a named pipe whose name carries the user's SID, the instance and the elevation level,
created with an explicit SDDL that admits only this user and SYSTEM, `first_pipe_instance`,
`reject_remote_clients`, and on elevated daemons a High mandatory label; clients check that the
pipe server runs as the same user at the same elevation), `daemon.rs` (one detach per OS: double
fork on Unix, re-spawn with `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP |
CREATE_BREAKAWAY_FROM_JOB` and no inherited stdio handles on Windows; the lock moves to
`std::fs::File::try_lock` on both), `session/terminator.rs` (one terminator: `killpg`
SIGHUP→SIGKILL on Unix; close the pseudo console → `TerminateJobObject` on Windows, with every
session in its own kill-on-close job, ported from the desktop), `conpty.rs` (the shipped
ConPTY 1.25.261109001 pair verified by SHA-256 next to the binary before any session starts —
missing or damaged files refuse sessions with a clear error instead of the silent fallback to
`conhost.exe`) and `status/fg.rs` (Windows foreground process = newest descendant, ported).

On the client side, `local` on Windows installs the bundle (`divider.exe`, `conpty.dll`,
`OpenConsole.exe`) into `%USERPROFILE%\.divider\bin\<version>-<sha16>\` natively in Rust and runs
`divider.exe proxy --stdio` from there (same exact-version instance and lock as every host; no
PowerShell on the hot path). A Windows SSH host is reached with the same conversation as spec 002
but a PowerShell bootstrap passed as `powershell -NoLogo -NoProfile -NonInteractive -InputFormat
None -ExecutionPolicy Bypass -EncodedCommand <base64>`, which runs identically from cmd and
PowerShell as the server's default shell; the client tries `sh -s` first and falls back to the
Windows bootstrap once when the remote shell cannot run it (or reports MINGW/MSYS), remembering
the result for reconnects. The bundle travels as one payload split by a `files` field of the
install request. The protocol gains one additive field (`HelloResult.elevated`); the CLI gets
`daemon`, `proxy` and `hook` on Windows and `local` targets the native host (FR-009); the desktop
loses the throw-away PowerShell pane and the whole local-pty stack behind it (FR-006): "This
computer" opens daemon sessions on every OS, labelled "This computer (administrator)" when the app
runs elevated. Claude Code hooks work on Windows through argv injection (`claude[.exe]`), an
exported bash function (Git Bash) and a session-only PowerShell function (`pwsh`/`powershell`).

## Technical Context

**Language/Version**: Rust 1.100.1 stable, edition 2024.

**Primary Dependencies**: existing only — `tokio` (`net` already includes
`tokio::net::windows::named_pipe`), `portable-pty` 0.9 (its ConPTY backend loads `conpty.dll` from
the executable's directory first), `windows-sys` 0.61 (already in the graph through the CLI and
desktop; added to `divider-core` and `divider-client` for Windows only, features: Foundation,
Security, Security_Authorization, System_Threading, System_Pipes, System_JobObjects,
System_Diagnostics_ToolHelp, System_Console), `sha2`. No new crates: base64 for
`-EncodedCommand` is 20 lines (research R5); the lock is `std::fs::File::try_lock` (stable since
1.89).

**Storage**: files only, as on other hosts, under `%USERPROFILE%\.divider\{bin,run,log,state}`.
Elevated daemons use `run\<instance>-admin\` and `log\daemon-<instance>-admin.log`.

**Testing**: `cargo test` on the Linux VPS for everything platform-independent: pipe naming and
SDDL strings, Windows path layout, ConPTY bundle verification, foreground-process tree walk, hook
setup for Windows shells, Windows platform names, bundle discovery and payload split, PowerShell
bootstrap encoding and size limit, the Windows conversation against a scripted host, the SSH
fallback from `sh -s` to the Windows bootstrap against a fake `ssh`, the native local install into
a temp root, `ctrl+break` key handling. Every existing suite (unit, `tests/local.rs`, e2e through a
throwaway sshd, the ignored 100-cycle resume tests once) must stay green. Windows-only code is
compile- and lint-verified with `scripts/xwin.sh clippy … -- -D warnings`; its behaviour is
verified by the owner (quickstart.md).

**Target Platform**: Windows 11 x64 and arm64 (daemon, CLI, desktop); the arm64 build when the VPS
disk allows (an x64 bundle runs emulated on Windows on ARM and is the fallback for arm64 SSH
hosts). Unix hosts unchanged.

**Project Type**: Rust workspace (proto, core daemon, client library, CLI, desktop).

**Performance Goals**: prompt within 1 s of session start (SC-002: the daemon answers ConPTY's
start-up DA1/CPR queries itself when no client is attached, which it already does); warm local
connect < 500 ms (one sha256 of ~9 MB, one process spawn); first SSH connect to Windows < 30 s on
20 Mbit/s (~4 MB compressed by ssh is not assumed: ~9.5 MB raw ≈ 4 s), later < 2 s (SC-004,
owner-measured: one failed `sh -s` round trip per new client process plus PowerShell start-up).

**Constraints**: protocol version stays 1 (one additive field); `divider-client` API changes are
one rename (`connect_unix` → `connect_with` taking a dialer, so the endpoint code lives only in
`divider-core::ipc`), one `HelloResult` field and Windows platform names; Unix behaviour
byte-for-byte unchanged (same socket paths, bootstrap script, proxy pump); the desktop must not
depend on `divider-core`.

**Scale/Scope**: one Windows user, two instances (normal, elevated) per version, tens of sessions.

## Constitution Check

*GATE: passed before Phase 0, re-checked after Phase 1.*

| Principle | How this plan complies |
|---|---|
| I. Server owns the workspace | The Windows daemon is detached from every client (breakaway, no inherited client pipes), so closing the app, the CLI or the SSH connection never stops sessions; logoff ends them by OS design and the next connect reports them lost (existing `sessions` file). |
| II. One protocol, many clients | Same frames and RPCs; the only change is the additive `HelloResult.elevated`. The Windows host is reached through the same `divider proxy --stdio` bridge as every host. |
| III. Smallest complete change | No new crate or dependency; one module per concern; the desktop's local pty stack is deleted instead of kept beside the daemon path; no `HERDR_WINDOWS_CONPTY`-style opt-outs, no WMI launcher, no login autostart. Security at the trust boundary (pipe ACL, integrity label, server identity check) is not cut. |
| IV. Agent-agnostic | Status still OSC 7501 → hooks → screen rules; Claude Code hooks reach Windows shells through the same session-only mechanisms (argv, bash function, a PowerShell function). |
| V. Test what can break | Every parser/decision listed under Testing has a Linux unit test; the fallback transport has a fake-`ssh` test; Windows runtime behaviour has an owner procedure with pass criteria per SC. |
| VI. Lightweight | One snapshot of the process table per foreground poll (as the desktop did); ConPTY verified once per daemon; no extra resident processes. |
| VII. Every machine is a host | Endpoint → `ipc.rs`; detach → `daemon.rs`; process tree → `session/terminator.rs`; process inspection → `status/fg.rs`; ConPTY → `conpty.rs`; transports → `divider-client` (`local.rs`, `ssh.rs`, `bootstrap.rs`). No `cfg` in feature code outside these. |

No violations; Complexity Tracking is empty.

## Project Structure

### Documentation (this feature)

```text
specs/007-windows-host/
├── spec.md
├── plan.md              # this file
├── research.md          # R1–R14, decisions taken during implementation
├── data-model.md        # Windows host instance, endpoint, ConPTY bundle, host bundle, session tree
├── quickstart.md        # VPS checks; owner's Windows procedure (local, fidelity, Claude Code, SSH from the Mac, elevation, process tree)
├── contracts/
│   ├── endpoint.md      # pipe name, SDDL, label, server check, lock, detach
│   ├── bootstrap-windows.md  # PowerShell bootstrap conversation, install request `files`, fallback rule, native local install
│   ├── sessions.md      # ConPTY bundle check, default shell, job/terminator, keys, hooks on Windows
│   ├── client-api.md    # connect_with, HelloResult.elevated, platforms, labels
│   └── desktop.md       # local pane removal, labels
├── analysis.md
└── tasks.md
```

### Source Code (repository root)

```text
crates/
├── divider-proto/src/rpc.rs          # HelloResult.elevated (serde default)
├── divider-core/
│   ├── Cargo.toml                    # windows-sys (Windows only)
│   └── src/
│       ├── lib.rs                    # no #![cfg(unix)]; home_dir()
│       ├── ipc.rs                    # NEW: Listener/accept/split, connect (async), connect_blocking, pipe name + SDDL, Windows token helpers
│       ├── paths.rs                  # USERPROFILE root, Windows layout (pipe endpoint, -admin run/log), on_path per OS
│       ├── daemon.rs                 # std try_lock, detach per OS, alive per OS, ipc::Listener
│       ├── proxy.rs                  # connect_or_start shared; Unix pump unchanged; Windows async pump
│       ├── server.rs                 # generic stream, PATH join per OS, bin dir with hard links on Windows, elevated in hello
│       ├── conpty.rs                 # NEW: pinned bundle, verify(dir), ensure() (Windows)
│       ├── session.rs                # umask Unix-only, default shell per OS, terminator, ConPTY check, master Option
│       ├── session/terminator.rs     # NEW: killpg (Unix) / job object (Windows)
│       ├── session/agent.rs          # ctrl+break (Windows)
│       └── status/{fg,hooks}.rs      # Windows foreground; hooks per shell, ipc::connect_blocking
├── divider-client/
│   ├── Cargo.toml                    # windows-sys (Windows only)
│   └── src/
│       ├── lib.rs                    # connect_with(Dial), SSH Windows fallback, local Windows dial
│       ├── bootstrap.rs              # Windows platforms, bundles, `files`, PowerShell command, base64
│       ├── bootstrap.ps1             # NEW: Windows bootstrap
│       ├── local.rs                  # native Windows install + proxy spawn
│       ├── ssh.rs                    # remote command parameter
│       └── hosts.rs                  # elevated label
├── divider-cli/
│   ├── Cargo.toml                    # divider-core on every platform
│   └── src/{main,target}.rs          # daemon/proxy/hook on Windows, endpoint dialer, hosts output
└── divider-desktop/src/              # remove TerminalPane::local, SourceKind::Local, LocalPty stack
scripts/conpty.sh                     # NEW: fetch + verify the pinned NuGet, copy the pair + licence
```

**Structure Decision**: no new crate. Endpoint code exists only in `divider-core::ipc`; the client
library receives an opaque dialer for endpoint connections (`Client::connect_with`), so the
desktop never links `divider-core`.

## Complexity Tracking

None.
