# Contract: host addresses and CLI host arguments

## Addresses

| Text | Host |
|---|---|
| `local` | this computer |
| `wsl:<name>` | WSL distro `<name>` |
| `ssh:<name>` | SSH host `<name>` (also when it is literally `local`) |
| anything else | SSH config alias or `user@host` |

Errors (exit 1, message on stderr prefixed `divider: `):

- `local` on Windows: `this computer has no Divider daemon on Windows yet (native Windows sessions
  come later); use a WSL distro: wsl:<name>[, …]` (or `…; install a WSL distro` when there is none).
- `wsl:<name>` off Windows: `WSL distros are only available on Windows`.
- `wsl:` / `ssh:` without a name, or a name starting with `-`: `bad host address "<text>"`.

## `divider hosts`

One line per host, in this order: `local`, WSL distros (Windows), `~/.ssh/config` aliases.

```
HOST                 KIND
local                this computer
wsl:Ubuntu           WSL distro
vps                  ssh
```

On Windows the `local` kind reads `this computer (not yet on Windows: use a WSL distro)`.
JSON when stdout is not a terminal: `[{"host":"local","kind":"local"},…]` (`kind`: `local`,
`wsl`, `ssh`).

## Optional host argument

Every command's host positional may be omitted. The command's other positionals are fixed:

| Command | Other positionals | Host present when |
|---|---|---|
| `list`, `connect`, `new` | 0 | 1 positional |
| `attach`, `detach`, `kill` | 1 (session) | 2 positionals |
| `rename` | 2 (session, name) | 3 positionals |
| `status` | 0–1 (session) | ≥ 1 positional (spec 003: one argument is a host) |

Without a host:

- inside a session (`DIVIDER_SOCKET` set by the daemon): the command uses that daemon's socket —
  the host the session runs on, whatever its kind;
- outside a session: `divider list` prints the host list as `divider hosts`; every other command
  fails with `no host given (and not inside a Divider session)`.

## Progress

When connecting to `wsl:<name>` takes longer than 1 s, the CLI prints
`divider: starting WSL distro <name>…` on stderr once.
