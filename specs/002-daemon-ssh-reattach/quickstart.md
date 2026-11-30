# Quickstart: validating spec 002 (daemon, SSH bootstrap, reattach)

Details: [protocol](contracts/protocol.md), [methods](contracts/rpc-methods.md),
[bootstrap](contracts/bootstrap.md), [client API](contracts/client-api.md), [data model](data-model.md).

## 1. Artifacts

Built on the VPS into `$DIVIDER_ARTIFACTS/002/` (`/mnt/HC_Volume_106431990/divider-artifacts/002/`):

```text
divider.exe                               # Windows 11 client (x86_64)
divider-linux-aarch64, divider-linux-x86_64  # static clients/hosts for Linux
divider-hosts/linux-aarch64/divider       # host binaries the client uploads
divider-hosts/linux-x86_64/divider
divider-hosts/macos-aarch64/divider       # see section 6
SHA256SUMS
```

Copy `divider.exe` **and** the `divider-hosts/` directory into the same folder on the Windows
machine (the client looks for `divider-hosts\<platform>\divider` next to itself, or pass
`--host-binaries <dir>`).

Rebuild (VPS, after `. /mnt/HC_Volume_106431990/divider-env.sh`):

```sh
cargo zigbuild --release -p divider-cli --target aarch64-unknown-linux-musl
cargo zigbuild --release -p divider-cli --target x86_64-unknown-linux-musl
cargo xwin build --release -p divider-cli --target x86_64-pc-windows-msvc
```

## 2. Automated checks (VPS)

```sh
cargo test -p divider-proto -p divider-core -p divider-client -p divider-cli
cargo test -p divider-core -p divider-cli -- --ignored     # long: 100 reattach cycles via sshd etc.
```

The end-to-end tests start a throwaway `sshd` on a high localhost port with keys in `$TMPDIR`; they
never touch `/etc/ssh` or `~/.ssh`.

## 3. Windows 11 client → Linux host (owner)

Prerequisites: Windows OpenSSH client (`ssh.exe` on `PATH`, 8.6 or newer), a host alias in
`%USERPROFILE%\.ssh\config` (e.g. `Host vps`).

| # | Scenario (spec) | Steps | Expected |
|---|---|---|---|
| 1 | US3 first install | `divider connect vps` on a host without `~/.divider` | One auth prompt at most; prints platform, "installed", daemon pid. On the host `ls ~/.divider/bin` shows one `<version>-<sha16>` dir. |
| 2 | US3 no re-transfer | `divider connect vps` again | Prints "already installed"; no transfer. |
| 3 | US5 sessions | `divider new vps --name a -d -- sh -c "yes | head -c 50G | sha256sum"`, `divider new vps --name b -d`, `divider list vps` | Both listed with state, command, size, activity. |
| 4 | US1 survives disconnect | `divider attach vps a`; kill `ssh.exe` in Task Manager (or unplug the network for 5 min) | The client shows "reconnecting…" and resumes by itself; `divider list vps` shows `a` still running; it finishes with the right checksum. |
| 5 | US2 perfect reattach | In session `b` run `htop` (or an agent CLI), press `Ctrl+\` to detach, wait, `divider attach vps b` | Full-screen view restored exactly; after quitting `htop` the earlier shell history is intact and scrollable. |
| 6 | Detach key | In a session press `Ctrl+\` twice quickly | The program receives one `Ctrl+\` (e.g. `cat` exits with SIGQUIT); a single press detaches. |
| 7 | US2 two clients | Attach to `b` from Windows and from a Linux terminal | Both show the same screen; typing in either is seen in both; the session takes the size of the client that typed last. |
| 8 | US4 password | Host alias with a password-only account | One password prompt; after unplugging/replugging the network no second prompt; restarting the client asks again. |
| 9 | US4 host key | Remove the host from `known_hosts`, connect | Prompt shows the fingerprint; answering `no` aborts before anything is sent. |
| 10 | US5 rename/kill/detach | `divider rename vps b c`, `divider detach vps c`, `divider kill vps a` | Renamed; attached clients of `c` return to the shell; `a` disappears. |
| 11 | Logout | Log out of every SSH session on the host, log back in, `divider list vps` | Sessions still running (on hosts with `KillUserProcesses=yes`, after answering `yes` to the keep-alive question). |

Host log for diagnosis: `~/.divider/log/daemon-<instance>.log`.

## 4. Linux host x86_64

Same as section 3 against an x86_64 host; the client uploads `divider-hosts/linux-x86_64/divider`.
The automated suite was run on aarch64 only (no x86_64 machine or qemu on the VPS): run
`cargo test` on any x86_64 Linux machine, or the end-to-end checks of section 3.

## 5. Reattach exactness by hand

`divider new vps --name w -- sh -c 'for i in $(seq 1 20000); do printf "\033[3%dmline %d\033[0m\n" $((i%8)) $i; done; exec sh'`,
detach/attach several times while it prints. The final screen and the scrollback (≥ 10,000 lines)
match a terminal that stayed attached.

## 6. macOS host (owner's Mac laptop)

See "macOS build" below for how the macOS host binary is obtained. With
`divider-hosts/macos-aarch64/divider` in place, repeat section 3 rows 1–7 and 10 against the Mac
(`Remote Login` enabled in System Settings → General → Sharing). There is no logind on macOS: the
daemon detaches with `setsid` and survives logout of SSH sessions.

### macOS build

Recorded during implementation (see the end of this file).
