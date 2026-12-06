# Contract: Host cleanup of old builds (`divider_core::prune`)

Implements FR-027, FR-028. Types: data-model.md "Host builds". Applies to every host layout:
Linux/macOS `~/.divider/`, WSL distros (their own `~/.divider/`), Windows
`%USERPROFILE%\.divider\`.

## API

```rust
/// Removes builds that are not in use and not among the two newest (contracts/host-cleanup.md).
/// `own` = the caller's instance (always kept). Skips (Ok(empty report)) when another cleanup holds
/// the lock.
pub fn prune(paths: &Paths, own: &str) -> std::io::Result<PruneReport>;
```

## Triggers

| Who | When |
|---|---|
| Daemon (fresh start) | 60 s after it starts serving, then every 24 h while it runs |
| Daemon (after `daemon --resume`, spec 009) | 60 s after the resume, then every 24 h |
| `divider update` | step 7 (cli.md), with the new build as `own` |

Runs on a blocking thread; never delays serving. Errors are logged
(`prune: removed <id> (<bytes>)`, `prune: could not remove <id>: <error>`), never fatal.

## Algorithm

1. `bin/.prune.lock`: open/create, `File::try_lock()`; held → return an empty report.
2. Delete leftover `bin/.trash-*` entries (best effort).
3. Candidates: entries of `bin/` that are directories and pass `valid_instance` (spec 009:
   `<version>-<16 hex>`). Everything else (`.tmp.*`, `.prune.lock`, user files) is ignored.
4. In use (any of):
   - `id == own`;
   - `run/<id>/daemon.pid` or `run/<id>-admin/daemon.pid` holds a live pid (spec 009 `alive`);
   - the endpoint answers within 1 s: Unix — `connect()` to `run/<id>/d.sock` succeeds;
     Windows — `\\.\pipe\divider-<SID>-<id>` or `…-<id>-admin` exists (`WaitNamedPipeW(name, 1)`
     returns or fails with `ERROR_SEM_TIMEOUT`, i.e. the pipe exists but is busy); the connection is
     closed at once without a `hello`;
   - `bin/<id>` modification time is less than 10 minutes ago (a fresh install; see the note
     below).
5. Newest two: candidates sorted by version precedence (data-model.md "Version" on the part before
   the last `-`), then modification time, newest first; the first two are kept.
6. For each other candidate not in use:
   1. Links: for `~/.local/bin/divider` and `~/.local/bin/dv` that are symlinks whose canonical
      target is inside `bin/<id>/` (directly or through `run/<x>/bin/…`), create
      `~/.local/bin/.divider.tmp.<pid>` → `bin/<newest kept>/divider` and rename it over the link.
      (Unix only; Windows has no links.)
   2. Rename `bin/<id>` → `bin/.trash-<id>-<pid>`; on failure (Windows: a file in use) record the
      failure and continue with the next candidate.
   3. Delete `bin/.trash-<id>-<pid>` recursively (failures leave it for step 2 next time), summing
      the bytes of deleted files into `bytes_freed`.
   4. Delete `run/<id>/`, `run/<id>-admin/` (only when they hold no live `daemon.pid` and the
      endpoint did not answer — already established in step 4) and `log/daemon-<id>.log`,
      `log/daemon-<id>-admin.log`.
7. Release the lock; return the report.

Note on the 10-minute rule: the bootstrap does not touch an existing build when it answers
"PRESENT" (spec 002), so the rule protects fresh installs (bootstrap, `divider update`, spec 011
daemon installs). The remaining race — a client checking presence of a build that is neither
newest-two nor in use, then cleanup deleting it before the client's proxy starts — makes that
proxy fail; the client's automatic retry (spec 011: first retry after 250 ms) re-sends the build.
Only an older client than the two newest builds can hit it.

## Guarantees

| Item | Rule |
|---|---|
| Running daemon's build | never removed (pid rule) |
| Handed-over build | kept while its endpoint is served (sessions started under it run `run/<id>/bin/divider` and hooks with the absolute `bin/<id>/divider`, spec 003/004) |
| Two newest builds | always kept (rollback of a client finds its build "PRESENT") |
| Concurrent cleanups | one at a time per home (lock) |
| Non-Divider files | never touched |
| `~/.local/bin` links | never dangle because of cleanup; non-symlinks never touched |

## Tests (temp homes)

Five builds `0.1.0` … `0.5.0` with fake binaries; a listening Unix socket for `run/0.2.0-…/d.sock`
without a pid file (handed-over case); a live pid (the test process) in `run/0.3.0-…/daemon.pid`;
`0.1.0` touched now: after `prune(own = 0.5.0)` exactly `0.1.0`, `0.2.0`, `0.3.0`, `0.4.0`,
`0.5.0` remain → then age `0.1.0` by 11 min, stop the socket: `0.1.0` and `0.2.0` removed with their
run folders and logs; `~/.local/bin/divider` pointing into `0.2.0` now points to `0.5.0`; a held
lock makes a second call return an empty report; a non-instance directory survives. Windows pipe
check: unit test of the name builder; existence check through `scripts/xwin.sh` clippy only.
