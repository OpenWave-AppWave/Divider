# Contract: WSL keeper

## Started by the Windows client

```
wsl.exe --distribution <name> --cd ~ --exec sh -c 'exec "$HOME/.divider/bin/<install id>/divider" keep'
```

- Creation flags `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`; when
  that fails (the parent's job forbids breakaway), again without `CREATE_BREAKAWAY_FROM_JOB`.
- stdin/stdout/stderr: null. Not waited for, not killed by the client.
- When: after every successful connect to the distro and after every session the client creates
  there. Starting it while one runs is harmless (the new one exits at once).

## `divider keep [--grace <seconds>]` (hidden, host side, Unix)

1. Takes `~/.divider/run/<instance>/keeper.lock` with `flock`; if another process holds it, exits 0.
2. Connects to `~/.divider/run/<instance>/d.sock` (spec 002 protocol, `hello`, `session.list`).
3. Every 2 s: a poll that returns at least one session with state `running` resets the idle timer;
   a poll that fails or returns none adds to it.
4. Exits 0 once the idle timer reaches the grace period (default 30 s).

Effect: the distro stays awake while it has running sessions plus up to 30 s; then the `wsl.exe`
ends and WSL's own idle shutdown applies. `.wslconfig` is never read or written.
