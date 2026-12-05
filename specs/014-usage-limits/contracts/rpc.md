# Contract: usage JSON-RPC additions (capability `usage`)

Extends spec 003 `contracts/status-rpc.md` and spec 009 `contracts/protocol-v2.md`. Types:
data-model.md "Protocol", in `crates/divider-proto/src/rpc.rs`. Protocol version stays 2; every
addition is behind the capability `usage` (spec 009 versioning rule).

## Negotiation

The daemon lists `usage` in `HelloResult.capabilities`; `divider-client` lists it in
`HelloParams.capabilities`. Only on a connection where both do:

- `status.subscribe` accepts `usage`;
- `usage.get` and `usage.report` exist;
- the daemon sends `usage.snapshot` and `usage.changed`.

On any other connection (protocol 1, or `usage` not negotiated) the daemon never sends a `usage.*`
notification, and `usage.*` requests answer `-32601 METHOD_NOT_FOUND`.

## Methods (client → daemon)

| method | params | result |
|---|---|---|
| `status.subscribe` | `{usage?: bool}` (default `false`) | `{}` — with `usage: true` the daemon queues `status.snapshot`, then `usage.snapshot`, then the response; afterwards the connection receives `usage.changed`. Calling it again re-sends both snapshots and replaces the flag. `status.unsubscribe` ends both. |
| `usage.get` | `{refresh?: bool}` (default `true`) | `UsageSnapshot`. With `refresh`, due probes (data-model `ProbeState`) start first; the answer comes when they finish or after 5 s, whichever is first, with whatever readings exist then. |
| `usage.report` | `{session, claude: ClaudeReport}` | `{}` — from `divider hook claude-statusline` and `divider hook claude` (contracts/claude-statusline.md). Validation below. |

### `usage.report` validation

- Whole params ≤ 16 KiB; `session` must name a live session of this daemon (else error 2
  `NO_SUCH_SESSION`); field limits from data-model `ClaudeReport`; numbers out of range,
  non-finite, or timestamps more than one year from now → `-32602` naming the field.
- `transcript_path`: accepted only if it canonicalises to a regular `.jsonl` file under
  `<config>/projects/` (`<config>` = the session's `CLAUDE_CONFIG_DIR`, else `~/.claude`); otherwise
  the field is dropped (the rest of the report is used) and one line is logged.
- Effects: `rate_limits` update the account of the session (identity: research R4; until known,
  a provisional `merge: host` account keyed by the config folder, replaced when the identity
  arrives); `cost_usd` sets the agent cost of conversation `session_id`; `transcript_path` adds the
  transcript (and its `subagents/` folder) to the session's tracked files; `model` sets the model.
  A report also marks the session's billing `subscription` when `rate_limits` is present.

## Notifications (daemon → client)

| method | params | when |
|---|---|---|
| `usage.snapshot` | `UsageSnapshot` | answer to `status.subscribe {usage: true}`, queued after `status.snapshot` and before the response |
| `usage.changed` | `UsageChanged` | a connection subscribed with usage, when accounts or session usage changed; at most one per second per connection, carrying every record changed since the last one (latest values) |

Both at `Control` priority (ordering with status notifications and the subscribe response).
A session's usage ends with its `status.removed` (no separate removal); accounts are never removed
by notification (dropped only from the next snapshot after 8 days without a reading).

## Relay (spec 009 `instances`, spec 011 host links)

The relaying daemon, when the other daemon's `hello` result lists `usage`, subscribes with
`status.subscribe {usage: true}` and:

| From the other daemon | Published to this daemon's usage subscribers |
|---|---|
| `SessionUsage` of a session it shows | same record, `session` mapped to the local id |
| `AccountUsage` — same-host instance relay | merged into this daemon's accounts (window rule: freshest `observed_ms` wins) |
| `AccountUsage` — host link (another host) | not forwarded (clients read that host directly) |

`usage.get` on the relaying daemon answers from its own state (relayed records included); it does
not forward the refresh.

## Error codes

| code | name | meaning |
|---|---|---|
| 60 | `USAGE_UNSUPPORTED` | client-side: the daemon did not negotiate `usage` ("the Divider daemon on <host> is older than this client") |

## Compatibility

- Older clients: never send the capability → nothing changes for them.
- Older daemons: `divider-client` sends no `usage` flag and maps `usage()` to
  `USAGE_UNSUPPORTED` without a request; desktop and TUI simply show no usage for that host.
- `StatusSubscribeParams` decoding on an older daemon ignores the unknown field, but the client
  never sends it there.
