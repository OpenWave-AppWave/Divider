# Implementation Plan: Key Vault (hidden keys for agent sessions)

**Branch**: `010-key-vault` | **Date**: 2026-12-01 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/010-key-vault/spec.md`

## Summary

A vault file per machine (`vault.json`: JSON envelope, age X25519 identity under an scrypt
master password, one age blob per project encrypted to the project's recipients) is opened only by
client programs — the desktop app and the `divider` CLI/TUI (`divider-client::vault`). When the
owner starts a session in a project and ticks keys, the client sends exactly those keys inside
`session.create` (`CreateOptions.grants`), only to daemons that declare the spec 009 capability
`vault`. The daemon (`divider-core::vault`) validates them, checks the session's project folder
(linked worktrees included), and keeps them in memory only (`zeroize`, `PR_SET_DUMPABLE` on Linux).
Env-mode keys go into the session environment. Hidden keys put a per-grant placeholder there and
start a per-session loopback proxy (hyper + rustls + rcgen): it tunnels everything blindly except
CONNECTs to the session's allowed domains. For those it terminates TLS with a leaf certificate from
an in-memory per-daemon CA, which the session trusts through `SSL_CERT_FILE` and similar variables.
In request headers it replaces the placeholder with the real key, honouring method and header
rules, refuses misuse with 403, and scrubs echoes from uncompressed responses. Helpers in the
same project share the parent's hidden grants. Grants, the CA, the listener descriptors and open
blind tunnels move to a newer daemon inside spec 009's exec-in-place handover (an optional `vault`
field in its memory-file header, descriptors inherited), and a handover to a build that does not
declare `vault` is refused while keys are live. New RPCs: `vault.grants`, `vault.revoke`,
`vault.audit`, `vault.resolve`. Both the host and
the client keep JSONL audit logs that never contain values. Surfaces: desktop vault manager,
"New session in project…" and grants view; TUI key picker and grants view; `divider vault …` and
`--key` on `new`/`run`.

## Technical Context

**Language/Version**: Rust stable (≥ 1.96), edition 2024.

**Primary Dependencies**: existing — `tokio`, `serde`/`serde_json`, `uuid`, `getrandom`,
`base64`, `sha2`, `crossterm` (CLI password entry), `ratatui` (TUI), `gpui-kit` (desktop).
New to `divider-core`, already in the lockfile — `hyper` 1, `hyper-util`, `rustls` 0.23 (ring),
`tokio-rustls` 0.26, `rustls-native-certs` 0.8. New to the workspace — `rcgen` (core), `age`
(client; x25519 + scrypt + armor). `zeroize` (proto, already in the lockfile). Justified in
research R17.

**Storage**: client — `<config>/vault.json` (+ `.lock`, `.bak`, `.tmp`), `vault-audit.jsonl`;
host — `~/.divider/state/vault-audit.jsonl`, public `~/.divider/run/vault/{ca,bundle}-<fp>.pem`.
No key material in any file on hosts.

**Testing**: `cargo test`. Unit — vault file round trip, wrong password, damaged blob, `.bak`
restore, recovery-key show/recover/replace (SC-009: typo refused, old key fails after replace),
lock + generation re-read with two writers, KDF time bound (SC-003), dotenv parser
cases, hint table, env/host/method/header validation, reserved names, placeholder shape and
entropy, project match incl. linked worktree, scrubber across chunk boundaries and hold-back,
audit rotation and "no secret fields" check, `Secret` Debug redaction, serde of new wire types
(old `SessionInfo` without `keys`). Proxy end to end inside `divider-core` tests — a local TLS
"service" with a test root (the proxy takes its upstream root store as a parameter; production
passes the host roots) and a resolver override mapping test domains to 127.0.0.1: replacement,
refusals (host, method, header), blind tunnel untouched, plain CONNECT-only rule, echo scrubbing
incl. streamed chunks, upgrade handshake, revoke takes effect on the next request (SC-008), latency
bound (SC-006). Session tests (real PTYs): env contains placeholder not value, env mode contains
value, helpers same/other project, validation errors leave no session. CLI end to end
(`tests/local.rs`, private `HOME`) — `vault init/add/import/list/grants/revoke/audit` with a
scripted terminal for the password, `new --key`, and a final byte search of every file under the
private `HOME`/`TMPDIR` for values and placeholders (SC-001, SC-007). Handover — `vault` header
field round trip unit test; live handover and refusal tests on spec 009's handover harness.
Desktop — GPUI headless tests for the picker defaults (nothing ticked) and env label/confirm;
TUI — `insta` snapshots of the picker, prompt and grants view. Compatibility (SC-002) — scripted
`curl`, `python3 -m requests`, `node` ≥ 24.5 and `git` against the local TLS service through a real
session, skipped per tool when absent.

**Target Platform**: daemon on Linux x86_64/aarch64, macOS, Windows 11 (proxy and grants
everywhere; handover Linux/macOS only, per 009); vault clients on Windows, macOS, Linux.

**Project Type**: Rust workspace (proto, core daemon, client library, CLI/TUI binary, desktop).

**Performance Goals**: proxy adds ≤ 50 ms p95 to a new inspected connection (leaf certs cached; one
upstream handshake); streamed chunks forwarded as they arrive, held back only by a possible partial
match (SC-006); revoke effective on the next request (< 1 s, SC-008); vault unlock 0.3–3 s (SC-003).

**Constraints**: no key material on host disk, logs, layout, `save_live` or crash output (FR-023);
sessions without hidden keys unchanged (FR-012); exact resume (spec 002) untouched — the vault
does not touch the PTY output path; `grants` never sent without the `vault` capability; protocol
changes additive within 009's version; static musl `divider` keeps building with `ring` (no C++
toolchain).

**Scale/Scope**: tens of sessions per host, up to 32 grants per session, up to 256 concurrent
proxied connections per session; vaults of tens of projects and hundreds of keys.

## Constitution Check

*GATE: passed before Phase 0, re-checked after Phase 1. The one exception (Principle I, client
supplies key values) was accepted by the owner: `docs/decisions.md` round 10, last line ("the
encrypted vault on the owner's computer is a deliberate exception"); recorded in Complexity
Tracking and ADR-021. No constitution amendment.*

| Principle | How this plan complies |
|---|---|
| I. Server owns the workspace | Grants, placeholders, proxies, CA and audit live in the daemon; they survive client disconnects and vault locks (FR-024); a closed laptop stops nothing. The client supplies key *values* at session start by explicit owner choice — the owner-accepted exception of round 10 (last line); see Complexity Tracking. |
| II. One protocol, many clients | Every capability is a `divider-proto` addition first (contracts/rpc.md); desktop, TUI and CLI use the same `divider-client` calls; additive change gated by the 009 capability `vault`; compatibility note in contracts/rpc.md. |
| III. Smallest complete change | No new crate module tree beyond `vault` modules in existing crates; no separate upload RPC (grants ride `session.create`); daemon never parses vault files; TUI does not duplicate the desktop manager (CLI covers management on servers); the recovery key is the vault's existing age identity in its standard checksummed encoding (no word list, no extra secret); dependencies justified (research R17); skipped on purpose: HTTP/2, URL/body injection, path rules, upstream proxy chaining, screen redaction, team server. |
| IV. Agent-agnostic, standards-first | Works for any program honouring standard proxy/CA variables; no agent-specific code. Divider does not store or proxy agent CLIs' own OAuth logins: the vault never reads agent credential stores or performs logins, and refuses `CLAUDE_CODE_OAUTH_TOKEN` as a variable name (data-model.md reserved names); it holds only keys the owner enters (API keys, tokens of other services). |
| V. Test what can break | Parsers (dotenv, host patterns), crypto file handling, concurrency (lock/generation), security rules (replacement/refusal/scrubbing), memory-only guarantees (byte search), handover state and tunnel survival — all tested (Testing above). |
| VI. Lightweight | Proxy and CA exist only while a session holds hidden keys; blind tunnels copy bytes without parsing; no per-connection allocation of certificates (cache); binary growth measured (T043). |
| VII. Every machine is a host | Platform differences in one place each: `vault::harden` (prctl/rlimit/mlock per OS), trust-root loading via `rustls-native-certs`, vault path in `divider-client::vault::path`; the proxy is platform-neutral tokio code; handover hooks only where 009 has handover. |

## Project Structure

### Documentation (this feature)

```text
specs/010-key-vault/
├── spec.md
├── plan.md              # this file
├── research.md          # R1–R17, owner-away decisions, 009 dependency, risks
├── data-model.md
├── quickstart.md        # automated checks + owner steps
├── contracts/
│   ├── vault-file.md    # vault.json format v1, locking, atomic write, team readiness
│   ├── rpc.md           # session.create grants, SessionInfo.keys, vault.* methods, codes
│   ├── proxy.md         # session env, listener, CONNECT/inspect/tunnel, rules, scrubbing
│   ├── handover.md      # 009 contract points P1–P9, header field `vault`, sequence
│   ├── cli.md           # divider vault, --key, password entry, skill paragraph
│   └── ui.md            # desktop dialogs, TUI bindings, fixed honest texts
├── checklists/requirements.md
├── tasks.md
└── analysis.md
```

### Source Code (repository root)

```text
crates/
├── divider-proto/src/
│   ├── rpc.rs                 # Grant, GrantMode, KeySource, KeyBadge, Secret, CreateOptions.grants,
│   │                          # SessionInfo.keys, vault.* methods/params/results, codes 20–22,
│   │                          # capability name "vault"
│   ├── vault.rs               # validation rules shared by clients and daemon: env names, reserved
│   │                          # list, host patterns + matching, methods, header, value bytes
│   └── skill.md               # placeholder paragraph
├── divider-core/src/
│   ├── vault.rs               # GrantStore: validate, placeholders, session env, inherit, revoke,
│   │                          # list, end-of-session, handover header field encode/decode
│   ├── vault/project.rs       # project match incl. linked worktree → main folder; vault.resolve
│   ├── vault/ca.rs            # in-memory CA, leaf cache, public PEM files, trust bundle
│   ├── vault/proxy.rs         # per-session listener, CONNECT, tunnel, inspect, replace, refuse
│   ├── vault/scrub.rs         # streaming replacer with prefix hold-back
│   ├── vault/audit.rs         # JSONL append + rotation, vault.audit reader
│   ├── vault/harden.rs        # PR_SET_DUMPABLE / RLIMIT_CORE / mlock per platform
│   ├── vault/tests.rs         # unit + proxy end-to-end tests (local TLS service)
│   ├── server.rs              # create(): grants + inheritance + env; vault.* dispatch; session end
│   ├── session.rs             # SessionInfo.keys from Spawn
│   ├── daemon.rs              # harden at start; CA file cleanup
│   ├── handover.rs, relay.rs  # (spec 009) vault field, fds, refusal, prepare/resume; relay of vault.*
├── divider-client/src/
│   ├── vault.rs               # Vault: create/unlock/lock/edit/save, generation + lock, .bak
│   ├── vault/path.rs          # per-OS file location
│   ├── vault/dotenv.rs        # .env parser
│   ├── vault/hints.rs         # domain suggestions table
│   ├── vault/audit.rs         # client JSONL log
│   ├── vault/grant.rs         # picked items → proto Grants (project match, needs_domains)
│   └── lib.rs                 # capabilities gate, vault_grants/revoke/audit/resolve
├── divider-cli/src/
│   ├── vault.rs               # `divider vault …`, password prompt (crossterm), --key resolution
│   ├── main.rs                # Vault subcommand; --key on New and Run
│   ├── agent.rs               # run: pass grants
│   ├── tui/app.rs, tui/keys.rs, tui/view.rs   # S picker, V grants view, prompt, badges
│   └── tests/local.rs         # CLI end to end incl. byte search
└── divider-desktop/src/
    ├── ui/vault.rs            # unlock/create, manager, key editor, import review, grants view
    ├── ui/palette_view.rs     # Keys…, New session in project…, Session keys on <host>…
    ├── ui/sidebar.rs, ui/pane.rs   # key badge
    ├── remote.rs              # create with cwd + grants
    └── settings.rs            # vault_idle_lock_minutes
```

**Structure Decision**: no new crate. The vault file format goes into `divider-client`, which
both the desktop and the CLI already share; the daemon-side grant store and proxy go into a
`vault` module of `divider-core`. The daemon never links `age`, and the client never links the
proxy stack.

## Complexity Tracking

| Tension | Why needed | Simpler alternative rejected because |
|---|---|---|
| Principle I: "A client MUST NOT substitute its own … credentials … for the host's" — the client supplies key values to host sessions | Owner decision round 10 #2, and the owner's explicit acceptance of the exception in `docs/decisions.md` round 10, last line ("Zmienia zasadę spec'u 002 … zaszyfrowany vault na komputerze właściciela jest świadomym wyjątkiem"). Keys are added only by explicit per-session choice, never replace host credentials (SSH keys, agent logins, the host's own env), and once granted are owned by the daemon (they survive client loss). | A host-only vault would satisfy the letter of Principle I but contradicts the owner's decision; syncing the vault to hosts would put every key on every host. ADR-021 in `docs/decisions.md` records the accepted exception (T044); no constitution amendment. |
