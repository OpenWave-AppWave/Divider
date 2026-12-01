# Quickstart: validating spec 007 (native Windows host)

Details: [endpoint](contracts/endpoint.md), [Windows bootstrap](contracts/bootstrap-windows.md),
[sessions](contracts/sessions.md), [client API](contracts/client-api.md),
[desktop](contracts/desktop.md).

## 1. Artifacts

Built on the VPS (`artifacts/` in the main checkout, gitignored):

```text
artifacts/002/divider.exe, conpty.dll, OpenConsole.exe, CONPTY-LICENSE.txt   # Windows CLI (x64) + ConPTY 1.25
artifacts/002/divider-{linux,macos}-*                                         # Linux/macOS clients
artifacts/002/divider-hosts/<platform>/divider                                # linux-*, macos-*
artifacts/002/divider-hosts/windows-x86_64/{divider.exe,conpty.dll,OpenConsole.exe}
artifacts/002/divider-hosts/windows-aarch64/…                                 # only if the arm64 build fit on the VPS
artifacts/002/SHA256SUMS
artifacts/001/divider-desktop.exe, conpty.dll, OpenConsole.exe, CONPTY-LICENSE.txt
artifacts/001/divider-hosts/                                                  # same as 002's
```

Copy each folder as a whole (e.g. `C:\divider\002\`, `C:\divider\001\`). The ConPTY files must stay
next to `divider.exe`; `divider-hosts\` next to the client. On a Mac use `divider-macos-aarch64`
renamed to `divider`, next to a copy of `divider-hosts/` (it holds the Windows bundle the Mac sends
to the PC).

## 2. Automated checks (VPS)

```sh
. scripts/dev-env.sh
cargo fmt --check
cargo clippy -p divider-proto -p divider-core -p divider-client -p divider-cli --all-targets -- -D warnings
cargo clippy -p divider-desktop --no-default-features --all-targets -- -D warnings
cargo test -p divider-proto -p divider-core -p divider-client -p divider-cli -p divider-desktop --no-default-features
cargo test -p divider-cli --test local -- --ignored      # 100 local reattach cycles
cargo test -p divider-cli --test e2e -- --ignored        # 100 SSH reattach cycles
scripts/xwin.sh clippy -p divider-core -p divider-client -p divider-cli -p divider-desktop -- -D warnings
```

The Linux tests cover the platform-independent Windows logic (pipe names, SDDL, layout, ConPTY
verification, process-tree walk, hook setup, Windows platforms and bundles, PowerShell bootstrap
encoding and its size limit, the Windows conversation, the `sh -s` → Windows fallback against a
fake `ssh`, the native local install). Nothing Windows-specific is *run* on the VPS.

## 3. Owner's Windows 11 PC

Open Windows Terminal (PowerShell) in `C:\divider\002`. "SessionsGone" means `divider list local`
no longer shows them. Record pass/fail per row.

### 3.1 Local native sessions survive closing everything (US1, SC-001, SC-002)

| # | Steps | Expected |
|---|---|---|
| 1 | `.\divider.exe connect local` | `local: <version>-<sha> installed (windows-x86_64)`, daemon pid; `%USERPROFILE%\.divider\bin\<id>\` holds `divider.exe`, `conpty.dll`, `OpenConsole.exe`. A second run prints `already installed`. |
| 2 | `.\divider.exe new local --name w -d -- powershell -NoLogo -Command "1..600 \| % { $_; Start-Sleep 1 }"` | Returns at once. |
| 3 | Close every Windows Terminal window and every Divider window. Wait 5 minutes. Open a new terminal: `.\divider.exe attach local w` | The counter is still going (~300+), the full history scrolls back; `Ctrl+\` detaches. |
| 4 | Repeat 2–3 ten times with names `w1`…`w10` (SC-001) | 10/10 survive; reattach exact. |
| 5 | `.\divider.exe new local --name p` | A PowerShell (pwsh if installed) prompt appears within 1 s (SC-002: no 3 s pause). Repeat with `-- cmd` and `-- "C:\Program Files\Git\bin\bash.exe" -l`. |
| 6 | In Task Manager → Details: `divider.exe` daemon runs without a window; no console window flashed during 1–5. | |
| 7 | Sign out and back in; `.\divider.exe list local` | Sessions are gone; the connect notes "N session(s) were lost". |
| 8 | Desktop: start `C:\divider\001\divider-desktop.exe`; "+" three times; run `ping -t localhost` in one; close the app; start it again | The three panes reopen as "This computer" sessions (no "not persistent" pane exists anywhere, also not in the host dialog); `ping` kept running. |
| 9 | Paths: create a Windows user with a space and a non-ASCII letter (e.g. `Jan Żółw`) or use an existing one; repeat 1, 2, 3 there | Works; the pipe name uses the SID, so no path limit applies. |
| 10 | `Stop-Process -Name divider` (stops the daemon; sessions end); delete `%USERPROFILE%\.divider\bin\<id>\conpty.dll`; `.\divider.exe new local --name x` | Fails with "ConPTY is incomplete: conpty.dll is missing next to …"; no session starts. Restore: `Stop-Process -Name divider`, delete the `bin\<id>` folder (the next connect reinstalls it). |

### 3.2 ConPTY fidelity (US2, SC-003)

| # | Steps | Expected |
|---|---|---|
| 1 | For each of `unicode.vt`, `dense_cells.vt`, `scrolling.vt`, `sync_output.vt`, `scrollback_fill.vt` in `C:\divider\001\workloads\`: in a native session `cmd /c type C:\divider\001\workloads\<file>`, then `.\divider.exe read local <session>`; do the same in a plain Windows Terminal tab | Final screens match (Polish diacritics, CJK, emoji, box drawing, colours). Note any difference with the file name. |
| 2 | In a Git Bash session: `vim`, `nano`, `htop` (if installed), `less /etc/profile` | Full-screen drawing, arrows, mouse clicks, resize of the attach window all work as in Windows Terminal. |
| 3 | In PowerShell: press Ctrl+C during `ping -t localhost` | Ping stops, prompt returns. `.\divider.exe keys local p ctrl+break` during `ping -t localhost` prints statistics and stops ping [inference: ConPTY maps it]. |
| 4 | Kitty keyboard: in Git Bash run `printf '\e[>1u'; cat -v`, press Ctrl+Enter | Shows a CSI-u sequence (ConPTY 1.25 passes it). Then `printf '\e[<u'`. |

### 3.3 Claude Code for Windows (US2 AS3)

| # | Steps | Expected |
|---|---|---|
| 1 | `.\divider.exe new local --name c -- claude` and in another terminal `.\divider.exe status local --follow` | Status goes working → done/blocked as you use Claude Code (source `hook` or `osc7501`). |
| 2 | `.\divider.exe new local --name ps` then type `claude` in that PowerShell | Same status changes (the session-only `claude` function adds the hooks). `Get-Command claude` shows a Function. |
| 3 | In a Git Bash session type `claude` | Same (exported bash function). |
| 4 | `.\divider.exe status local c --json` | Records show source `hook` (or `osc7501` if Claude Code reports it); note which. |

### 3.4 Windows as an SSH host from the Mac (US3, SC-004)

On the PC (admin PowerShell, once): `Add-WindowsCapability -Online -Name OpenSSH.Server~~~~0.0.1.0`;
`Start-Service sshd`; `Set-Service sshd -StartupType Automatic`. Add a `Host winpc` entry on the
Mac (`HostName <pc>`, `User <you>`).

| # | Steps | Expected |
|---|---|---|
| 1 | On the Mac: `time divider connect winpc` (default shell cmd, as installed) | `winpc: <version>-<sha> installed (windows-x86_64)` within 30 s on 20 Mbit/s. |
| 2 | `divider new winpc --name m -d -- powershell -NoLogo -Command "1..600 \| % { $_; Start-Sleep 1 }"`; close the lid / kill the network for a minute; `divider attach winpc m` | Counter kept going, history exact. |
| 3 | `time divider list winpc` | Under 2 s. |
| 4 | Make PowerShell the SSH default shell on the PC: `New-ItemProperty -Path "HKLM:\SOFTWARE\OpenSSH" -Name DefaultShell -Value "C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe" -PropertyType String -Force`; on the Mac delete nothing, `divider connect winpc` again; then remove `%USERPROFILE%\.divider\bin` on the PC and connect again | Both connects work; the second installs again. Restore with `Remove-ItemProperty -Path "HKLM:\SOFTWARE\OpenSSH" -Name DefaultShell`. |
| 5 | On the PC after 2: Task Manager → `divider.exe` daemon still runs after the Mac disconnects. | |

### 3.5 Elevated separation (US4, SC-005)

| # | Steps | Expected |
|---|---|---|
| 1 | Normal terminal: `.\divider.exe new local --name normal -d -- cmd` | |
| 2 | Terminal → Run as administrator: `.\divider.exe new local --name admin -d -- cmd`; `.\divider.exe list local`; `.\divider.exe hosts` | Lists only `admin`; hosts shows "this computer (administrator)". |
| 3 | Normal terminal: `.\divider.exe list local` | Lists only `normal`; `admin` is not reachable (`.\divider.exe attach local admin` → no such session). |
| 4 | Desktop started "as administrator" | Host labelled "This computer (administrator)", shows only elevated sessions. |
| 5 | `Get-ChildItem \\.\pipe\ \| ? Name -like 'divider-*'` | Two pipes; the elevated one ends in `-admin`. |

### 3.6 Process-tree kill (FR-005, SC-006)

| # | Steps | Expected |
|---|---|---|
| 1 | `.\divider.exe new local --name t -d -- cmd /c "start /b ping -n 10000 127.0.0.1 & ping -n 10000 127.0.0.1"`; Task Manager shows two `PING.EXE`; `.\divider.exe kill local t` | Within 3 s no `PING.EXE`, no leftover `OpenConsole.exe` for that session. |
| 2 | Repeat 20 times (e.g. a PowerShell loop) and count leftover `PING.EXE` | 0 leftovers in 20/20. |

### 3.7 Defender / SmartScreen

First launch of a freshly downloaded folder: if Windows Security blocks or quarantines
`divider.exe`, the CLI reports "the daemon did not start within 10 s … If Windows Security
quarantined divider.exe, restore it and allow it" instead of hanging. Note what you saw.

## 4. Reporting

For each row: pass/fail, and for failures the exact text plus
`%USERPROFILE%\.divider\log\daemon-*.log`.
