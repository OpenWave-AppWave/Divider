# Contract: local endpoint, lock and detach

One module per concern in `divider-core`: `ipc.rs` (endpoint), `daemon.rs` (lock, detach).

## Endpoint names

| Host | Endpoint (`Paths::socket`, also `DIVIDER_SOCKET` in sessions) |
|---|---|
| Unix | `~/.divider/run/<instance>/d.sock` (unchanged; mode 0600; `sun_path` check) |
| Windows | `\\.\pipe\divider-<sid>-<instance>` |
| Windows, elevated | `\\.\pipe\divider-<sid>-<instance>-admin` |

## Server (daemon)

- Unix: `UnixListener::bind`, then `chmod 0600` (unchanged).
- Windows: every pipe instance is created with byte mode, `reject_remote_clients(true)` and the
  security descriptor `O:<sid>D:P(A;;GA;;;SY)(A;;GA;;;<sid>)` (elevated: followed by
  `S:(ML;;NWNR;;;HI)`); the first with `first_pipe_instance(true)` — failure means the name is
  taken and the daemon exits with "the endpoint <name> already exists (another daemon or another
  program holds it)". After each `connect()`, a new instance is created before the connected one
  is served.

## Client (`divider proxy`, `divider hook`, CLI inside a session)

- `ipc::connect(endpoint)` (async) and `ipc::connect_blocking(endpoint)` (sequential
  request/response only).
- Windows: open the pipe read/write; on `ERROR_PIPE_BUSY` wait (`WaitNamedPipeW` / 50 ms sleep)
  up to 2 s; then verify the server process (`GetNamedPipeServerProcessId`) runs as the same user
  SID and the same elevation as the client, else fail with "the pipe <name> is served by another
  user or elevation level". `ERROR_FILE_NOT_FOUND` → `io::ErrorKind::NotFound` (no daemon).

## Lock

`run/daemon.lock` opened create/write (Unix mode 0600), `File::try_lock()`; `WouldBlock` → another
daemon holds it, exit 0 with a log line. Held for the process lifetime.

## Detach (`divider daemon` without `--foreground`)

- Unix: double fork + `setsid`, umask 077, SIGHUP ignored, cwd `$HOME`, stdio `/dev/null` + log
  (unchanged).
- Windows: clear `HANDLE_FLAG_INHERIT` on the process's standard handles; spawn `<exe> daemon
  --foreground` with `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`,
  stdin/stdout `NUL`, stderr appended to the log, cwd `%USERPROFILE%`; on `ERROR_ACCESS_DENIED`
  retry without `CREATE_BREAKAWAY_FROM_JOB` and log "the starting job does not allow breakaway;
  the daemon ends with it". Return at once. A foreground daemon clears the inherit flag on its
  own standard handles at start.

## Liveness of other instances

`other_daemons`: pid files of other run directories whose process is alive (Unix `kill(pid, 0)`,
Windows `OpenProcess` + `GetExitCodeProcess == STILL_ACTIVE`); an unelevated daemon skips
`*-admin` directories.
