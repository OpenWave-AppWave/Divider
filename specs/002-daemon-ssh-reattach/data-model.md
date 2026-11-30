# Data Model: Daemon, SSH Bootstrap and Reattach Spike

All state lives in the daemon's memory, except the files under `~/.divider` listed with **Host**.
Types are defined in `crates/divider-proto/src/rpc.rs` (wire) and `crates/divider-core` (daemon).

## Host

An SSH config entry as seen by the client.

| Field | Type | Rules |
|---|---|---|
| `name` | string | Passed to `ssh` unchanged (SSH config alias or `user@host`). |
| `platform` | `linux-x86_64` \| `linux-aarch64` \| `macos-aarch64` \| `macos-x86_64` | From `uname -s`/`uname -m` (`arm64` = `aarch64`); anything else → error naming the platform. |
| `kill_user_processes` | bool | `loginctl show-session` → `KillUserProcesses=yes` (Linux only). |
| `linger` | bool | `/var/lib/systemd/linger/<user>` exists. |
| `state` | ConnectionState | See **Connection**. |

Files on the host (`~/.divider`, created 0700):

| Path | Content |
|---|---|
| `bin/<version>-<sha16>/divider` | Installed binary; `sha16` = first 16 hex digits of its sha256. Immutable once renamed in. |
| `bin/.tmp.<pid>` | Transfer in progress; removed on failure or after 10 minutes. |
| `run/<instance>/daemon.lock` | `flock` held by the running daemon of that instance. |
| `run/<instance>/d.sock` | Unix socket (0600); path ≤ 107 bytes (103 on macOS). |
| `run/<instance>/daemon.pid` | Daemon pid. |
| `run/<instance>/sessions` | Number of sessions the daemon holds (lost-session report after a crash/reboot). |
| `log/daemon-<instance>.log` | Daemon log: start, lock, sessions, errors. |

## Daemon

| Field | Type | Rules |
|---|---|---|
| `instance` | string `<version>-<sha16>` | From its install directory; `<version>-dev` outside an install. One per user per instance (lock). |
| `pid` | u32 | |
| `lost_sessions` | u32 | Read from `sessions` at start, then reset to 0. |
| `sessions` | map id → Session | |
| `other_daemons` | [instance] | Other instances whose lock is held (reported, never killed). |

## Session

| Field | Type | Rules |
|---|---|---|
| `id` | u64 | Daemon-unique, increasing from 1. |
| `name` | string | Default = id. 1–64 chars, no control chars, not a number, unique. |
| `command` | [string] | argv; empty = the user's login shell. |
| `cwd` | string | Default `$HOME`. |
| `cols`, `rows` | u16 | 1–1000; follow the most recently active attachment. |
| `state` | `running` \| `exited` | `exited` once the child exited and output drained (or 500 ms after exit). |
| `exit_code` | u32? | Set with `exited`. |
| `created_ms`, `last_activity_ms` | u64 | Epoch ms; activity = output or input. |
| `attached` | u32 | Number of attachments. |
| `seq` | u64 | **Output position**: total bytes the program produced. |
| emulator | `ghostty-vt` Terminal | ≥ 10,000 lines history (limit 11,000, ≤ 24 MiB), continuation tracking 64 KiB. |
| ring | 4 MiB of the newest output | Covers positions `[seq - len, seq)`. |

State transitions: `running` → (`child exit` + `PTY EOF` or 500 ms) → `exited` → (`session.kill`) →
removed. `running` → (`session.kill`: SIGHUP to the process group, SIGKILL after 2 s) → `exited` →
removed. Memory per session ≤ 32 MiB.

## Attachment

A client's view of a session; daemon side "subscriber", client side `Attachment`.

| Field | Type | Rules |
|---|---|---|
| `channel` | u32 | Chosen by the client, non-zero, unique per connection. |
| `size` | (u16, u16) | Its own terminal size; applied when it attaches, types or resizes. |
| `visible` | bool | `true` → output drains at `Visible` priority, else `Background`. |
| `sent` | u64 | Next position the daemon sends. |
| `acked` | u64 | Position the client consumed; `sent - acked ≤ 512 KiB`. |
| `last_seq` (client) | u64? | End of received output; sent on reattach. |

Resume rule: `last_seq ∈ [ring.start, ring.end]`, no resize since `last_seq` and the requested
size equals the current one → replay from `last_seq`; otherwise a snapshot
tagged `seq = ring.end`, then output from there. A subscriber whose `sent` falls behind
`ring.start` gets a snapshot once it has credit again.

## Connection (client side)

`Connecting` → `Connected` → (`ssh` exit / EOF / 5 missed pings / frame error) →
`Reconnecting { attempt, error }` → `Connected` … ; `close()` → `Disconnected`.
