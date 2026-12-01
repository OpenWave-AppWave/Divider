# Contract: CLI additions (spec 005)

## `divider tui`

```text
divider tui [--host HOST] [--prefix KEY] [-F FILE] [--host-binaries DIR]
```

| Option | Meaning |
|---|---|
| `--host HOST` | Host address (spec 006: `local`, `wsl:<name>`, SSH name, `ssh:<name>`). Default: inside a Divider session its daemon; otherwise `local` (on Windows, where `local` has no daemon yet, the spec 006 error asks for `--host`). |
| `--prefix KEY` | Prefix key for this run, overriding `tui.toml` (`ctrl+b` default; `ctrl+<letter>`, `ctrl+space`, `alt+<letter>`, `f1`–`f12`). |

- Needs a terminal on stdin and stdout; otherwise exits 2 with `divider: tui needs a terminal`.
- Quitting (prefix `q`) exits 0 and leaves every session running; the layout is saved first.
- Connection errors before the first screen: exit 1, `divider: <message>`; after it the TUI shows
  reconnecting and keeps the panes (spec 002 resume).
- Config: `$XDG_CONFIG_HOME/divider/tui.toml` (`~/.config/divider/tui.toml`), on Windows
  `%APPDATA%\divider\tui.toml`; keys `prefix`, `theme` (`auto`, `night`, `dawn`). A malformed file
  exits 2 naming the file.
- Restores the host's terminal on every exit path (raw mode off, alternate screen left, mouse,
  bracketed paste, focus reporting and keyboard enhancement popped, cursor shown), panics included.

## `--host` on every host-taking command

`list`, `connect`, `new`, `attach`, `detach`, `rename`, `kill`, `status`, `tui` accept
`--host <HOST>` (the agent verbs `run`, `send`, `keys`, `interrupt`, `wait`, `read` already do).

| Form | Meaning |
|---|---|
| `divider list vps` / `divider list --host vps` | same |
| `divider attach vps api` / `divider attach --host vps api` | same |
| `divider rename --host vps api web` | rename on `vps` |
| `divider status --host vps 3` | session 3 on `vps` |
| `divider attach --host vps local api` | error: too many arguments |
| `divider list vps --host vps` | error, exit 2: `give the host once: --host or the first argument` |

Without either, the spec 006 rules apply unchanged (session daemon inside a session; `list` prints
the hosts; other commands fail with `no host given (and not inside a Divider session)`).
