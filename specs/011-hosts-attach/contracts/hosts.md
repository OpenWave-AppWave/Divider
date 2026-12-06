# Contract: host states, failure classes, connection policy, `divider hosts`

Implements FR-005–FR-011, FR-025. Types: data-model.md `Problem`, `ConnectionState`,
`HostState`, `HostPrefs`, `LinkInfo`.

## Failure classes (`divider_client::problem`)

Evaluated top to bottom; the first match wins. "stderr" is the tail `Error::Ssh` carries.
`<alias>` is the SSH name, `<hostname>` the resolved `hostname` (else the alias).

| # | Match | Class | Kind | Fatal | Fix |
|---|---|---|---|---|---|
| 1 | `Error::SignIn(k)` (a prompt the policy refused) | sign_in | k | yes | `ssh <alias>` |
| 2 | stderr `REMOTE HOST IDENTIFICATION HAS CHANGED` | error | | yes | `ssh-keygen -R <hostname>` (message: "the host key changed — check it before removing the old one") |
| 3 | stderr `Host key verification failed` | sign_in | host_key | yes | `ssh <alias>` |
| 4 | stderr `Permission denied (` and no password/keyboard-interactive prompt was asked | sign_in | key | yes | `ssh-copy-id <alias>` |
| 5 | stderr `Bad configuration option`, `bad configuration options`, `garbage at end of line`, `Unsupported option`, `no argument after keyword`, `Can't open user config file` | error | | yes | `ssh -G <alias>` |
| 6 | stderr `Could not resolve hostname`, `Name or service not known`, `nodename nor servname`, `Temporary failure in name resolution` | offline | | no | `ssh <alias>` |
| 7 | stderr `Connection timed out`, `Operation timed out`, `Connection refused`, `No route to host`, `Network is unreachable`, `Connection reset`, `kex_exchange_identification`, `Connection closed by`, `stdio forwarding failed`, `channel 0: open failed`; or `ConnectTimeout` expiry | offline | | no | `ssh <alias>` |
| 8 | `Error::UnsupportedPlatform` | error | | yes | `ssh <alias> uname -sm` |
| 9 | `Error::NoHostBinary` | error | | yes | `divider connect <alias>` — message adds "from the computer with the Divider app (it carries every platform's build)" |
| 10 | WSL transport errors (`Error::Io` from `wsl.exe`) | error | | no | `wsl.exe --distribution <name>` |
| 11 | `Error::Bootstrap`, `Error::Rpc`, `Error::Protocol`, anything else | error | | no | `divider connect <host>` |

`message`: the last meaningful stderr line or the error text, control characters removed,
≤ 300 characters. Tests: one captured OpenSSH (Linux) and Win32-OpenSSH output per row
(`crates/divider-client/src/problem/fixtures/`), SC-007.

## Prompt policy and retries

| Who | Policy (first / reconnects) |
|---|---|
| CLI commands (`connect`, `list`, `attach`, `run --host`, …) | `Always` / `Always` (unchanged) |
| Desktop: owner action (New terminal, Attach…, Sign in, Connect, open a cached row) | `Initial` / `Never` |
| Desktop: startup policy, watchers of hosts the owner did not just act on | `Never` / `Never` |
| TUI: its own host | `Initial` / `Never`; `^B R` = `retry_now(Initial)` |
| Daemon host links | `Unattended` / `Unattended` |

Retry schedule (client supervisor, desktop watcher, daemon links): first retry after 250 ms, then
1 s, 2 s, 4 s, … capped at 120 s; reset after a successful connection. No automatic retry after a
fatal problem; `retry_now` (desktop "Sign in"/"Retry now", TUI `^B R`, `host.connect`, a new
request on a daemon link) runs one attempt immediately.

## States shown

| State | Desktop label | TUI / `host.list` text |
|---|---|---|
| idle | — | `not connected` |
| connecting | "Connecting…" | `connecting…` |
| connected | — | `connected` |
| reconnecting | "Reconnecting · next try in 40 s" | `reconnecting (3) · 40s` |
| offline | "Offline · next try in 1:20" | `offline · 1m20s` |
| sign_in | "Sign in needed (password)" + "Sign in" | `sign in needed (password) — <fix>` |
| error | reason + "Copy fix" (+ "Retry now") | `error: <message> — <fix>` |

Visual mapping: research R17 (no red-light for hosts).

## Startup policy (desktop)

1. `local`: watched and its detached sessions reopened (spec 006/007, unchanged).
2. Pinned hosts (`HostPrefs.pinned`), in host-list order.
3. Recent hosts: `last_used_ms` within 14 days, newest first, at most 10, not pinned.

Each is watched with policy `Never`; their sessions join the sidebar; no pane opens for them.
Hosts in `HostPrefs` that are no longer in the host list are shown in the Hosts view as "not in ssh
config" (pinned ones still connect: the alias may still work through ssh's own resolution).

"Used" stamps `last_used_ms` when the owner creates, attaches or opens a session on the host.

## `divider hosts`

```text
divider hosts [--json] [--no-resolve]
```

Terminal:

```text
HOST         KIND            TARGET
local        this computer
wsl:Ubuntu   WSL distro
vps          ssh             kc@203.0.113.7
gpu          ssh             ubuntu@gpu.lan:2222 via bastion
```

`TARGET` is empty when unresolved. When the config uses `Match exec`, a last line says
`targets not shown: ~/.ssh/config uses Match exec`. JSON (piped or `--json`):
`[{"host":"vps","kind":"ssh","label":"vps","target":{"user":"kc","hostname":"203.0.113.7","port":22,"proxy_command":false}}]`
(`target` omitted when unresolved; `user`/`proxy_jump` omitted when absent). `--no-resolve` skips
`ssh -G`. Kinds and labels as spec 006/007 (`this computer (administrator)` when elevated).
