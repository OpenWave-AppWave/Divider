# Contract: Protocol additions (JSON-RPC over the spec 002/009 frames)

All additions are additive. They are offered only by daemons that declare the capability `vault`
in `hello` (spec 009 `HelloResult.capabilities`). `divider-client` MUST NOT send `grants` to a daemon without
that capability: older daemons ignore unknown fields and would start the session without keys
after having received their values.

Nothing in these messages is logged by the daemon or the client. `Secret` fields serialize as plain
JSON strings on the wire and print as `***` in `Debug`.

## `session.create` — new option `grants`

Sent in the same params object as `CreateParams` (field of `CreateOptions`, default empty).

```json
{
  "name": null, "command": ["claude"], "cwd": "/home/kc/code/shop", "cols": 120, "rows": 40,
  "grants": [
    {
      "item": "b2a0…", "version": 3,
      "name": "OpenAI", "env": "OPENAI_API_KEY", "mode": "hidden",
      "value": "sk-proj-…",
      "project": "/home/kc/code/shop",
      "hosts": ["api.openai.com"], "methods": null, "header": null
    },
    {
      "item": "c9d1…", "version": 1,
      "name": "Postgres", "env": "DATABASE_URL", "mode": "env",
      "value": "postgres://…",
      "project": "/home/kc/code/shop",
      "hosts": [], "methods": null, "header": null
    }
  ]
}
```

Daemon behaviour, in order (any failure → no session, no value retained):

1. Capability present, `grants` ≤ 32 entries.
2. Validate each grant with the Item rules of data-model.md (env name, reserved names, value bytes,
   hosts, methods, header); duplicate `env` across explicit + inherited grants → error.
3. Compute the session's project from `cwd` (`project_of`); every grant's `project` must match it
   (research R4: equal, or the session's project is a linked worktree of it).
4. With `parent`: add the parent's hidden grants if the projects match (research R12).
5. For hidden grants: create placeholders, the session proxy listener, the CA if needed; add the
   proxy and trust variables (contracts/proxy.md) and `env=placeholder`. For env grants: add
   `env=value`.
6. Spawn. On spawn failure, zeroize and drop the new grants and the listener.
7. Audit `grant` per explicit grant, `inherit` per inherited one.

Result: the usual `SessionInfo`, now with `keys`.

## `SessionInfo.keys`

```json
"keys": [
  { "name": "OpenAI", "env": "OPENAI_API_KEY", "mode": "hidden", "source": "owner" },
  { "name": "Postgres", "env": "DATABASE_URL", "mode": "env", "source": "owner" }
]
```

`#[serde(default, skip_serializing_if = "Vec::is_empty")]`; empty from older daemons.

## `vault.grants`

Params: `{ "session": "7" }` (optional; id or name). Result:

```json
{ "grants": [
  { "session": 7, "item": "b2a0…", "version": 3, "name": "OpenAI", "env": "OPENAI_API_KEY",
    "mode": "hidden", "source": "owner", "hosts": ["api.openai.com"], "methods": null,
    "header": null, "project": "/home/kc/code/shop", "granted_ms": 1764550900000,
    "uses": 12, "last_use_ms": 1764551000000, "shared_with": [9] }
] }
```

One row per (session, grant). Never values or placeholders.

## `vault.revoke`

Params: `{ "session": "7", "item": "b2a0…" }` or `{ "session": "7" }` (all grants of the session)
or `{ "item": "b2a0…" }` (that item in every session). Result:

```json
{ "revoked": [ { "session": 7, "name": "OpenAI", "mode": "hidden" },
               { "session": 9, "name": "OpenAI", "mode": "hidden" } ],
  "exposed": [ "Postgres" ] }
```

Revoking removes the grant from every session sharing it (FR-025). `exposed` lists env-mode keys
whose values stay in the processes (the UI recommends rotation). The proxy stops replacing
immediately (next request; SC-008). Audit `revoke` per row. A session whose last hidden grant is
revoked keeps its proxy listener (its environment still points at it) as a pure blind tunnel.

## `vault.audit`

Params: `{ "limit": 200, "before": 1764551000000 }` (both optional; limit 1–2000, default 200).
Result: `{ "entries": [AuditEntry…] }` newest first, from the host log and its `.1` file
(data-model.md Audit entry).

## `vault.resolve`

Params: `{ "path": "~/code/shop/src" }` (`~` expanded by the daemon). Result:
`{ "project": "/home/kc/code/shop", "main": null }`, or for a linked worktree
`{ "project": "/home/kc/code/shop-wt1", "main": "/home/kc/code/shop" }`. Error
`INVALID_PARAMS` when the path does not exist or is not a directory. Used by clients when the owner
adds a project; the vault stores `main` when present, else `project`.

## Error codes

| Code | Name | When |
|---|---|---|
| 20 | `KEY_REJECTED` | a grant fails validation; `data: { "item": "…", "reason": "…" }` |
| 21 | `KEY_PROJECT_MISMATCH` | a grant's project does not match the session's project |
| 22 | `NO_SUCH_GRANT` | `vault.revoke` matched nothing |

Codes 10–19 are left for spec 009. `METHOD_NOT_FOUND` from a daemon without `vault` is mapped
by the client to "host's Divider is too old for keys".

## Client API (`divider-client`)

- `Client::capabilities()` — from `hello` (spec 009).
- `create_session_with(params, options)` — unchanged signature; `CreateOptions.grants` new.
- `vault_grants(session: Option<&str>)`, `vault_revoke(...)`, `vault_audit(limit, before)`,
  `vault_resolve(path)`.
