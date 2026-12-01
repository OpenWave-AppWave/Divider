# Research: Native Windows Host

Background: `docs/research-local-host.md` §1 and §5 (scout, 2026-11-30). Owner answers: rounds 6–7
in `docs/decisions.md`. Each decision: what was chosen, why, what else was considered. Nothing here
was run on Windows; Windows behaviour marked **[inference]** is checked by the owner (quickstart).

## R1. Local endpoint on Windows: a per-user named pipe

- **Decision**: `\\.\pipe\divider-<user SID>-<instance>` (`-admin` appended for elevated daemons),
  created with `tokio::net::windows::named_pipe::ServerOptions`: `first_pipe_instance(true)` for
  the first instance, `reject_remote_clients(true)`, and `create_with_security_attributes_raw`
  from the SDDL `O:<sid>D:P(A;;GA;;;SY)(A;;GA;;;<sid>)` (elevated: plus
  `S:(ML;;NWNR;;;HI)`). Clients (`divider proxy`, `divider hook`, the CLI inside a session) open
  it, retry while `ERROR_PIPE_BUSY`, and then check the server: `GetNamedPipeServerProcessId` →
  the process token's user SID must equal the client's and its elevation must equal the
  client's; otherwise the connection is dropped with "the pipe … is served by another user or
  elevation level".
- **Rationale**: the default pipe DACL gives Everyone read access; the explicit DACL admits only
  the user and SYSTEM. The pipe namespace is machine-wide, so the SID in the name keeps users
  apart and the owner check defeats squatting (an owner can only be set to a SID in the
  creator's token). `first_pipe_instance` doubles as a second guard against two daemons. tokio's
  pipes are overlapped I/O, which a full-duplex proxy needs: synchronous handles serialise a
  blocked `ReadFile` with every `WriteFile` on the same handle.
- **Alternatives**: AF_UNIX sockets on Windows (no tokio support, no ACL control beyond the file
  system); the `interprocess` crate (rejected in spec 002 R6, tokio already has what is needed);
  TCP on localhost (any local user can connect).

## R2. Elevated daemons are separate (FR-008)

- **Decision**: a process's elevation (`TokenElevation`) is part of its instance identity on
  Windows: separate pipe name (`-admin`), run directory (`run\<instance>-admin`), lock, pid,
  sessions file and log. The elevated pipe carries a High mandatory label with no-write-up and
  no-read-up, so a Medium-integrity process of the same user cannot open it even knowing the
  name. Unelevated clients never see `-admin` instances in `other_daemons`. `HelloResult` gains
  `elevated`; `HostAddress::Local` is labelled "This computer (administrator)" in an elevated
  client.
- **Rationale**: the DACL alone cannot tell an elevated token from a filtered one of the same
  user; the integrity label can. An elevated client reaching its own elevated daemon only is
  what "kept apart" means; showing an elevated host in an unelevated app would already leak it.
- **Alternatives**: herdr's `allow_unelevated_clients` (one pipe, check at accept) — needs the
  server-side check on every connection and still shares sessions on purpose; rejected by the
  owner (round 7 #4: separate).

## R3. Single-instance lock

- **Decision**: `std::fs::File::try_lock` (stable since 1.89): `flock` on Unix (same semantics as
  the current `libc::flock` call), `LockFileEx` on Windows. `TryLockError::WouldBlock` = another
  daemon. On Unix the file keeps mode 0600.
- **Rationale**: removes the last direct `libc` call in the lock; one code path.

## R4. Detaching on Windows (FR-002)

- **Decision**: there is no fork; `divider daemon` without `--foreground` re-spawns itself as
  `divider daemon --foreground` with `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP |
  CREATE_BREAKAWAY_FROM_JOB`, stdin/stdout `NUL`, stderr appended to the log, working directory
  `%USERPROFILE%`, and returns. Before spawning, the launcher clears `HANDLE_FLAG_INHERIT` on its
  own standard handles, so the daemon never holds the starting client's or sshd's pipes. If the
  starting process's job forbids breakaway (`ERROR_ACCESS_DENIED`), it retries without the flag
  and logs that the daemon lives as long as that job. The daemon also clears the flag on its own
  standard handles, so sessions do not hold the log open.
- **Rationale**: Win32-OpenSSH puts each session in a kill-on-close job that allows breakaway
  (Win32-OpenSSH#1032; psmux#187 confirms breakaway is what keeps a server alive after an SSH
  disconnect). A child that inherits sshd's stdout pipe keeps the channel open forever
  (Win32-OpenSSH#2452), and one that inherits the client's pipe hides the proxy's exit from the
  client. `CREATE_NO_WINDOW` gives the daemon a hidden console that helper programs inherit, so
  no console windows flash.
- **Alternatives**: `DETACHED_PROCESS` (console children would each pop a window); starting
  through WMI `Win32_Process.Create` when breakaway is denied (COM or a PowerShell hop, unclear
  environment; no known Divider client runs inside a non-breakaway job: the desktop's own
  terminals are gone with this spec, Windows Terminal does not use one) — not built, recorded as
  a risk; login autostart (owner round 6 #2: no).

## R5. Windows SSH bootstrap: PowerShell through `-EncodedCommand`

- **Decision**: the remote command is `powershell -NoLogo -NoProfile -NonInteractive
  -InputFormat None -ExecutionPolicy Bypass -EncodedCommand <base64 of UTF-16LE script>`. The
  script (`bootstrap.ps1`, comments and indentation stripped before encoding) speaks the spec 002
  conversation with the same markers, reads the install request and payload byte-exactly from
  `[Console]::OpenStandardInput()` (unbuffered), writes markers to
  `[Console]::OpenStandardOutput()`, installs into `%USERPROFILE%\.divider\bin\<id>\` through a
  temp directory renamed into place, and starts `divider.exe proxy --stdio` with
  `System.Diagnostics.Process` (`UseShellExecute = false`, no redirection) and waits for it.
- **Rationale**: Win32-OpenSSH runs the command through the configured default shell (`cmd /c` or
  `powershell -c`); `powershell … -EncodedCommand <base64>` contains nothing either shell
  interprets (base64 is `[A-Za-z0-9+/=]`), and Windows PowerShell 5.1 exists on every Windows 11.
  `-InputFormat None` stops PowerShell from consuming stdin itself (the Chocolatey one-liner
  idiom). A native command without redirection inherits the parent's standard handles — the
  same mechanism PowerShell's own `NativeCommandProcessor` relies on for a top-level native
  command — so frames flow between sshd and the proxy without PowerShell in the data path;
  calling `Process.Start` directly also avoids PowerShell transcription capturing the output.
  The encoded command stays under cmd's 8191-character limit (tested: script ≤ 2900 characters).
  base64 encoding is 20 lines instead of a dependency.
- **Alternatives**: `-Command -` with the script on stdin (PowerShell's line reader may read
  ahead into the payload and needs blank-line-terminated blocks); two SSH processes (install,
  then `.\.divider\bin\<id>\divider.exe proxy --stdio`; a second authentication and against FR-007
  "same connection"); requiring Git Bash's `sh` on the server's PATH.

## R6. Recognising a Windows SSH host

- **Decision**: the client tries spec 002's `sh -s` first. If the remote side ends before
  `DIVIDER1 HELLO` and `ssh` exited with anything but 255 (its own connection/authentication
  failures), or the HELLO names a POSIX layer on Windows (`MINGW*`, `MSYS*`, `CYGWIN*`: Git Bash's
  `sh` was on PATH), it runs the Windows bootstrap once on a fresh `ssh`. The outcome is remembered
  for the client's lifetime, so reconnects go straight to the right bootstrap. If both fail, the
  error of the first attempt is reported (the server is most likely Unix).
- **Rationale**: one round trip on Unix hosts (the common case: the VPS) and no localised message
  matching (cmd says "is not recognized" only in English; the owner's Windows may be Polish). The
  askpass cache answers the second authentication without asking again.
- **Alternatives**: a polyglot command (`sh -s || powershell …` breaks Windows PowerShell 5.1,
  which has no `||`); persisting the host's OS on disk (a new client-side state file for a ~1 s
  saving on the first command of each client process; not built).

## R7. Host bundle and install id

- **Decision**: a Windows host binary is a bundle: `divider.exe`, `conpty.dll`,
  `OpenConsole.exe`, found together in `<host-binaries>/<platform>/` or
  `divider-hosts/<platform>/` next to the client, or (for this machine's platform) next to the
  client's sibling `divider.exe` or the client itself. The payload is the three files
  concatenated; sha256 and the install id (`<version>-<sha16>`) are computed over the payload, so
  a new ConPTY build gets a new instance. The install request gets a fifth field
  `files divider.exe:<n>,conpty.dll:<n>,OpenConsole.exe:<n>`; names are checked against
  `[A-Za-z0-9][A-Za-z0-9._-]*` by the script. Platforms: `windows-x86_64` (`AMD64`),
  `windows-aarch64` (`ARM64`); an arm64 host without an arm64 bundle gets the x64 bundle (runs
  emulated, including OpenConsole).
- **Rationale**: the ConPTY pair must sit next to the binary (R9); sending one payload keeps the
  conversation's single SEND/INSTALLED step and the existing size + checksum checks.
- **Alternatives**: a zip (needs a dependency on the client and `Expand-Archive` on the host);
  separate SEND per file (three more conversation steps).

## R8. `local` on Windows: native install, no PowerShell

- **Decision**: `Transport::Local` on Windows finds the bundle for this machine (R7), writes it
  to `%USERPROFILE%\.divider\bin\<id>\` if `divider.exe` is missing there (temp directory + rename;
  a concurrent installer's result is accepted), and spawns `<id>\divider.exe proxy --stdio` with
  `CREATE_NO_WINDOW` and `DIVIDER_LOCAL_HOST=1`, then waits up to 30 s for `DIVIDER1 PROXY`.
  Files are written from the bytes read for hashing (not copied), so a browser's
  Mark-of-the-Web stream is not carried over.
- **Rationale**: the same install layout and instance rules as `sh -s` locally (spec 006 R1: the
  daemon must run from an install directory so the app folder can be replaced while it runs),
  without a ~0.5 s PowerShell start on every connect.
- **Alternatives**: running the PowerShell bootstrap locally (slower, AV noise); running the
  daemon from the app folder (instance `<version>-dev`, locks the app's files).

## R9. ConPTY 1.25 bundle (FR-003)

- **Decision**: ship `Microsoft.Windows.Console.ConPTY` **1.25.261109001** (latest stable,
  2026-11-09; nupkg sha256 `3d77f535…6f09`), files `runtimes/win-<arch>/native/conpty.dll` and
  `build/native/runtimes/<arch>/OpenConsole.exe`, MIT licence (`microsoft/terminal` LICENSE)
  shipped as `CONPTY-LICENSE.txt`. The daemon pins their SHA-256 per architecture
  (`conpty.rs`) and verifies them next to its own executable once, before the first session; a
  missing or mismatching file fails `session.create` with "ConPTY is incomplete: conpty.dll is
  missing next to <path> — reinstall Divider" (or "… does not match the shipped build"). The
  files are not committed: `scripts/conpty.sh <dest> <x64|arm64>` downloads the pinned package
  into `.dev/cache`, checks its hash and the file hashes, and copies the pair and the licence.
- **Rationale**: `portable-pty` loads `conpty.dll` by name (the executable's directory is searched
  first) and silently falls back to the system ConPTY if absent; `conpty.dll` silently falls
  back to `conhost.exe` if `OpenConsole.exe` is not next to it. Checking hashes catches damaged
  or mixed pairs (mixing versions corrupts streams, wezterm#7774). 2.3 MB of third-party
  binaries do not belong in git history; the build is reproducible from the pinned hash.
- **Alternatives**: 1.24.261001001 (better Kitty graphics uploads, no Kitty keyboard or DA1
  fix; owner chose 1.25); an environment opt-out to the system ConPTY (not needed, FR-003 says
  refuse).

## R10. Session process tree and interrupts (FR-005)

- **Decision**: each session's program is assigned, right after it starts, to a new job object
  with `KILL_ON_JOB_CLOSE | BREAKAWAY_OK` (ported from the desktop's `process_windows::Job`).
  The terminator: `hangup` closes the pseudo console (console programs get `CTRL_CLOSE_EVENT`),
  `kill` (after the existing 2 s grace) terminates the job; the job handle closing with the
  session ends anything left. Ctrl+C is byte 0x03 through ConPTY (console `CTRL_C_EVENT` to the
  foreground). `divider keys <s> ctrl+break` sends the win32-input-mode sequence for Ctrl+Break
  (`ESC[3;70;0;1;8;1_` + key-up), which ConPTY turns into `CTRL_BREAK_EVENT` **[inference]**;
  on Unix hosts that key is refused.
- **Rationale**: Windows has no process groups for a console; jobs are how herdr, the desktop and
  gpui-cn end a tree. `BREAKAWAY_OK` lets a session start a detached daemon or keeper.
- **Known gap**: a program can start children before it is assigned (portable-pty cannot create
  suspended); such early children escape the job. Recorded risk; SC-006 is owner-tested.

## R11. Start-up queries (FR-004)

- **Decision**: no new code. ConPTY sends `ESC[6n` (portable-pty passes
  `PSEUDOCONSOLE_INHERIT_CURSOR`) and `ESC[c` at start and waits for the answers; the daemon's
  emulator already answers terminal queries whenever no client is attached
  (`session.rs`, spec 002/003), and the attached client's terminal answers otherwise. A Linux
  test asserts that DA1 and CPR are answered with no client. The OSC 7501 probe keeps working as
  in spec 003 (answered by the daemon before DA1); whether ConPTY 1.25 relays the probe in order
  is checked on the owner's PC.

## R12. Default program on Windows

- **Decision**: a session without a command runs `pwsh.exe` when it is on `PATH`, else
  `powershell.exe` (ported from the desktop's `windows_shell`); cmd and Git Bash are run by
  naming them (`divider new local -- cmd`, `-- "C:\Program Files\Git\bin\bash.exe" -l`). `TERM`,
  `COLORTERM`, `TERM_PROGRAM*` are set as on Unix (Git Bash and ports read them).
- **Rationale**: `portable-pty`'s default is `%COMSPEC%` (cmd); every Windows terminal defaults to
  PowerShell.

## R13. Claude Code hooks on Windows (US2 AS3)

- **Decision**: the settings file's hook command is `divider hook claude` (the session's `PATH`
  starts with the daemon's bin directory, so this resolves in Git Bash, PowerShell and cmd alike;
  an absolute path would need different quoting per shell). The session gets hooks when (a) the
  program is `claude`/`claude.exe` (argv gets `--settings … --plugin-dir …`), (b) it is
  `pwsh`/`powershell` without arguments or the default shell: the program runs with `-NoExit
  -Command` defining a global `claude` function that calls the real `claude` application with
  the settings, (c) bash (Git Bash) imports the exported function `BASH_FUNC_claude%%`, which
  calls `command claude` with the settings when stdin/stdout are terminals. No `claude` wrapper
  script is put on `PATH` on Windows (a `.cmd` wrapper would ask "Terminate batch job (Y/N)?" on
  Ctrl+C, a POSIX one would loop through MSYS path translation). cmd sessions get no hooks
  (status then comes from OSC 7501 or screen rules).
- **Rationale**: the same three session-only mechanisms as spec 003, mapped to Windows shells; the
  owner's files are never changed.

## R14. Desktop (FR-006)

- **Decision**: delete `TerminalPane::local`, `SourceKind::Local`, the "not persistent" rows and
  every `cfg!(windows)` branch that chose them; "This computer" (reopen at start, "+", split,
  host dialog) is the daemon host on every OS. Delete the local pty stack only that pane used
  (`LocalPty`, `pty_io`, `process`, `process_windows`, `shell`, `LocalTerminalOptions`) and the
  `windows-sys`/`portable-pty`/`libc` features it needed. The host label comes from
  `HostAddress::label`, which marks an elevated app's local host.
- **Rationale**: owner round 6 #5 and FR-006; keeping a second local terminal path would keep two
  ConPTY integrations.

## R15. Foreground process on Windows

- **Decision**: `status/fg.rs` gets the Windows branch: the session's foreground process is the
  newest deepest descendant of its program in a Toolhelp snapshot (ported with its test from the
  desktop); its name without `.exe` feeds `agent_of`. Command lines of other processes are not
  read (needs `NtQueryInformationProcess`), so Node-based agents show as `node` and rely on OSC
  7501 or hooks.

## R16. Files on Windows

- **Decision**: no permission bits are set on Windows; `%USERPROFILE%` already grants only the
  user, SYSTEM and Administrators. The socket-length check is Unix-only. `HOME` lookups become
  `paths::home_dir()` (`HOME` on Unix, `USERPROFILE` on Windows).

## Decisions taken during implementation

(Owner reachable only through the integrator; conservative choices recorded here.)

1. ConPTY binaries are not committed to git (R9); `scripts/conpty.sh` reproduces them from the
   pinned NuGet hash. Artifacts carry them next to every Windows `divider.exe`
   (`artifacts/002/`, `divider-hosts/windows-*/`) and next to `divider-desktop.exe`.
2. `Client::connect_with` takes a connect closure (any `AsyncRead + AsyncWrite` stream) rather
   than the boxed `Dial` type of the first contract draft: call sites stay one line and the
   client crate still holds no endpoint code (contracts/client-api.md updated).
3. `divider-core` gains `sha2` (ConPTY verification; already in the graph through the client) and
   `windows-sys` for Windows only; tokio's `io-std` feature for the Windows proxy.
4. The Windows SSH fallback is remembered per `Client` only (R6); a new CLI process pays one
   failed `sh -s` round trip (~1 SSH handshake) before the PowerShell bootstrap.
5. The PowerShell script uses aliases and short names so that the whole remote command is 7104
   characters (cmd's limit is 8191; a test keeps it ≤ 8000). Error text from the script is one
   UTF-8 line.
6. `ConnectReport.platform` names the bundle actually sent (an arm64 host given the x64 bundle
   reports `windows-x86_64`).
7. An elevated client labels the local host "This computer (administrator)"; an unelevated one
   never learns that an elevated daemon exists (also not via `other_daemons`).
8. PowerShell sessions with hooks run `-NoLogo -NoExit -Command <function>`, which hides the
   PowerShell banner; `--no-hooks` (or `[status] claude_hooks = false`) leaves argv untouched.
9. On Windows the sessions' `run\<instance>\bin` holds hard links (copies across volumes) to the
   daemon's binary; an existing file is kept, because a running `divider.exe` cannot be replaced
   and the directory is per instance (same binary by construction).
10. A job that forbids breakaway gets a retry without the flag and a log line; no WMI launcher
    (R4).
11. `divider keys <s> ctrl+break` is new (Windows only; refused on Unix hosts with
    `INVALID_PARAMS`).
12. The core's session tests spawn `sh` and are compiled on Unix only; the Windows session path is
    lint-checked by `scripts/xwin.sh clippy` and verified by the owner (quickstart §3).
13. Desktop: if reopening "This computer" fails at start the window shows the notification and
    the empty state (there is no local pane to fall back to any more).
