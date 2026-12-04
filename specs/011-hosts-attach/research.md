# Research: Hosts, Attaching Existing Sessions, Cross-Host Helpers

Inputs: docs/research-m2.md §Q6 (herdr machines, Tern hosts, ssh config pitfalls), docs/decisions.md
rounds 4 (#9 passwords in memory only), 6/7 (every machine is a host), 9 (#5 startup connects, #8
`run --on`), 10 (#5 helpers and keys); the code: `crates/divider-client/src/{hosts,lib,askpass,ssh}.rs`,
`crates/divider-desktop/src/{remote,roster}.rs`, `ui/{workspace,palette_view}.rs`; specs 004 (helpers,
reports), 005 (TUI), 006/007 (hosts, Windows); spec 009 documents in `.dev/worktrees/009/specs/
009-protocol-v2-handover/` (relay, capabilities, handover) and spec 010 documents in
`.dev/worktrees/010/specs/010-key-vault/`. The owner is reachable only through the integrator: every
decision below is taken conservatively and repeated in "Decisions taken while the owner was away".

## What exists today

- `divider_client::hosts()` = `local`, WSL distros, then `Host` names of `~/.ssh/config` without
  `*`/`?`/`!` (`hosts.rs:140-170`). No `Include`, no `Host=x`, no quotes, no case folding.
- `Client::connect` supervises its link: on a drop it reconnects with backoff 250 ms → 5 s, forever,
  and the prompter is asked on every attempt whose prompt the password cache cannot answer
  (`lib.rs:1185-1216`, `askpass.rs:129-158`). Passwords are cached per client, 2FA codes never.
- The desktop watches a host (`remote.rs:207-269`) once a pane opens on it, or `local` at start; a
  failed connect is retried every 30 s with the same prompter as panes, so a background retry can
  open a password dialog. `HostLink` has four states (`roster.rs:332-337`).
- The Hosts dialog lists hosts with "New terminal" and "Reopen" (opens every detached session,
  `workspace.rs:451-488, 782-845`). The palette has a Hosts group without states.
- Spec 004 helpers are local only: `session.create {parent}` must name a session of the same daemon.
- Spec 009 adds a daemon-side **relay** (`relay.rs`): a daemon connects as a client to another
  daemon, maps its sessions to local ids, forwards every session request, attachment frame and
  status event, keeps no output, and refuses `session.create` with a relayed `parent`.

## R1 — Reading ssh config: a small parser, no crate

**Decision**: `crates/divider-client/src/sshconfig.rs`, about 150 lines, collects aliases only:

- Lines: UTF-8 BOM stripped, CRLF accepted, leading/trailing whitespace ignored, `#` lines and blank
  lines skipped. Keyword and arguments split by whitespace or one `=` (`Host=vps`); arguments may be
  double-quoted; a `#` outside quotes ends the line. Keywords are case-insensitive.
- `Host`: every argument is a pattern; a pattern containing `*` or `?`, or starting with `!`, is
  skipped; the rest are aliases. Dedup case-insensitively (OpenSSH lowercases the destination for
  matching), first spelling and position win.
- `Match`: skipped (conditions are not hosts). Its block needs no tracking because only `Host`
  lines produce aliases.
- `Include`: every argument; `~/` and `~` → home; `${VAR}` → environment (unset → the argument is
  skipped); tokens `%d` (home), `%u` (local user), `%%`; any other `%` token → the argument is
  skipped; a relative path → `~/.ssh/<path>`; wildcards (`*`, `?`) in any path component expanded by
  reading the directory, sorted lexically; each file parsed in place (so list order equals ssh's read
  order). Depth limit 16 (OpenSSH's `READCONF_MAX_DEPTH`), a file already on the include stack is
  skipped (cycle), unreadable/missing files are skipped silently (ssh ignores non-matching globs),
  files over 1 MiB and more than 256 files in total are skipped (defensive).
- Includes inside `Host`/`Match` blocks are followed: OpenSSH makes them conditional, but listing an
  extra alias is harmless and `ssh -G`/`ssh` decide what applies.
- Only the user file (`~/.ssh/config`, `%USERPROFILE%\.ssh\config` on Windows; Win32-OpenSSH uses the
  same relative-include rule) is read; the system file holds defaults and patterns, not aliases.

**Rationale**: research-m2 §Q6 and veeso's write-up show libraries get `Include`, `Match` and
first-match semantics wrong; listing needs none of the value semantics because `ssh -G` (R2) gives
the effective values. Wildcard expansion of one path component is ~30 lines over `std::fs::read_dir`
(constitution III: no `glob` crate for that). `[...]` character classes in include paths are rare;
they are matched literally (documented limit).

**Alternatives considered**: `ssh2-config`/`ssh_config` crates (incomplete Include/Match handling,
another dependency); parsing `ssh -G` for every possible name (needs the names first); keeping the
current line scan (misses `config.d/` hosts, the owner's likely layout).

## R2 — Effective target with `ssh -G`

**Decision**: `divider_client::resolve(alias, ssh_program, ssh_args) -> Option<SshTarget>` runs
`ssh -G [ssh_args] -- <alias>` with stdin null, stdout piped, a 3 s timeout, at most 4 at a time,
and reads the lowercase `key value` lines `user`, `hostname`, `port`, `proxyjump` (`none` → absent)
and `proxycommand` (`none` → absent; shown as "via command"). Results are cached per alias, keyed by
the (path, size, mtime) set of the files R1 read; a change re-resolves. If any file read by R1 has a
`Match` line with an `exec` criterion, no alias is resolved (ssh -G evaluates `Match exec`, i.e.
runs the owner's commands — possibly a VPN or password manager — for every listed alias); aliases
are listed without a target and the hosts view says "targets not shown: your ssh config uses Match
exec".

Callers: the desktop Hosts view (background, after the list is shown), `divider hosts` (CLI, in
parallel before printing; `--no-resolve` skips it), the daemon's `host.list` (lazily, once per
cache key).

**Rationale**: `ssh -G` applies first-match-wins, `Match`, canonicalisation and tokens exactly as the
connection will (research-m2 §Q6). It makes no network connection. A missing `-G` (very old ssh)
just means no target.

**Alternatives considered**: computing values in the parser (re-implementing ssh semantics);
resolving at connect time only (the list could not show where hosts go).

## R3 — Host states and failure classes

**Decision**: one classification function in the client, `divider_client::problem(&Error) ->
Problem {class, kind, message, fix}`, used by desktop, TUI (through the daemon) and CLI. Rules are
matched on `Error` variants and on the stderr tail that `Error::Ssh` already carries
(`ssh.rs:16-52`); the table is contracts/hosts.md "Failure classes". Classes:

| Class | Retries | Examples |
|---|---|---|
| `offline` | backoff | DNS failure, timeout, refused, no route, network unreachable, connection closed before auth |
| `sign_in` (kind `password`/`code`/`key`/`host_key`) | stop | a prompt the policy did not allow, `Permission denied (publickey…)`, unknown host key under no-prompt |
| `error` (fatal) | stop | host key changed, bad ssh config, unsupported platform, no host build |
| `error` (transient) | backoff | bootstrap or daemon failure, protocol error, anything unclassified |

The fix command is one line the owner can paste: e.g. `ssh vps` (sign in once in a terminal),
`ssh-copy-id vps`, `ssh-keygen -R vps.example.com` (only after checking the new key),
`ssh -G vps` (config error), `divider connect vps` (shows the full bootstrap error). Messages from
the host are sanitised (control characters removed, ≤ 300 characters).

States (data-model.md "HostState"): `idle` (not connected), `connecting`, `connected`,
`reconnecting {attempt, next_at}` (a connection existed this run), `offline {attempt, next_at}`
(none could be made since the app started), `sign_in {kind}`, `error {fatal}`.

**Rationale**: herdr's `! auth` / `! error` with a CLI fix (research-m2 §Q6) is exactly the owner's
ask; one classifier keeps the wording identical everywhere (constitution VII: one place per
concern). Stopping on authentication failures avoids account lockouts (fail2ban, `MaxAuthTries`).

**Alternatives considered**: free-form error strings (today; no fix, no retry policy); retrying
everything (lockouts, endless bootstrap failures).

## R4 — No prompts in the background: a prompt policy per connection

**Decision**: `ConnectOptions.prompts: PromptPolicy`:

| Policy | First attempt | Reconnects | Used by |
|---|---|---|---|
| `Always` | prompts | prompts | CLI commands in a terminal (today's behaviour) |
| `Initial` | prompts | cache only | desktop and TUI owner actions |
| `Never` | cache only | cache only | desktop background (startup, watchers) |
| `Unattended` | none, `BatchMode=yes` | same | daemon host links (R10) |

"Cache only": the askpass server answers a password prompt from the in-memory cache once per attempt
(unchanged rule) and answers every other prompt by refusing; the client records the refused prompt's
kind and the attempt ends with `Error::SignIn(kind)`. The supervisor then sets
`ConnectionState::SignIn {kind}` and stops retrying. `Client::retry_now(policy)` wakes the
supervisor for one attempt with that policy (desktop "Sign in" passes `Initial`, "Retry now"
passes `Never`). A desktop watcher that has no client yet (startup) connects with `Never` and
backoff; an owner action on a host whose client is in `SignIn` calls `retry_now(Initial)`.

**Rationale**: round 9 #5 forbids background prompts; round 4 #9 keeps passwords in memory while the
app runs, so reusing the cache silently is allowed and avoids needless "sign in" states after a
network blip. The CLI keeps prompting because a foreground command in a terminal is an owner action.

**Alternatives considered**: `BatchMode=yes` for every background attempt (would also disable the
remembered password, since askpass is not consulted in batch mode); a global "background" flag in
the desktop prompter (cannot tell the client to stop retrying, and the attempt would still fail
with an unclassified error).

## R5 — Retry intervals

**Decision**: the client supervisor's backoff becomes 250 ms for the first attempt (keeps spec 009's
fast reconnect after a handover and short blips), then 1 s, 2 s, 4 s … capped at 120 s; reset after
a successful connection. `ConnectionState::Reconnecting` gains `next_in` so views can show "next try
in 40 s". The desktop watcher uses the same schedule for first connections (replacing the fixed
30 s). Daemon host links use it too.

**Rationale**: herdr caps at 2 minutes (research-m2 §Q6); ten offline pinned hosts at 5 s would run
ten `ssh` processes every 5 s forever. "Retry now" covers the impatient case.

**Alternatives considered**: keep 5 s (wasteful, noisy logs on the remote sshd); jitter (one owner,
few hosts — no thundering herd).

## R6 — Desktop host preferences: `hosts.json`

**Decision**: next to `desktop.json` (`%APPDATA%\Divider\hosts.json`, `$XDG_CONFIG_HOME/divider/
hosts.json`), a small JSON file (data-model.md "HostPrefs"): per host address, `pinned`,
`last_used_ms`, and for pinned or recent hosts the cached session list of the last connection
(id, name, agent, project, cwd, last activity; ≤ 200 per host). Written atomically (temp file +
rename) at most every 10 s and at exit; unreadable → empty (like `Settings::parse`). No secrets, no
screen contents, no status messages (they may quote code or prompts).

**Rationale**: pins and recency must survive restarts (FR-009/FR-010); the cache is what herdr's
"dimmed cached state" needs (FR-011). A separate file keeps `Settings` a small `Copy` type.

**Alternatives considered**: storing pins in the daemon's `layout.set` (the desktop decides what to
connect to before any daemon is reachable); the OS keychain (no secrets here).

## R7 — Startup policy and "recently used"

**Decision**: used = the owner opened, attached or created a session on the host (desktop), stamped
in `last_used_ms`. At startup: `local` (always, unchanged spec 006/007 behaviour: reopen detached
local sessions), then every pinned host, then hosts used within 14 days, newest first, at most 10,
each watched with `PromptPolicy::Never`. WSL distros follow the same rule (booting a distro is
costly; spec 006 starts it on connect). Pinned hosts removed from ssh config stay listed as "not in
ssh config" until unpinned.

**Rationale**: round 9 #5 ("only pinned and recently used"); 14 days/10 hosts are conservative
bounds that cover a work fortnight without connecting to every host ever touched.

## R8 — Desktop attach picker: the palette component, scoped to a host

**Decision**: the picker is a gpui-kit `Command` overlay (the component the palette already uses,
`palette_view.rs`), titled with the host label and its state badge, with groups Needs you / Working
/ Done / Idle / Exited (sidebar order), rows as palette agent rows plus "open elsewhere" when
`attached > 0`, a filter field, and a footer with "Open all detached" and, when not connected, the
state and "Sign in"/"Retry now". Opened from the Hosts view row ("Attach…"), from a Hosts entry of
the palette (Enter on a host now opens its picker; "New terminal on <host>" stays as a command), and
from a cached row of an offline host. Choosing a session calls the existing `Workspace::open_row`
path (focus the pane if open, else `add_attached`).

**Rationale**: constitution III (reuse the palette's list, filter, keyboard handling and look);
DESIGN.md overlays rules already apply. "Reopen" disappears from rows (its job is the footer
action), so the Hosts row keeps two actions.

**Alternatives considered**: a new list dialog (second convention); opening sessions from the
sidebar only (the sidebar shows watched hosts only).

## R9 — Daemon host links reuse the spec 009 relay

**Decision**: a **host link** is spec 009's relay connection whose byte stream comes from a dialer
the daemon is given at start instead of a local endpoint. `divider-cli` (which links both
`divider-core` and `divider-client`) passes `divider_core::daemon::run` a closure
`dial(host: HostAddress) -> Future<io::Result<(read, write)>>` implemented with a new
`divider_client::dial(opts) -> (BoxRead, BoxWrite, ConnectReport)` — the existing transports and
bootstrap up to `DIVIDER1 PROXY`, returning the raw stream (no `Client`). `divider-core` keeps no
SSH code (constitution VII) and gains no dependency on `divider-client`.

`crates/divider-core/src/hostlink.rs` owns `links: map host → HostLink {relay, state, attempt,
next_at, problem, last_used}` and the cross-host helper records (R12). Links open on demand
(`session.create {on}`, `session.list {host}`, a request on a mapped id), reconnect with R5's
backoff while they carry live helpers, pending kills or attachments, and close after 10 minutes
without any. Mapped ids are allocated from the daemon's counter and kept for the daemon's life per
`(host, lineage, remote id)`, so the same local id resolves again after a reconnect (R15).

Differences from 009's instance relay: sessions are mapped only on demand (a host's sessions do not
flood A's `session.list`; only cross-host helpers appear there); records of helpers survive the
link; the dial is SSH/WSL; the far daemon may be any build that speaks protocol ≥ 1.

**Rationale**: 009 already forwards every session request, attachment, credit and status event
with end-to-end credit and no buffering (009 research R7); a second relay implementation would
duplicate ≈500 lines. One link per far host per daemon matches ADR-002 (one SSH per host).

**Alternatives considered**: the CLI dials B itself (needs keys and prompts in the agent's terminal,
and the helper relation would live nowhere); the desktop relays (works only while connected —
rejected in round 9 #8); core depending on `divider-client` (pulls process spawning and askpass into
the daemon crate's API surface for one call site).

## R10 — Credentials of a daemon link: unattended SSH

**Decision**: `PromptPolicy::Unattended` → `ssh -T -o BatchMode=yes -o ServerAliveInterval=15
-o ServerAliveCountMax=3 -o ConnectTimeout=20 -- <alias> sh -s`, with no `SSH_ASKPASS*` variables and
**`SSH_AUTH_SOCK` removed** from the child's environment. Keys come from A's `~/.ssh` and
`IdentityFile`; an agent only through `IdentityAgent` in A's ssh config (on Windows, Win32-OpenSSH's
default agent pipe is used when `SSH_AUTH_SOCK` is unset). `StrictHostKeyChecking` stays as the
owner configured it; in batch mode an unknown key fails (sign-in needed, kind `host_key`, fix
`ssh <alias>` on A once) and a changed key fails (error, fix `ssh-keygen -R`).

**Rationale**: round 9 #8 ("own configuration and keys"). A daemon started over SSH may inherit
`SSH_AUTH_SOCK` of a forwarded agent from the bootstrap connection; using it would make helpers work
only while the owner's client is connected — the option the owner rejected — and would let agents
on A use the owner's laptop keys. Removing it makes behaviour deterministic.

**Alternatives considered**: inheriting the environment (non-deterministic, forwards laptop keys);
a Divider-managed key per host (key management is spec 010 territory and needs owner setup anyway).

## R11 — Installing Divider on B from a daemon

**Decision**: bootstrap is unchanged (exact build, spec 002). When the client has no host bundle
directory (`divider-hosts/` next to the desktop binary; absent on servers) and B reports A's own
platform, the client streams `current_exe()` (the running `divider`, already the exact build).
Another platform with no installed copy of the build → `Error::NoHostBinary`, fix: "connect to B
once from the desktop app (it carries every platform's build), then retry". Typical case: the
desktop already installed the same build on both A and B, so nothing is transferred.

**Rationale**: smallest change that covers Linux→Linux and macOS→macOS; servers do not carry a
multi-platform bundle (disk, constitution VI).

## R12 — Cross-host helper model

**Decision** (data-model.md "RemoteHelper"):

1. `divider run --on B …` inside session S on A → `session.create {on: "B", parent: S, outlive,
   report, name, command, cwd?, cols, rows, hooks}` to A. The CLI sends no `cwd` unless `--cwd` was
   given (A's path means nothing on B); B then uses its default (home).
2. A validates (`on` parses as a host address; `grants` absent — else `KEYS_NOT_FORWARDED`; name
   unused on A), gets the link (deadline 60 s, else `HOST_UNREACHABLE` with the problem), and
   forwards `session.create` without `parent`/`grants`, with `origin: "<A label>/<S id> <S name>"`
   when B negotiated `hosts`.
3. B creates the session (B's name rule; `NAME_TAKEN` passes through). A maps B's id to local id L,
   stores `RemoteHelper {local: L, host, lineage, remote, parent: S, outlive, report,
   last_reported, reachable, kill_pending}`, and answers `SessionInfo` with `id: L`, `parent: S`,
   `remote: {host, id, lineage, reachable: true}`.
4. Status: the link holds one `status.subscribe` on B; events for helper ids drive A's report
   builder: effective state change to `done`/`blocked`/`error` or exit → A forwards
   `session.read {session: remote}` for the screen lines and builds spec 004's report text with an
   extra `host="B"` attribute, queued into S like a local report.
5. Ending: when S ends, every non-outlive helper of S gets `session.kill` forwarded; on failure
   `kill_pending` is set and retried on every reconnect until done or B reports the session gone.
6. Link loss: helpers stay listed with `reachable: false`; their attachments end with
   `session.detached {reason: "link"}`; forwarded waits answer `HOST_UNREACHABLE`; the CLI's `wait`
   retries every 5 s within its own timeout (agents keep "one wait per call" semantics). After
   reconnecting, A compares B's status snapshot with `last_reported` and reports once if it differs
   (intermediate states may be skipped — documented).
7. `wait --children` on A includes remote helpers; an unreachable helper counts as not finished.
8. Nested: a helper on B that runs `divider run` (no `--on`) becomes B's local helper (spec 004 on
   B); ending the top parent ends the chain hop by hop.

**Rationale**: the helper relation lives in the parent's daemon (where reports go and where the
parent's end is seen), B needs only to run a session; spec 009's forwarding gives read/send/keys/
wait/attach for free on the mapped id.

**Alternatives considered**: B owns the relation with a remote parent pointer (B cannot see the
parent end without a link back to A; cycles); A polls B (late reports, wasted traffic).

## R13 — Vault keys and cross-host helpers (spec 010)

**Decision**: cross-host helpers get no vault keys:

- Inheritance cannot apply: spec 010 binds a grant to a project = folder on one host (010 R4/R12);
  B's session never has A's project. Also A forwards `session.create` to B without `parent`, so B's
  inheritance path is never entered.
- `--key` with `--on` is refused by the CLI (exit 2) and `grants` with `on` by A's daemon
  (`KEYS_NOT_FORWARDED`): grants would pass through A's memory, and 010 FR-009 says values go only
  to the host running the session.
- A never forwards a `grants` field in any request on a host link.
- To give keys to work on B the owner starts that session on B directly (desktop/TUI/CLI with
  `--host B --key …`); 010 FR-009 forbids adding keys to a running session, so a helper started
  with `--on` stays keyless for life.
- `SessionInfo.keys` (names only) of B's session passes through unchanged (no values).

**Rationale**: matches the integrator's default rule; nothing is "better" without the owner, and
010 already forbids agents obtaining keys.

## R14 — Spec 009 interactions (assumed contract)

Assumptions on 009 (its documents are published but not implemented yet; noted in plan.md):

1. `relay.rs` can run over any `AsyncRead + AsyncWrite` pair after `hello`; 011 provides the dial.
   If 009's relay is bound to `ipc::connect`, 011's first task extracts the dial (T005).
2. `HelloResult.{capabilities, lineage}` exist; 011 adds capability `hosts`.
3. The handover header accepts optional top-level fields (010 adds `vault`); 011 adds `hosts`
   (remote helper records: local id, host, lineage, remote id, parent, flags, last reported state,
   kill_pending) and, in 009's prepare step, closes host links (kills and reaps their `ssh`
   processes) before the freeze. After the exec, links are re-dialled on demand; attachments
   through them were already ended with `reason: "link"` and clients reattach by the same local id.
4. Error codes 10–19 belong to 009 and 20–29 to 010; 011 uses 30–39.
5. When B answers a forwarded request with `HANDOVER` (10), A's link retries it itself after
   re-dialling, within the request's own deadline (A is the "client library" for that hop).
6. 009's rule "`session.create` with a relayed parent is refused" stays; 011 adds the reverse case
   (relayed child of a local parent) only through `on`.
7. Numbering: 009's text says files are spec "011" and ports "014"; under round 9's split files are
   012 and ports 015. No contract depends on it.

### R14 check against the merged code (T001, after 009 and 010 merged)

| Assumption | Merged code | 011 adjustment |
|---|---|---|
| Relay over any stream | `Relay::connect(instance, endpoint, …)` calls `ipc::connect` itself and maps **every** session of the other daemon into `session.list` and the status hub (instance mode) | T005 splits it: `Relay::over(read, write, …)` for any stream, plus a *link mode* used by host links — ids from a per-host table owned by `hostlink.rs` (stable across reconnects), no list ticker unless helpers exist, nothing added to `session.list` except cross-host helpers, `session.detached {reason: "link"}` and `HOST_UNREACHABLE` when the stream ends |
| `HelloResult.{capabilities, lineage}` | present (`rpc.rs`), `has()` and `same_sessions_as()` helpers | none; `Client::capabilities()` already exists (010, returns `Vec<String>`), 011 adds `lineage()` |
| Handover header optional fields, prepare step | `Header` takes `#[serde(default)]` fields (010 `vault`); there is no separate prepare hook: relays are stopped after the commit, just before the exec | `hosts` field added the same way; links are closed at the same point as relays (after the commit, before the exec): their `ssh` children are killed and reaped there. A failed exec continues serving and links redial on demand |
| Error codes | 009 uses 10–12, 010 uses 20–22 | 30–32 unchanged |
| `HANDOVER` (10) to send/wait | present (client `retrying`) | the link retries far `HANDOVER` answers once after redialling |
| Relayed `parent` refused | `create` looks the parent up in its own sessions only | unchanged |
| Vault over relays | 010 forwards `vault.grants`/`vault.revoke` to *instance* relays | host links never forward any `vault.*` method nor a `grants` field (R13) |
| Same-platform install source | `bootstrap::find_host_binary` already falls back to the running executable when the host's platform is the client's (spec 007) | T008's bootstrap part needs no code; a Unix test is added |

Problem types (`Problem`, `ProblemClass`, `SignInKind`) are wire types (`LinkInfo.problem`), so they
are defined once in `divider-proto` and re-exported by `divider-client` (the classifier `problem()`
stays in the client). The daemon's dial closure returns a classified `Problem` on failure, so the
daemon crate never sees SSH errors.

## R15 — TUI attach through its own daemon

**Decision**: the TUI calls `host.list` (the daemon machine's hosts, R1/R2, with link states and
problems) and `session.list {host}` (opens the link; returns B's own sessions — not B's
cross-host helpers — mapped to stable local ids, `remote` set). Opening a row attaches by local id
through the relay. `divider tui --host X` shows X's view of hosts (it is X's daemon that dials).
A link that needs sign-in shows `sign in needed — on <daemon host> run: ssh B` (from the problem's
fix); no prompt. Prefix key `a` opens the picker; `R` reconnects the TUI's own connection with
prompts allowed (`retry_now(Initial)`), the TUI's sign-in path for its own host.

**Rationale**: round 9 #8 already gives daemons links with their own keys; the TUI on a server has
no other credentials. One code path for agents and TUI.

## R16 — One row per session in the desktop

**Decision**: the desktop knows each connected host's `lineage` (009 hello). A row from host A with
`remote {lineage, id}` is hidden when a watched host has that lineage and lists that id; opening a
cross-host helper whose far host is not connected in the desktop attaches through A. In the roster,
a cross-host helper row's host label reads "B via A".

**Rationale**: FR-015; lineage is stable across handovers (009), alias names are not (A's alias for
B may differ from the desktop's).

## R17 — Badges in the Observatory look

**Decision** (DESIGN.md rules: one warm hue for "needs you", state by shape, no new colours):

| State | Mark | Label (muted unless noted) |
|---|---|---|
| connected | none | none (name at full brightness) |
| connecting / reconnecting | tracking arc | "Connecting…" / "Reconnecting · next try in 40 s" |
| offline | dashed ring (faint) | "Offline · next try in 1:20"; cached rows dimmed to the recency floor |
| sign-in needed | hollow ring + gpui-kit key icon | "Sign in needed (password / code / key / host key)" in text colour, action "Sign in" |
| error | × (error colour) | reason (≤ 1 line) + "Copy fix" |
| not connected | none | name at the recency floor |

Red-light is not used for hosts: it means an agent waits for the owner; a host needing sign-in is
shown in text colour with an action. Cached rows of offline hosts use the dashed ring, never their
last mark. The status line adds host problems: "5 hosts · 1 offline · 1 sign-in needed".

## R18 — Security notes

- Host addresses from agents (`--on`) and from the TUI pass `HostAddress::parse` (no empty name, no
  leading `-`) and are placed after `--` in the ssh argv (unchanged), so they cannot become options.
- `origin` is created by A's daemon (not by the caller), sanitised (control characters removed,
  ≤ 128 characters) and shown as plain text on B.
- Reports from B's helper are sanitised by A with spec 004's rules (B's screen is untrusted text).
- A daemon link gives an agent on A nothing it cannot already do (`ssh B` with the same keys,
  round 1 #14), and nothing it could not do through a forwarded agent before — less, since R10 drops
  forwarded agents.
- `hosts.json` holds no secrets; cached session metadata (names, project paths) is the owner's own.
- Fix commands are text shown and copied, never executed by Divider.

## Decisions taken while the owner was away

1. Startup connects: this computer + pinned + used in the last 14 days (≤ 10); WSL only when pinned
   or recent (R7).
2. Background = anything not started by an owner action; cached passwords may be reused silently,
   2FA never; sign-in-needed and fatal errors stop retries (R3, R4).
3. Backoff 250 ms, then 1 s doubling to 2 min, everywhere (client, desktop watcher, daemon links)
   (R5).
4. TUI reaches other hosts only through its daemon; no pinning in TUI or CLI (pins decide what the
   desktop connects to at startup) (R15).
5. Daemon links never prompt, drop forwarded agents, accept no new host keys (R10).
6. `run --on` installs A's own build on B only for the same platform (R11).
7. Cross-host helpers get no vault keys; `--key` + `--on` refused (R13).
8. Helper end on unreachable host: retried while A's daemon runs; if A's daemon dies without a
   handover, helpers stay on B labelled with their origin (R12).
9. Hosts are never shown in red-light (R17).
10. No "add host" wizard and no edits to the owner's ssh config in this spec (Tern has one; the
    owner keeps ssh config by hand today).
11. Only the user ssh config contributes aliases (R1).

## Decisions taken during implementation

1. Problem types live in `divider-proto` (wire format of `LinkInfo.problem`), re-exported by
   `divider-client`; the daemon's dial closure returns an already classified `Problem` (R14 check).
2. Host links reuse the relay in a *link mode* rather than a second relay: same forwarding, routes
   and credit; ids come from a per-host table that outlives each connection (R14 check).
3. Links are closed together with instance relays after the handover commit (009 has no separate
   prepare hook); a failed exec keeps serving and links redial on demand.
4. Stderr fixtures (T002) exist for the rows that match `ssh` output (2–7), each from OpenSSH 9.6
   on the dev VPS (throwaway sshd: changed and unknown host key, refused key, bad option, DNS,
   refused port, unroutable address) and as Win32-OpenSSH text (same OpenSSH messages, CRLF,
   Windows paths, `No such host is known.`); rows 1 and 8–11 match error variants, not text, and
   are tested with constructed errors.
5. A password or code typed during an owner action that ssh then rejects ("Permission denied")
   ends the attempt as sign-in needed of that kind under `Initial`/`Never` (row 4's "no prompt
   was asked" condition); under `Always` (CLI) ssh's own text is kept.
6. `AttachEvent::Unreachable` (new) tells clients an attachment ended with `reason: "link"`;
   `Client::attach_at(…, last_seq)` and `Attachment::position()` give exact resume (FR-014).
7. An attach on a mapped id whose link is down answers `HOST_UNREACHABLE` at once and starts a
   redial; other forwarded requests wait up to 10 s. Clients retry the attach (CLI every 5 s; TUI
   and desktop on click).
8. A fatal link problem stops automatic redials, including the redials helpers would ask for,
   until a new request arrives. Non-fatal problems keep retrying while a request waits (up to its
   deadline) or while helpers exist.
9. After a reconnect, the helper's report is decided from the first list: the exit report wins,
   otherwise the current reportable state if it differs from the last report (at most one).
10. The far daemon restarting without a handover (new lineage) drops that host's helper records
    (their sessions are gone); mapped non-helper ids answer `NO_SUCH_SESSION`.
11. `origin` is set through `Session::set_origin` after spawning, so the session `Spawn` struct
    (and its test literals) stays unchanged. The daemon's own label is the machine's `hostname`
    (`%COMPUTERNAME%` on Windows).
12. TUI (T019/T024/T034): space key `HOST:project` for other hosts' sessions (helpers stay in
    their parent's space); sessions opened from another host are kept in a `foreign` map while
    shown and are not restored after a TUI restart; the step-2 list loads once on entry; typed
    keys in an unreachable pane are dropped (Enter or a click reattaches); hosts never use the
    red-light colour.
13. Desktop (T011–T018, T023, T025, T033): the startup, picker, prefs and state decisions live in
    platform-independent modules (`hosts_flow.rs`, `hostprefs.rs`, `roster.rs`, `remote.rs`) and
    are unit-tested there. GPUI cannot be built on the Linux host, so the "headless" tests of
    T018/T025 are these model tests. "Next try in" uses "N s" under a minute, "M:SS" above. A
    client's `Disconnected` shows as `Error` with no next attempt. Cross-host helpers are not
    cached in hosts.json. `reopen` runs only at startup.
14. Windows build (T037): the handover-only `HostLinks` methods are `cfg(unix)` like the
    handover itself; the desktop's roster-key accessor is `Workspace::shown_keys` (it clashed with
    the `Keys…` action `open_keys`).
15. E2E (T032): OpenSSH reads `~/.ssh/config` from the passwd entry, not `$HOME`, so home `a`
    gets an `ssh` wrapper on its PATH that adds `-F $HOME/.ssh/config`. The link outage is 25 s
    of repeated kills (the helper finishes inside it), not 60 s; "no prompt" is an `SSH_ASKPASS`
    sentinel in `a`'s login environment plus a passphrase-protected host `c` that must end in
    exit 12. `v2::streams_flow_yield_to_terminals_and_cancel` (spec 009 SC-004 timing) can fail
    when the whole e2e suite runs in parallel; it passes alone.
