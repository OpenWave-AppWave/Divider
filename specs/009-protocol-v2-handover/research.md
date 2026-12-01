# Research: Protocol v2 and Session Handover

Inputs: docs/research-m2.md (protocol gaps, risk #1 version hiding, risk #2 shared stream, stream
design), docs/decisions.md round 9 item 7 and ADR-003 (fd handover foreseen), specs 002/003/004/
006/007 contracts. The owner is reachable only through the integrator: decisions below are taken
conservatively and repeated in "Decisions taken during implementation".

## R1 — How the sessions move: exec in place, not a second process

**Decision**: The old daemon process re-executes itself as the new build (`execve` of
`~/.divider/bin/<new>/divider daemon --resume <fd>`). PTY masters, listening sockets and instance
locks pass by inheritance (their close-on-exec flag cleared just before the exec); the rest of the
state (metadata, terminal snapshot, resume ring, status, agent bookkeeping, helper links) passes
in an anonymous memory file (Linux `memfd_create`; macOS: a file in the run directory unlinked
right after it is opened). No process of the old build remains: the same pid now runs the new
build (`/proc/<pid>/exe` points at it), the old build's pid file is removed and its instance is no
longer reported as running.

**Rationale**:
- Unix has no way to adopt another process's children. With `SCM_RIGHTS` to a separate new
  daemon (the mechanism ADR-003 sketched), the programs would be re-parented to init or the user
  manager when the old daemon exits: their exit statuses would be lost (`divider run` returns the
  program's code, `session.exited` carries it, spec 004), and the new daemon could only poll for
  exits. Exec keeps the parent, so `waitpid`, exit codes and zombie ownership stay exact
  (FR-003).
- Failure atomicity (FR-009): before the exec, the old daemon runs the new build once as a child
  (`divider daemon --check-handover <fd>`) that parses the whole state and rebuilds every
  terminal; only if it exits 0 does the old daemon exec. If anything fails before the exec, or
  the exec itself fails, the old daemon thaws its sessions and keeps serving.
- No extra connection protocol between daemons, no fd passing code on the wire.

**Alternatives considered**: `SCM_RIGHTS` to a separately started daemon (exit statuses lost,
non-child exit detection via pidfd/kqueue, more code); a per-session shim process that owns the
program (one more process per session, a different process tree, programs of existing sessions
would not have one); keeping the old daemon alive as a reaper (contradicts "no old daemon
remains").

## R2 — Who triggers the handover

**Decision**: The new build's `divider proxy` — the one place every client path (SSH bootstrap,
local `sh -s`, WSL) goes through before a daemon is needed. Under a per-user start lock
(`~/.divider/run/start.lock`, `flock`), when its own endpoint does not answer, it looks at the
other running instances (`other_daemons`), and for the first one that announces the `handover`
capability and is not newer, sends `daemon.handover {exe, instance}`. On success it waits for its
own endpoint (now served by the exec'd daemon); otherwise it starts its own daemon as before
(which then shows the old daemon's sessions, R7).

**Rationale**: one entry point, no daemon-to-daemon race: the start lock serialises concurrent
first connects (spec 002's 20-parallel test) with handovers; a freshly started daemon never has
to merge sessions (no id clashes, FR-002 "same ids").

## R3 — Which builds hand over to which

**Decision**: target version (semantic, from the instance name `<version>-<sha16>`) ≥ source
version. Equal versions hand over (dev and owner test artifacts are all `0.0.1`). A newer running
daemon is never downgraded; the older client's daemon starts beside it and shows it (R7) when
their protocols are compatible.

**Rationale**: no ping-pong — after a handover the old instance's endpoint and lock are held by
the new daemon (R5), so clients of the old build reach the new daemon instead of triggering a
reverse handover.

## R4 — Freezing a session without losing a byte

**Decision**: per session owner thread:
1. The PTY reader becomes stoppable: on Unix it `poll`s the master and a per-session wake pipe;
   on freeze it stops without reading and hands its reader back through the owner's channel, so
   every chunk already read is processed before the freeze completes (channel FIFO). Unread
   output stays in the kernel's PTY buffer; a program that fills it blocks on write for the
   handover's duration (flow control, FR-005) and continues afterwards.
2. A paste whose Enter is pending (≤100 ms) completes; queued `send`s and pending `wait`s are
   answered `HANDOVER` (code 10); the input writer is flushed (bounded, 1 s).
3. The child waiter no longer reaps: it waits with `waitid(…, WEXITED | WNOWAIT)` and tells the
   owner, which reaps with `waitpid`. A program that exits after the state was taken stays a
   zombie for the new build to reap — its status is never lost.
4. The state is taken: `vt_snapshot` of the emulator (screen, 10,000+ lines of history, modes,
   unfinished input — the spec 002 snapshot), the ring bytes with their start position, the probe
   scanner, the status tracker, agent bookkeeping, helper links, exit/EOF flags, pid.
5. Frozen, the owner waits for `Thaw` (restart the reader, continue) or `Release` (drop its
   subscribers and park until the exec).

**Rationale**: the resume ring moves byte-exact, so a client resuming from any retained position
replays exactly (FR-004); the terminal restored from its own snapshot equals the original (the
snapshot is the format spec 002 already verifies against a reference emulator).

## R5 — Old endpoints keep working

**Decision**: the new daemon inherits the old build's listening socket and instance lock and
keeps serving and holding them (and those it inherited itself, for chains). The old run
directory keeps its socket; its `daemon.pid` is removed and its `sessions` count set to 0.

**Rationale**: sessions carry `DIVIDER_SOCKET` and a `PATH` entry pointing at the old build;
`divider` commands and status hooks inside them, the TUI on the server and old clients all reach
the new daemon (FR-007). Holding the lock stops an old proxy from starting a second, empty daemon
of the old build that would steal the socket path.

## R6 — Clients across the switch

**Decision**: `hello` returns a `lineage` (random id created when a daemon starts fresh, carried
through handovers). The client keeps its attachments across a reconnect when the lineage is
equal, else falls back to the spec 002 rule (same pid and instance). Attached clients see the old
connection close at the exec and resume through their normal reconnect (replay from `last_seq`).
`send_text` and `wait_session` retry once reconnected when answered `HANDOVER`.

**Rationale**: no new client state machine; the exactness of resume is spec 002's, already tested
100 cycles over SSH.

## R7 — Windows and daemons that cannot hand over: the daemon relays them

**Decision**: every daemon (all platforms) connects as a client to the other running daemons of
the same user and elevation level that it can talk to (protocol negotiation, R9) and shows their
own sessions (not those they relay) through its protocol: ids allocated from its own counter,
`SessionInfo.instance` set to the other build; session requests, attach/input/ack/resize/focus/
detach, channel notifications and status are forwarded and rewritten. New sessions always start
locally. Discovery at start and every 5 s; a lost connection removes its sessions.

**Rationale**: one SSH stream per host (ADR-002) means the client cannot open a second connection
to another instance without another login; a daemon-side relay serves the desktop, the TUI and
the CLI at once and works for pre-009 (protocol 1) daemons too — the owner's VPS runs those today.
Credit is end to end (acks are forwarded), so the relay buffers nothing.

**Alternatives**: client-side second connection (second SSH login, 2FA prompt); proxy-level
multiplexing (the proxy is stateless by design).

## R8 — Streams

**Decision**: four frame kinds (8 StreamOpen, 9 StreamData, 10 StreamCredit, 11 StreamClose),
opener-chosen ids (client < 2^31, daemon ≥ 2^31), the opener grants its receive window in Open,
the acceptor accepts by granting its window in a first Credit or refuses with Close(REFUSED).
Windows 256 KiB–1 MiB; data ≤ 64 KiB per frame; each direction ends with Close(END); CANCEL and
ERROR abort both directions. New lowest priority `Bulk` for Data and END; Open, Credit and aborts
go at Control. Frames for unknown or closed ids are ignored (an abort may overtake data).

**Rationale**: docs/research-m2.md Q2 "Transfers"; per-stream credit bounds what one stream puts
in the SSH window, Bulk keeps terminals first (risk #2). Half-close lets an upload end its data
and still receive a result (spec 015; spec 012's `paste.put` is a subset of that upload).

## R9 — Negotiation

**Decision**: `PROTOCOL_VERSION = 2`, `MIN_PROTOCOL = 1`. `hello` carries the client's
`capabilities`; the daemon answers the negotiated `protocol` (min of both, refusing only below 1)
and its own `capabilities`; both use the intersection. A client meeting a protocol-1 daemon
(answer `PROTOCOL_MISMATCH`) repeats `hello` with protocol 1 and no capabilities. Protocol-1
connections never receive frames or notifications protocol 1 does not define; added result fields
are ignored by their decoders (serde ignores unknown fields). Capabilities in 009: `streams`,
`handover`, `instances`.

## R10 — No new dependencies

`libc` (already a Unix dependency of divider-core) covers `memfd_create`, `poll`, `pipe`,
`waitid`, `fcntl`, `execv`, `ioctl(TIOCSWINSZ)`, `tcgetpgrp`. The adopted PTY master implements
portable-pty's public `MasterPty` trait. State encoding uses serde_json for metadata plus raw byte
sections. The lineage id is derived with `sha2` (already a dependency) from time, pid and
instance.

## Decisions taken during implementation

(Owner reachable only through the integrator; recorded as they were taken.)

1. Exec in place instead of `SCM_RIGHTS` (R1) — keeps exit statuses and parentage; the brief's
   "old daemon exits" is met as "no process of the old build remains" (same pid, new image).
2. Handover trigger in the proxy under a start lock (R2); a daemon never merges sessions.
3. Version rule "not older", equal versions allowed (R3).
4. Pre-009 daemons on Unix are relayed like Windows ones (R7), never moved.
5. Relayed daemons are left running when their sessions end (they never stop themselves today);
   risk noted in plan.md.
6. No production stream kinds in 009; test kinds only (`testkit` feature).
7. macOS memory file: `shm_open` with a random name, unlinked at once (not a file in the run
   directory) — nothing touches the disk, as spec 010's key vault requires; both platforms
   write/read it through `ftruncate` + `mmap`.
8. The handover state header is serde JSON with `#[serde(default)]`-friendly fields, and
   `Header::fds()` is the single list of inherited descriptors (CLOEXEC cleared before the exec,
   set again on resume) — the hook point spec 010 extends.
9. A second build in tests is the same binary with bytes appended (a different sha256 → another
   instance, same version 0.0.1); no compile-time version override was needed because the
   version rule allows equal versions.
10. Stream kinds in this spec are registered only through `Daemon::register_stream_kind`
    (`testkit` feature). The client↔daemon stream tests, the two-daemon relay test, the relay of
    a real protocol-1 daemon (the pre-009 artifact, `DIVIDER_V1_BIN`, ignored test) and the
    in-process freeze/thaw/restore test live in `crates/divider-cli/tests/v2/mod.rs`.
11. The flaky `concurrent_installers_agree` was a test race: two parallel tests shared one fake
    bundle directory and one deleted it while the other installed; each now has its own.
