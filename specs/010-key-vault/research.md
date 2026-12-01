# Research: Key Vault (spec 010)

Phase 0 of the plan. Background research, prior art and ranked risks are in
`docs/research-vault.md`; owner answers in `docs/decisions.md` round 10. This file records the
decisions the plan rests on (Decision / Rationale / Alternatives), the decisions taken while the
owner was away, the contract assumed from spec 009, and the residual risks. Facts about the
current code were read in this worktree on 2026-12-01; facts not checked are marked
[UNVERIFIED].

## Current code that the design reuses

- `session.create` → `Server::create` (`crates/divider-core/src/server.rs`) builds the session
  environment as `Vec<(String, String)>` (hooks, `PATH`, `DIVIDER_SOCKET`) and passes it in
  `Spawn.env`; nothing else in the daemon sees it. Grants add pairs to that vector.
- `CreateOptions` (`crates/divider-proto/src/rpc.rs`) is `#[non_exhaustive]` and already carries
  `parent`/`outlive`/`report`; the helper relation (spec 004) is resolved in `Server::create`.
- `SessionInfo.project` is computed by `session::project_of`: nearest ancestor holding `.git`
  (directory or a worktree's file), else the directory itself.
- Neither `CreateParams` nor `CreateOptions` rejects unknown fields; an older daemon would silently
  ignore a new `grants` field. → clients must gate on a declared capability (R11).
- The daemon logs with `log!` (stderr → `~/.divider/log/daemon-<instance>.log`); request params are
  not logged today. `save_live` writes only the session count.
- The daemon runs a tokio multi-thread runtime; the proxy fits as tokio tasks.
- `hyper 1.13`, `hyper-util`, `rustls 0.23` (ring), `tokio-rustls 0.26`, `rustls-native-certs 0.8`,
  `zeroize`, `base64`, `sha2`, `uuid`, `getrandom` are already in `Cargo.lock` (desktop and client
  trees); `divider-core` uses none of the TLS/HTTP ones yet. `age` and `rcgen` are new.
- `divider keys` already exists (spec 004: press keys in a session); the vault surface is therefore
  `divider vault …` and the grant flag is `--key` on `new`/`run`.
- The TUI opens new tabs with `cwd` = the space's project (`tui/app.rs::create`); the desktop
  creates sessions without a `cwd` today (`remote.rs`).

## R1 — Where the vault lives and who decrypts it

**Decision**: one vault file per user per machine at `<config>/vault.json` (`%APPDATA%\Divider\` on
Windows, `$XDG_CONFIG_HOME/divider/` else `~/.config/divider/`), decrypted only inside the Divider
program that opens it: the desktop app, or the `divider` CLI/TUI. The "host vault" of round 10 is
simply this file on a server, opened by the TUI/CLI running there. Daemons never read vault files;
they receive only the keys picked for a session, inside `session.create`.

**Rationale**: one rule covers the owner's computer and the TUI-only host; the daemon stays free of
the vault format, the master password and the KDF; a remote TUI (`divider tui --host vps`) uses
the vault of the machine it runs on, like the desktop. The desktop and the CLI on the owner's
computer share the file, so keys are entered once.

**Alternatives**: unlocking the host vault into daemon memory (research §1) — the daemon would hold
every key of the host vault instead of the granted ones, and needs an unlock RPC carrying the
password; a separate host-vault format — a second convention.

## R2 — Vault file format (team-ready)

**Decision**: a JSON envelope with age-encrypted parts (contracts/vault-file.md):

- `identities[]`: the owner's age X25519 identity, encrypted with an age scrypt passphrase
  recipient (the master password), plus its public recipient string.
- `projects[]`: `{id, blob}` where `blob` is an age file (armored) encrypted to the project's
  recipient list (v1: the owner's recipient). The blob holds the project's name, locations and
  items.
- `generation`: a counter incremented on every write (concurrent-edit detection).

Changing the password re-encrypts only the identity. A later team server adds recipients to a
project blob (age wraps the file key once per recipient), which is the "data key wrapped to each
member" model of Phase and SOPS — no migration of v1 files.

**Rationale**: age is a reviewed, small format with exactly the recipient model the owner asked
for (round 10 #7); the envelope keeps names, folders and domains inside ciphertext (FR-003) and
leaks only the number and sizes of projects.

**Alternatives**: one age file for the whole vault — adding a team member to one project would
expose all projects; custom ChaCha20-Poly1305 + Argon2id — more code and no recipient model;
OS keystore — does not exist on headless servers (research §1) and the owner chose "always the
master password" (round 10 #3).

**KDF**: age's scrypt recipient with work factor 2^18 (≈ 0.5–1 s on a desktop CPU [UNVERIFIED
on the owner's machine]; SC-003 bounds it to 0.3–3 s and a test measures it). Argon2id (research)
is not available inside age; scrypt is memory-hard too and keeps one standard format.

## R3 — Concurrent edits and damage

**Decision**: every write takes an exclusive lock on `vault.json.lock` (`File::try_lock`, retried
for up to 5 s, as spec 007 uses), re-reads the file, and if `generation` changed since the program
loaded it, reloads before applying the single edit; then writes `vault.json.tmp`, fsyncs, renames
the current file to `vault.json.bak`, renames the temp file into place. On a parse or decrypt
failure of `vault.json`, programs offer `vault.json.bak`.

**Rationale**: the desktop and CLI share the file (R1); the edit is re-applied on fresh data so
neither overwrites the other (FR-008); the `.bak` keeps the last good copy.

**Alternatives**: merge by item — unnecessary when edits are serialised and re-applied.

## R4 — Projects and matching

**Decision**: a project location is `(host address, absolute folder)`. The client chooses the
folder when the project is created, normalised by the host through `vault.resolve` (returns the
host's `project_of` of the canonical path and, for a linked worktree, its main repository folder).
At `session.create` the daemon accepts a grant only if the session's project equals the grant's
`project`, or the session's project is a linked git worktree whose main repository folder equals
it (`.git` file → `gitdir:` → `commondir` → parent of the common dir).

**Rationale**: round 10 #6 says "repository folder on a given host"; linked worktrees are the same
repository (ADR-008 plans a worktree per task), nested independent repositories are not. Enforcing it
in the daemon (FR-010) means a buggy or malicious client cannot hand project A's keys to project B.

**Alternatives**: normalised git remote (research §3) — the owner chose folder per host; prefix
match on the path — would include nested independent repositories.

## R5 — Placeholders

**Decision**: per grant, `prefix + random`, where `prefix` is the real value's leading run up to and
including the last `-` or `_` within its first 12 characters (e.g. `sk-ant-`, `ghp_`, `xoxb-`,
`github_pat_` is cut to `github_`), and `random` is base62 from the OS RNG filling the real value's
length, with at least 32 random characters (so the placeholder can be longer than a short value).
Helpers that inherit a grant share its placeholder.

**Rationale**: client libraries that check a key's prefix or length accept it (FR-011); 32 base62
characters (≈ 190 bits) cannot be guessed; the leaked information (service prefix, length) is
public format information. Per-grant placeholders mean a placeholder only works through the proxy
of the sessions that hold that grant.

**Alternatives**: a fixed `DIVIDER_PLACEHOLDER_x` — breaks SDKs that validate prefixes; the real
value's full format with only the secret part random — impossible to know in general.

## R6 — The session proxy

**Decision**: a minimal forward proxy inside `dividerd`, one loopback listener per session that holds
at least one hidden grant (`127.0.0.1:<ephemeral>`), built on `hyper` 1 (HTTP/1.1 server and
client, upgrades), `tokio-rustls`/`rustls` (ring provider) and `rcgen`. Behaviour (contracts/proxy.md):

- Accepts only `CONNECT host:port`. Other request forms get `405`.
- If `host:port` matches an allowed-domain pattern of any hidden grant of the session → terminate
  TLS with a leaf certificate minted by the daemon CA (ALPN `http/1.1` only), open a verified TLS
  connection upstream, and process requests one by one. Otherwise → blind TCP tunnel (no
  inspection, FR-015).
- In an inspected request, for every grant whose placeholder occurs in a header value: if the host
  is allowed for that grant, the method is allowed (when restricted) and the header is the allowed
  one (when restricted), replace it; otherwise refuse the whole request with `403` and an audit
  entry. Bodies and URLs are not touched.
- When a request carried a real value: force `Accept-Encoding: identity` and scrub the response
  (R7). `Upgrade` (WebSocket) handshakes are processed the same way, then bytes are relayed raw.
- Upstream: system trust roots (`rustls-native-certs`), SNI = requested host, no fallback to
  unverified TLS, the daemon CA never in the upstream root store (FR-017). Direct connection; a
  proxy configured in the daemon's own environment is not chained (limitation, documented).

**Rationale**: hidden mode needs only header rewriting (research §2 design B); a small proxy on
crates already in the lockfile is easier to audit than a MITM framework; per-session listeners give
audit attribution and keep each session's grants separate; blind tunnels for everything else keep
pinned-certificate tools and the agent's own model traffic working untouched.

**Alternatives**: `hudsucker` 0.25 — a framework with its own CA handling and HTTP/2 we do not
need; larger. One shared proxy with per-session credentials in the proxy URL — needs proxy auth
support in every client (Node's env proxy support for credentials is [UNVERIFIED]) and adds nothing
against same-uid attackers, which are out of scope; listeners per session are cheap. HTTP/2 on the
client side — gRPC would work, but doubles the code paths; gRPC keys use env mode (FR-022).
Linux netns/nftables jail — strong but Linux-only and needs privileges; out of scope (spec
Assumptions).

**Proxy authentication**: none. The listener is loopback-only; replacements require the per-grant
placeholder, which only processes of the owner's uid can read (from the session environment).
Other local users can use the listener only as a blind relay to the internet, which gives them
nothing they lack.

## R7 — Response scrubbing

**Decision**: for responses to requests that carried a real value, replace each such value with
its placeholder in response headers and in the body when it is not content-encoded, streaming:
after each chunk, emit everything except the longest suffix that is a proper prefix of some value
being scrubbed; hold that suffix for the next chunk (flush at end of body). Compressed bodies
(despite `identity` being asked) pass unscrubbed and are counted in the audit entry.

**Rationale**: echo endpoints on allowed hosts are a known leak (tokenizer, varlock); the hold-back
is usually zero bytes, so streamed model responses are not delayed (SC-006).

**Alternatives**: buffer whole bodies — breaks streaming; skip scrubbing — leaves echo endpoints open.

## R8 — Certificate authority and trust variables

**Decision**: each daemon creates an ECDSA P-256 CA in memory at the first hidden grant (validity
10 years from one hour before creation: a daemon can run for months, and an expiring CA would break
every hidden key at once; the key never leaves memory and dies with the daemon or its handover
successor, so a long validity adds no exposure), mints leaf certificates per
host on demand (24 h, cached in memory). Public files, written once per CA under the
version-independent directory `~/.divider/run/vault/` (directory 0700, files 0644):
`ca-<sha256-16>.pem` (CA only) and `bundle-<sha256-16>.pem` (host trust roots from
`rustls-native-certs` + the CA). A daemon deletes its CA files when it exits cleanly with no
session referencing them; there is no age-based cleanup (another daemon's long-lived CA files must
survive, and stale public certificates are harmless).

Variables set in a session with at least one hidden grant (contracts/proxy.md lists the exact
set): `HTTPS_PROXY`/`https_proxy`, `NO_PROXY`/`no_proxy` (`localhost,127.0.0.1,::1`),
`NODE_USE_ENV_PROXY=1`; full bundle in `SSL_CERT_FILE`, `CURL_CA_BUNDLE`, `REQUESTS_CA_BUNDLE`,
`GIT_SSL_CAINFO`, `CARGO_HTTP_CAINFO`, `PIP_CERT`, `AWS_CA_BUNDLE`; CA only in
`NODE_EXTRA_CA_CERTS`, `DENO_CERT`.

**Rationale**: the httpjail trust list (research §2) plus Node's opt-in flag; replacement variables
need the full bundle or every other site would fail; the CA private key never leaves memory
(FR-017); a version-independent path keeps session environments valid across a handover.

**Alternatives**: installing the CA in the system store — rejected (risk 7); per-session CA — more
key generation for no gain since each listener only serves its session's grants.

**Known gaps** (documented for the owner, FR-022): Go on macOS and Windows Schannel-based tools
(e.g. `curl.exe` shipped with Windows, PowerShell) ignore these variables [UNVERIFIED for
`curl.exe` with `CURL_CA_BUNDLE`] — they fail TLS to allowed hosts (never leak); clients that ignore
`HTTPS_PROXY` send the placeholder directly and fail auth; owner shell startup files that reset
these variables have the same effect (quickstart has a check).

## R9 — Host-side memory hygiene

**Decision**: grant values live in a `Secret` type (`zeroize` on drop, `Debug`/`Display` print
`***`, no `Serialize` except into the handover header field). On Linux the daemon calls
`prctl(PR_SET_DUMPABLE, 0)` at start (and again after a handover exec, since `execve` resets it),
which blocks same-uid ptrace and `/proc/<pid>/mem`, and disables core dumps; on macOS
`setrlimit(RLIMIT_CORE, 0)`. Secret buffers are allocated once and `mlock`ed best-effort (a failure
is logged once without data). Values never pass through `log!`.

**Rationale**: FR-023 asks for "no swap or dumps where the platform allows"; these are one-call
platform features. They do not make same-uid attackers in scope (FR-021).

**Alternatives**: `mlockall` — locks the whole daemon including session ring buffers (MBs per
session); `secrecy` crate — `zeroize` plus a newtype is all we use.

## R10 — Grants in the protocol

**Decision**: `session.create` gains `grants: [Grant]` (in `CreateOptions`), each carrying the
value. There is no separate "upload" call. New methods: `vault.grants`, `vault.revoke`,
`vault.audit`, `vault.resolve`. `SessionInfo.keys` lists `{name, env, mode, source}`. Error codes
20–22 (contracts/rpc.md), leaving 10–19 to spec 009.

**Rationale**: one call is atomic — a failed create leaves no orphan value in the daemon; values go
only to the daemon creating the session (FR-009). The transport is already encrypted (SSH, or local
IPC restricted to the user).

**Alternatives**: `secrets.grant` + reference by name (research §3) — two calls and an orphan
lifetime to manage.

## R11 — Capability gating

**Decision**: the daemon declares the capability `vault` in the spec 009 `hello` capability list;
`divider-client` refuses to send `grants` to a daemon without it (error "host's Divider is too old
for keys; update it"), because older daemons ignore unknown fields (see Current code).

## R12 — Helpers

**Decision**: when `session.create` has a `parent`, the daemon computes the child's project; if it
equals the parent's project (R4 rule), the child shares every hidden grant of the parent (same grant
object, same placeholder, its own proxy listener); env grants are never inherited. Explicit grants
in the same call are added (they need the owner's vault password on a terminal, contracts/ux.md). A
grant's lifetime is the union of the sessions sharing it; revoking it affects all of them (FR-025).

## R13 — Handover

**Decision**: the vault adds an optional `vault` field (format 1) to spec 009's handover header
(contracts/handover.md): the CA (key + certificate), every grant with value and placeholder, the
session ids sharing it, counters, and the inherited descriptors — per-session proxy listeners and
the socket pairs of open blind tunnels. In 009's prepare step the vault stops accepting on its
listeners (connections wait in the kernel backlog), pauses tunnels after flushing what they read,
gives inspected connections up to 2 s to finish the request in progress and closes the rest. The
new build proves it can take the keys by listing `vault` in the new optional `capabilities` of
`daemon.handover`; without it, A refuses while grants are live. On abort, listeners and tunnels
resume. Spec 009 as merged writes its memory file with `memfd_create` (Linux) and an unlinked
`shm_open` object (macOS), so the vault part rides that file on both platforms (T003).

**Rationale**: 009 re-executes in place, so descriptors survive by inheritance and the state
travels in memory; listener fds keep the `HTTPS_PROXY` port in every session environment valid;
tunnels are just two sockets, so the agent's own model traffic (usually tunnelled) is not cut —
sessions with hidden keys stay no worse than sessions without; TLS state of inspected connections
cannot move, so a short bounded drain is the honest option, and 2 s keeps 009's handover target
(< 3 s) in reach. The tunnel copy loop is written by hand (not `tokio::io::copy_bidirectional`),
so that it can stop with its buffer flushed.

## R14 — Audit logs

**Decision**: JSONL, mode 0600, rotated at 10 MB to `.1`. Host: `~/.divider/state/vault-audit.jsonl`
(shared by instances; written with `O_APPEND`, one line per write). Owner's computer:
`<config>/vault-audit.jsonl`. Use entries are written per request (host, method, status), never the
path, query, headers, values or placeholders. `vault.audit` returns the newest entries.

## R15 — `.env` import and domain hints

**Decision**: parser for `KEY=VALUE` lines with optional `export `, `#` comments, single quotes
(literal), double quotes (`\n`, `\"`, `\\` escapes, may span lines), unquoted values trimmed and cut
at ` #`; `${…}` kept literally with a warning; invalid names reported. A built-in hint table (about
a dozen common services, e.g. `OPENAI_API_KEY` → `api.openai.com`, `ANTHROPIC_API_KEY` →
`api.anthropic.com`, `GITHUB_TOKEN`/`GH_TOKEN` → `api.github.com`) suggests domains; the owner
confirms. Entries without domains are imported as hidden + "needs domains".

## R16 — Password entry in the CLI and TUI

**Decision**: the CLI reads the password with echo off from the controlling terminal using
`crossterm` (already a dependency) raw mode; no terminal → refuse (exit 2). The TUI prompts in its
own prompt line with masked input. No `--password` flag, no environment variable, no stdin pipe
(FR-033). The recovery key is entered the same way and printed only to a terminal (never in JSON
output); on a server, recovery of the host vault is `divider vault recover`.

**Alternatives**: `rpassword` — a new dependency for what `crossterm` already does.

## R17 — Crates (constitution III)

| Crate | Where | Why not std / existing |
|---|---|---|
| `age` 0.11+ (x25519, scrypt, armor) | `divider-client` | the recipient format the owner asked for (R2); no std crypto |
| `rcgen` | `divider-core` | minting CA and leaf certificates; nothing in the tree does X.509 generation |
| `hyper`, `hyper-util`, `tokio-rustls`, `rustls` (ring), `rustls-native-certs` | `divider-core` | already in the lockfile (desktop tree); hand-written HTTP/TLS would be riskier |
| `zeroize` | `divider-proto` | already in the lockfile; wiping secret buffers |

`ring` (not `aws-lc-rs`) keeps the static musl build free of a C++/CMake toolchain. Binary growth
of the musl `divider` was expected at 2–4 MB; T043 measured it (stripped release, `cargo zigbuild`,
baseline = artifacts/002 before 010):

| Target | Before | After | Growth |
|---|---:|---:|---:|
| `x86_64-unknown-linux-musl` | 7,159,352 B | 11,054,424 B | +3,895,072 B (+3.71 MiB, +54 %) |
| `aarch64-unknown-linux-musl` | 6,249,480 B | 9,549,528 B | +3,300,048 B (+3.15 MiB, +53 %) |

Inside the 4 MB bound, so no owner decision is needed. Cause: the TLS/HTTP stack linked into the
daemon for the first time (rustls + ring, hyper/hyper-util, tokio-rustls, rustls-native-certs),
rcgen for the CA, and age (x25519, scrypt, armor) for the client vault.

## Decisions taken while the owner was away

The owner is reachable only through the integrator; these were decided conservatively:

1. Vault decrypted only in the client program; host vault = the same file on the server (R1).
2. Project host = Divider host address; linked worktrees match their main folder (R4).
3. Grants are copies taken at session start; editing a key does not touch running sessions; keys
   cannot be added to a running session (env cannot change after start).
4. Locking the vault (idle 15 min, app exit) never revokes live grants (keeps work running,
   constitution I); explicit revoke and session end do.
5. Recovery (owner's promise, relayed by the integrator, replaces the first draft's "no recovery
   code"): the recovery key is the vault's age X25519 identity in its standard Bech32 form
   (`AGE-SECRET-KEY-1…`, checksummed), shown in groups of 6 at creation and on demand after the
   password is typed again, confirmed by typing 3 random groups back, never stored in plaintext.
   Recovery = recovery key + vault file (current or backup) → new password. Bech32 rather than a
   word list: no new dependency or word list to ship, and the checksum catches typos; because it
   *is* the identity, no second secret exists in the file. Replacing it (password required)
   re-encrypts every project blob to a new identity; older backups still open with the old key.
   Creation also offers an encrypted backup copy of the vault file.
6. Headers only; no URL/body injection; HTTP/1.1 only; no upstream proxy chaining; no path rules
   (methods and one header are the narrowing rules).
7. Requests that misuse a placeholder (wrong method/header, inspected host not allowed for it) are
   refused with 403 rather than forwarded with the useless placeholder: clearer for the agent, and
   recorded.
8. Inspected (allowed-domain) connections get 2 s at handover, then close; tunnels survive; a
   handover to a build that does not declare `vault` is refused while grants are live.
9. No screen redaction of env values in v1: by the time a value is on screen it is already in the
   model's context (research §2); redaction would add a false sense of safety and touches exact
   resume.
10. No Claude-specific sandbox `mask` integration in v1; Divider's proxy works for every agent.
11. Audit logs hold key names (not secret) and never values, placeholders, paths or headers.
12. `divider run --key` inside a session asks for the vault password on a terminal; without one it
    is refused. Helpers get keys only by inheritance.
13. The TUI picks keys, unlocks, shows and revokes grants; key management on a server is done with
    `divider vault` (runs in any TUI tab). Full management UI is in the desktop.
14. `CLAUDE_CODE_OAUTH_TOKEN` is a reserved variable name: storing and proxying an agent CLI's own
    OAuth login would break constitution IV; API keys (e.g. `ANTHROPIC_API_KEY`) are allowed.
15. The daemon CA is valid for 10 years (R8): an expiring CA in a months-old daemon would break
    every hidden key at once; its key never leaves memory.
16. Principle I: the owner accepted the exception (`docs/decisions.md` round 10, last line); plan.md
    references it in the Constitution Check and Complexity Tracking; recorded as ADR-021 (T044;
    spec 009 holds ADR-020). No constitution amendment.

## Dependency on spec 009 (confirmed contract)

The first draft of this plan assumed a generic section/veto API (A1–A8). Spec 009's documents were
published on 2026-12-01 while this plan was written; contracts/handover.md now maps every point to
the published 009 contract (P1–P9): capability list in `hello`; exec-in-place handover with
inherited descriptors and an anonymous memory file whose header gets the optional `vault` field;
`--check-handover` validates it; `daemon.handover` gains optional `capabilities`; relay
forwarding gains `vault.grants`/`vault.revoke`; codes 20–22 do not collide with 009's 10–12.
Spec 009's agent was told about the macOS memory file and the extension points. T003 re-reads
009 at implementation time in case it changed.

## Residual risks (ranked)

1. **False sense of security** — mitigated by FR-019–FR-022 wording in every surface and the guide.
2. **Same-uid processes** read session environments and possibly daemon memory — out of scope,
   stated (FR-021); `PR_SET_DUMPABLE` raises the bar on Linux only.
3. **Compatibility gaps** push keys to env mode (R8 gaps, HTTP/2-only clients, gRPC).
4. **Misuse through the proxy** — the agent can still use the key's full power; methods and header
   rules narrow it; audit makes it visible.
5. **Echo endpoints** with compressed bodies escape scrubbing (identity is requested).
6. **Handover cuts long requests to allowed domains** after 2 s; agents typically retry.
7. **009 contract drift** (P1–P9) — T003 re-checked 009 as merged; differences are recorded in
   contracts/handover.md and "Decisions taken during implementation" below.
8. **Recovery key exposure or loss** — anyone with the key and a copy of the vault file can open
   it; the UI says to keep it offline and lets the owner replace it (older backups still open with
   the old key). Losing both password and recovery key means re-issuing keys at their services.

## Decisions taken during implementation

(Owner reachable only through the integrator; recorded as they were taken.)

1. **T003 — 009 as merged vs this plan.** P1, P2, P7, P9 unchanged. P3: prepare = `Phase::Paused`,
   the vault drains right after it and before `freeze_all`; resume on the same failure path and
   after a failed exec. P4: 009's macOS memory file is an unlinked `shm_open` object (009
   decision 7), so the vault rides 009's file everywhere; the separate macOS shm object of T033 is
   dropped. P5: the hook is `Header::fds()`. P6: 009's checker inherits only the memory file, so it
   cannot check descriptors; the vault check validates the field and fd numbers, and B `fstat`s
   every vault fd at restore. P8: relayed `vault.grants`/`vault.revoke` are answered by querying
   each relay that announced `vault` and merging (ids mapped through the relay's id table).
2. **Windows C toolchain.** ring (rustls, rcgen) needs a C compiler for `*-pc-windows-msvc`;
   the VPS has no clang-cl. `scripts/zig-cc-msvc` + `scripts/zig-ar` make `zig cc`/`zig lib` the
   compiler/archiver under `scripts/xwin.sh` (dashed `CC_<triple>` vars, `-fno-sanitize=undefined`);
   the divider-core test binary links for x86_64 and aarch64. ring kept (no pure-Rust provider).
3. **IDNA.** No IDNA crate: non-ASCII domain patterns are refused with "enter the xn-- form".
4. **`vault status` key counts** would need the password (counts live inside the encrypted
   blobs); status shows the project count only, leaking nothing more than the envelope.
5. **Recovery key groups**: the identity string without its hyphens in groups of 6; input is
   normalised (spaces/hyphens/case) and the `AGE-SECRET-KEY-1` prefix restored before parsing.
6. **CA subject** ends with the daemon lineage (stable across handovers), so the successor
   rebuilds the same issuer from the handed-over key; leaves are re-minted.
7. **CA file cleanup**: the daemon's own `ca-<fp>.pem`/`bundle-<fp>.pem` are removed when
   `serve` returns (the daemon exits); a handover `exec`s before that point, so the successor
   keeps them. Killed daemons leave them (public, harmless, R8).
8. **SC-006** asserted (≤ 50 ms p95) in optimised builds; debug builds measured 52 ms and use a
   250 ms sanity bound. Release run on the VPS (aarch64, `cargo test --release`): p95 added
   connect latency **3.3 ms** over 100 connections. A first release run gave a steady 43.5 ms:
   the test TLS service had Nagle on, so the first proxied request waited ~40 ms for a delayed
   ACK (direct requests did not). The test service now sets `TCP_NODELAY` as production HTTPS
   servers (nginx, CDNs) do; an upstream with Nagle on may still add ~40 ms to the first
   request of a proxied connection (residual, still inside SC-006).
9. **SC-003** measured: unlock with scrypt 2^18 takes 0.65 s on the VPS. scrypt/salsa20/pbkdf2/
   sha2 are built with `opt-level = 3` in the dev profile so debug builds stay usable.
10. `session.create` with `grants` answers parse errors with a fixed message (never the request).
11. **Idle keep-alive (contracts/proxy.md)**: an inspected client connection with no byte in
    either direction for 90 s is shut down gracefully. Activity-based, so a response that stays
    silent for 90 s is cut too (conservative; agents retry).
12. **Session environment**: the daemon's copies of env values and placeholders are zeroized
    right after the spawn (portable-pty's own `CommandBuilder` copies are dropped unwiped).
13. **Recovery key on screen**: `vault init` and `vault recovery-key` need stdout to be a
    terminal; after the owner presses Enter the screen and scrollback are cleared, then 3 random
    groups are asked. A wrong group in `init` deletes the just-written file ("init not
    finished"). `recovery-key --new` replaces first, then asks for the groups up to 3 rounds and
    otherwise tells the owner to show the key again.
14. **Client audit, one entry per command**: `project add`/`project rm` record `add`/`delete`
    with the project name and no key; read-only `list`/`projects` record `unlock`; `status`,
    `grants` and `audit` record nothing locally (the host logs revocations). `init` also records
    the optional backup. The TUI records `revoke` per revoked key.
15. **`--key` folder**: without `--cwd`, local sessions start in the current folder; remote ones
    in the home folder's project (`vault.resolve("~")`). `vault project add` on a remote host
    requires `--path`. Host addresses are normalised (`HostAddress`) before the location lookup.
16. **`vault recover --file`**: the backup is recovered in a sibling temporary file and only then
    put in place, so a wrong recovery key changes nothing.
17. **End-to-end TLS service**: the CLI tests use `127.0.0.2` for the allowed domain (loopback,
    yet not matched by the sessions' `NO_PROXY`; `*.localhost` is matched by curl and requests)
    and `127.0.0.3` for a tunnelled one; the test daemons trust the test root through
    `SSL_CERT_FILE` (rustls-native-certs). T036 calls `daemon.handover` directly with a fake
    newer installed build whose capabilities omit `vault`.
18. **Security fix — Host pinning (T046).** A request that carries a placeholder must name the
    CONNECT host in its `Host` header (or absolute target); anything else is refused with 403
    `host` and audited. Without it, a client could open an inspected tunnel to an allowed domain
    and steer the request elsewhere by Host routing at a shared front end.
19. **Security fix — in-session handover (T046).** `daemon.handover` asked for by a process in the
    daemon's own tree (peer credentials of the socket) is refused while keys are live, whatever
    capabilities it declares: an agent inside a session could otherwise exec a build of its
    choosing that takes the keys over. Handover from outside (the installer, the owner's
    terminal) works as before.
20. **Desktop choices.** `Print…` on the recovery sheet switches the sheet to a printable layout
    (dark on white, numbered groups, the "never saved to a file" note) for a screen print or
    copying by hand; GPUI has no print API and the key is never written to a file for a print
    spooler. In `New session in project…`, a project location on a host that is not connected counts
    as offline (shown, not pickable) rather than being connected on demand. Closing the create
    dialog before `Create vault` deletes the just-written file when it is still empty
    (generation 1, no projects), so the next start offers creation again.
21. **macOS cross-build.** rustls-native-certs links Security and CoreFoundation on macOS, which
    `cargo zigbuild` on Linux cannot find (no Apple SDK). `scripts/macos-sdk-stubs.sh` writes
    text stubs (`.tbd`) of both frameworks from the extern items of the locked
    security-framework-sys/core-foundation-sys sources; build with
    `SDKROOT="$(scripts/macos-sdk-stubs.sh)" MACOSX_DEPLOYMENT_TARGET=13.0 cargo zigbuild …`.
    The binaries load the real frameworks by their system install names; like every macOS host
    binary since spec 002, they are cross-built but not run here.
22. **Artifacts** rebuilt for 010: `artifacts/002` (Linux musl x86_64/aarch64, macOS
    x86_64/aarch64, `divider.exe` x64 and, for the first time, `arm64/divider.exe` with the arm64
    ConPTY pair; `divider-hosts/` incl. `windows-x86_64` and `windows-aarch64`; `SHA256SUMS`) and
    `artifacts/001` (`divider-desktop.exe` x64 + ConPTY + `divider-hosts/`). Both Windows targets
    now link the C runtime statically (`.cargo/config.toml`; x64 already did).
