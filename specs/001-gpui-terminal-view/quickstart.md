# Quickstart: spike 001 on Windows 11

What the owner runs on the Windows PC, and how the VPS builds it. Formats:
[contracts/cli.md](contracts/cli.md), [contracts/bench-report.md](contracts/bench-report.md),
[contracts/workloads.md](contracts/workloads.md).

## 0. Build on the VPS (already done for each delivery)

```bash
. /mnt/HC_Volume_106431990/divider-env.sh
cargo test -p divider-desktop --no-default-features            # host logic tests
scripts/xwin.sh clippy -p divider-desktop -- -D warnings          # Windows lint
scripts/xwin.sh build --release -p divider-desktop --bin divider-desktop
cargo run -p divider-desktop --no-default-features --bin divider-workloads -- "$DIVIDER_ARTIFACTS/001/workloads"
cp "$CARGO_TARGET_DIR/x86_64-pc-windows-msvc/release/divider-desktop.exe" "$DIVIDER_ARTIFACTS/001/"
```

Delivery folder `divider-artifacts/001/`: `divider-desktop.exe`, `workloads/` (files +
`manifest.json`; the 100 MB dump is generated on the PC on first benchmark run), `NOTICE`.

## 1. Copy and start

1. Copy the whole `001` folder to the PC, e.g. `C:\divider\001`. No installer, no runtimes: the
   C runtime is static and `d3dcompiler_47.dll` is part of Windows 10/11.
2. Double-click `divider-desktop.exe`. First start compiles the GPU shaders (expect a short
   pause); note how long the window takes to appear.

Expected: a window whose glass reaches the top edge (desktop visible and blurred behind it),
Divider's title bar with one workspace tab, the `+ Shell` and `Open replay…` buttons and the
three window buttons, and one PowerShell pane (click it: the spectral top edge appears on the
focused pane). In the checks below, "+ → New local shell" is the `+ Shell` button and
"+ → Open replay…" is the `Open replay…` button. The pane may need a click before it takes keys.

## 2. Manual checks (write results into the report's manual items)

| # | Check | Spec |
|---|---|---|
| 1 | Title bar: drag moves the window; double-click maximizes/restores; hovering the maximize button shows Snap Layouts; min/max/close work | US3-5 |
| 2 | Wallpaper visible and blurred behind the window; stays blurred after the first frame and after resizing | US3-1, SC-009 |
| 3 | Settings → Personalization → Colors → Transparency effects **off**: window turns opaque with the same layout and colours, no errors; on again → glass returns | US3-2, SC-009 |
| 4 | Remote Desktop into the PC (or start with `--opaque`): opaque rendering | US3-2 |
| 5 | Switch Windows dark ↔ light (Settings → Colors → Choose your mode): palette switches within a second, terminal colours too, while output streams | US3-3, FR-012 |
| 6 | `+` → New local shell, several times; split by dragging a tab onto an edge of another pane; drag the divider; move a tab into another group; 20+ panes stay usable | FR-006 |
| 7 | Click between panes and use the keyboard: only the focused pane shows the spectral edge | US3-4 |
| 8 | In PowerShell: `Get-ChildItem C:\Windows\System32` → select text with the mouse → paste in Notepad: exactly the selection | FR-005 |
| 9 | Right-click in a pane pastes; Ctrl+Shift+V pastes; Ctrl+Shift+C copies; Ctrl+C interrupts `ping -t localhost` even with a selection present | FR-005 |
| 10 | `wsl`/`ssh` into a box and run `htop` or `vim`: mouse clicks go to the program; Shift+drag selects; Shift+right-click pastes | FR-005, edge case |
| 11 | Type `exit` in one local pane: only that pane shows "Process exited", others keep working | US4-2 |
| 12 | `+` → Open replay… → `workloads\unicode.vt`: CJK, emoji, Polish diacritics (zażółć gęślą jaźń), box drawing look right; compare with `type workloads\unicode.vt` in Windows Terminal | US1-3, SC-008 |
| 13 | Drag the window between monitors with different scaling while a replay streams; resize quickly by the edge: no crash, no artifacts, final size correct | US1-2, edge cases |
| 14 | Minimize during a long replay (`dump` via `--replay`), restore: screen correct, memory bounded (Task Manager) | edge case |

The remote pane (US1-1), its full-screen programs and the keystroke-echo latency (SC-003) come
with spec 002's client; they are not in this build.

## 3. Benchmark (US2)

Close other heavy applications, plug in the laptop / use the "Best performance" power mode,
put the window on the primary monitor. In PowerShell:

```powershell
cd C:\divider\001
.\divider-desktop.exe --bench          # ~3–5 minutes, the window shows the scenarios; don't touch it
$LASTEXITCODE                           # 0 = automated gates pass, 1 = a gate failed, 2 = could not run
Get-Content (Get-ChildItem bench-results\bench-*.txt | Sort-Object LastWriteTime | Select-Object -Last 1)
```

Windows Terminal comparison for SC-002 (the dump file exists after the first `--bench`), in a
Windows Terminal window of about 200×50:

```powershell
Measure-Command { cmd /c type C:\divider\001\workloads\dump_100mb.vt } | Select-Object TotalSeconds
```

Then re-run only the dump with that number so SC-002 is evaluated automatically:

```powershell
.\divider-desktop.exe --bench --only dump_100mb --wt-dump-secs <TotalSeconds>
```

Optional: run the whole suite once more with `--opaque` to measure the cost of glass.

Send back the `bench-results` folder (both `.json` and `.txt`) and the manual-check results.
The ADR-004 verdict (SC-010) is recorded in `docs/decisions.md` from them.

## 4. Remote panes (spec 002 client) and SC-003

The delivery folder holds `divider-hosts\` (the daemon binaries for Linux/macOS hosts, from
`$DIVIDER_ARTIFACTS/002/`) next to `divider-desktop.exe`; keep them together. Windows'
OpenSSH client (`ssh.exe`) must be on PATH and the host reachable as in `ssh <host>`.

1. `.\divider-desktop.exe --remote <host>` (a `Host` from `~\.ssh\config` or `user@host`):
   a remote pane opens; password / 2FA prompts appear as dialogs (masked), an unknown host key
   and the keep-alive offer (`loginctl enable-linger`) as yes/no. A shell appears within 3 s
   of authentication (US1-1). The `Remote…` button opens more remote panes (host list from
   your ssh config, or type a host).
2. Run `htop`, `vim` and an agent CLI for 10 minutes (US1 independent test).
3. Pull the network cable / disable Wi-Fi for ~10 s: the pane shows an amber
   "Reconnecting (n)…" pill, then continues where it left off when the network returns.
4. Close the pane, reopen with `Remote…`: the old session keeps running on the host
   (`divider ls` there), the new pane gets a new session.
5. SC-003: `.\divider-desktop.exe --bench --remote <host>` runs the whole suite plus
   `echo_latency` (answer any SSH prompt; the benchmark waits up to 120 s). Its session is
   killed at the end. The report then lists SC-003 as measured instead of manual.
