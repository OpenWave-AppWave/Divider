# Research: This Computer as a Host

Background research: `docs/research-local-host.md` (scout, 2026-11-30). Owner answers: rounds 6–7
in `docs/decisions.md`. Each decision below: what was chosen, why, what else was considered.

## R1. One command transport for SSH, local and WSL

- **Decision**: the client's connection is always "a child process whose stdio runs `sh -s`",
  fed `bootstrap.sh` and then the frame protocol. Three commands: `ssh -T … -- <host> sh -s`
  (unchanged), `sh -s` (local, macOS/Linux) and `wsl.exe --distribution <D> --cd ~ --exec sh -s`
  (WSL). `Dialer::Ssh` becomes `Dialer::Host { transport }`; askpass and the keep-alive prompt
  stay SSH-only.
- **Rationale**: `ssh.rs` already is such a transport; Zed connects to WSL exactly this way
  (`wsl.exe --distribution X --cd ~ --exec …`), which shows the pipes are binary-safe. `--exec`
  avoids the default shell re-parsing the command line. One code path means reconnect, reattach,
  status and exact resume cannot differ between host kinds (FR-008).
- **Alternatives**: a separate local dialer running `divider proxy --stdio` directly (research
  §3) — rejected: the instance would be `<version>-dev` unless the binary sits in an install
  directory, so a CLI and a desktop of the same version could start two daemons, and an app
  update would replace the binary of a running daemon. Running the bootstrap locally installs a
  copy at `~/.divider/bin/<version>-<sha16>/divider` exactly as on a server.

## R2. Local host: bootstrap through `sh -s`

- **Decision**: `local` runs `sh -s` in `$HOME` with `DIVIDER_LOCAL_HOST=1`; the bootstrap reports
  this machine's platform, the client sends the binary it finds for it (the `divider-hosts`
  directory, then a sibling `divider` next to the client executable, then the client itself when
  it is `divider`), and the script installs it once (SEND through the local pipe, ~10 MB, < 100 ms)
  and execs `divider proxy --stdio`. The keep-alive (linger) question is never asked locally: local
  sessions end at logout by design (spec assumptions).
- **Rationale**: same install, locking and lost-session behaviour as spec 002 (FR-001) with no new
  code on the host side. Cost per connect when the daemon runs: `sh`, `uname`, `id`, `loginctl`
  and one sha256 of the binary — well under SC-002's 500 ms.
- **Alternatives**: hard links or a `cp` instead of SEND — not needed, the pipe is local.

## R3. Keeping local daemons alive on Linux desktops (FR-002)

- **Decision**: when the proxy starts a daemon for a local client (`DIVIDER_LOCAL_HOST=1`), it
  runs it in `systemd-run --user --scope` whenever `XDG_RUNTIME_DIR` is set (falling back to the
  plain double fork if `systemd-run` fails), not only with linger as for SSH. On macOS the double
  fork plus `setsid` is enough.
- **Rationale**: a daemon forked from an app or a terminal tab stays in that app's or tab's
  systemd scope (`app-*.scope`, `vte-spawn-*.scope`), which the desktop may stop with everything
  in it. Its own scope under the user manager survives that. Without linger the user manager stops
  at logout and takes the scope with it — matching the spec (sessions end at logout). For SSH the
  rule stays linger-only: there, a scope in the user manager would die with the last SSH session
  even where `KillUserProcesses=no` would have kept a plain daemon.
- **Alternatives**: `systemd-run --user` as a service — needs a unit name per instance and
  changes how the daemon is supervised; a scope is the minimum.

## R4. The daemon's environment when started locally

- **Decision**: the proxy starts the daemon without variables that describe the starting
  terminal or session: `DIVIDER_SESSION`, `DIVIDER_SOCKET`, `DIVIDER_LOCAL_HOST`, `TMUX`,
  `TMUX_PANE`, `STY`, `WINDOWID`, `VTE_VERSION`, `WT_SESSION`, `TERM_SESSION_ID`,
  `ITERM_SESSION_ID`, `KITTY_WINDOW_ID`, `WEZTERM_PANE`, `ALACRITTY_WINDOW_ID`, `TERMINFO`
  (the desktop's `FOREIGN_TERMINAL_ENV` idea).
- **Rationale**: every session inherits the daemon's environment. Over SSH that is a clean login
  environment; locally it is whatever terminal ran the first command, and a session must not
  believe it runs inside tmux or another terminal. `TERM`, `COLORTERM`, `TERM_PROGRAM*` are
  already set per session (spec 003).
- **Alternatives**: `env -i` with a login shell — loses `PATH`/locale the owner expects; rejected.

## R5. Host addresses

- **Decision**: `local`, `wsl:<name>`, `ssh:<name>` (forces SSH, for an SSH host literally named
  `local`), anything else is an SSH name or `user@host`. Parsed by `divider_client::HostAddress`;
  `Client::connect(ConnectOptions::new(addr), prompter)` dispatches on it, so existing callers
  (CLI, desktop) gain local and WSL hosts unchanged. `local` on Windows fails with an explanation
  naming the WSL distros (spec 007 adds native Windows). `wsl:` off Windows fails clearly unless a
  WSL program is configured (`DIVIDER_WSL`, used by the tests).
- **Rationale**: FR-006; one addressing scheme for CLI, desktop and the coming agent CLI. `:` is
  not valid in an SSH host alias, so `wsl:` cannot shadow one.
- **Alternatives**: new `Client::connect_local`/`connect_wsl` methods — every caller would need
  its own dispatch; rejected.

## R6. WSL distro discovery (FR-003)

- **Decision**: run `wsl.exe --list --quiet` with `WSL_UTF8=1` and `CREATE_NO_WINDOW`; decode the
  output as UTF-16LE when it has a UTF-16 BOM or NUL bytes (older WSL ignores `WSL_UTF8`), else
  UTF-8; trim BOM, CR and blank lines; hide helper distros `docker-desktop*`, `rancher-desktop*`,
  `podman-machine*`.
- **Rationale**: listing does not boot the VM; the decoder handles both encodings, so non-ASCII
  names survive. The registry (`HKCU\…\Lxss`) would avoid a process but needs registry bindings in
  `divider-client` (a new `windows-sys` dependency there); a 50 ms process is cheaper to maintain.
- **Alternatives**: registry — rejected for the dependency; `wsl -l -v` — columns are localised.

## R7. WSL transport details (FR-004, FR-009)

- **Decision**: `wsl.exe --distribution <D> --cd ~ --exec sh -s`, env `WSL_UTF8=1` (wsl.exe's own
  messages in UTF-8), `CREATE_NO_WINDOW`, killed on drop. The first bootstrap line must arrive within
  60 s, else `wsl: distro "<D>" did not start within 60 s`; the CLI prints
  `divider: starting WSL distro <D>…` when connecting takes over a second, the desktop pane shows
  "Starting WSL distro…". When `wsl.exe` ends during the bootstrap, its stderr (decoded like the
  list) becomes the error (`There is no distribution with the supplied name.`). The Linux binary
  matches `uname -m` in the distro (aarch64 on Windows on ARM).
- **Rationale**: matches Zed; cold starts are bounded and explained (FR-009). 60 s covers a cold
  VM plus a large distro's systemd start with margin; SC-004 expects 15 s.
- **Alternatives**: polling `wsl -l --running` for progress — extra processes for no extra
  information.

## R8. Installing through the shared filesystem (FR-004)

- **Decision**: one additive bootstrap step. For WSL the client sends
  `<id> <size> <sha256> copy\n<windows path of the host binary>\n`; the script converts the path
  with `wslpath -u`, `cp`s it to the temp file and checks size and sha256 as for SEND. Success:
  `DIVIDER1 INSTALLED` without `SEND`. Any failure (no `wslpath`, UNC path, copy error, checksum):
  it falls back to `DIVIDER1 SEND` and the stream, as before.
- **Rationale**: avoids streaming 10 MB through `wsl.exe` on every new version (Zed does the same);
  the checksum makes the copy as safe as the stream. The client always sends the script itself, so
  old scripts never meet new clients.
- **Alternatives**: always stream — slower on first install; `\\wsl.localhost\<D>\…` writes from
  Windows — writes into the distro's filesystem from outside, with permission and timing pitfalls.

## R9. The WSL keeper (FR-005)

- **Decision**: after each successful connect to a WSL distro and after each session it creates
  there, the client starts `wsl.exe --distribution <D> --cd ~ --exec sh -c 'exec
  "$HOME/.divider/bin/<id>/divider" keep'` detached and hidden (`CREATE_NO_WINDOW |
  CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`; without breakaway when the parent's job
  forbids it). Inside the distro `divider keep` takes `~/.divider/run/<instance>/keeper.lock`
  (another keeper holds it → exit at once), connects to the daemon socket and polls `session.list`
  every 2 s; it exits after 30 s without a running session (or without a daemon). The `wsl.exe`
  ends with it and the distro may idle-stop.
- **Rationale**: owner round 7 (keeper, no `.wslconfig` change). A distro stays up while a
  `wsl.exe` session runs; background daemons alone do not keep it up. The Windows side must start
  the process to give it breakaway flags (a Linux process cannot); the lifetime decision is taken
  inside the distro, next to the daemon, so it follows the daemon's sessions whoever created them.
  The 30 s grace covers the gap between a connect and the first session.
- **Alternatives**: `instanceIdleTimeout=-1` in `.wslconfig` — rejected by the owner (global,
  needs `wsl --shutdown`); a keeper started by the daemon through interop — the interop process
  belongs to the `wsl.exe` that started the daemon and is not guaranteed to outlive it
  [inference]; a keeper on the Windows side with its own lifetime logic — would need a protocol
  client on Windows outliving the app, i.e. a Windows daemon (spec 007).

## R10. CLI host argument and the default host (FR-006)

- **Decision**: the host positional becomes optional, decided by count: each command has a fixed
  number of other positionals (`attach`/`detach`/`kill` 1, `rename` 2, `list`/`new`/`connect` 0,
  `status` 0–1); one more means the first is the host. Without a host, inside a session
  (`DIVIDER_SOCKET` set) the command talks to that session's daemon socket directly; outside a
  session `list` prints the host list (`divider hosts`), other commands fail with
  `no host given (and not inside a Divider session)`. `status` keeps spec 003's form: one argument
  is a host.
- **Rationale**: backwards compatible with every spec 002/003 invocation; the session's socket is
  exactly the host the session runs on, whatever its kind and whichever `divider` binary runs.
- **Alternatives**: a `--host` flag — a second way to say the same thing; a reserved `.` host —
  unnecessary with the count rule.

## R11. Desktop (FR-007)

- **Decision**: the "Remote…" button becomes "Hosts…": rows for "This computer", each WSL distro
  (Windows), each `~/.ssh/config` host, then a free-text SSH field. Each persistent host has "New
  terminal" and "Reopen" (attach every session on that host with no attached client). On macOS and
  Linux "This computer" is the `local` host, "+ Shell" opens a local daemon session, and at start
  the app reopens the detached local sessions (or creates one); if the local host fails, a
  notification explains it and a non-persistent shell opens instead. On Windows "This computer" and
  "+ Shell" keep the PowerShell pane, labelled "PowerShell · not persistent", until spec 007.
  Panes are labelled "This computer", "<distro> (WSL)" or the SSH name.
- **Rationale**: minimal functional change ahead of the visual redesign; reopen is what makes
  "quit and reopen" (US3) work without a session browser. Runtime `cfg!(windows)` branches keep the
  macOS/Linux GUI path compiled by the Windows cross build (the VPS cannot build GPUI for Linux).
- **Alternatives**: a session browser per host — redesign scope; reopening every local session at
  start including attached ones — duplicates panes of a second window.

## R12. Testing on a Linux VPS

- **Decision**: `crates/divider-cli/tests/local.rs`, `harness = false`: its `main` sets `HOME` to a
  private directory before any thread (the local transport and daemon read `HOME`), then runs the
  tests in order (long ones only with `--ignored`). The WSL transport runs against a fake
  `wsl.exe` script (`DIVIDER_WSL`): it answers `--list --quiet` in UTF-16LE and runs
  `--distribution D --cd ~ --exec …` with `HOME=<root>/D`; a fake `wslpath` logs its use.
- **Rationale**: in-process clients need a `HOME` per test binary; a custom harness avoids
  `set_var` races with test threads. The fake bridge exercises the real script, copy step, stdin
  fallback, transport kill and keeper spawn.

## Decisions taken during implementation

(Recorded while the owner was away; each is conservative and easy to revisit.)

- D1. Linger is never offered on local or WSL hosts (R2); `connect_report().kills_at_logout` is
  still reported.
- D2. `ConnectOptions`, `ConnectReport`, `Error` and `ConnectionState` are unchanged; local/WSL
  failures use `Error::Io` with a readable message, so the public API only grows.
- D3. The keeper counts *running* sessions; exited sessions kept for their screen do not keep the
  distro awake (spec: "when the last session ends").
- D4. Helper distros hidden: `docker-desktop*`, `rancher-desktop*`, `podman-machine*`.
- D5. The desktop computes the host list when the dialog opens (one `wsl.exe --list` on Windows).
- D6. The desktop's Windows job object now allows breakaway, so a keeper started from a Divider
  PowerShell pane survives that pane (research §1 trap).
- D7. `divider list` without a host outside a session prints the host list exactly like
  `divider hosts` (JSON when piped), matching the spec's "`divider list` shows `wsl:Ubuntu`".
- D8. The `~/.ssh/config` parser moved from the desktop into `divider-client` (behind `hosts()`),
  not exported: the desktop and CLI only need the merged host list.
- D9. At start on macOS/Linux the desktop reopens every *detached* local session, including ones
  the CLI created; sessions attached elsewhere (another window, a terminal) are left alone.
- D10. The transports' stderr tail decodes leniently (NULs of UTF-16 dropped, empty lines
  skipped); for SSH this only drops blank lines from error messages.
- D11. The local e2e suite (`tests/local.rs`) shares `Screen`/`create`/`reconnected`/
  `next_status` with `e2e.rs` through `tests/common/mod.rs` instead of copying them.
- D12. Not verifiable on the VPS and left to the owner (quickstart §4): real `wsl.exe` pipe
  binary-safety and throughput, breakaway behaviour, UTF-16 stderr of a real `wsl.exe`, cold-start
  time, Windows on ARM.
- D13. SC-002 measured on the VPS (Linux aarch64) with the release `divider-linux-aarch64`, fresh
  `HOME`: first `new local -d` including install, daemon start in its own scope and the session
  180 ms; warm `list local` 56–64 ms; warm `new local -d` 70 ms. Debug builds take ~2.5 s
  (unoptimised sha256 of a large debug binary), so the test asserts the bounds in release only.
