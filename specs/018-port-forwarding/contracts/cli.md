# Contract: `divider ports` and `divider forward`

Extends spec 004 `contracts/cli.md` (target host, errors, JSON when piped). Implemented in
`crates/divider-cli/src/ports.rs`. Neither command is part of the agent manual
(`divider --skill`): agents work on the host, where ports need no forwarding.

```text
divider ports [--all] [--host HOST]
divider forward [--host HOST] [--auto] [PORT[:LOCAL]]...
```

## Target host

`--host HOST`: `local`, `wsl:<distro>`, an SSH host (spec 006). Without it, inside a Divider
session the CLI uses that session's daemon (`DIVIDER_SOCKET`); outside one: exit 1 `no host
given (and not inside a Divider session)` (spec 004 rule). Missing `ports` capability → exit 1
`<host> runs an older Divider that cannot list or forward ports` (code name `ports_unsupported`
in the JSON error object).

## `divider ports`

Lists ports from `ports.list` (`--all` → every listener).

Human (stdout is a terminal), sorted by port; `—` for empty cells; columns sized to content:

```text
PORT   SESSION           PROCESS         ADDRESS         URL / NOTE
3000   web (id 4)        node 41233      ::1             http://localhost:3000/
5173   claude-2 (id 7)   —               —               http://localhost:5173/ · announced, not listening yet
8000   tests (id 9)      python3 4120    0.0.0.0         starting (not automatic for 2 s)
5432   —                 —               127.0.0.1       another user · not automatic      (--all)
6006   —                 node 3311       127.0.0.1       outside Divider sessions          (--all)
41877  tests (id 9)      node 5120       127.0.0.1       ephemeral port · not automatic
```

NOTE texts: `announced, not listening yet`, `starting (not automatic for 2 s)` (`new`),
`ephemeral port · not automatic`, `outside Divider sessions`, `another user · not automatic`
(`foreign`). Relayed sessions show their name and local id as in `divider list`. No ports →
`no ports on <host>` (or `no session ports on <host>; --all shows every listener`), exit 0.

JSON (stdout not a terminal): the `PortInfo` array as returned (data-model), exit 0.

Errors: `PORT_SCAN_FAILED` → exit 1 `ports on <host> cannot be listed: <reason>`.

## `divider forward`

Forwards ports from HOST to this computer in the foreground until Ctrl+C.

- `PORT` (1–65535): same local port or next free (research R8); `PORT:LOCAL`: exactly LOCAL.
- `--auto`: also forwards eligible ports as they appear and removes them when they close (the
  `Forwarder` policy and cap; ports already open at start are forwarded and printed with `+` too,
  since the CLI prints every forward, not only notified ones).
- Neither PORT nor `--auto` → exit 2 `give ports to forward or --auto`.
- `--host local` (or no host while inside a session of this computer's daemon) → exit 2 `ports on
  this computer need no forwarding`.
- A manual port that nothing listens on yet is still forwarded (connections are refused until
  something listens).

Output (stdout, human lines, also when piped; flushed per line):

```text
forwarding localhost:5173 → vps:5173
forwarding localhost:8081 → vps:8080 (8080 is in use on this computer)
forwarding new ports from vps automatically (Ctrl+C to stop)       (--auto)
+ localhost:3000 → vps:3000  node in web (id 4)                     (--auto, a port appeared)
- vps:3000 closed                                                   (--auto, it went away)
paused: 20 ports are forwarded automatically                        (--auto, cap)
port 6006 on vps: reachable directly (WSL)                          (wsl host, direct)
```

stderr status lines (spec 004 `[divider]` prefix): `[divider] reconnecting to vps…`,
`[divider] reconnected`.

Exit codes (existing only): 0 after Ctrl+C or when the connection is closed by `divider` itself;
1 connection failure at start, `ports_unsupported`, `local_port_unavailable` (81:
`local port 9000 is not available: <os reason>`), daemon errors; 2 usage. The reconnect loop never
gives up while running (spec 002 client); Ctrl+C always ends it.

## Help text (excerpt)

```text
divider ports    List TCP ports listening on HOST and the session that opened each.
divider forward  Forward ports from HOST to this computer (localhost only) until Ctrl+C.
                 PORT uses the same local port when free, else the next one; PORT:LOCAL picks it.
                 --auto forwards ports Divider sessions open, as the desktop app does.
```

## Tests

`assert_cmd` against the throwaway sshd and a local daemon: table and JSON for session ports,
`--all` reasons, `no ports`, forward round trip with `curl`-equivalent client, mapping line when
the local port is taken, `PORT:LOCAL` busy → exit 1 with the message, `--auto` lines on a port
appearing and closing, usage errors (no ports, `--host local`), Ctrl+C → exit 0, older daemon
(capability masked in testkit) → exit 1 text.
