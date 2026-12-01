# Data Model: This Computer as a Host

No protocol types change. The entities live in `divider-client` (addresses, transports, host list)
and inside a WSL distro (keeper lock).

## HostAddress (`divider_client::HostAddress`)

| Variant | Text form | Meaning |
|---|---|---|
| `Local` | `local` | This computer (macOS/Linux; Windows: error until spec 007) |
| `Wsl(name)` | `wsl:<name>` | WSL distro `<name>` (Windows; elsewhere only with `DIVIDER_WSL`) |
| `Ssh(name)` | `<name>`, `user@host`, `ssh:<name>` | SSH host (config alias or `user@host`) |

Validation: surrounding whitespace trimmed; `wsl:` and `ssh:` need a non-empty name; a name may not
start with `-` (would read as an `ssh`/`wsl.exe` option). `Display` prints the text form
(`ssh:local` for an SSH host named `local`). `label()`: "This computer", "<name> (WSL)", `<name>`.

## HostEntry (`divider_client::HostEntry`)

| Field | Type | Notes |
|---|---|---|
| `address` | `HostAddress` | |
| `label` | `String` | `address.label()` |

`divider_client::hosts()` returns, in order: `local` (always; on Windows it stands for the
non-persistent shell until spec 007), every visible WSL distro (Windows), every `Host` alias of
`~/.ssh/config` without patterns, de-duplicated.

## Transport (client-internal)

| Kind | Child command | Env | Bootstrap differences |
|---|---|---|---|
| SSH | `ssh -T -o … -- <host> sh -s` | askpass vars | linger offer; no hello timeout |
| Local | `sh -s` (cwd `$HOME`) | `DIVIDER_LOCAL_HOST=1` | no linger offer; hello timeout 30 s |
| WSL | `wsl.exe --distribution <D> --cd ~ --exec sh -s` | `WSL_UTF8=1` | no linger offer; hello timeout 60 s; copy step; keeper |

Lifecycle per connection (all kinds): spawn → script → HELLO → install (PRESENT / copy /
SEND) → PROXY → frames; the child is killed when the link ends; reconnect spawns a new child.

## Keeper (inside a WSL distro)

| Item | Value |
|---|---|
| Windows process | `wsl.exe --distribution <D> --cd ~ --exec sh -c 'exec "$HOME/.divider/bin/<id>/divider" keep'`, hidden, breakaway |
| Lock | `~/.divider/run/<instance>/keeper.lock` (`flock`, held for the process lifetime) |
| Poll | `session.list` over `~/.divider/run/<instance>/d.sock` every 2 s |
| Exit | no running session (or no daemon) for 30 s continuously |

States: `starting` → lock busy → `exit 0` (another keeper runs) | lock taken → `watching`
(idle timer reset by each poll that sees a running session) → idle ≥ grace → `exit 0`.

## Target (CLI-internal)

| Variant | When |
|---|---|
| `Address(HostAddress)` | the host positional is present |
| `Session(socket)` | no host and `DIVIDER_SOCKET` is set (inside a session) |
| none | no host outside a session: `list` prints hosts, others fail |
