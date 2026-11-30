# Research: local host (2026-11-30)

Scout research before spec 006. Owner answers: docs/decisions.md, round 6.


I didn't run any probes: this session had no shell tool. Every Windows behaviour below comes from code reading or the web, and anything not confirmed is marked **[unverified]** or **[inference]**.

## 1. Native Windows daemon

**ConPTY in 2026: what actually fixes the stream**
- The fix is to ship Microsoft's own ConPTY files with the app: `conpty.dll` and `OpenConsole.exe` from the NuGet package `Microsoft.Windows.Console.ConPTY` (MIT licence, x86/x64/arm64, about 1.2 MB per architecture). Since the rewrite in [terminal#17510](https://github.com/microsoft/terminal/pull/17510) (version 1.22 and later), program output is relayed as-is instead of being re-rendered.
- Windows' own built-in console host does not get these fixes on Windows 10, and on Windows 11 only at major version changes ([discussion #17608](https://github.com/microsoft/terminal/discussions/17608)). If `OpenConsole.exe` is missing next to the dll, ConPTY silently falls back to the system `conhost.exe`. The packaging step has to check that it is there.
- **The `PASSTHROUGH_MODE` flag is not a fix.** It never shipped. The value `0x8` now means "grapheme width mode", so it has to match how our terminal emulator measures character width ([ratty#67](https://github.com/orhun/ratty/issues/67); [TKCode research](https://github.com/AtomUICommunity/TKCode/blob/main/docs/terminal/research/02-pty.md), which reads the current sources). `crates/divider-desktop` still mentions it only in a comment, so nothing to remove.
- **Graphics (APC sequences):** in output from programs, 1.25 relays them verbatim. In input it drops them, so Kitty graphics acknowledgements never reach the program ([#20952](https://github.com/microsoft/terminal/issues/20952), open). 1.25.2609/2611 also cuts large Kitty uploads short; pinning `1.24.261001001` fixes that ([rio#2074](https://github.com/raphamorim/rio/issues/2074)). On the other hand, Kitty keyboard support and not waiting for the device-attributes reply (DA1) are 1.25-only. Mixing an old pair causes crashes and paste corruption ([wezterm#7774](https://github.com/wezterm/wezterm/issues/7774)), so the two files must always be upgraded together.
- **Device-attributes (DA) replies and the Claude Code status probe:** ConPTY sends `ESC[c` at startup and, in 1.24, waits up to 3 s for an answer. Our daemon already answers queries when nobody is attached (`session.rs`), so it must also do so here, or every session start on Windows stalls. ConPTY swallows DA1 requests written into its input, which is correct.
- Whether the `OSC 7501;?` probe now arrives in the right order before DA1 through 1.24/1.25 is **[unverified]**. Spec 001 says the NuGet build fixes it, but that is unconfirmed. On Windows, plan to rely on Claude Code hooks for status, and test OSC 7501 with a probe on the owner's PC.

**How other terminals handle ConPTY**

| Project | Approach |
|---|---|
| WezTerm | Ships the pair in `assets/windows/conhost`, but at stale 1.22 |
| Windows Terminal | Uses the `OpenConsole` inside its own package |
| Zed | Ships the pair (PR #39090, per TKCode) |
| herdr | Ships Microsoft's current app-local ConPTY; `HERDR_WINDOWS_CONPTY=system` turns it off; named pipes; job objects; draws its own cursor because the native one flickers ([herdr Windows docs](https://herdr.dev/docs/windows-beta)) |
| gpui-cn / our spec 001 | `portable-pty` plus a job object with `KILL_ON_JOB_CLOSE` |

**Local communication between app and daemon (named pipes)**
- Use tokio's built-in `tokio::net::windows::named_pipe`. The `interprocess` crate isn't needed, and spec 002 R6 already rejected it as an extra dependency.
- The default pipe permissions give **Everyone read access** ([MS Learn](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights)). We must pass explicit security attributes (`create_with_security_attributes_raw`), with an access list built from SDDL that allows only the current user and SYSTEM.
- Also set `first_pipe_instance(true)`, which gives single-instance behaviour and stops another process from grabbing the name first, and `reject_remote_clients(true)`.
- **Elevation (admin rights):** herdr refuses non-admin clients on an admin server by default (`allow_unelevated_clients`). We need the same rule, or a separate pipe name for admin instances.

**Single-instance lock:** the standard library's `File::try_lock` (stable since Rust 1.89, as I recall) uses `flock` on Unix and `LockFileEx` on Windows. It replaces `libc::flock` in `daemon.rs:105` on both platforms.

**Keeping the daemon alive after the app closes**
- On Windows the program that starts the daemon does the detaching, since Windows has no fork. It runs `divider.exe daemon --foreground` with `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`.
- I'd use `CREATE_NO_WINDOW` rather than `DETACHED_PROCESS`, so helper programs like `git.exe` inherit a hidden console and don't flash windows **[inference]**.
- `CREATE_BREAKAWAY_FROM_JOB` fails with access-denied if the parent's job doesn't allow breakaway. Then retry without it, or start the daemon through WMI `Win32_Process.Create`.
- herdr-core shows the trap ([herdr-core#54](https://github.com/herdrdev/herdr-core/issues/54)): a terminal's kill-on-close job silently kills "detached" children. Only breakaway processes or ones started through WMI survive.
- **Our own desktop has the same trap:** `process_windows.rs:62` sets `KILL_ON_JOB_CLOSE` without `JOB_OBJECT_LIMIT_BREAKAWAY_OK`. A daemon started from a Divider local terminal would die with that tab.
- Windows logoff ends every user process, and there is no equivalent of Linux "linger". herdr says its servers survive logout only when started through Windows OpenSSH. After a reboot, the only path is resume via agent profiles (ADR-006).
- Starting at login is optional: a `HKCU\…\Run` key or a Task Scheduler "at log on" task, both without admin rights. Starting the daemon lazily on first connect is enough for now.

**Which agent CLIs run natively on Windows**

| Agent | Native Windows | Shell |
|---|---|---|
| Claude Code | Yes, Windows 10 1809+ ([docs](https://code.claude.com/docs/en/setup)) | Git Bash recommended; falls back to PowerShell since v2.1.120 ([koromo](https://koromo.io/blog/claude-code-windows-guide/)) |
| Codex | Yes, own Windows sandbox, still labelled experimental (secondary sources, e.g. [this guide](https://codex.danielvaughan.com/2026/04/01/codex-cli-windows-native-sandbox-wsl/)) | PowerShell |
| omp | Yes, has `install.ps1` ([repo](https://github.com/can1357/oh-my-pi)) | — |
| opencode | Yes, runs under pwsh (wezterm#7774) | pwsh |
| Gemini CLI | Node-based **[unverified]** | — |

herdr's Windows integration list covers Claude Code, Codex, OMP and OpenCode, among others. The default program should be `pwsh`, then `powershell`, rather than `portable-pty`'s default `%COMSPEC%` (`cmd.exe`).

## 2. WSL as a local host

- **This is the cheapest path.** The client's transport is just "a child process with stdio running `sh -s`" (`ssh.rs:26-50`). Replacing that command with `wsl.exe --distribution D --cd ~ --exec sh -s` reuses `bootstrap.sh`, the proxy and the frame protocol unchanged, with no askpass.
- Zed does exactly this: it runs `wsl.exe --distribution X --cd ~ --exec env … remote_server proxy` and carries its binary protocol over that stdio ([wsl.rs](https://github.com/zed-industries/zed/blob/main/crates/remote/src/transport/wsl.rs)). That is evidence the pipes are binary-safe **[inference]**.
- Use `--exec`, not `--`. Without it, the default shell re-parses the command line ([ZCode notes](https://github.com/zai-org/ZCode/blob/main/docs/wsl-remote-workspace-design.md)).
- To upload the binary, Zed uses `wslpath -u` plus `cp` from `/mnt/c`, and falls back to stdin. That is worth copying so the ~10 MB binary isn't streamed every time.
- `wsl.exe` discards the caller's stdin even when the guest command doesn't read it ([WSL#42094](https://github.com/microsoft/WSL/issues/42094)). This is harmless here, because the bootstrap reads stdin.
- Throughput and startup time (cold VM boot vs warm start) are **[unverified]** and need measuring on the owner's PC.
- **Finding distros:** `wsl -l -q` prints UTF-16LE with NUL bytes unless `WSL_UTF8=1` is set ([podman#26527](https://github.com/podman-container-tools/podman/issues/26527)). Reading the registry key `HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss\{GUID}` (`DistributionName`, `Version`) avoids starting a process at all **[inference]**. Hide `docker-desktop*` distros.
- **Keeping the daemon alive — the main risk.** By default a distro shuts down about 15 s (`instanceIdleTimeout`) after its last `wsl.exe` session ends, and the VM after 60 s (`vmIdleTimeout`). A Microsoft collaborator says background daemons do **not** keep a distro alive; the fix is `[general] instanceIdleTimeout=-1`, and `vmIdleTimeout` doesn't matter ([WSL#41081](https://github.com/microsoft/WSL/discussions/41081), [#13291](https://github.com/microsoft/WSL/issues/13291)).
  - The setting lives in `%USERPROFILE%\.wslconfig`, applies to all distros, and needs `wsl --shutdown` to take effect.
  - The alternative is a hidden "keeper" `wsl.exe` process started with breakaway. systemd inside WSL doesn't help.
  - So: while the desktop app's proxy `wsl.exe` is open, the distro stays up. About 15 s after the app closes, **dividerd and its agents are killed**. This is the WSL counterpart of the existing linger prompt.
- **Path translation:** `wslpath -u/-w`, and `\\wsl.localhost\<distro>\…`. The daemon owns the files, so translation is only needed for drag-and-drop and "open in Explorer".
- On Windows on ARM, WSL distros are aarch64, which our musl builds already cover.

## 3. Local macOS and Linux

- `connect_unix` (`lib.rs:147`) only connects; it doesn't start the daemon or pick its version. The simplest local dialer runs the bundled `divider proxy --stdio` directly (no bootstrap), waits for the `DIVIDER1 PROXY` marker, then speaks frames. That reuses start-up, the per-version instance and the systemd logic in `proxy.rs`, and keeps `divider-core` out of the GUI binary.
- **Linux desktop:** a daemon forked from the app stays inside the app's or terminal tab's systemd scope. Locally I'd use `systemd-run --user --scope` whenever the user manager is reachable, not only when linger is on **[inference]**.
- **macOS:**
  - The double fork plus `setsid` survives the app quitting.
  - A daemon started from Divider.app makes Divider the "responsible process" for privacy (TCC) folder-access prompts **[inference]**.
  - Logout kills everything; a LaunchAgent would only be needed for autostart.
  - The socket path `/Users/<user>/.divider/run/<ver>-<sha16>/d.sock` is about 60 bytes, well under the 104-byte limit, and `check_socket_len` already guards it.

## 4. How other apps show "this computer" next to remote hosts

- **herdr:** a "Local" row comes first in the machine sidebar and opens immediately, without waiting for SSH. When a machine disconnects, its rows stay dimmed with the cached state. The marketing page labels it "This computer" ([docs](https://herdr.dev/docs/connecting-machines)).
- **T3 Code:** a "Local environment" toggle in Settings → Environments, with SSH environments added alongside it. Turning it off also disables its WSL backends ([remote-access.md](https://github.com/pingdotgg/t3code/blob/main/docs/user/remote-access.md)).
- **VS Code and Zed** (from memory, **[unverified]**): local is the default window. Remote Explorer (VS Code) and the Remote Projects dialog (Zed) list SSH hosts and WSL distros as peers.

Recommendation: put "This computer" first in the sidebar, with WSL distros listed as their own hosts under it.

## 5. Unix-only code in `divider-core` and the minimum abstraction

**What is Unix-specific today:**
- the whole crate is `#![cfg(unix)]` (`lib.rs:3`)
- fork, `setsid`, `umask`, `dup2` (`daemon.rs:56-95`)
- `flock` (`daemon.rs:97`)
- `kill(pid, 0)` to check whether a process is alive (`daemon.rs:139`)
- Unix socket listener (`daemon.rs:46`, `server.rs:15,46,53`)
- Unix socket in `proxy.rs`, plus `systemd-run`
- `HOME`, mode `0700` and the `sun_path` length check (`paths.rs`)
- `SESSION_UMASK` and `cmd.umask` (`session.rs:37,125`)
- `killpg` with SIGHUP/SIGKILL (`session.rs:386-418`)
- in the CLI, `Daemon` and `Proxy` are `cfg(unix)` (`main.rs:70-91`)

**Minimum abstraction:**
1. A `paths::Endpoint`: a socket path on Unix, a pipe name per user and instance on Windows. Root folder `%USERPROFILE%\.divider`.
2. A small `ipc` module with `bind`/`accept`/`connect`. `Daemon::serve` and `connection` take any `AsyncRead + AsyncWrite` stream.
3. The lock moves to the standard `File::try_lock`.
4. Detaching: `fork`/`setsid` on Unix; on Windows the starting program passes creation flags.
5. A session "terminator" with `hangup()` and `kill()`: `killpg` on Unix; on Windows `ClosePseudoConsole`, then `TerminateJobObject` after a grace period. Port the desktop's `process_windows::Job` and `pty.rs` resize thread into core.
6. `umask` only on Unix; process-alive check via `OpenProcess`.
7. `Dialer::Local`, which connects or starts the daemon, with retry on pipe-busy.

`proxy.rs` and `bootstrap.sh` stay Unix-only; WSL uses them as they are.

## Recommendation and effort/risk ranking

| # | Host | Architecture | Effort | Risk |
|---|---|---|---|---|
| 1 | Local macOS/Linux | `Dialer::Local` runs the bundled `divider proxy --stdio`; `systemd-run --user --scope` on Linux | S (1–3 days) | Low |
| 2 | WSL | Generalise the SSH transport into a "command transport": `wsl.exe … --exec sh -s`, upload via `/mnt` copy, distro list, keep-alive prompt or keeper process | M (3–6 days) | Medium: idle shutdown, unmeasured throughput |
| 3 | Native Windows | Daemon on named pipes, ConPTY with the bundled pair plus a job per session, launcher-side detach with breakaway | L (2–4 weeks) | High: ConPTY fidelity and version churn, the probe, cursor/IME, nothing survives logoff |

Order: 1 → 2 → 3. WSL gives Windows users Linux-quality agent sessions quickly, while native Windows matures.

## Questions only the owner can answer

1. On local Windows, must agents survive only the GUI closing, or also logoff and reboot? Logoff always kills them, so the most we can offer is resume.
2. On your PC today, do your agents run natively (PowerShell/Git Bash) or inside WSL? That decides whether path 2 or 3 comes first.
3. May Divider change `%USERPROFILE%\.wslconfig` (`instanceIdleTimeout=-1`: global, needs `wsl --shutdown`) after asking, or should it use a hidden keeper `wsl.exe` process instead?
4. Is shipping Microsoft's ConPTY pair OK, and which version: 1.24 (graphics work) or 1.25 (Kitty keyboard)?
5. Should the desktop's local terminals (spec 001 `LocalPty`) become daemon sessions that outlive the GUI (ADR-001), or stay tied to the app?
6. Is Windows as an SSH target (a Windows dividerd reached from your Mac) in scope? And should admin-elevated sessions be shareable with normal clients?