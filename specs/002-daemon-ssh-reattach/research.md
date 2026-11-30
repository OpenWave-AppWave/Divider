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
