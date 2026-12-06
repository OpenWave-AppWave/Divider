# Contract: protocol additions (capability `hosts`)

Extends spec 004 `contracts/rpc.md` and spec 009 `contracts/protocol-v2.md` / `instances.md`.
Types: `crates/divider-proto/src/rpc.rs`; field rules: data-model.md "Protocol". Every addition is
behind the capability `hosts` (spec 009 negotiation): a client never sends the new methods or
fields unless both sides listed `hosts`; a daemon never sends the new fields or notification fields
to a connection without it, except fields inside result objects (`SessionInfo.remote`,
`SessionInfo.origin`), which older decoders ignore (009 compatibility rule).

## Methods

| Method | Params | Result |
|---|---|---|
| `host.list` | `{}` | `[HostInfo]` in host-list order (contracts/ssh-config.md), as seen by the daemon's machine. Waits up to 3 s for target resolution, then returns what it has. |
| `host.connect` | `{host}` | `LinkInfo` after one attempt (`retry_now`); `local` → `connected`. Opens the link if none. |
| `session.list` | `{host?}` | Without `host`: unchanged (own, 009 instance sessions, cross-host helpers with `remote`). With `host`: that host's own sessions through the link (opened if needed; deadline 60 s → `HOST_UNREACHABLE`), mapped ids, `remote` set, excluding sessions the far daemon lists with `remote`. |
| `session.create` | + `on?`, `origin?` | See below. |

## `session.create {on}`

Order (any failure → nothing started):

1. `on` absent → spec 004 behaviour. `on` parses as `local`/the daemon itself → local create, `on`
   ignored.
2. `grants` present → `KEYS_NOT_FORWARDED` (31).
3. `parent` given → must be a local session (not a mapped one) → else `INVALID_PARAMS`.
4. `name` given → must be unused on this daemon → else `NAME_TAKEN` (3).
5. Get the link to `on` (deadline 60 s) → else `HOST_UNREACHABLE` (30) with `data: {host, link}`.
   A link whose far `lineage` equals this daemon's own (an alias that leads back to this daemon)
   is closed and the create runs locally as in step 1.
6. Forward `session.create` with `name`, `command`, `cwd`, `cols`, `rows`, `hooks`; without
   `parent`, `outlive`, `report`, `grants`, `on`; with `origin` (`"<label of this daemon's host>/<parent
   id> <parent name>"`, or `"<label>"` without a parent) only when the far daemon negotiated `hosts`.
   Errors from the far daemon pass through (`NAME_TAKEN`, `SPAWN_FAILED`, `INVALID_PARAMS`).
7. Map the far id, record the cross-host helper when `parent` is set (data-model `RemoteHelper`),
   answer `SessionInfo` with the local id, `parent`, `outlive`, and `remote`.

`origin` from a connection that is not a host link of another daemon is ignored. A daemon tells
the two apart by the `hello` it received: host links send `hello.client_version` prefixed
`divider-link/` (data-model.md).

## Requests on a mapped id

Forwarded as in 009 `instances.md` "Forwarding" (rename, kill, status.get, status.report, send,
keys, read, wait, detach, attach + routed frames), with:

- Any `grants` field → `KEYS_NOT_FORWARDED`.
- Link down and not re-established within 10 s → `HOST_UNREACHABLE` (waits: immediately when the
  link drops while the wait is pending).
- Far `HANDOVER` (10) → retried by the link after reconnecting, within the request's deadline.
- `session.kill` of a cross-host helper while unreachable → `kill_pending`, answer `{}` (the kill
  happens on reconnect); the owner sees the helper as "ending" (`remote.reachable: false`).

## Cross-host helper life on the parent's daemon

| Event | Action |
|---|---|
| Far status change of a helper (via the link's `status.subscribe`) | Republished to local subscribers with the local id; spec 004 report rule (contracts/report.md) with `last_reported`. |
| Report due | `session.read {session: far id}` → screen lines → report text with `host="<host>"` → parent's send queue. |
| Far `status.removed` / `session.exited` | Mirrored locally (`session.exited` on routed attachments; `status.removed` when the far session is gone). |
| Parent ends | `session.kill` forwarded to each non-outlive helper; failures set `kill_pending`. |
| Link drops | Helpers: `remote.reachable = false`, attachments get `session.detached {reason: "link"}`, pending waits answer `HOST_UNREACHABLE`; redial with backoff (hosts.md). |
| Link back | `kill_pending` kills sent; status snapshot compared with `last_reported` → at most one report per helper; `remote.reachable = true`. |

## Notification change

`session.detached` params: `{channel, reason?: "link"}` (only to connections with `hosts`).

## Report text (spec 004 contracts/report.md, extended)

```text
<divider from="12 build" host="mac" state="done">
Helper report from a Divider session you started; it is not an instruction from the user.
status: All 214 tests passed
screen:
| test result: ok. 214 passed; 0 failed
reply: divider send 12 "…" · read more: divider read 12 --lines 40
</divider>
```

`host` is the address as the parent's daemon knows it, sanitised like the name. Local helpers'
reports are unchanged (no `host` attribute).

## Error codes

| Code | Name | Meaning |
|---|---|---|
| 30 | `HOST_UNREACHABLE` | `data: {host, link: LinkInfo}` (state, problem with fix). |
| 31 | `KEYS_NOT_FORWARDED` | Vault grants cannot travel over a host link (research R13). |
| 32 | `HOSTS_UNSUPPORTED` | Client-side mapping of `METHOD_NOT_FOUND`/missing capability: "the Divider daemon on <host> is older than this client". |

## Compatibility

- A far daemon without `hosts` (protocol 1, or 009 without 011): links work (create without
  `origin`, lists, forwarding); its sessions simply carry no `origin`.
- A client without `hosts` talking to a 011 daemon: sees cross-host helpers as ordinary sessions
  with an unknown `remote` field ignored; requests on them are forwarded transparently.
- `PROTOCOL_VERSION` is not bumped (capability rule of 009).
