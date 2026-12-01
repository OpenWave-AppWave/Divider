# Data Model: Native Windows Host

Entities from the spec, with the fields and rules the code relies on. Unix entities from specs
002/006 are unchanged.

## Windows host instance (`divider_core::paths::Paths`)

| Field | Type | Rule |
|---|---|---|
| `root` | path | `%USERPROFILE%\.divider` (`paths::home_dir()`); error "USERPROFILE is not set" if empty |
| `instance` | string | `<version>-<sha16>` from the install directory name, else `<version>-dev` (unchanged) |
| `elevated` | bool | `TokenElevation` of the process; always `false` on Unix |
| `run` | path | `root\run\<instance>` or `root\run\<instance>-admin` when `elevated` |
| `lock`, `pid`, `live` | path | `run\daemon.lock`, `run\daemon.pid`, `run\sessions` |
| `log` | path | `root\log\daemon-<instance>.log` or `daemon-<instance>-admin.log` |
| `socket` | path | the endpoint: Unix `run/d.sock`; Windows `\\.\pipe\divider-<sid>-<instance>[-admin]` |
| `state` | path | `root\state` (shared by both elevation levels; layouts are not secrets) |

Validation: `<sid>` is the string SID of the process token's user (`S-1-5-21-…`), contains no `\`.
State: one daemon per `(user, instance, elevated)`; the lock decides.

## Local endpoint (`divider_core::ipc`)

| Field | Rule |
|---|---|
| name | `paths.socket` |
| security descriptor | `O:<sid>D:P(A;;GA;;;SY)(A;;GA;;;<sid>)` + `S:(ML;;NWNR;;;HI)` when elevated |
| first instance | `first_pipe_instance(true)`: fails if the name exists (another daemon or a squatter) |
| remote clients | rejected |
| server check (client side) | server process user SID == client user SID and server elevation == client elevation |

## ConPTY bundle (`divider_core::conpty`)

| Field | Rule |
|---|---|
| version | `1.25.261109001` |
| files | `conpty.dll`, `OpenConsole.exe`, next to `current_exe()` |
| `sha256` per file and arch | pinned constants (x64, arm64); verified once per daemon, result cached |

States: `Ok` → sessions start; `Missing(file)` / `Mismatch(file)` → `session.create` fails with code
`SPAWN_FAILED` and the message from contracts/sessions.md. Never falls back.

## Host bundle (`divider_client::bootstrap::HostBinary`)

| Field | Rule |
|---|---|
| `bytes` | payload: `divider.exe` ‖ `conpty.dll` ‖ `OpenConsole.exe` (Windows); the binary (Unix) |
| `parts` | `[(name, size)]` in payload order; empty on Unix |
| `sha256` | over `bytes` |
| `id` | `<version>-<first 16 hex of sha256>` |
| `path` | the `divider.exe` (or `divider`) the bundle was read from |

Validation: all three Windows files must be in one directory; part names match
`[A-Za-z0-9][A-Za-z0-9._-]*`; sizes sum to `bytes.len()`.

## Host platform

| HELLO `os arch` | platform |
|---|---|
| `Windows AMD64` / `Windows x86_64` | `windows-x86_64` |
| `Windows ARM64` / `Windows aarch64` | `windows-aarch64` (bundle fallback: `windows-x86_64`) |
| `MINGW*`/`MSYS*`/`CYGWIN*` any | not a platform: switch to the Windows bootstrap (R6) |

## Session process tree (`divider_core::session::terminator::Terminator`)

| Field | Unix | Windows |
|---|---|---|
| target | program pid (leads its process group) | job object holding the program and its descendants |
| `hangup()` | `killpg(SIGHUP)` + `kill(SIGHUP)` | close the pseudo console |
| `kill()` | `killpg(SIGKILL)` + `kill(SIGKILL)` | `TerminateJobObject` |
| on drop | — | job handle closes → remaining processes end (`KILL_ON_JOB_CLOSE`) |

Transitions: Running → (Kill) hangup → after 2 s kill → finalized; program exit → finalized (the
job, and with it leftover children, ends when the session is removed or the daemon exits).

## Hello (`divider_proto::rpc::HelloResult`)

New field `elevated: bool` (`#[serde(default)]`, so older daemons read as `false`).
