# Quickstart: Protocol v2 and Session Handover

## 1. Automated (dev VPS)

```sh
. scripts/dev-env.sh
cargo test -p divider-proto -p divider-core -p divider-client
cargo test -p divider-cli --test e2e handover          # through a throwaway sshd
cargo test -p divider-cli --test local handover        # local host
cargo test -p divider-cli --test e2e -- --ignored      # long: 100 reattach cycles, 20 concurrent installs, 5 chained handovers
```

The e2e handover test installs a second build (the same binary with bytes appended, so its
sha256 and instance differ), starts sessions with build 1 — a counter, a fake agent printing
OSC 7501 reports, a helper of it, a program trapping signals — attaches a client streaming a
workload, connects with build 2 and checks: same ids and names, program pids unchanged and no
signal received, screens/status/turn/helper links equal, the attached client's screen equals a
reference emulator (no gap, no duplicate), the daemon pid now runs build 2, build 1 is no longer
reported, and a `divider` command run inside a session (build 1, old socket) still works.

## 2. By hand on a Linux/macOS host

1. Connect with build N (desktop, `divider tui --host H`, or `divider ls H`), start an agent:
   `divider run H --bg --name a -- claude`.
2. Note `divider ls H` (ids) and the agent's pid (`pgrep -f claude`).
3. Install build N+1 (new desktop/CLI) and connect with it.
4. Expect: `divider ls H` lists the same sessions; `pgrep` shows the same pid; the TUI/desktop
   that was attached keeps showing the agent; `~/.divider/log/daemon-<N+1>.log` says
   `resumed N sessions from <N>`; `ls ~/.divider/run/<N>/` has no `daemon.pid`.

## 3. Windows (owner's PC)

1. With the previous build running agents in native sessions (`divider ls local`), install the
   new build and open the desktop.
2. Expect: the old sessions are listed (marked with the old build), open, type and resize; status
   updates; new sessions start in the new build; ending an old session removes it.
3. Elevated: run the new build elevated — only elevated old sessions appear, and vice versa.

## 4. macOS (owner's Mac)

As §2 with the local host (`divider ls local`), to confirm exec-in-place on macOS.

## 5. Streams

No user-visible stream yet (spec 012 adds `paste.put`, 015 transfers). `cargo test -p divider-cli
--test e2e v2::` runs echo/source kinds against an in-process daemon, including a 64 MiB source
while a terminal echoes keys (SC-004), 1,000 open/cancel cycles (SC-005) and a dropped connection.
