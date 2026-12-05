# Contract: CLI changes (`divider` / `dv`)

Extends spec 004 `contracts/cli.md` and spec 006 `contracts/hosts.md`. `divider hosts`:
contracts/hosts.md.

## `--on HOST`

```text
divider run [--on HOST] [--bg] [--name NAME] [--cwd DIR] [--timeout SECS] [--task TEXT]
            [--outlive-parent] [--no-report] [--no-hooks] [--host HOST] [--] [COMMAND]...
divider new [--on HOST] [--outlive-parent] [--host HOST] [HOST]
```

- HOST is a host address as seen by the **serving daemon** (`local`, `wsl:<distro>`, an alias of
  that machine's ssh config, `user@host`). The serving daemon is the session's own daemon inside a
  session (`DIVIDER_SOCKET`), or the daemon of `--host H`. Without either: exit 1
  `--on needs a Divider daemon: run inside a Divider session or add --host HOST`.
- `--on` sends `session.create {on}` (contracts/rpc.md); the CLI never dials HOST itself.
- Without `--cwd`, no directory is sent: the program starts in HOST's default directory (home).
- Inside a session, the new session is a helper of `$DIVIDER_SESSION` (spec 004 rules: ends with
  the parent unless `--outlive-parent`; `--no-report`).
- `--key` (spec 010) with `--on`: exit 2 `keys cannot be given to a session on another host; start
  it there directly: divider run --host HOST --key …` before anything is sent.
- Foreground: output streams through the serving daemon; on `session.detached {reason: "link"}` the
  CLI reattaches every 5 s (exact resume) until the session exits or `--timeout`; prints once
  `[divider] HOST unreachable; still running there`.
- `--bg` human output: `NAME (id ID) on HOST`; JSON adds `"remote": {"host": …, "id": …}`.
- Older serving daemon (no `hosts`): exit 1 `the Divider daemon on <host> is older than this
  client and cannot start sessions on other hosts`.

## `wait`

On `HOST_UNREACHABLE` for a cross-host helper: retry every 5 s until the wait's own timeout (then
124 as usual); stderr once `[divider] HOST unreachable; still waiting`. `--children` includes
cross-host helpers; an unreachable one counts as not finished.

## `list`

A cross-host helper's NAME: `└ NAME · on HOST` (spec 004 indentation), `· on HOST (unreachable)`
while the link is down. A session started from another host (on that host's own listing): NAME
suffixed `· from ORIGIN` (e.g. `build · from vps/7 claude`). JSON: `SessionInfo` with `remote` /
`origin`.

## `read`, `send`, `keys`, `interrupt`, `rename`, `kill`

Unchanged; addresses of cross-host helpers are local ids/names on the serving daemon. On
`HOST_UNREACHABLE`: exit 12.

## Exit codes (added)

| exit | name | when |
|---|---|---|
| 12 | `unreachable` | `run --on`/`new --on` could not reach HOST (stderr: `divider: cannot reach HOST: <state>: <message>` then `fix (run on <serving host>): <command>`); `read`/`send`/`keys`/`kill` on an unreachable cross-host helper |

## Agent manual (`divider --skill`, crates/divider-proto/src/skill.md) — added paragraph

```text
Other machines: `divider hosts` lists host names. `divider run --on HOST …` starts the program on
HOST as your helper (same flags, same reports, address on your host). Your machine's ssh keys are
used; nobody is asked for a password, so a host that needs one fails with exit 12 and a fix to show
your user. Helpers on other hosts get no vault keys. Without --cwd they start in HOST's home.
```

The manual stays under 8 KB (spec 004 SC-006 test).
