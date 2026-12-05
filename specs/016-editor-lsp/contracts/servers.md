# Contract: Language servers on the host

Implements FR-016–FR-022, FR-027, FR-028 in `crates/divider-core/src/lsp/` (`mod.rs` service and
RPCs, `discover.rs`, `env.rs`, `root.rs`, `server.rs` process and lifecycle, `mux.rs` routing,
`framing.rs` `Content-Length` codec). Tables: research R6 (languages, servers), R7 (markers).

## Discovery

Candidates for a language, in order:
1. servers in `[lsp.servers.*]` whose `languages` contain it and which are `enabled` (settings
   table order, i.e. by name);
2. the built-in servers of the language table, skipping names disabled in settings; a built-in name
   present in settings uses the settings' `command`/`markers`/`init_options`/`settings` where given.

The first candidate whose `command[0]` resolves wins: absolute path → must be an executable regular
file; otherwise `which::which_in(command[0], Some(login PATH), root)` (Windows: with `PATHEXT`).
Cache: per language, hit kept for the daemon's life (invalidated when settings change: file mtime
checked at each lookup), miss re-checked after 60 s. `[lsp] enabled = false` → `LSP_DISABLED`.

## Login environment

- Unix: on first need, run `$SHELL -l -i -c 'printf "\n__DIVIDER_ENV__\n"; env -0'` (`$SHELL` from
  the daemon's environment, else the passwd entry, else `/bin/sh`) with stdin `/dev/null`,
  `TERM=dumb`, own process group, 10 s limit (group killed on timeout). Parse NUL-separated
  `KEY=VALUE` after the marker line. Failure or timeout → `fallback`: the daemon's environment with
  `~/.cargo/bin`, `~/.local/bin`, `~/go/bin`, `/usr/local/bin`, `/opt/homebrew/bin` appended to `PATH`
  (existing folders only); logged once. Re-resolved when a discovery miss is re-checked (≤ once a
  minute).
- Windows: the daemon's environment with `PATH` = user `Path` (`HKCU\Environment`) + system `Path`
  (`HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Environment`), `%VAR%` expanded, read at each
  discovery.
- Removed before spawning a server: `DIVIDER_*`, `SSH_ASKPASS*`, and any variable named by a vault
  grant of spec 010 (defensive; the login environment does not contain session secrets).

## Roots

`root(file, server)`: let `repo` = nearest ancestor of the file's folder containing `.git` (file or
folder; `session::project_of` rule) or none. Walk from the file's folder upwards to `repo` (inclusive)
— or, without a repository, up to (excluding) the home folder or the filesystem root — and keep the
outermost folder containing one of the server's markers. Result: that folder; else `repo`; else the
file's folder. If that result is the home folder, an ancestor of it or a filesystem/drive root
(e.g. a loose file in `~`), there is no root: `lsp.resolve` returns `root: null, available: false,
reason: "no_root"` and the editor says "Open a file inside a project folder for language features".

Navigation rule (client, contracts/desktop.md): documents opened from a server's location outside its
root are synced to that server, not resolved.

## Start

1. Spawn `command` with arguments, cwd `root`, the login environment (above), stdin/stdout piped,
   stderr appended to the server log. Unix: `process_group(0)`. Windows: `CREATE_NO_WINDOW`, then
   assigned to a new job object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (007 helper); `.cmd`/`.bat`
   resolved commands are run through std's batch-file support (fixed arguments).
2. Send `initialize` (params research R3; `initializationOptions` from settings or the built-in
   table, e.g. gopls `{"fileWatcher": "fsnotify"}`), wait ≤ 60 s; then `initialized {}`;
   then `workspace/didChangeConfiguration {settings: <server settings or {}>}`.
3. `Ready`: flush queued client messages, send status `ready` (capabilities, positionEncoding,
   serverInfo) to every stream, replay caches.

Failure at any step (spawn error, early exit, error response, timeout) → counts as an exit for the
restart policy; with no restarts left → `Failed` (`LSP_START_FAILED` data: `reason` and the last
4 KiB of the server's stderr).

## Run

- Unexpected exit: pending client requests answered with `LSP_SERVER_EXITED` (103) "rust-analyzer
  exited; restarting"; documents table cleared; status `restarting`; restart after 1 s, 5 s, 15 s for
  the 1st, 2nd, 3rd exit within 5 minutes; a 4th → `Failed`. After a successful restart, status
  `ready` with `restarted: true` (clients re-open documents).
- Idle: when the last stream detaches, `idle_since` = now; a stream attaching clears it; after
  `idle_minutes` → Stop.
- Limit: starting a server when `max_servers` are running → stop the running server with no streams
  and the oldest `idle_since`; none → refuse `LSP_LIMIT`.

## Stop

`shutdown` request (≤ 2 s), `exit` notification, wait ≤ 2 s for exit, then kill the process group
(Unix `killpg(SIGKILL)`) / close the job (Windows); reap. Streams still attached: status `stopped`,
END. Triggers: idle, `lsp.stop`, limit eviction, daemon exit, handover commit.

## Logs

`~/.divider/log/lsp/<server>-<first 16 hex of SHA-256(root)>.log` (folder 0700, file 0600): the
server's stderr, `window/logMessage` text and `telemetry/event` JSON, plus lifecycle lines written by
the daemon ("started pid 123 in /home/kc/p", "exited with status 101", "stopped (idle)"). At 1 MiB the
file is renamed to `.log.1` (replacing it) and a new one started. `ServerInfo`, `Failed` messages and
the desktop's "Open server log" use this path. The daemon log records lifecycle and per-request
method, size and duration only.

## Handover (Unix, spec 009)

- `daemon.handover` prepare steps: unchanged (servers keep running; a refused or failed preparation
  leaves them untouched).
- Commit, after the answer to P and before `execv` (009 handover.md step 7): every server gets
  `shutdown`/`exit` in parallel; at 1.5 s every remaining process group is killed and reaped; at most
  2 s added. Their pipes and job objects are closed before `execv`, so B inherits no server fd and no
  unreaped server child.
- B starts with no servers; nothing in the handover state; clients reconnect, re-open `lsp` streams on
  demand and re-send their documents.
- If `execv` fails, the daemon continues without servers (they start again on the next stream).
- Windows has no handover: an older instance keeps its servers until its idle timeout; the 009 relay
  never forwards `lsp`.

## Tests (core)

Unit: language table lookups (names, extensions, case), URI encode/decode tables for both platforms
(spaces, `%`, Unicode, `#`, drive letters, UNC, `%3A`, `localhost`), alias mapping (symlinked root,
symlinked document), roots (Cargo workspace, nested `package.json` monorepo, `go.work`, no marker, no
repository, file in home), settings parsing and clamping, discovery order (settings first, disabled
built-ins, miss re-check with a fake clock), login-environment parsing (rc noise before the marker,
timeout → fallback), framing (split headers, multi-message chunks, oversize). In-process with a fake
LSP server binary (a test helper speaking JSON-RPC from a script): initialize/initialized/
didChangeConfiguration order, id rewriting with two streams, cancel mapping, method allowlist,
configuration answers, applyEdit routing and fallback, document rules 1–7 with two streams,
diagnostics cache caps and replay on attach, progress replay, restart policy (exits 1–4, backoff with
a fake clock, `restarted: true`), idle stop, limit eviction, stop with a server that ignores
`shutdown` (killed, reaped, its child process gone), handover commit stops servers (no child left,
B starts none).
