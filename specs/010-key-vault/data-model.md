# Data Model: Key Vault

Entities from the spec with the fields and rules the code relies on. Client-side entities live in
`divider-client::vault`; host-side ones in `divider-core::vault`; wire types in
`divider-proto::rpc`. File formats: contracts/vault-file.md; wire shapes: contracts/rpc.md.

## Vault (client, file `<config>/vault.json`)

| Field | Type | Rule |
|---|---|---|
| `format` | string | exactly `"divider-vault"` |
| `version` | u32 | `1`; a higher version is refused with "made by a newer Divider" |
| `generation` | u64 | +1 on every write; compared under the lock before applying an edit (research R3) |
| `identities` | list of Identity | v1: exactly one, `id = "owner"` |
| `projects` | list of ProjectEntry | ids unique |

States: `Locked` (file only) → `Unlocked` (identity decrypted in memory with the master password, projects decrypted lazily; or after recovery, below)
→ `Locked` on idle (default 15 min, `settings.toml [vault] idle_lock_minutes`, 1–1440), app exit or
explicit lock. Locking zeroizes decrypted data. Creating: password entered twice, non-empty,
at least 8 characters.

## Identity (in the envelope)

| Field | Type | Rule |
|---|---|---|
| `id` | string | `"owner"` in v1 |
| `recipient` | string | age X25519 recipient (`age1…`) |
| `secret` | string | armored age file holding the X25519 identity, encrypted to an scrypt passphrase recipient (work factor 2^18) |

Changing the password rewrites only `secret`.

**Recovery key** (not stored; derived on display): the decrypted identity string
`AGE-SECRET-KEY-1…` (age's Bech32 encoding: fixed prefix, checksum detects typos), shown upper-case
in groups of 6 characters for printing. Rules:

| Rule | Detail |
|---|---|
| show | at creation and on request; the master password is typed again even when unlocked; shown once per request, never copied to the clipboard automatically, never logged |
| confirm | creation finishes only after the owner types back 3 randomly chosen groups correctly |
| recover | input normalised (spaces/hyphens removed, case-folded); Bech32 checksum valid and its public key equal to `Identity.recipient`, else refused with nothing written; then new password twice → `Identity.secret` rewritten |
| replace | master password required; new X25519 identity; every project blob re-encrypted with the new recipient replacing the old one in `Project.recipients`; `Identity.recipient`/`Identity.secret` rewritten; new key shown and confirmed as at creation |

Backups made before a replacement still open with the old recovery key (stated in the UI).

## ProjectEntry (envelope) and Project (decrypted blob)

| Field | Type | Rule |
|---|---|---|
| `ProjectEntry.id` | uuid | equals `Project.id` inside the blob, else the blob is rejected |
| `ProjectEntry.blob` | string | armored age file encrypted to `Project.recipients` |
| `Project.id` | uuid | |
| `Project.name` | string | 1–64 characters, unique in the vault (case-insensitive) |
| `Project.locations` | list of Location | v1 UI creates exactly one; list kept for the team format |
| `Project.recipients` | list of string | v1: the owner's recipient; non-empty |
| `Project.items` | list of Item | names unique per project (case-insensitive); `env` unique per project |

## Location

| Field | Type | Rule |
|---|---|---|
| `host` | string | Divider host address: `local`, `wsl:<distro>`, or an SSH host name (spec 006) |
| `path` | string | absolute folder as returned by `vault.resolve` on that host (the repository root; for a linked worktree, its main folder) |

Uniqueness: one project per `(host, path)` in a vault.

## Item (vault key)

| Field | Type | Rule |
|---|---|---|
| `id` | uuid | stable across edits |
| `name` | string | 1–64 characters, no control characters |
| `env` | string | `[A-Za-z_][A-Za-z0-9_]{0,127}`, not reserved (below) |
| `value` | secret string | 1–16384 bytes, no NUL; hidden mode: only bytes 0x20–0x7E and tab (valid in an HTTP header) |
| `mode` | enum | `hidden` (default) \| `env` |
| `inject.hosts` | list of string | hidden: 1–16 patterns, each valid (below); env: must be empty |
| `inject.methods` | list of string or null | null = any; else 1–9 of `GET HEAD POST PUT PATCH DELETE OPTIONS CONNECT TRACE`, upper-case |
| `inject.header` | string or null | null = any request header; else a header name (`token` chars), compared case-insensitively |
| `version` | u32 | starts at 1, +1 on every change of `value`, `mode` or `inject` |
| `created_ms`, `updated_ms` | u64 | Unix ms |
| `updated_by` | string | `"owner"` in v1 (recipient id later) |
| `origin` | string | `typed` \| `import:.env` |
| `needs_domains` | derived | `mode = hidden` and `inject.hosts` empty → cannot be granted |

Host pattern: lower-case ASCII after IDNA; `name(.name)+` or `*.` followed by at least two labels;
optional `:port` (1–65535, default 443); no `*` alone, no `*` elsewhere, no scheme, no path; IP
literals allowed only exactly (no wildcard). `*.example.com` matches subdomains, not
`example.com`.

Reserved `env` names: `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `TERM`, `PWD`, `LANG`, any
`LC_*`, `LD_*`, `DYLD_*`, `BASH_FUNC_*`, `DIVIDER_*`, `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`,
`NO_PROXY` (any case), `NODE_USE_ENV_PROXY`, `NODE_OPTIONS`, and every trust variable of
contracts/proxy.md (`SSL_CERT_FILE`, `SSL_CERT_DIR`, `CURL_CA_BUNDLE`, `REQUESTS_CA_BUNDLE`,
`GIT_SSL_CAINFO`, `CARGO_HTTP_CAINFO`, `PIP_CERT`, `AWS_CA_BUNDLE`, `NODE_EXTRA_CA_CERTS`,
`DENO_CERT`), and `CLAUDE_CODE_OAUTH_TOKEN` (agent CLI logins stay with the agent CLI —
constitution IV; message: "agent logins are managed by the agent itself, not the vault").

## Grant (host, daemon memory only)

| Field | Type | Rule |
|---|---|---|
| `id` | u64 | daemon-local |
| `item` | uuid | from the vault item |
| `version` | u32 | item version at grant time |
| `name`, `env`, `mode`, `hosts`, `methods`, `header` | as Item | re-validated by the daemon with the same rules |
| `value` | Secret | zeroized when the last sharing session ends, on revoke, or after the handover hand-off |
| `placeholder` | Secret | hidden only; research R5; unique per grant |
| `project` | string | must match the creating session's project (research R4) |
| `sessions` | set of u64 | sessions sharing the grant (the creating session + inheriting helpers) |
| `source` | enum | per session: `owner` \| `inherited` |
| `uses` | u64 | successful replacements |
| `last_use_ms` | u64 or 0 | |
| `granted_ms` | u64 | |

Rules: per session, `env` names unique across its grants; a hidden grant exists in a session only
together with that session's Session proxy. State: `active` → `revoked` (removed from every
sharing session; hidden: no longer replaced; env: reported `exposed`) or `ended` (last session
ended). Neither state is persisted.

## Session proxy (host, per session with ≥ 1 hidden grant)

| Field | Type | Rule |
|---|---|---|
| `session` | u64 | |
| `listener` | loopback TCP socket | `127.0.0.1:<ephemeral>`; carried across a handover as a descriptor |
| `port` | u16 | baked into the session's `HTTPS_PROXY` |
| `open` | counter | open client connections, ≤ 256 (more get refused at accept) |
| `tunnels` | list of (client socket, upstream socket) | open blind tunnels; parked and carried across a handover as descriptors |
| `state` | enum | `serving` → `draining` (009 prepare: no accept, tunnels parked, ≤ 2 s for inspected requests) → `serving` (abort) or handed over |

## Certificate authority (host, per daemon)

| Field | Type | Rule |
|---|---|---|
| `key` | Secret (P-256) | memory only; carried in the handover header field `vault` |
| `cert` | DER | subject `CN=Divider session proxy <instance>`, `CA:true, pathlen:0`, valid 10 years (research R8) |
| `fingerprint` | string | first 16 hex of SHA-256 of `cert`; names the public files |
| `leaves` | cache host → (cert, key) | 24 h validity, memory only, not handed over (re-minted) |

Public files: `~/.divider/run/vault/ca-<fp>.pem`, `bundle-<fp>.pem` (research R8).

## Key badge (wire, in `SessionInfo.keys`)

| Field | Type | Rule |
|---|---|---|
| `name` | string | item name |
| `env` | string | variable name |
| `mode` | enum | `hidden` \| `env` |
| `source` | enum | `owner` \| `inherited` |

Never a value or placeholder.

## Audit entry (host and client JSONL)

| Field | Type | Rule |
|---|---|---|
| `t` | u64 | Unix ms |
| `event` | enum | host: `grant`, `inherit`, `revoke`, `use`, `refuse`, `end`, `handover`, `veto`; client: `create`, `unlock`, `unlock_failed`, `lock`, `add`, `edit`, `delete`, `reveal`, `import`, `grant_sent`, `revoke`, `password`, `backup`, `recovery_shown`, `recovered`, `recovery_failed`, `recovery_replaced` |
| `host` | string | host address (client log) or hostname (host log) |
| `session` | u64 or null | |
| `project` | string or null | folder path |
| `key` | string or null | item name |
| `mode` | enum or null | |
| `domain`, `method`, `status` | string/u16 or null | `use` and `refuse` only |
| `reason` | string or null | `refuse`: `host`, `method`, `header`, `upstream_tls`, `limit` (contracts/proxy.md); `veto`: text |
| `count` | u32 or null | `import`, `handover` |

Never: values, placeholders, URL paths or queries, header names other than the configured one.
Files 0600, rotated at 10 MB to `.1`.

## Import entry (client, transient)

| Field | Type | Rule |
|---|---|---|
| `line` | u32 | source line of the assignment |
| `env` | string | parsed name; invalid names listed but not importable |
| `value` | secret string | literal |
| `selected` | bool | default true for valid names |
| `suggested_hosts` | list | from the hint table (research R15) |
| `warnings` | list | e.g. `${…}` kept literally, duplicate name (last wins) |
