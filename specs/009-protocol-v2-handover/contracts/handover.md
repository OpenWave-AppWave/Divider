# Contract: Session handover (Linux, macOS; capability `handover`)

Actors: **A** = running daemon of build `a` (holds sessions); **P** = `divider proxy` of build `b`
started by a client of build `b`; **B** = build `b` running in A's process after the exec.

## Sequence

1. **P** takes `~/.divider/run/start.lock` (`flock`, exclusive, waits up to 30 s). Everything up to
   step 7 runs under it.
2. **P** connects to its own endpoint `run/b/d.sock`. Success → release the lock, bridge (no
   handover).
3. **P** lists other running instances (`other_daemons`: run directories with a live
   `daemon.pid`), and for each, sorted by name: connect (5 s timeout), `hello {protocol: 2,
   capabilities: ["handover"]}`. Candidates: result capabilities contain `handover` and
   `version(b) ≥ version(a)` (semantic version of the part before the last `-`). The first
   candidate is asked; others are left alone.
4. **P** → **A**: `daemon.handover {exe: <absolute path of P's binary>, instance: "b"}`.
5. **A** validates (else `HANDOVER_REFUSED`):
   - `instance` is not A's own and matches `<version>-<hex16>` (an installed build);
   - `exe` canonicalises to `~/.divider/bin/<instance>/divider`, a regular executable file of
     this user;
   - `version(instance) ≥ version(a)`;
   - no handover is in progress.
6. **A** prepares (all-or-nothing):
   1. stops accepting connections (pending ones wait in the listen backlog) and stops processing
      frames on every connection;
   2. freezes every session (R4 in research.md), including sessions being ended (they are killed
      now) — 5 s limit;
   3. writes the state (data-model.md "Handover state") into an anonymous memory file;
   4. runs `exe daemon --check-handover <fd>` with the memory file inherited and waits (10 s);
      exit status 0 is required.
   On any failure: thaw sessions, resume connections and accepting, answer `HANDOVER_REFUSED`.
7. **A** commits:
   1. answers `{}` to P;
   2. closes every connection after its queued frames are written (1 s limit) — attached clients
      reconnect (step 9);
   3. writes `0` to `run/a/sessions`, removes `run/a/daemon.pid`;
   4. clears close-on-exec on: PTY masters, its listening sockets (own and inherited), its locks
      (own and inherited), the memory file;
   5. `execv(exe, ["divider", "daemon", "--resume", "<fd>"])`.
   If the exec fails: restore the flags and pid file, thaw, resume accepting, log.
8. **B** (same pid) on `daemon --resume <fd>`:
   1. points stderr at `log/daemon-b.log`; reads and closes the memory file; sets close-on-exec
      on every inherited fd again;
   2. takes `run/b/daemon.lock` (retries for 5 s; if another daemon of b holds it, B serves only
      the inherited endpoints and logs it);
   3. writes `run/b/daemon.pid` and `run/b/sessions`;
   4. restores every session (owner, reader, writer, waiter threads; helper links), keeps
      allocating ids above `next_session`, keeps `lineage`;
   5. binds `run/b/d.sock` and serves it plus every inherited listener.
9. **P** waits for `run/b/d.sock` (10 s), releases the start lock, bridges. If step 4 failed or
   the connection closed without an answer, P starts daemon `b` as in spec 002 (B then relays A,
   instances.md).

Clients attached to A reconnect (their own reconnect loop): clients of build `a` reach B through
the inherited endpoint `run/a/d.sock`, clients of build `b` through `run/b/d.sock`. `hello`
returns the same `lineage`, so they re-attach every channel with `last_seq` (replay from the
moved ring) and re-subscribe status.

## Guarantees

| Item | Rule |
|---|---|
| Program pids, parent, process group | unchanged; no signal sent |
| Exit status | kept: reaped by A before the freeze, or by B afterwards (`WNOWAIT` waiter) |
| Output | no byte lost or duplicated (PTY buffer holds unread output; ring moves whole) |
| Ids | same; next id continues |
| Endpoints | every inherited endpoint keeps accepting; its lock stays held |
| Pending `send` queued / `wait` | answered `HANDOVER` (10); client library retries once reconnected |
| Paste with pending Enter | completed before the freeze |
| Input queued for a program | written before the freeze (1 s limit; logged if the program does not read) |

## `divider daemon --check-handover <fd>`

Reads the state from `fd`, checks the format version, decodes every session and restores its
terminal from the snapshot, checks that every listed fd is open. Exits 0, or 1 with the reason on
stderr. Opens no endpoint, takes no lock, starts no thread that outlives it.

## Windows

No handover (ConPTY handles cannot move between processes); the daemon does not announce
`handover`. instances.md covers Windows.
