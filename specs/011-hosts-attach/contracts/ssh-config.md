# Contract: reading ssh config and resolving targets

Implements FR-001–FR-004. Code: `crates/divider-client/src/sshconfig.rs` (aliases) and
`crates/divider-client/src/hosts.rs` (`hosts()`, `resolve()`). Field rules: data-model.md
`SshConfigScan`, `SshTarget`.

## Which file

The user file only: `$HOME/.ssh/config` (Unix), `%USERPROFILE%\.ssh\config` (Windows). Missing →
no aliases. The system-wide file is not read.

## Lines

| Input | Result |
|---|---|
| UTF-8 BOM at the start, `\r\n` line ends | ignored |
| blank line, line starting with `#` (after leading whitespace) | skipped |
| `Keyword args…`, `Keyword=args…`, `Keyword = args…` | keyword (case-insensitive) + arguments |
| `"a b"` | one argument `a b` (quotes removed) |
| `#` outside quotes | ends the line |
| unknown keyword | ignored |

## `Host`

Each argument is a pattern. Skipped when it contains `*` or `?` or starts with `!`. Otherwise it
is an alias, added unless an alias equal to it ignoring ASCII case is already in the list.

```text
Host vps "my box" *.corp !bastion   → vps, my box
host=gpu                            → gpu
HOST VPS                            → (duplicate of vps, skipped)
```

## `Match`

Skipped. A `Match` line whose criteria include `exec` (also `!exec`) sets `match_exec`.

## `Include`

For each argument, in order:

1. Expand `${NAME}` from the environment (unset → skip this argument), `%d` → home, `%u` → local
   user name, `%%` → `%`; any other `%x` → skip this argument.
2. `~` or `~/…` → home. A relative path → `~/.ssh/<path>` (both platforms).
3. Wildcards `*` and `?` may appear in any component; each such component is matched against the
   entries of its directory (hidden entries only when the pattern starts with `.`); results sorted
   lexically per component. `[` is literal.
4. Each resulting regular file is parsed in place (its aliases join the list at this point).

Limits: include depth 16 (the top file is depth 0); a file already on the current include stack
is skipped; at most 256 files in total; files over 1 MiB skipped; unreadable or missing files
skipped silently. Includes inside `Host`/`Match` blocks are followed.

## Fixture (test, SC-001)

```text
~/.ssh/config:
  Include config.d/*  work.conf
  Host *
    ServerAliveInterval 30
  Host=vps
  Host "my box" !jump *.lan
  Match host gpu exec "true"
  Include ~/.ssh/config          # cycle
~/.ssh/config.d/10-home:  Host pi nas
~/.ssh/config.d/20-cloud: Host gpu
                            Include deep/a       # relative to ~/.ssh, not to this file
~/.ssh/deep/a:            Host deep1
~/.ssh/work.conf:         host WORK-db
                            HOST pi              # duplicate
Expected aliases: pi, nas, gpu, deep1, WORK-db, vps, my box;  match_exec = true
```

## Targets: `resolve(alias)`

Command: `<ssh_program> -G [ssh_args…] -- <alias>`, stdin null, stdout piped, stderr discarded,
timeout 3 s (process killed after), at most 4 concurrent per process. Windows: `CREATE_NO_WINDOW`.

Output: lines `key value`; read `user`, `hostname`, `port`, `proxyjump`, `proxycommand` (first
occurrence). `none` means absent. Exit status ≠ 0, timeout, no `hostname` → `None`.

Not run at all when the scan's `match_exec` is true (every alias → `None`). Cached per alias; the
cache is dropped when any `(path, size, mtime)` of the scan changes.

## Order of the full host list (`hosts()`)

`local`, then WSL distros (Windows; `wsl --list --quiet` order), then aliases. An alias equal to
`local` or starting with `wsl:` is listed with the `ssh:` form (spec 006 rule).
