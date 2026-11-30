# Phase 0 research (pre-plan, 2026-11-30)

Source: scout research before /speckit-plan. Owner answers: docs/decisions.md (round 4).


## Summary
Every part of the plan has working precedent: a detached daemon, a dumb `proxy --stdio`, a single `ssh` process, and a server-side libghostty-vt screen. On this aarch64 VPS, `~/.local/bin/herdr` is a static aarch64-musl ELF with libghostty-vt linked in. Its binary contains `"environment":"musl"` and the libghostty ABI JSON. So a static musl daemon with Zig-built libghostty is buildable. I didn't build it myself.

Two changes to ADR-002:
- **No `systemd-run --user` by default.** Without linger, the user manager stops about 10 s after the last session ends, so a daemon under it dies with it.
- **Don't put the socket in `$XDG_RUNTIME_DIR`.** logind removes that directory at logout unless linger is on.

## Findings

**Q1 – Prior art**
- **VS Code Server**: the client pipes a bash script into `ssh`. The script detects the platform with `uname -s` / `uname -m` and fetches a static musl CLI (`cli-alpine-<arch>`). It serializes installs with `flock` (`remote.SSH.useFlock`). Versions are pinned by commit: `~/.vscode-server/cli/servers/Stable-<commit>/`. It checks `pid.txt` to find a running server. If the remote can't download, the script prints a marker (`…:trigger_server_download`), the client downloads locally and streams the file over the same connection (`didLocalDownload`). The CLI is started with `&`, `</dev/null` and `--parent-process-id $$`; there is no setsid. The server runs with `--enable-remote-auto-shutdown`. https://github.com/microsoft/vscode/issues/231537
- **Zed `remote_server`**: detects `uname -sm` plus os-release. It uploads with sftp, falling back to `scp -C`, unless the setting `upload_binary_over_ssh` is off and the remote downloads itself. `proxy --identifier X [--reconnect]` bridges stdio to three unix sockets in `remote_server_state_dir/<id>`. If the server isn't running it spawns `run` with null stdio (no setsid on unix; `DETACHED_PROCESS|CREATE_BREAKAWAY_FROM_JOB` on Windows) and polls up to 10 s for the sockets. Without `--reconnect` it kills the existing server. Framing is a u32 LE length plus a protobuf `Envelope`. Reconnect uses Ack / `FlushBufferedMessages` resend. Heartbeat: 5 s interval, 5 s timeout, 5 misses. On Windows there's no ControlMaster; Zed caches the password and replays it to each extra `ssh`.
  - https://github.com/zed-industries/zed/blob/main/crates/remote/src/protocol.rs
  - https://github.com/zed-industries/zed/blob/main/crates/remote_server/src/server.rs
  - https://github.com/zed-industries/zed/blob/main/crates/remote/src/remote_client.rs
  - https://github.com/zed-industries/zed/blob/main/crates/remote/src/transport/ssh.rs
- **herdr**:
  - Install: copies the local binary when platforms match, otherwise downloads the matching release, into `~/.local/bin/herdr`. Install or replace happens only interactively and needs confirmation.
  - Lifecycle: the server ignores SIGHUP. Client and server versions are negotiated by capability flags (`surface_interest`, `health_check`). Live handoff (fd passing) is opt-in.
  - Attach: sends "current rendered terminal state, then live ANSI frames"; non-selected machines send status only.
  - Connection: ControlMaster on Linux/macOS, not Windows; adds fallback keepalives and app-level health probes.
  - https://herdr.dev/docs/persistence-remote
  - https://herdr.dev/docs/connecting-machines
  - https://herdr.dev/docs/session-state
- **distant**: `distant launch ssh://…` runs `distant server listen --daemon` and sends a port and key back over ssh. The client then uses direct TCP with msgpack and XChaCha20. https://distant.dev/reference/cli/commands/launch/
- **Eternal Terminal**: BackedWriter keeps a ring of sent bytes plus a sequence number. On reconnect each side sends its last received seq and the other replays the difference. If the data has fallen out of the ring, the session fails. https://eternalterminal.dev/howitworks/
- **mosh**: syncs screen state over UDP (SSP) with no scrollback.
- **tmux / zellij**: the server owns a grid and redraws from it on attach.
- **dtach / abduco**: keep no screen state; they rely on a redraw (SIGWINCH / Ctrl-L). [general knowledge]

**Q2 – Keeping the daemon alive**
- When `KillUserProcesses=yes`, logind kills the session scope's cgroup at logout. setsid and nohup don't leave the cgroup, so they don't help. Upstream compiles the default as "yes"; most distros ship "no". This VPS has it commented out (default) and lingers only for `root`.
- `systemd-run --user` only escapes the session if linger is enabled. https://man7.org/linux/man-pages/man5/logind.conf.5.html
- **Recommended default:**
  1. `divider daemon` does a double fork plus `setsid`, ignores SIGHUP, sends stdio to `/dev/null`, writes logs to a file and runs `chdir ~`.
  2. It takes a `flock` on `~/.divider/run/daemon.lock`, then binds `~/.divider/run/d.sock` with mode 0700. Stay under the 108-byte `sun_path` limit.
  3. If `loginctl show-user -p Linger` reports yes, launch instead with `systemd-run --user --unit=dividerd --collect`.
  4. If `KillUserProcesses=yes` and linger is off, show a clear warning with the fix (`loginctl enable-linger`). That may need polkit or root [unverified for SSH sessions].
- Avoid `/tmp` for the socket because tmpfiles cleanup can remove it.

**Q3 – Reattach without gaps or duplicates (spike design)**
- One task per session owns the PTY reader, the libghostty `Terminal`, a `u64 seq` counting bytes read, and a raw-byte ring (e.g. 2–4 MiB).
- `attach(session, size, last_seq?)`:
  - If `last_seq` is still in the ring, send exactly the bytes from `last_seq` onward (ET-style).
  - Otherwise, inside the same task loop (so it's atomic with feeding), resize, take a formatter snapshot (`FORMAT_VT` with `EXTRAS_ALL`) tagged with `seq=S`, then stream from S.
- The client's emulator applies the snapshot and then the deltas, so nothing is missing or repeated.
- Caveat: `ghostty_formatter_terminal_new` formats only the **active screen**. Primary scrollback while the alternate screen is active, and whether scrollback is included at all, must be test cases. https://lib.ghostty.org/vt/group__formatter.html

**Q4 – Framing over ssh stdio**
- Use length-prefixed binary frames, not NDJSON: no base64 overhead (+33%), binary-safe, and a frame cap.
- Header: `u32 len | u8 kind | u32 channel | payload`. Kinds:
  - JSON-RPC 2.0 control
  - PTY output (`u64 seq` + bytes)
  - input
  - ack / credit
  - ping
- Chunk output at ≤64 KiB and drain a priority queue in this order: control/ping, then input, then visible output, then background output. This limits head-of-line blocking on the single stream.
- Backpressure: the PTY reader never waits on a client; it always feeds the emulator and the ring. Each subscriber has a credit window (e.g. 512 KiB unacked). When it runs out, mark the subscriber *lagged*; on drain, catch up from the ring or send a fresh snapshot (mosh-like coalescing).
- Keepalive: use both layers.
  - `-o ServerAliveInterval=15 -o ServerAliveCountMax=3` kills a dead TCP connection in about 45 s.
  - An app-level ping (Zed's 5 s / 5 s / 5) catches a stuck proxy and post-sleep zombies quickly.
- The proxy exits on stdin EOF.

**Q5 – Static musl build and upload**
- **Toolchain**: use cargo-zigbuild 0.24.1 with Zig ≥0.15.2. Ghostty's `build.zig.zon` sets `minimum_zig_version = "0.15.2"`. https://github.com/rust-cross/cargo-zigbuild
- `cross` is a poor fit on an aarch64 host because there are no official aarch64 images (cross-rs#975).
- A native `aarch64-unknown-linux-musl` build works for pure Rust, but x86_64 needs Zig or a cross gcc anyway.
- **libghostty-vt-sys 0.2.2 build script**:
  - links statically by default
  - runs `zig build -Dtarget=x86_64-linux-musl` or `aarch64-linux-musl` when cross-compiling
  - **`git clone`s Ghostty at build time** (pinned commit `a887df4…`), so offline or reproducible builds need `GHOSTTY_SOURCE_DIR` plus `GHOSTTY_ZIG_SYSTEM_DIR`
  - https://docs.rs/crate/libghostty-vt-sys/latest/source/build.rs
- The VPS currently has **no Zig, no musl targets, no zigbuild and no xwin**.
- Possible musl-malloc slowness; measure before adding mimalloc [unverified].
- **Upload**: one connection, no ControlMaster, so no scp. Run `ssh -T host sh -s` with a bootstrap script on stdin:
  1. Script prints `uname -m` and the installed version/sha256.
  2. Client streams raw bytes with a known length into `bin/.tmp.$$`.
  3. Script runs `sha256sum` (falling back to `shasum -a 256`), `chmod +x`, then `mv -f` into the content-addressed `~/.divider/bin/<ver>-<sha>/` (atomic rename; identical content makes races harmless).
  4. Script `exec`s `divider proxy --stdio`.
- That keeps one auth prompt, the same pattern as VS Code's local-download path. Two daemons starting at once are prevented by the daemon's own flock; the loser exits and the proxy connects to the winner.

**Q6 – Windows client**
- Spawn `ssh.exe` with `tokio::process` (piped stdio, `kill_on_drop`, `CREATE_NO_WINDOW`).
- Auth: `SSH_ASKPASS=<divider.exe>` plus `SSH_ASKPASS_REQUIRE=force`, with the IPC address passed in an environment variable. This is exactly Zed's design. AF_UNIX works on Windows, or use `interprocess` named pipes. Win11's OpenSSH 8.6 ignores askpass without `SSH_ASKPASS_REQUIRE`. https://github.com/PowerShell/Win32-OpenSSH/issues/2115
- Host-key and 2FA prompts also come through askpass; classify them by prompt text. Keep a ConPTY path (`portable-pty` 0.9) as a fallback for odd prompts.
- Host list: parse `Host` entries yourself and follow `Include`, or use `ssh2-config` 0.9.0. Get resolved values from `ssh -G`.
- Disconnect = child exits, or stdout EOF, or the app ping times out.

## Risks / blockers, ranked
1. Snapshot fidelity: active-screen-only formatting, scrollback, and modes.
2. A Zig/libghostty build failure for x86_64-musl from aarch64 (herdr shows aarch64 works).
3. Hosts with `KillUserProcesses=yes` and no linger, where the daemon is killed at logout.
4. Binary-safety and throughput of Win32-OpenSSH piped stdio [unverified]; spike with a sha256 round-trip.
5. Head-of-line blocking on one TCP stream when many panes stream at once.
6. libghostty's build fetches from git and needs network.

## Open questions for the owner
1. Should the spike daemon embed libghostty now, or start pure Rust (ring and seq only) and add the snapshot behind a gate?
2. Is it OK for bootstrap to show a prompt about, or run, `loginctl enable-linger` on hosts that kill user processes?
3. Install path and version policy: `~/.divider/bin/<ver>-<sha>`, with the client always bringing its exact version (VS Code), or capability negotiation where the newest compatible version wins (herdr)?
4. Should passwords or 2FA be cached to reuse for reconnects (Zed's PasswordProxy), or always prompt again?
5. Scrollback depth to restore on attach (screen only vs N lines)? It drives snapshot size and the spike's pass criteria.
6. Will any remote hosts be macOS (or Windows) in M0, or Linux only?
## Owner answers (round 4)

1. Terminal engine in the daemon now: screen snapshot on reattach (needs Zig on the VPS).
2. Hosts with `KillUserProcesses=yes`: bootstrap detects and asks before `loginctl enable-linger`.
3. Versions: client always brings its exact version, `~/.divider/bin/<ver>-<sha>`.
4. Password/2FA: keys + ssh-agent first; password in memory only while the client runs.
5. Reattach history: screen + 10,000 lines.
6. Hosts in M0: Linux (x86_64, aarch64) and macOS.

# Phase 0 results (/speckit-plan, 2026-11-30)

Format per item: Decision / Rationale / Alternatives considered.

## R1 — Screen snapshot fidelity with `ghostty-vt` 0.9 (risk #1, resolved)

- **Decision**: the snapshot is VT bytes built in `divider-core::vt::vt_snapshot`:
  `RIS` + `CSI 3 J`; if the alternate screen is active, the primary screen is formatted from an
  independent copy (`snapshot::encode` → `Decoder::decode` → `CAN` + the matching leave sequence
  `?1049l`/`?1047l`/`?47l`), followed by `CSI r` + cursor and the enter sequence; then the active
  screen; each screen preceded by `CUP(saved cursor)` + `DECSC`; then OSC 2 title; then
  `Terminal::continuation()` (unfinished parser input). Formatting uses `Format::Vt`, `unwrap`,
  every extra, and a selection covering the whole screen including history.
- **Rationale** (measured, `crates/divider-core/src/vt/tests.rs`): without a selection the formatter
  covers only the visible rows (no history); it does not carry the title or the DECSC saved cursor
  (a later `?1049l`/`ESC 8` jumped to the wrong place); it emits the scrolling region after the
  content, and the region is shared by both screens, so the primary part leaked its region into the
  alternate part. With those fixes, 900 random cut points over three workload shapes (log with
  wide chars and wrapping, full-screen frames with scroll regions and sync output, mixed with titles,
  hyperlinks, modes and unclosed alternate screens), with the server fed in 4 KiB chunks that split
  sequences and UTF-8, give identical state right after the snapshot and after the rest of the
  stream: active screen, cursor, saved cursor, pending wrap, visibility, title, 16 modes, VT-formatted
  content with history, and the primary screen when the alternate one is active.
- **Alternatives**: libghostty binary snapshots (`snapshot::encode`) are exact but only another
  ghostty can read them; the shared contract with spec 001 asks for VT bytes and the CLI writes to
  any local terminal. Kept as an internal tool (copies). Replaying the ring only (Eternal Terminal)
  fails once history exceeds 4 MiB.
- **Scrollback**: libghostty prunes whole pages; a 10,000-line limit kept 9,490 lines. The limit is
  set to 11,000 so at least 10,000 remain; the byte cap is 24 MiB (≤ 32 MiB with the ring).

## R2 — Build of `ghostty-vt` (risk #2)

- **Decision**: build from source with Zig 0.17.1 on Linux (the sys crate's default); Rust ≥ 1.96 is
  required (`rust-version = "1.96"`), the VPS toolchain is 1.100.1. musl targets via
  `cargo zigbuild`; macOS via the prebuilt XCFramework that the sys crate downloads (no Zig needed),
  see R8.
- **Rationale**: first native build took ~6 min (zig), later builds are cached.

## R3 — Bootstrap conversation

- **Decision**: lockstep over `ssh -T -o ServerAliveInterval=15 -o ServerAliveCountMax=3 host sh -s`
  (contracts/bootstrap.md). The whole script is one shell function called on the last line, so the
  shell has read it completely before any command reads stdin, and the client sends nothing until
  the script asks (`DIVIDER1 SEND`, `DIVIDER1 ASK-LINGER`): no shell (dash reads in blocks) or `head`
  (BSD uses stdio) can swallow bytes meant for the next step.
- **Install**: `head -c <size>` into `~/.divider/bin/.tmp.<pid>`, size check, `sha256sum` or
  `shasum -a 256`, `chmod 755`, `mkdir -p bin/<id>`, `mv -f` (atomic rename on one filesystem;
  concurrent installers write identical content). A trap removes the temp file on exit/HUP; stale
  temp files older than 10 minutes are removed (killed transfers).
- **Alternatives**: scp/sftp need a second connection (no ControlMaster on Windows) → second prompt.

## R4 — Daemon lifetime and keep-alive

- **Decision**: `divider daemon` double-forks, `setsid`, ignores SIGHUP, stdio → `/dev/null`, stderr →
  `~/.divider/log/daemon-<instance>.log`, then takes `flock` on `~/.divider/run/<instance>/daemon.lock`
  (losers exit), records the pid, binds `d.sock` (0600 in a 0700 dir). The proxy starts it, inside
  `systemd-run --user --scope` when the user lingers and `XDG_RUNTIME_DIR` is set (falls back to a
  plain start). The bootstrap script reports `KillUserProcesses` (`loginctl show-session` without
  arguments prints the manager's properties) and linger (`/var/lib/systemd/linger/<user>`); with
  kill-on-logout and no linger the client asks the owner (prompt kind `EnableLinger`) before running
  `loginctl enable-linger`.
- **Rationale**: a named `systemd-run` unit would collide between instances and HOMEs; a scope gets a
  generated name and inherits the environment.

## R5 — Flow control and stalled clients

- **Decision**: the PTY reader only waits for the owner thread to parse (1 MiB gate), never for
  clients. Each subscriber has a 512 KiB credit window (`sent - acked`); the client acks every
  64 KiB it has consumed. The ring is the per-subscriber queue: when a subscriber's next position has
  left the ring, it gets a snapshot. Measured: a never-acking client receives ≤ 512 KiB while a
  24 MB producer runs to completion; after acking it catches up by snapshot to the same state as a
  fresh attach.

## R6 — Authentication prompts

- **Decision**: `SSH_ASKPASS=<client binary>`, `SSH_ASKPASS_REQUIRE=force`, `DIVIDER_ASKPASS=<127.0.0.1:port>`,
  `DIVIDER_ASKPASS_TOKEN=<64 hex>`. The binary started with `DIVIDER_ASKPASS` set acts as the helper:
  it sends token + prompt over loopback TCP and prints the answer. The client classifies prompts
  (host key / password or passphrase / other code), asks through the app's prompter, caches
  passwords and passphrases in memory for the `Client`'s lifetime, and drops a cached answer that
  ssh asks for again in the same attempt (wrong password).
- **Alternatives**: named pipes (`interprocess`) add a dependency for the same result; a ConPTY
  around ssh.exe would parse prompts from screen text.

## R7 — Throwaway sshd for tests

- **Decision**: tests start `/usr/sbin/sshd -D -e -f <dir>/sshd_config` on a free localhost port
  with a generated host key, `AuthorizedKeysFile <dir>/authorized_keys`, `StrictModes no`,
  `UsePAM no`, and `PermitUserEnvironment yes`; each test home is selected with an
  `environment="HOME=..."` option in authorized_keys. The client uses `-F <dir>/ssh_config` (port,
  identity, `UserKnownHostsFile`). Nothing in `/etc/ssh` or `~/.ssh` is touched.

## R8 — Cross builds

- **Decision**: `cargo zigbuild --release --target {aarch64,x86_64}-unknown-linux-musl -p divider-cli`
  (static); `cargo xwin build --release --target x86_64-pc-windows-msvc -p divider-cli` (the Windows
  client does not link `ghostty-vt`: `divider-core` is a unix-only dependency); macOS: see
  quickstart.md for the result of `cargo zigbuild --target aarch64-apple-darwin` on the VPS and the
  build-on-Mac fallback.
- **Host binaries for upload**: `divider-hosts/<os>-<arch>/divider` next to the client binary
  (artifact layout), overridable with `--host-binaries <dir>`; the client's own binary is used when
  the host has the client's platform.

## R9 — Dependencies (constitution III)

| Crate | Why not std / existing |
|---|---|
| `ghostty-vt` | Owner decision (round 4): terminal engine shared with the desktop. |
| `portable-pty` | PTY spawn + resize + process group; already in docs/stack.md. |
| `tokio` | Socket server with many connections; client process/pipe I/O and timers. |
| `serde`, `serde_json` | JSON-RPC payloads. |
| `libc` | fork/setsid/flock/kill/dup2 (no wrapper crate). |
| `sha2` | Integrity check of the uploaded binary (std has no hash). |
| `getrandom` 0.2 | Askpass token from the OS RNG (already in the tree). |
| `thiserror` | Typed client errors for the GUI. |
| `clap` | CLI parsing (docs/stack.md). |
| `crossterm`, `crossterm_winapi` | Raw mode and size on Windows/Unix; Windows VT input mode (crossterm's own dependency). |

## R10 — Reattach exactness through the whole stack

- **Decision**: three levels of test: emulator (R1), session (`cat` on a raw PTY echoes a workload
  while a subscriber detaches/reattaches at random points, resuming by replay or snapshot), and end
  to end through sshd with the real client (`--ignored` runs 100 cycles; a fast subset runs by
  default). Each level compares against a reference `ghostty-vt` fed the whole workload and checks
  output positions are contiguous (no gap, no duplicate).

## Decisions taken while the owner was away

1. **Run directory per instance**: `~/.divider/run/<version>-<sha16>/{daemon.lock,d.sock,daemon.pid,sessions}`
   instead of one `~/.divider/run/d.sock` (ADR-002 wording), so different versions never share a
   socket (spec edge case: an older daemon keeps running, the client reports it via `hello`). The
   16-hex-digit sha keeps the socket path short (108-byte `sun_path`; longer paths fail with a fix).
2. **Snapshot format**: VT bytes (R1), as the shared contract with spec 001 requires.
3. **Who answers terminal queries**: the daemon only while no client is attached; with clients
   attached their terminal answers, so programs never get two replies.
4. **Kill**: `session.kill` sends SIGHUP to the process group, SIGKILL after 2 s, and removes the
   session; an exited session stays listed (with exit code, final screen attachable) until killed.
5. **Detach key**: `Ctrl+\` arms; a second `Ctrl+\` sends one literal `Ctrl+\`; any other key or
   400 ms without input detaches (the other key is not sent).
6. **Input while reconnecting is dropped**, not replayed later (late keystrokes could do damage).
7. **Reconnect**: forever, backoff 0.25 s doubling to 5 s, until the app closes the client; the state
   stream shows the attempt and last error.
8. **Session environment**: inherited from the daemon (started from the first SSH login), plus
   `TERM=xterm-256color`, `COLORTERM=truecolor`.
9. **Default colours in the daemon emulator** (fg `#d8d8d8`, bg `#101014`) so OSC 10/11 queries are
   answered while detached.
10. **`systemd-run --user --scope`** rather than a named unit (R4).
11. **Askpass IPC over loopback TCP with a token** rather than named pipes (R6).
12. **Session names** are 1–64 characters, no control characters, not a number (numbers address ids).
13. **Manifest pin** keeps `ghostty-vt = "=0.9.0+ghostty-vt.1.0.1"` exactly as agreed with spec 001;
    cargo warns that the build metadata is ignored.

# Implementation results (/speckit-implement, 2026-11-30)

Measured on the dev VPS (aarch64, 16 cores, shared load), debug builds, through the throwaway sshd
on localhost (`crates/divider-cli/tests/e2e.rs`, `--nocapture` prints the numbers):

| Check | Result |
|---|---|
| SC-001 reattach exactness | 102 kill-ssh/re-attach cycles over three workload shapes through ssh (`reattach_is_exact_through_ssh_100_cycles`), plus 300 session-level cycles and 900 emulator-level cuts: all equal to the reference, no gap, no duplicate. |
| SC-009 concurrent first connects | 20 of 20 trials (3 clients each): one installation, one daemon. |
| SC-006 stalled client | 64 MB flood: 437 ms with no client, 465 ms with a client that never reads (+6 %); the stalled client receives ≤ 512 KiB, then catches up by snapshot. |
| FR-009 / SC-008 memory | Daemon RSS 5 MiB idle, 33.5 MiB after two sessions each flooded with 64 MB (≤ 32 MiB per session). |
| SC-004 connect | Release static binary (`divider-linux-aarch64 -F cfg connect`) through the throwaway sshd: 0.47 s with a 4 MB install, 0.24 s with the binary installed. Debug builds take 2.3–2.6 s (hashing the unoptimised 29 MB host binary), so the test asserts < 2 s only in release builds. |
| FR-012 dead link | Paused-clock test: a silent peer is declared dead after 25–30 s (5 × 5 s pings). |
| Keep-alive offer | With a fake `loginctl` reporting `KillUserProcesses=yes`: asked once; `yes` runs `loginctl enable-linger <user>`, `no` changes nothing. |
| Prompts | Host-key confirmation and key passphrase asked once each; a reconnect asks nothing; a refused host key aborts before the bootstrap. |

Found and fixed during implementation: `std::io::copy` between the daemon socket and the proxy's
stdout held daemon output back (the zero-copy path); the proxy uses a plain read/write loop.
`loginctl show-user -p Linger` replaced the linger file check in the script (it is also what a
test can fake).

## Open risks

1. **Windows client untested on Windows**: `divider.exe` passes `cargo xwin clippy -D warnings`; the
   console VT input mode, `ssh.exe` binary-safe pipes and askpass through Win32-OpenSSH need the
   owner's run (quickstart.md section 3).
2. **x86_64 Linux suite not run**: no qemu-user and no x86_64 machine on the VPS; the static x86_64
   binary is built but only exercised by the owner (quickstart.md section 4) or CI.
3. **macOS host binaries are cross-built but never run**: `cargo zigbuild` with
   `MACOSX_DEPLOYMENT_TARGET=13.0` produced ad-hoc signed Mach-O binaries (arm64 and x86_64) that link
   only `libSystem`, `libiconv`, `libcharset` and the prebuilt libghostty-vt XCFramework; the owner's
   Mac run (quickstart.md section 6) is the first execution.
4. **Real logout on a `KillUserProcesses=yes` host** was simulated (fake `loginctl`); the
   `systemd-run --user --scope` path runs only with PAM sessions (not in the test sshd).
5. **Session environment** inherits the first SSH login's variables (e.g. a stale `SSH_AUTH_SOCK`).
6. **Debug-build hashing** makes connects slow in development only (see SC-004 row).

# Review fixes (2026-11-30, after merge)

1. **Umask**: the bootstrap saves the login umask and restores it before `exec proxy`; the daemon
   records the umask it finds before tightening its own to 077 and passes it to every session
   (`CommandBuilder::umask`). Sessions get the login's umask, not 077.
2. **Replay vs resize**: bytes produced before a resize were laid out for another size, so a replay
   is only exact if nothing was resized since `last_seq` and the client asks for the current size.
   The owner records the ring position of the last resize; otherwise the client gets a snapshot.
3. **Daemon restart**: session ids restart at 1 per daemon, so the client compares `hello.pid` and
   `instance` with the previous connection and, if they differ, ends every attachment with
   `Detached` instead of re-attaching by id. Ids stay small integers (they are typed in the CLI);
   the identity check is what makes them safe.
4. **Kill**: the owner sends `session.detached` to every subscriber when it ends after a kill
   (after `session.exited` for a running program).
5. **Windows Ctrl+Z**: std's console reader strips a trailing 0x1A and returns 0 bytes for a lone
   Ctrl+Z; on a console a 0-byte read is now passed on as 0x1A instead of ending the attach.
6. **Windows output**: attach output goes to the console handle with `WriteFile` (std rejects
   non-UTF-8 bytes on a console), with the UTF-8 code page set for input and output while attached
   (restored after); if writing fails, a lossy UTF-8 copy is written instead of nothing.
7. **Query replies with several clients**: every attached terminal answers a program's queries.
   Input that consists only of terminal replies is not activity (no size change) and, with more
   than one client attached, is passed on only from the most recently active client. Shortcut: an
   xterm Shift+F3 (`CSI 1;2 R`) looks like a cursor-position reply and is treated as one.
8. **Reattach isolation**: a failed re-attach ends only that attachment (`Detached`); only a lost
   link stops the loop (the supervisor retries it all).
9. **Oversized messages**: `Frame::encode` returns `FrameError::TooLarge` instead of panicking;
   responses that do not fit become `INTERNAL` errors (`rpc::control_frame`), oversized requests
   fail on the client with `Error::Protocol`; `session.create` caps command (16 KiB) and cwd
   (4 KiB). Input from `send_input` is chunked to 64 KiB frames. Shortcut: many sessions with
   near-limit commands could still make `session.list` exceed a frame; it then answers `INTERNAL`
   rather than crashing.
10. **Other daemons**: probed through their pid file and `kill(pid, 0)`, never by taking their
    lock (which could make a starting daemon of that version lose the lock and exit).
11. **Askpass**: each connection is served in its own task with a 5 s read timeout, so a local
    process that connects and stalls cannot block ssh's prompt. The helper writes its answer with
    the inherited stdout handle (no console needed), so a GUI-subsystem binary works as helper.
