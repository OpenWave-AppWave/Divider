# Contract: native Windows sessions

## ConPTY bundle check (FR-003)

Before the first session the daemon verifies, next to `current_exe()`, `conpty.dll` and
`OpenConsole.exe` against the pinned SHA-256 for its architecture (ConPTY 1.25.261109001). The
result is cached for the daemon's life. On failure `session.create` returns `SPAWN_FAILED` with:

- `ConPTY is incomplete: <file> is missing next to <exe> (Divider ships conpty.dll and
  OpenConsole.exe with divider.exe); reinstall Divider`
- `ConPTY is damaged: <file> next to <exe> does not match the shipped build 1.25.261109001;
  reinstall Divider`

The daemon never falls back to the system ConPTY or `conhost.exe`.

## Program

- No command → `pwsh.exe` if found on the daemon's `PATH`, else `powershell.exe`.
- Environment as on Unix (`TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=ghostty`,
  `TERM_PROGRAM_VERSION`, `DIVIDER_SESSION`, `DIVIDER_SOCKET`); `PATH` joined with `;`, starting
  with `run\<instance>[-admin]\bin` (hard links `divider.exe` and, when no other `dv` exists,
  `dv.exe`; a copy when hard links fail).
- Working directory: the requested one, else `%USERPROFILE%`.

## Process tree (FR-005)

- The program is assigned to a new job (`KILL_ON_JOB_CLOSE | BREAKAWAY_OK`) right after it starts.
- `session.kill`: close the pseudo console; after 2 s (or at once if the program already exited)
  terminate the job. Removing the session or ending the daemon closes the job.
- Keys: `ctrl+c` = 0x03 (ConPTY raises `CTRL_C_EVENT`); `ctrl+break` = `ESC[3;70;0;1;8;1_
  ESC[3;70;0;0;8;1_` (win32-input-mode key down/up). On Unix hosts `ctrl+break` fails with
  `INVALID_PARAMS` "ctrl+break exists only on Windows hosts".

## Start-up queries (FR-004)

ConPTY's `ESC[6n` and `ESC[c` are answered by the daemon's emulator while no client is attached
(unchanged behaviour; covered by a test).

## Foreground process

Newest deepest descendant of the program (Toolhelp snapshot), name without `.exe`, polled as on
Unix (on output at most every 250 ms, at least every 1 s; names recomputed when the process
changes).

## Claude Code hooks (Windows)

- Settings hook command: `divider hook claude` (Unix: absolute quoted path, unchanged).
- Program `claude` / `claude.exe` (any path): argv gets `--settings <file> --plugin-dir <dir>`.
- Program `pwsh[.exe]` / `powershell[.exe]` without arguments, or no command (default shell):
  argv becomes `<shell> -NoLogo -NoExit -Command <F>` where `<F>` defines `function global:claude`
  that runs the first `claude` application on `PATH` with `--settings '<file>' --plugin-dir
  '<dir>' @args` (single quotes doubled inside paths). The session's displayed command is
  unchanged.
- Every session: `BASH_FUNC_claude%%=() { if [ -t 0 ] && [ -t 1 ]; then command claude --settings
  '<file>' --plugin-dir '<dir>' "$@"; else command claude "$@"; fi; }` (paths with `/`).
- No wrapper directory on `PATH`. `--no-hooks` / `hooks = false` disables all of it.
- `divider hook claude` connects with `ipc::connect_blocking(DIVIDER_SOCKET)`.
