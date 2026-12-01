# Contract: Session proxy and session environment

Owner: `divider-core::vault::proxy`. Applies only to sessions holding at least one hidden grant;
other sessions get none of the variables below and no listener (FR-012).

## Session environment additions

| Variable | Value |
|---|---|
| `<grant.env>` (hidden) | the grant's placeholder |
| `<grant.env>` (env) | the real value |
| `HTTPS_PROXY`, `https_proxy` | `http://127.0.0.1:<port>` (the session's listener) |
| `NO_PROXY`, `no_proxy` | `localhost,127.0.0.1,::1` |
| `NODE_USE_ENV_PROXY` | `1` (Node ≥ 24.5 built-in `fetch`/`https` honour the proxy only with it) |
| `SSL_CERT_FILE`, `CURL_CA_BUNDLE`, `REQUESTS_CA_BUNDLE`, `GIT_SSL_CAINFO`, `CARGO_HTTP_CAINFO`, `PIP_CERT`, `AWS_CA_BUNDLE` | `~/.divider/run/vault/bundle-<fp>.pem` (host roots + daemon CA) |
| `NODE_EXTRA_CA_CERTS`, `DENO_CERT` | `~/.divider/run/vault/ca-<fp>.pem` (daemon CA only) |

`HTTP_PROXY`/`ALL_PROXY` are not set: keys are never injected into plain HTTP, so plain HTTP need
not pass through the proxy. Env-mode-only sessions get only `<grant.env>=value`.

## Listener

- `127.0.0.1:<ephemeral>` per session (IPv4 loopback only), created at `session.create`, closed when
  the session ends, carried across a handover (contracts/handover.md).
- At most 256 concurrent client connections per session; further connections are closed at accept
  and counted (one audit `refuse` with reason `limit` per minute at most).
- Request head limit 64 KiB; header read timeout 30 s; idle keep-alive 90 s.

## Request handling

1. **Only `CONNECT host:port`.** Any other method or absolute-form request → `405`, body
   `divider: this proxy only tunnels HTTPS (CONNECT)`.
2. **Decide inspection.** `host` lower-cased (IDNA), port default 443. If any hidden grant of the
   session has a host pattern matching `host:port` → *inspect*; else → *tunnel*: reply
   `200 Connection Established`, connect to `host:port` (DNS by the daemon), relay bytes both
   ways until either side closes. Tunnels are not audited per connection.
3. **Inspect.** Reply `200`, accept TLS from the client with a leaf certificate for `host` minted by
   the daemon CA (ALPN offered: `http/1.1` only). Connect upstream with TLS: SNI `host`, roots =
   host trust store (`rustls-native-certs`), never the daemon CA; certificate errors → `502` to the
   client with body `divider: upstream certificate for <host> is not valid`, audit `refuse` reason
   `upstream_tls`. Then serve HTTP/1.1 requests on the connection one by one.
4. **Per request**, for each hidden grant G of the session whose placeholder occurs in any request
   header value:
   - `host:port` not matched by G's patterns → refuse, reason `host`;
   - G.methods set and the method not in it → refuse, reason `method`;
   - G.header set and the placeholder occurs in another header → refuse, reason `header`;
   - otherwise replace every occurrence in the allowed header values with G's value.
   Refuse = respond `403` with header `x-divider-refused: <reason>` and body
   `divider: key "<G.name>" is not allowed for <METHOD> <host> (<reason>)`; nothing is sent
   upstream; audit `refuse`.
5. **Requests that carried at least one value**: set `accept-encoding: identity`; forward; scrub the
   response (below); audit `use` with domain, method and status; increment `uses`, set
   `last_use_ms`.
6. **Requests without placeholders** on an inspected connection are forwarded unchanged and not
   audited.
7. **Upgrade** (`connection: upgrade`, e.g. WebSocket): steps 4–5 apply to the handshake; after a
   `101` both directions are relayed raw (no scrubbing after the upgrade).
8. Placeholders in URLs or bodies are never replaced (they reach the service as useless strings).

## Response scrubbing (requests that carried values)

- Headers: every occurrence of a carried value in a response header value → its placeholder.
- Body without `content-encoding` (or `identity`): streaming replacement; after each chunk, emit all
  but the longest suffix that is a proper prefix of any carried value; flush at end of body.
- Body with another encoding: forwarded unchanged; the `use` audit entry gets `"scrub": "skipped"`.

## Errors to the client

| Situation | Response |
|---|---|
| upstream DNS/connect failure | `502`, body `divider: cannot reach <host>: <error kind>` |
| upstream TLS invalid | `502` (above) |
| refused placeholder use | `403` (above) |
| draining for a handover | new connections wait in the kernel backlog; none are refused |

## Handover behaviour

Inside spec 009's prepare step (contracts/handover.md): stop `accept` on every listener
(connections queue in the backlog); tunnels stop reading, flush what they already read and park
their two sockets (they continue in the new daemon); inspected connections finish the request in
progress for up to 2 s, then are closed. Resume (abort): accept again, parked tunnels continue.

## What is never written anywhere

Values, placeholders, request paths and queries, request or response headers and bodies, leaf
keys, the CA key. The only files are the two public PEM files.
