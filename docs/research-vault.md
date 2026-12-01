# Research: vault (2026-12-01)

Scout research before the vault spec. Owner answers: docs/decisions.md (round 10).


**Short answer.** If a key is placed in a process's environment, that process can print it. Hiding a key in a session's environment is not possible. Only one design keeps the real value out of the agent entirely: the daemon holds the key and **swaps a placeholder for it in outbound HTTPS** (placeholder plus egress proxy). Deno Sandbox, Claude Code's sandbox `mask` mode, varlock, superfly/tokenizer and Prime Radiant's external sandboxes all use this pattern. Recommended v1: an encrypted vault on the desktop, keys pushed into daemon memory per project, and two injection modes per key: `proxy` (the default, for HTTP APIs) and `env` (labelled honestly as "the agent can read this"). Build the v1 data model on age/X25519 recipients from day one so the team server only adds recipients.

## What the repo already has

- ADR-006 already promises "a vault of environment variables/keys per host and agent profiles" (`docs/decisions.md`, ADR-006 "Providerzy"). Spec 002 principle IV says no credentials leave the host or touch the client's disk (`specs/002-daemon-ssh-reattach/plan.md:65`). Storing a vault on the desktop changes that principle, so the owner has to decide it.
- `Spawn.env` is daemon-internal (`crates/divider-core/src/session.rs:61-78`). It is built in `server.rs:466-500` and applied in `session.rs:203-214`. `CreateParams` has no `env` field today (`crates/divider-proto/src/rpc.rs:309-319`). Secrets would arrive as a new additive request. `CreateOptions` is `#[non_exhaustive]`, so names can be added there.
- Helpers started with `divider run` are spawned by the daemon, not forked from the agent. They get the daemon's environment plus extras, not the parent session's environment. So secrets do **not** pass to helpers unless the daemon passes them on purpose, which is good.
- ADR-014 already injects a session-only Claude `--settings` file. The same channel can carry Claude sandbox credential rules.
- `SessionInfo.project` already holds the repo root the daemon computes (`rpc.rs:301`). `save_live` and `layout.set` write to disk, so they must never contain secrets.

## 1. Local storage

- **OS keystores via `keyring` 4.x** ([crate](https://crates.io/crates/keyring), MIT/Apache-2.0). The crate is now split into `keyring-core` plus one crate per store ([repo](https://github.com/open-source-cooperative/keyring-rs)). It works well on Windows (Credential Manager/DPAPI) and macOS. On a headless VPS there is no Secret Service. The kernel keyutils store ([docs](https://docs.rs/linux-keyutils-keyring-store)) does not persist across reboot or logout.
- **Recommendation:** keep the vault as an **encrypted file**. Use the keystore only to hold the vault's unlock key.
- **Vault file layout:** an age-encrypted blob per project. Each project's data key is wrapped to a local X25519 identity, and that identity is protected by an Argon2id passphrase. On Windows the identity is additionally DPAPI-bound, so it can unlock without typing.
- **Windows Hello:** `UserConsentVerifier` is only a consent prompt ([windows-rs](https://microsoft.github.io/windows-docs-rs/doc/windows/Security/Credentials/UI/struct.UserConsentVerifier.html)). It does not release a key cryptographically. Use it as "Hello gate + DPAPI-stored key", the way Bitwarden does [INFERENCE].
- **Locking:** auto-lock after idle time. Locking must not kill sessions that already received secrets.
- **Backup:** export the age file plus a printed recovery key (Phase uses a 24-word mnemonic, [architecture](https://docs.phase.dev/security/architecture)). Import from `.env`, `op read`/`op inject`, and `bws secret list`.
- **Where the vault lives:** with the desktop (Windows), pushed to daemons on demand. The VPS-only TUI case needs a host-side vault unlocked by passphrase into daemon memory. → owner question.

## 2. Injection paths and how much each hides

| Path | Is the real value in the agent's process? | Strength |
|---|---|---|
| (a) env var into the session | yes (`env`, `/proc/self/environ`, and any same-user process can read it) | none against the agent; it only replaces `.env` files on disk |
| (b) `op run` / `doppler run` / `infisical run` | yes | 1Password masks values in the child's stdout/stderr by default (`--no-masking` turns it off) ([docs](https://developer.1password.com/cli/reference/commands/run)). This is cosmetic: `base64`, `rev` or an HTTP request defeats it, and it makes stdout a non-TTY ([community](https://www.1password.community/developers-69/op-run-changes-stdout-and-stderr-to-not-be-ttys-when-masking-1254)), which breaks agent TUIs |
| (c) `op://` references, `op inject` | yes after start | removes plaintext from disk only |
| (d) placeholder + egress proxy | **no** | strong against "agent prints or exfiltrates the value"; does not stop misuse (see below) |
| (e) agent's own controls | depends | see below |

**(d) Prior art:**
- [superfly/tokenizer](https://github.com/superfly/tokenizer) (Apache-2.0, Go): sealed secrets, each restricted to allowed hosts. Its README warns that echo endpoints can return the value.
- [Deno Sandbox](https://docs.deno.com/sandbox/security/): `secrets: {hosts, value}`; inside the sandbox the variable is `<placeholder>`.
- [varlock proxy](https://varlock.dev/guides/proxy): placeholders shaped like real keys, injection only to verified public-TLS hosts, response scrubbing. Its own stated limits: same uid is not a boundary; HTTP/1.1 only, so gRPC/WebSockets on bound hosts break; compressed or >2 MB bodies are not scrubbed; clients that ignore proxy settings are uncovered.
- [Prime Radiant external sandbox](https://blog.primeradiant.com/external-sandboxes-for-coding-agents) (2026-11-17): proxy credential replacement per origin and method.
- [httpjail](https://coder.github.io/httpjail/advanced/tls-interception.html) (Rust, CC0): its per-process CA trust list is the one to copy: `SSL_CERT_FILE`, `CURL_CA_BUNDLE`, `REQUESTS_CA_BUNDLE`, `NODE_EXTRA_CA_CERTS`, `DENO_CERT`, `CARGO_HTTP_CAINFO`, `GIT_SSL_CAINFO`. Linux "strong mode" uses netns + nftables; elsewhere it falls back to proxy env vars.
- **Node:** built-in `fetch` and `https` honour `HTTPS_PROXY` only with `NODE_USE_ENV_PROXY=1` (Node ≥24.5, [release notes](https://nodejs.org/en/blog/release/v24.5.0)). Divider should set it.
- **Weak spots:** Go on macOS ignores env CA settings; cert-pinning clients; non-HTTP secrets (DB URLs, SSH keys) cannot be proxied.

**(e) Agent-specific controls:**
- **Claude Code** now has this pattern built in. `sandbox.credentials.envVars` with `"mode":"mask"` shows sandboxed Bash a per-session sentinel. The sandbox proxy substitutes the real value toward `injectHosts`, which requires `network.tlsTerminate`. It is honoured only from user, managed or `--settings` scope, never from repo settings ([sandboxing](https://code.claude.com/docs/en/sandboxing)). Divider's ADR-014 `--settings` injection fits this exactly.
  - Caveat: the Claude process itself keeps the real value, and Read/WebFetch are governed by permission rules, not the sandbox [UNVERIFIED whether `Read(/proc/self/environ)` would expose it]. Built-in sandbox masking is Linux/WSL2/macOS; on macOS files are denied rather than masked.
  - `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB=1` strips credentials from Bash, hooks and MCP subprocesses ([env-vars](https://code.claude.com/docs/en/env-vars)). That would also strip keys the agent's tests need.
  - Deny rules such as `Read(./.env)` and `Bash(env)` and PreToolUse hooks are pattern filters that are easy to get around (e.g. `python -c 'import os…'`). Treat them as hygiene, not a boundary.
- **Codex:** `shell_environment_policy` offers `inherit=core|none`, `filters`, and `ignore_default_excludes=false` to drop `*KEY*/*SECRET*/*TOKEN*` variables ([config reference](http://developers.openai.com/codex/config-reference)). That hides keys from commands, which then cannot use them either.
- **omp:** I did not find an equivalent [UNVERIFIED].

**Redacting the screen stream.** The daemon could replace known `env`-mode values in the PTY output stream, the same way it already strips OSC 7501 probes, before the emulator, scrollback, `divider read` and helper reports. Limits: values can be split across chunks or drawn with cursor movement, so this catches only literal echoes. More important, by the time a value reaches the screen it is **already in the model's context**. That means it has gone to the model provider and into the agent's transcripts on disk (e.g. `~/.claude/projects/*.jsonl` [INFERENCE]). Redaction only protects Divider's own clients.

## 3. Transport to remote hosts

- **New request:** add an RPC such as `secrets.grant {project, items:[{id, env_name, value, mode, hosts, header}], ttl}` over the existing SSH-multiplexed protocol (ADR-002, already encrypted). `session.create` then refers to grants **by name**, never by value.
- **Daemon memory only:** keep values in `secrecy::SecretBox`, no swap (`mlock`), no core dumps, and `prctl(PR_SET_DUMPABLE,0)` so same-uid processes cannot ptrace the daemon or read its memory. Grants must never appear in `save_live`, layout files, logs or crash reports. On Windows the daemon has the same weakness, since same-user processes can read its memory [INFERENCE].
- **Daemon crash:** grants are lost. `env`-mode sessions keep running because the value is already in their environment. `proxy`-mode sessions get auth failures until a client reconnects and pushes again. The desktop should re-push automatically when the vault is unlocked.
- **Handover (spec 009, ADR-003):** send the grant table and the proxy listener fd from memory to memory over the handover socket, next to the PTY fds (`SCM_RIGHTS`). Nothing touches disk.
- **Helpers:** default to inheriting the parent's grants only within the same project (`proxy` mode only?). → owner question.
- **Project scoping:** a repo root path differs per host, so the project key should be the normalized git remote, plus a mapping from host and path.
- **Audit log:** a JSONL file on the host and on the desktop: time, host, session, project, key name, mode, and for proxy mode each injection (host, method). Never values.

## 4. Team vault later

**Prior art:**
- **Phase:** fully end-to-end encrypted. Each environment has an X25519 keypair. Its seed is wrapped to each member's public key. Tokens split the private key between client and server ([architecture](https://docs.phase.dev/security/architecture)).
- **Infisical:** added non-E2EE, server-KMS projects so it could offer server-side rotation and integrations ([project-upgrade doc](https://infisical.com/docs/documentation/platform/project-upgrade), 404 on fetch [UNVERIFIED]). This is the main trade-off: E2EE rules out server-side automation.
- **Bitwarden Secrets Manager:** E2EE, machine accounts with access tokens ([overview](https://bitwarden.com/help/secrets-manager-overview/)).
- **SOPS + age recipients:** git-native and needs no server.
- **HashiCorp Vault and Doppler:** server-trust models.

**Minimal self-hosted server:** it stores ciphertext items, wrapped project keys per member and device, and a **signed append-only membership log**. Clients check signatures, so the server cannot add a member on its own. Sync is pull-based with versions; working offline uses the local cache.

**Revoking a member:** re-key the project, and you must also **rotate the real secrets**, because the removed member may have copied them already.

**What v1 must look like so teams need no migration:**
- `Project{uuid, matchers}`
- `Item{uuid, project, name, env_name, value, inject{mode, hosts, header, methods}, version, updated_by, origin}`
- Each project encrypted with its own data key, wrapped to one age X25519 identity (the owner's).
- A team then just adds recipients. age 0.12 adds post-quantum `tagpq` recipients ([changelog](https://github.com/str4d/rage/blob/main/age/CHANGELOG.md)).

## 5. Crates

| Crate | Licence | Notes |
|---|---|---|
| keyring-core 4.x + Windows/macOS stores | MIT/Apache | desktop only |
| age 0.12 | MIT/Apache | MSRV raised in the unreleased version |
| chacha20poly1305, argon2 (RustCrypto) | MIT/Apache | |
| secrecy, zeroize | MIT/Apache | |
| hudsucker 0.25 | MIT/Apache ([docs](https://docs.rs/crate/hudsucker/latest)) | features: rcgen-ca, rustls-client, http2 |
| rcgen, rustls (use `ring`) | MIT/Apache/ISC | `aws-lc-rs` needs a C toolchain for musl |
| windows-sys `Win32_Security_Cryptography` | MIT/Apache | DPAPI; already a dependency |
| windows `Security_Credentials_UI` | MIT/Apache | Windows Hello prompt |

**Binary size [UNVERIFIED, not measured]:** age plus RustCrypto roughly 0.5–1 MB. The proxy stack (hyper 1, rustls, rcgen, tokio-rustls) roughly 2–4 MB on the static musl daemon. `divider-core` has no TLS stack today. Alternative: a smaller custom proxy on hyper + tokio-rustls + rcgen (only headers rewritten, HTTP/1.1 only).

## Candidate designs

- **A. Env-only vault.** Simple and works with everything. The agent can read every key, so it only gets rid of `.env` sprawl.
- **B. Daemon egress proxy + placeholders.** One loopback proxy per session, an in-memory CA, a per-key host/header/method allowlist, and the session gets `HTTPS_PROXY`, CA variables and `NODE_USE_ENV_PROXY=1`.
  - Strong: the value never enters the agent. Going around the proxy only gets you a useless placeholder.
  - Still exposed: misuse (the agent can still call the API through the proxy, e.g. delete resources), echo endpoints, same-uid memory attacks, and non-HTTP, HTTP/2 or pinned-cert clients.
  - On Linux, netns/nftables could enforce egress, following httpjail's strong mode.
- **C. Delegate to the agent's own sandbox.** Claude `mask` via session `--settings`. Native and maintained by Anthropic, but Claude-only, not on native Windows, and the real value stays in the Claude process.

**Recommendation for v1:**
- **Default `proxy` mode (B)** for HTTP API keys.
- **`env` mode** for non-HTTP keys, with a visible "agent-readable" badge and screen redaction as defense-in-depth.
- For Claude sessions on Linux/macOS, optionally also emit C's settings.
- **Team server later:** same items and modes, more recipients, and the server is never trusted with plaintext.

## Ranked risks

1. **False sense of security.** `env` mode leaks to the model provider and transcripts; the UI must say so.
2. **Same-uid attackers.** A user-level shell can read session `/proc/*/environ` and possibly daemon memory. Without an OS sandbox the boundary is "agent tooling", not "attacker".
3. **Proxy compatibility gaps** push users back to `env` mode: Node without the flag, Go on macOS, gRPC/WebSockets, pinned certs.
4. **Misuse of a usable key** (confused deputy): method and path rules are needed.
5. **Echo/reflection endpoints** on allowed hosts.
6. **Vault loss** through a forgotten passphrase, or a weak backup story.
7. **MITM CA key exposure.** Keep it per daemon, in memory only, trusted only through session variables, never installed in the system store.
8. **Redaction cost.** It adds output-stream complexity and must not break exact resume.

## Questions only the owner can answer

1. Does the vault live only on the desktop (and the spec 002 "nothing on client disk" principle changes)? Or also host-side for VPS-only TUI use?
2. Is `proxy` mode the default even though it breaks some tools, or `env` by default with `proxy` opt-in per key?
3. Unlock: Windows Hello + DPAPI with a passphrase fallback, and how long before auto-lock? Does locking revoke live grants?
4. Do helpers (`divider run`) inherit the parent's grants automatically, only `proxy` ones, or never?
5. Is a project = git remote, = repo root per host, or a named project the user maps?
6. Is a Linux-only hard egress jail (netns) worth it in v1, or is cooperative proxy variables enough?
7. Team server: strict E2EE (no server-side rotation or integrations), or server-KMS like Infisical's default?
8. Which imports matter first: `.env`, 1Password CLI, Bitwarden, Doppler or Infisical?