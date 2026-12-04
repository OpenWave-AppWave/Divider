# Data Model: Hosts, Attaching Existing Sessions, Cross-Host Helpers (spec 011)

Where things live: `divider-client` (ssh config, targets, problems, prompt policy, connection
state), `divider-proto` (wire types, capability `hosts`), `divider-core` (`hostlink.rs`: daemon
links and cross-host helpers), `divider-desktop` (host state, preferences file, rows),
`divider-cli` (CLI and TUI). Field rules are canonical here; contracts reference them.

## Client (`divider-client`)

### SshConfigScan (`sshconfig.rs`)

| Field | Type | Rule |
|---|---|---|
| `aliases` | `Vec<String>` | Concrete `Host` patterns in read order; none contains `*`/`?` or starts with `!`; unique case-insensitively, first spelling kept (research R1). |
| `files` | `Vec<(PathBuf, u64, SystemTime)>` | Every file read (path, size, mtime); the cache key for targets. ≤ 256 files, each ≤ 1 MiB; depth ≤ 16. |
| `match_exec` | `bool` | Some read file has a `Match` line with an `exec` criterion → targets are not resolved (R2). |

### SshTarget (`hosts.rs`)

| Field | Type | Rule |
|---|---|---|
| `user` | `Option<String>` | `ssh -G` `user`. |
| `hostname` | `String` | `ssh -G` `hostname`; non-empty. |
| `port` | `u16` | `ssh -G` `port`; 22 when absent. |
| `proxy_jump` | `Option<String>` | `proxyjump`, absent when `none`. |
| `proxy_command` | `bool` | `proxycommand` set and not `none` (shown "via command"; the command itself is never shown or stored). |

Display: `user@hostname[:port] [via jump | via command]` (port omitted when 22). Resolution: ≤ 3 s per
alias, ≤ 4 concurrent, cached per alias by `SshConfigScan.files`.

### HostEntry (existing, unchanged fields)

`address: HostAddress`, `label: String`. `kind()` = `local` | `wsl` | `ssh` from the address.
`hosts()` now uses `SshConfigScan.aliases`. Targets are resolved separately (`resolve`), so
`hosts()` stays fast and never runs ssh.

### PromptPolicy (`ConnectOptions.prompts`, default `Always`)

`Always` | `Initial` | `Never` | `Unattended` — research R4. `Unattended` adds `BatchMode=yes`,
no askpass, `SSH_AUTH_SOCK` removed (R10).

### SignInKind

`Password` | `Code` | `Key` | `HostKey`. `Key` = the server refused every key (no prompt involved).

### Problem (`problem.rs`)

| Field | Type | Rule |
|---|---|---|
| `class` | `Offline` \| `SignIn` \| `Error` | From contracts/hosts.md "Failure classes". |
| `kind` | `Option<SignInKind>` | Set iff `class == SignIn`. |
| `fatal` | `bool` | `true` for SignIn and for fatal errors: automatic retries stop. `false` for Offline and transient errors. |
| `message` | `String` | One line, control characters removed, ≤ 300 characters. |
| `fix` | `String` | One shell command line, never empty, ≤ 200 characters (FR-008); the command for each class is fixed by contracts/hosts.md. |

### ConnectionState (changed)

| Variant | Fields | Meaning |
|---|---|---|
| `Connecting` | | First attempt in progress. |
| `Connected` | | |
| `Reconnecting` | `attempt: u32`, `error: String`, `next_in: Duration` (new) | Supervisor waiting for the next attempt. |
| `SignIn` (new) | `kind: SignInKind`, `problem: Problem` | Stopped: an attempt needed a prompt the policy refused, or keys were refused. |
| `Disconnected` | `error: String` | Closed, or a fatal error stopped the supervisor. |

Backoff (R5): first retry after 250 ms, then 1 s, doubling, capped at 120 s; reset after a
successful connection. `retry_now(policy)` cancels the wait and runs one attempt with `policy`.

### Error (added variant)

`Error::SignIn(SignInKind)` — "sign-in needed (<kind>)".

## Protocol (`divider-proto`, capability `hosts`)

### HostInfo (`host.list` result item)

| Field | Type | Rule |
|---|---|---|
| `host` | string | Address text (`local`, `wsl:<name>`, alias). |
| `label` | string | `HostAddress::label()`. |
| `kind` | `"local"` \| `"wsl"` \| `"ssh"` | |
| `target` | `SshTarget?` | SSH only; absent when unresolved. |
| `link` | `LinkInfo` | The serving daemon's link to this host. |

### LinkInfo

| Field | Type | Rule |
|---|---|---|
| `state` | `"idle"` \| `"connecting"` \| `"connected"` \| `"reconnecting"` \| `"offline"` \| `"sign_in"` \| `"error"` | `idle` = no link. The `local` entry is always `connected` (it is the serving daemon itself); every other entry, `wsl:` hosts of a Windows daemon included, is an ordinary link. |
| `attempt` | `u32?` | reconnecting/offline/error-with-retry. |
| `next_in_ms` | `u64?` | Time to the next attempt. |
| `problem` | `Problem?` | `{class, kind?, fatal, message, fix}` serialised in snake_case; present for offline/sign_in/error. |

### RemoteRef (`SessionInfo.remote`, new optional field)

| Field | Type | Rule |
|---|---|---|
| `host` | string | Host address as the serving daemon knows it. |
| `id` | u64 | The session id on that host. |
| `lineage` | string | That host daemon's lineage (009), empty when it is protocol 1. |
| `reachable` | bool | `false` while the link is down (last known `SessionInfo` is shown). |

Present on cross-host helpers in `session.list` and on every item of `session.list {host}`.

### SessionInfo.origin (new optional field)

String ≤ 128 characters, control characters removed: `"<host label>/<id> <name>"` of the session
that started this one through a host link. Set only by a daemon that received `origin` in
`session.create` from a host link.

### CreateOptions (added)

| Field | Type | Rule |
|---|---|---|
| `on` | `Option<String>` | Host address; must parse (`HostAddress::parse`), ≤ 255 bytes. `local` or the daemon's own address → a local create (no link). Requires capability `hosts`. Excludes `grants` (→ `KEYS_NOT_FORWARDED`). |
| `origin` | `Option<String>` | Accepted only from a host-link connection (a daemon); ignored from other callers. ≤ 128 characters after sanitising. |

### ListParams (`session.list` params, new optional)

`host: Option<String>` — absent: as today (own sessions, 009 instance sessions, cross-host
helpers); present: that host's own sessions through the link (mapped ids, `remote` set), excluding
sessions the far daemon itself shows with `remote` (its cross-host helpers).

### `session.detached` params (added)

`reason: Option<"link">` — the attachment ended because the host link dropped; the session itself
may still run (reattach by the same id).

### Error codes (added, range 30–39)

| Code | Name | Meaning |
|---|---|---|
| 30 | `HOST_UNREACHABLE` | The link cannot be (re)established within the deadline; `data: {host, link: LinkInfo}`. |
| 31 | `KEYS_NOT_FORWARDED` | `grants` together with `on`, or any `grants` in a request for a mapped session. |
| 32 | `HOSTS_UNSUPPORTED` | Client-side: the daemon did not negotiate `hosts`. |

## Daemon (`divider-core/src/hostlink.rs`)

### HostLink

| Field | Type | Rule |
|---|---|---|
| `host` | `HostAddress` | Key; one link per host per daemon. |
| `relay` | `Option<Relay>` | 009 relay over the dialled stream; `None` while down. |
| `state`, `attempt`, `next_at`, `problem` | | As `LinkInfo`; backoff per R5. `Problem.fatal` stops redials until a new request arrives for this host. |
| `lineage` | `Option<String>` | Far daemon's lineage from `hello`. |
| `last_used` | `Instant` | Last request, attachment or helper activity; closed after 10 min idle with no helper, pending kill or attachment. |

The link's `hello` carries `client_version: "divider-link/<version>"` and capabilities
`["instances", "hosts"]`; the far daemon accepts `CreateOptions.origin` only from such a
connection. `origin` is a display label, not a trust decision (any same-user process could send
it).

### Mapped id

`(host, lineage, remote id) → local id` from the daemon's id counter, kept for the daemon's life
(never reused), so reattach by local id works after reconnects. A lineage change (far daemon
restarted without handover) maps fresh ids; old local ids of non-helpers answer `NO_SUCH_SESSION`.

### RemoteHelper

| Field | Type | Rule |
|---|---|---|
| `local` | u64 | Mapped id; the helper's address on A. |
| `host`, `lineage`, `remote` | | Where it runs. |
| `parent` | u64 | A local session; must exist at creation. |
| `outlive`, `report` | bool | Spec 004 flags (`report` also off when `[helpers] reports = false`). |
| `info` | `SessionInfo` | Last known (shown with `reachable: false` while the link is down). |
| `last_reported` | `Option<ReportedState>` | `done` \| `blocked:<kind>` \| `error` \| `exited:<code>`; spec 004 helper-side rule. |
| `kill_pending` | bool | Parent ended while unreachable; retried on every reconnect. |

Lifecycle: created by `session.create {on, parent}` → `live` → (`unreachable` ↔ `live`) → removed
when B reports the session removed, or the kill succeeds, or the owner kills it through A. A helper
whose program exited stays listed (exited) like a local one until killed or its parent ends.

### Handover state (spec 009 header, new optional field `hosts`)

`{ "format": 1, "ids": [[host, lineage, remote, local], …], "helpers": [RemoteHelper without info
and relay], "next_retry": {} }` — links are not moved; they are closed in 009's prepare step and
re-dialled on demand after the exec.

## Desktop (`divider-desktop`)

### HostState (replaces `roster::HostLink`)

| State | Fields | Enters when |
|---|---|---|
| `Idle` | | Listed, not watched. |
| `Connecting` | | First attempt of a watch, or after "Sign in"/"Retry now". |
| `Connected` | | `ConnectionState::Connected`. |
| `Reconnecting` | `attempt`, `next_at_ms` | `ConnectionState::Reconnecting` after a connection existed this run. |
| `Offline` | `attempt`, `next_at_ms` | A failure of class `Offline` and no connection since the app started. |
| `SignIn` | `kind`, `fix` | `ConnectionState::SignIn` or a first attempt failing with `Error::SignIn`. |
| `Error` | `message`, `fix`, `next_at_ms: Option` | A failure of class `Error` (`None` = fatal, waits for the owner). |

Transitions: Idle → Connecting (owner action or startup policy); Connecting → Connected | Offline
| SignIn | Error; Connected → Reconnecting; Reconnecting → Connected | SignIn | Error; Offline →
Connected | SignIn | Error; SignIn → Connecting ("Sign in", policy `Initial`); Error/Offline/
Reconnecting → Connecting ("Retry now", policy `Never`). Unpinning never stops a running watch.

### HostPrefs (`hosts.json`)

```json
{ "version": 1,
  "hosts": {
    "vps": { "pinned": true, "last_used_ms": 1764590000000,
             "cache": { "at_ms": 1764590000000, "sessions": [CachedSession, …] } } } }
```

| Field | Type | Rule |
|---|---|---|
| `version` | u32 | 1; another value → treated as empty (file rewritten on the next save). |
| `hosts` | map address → entry | Keys are `HostAddress` text; ≤ 500 entries (oldest unpinned dropped). |
| `pinned` | bool | default false. |
| `last_used_ms` | u64 | Updated on open/attach/create of a session on the host. |
| `cache` | object? | Kept only for pinned hosts and hosts used in the last 14 days. |
| `cache.sessions` | `[CachedSession]` | ≤ 200, most recent activity first. |

`CachedSession = {id: u64, name: String, agent: Option<String>, project: String, cwd: String,
last_activity_ms: u64}` — no status messages, no screen text, no commands.

Recent set: hosts with `last_used_ms` within 14 days, newest first, at most 10, excluding pinned.

### Row (added fields)

| Field | Type | Rule |
|---|---|---|
| `cached` | bool | From `HostPrefs` cache; drawn dimmed with the dashed ring; group Idle. |
| `remote` | `Option<RemoteRef>` | From `SessionInfo.remote`; host label "B via A"; hidden when a direct row exists (research R16). |

## CLI (`divider-cli`)

New exit code **12 `unreachable`**: `run --on`/`new --on` could not reach the host (message: host,
state, fix); `wait` on an unreachable helper past its own timeout reports 124 as before.
`divider hosts` JSON item: `{host, kind, label, target?: {user?, hostname, port, proxy_jump?,
proxy_command}}`.
