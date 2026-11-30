# Contract: local and WSL transports

All transports run spec 002's bootstrap (`specs/002-daemon-ssh-reattach/contracts/bootstrap.md`)
over a child process's stdio, then the frame protocol. Only the differences are listed.

## Local (macOS, Linux)

- Command: `sh -s`, working directory `$HOME`, environment of the client plus
  `DIVIDER_LOCAL_HOST=1`. No askpass.
- Host binary: `--host-binaries <dir>/<platform>/divider`, else
  `<client dir>/divider-hosts/<platform>/divider`, else `<client dir>/divider` (a sibling CLI),
  else the client itself when it is `divider` — the first that exists. Installed to
  `~/.divider/bin/<version>-<sha16>/divider` by the bootstrap (SEND through the pipe).
- `DIVIDER1 ASK-LINGER` is answered `no` without asking the owner.
- The first marker must arrive within 30 s.

## WSL (Windows)

- Command: `wsl.exe --distribution <name> --cd ~ --exec sh -s`; `WSL_UTF8=1`; `CREATE_NO_WINDOW`.
  The program is `wsl.exe` from `PATH`, or `$DIVIDER_WSL` when set (any platform; used by tests).
- The first marker must arrive within 60 s, else the connect fails with
  `wsl: distro "<name>" did not start within 60 s`.
- If `wsl.exe` exits during the bootstrap, the error is `wsl: <its last stderr lines>` (UTF-16 or
  UTF-8, decoded).
- `DIVIDER1 ASK-LINGER` is answered `no` without asking the owner.
- After `DIVIDER1 PROXY`, and after each `session.create` on this connection, the keeper is started
  (keeper.md).

### Bootstrap copy step (additive, WSL only)

Step 2 of the conversation may carry a fourth field and one more line:

```
<version>-<sha16> <size> <sha256> copy\n
<path of the host binary as seen by Windows>\n
```

The script then tries, in order, `wslpath -u <path>` → `cp` to `~/.divider/bin/.tmp.<pid>` → size
check → sha256 check. If all succeed it answers `DIVIDER1 INSTALLED` (no `SEND`); otherwise it
removes the temp file and continues with `DIVIDER1 SEND` exactly as without the step. `PRESENT`
is unchanged (an installed binary is never copied again).

## Daemon start (`divider proxy --stdio`, host side)

- Unchanged: connect to the instance socket, else start `divider daemon` and wait up to 10 s.
- `systemd-run --user --scope --quiet -- divider daemon` is used when
  (`DIVIDER_LOCAL_HOST=1` and `XDG_RUNTIME_DIR` is set) or (linger on, as in spec 002); when it
  fails the plain `divider daemon` (double fork, `setsid`) runs instead.
- The daemon is started without these variables: `DIVIDER_SESSION`, `DIVIDER_SOCKET`,
  `DIVIDER_LOCAL_HOST`, `TMUX`, `TMUX_PANE`, `STY`, `WINDOWID`, `VTE_VERSION`, `WT_SESSION`,
  `TERM_SESSION_ID`, `ITERM_SESSION_ID`, `KITTY_WINDOW_ID`, `WEZTERM_PANE`,
  `ALACRITTY_WINDOW_ID`, `TERMINFO`.
