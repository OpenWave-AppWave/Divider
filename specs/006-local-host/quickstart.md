# Quickstart: validating spec 006 (this computer as a host)

Details: [hosts and CLI](contracts/hosts.md), [transports](contracts/transports.md),
[keeper](contracts/keeper.md), [client API](contracts/client-api.md), [desktop](contracts/desktop.md).

## 1. Artifacts

Built on the VPS (`artifacts/` in the main checkout, gitignored):

```text
artifacts/002/divider.exe                     # Windows client (x86_64)
artifacts/002/divider-{linux,macos}-*          # Linux/macOS clients (also the host binaries)
artifacts/002/divider-hosts/<platform>/divider # host binaries: linux-aarch64, linux-x86_64,
                                               # macos-aarch64, macos-x86_64
artifacts/002/SHA256SUMS
artifacts/001/divider-desktop.exe              # Windows desktop
artifacts/001/divider-hosts/                   # the same host binaries, for the desktop
```

On Windows keep `divider.exe` / `divider-desktop.exe` next to a `divider-hosts\` folder: WSL
distros get `divider-hosts\linux-x86_64\divider` (or `linux-aarch64` on Windows on ARM). On a Mac
the client binary itself is the local host binary.

## 2. Automated checks (VPS)

```sh
. scripts/dev-env.sh
cargo test -p divider-proto -p divider-core -p divider-client -p divider-cli
cargo test -p divider-cli --test local -- --ignored   # long: 100 reattach cycles on the local host
scripts/xwin.sh clippy -p divider-client -p divider-cli -p divider-desktop -- -D warnings
```

`tests/local.rs` runs with its own `HOME` under `$TMPDIR`: local daemon without SSH, survival of
the CLI, its own systemd scope, concurrent first connects, exact resume, lost sessions, status and
hooks on the local host, the default host inside a session, and the WSL transport against a fake
`wsl.exe` (UTF-16 distro list, `/mnt` copy, stdin fallback, keeper).

## 3. Owner's Mac (local host, US1/US4)

Use `divider-macos-aarch64` (or `-x86_64`) renamed to `divider`, e.g. in `~/bin`.

| # | Scenario | Steps | Expected |
|---|---|---|---|
| 1 | US1 first local command | `divider connect local` | Prints `local: <version>-<sha> installed (macos-aarch64)`, daemon pid; no SSH, no password. |
| 2 | US1 survives the terminal | `divider new local --name t -d -- sh -c 'sleep 600'`; quit Terminal/iTerm completely (Cmd+Q); open it again; `divider list local` | `t` is `running`. |
| 3 | US1 exact reattach | `divider new local --name h`; run `htop` (or an agent CLI); `Ctrl+\`; `divider attach local h` | Screen restored exactly; after quitting `htop` the shell history scrolls. |
| 4 | Status | `divider new local --name c -- claude` (if installed) in one window, `divider status local --follow` in another | Status changes appear (spec 003). |
| 5 | Socket length | `ls ~/.divider/run/*/d.sock` | Path under 104 bytes (a longer home gives a clear error, never a hang). |
| 6 | Privacy prompt | In a local session `ls ~/Desktop` | macOS may ask once on behalf of the terminal/app that started the daemon; the command does not hang after you answer. Note which app the prompt names. |
| 7 | US4 one CLI | `divider hosts`; `divider list local`; `divider list <your-ssh-host>` | Host list shows `local` and your SSH aliases; both lists work from the same shell. |
| 8 | Default host in a session | `divider attach local t` … in another session: `divider list` | Lists the sessions of the host the session runs on. |
| 9 | Desktop (optional) | Build on the Mac: `cargo build --release -p divider-desktop -p divider-cli`; run `target/release/divider-desktop`; "+ Shell" three times; quit; start again | The three sessions reopen as panes ("This computer"); `divider list local` shows them. |

Clean up: `divider kill local t` etc.; `pkill -f '.divider/bin/.*/divider daemon'` stops the daemon.

## 4. Owner's Windows PC with WSL (US2/US3/US4)

Prerequisites: at least one WSL 2 distro (e.g. Ubuntu); `divider.exe` next to `divider-hosts\`.

| # | Scenario | Steps | Expected |
|---|---|---|---|
| 1 | US2 discovery | `divider.exe hosts` (or `divider.exe list`) | Shows `local` (not yet on Windows), `wsl:Ubuntu` and other real distros; no `docker-desktop*`; non-ASCII names correct. |
| 2 | US2 first install via /mnt | `wsl --shutdown`, then `divider.exe connect wsl:Ubuntu` | Prints `starting WSL distro Ubuntu…` while it boots, then `installed (linux-x86_64)`; within 15 s cold (SC-004). In the distro `ls ~/.divider/bin` shows one directory. |
| 3 | Warm connect | `Measure-Command { divider.exe list wsl:Ubuntu }` | < 2 s (SC-004). |
| 4 | US2 survives every window | `divider.exe new wsl:Ubuntu --name a -d -- sh -c 'yes | head -c 5G | sha256sum; sleep 600'`; close every terminal and the desktop; wait 2 min (SC-003: 10 min, 10 trials) | Task Manager shows one `wsl.exe` (keeper) still running; `divider.exe list wsl:Ubuntu` shows `a` running, then the right checksum when attached. |
| 5 | Keeper ends | `divider.exe kill wsl:Ubuntu a` (and every other session); wait 1 min; `wsl -l --running` | The keeper `wsl.exe` is gone; the distro stops by itself after WSL's idle timeout. |
| 6 | US2 lost sessions | Start a session, `wsl --shutdown`, `divider.exe list wsl:Ubuntu` | `note: the previous daemon ended unexpectedly …; 1 session(s) were lost`. |
| 7 | Keeper killed | Start a session, kill the keeper `wsl.exe` in Task Manager, close everything, wait 1 min, `divider.exe list wsl:Ubuntu` | Lost-session note (the distro idled out), or the session still running if something else kept the distro up. |
| 8 | Throughput (SC-005) | In the desktop open `Ubuntu (WSL)`, run `time (head -c 2G /dev/urandom | base64)` | Note MB/s (2.7 GB of output / seconds). Compare with the same command in a plain `wsl` window. |
| 9 | US3 desktop | `divider-desktop.exe`, "Hosts…" | Order: This computer (PowerShell, not persistent), each distro, SSH hosts. Open two `Ubuntu (WSL)` terminals; quit the app; start it; "Hosts…" → Ubuntu → "Reopen" | Both sessions reopen with their screens. |
| 10 | US4 errors | `divider.exe list local` | Explains that native Windows sessions come later and names the WSL distros. |
| 11 | `.wslconfig` untouched (SC-006) | Compare `%USERPROFILE%\.wslconfig` before and after | Unchanged (or still absent). |
| 12 | Windows on ARM (if available) | Step 2 on an ARM PC | Installs `linux-aarch64`. |

Report back: timings for 2, 3 and 8; whether 4 holds after 10 minutes; anything printed in UTF-16
garbage; the name shown in any macOS privacy prompt.
