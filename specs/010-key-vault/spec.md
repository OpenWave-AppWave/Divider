# Feature Specification: Key Vault (hidden keys for agent sessions)

**Feature Branch**: `010-key-vault`

**Created**: 2026-12-01

**Status**: Draft

**Input**: User description: "Spec 010 — local key vault. Store API keys organised by project (project = repository folder on a given host) and name; the owner manually picks keys per session; default hidden mode: the session gets a placeholder and the host's Divider swaps it for the real key in outbound HTTPS, only to the key's allowed domains; optional env mode per key, visibly labelled 'agent can read this'. Values live only in memory on hosts (never on a remote disk, never in logs or saved state), survive the daemon handover of spec 009; helpers inherit only hidden keys of the same project. Main vault on the owner's computer inside the app (encrypted file, master password always, format ready for a later end-to-end-encrypted team server); optional vault on a host unlocked by password for TUI-only work. Import from `.env` files. Audit log without values."

## Context

Agents need API keys (model providers, GitHub, cloud APIs) to run tests, call services and ship
work. Today the owner pastes keys into `.env` files or shell profiles on every host, and every
agent can print them — into its own context, which goes to the model provider and into the agent's
transcripts on disk. Research (`docs/research-vault.md`) found one design that keeps the real value
out of the agent entirely: the agent gets a placeholder, and a component it does not control swaps
the placeholder for the real key in outbound HTTPS requests to the key's own service. Divider's
daemon already owns every session on the host, so it is that component. Owner decisions:
`docs/decisions.md` round 10 (hidden mode by default; main vault on the owner's computer, optional
host vault for TUI-only work; master password always; manual picking per session; helpers inherit
hidden keys of the same project only; project = repository folder on a host; team server later,
end-to-end encrypted; `.env` import). Round 10 also records that the encrypted vault on the owner's
computer is a deliberate exception to spec 002's "no credentials on the client's disk".

**What this feature protects against, stated honestly.** Hidden mode stops an agent (and anything it
runs) from *reading* a key: printing it, sending it to the model, writing it to a file, sending it
to another server. It does not stop the agent from *using* the key against the key's allowed
service, and it is not a defence against malware running as the owner's own user account on the
host. Env mode protects nothing against the agent; it only removes keys from `.env` files and shell
profiles.

## Clarifications

### Session 2026-12-01

The owner is reachable only through the integrator; each answer below was taken from round 10
and `docs/research-vault.md`, choosing the conservative option, and is recorded in
`research.md` ("Decisions taken while the owner was away").

- Q: Where is a host vault decrypted, and is the vault on the owner's computer shared between the desktop app and the `divider` command there? → A: A vault file lives with the Divider program that opens it and is decrypted only in that program's memory (the desktop app, or the `divider` CLI/TUI); daemons never read vault files and only receive the keys picked for a session. One vault per user per machine: on the owner's computer the desktop and the CLI share it; on a server it is the "host vault".
- Q: How is the host of a project identified? → A: By the host address the owner uses in Divider (`local`, `wsl:<distro>`, or the SSH host name), together with the absolute folder path as that host reports it.
- Q: What happens to running sessions when the owner edits or deletes a key they hold? → A: Nothing changes in running sessions (a grant is a copy taken at session start); the vault shows how many live grants hold an older version, and deleting a key offers to revoke its live grants on connected hosts.
- Q: Does the owner's computer ever send keys to a host other than the ones picked for a session? → A: No. Only the picked keys' values are sent, only to the host running the new session, only when it starts; nothing is preloaded or synced to hosts.
- Q: How long are audit logs kept? → A: Each log (host and owner's computer) is rotated when it reaches 10 MB, keeping one previous file; files are readable only by the owner's user.
- Q: Is there a way back from a forgotten master password? → A: Yes (the owner was promised one; answer relayed by the integrator). At vault creation, and later on demand after typing the master password, the app shows a printable recovery key once and offers an encrypted backup of the vault file; the recovery key plus a vault file lets the owner set a new password. The recovery key is never stored in plaintext; the owner confirms it by typing some of its parts.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Keep keys in one encrypted vault, organised by project (Priority: P1)

The owner creates a vault on their computer with a master password, adds keys to projects (a
project is a repository folder on a particular host, e.g. `~/code/shop` on `vps`), gives each key a
name, the environment variable name programs expect (e.g. `OPENAI_API_KEY`) and the domains it may
be sent to, and imports existing `.env` files. The vault locks itself when idle and opens only with
the master password.

**Why this priority**: Every other story needs keys stored somewhere safe; on its own it already
replaces scattered `.env` files with one encrypted place.

**Independent Test**: Create a vault, add two keys to a project, import a `.env` file with five
lines, lock, reopen with the password; a wrong password is refused; searching the vault file for
any key value or key name finds nothing.

**Acceptance Scenarios**:

1. **Given** no vault, **When** the owner creates one, **Then** they enter a master password twice, are shown a printable recovery key once (with the advice to keep it offline, apart from the computer), must confirm it by typing some of its parts, are offered an encrypted backup copy of the vault file, and get an empty vault.
2. **Given** an unlocked vault, **When** the owner adds a key to a project with a name, variable name, value and allowed domains, **Then** the key appears in that project in hidden mode, and the value is never shown again unless the owner explicitly reveals it.
3. **Given** a `.env` file, **When** the owner imports it into a project, **Then** every assignment is listed for review with the variables to import preselected; known services get suggested domains; keys without domains are marked "needs domains" and cannot be given to sessions in hidden mode until domains are set or env mode is chosen.
4. **Given** an unlocked vault left idle, **When** the idle limit passes or the app quits, **Then** the vault locks and opening it again requires the master password.
5. **Given** the vault file, **When** anyone reads it without the password, **Then** it reveals no key values, names, variable names, domains or project folders — only how many projects it holds and their sizes.

---

### User Story 2 - Give a session a hidden key (Priority: P1)

When starting a session in a project, the owner ticks the keys this session should get. For each
hidden key, the programs in the session see a placeholder in the key's environment variable; when
any of them makes an HTTPS request to one of the key's allowed domains, Divider on the host replaces
the placeholder with the real key on the way out. The agent can use the API but can never see the
key.

**Why this priority**: This is the reason for the feature: agents work with real services while the
keys stay out of their reach, their context and their transcripts.

**Independent Test**: Grant a hidden key for `api.example.com` to a new session; inside it, `env`
shows only a placeholder for the key, while `curl https://api.example.com/...` with the variable in
an `Authorization` header succeeds; the same request to a different domain carries only the
placeholder.

**Acceptance Scenarios**:

1. **Given** a session started with a hidden key, **When** any program in the session lists its environment, reads its own process environment or that of any other process in the session, **Then** it finds only the placeholder, never the real value.
2. **Given** a hidden key with allowed domain D, **When** a program in the session sends an HTTPS request to D carrying the placeholder in a request header, **Then** the request reaches D with the real key in its place and the response comes back to the program.
3. **Given** the same placeholder, **When** it is sent to a domain that is not allowed for that key, **Then** the real key is never sent there; if Divider sees the attempt, the request is refused with a message naming the key and the domain and the attempt is recorded in the audit log.
4. **Given** a response from an allowed domain that echoes the real key back, **When** it reaches the session, **Then** the real value has been replaced by the placeholder in the response headers and in uncompressed bodies.
5. **Given** a session started with keys, **When** the owner looks at it in the session list, **Then** it shows which keys it has and in which mode.
6. **Given** a program that ignores the session's proxy settings, pins its own certificates or does not speak HTTPS, **When** it uses a hidden key, **Then** it fails authentication with its service (it only ever had the placeholder) — the key never leaks; the owner's guide explains that such programs need env mode.

---

### User Story 3 - Env mode for keys that cannot be hidden, labelled honestly (Priority: P2)

Some secrets are not sent in HTTPS headers — database URLs, SSH keys, signing keys, tools that pin
certificates. The owner can switch such a key to env mode: the session gets the real value in its
environment. Everywhere the key appears in env mode, Divider says "agent can read this" and
explains what that means.

**Why this priority**: Without it the owner falls back to `.env` files for these secrets; with an
honest label they at least live in one place and are granted per session on purpose.

**Independent Test**: Switch a key to env mode; the confirmation explains the exposure; the key
shows the "agent can read this" label in the vault, in the session picker and on the session; a
session started with it sees the real value in `env`.

**Acceptance Scenarios**:

1. **Given** a key in hidden mode, **When** the owner switches it to env mode, **Then** a confirmation states that any program in the session, including the agent, can read the value, and that whatever the agent reads can reach the model provider and the agent's transcripts on disk; the switch happens only after the owner confirms.
2. **Given** an env-mode key, **When** it is shown anywhere (vault, session picker, session details, CLI listings), **Then** it carries the label "agent can read this".
3. **Given** a running session with an env-mode key, **When** the owner revokes it, **Then** Divider says the value is already in the session and may already be exposed, and recommends rotating the key at its provider.

---

### User Story 4 - Keys keep working across a Divider update and reach helpers of the same project only (Priority: P2)

When Divider on a host is updated and the new version takes over running sessions (spec 009), the
keys those sessions hold move to the new version from memory to memory and keep working. When an
agent starts a helper with `divider run` (spec 004), the helper automatically gets the parent's
hidden keys if it works in the same project, and nothing else.

**Why this priority**: Updates and helpers are routine; keys that silently stop working, or leak into
another project, would break trust in the vault.

**Independent Test**: Start a session with one hidden and one env key, start a helper in the same
project and one in another project; check which keys each has; trigger a handover; the hidden key
still works in the parent and the same-project helper; no key value was written to any file.

**Acceptance Scenarios**:

1. **Given** sessions holding keys, **When** the daemon hands over to a newer version, **Then** every hidden key keeps working with the same placeholder, the session list still shows the keys, and no key material is written to disk at any point.
2. **Given** a newer version that cannot take keys over, **When** a handover is attempted while sessions hold keys, **Then** the handover does not happen and the current version keeps running the sessions and their keys.
3. **Given** a session with hidden and env keys, **When** an agent in it starts a helper in the same project, **Then** the helper gets the hidden keys only (same placeholders) and none of the env keys.
4. **Given** the same session, **When** a helper is started in a different project, **Then** it gets no keys.
5. **Given** a parent's hidden key, **When** the owner revokes it, **Then** it stops working in the parent and in every helper that inherited it.

---

### User Story 5 - See and revoke what each session has; audit without values (Priority: P2)

The owner can see, per host, which sessions hold which keys (name, mode, where they came from,
how many times and when they were last used), revoke any of them, and read an audit log of what
happened: keys created, imported, granted, revoked, used (service and method), and refused
attempts. The log never contains a key value or placeholder.

**Why this priority**: Owners need to answer "who had my key and what did they do with it" and to cut
access quickly.

**Independent Test**: Grant two keys, use one, revoke the other; the session view shows both with
use counts; the audit log shows grant, use and revoke entries; searching every log for the values
finds nothing.

**Acceptance Scenarios**:

1. **Given** sessions with keys, **When** the owner opens the keys view of a host, **Then** each grant shows session, key name, mode, source (owner, inherited), use count and last use.
2. **Given** a hidden key in use, **When** the owner revokes it, **Then** the next request with its placeholder is no longer completed with the real key, within one second.
3. **Given** any key event, **When** it happens, **Then** an audit entry records time, host, session, project, key name, mode and the event (for uses: domain, method and result), and no value or placeholder.

---

### User Story 6 - TUI-only work on a host with a host vault (Priority: P3)

An owner who works on a server only through Divider's TUI keeps a separate vault on that server,
opened with its own password. The TUI offers the same key picking when opening a tab in a project,
and shows and revokes grants; the `divider vault` commands manage keys from any shell on that host.

**Why this priority**: The owner asked for it as an option; the desktop vault covers the main case.

**Independent Test**: On the server, create a host vault with `divider vault`, add a hidden key to
a project, open the TUI, open a tab with that key in the project's space after entering the vault
password; the key works as in Story 2; quitting the TUI forgets the unlocked vault.

**Acceptance Scenarios**:

1. **Given** a host vault, **When** the owner opens a new tab with keys in the TUI, **Then** they are asked for the vault password (once per TUI run, until the idle lock) and can tick the project's keys.
2. **Given** the TUI with an unlocked vault, **When** the TUI exits or the idle limit passes, **Then** the decrypted vault is forgotten; running sessions keep their keys.
3. **Given** any shell on the host, **When** the owner runs `divider vault` commands, **Then** they can create the vault, add, edit, import, remove and list keys (values never printed unless explicitly revealed), change the password, and see and revoke grants.

---

### Edge Cases

- Session started outside any project folder: no keys are offered; the picker explains that keys belong to projects.
- Keys of project A requested for a session whose folder belongs to project B: refused by the host, not just hidden in the UI.
- A linked git worktree of a project's folder counts as that project; a separate repository nested inside the folder does not.
- Variable name that Divider or the system needs (e.g. `PATH`, `HOME`, the proxy and certificate variables, Divider's own variables): rejected when the key is saved and again by the host.
- Two keys with the same variable name in one session: refused at grant time.
- Hidden-mode value containing characters that cannot appear in an HTTP header (line breaks, control characters): the key must use env mode.
- Domain patterns that are too broad (`*`, `*.com`): rejected; only exact domains and `*.` followed by at least two labels are accepted.
- Request to an allowed domain over plain HTTP: the key is never injected into unencrypted traffic.
- Placeholder sent with an HTTP method the key does not allow, or in a header other than the one the key is restricted to: refused with a message and an audit entry.
- The owner's shell startup files override the session's proxy or certificate variables: hidden keys stop working (the service sees the placeholder); nothing leaks; the owner's guide shows how to check.
- Compressed or very large echo responses: only uncompressed bodies are scrubbed; requests that carry a key ask the service for uncompressed responses.
- Requests to allowed domains still running when a daemon handover starts: they get up to 2 seconds to finish, then are closed and the program sees a network error; connections to other domains (passed through untouched, e.g. the agent's own model traffic) continue without interruption; new requests work immediately after.
- Desktop disconnected, laptop closed: sessions keep their keys and keep working.
- Daemon crash: sessions end with it (spec 002); keys are gone from memory with them.
- Older host daemon without vault support: the session picker says the host must be updated before keys can be given; no key is sent.
- Vault file edited by the desktop and the CLI on the same computer at the same time (they share one vault): edits are serialised; neither silently overwrites the other.
- Owner edits or deletes a key that running sessions hold: running sessions keep the copy they were given; the vault says how many live grants hold an older version; deleting offers to revoke them.
- Vault file corrupted or truncated: the previous good copy is kept next to it and offered for recovery.
- Wrong master password: refused; repeated attempts are slowed by the key derivation itself; the attempt is recorded in the local audit log.
- Forgotten master password: the owner enters the recovery key (with the current vault file or a backup copy) and sets a new password; a recovery key with a typo or one that belongs to another vault is refused before anything changes.
- Recovery key lost or exposed: the owner (with the master password) replaces it; the old recovery key no longer opens the current vault file, but still opens backup copies made before the replacement.
- Agent inside a session runs `divider run --key …`: Divider asks for the vault password on a terminal; without a terminal the request is refused (agents cannot obtain keys themselves; helpers inherit automatically).

## Requirements *(mandatory)*

### Functional Requirements

**Vault**

- **FR-001**: The owner MUST be able to create a vault on their computer, protected by a master password that is required every time the vault is opened; the only other way in is the recovery key (FR-034).
- **FR-002**: Keys MUST be organised by project, where a project is a folder on a host, identified by the host address the owner uses in Divider (`local`, `wsl:<distro>`, SSH host name) and the absolute folder path as that host reports it; a key has a name, an environment variable name, a value, a mode (hidden or env) and, in hidden mode, one or more allowed domains, optionally a list of allowed HTTP methods and optionally one request header it may be sent in.
- **FR-003**: The vault file MUST reveal no values, names, variable names, domains or folders without the master password or the recovery key, and MUST be stored in a format that allows adding more recipients (team members, devices) later without migrating existing vaults.
- **FR-004**: The vault MUST lock after an idle period (default 15 minutes, configurable) and when the app exits; locking MUST NOT take keys away from running sessions.
- **FR-005**: The owner MUST be able to add, edit, rename, move between projects, reveal (explicit action) and delete keys, add and remove projects, change the master password, and export a backup copy of the encrypted vault. Edits MUST NOT change grants already given to running sessions; the vault MUST show how many live grants hold an older version of a key, and deleting a key MUST offer to revoke its live grants on connected hosts.
- **FR-006**: The owner MUST be able to import `.env` files into a project, reviewing every entry before import; values are taken literally (no variable expansion); known services get suggested allowed domains; imported keys default to hidden mode.
- **FR-007**: A vault file MUST be decrypted only inside the Divider program that opens it (the desktop app or the `divider` CLI/TUI) and MUST NOT be read by daemons; there is one vault per user per machine, shared by the desktop and the CLI on that machine. A vault on a server (the "host vault", for TUI-only work) has its own password and the same format; it is managed with `divider vault` commands and opened by the TUI.
- **FR-008**: Concurrent edits to the same vault file from two Divider programs MUST NOT lose either edit; a damaged vault file MUST NOT destroy the last good copy.

**Granting keys to sessions**

- **FR-009**: Keys MUST be given to a session only by the owner, explicitly, when the session is started (desktop, TUI or CLI); no key is given by default and keys cannot be added to a session that is already running. Only the picked keys' values are sent, only to the host running that session; nothing from the vault is preloaded or synced to hosts.
- **FR-010**: The host MUST refuse keys whose project does not match the session's project folder (including linked git worktrees of that folder), keys with invalid or reserved variable names, duplicate variable names, invalid domain patterns, and hidden-mode values that cannot be sent in an HTTP header.
- **FR-011**: For a hidden key, the session's environment MUST contain only a placeholder that is unique to that grant, unguessable, and shaped like the real key where possible (same leading service prefix and length) so that client libraries accept it.
- **FR-012**: For a session holding at least one hidden key, all programs started in it MUST be directed to a proxy on the host that only that session uses, and MUST trust a certificate authority that exists only in that host daemon's memory; sessions without hidden keys MUST be unchanged.
- **FR-013**: The proxy MUST replace a hidden key's placeholder with the real value only in request headers of HTTPS requests to that key's allowed domains, and only for allowed methods and the allowed header when those are set; the real value MUST NEVER be sent to any other domain or over unencrypted connections.
- **FR-014**: Requests that carry a placeholder in a way the key does not allow (wrong method, wrong header, a domain the proxy inspects for another key) MUST be refused with a readable error naming the key and the reason, and recorded in the audit log.
- **FR-015**: Connections to domains that no key of the session allows MUST pass through untouched (no inspection).
- **FR-016**: Responses to requests that carried a real key MUST have that value replaced by the placeholder in headers and uncompressed bodies, without delaying streamed responses beyond the bytes that could still be the start of a key.
- **FR-017**: The real connection to the service MUST be verified against the host's normal trusted certificates; Divider's own certificate authority MUST never be trusted for it, never installed system-wide, and its private key MUST never leave memory.
- **FR-018**: For an env-mode key, the session's environment MUST contain the real value.

**Honest security limits (UI and documentation)**

- **FR-019**: Every place that shows or offers an env-mode key MUST label it "agent can read this"; switching a key to env mode MUST require confirmation of a message stating that every program in the session, including the agent, can read it, and that what the agent reads can reach the model provider and the agent's transcripts on disk.
- **FR-020**: The vault and the owner's guide MUST state that hidden mode prevents reading the key, not using it: an agent can still call the allowed service with the key's full permissions (narrowed only by allowed methods).
- **FR-021**: The owner's guide and the vault's help MUST state that processes running under the owner's own user account on the host (outside Divider's control) are out of scope: they may read session environments and, depending on the operating system, the daemon's memory.
- **FR-022**: The vault MUST state, where hidden mode is chosen, that only secrets sent in HTTPS request headers can be hidden; other secrets (database URLs, SSH and signing keys, tools that ignore proxy settings or pin certificates, gRPC) need env mode.

**Lifetime, helpers, handover**

- **FR-023**: Key values on a host MUST exist only in the memory of the daemon that runs the session (and, in env mode, in the session's processes); they MUST NEVER be written to any file, log, saved layout, saved session list, crash report or swap where the platform allows preventing it.
- **FR-024**: Grants MUST last until the session ends or the owner revokes them; disconnecting clients, locking the vault and closing the desktop MUST NOT end them.
- **FR-025**: A helper started from inside a session MUST inherit the parent's hidden keys (same placeholders) only when the helper's project equals the parent's project, and MUST NOT inherit env-mode keys; revoking an inherited key MUST revoke it in all sessions that share it.
- **FR-026**: During a daemon handover (spec 009) all grants, placeholders, per-session proxies, connections passed through untouched, and the certificate authority MUST move to the new daemon from memory to memory, with no key material on disk; inspected connections still open get up to 2 seconds to finish before being closed; if the new daemon cannot take the keys, the handover MUST NOT proceed.
- **FR-027**: Clients MUST offer key picking only when the host daemon declares vault support, and MUST explain when it does not.

**Visibility and audit**

- **FR-028**: Session listings MUST show each session's key names and modes (never values or placeholders).
- **FR-029**: The owner MUST be able to list grants per host with source, use count and last use, and revoke any grant; revoking a hidden key MUST take effect for new requests within 1 second.
- **FR-030**: The host MUST keep an audit log of grants, revocations, uses (domain, method, result), refused attempts and handovers; the owner's computer MUST keep an audit log of vault unlocks (including failures), edits, imports, grants sent and revocations; neither log may contain values or placeholders; each log is readable only by the owner's user and is rotated at 10 MB, keeping one previous file.

**Surfaces**

- **FR-031**: The desktop MUST provide vault management (projects, keys, import, lock, password change, backup, recovery key show/replace, recovery with the recovery key), a way to start a session in a project with chosen keys, and a per-host view of grants with revoke and audit log.
- **FR-032**: The TUI MUST offer key picking when opening a tab in a project space, a password prompt for the host vault, and a view of grants with revoke.
- **FR-033**: The CLI MUST offer `divider vault` commands to create, show status, manage projects, add, edit (including moving a key to another project), import, list, remove, reveal, change password, back up, show or replace the recovery key, recover with the recovery key, list grants, revoke and read the audit log, and `--key` on `divider new` and `divider run` for granting chosen keys; the vault password and the recovery key are read only from a terminal, never from arguments, environment or a pipe; `divider vault --help` carries the honest limits of FR-020–FR-022.

**Recovery**

- **FR-034**: At vault creation, and later on demand after the master password is typed again, the vault MUST show a printable recovery key exactly once per request and offer to save an encrypted backup copy of the vault file; creation MUST NOT finish until the owner has typed back randomly chosen parts of the key. The recovery key MUST never be stored in plaintext anywhere. Recovery key + a vault file (current or backup) MUST let the owner set a new master password; a mistyped key or a key of another vault MUST be refused before anything is written. The owner MUST be able to replace the recovery key (master password required), after which the old key no longer opens the current file. Showing, using and replacing the recovery key MUST be recorded in the local audit log.

### Key Entities

- **Vault**: an encrypted file on one machine, opened with a master password (or, to set a new password, the recovery key); holds projects; ready for more recipients later.
- **Recovery key**: a printable, checksummed form of the vault's own secret identity; shown only on request with the master password, never stored in plaintext.
- **Project**: a named set of keys bound to a folder on a host (later: more locations and members).
- **Key (vault item)**: name, variable name, value, mode, allowed domains, optional methods and header, version, timestamps, origin (typed, imported).
- **Grant**: a key given to a session on a host: key identity and rules, value (memory only), placeholder (hidden mode), source (owner, inherited), sessions sharing it, use count, last use.
- **Session proxy**: the per-session endpoint on the host that swaps placeholders; exists only for sessions with hidden keys.
- **Certificate authority**: per host daemon, in memory; its public certificate is the only key-related artefact on host disk.
- **Audit entry**: time, host, session, project, key name, mode, event, domain/method/result for uses — never values.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: In the owner's test (quickstart), a program in a session with a hidden key finds the real value in 0 of: its environment, every other session process's environment, the session's screen and history, Divider's logs and saved state on the host, and every file under the user's home directory on the host — while a request to the allowed domain succeeds.
- **SC-002**: Hidden keys work unchanged with at least curl, Python `requests`, Node.js (24.5 or newer) built-in `fetch`, and `git` over HTTPS with a token header, on Linux and macOS hosts.
- **SC-003**: The vault file contains none of the test vault's values, key names, variable names, domains or folders (byte search), and opening it takes between 0.3 and 3 seconds on the owner's computer.
- **SC-004**: After a daemon handover, 100% of hidden keys in the test keep working with the same placeholders, and no file written during the handover contains key material.
- **SC-005**: Starting a session with chosen keys from an unlocked vault takes the owner under 30 seconds and no more than one dialog beyond the usual new-session step.
- **SC-006**: The proxy adds at most 50 ms (95th percentile) to a new HTTPS connection on the host, and streamed response chunks are not delayed beyond the time to receive the next bytes of a possible key match.
- **SC-007**: Every grant, revocation, use and refusal in the test produces exactly one audit entry, and no audit entry contains a value or placeholder.
- **SC-008**: Revoking a hidden key stops its use for new requests within 1 second in 100% of test runs.
- **SC-009**: In the test, a vault whose master password is "forgotten" is reopened with its recovery key and a new password with all keys intact; a recovery key with one wrong character is refused; after replacing the recovery key the old one fails on the current file.

## Assumptions

- Builds on spec 002 (daemon, protocol, SSH transport, which already encrypts traffic between client and host), spec 004 (helpers and their parent), spec 005 (TUI spaces per project), spec 006/007 (local and Windows hosts) and spec 009 (protocol capability negotiation and daemon handover). Where spec 009's documents are not final, the plan states the assumed contract explicitly.
- The handover of spec 009 exists only on Linux and macOS hosts; on Windows hosts a new version shows the old version's sessions, which keep their keys in the old daemon.
- Session programs run as the owner's user; there is no operating-system sandbox. Hidden mode relies on programs honouring the standard proxy and certificate environment variables; programs that do not simply fail to authenticate.
- Hidden keys are injected only into request headers (the place API keys and tokens are sent); keys sent in URLs or request bodies need env mode.
- The team server, other import sources (1Password, Bitwarden, Doppler, Infisical), agent-specific sandbox integrations, screen redaction of env-mode values, URL-path rules and a Linux network jail are not part of this feature.
- A daemon crash ends its sessions (spec 002), so keys never need to outlive their daemon except through a handover.
