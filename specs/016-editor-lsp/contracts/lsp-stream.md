# Contract: Stream kind `lsp`

Extends spec 009 `contracts/streams.md`. Opened by the client; needs capability `lsp`
(contracts/protocol.md); windows, chunking and cancellation as 009; data at `Background` priority.
Payload: LSP 3.17 JSON-RPC 2.0 messages. Server lifecycle, discovery and roots:
contracts/servers.md.

## Open

Params `LspParams {server, root}`: `server` is a name returned by `lsp.resolve` (built-in or from host
settings); `root` an absolute host folder (normally `lsp.resolve`'s `root`; any folder is accepted).

### Refusals (in order; message = JSON error object as 015's stream rule)

| Condition | Code |
|---|---|
| params invalid; unknown `server` name | `INVALID_PARAMS` |
| root path rules / missing / not a folder | `INVALID_PATH` (77) / `NOT_FOUND` (71) / `WRONG_KIND` (75) |
| host or server disabled in settings | `LSP_DISABLED` (105) |
| server command not found | `LSP_NO_SERVER` (101) |
| 16 `lsp` streams already on this connection | `LSP_LIMIT` (104) |
| server `Failed` less than 60 s ago | `LSP_START_FAILED` (102) |
| server not running and 8 running servers none of which is idle | `LSP_LIMIT` (104) |

Otherwise: accept (credit), attach to the running server for `(server, root)` or start it, and send
first a `$/divider/status` with the current state (`starting`, or `ready` with capabilities).

## Framing

- Each message is one UTF-8 JSON object followed by `\n` (no raw newline inside), in both
  directions; a message may span StreamData frames. At most 16 MiB per message: the daemon closes the
  stream with ERROR `INVALID_PARAMS` "message too large" for a larger client message; the client
  library drops a larger daemon message and closes the stream.
- The client sends no END while it uses the stream; END from the client = detach (as CANCEL, but
  the daemon answers END). The daemon sends END after status `stopped`.
- CANCEL from either side or the connection ending detaches the stream (below).

## Client → daemon

| Message | Daemon action |
|---|---|
| requests `textDocument/completion`, `completionItem/resolve`, `textDocument/hover`, `textDocument/definition`, `textDocument/references`, `textDocument/prepareRename`, `textDocument/rename`, `textDocument/formatting`, `textDocument/codeAction`, `codeAction/resolve`, `workspace/executeCommand`, `textDocument/diagnostic` | id replaced by the daemon's id, forwarded; the response gets the client's id back. Before `ready`: error `ServerNotInitialized` (-32002). `workspace/executeCommand` also marks this stream as the target of `workspace/applyEdit` for 10 s. Pulled diagnostics go to the requesting stream only (not cached). |
| `$/cancelRequest {id}` | mapped to the daemon id and forwarded (unknown ids ignored) |
| `textDocument/didOpen` | Documents rule below; `version` replaced |
| `textDocument/didChange` | Documents rule; `version` replaced |
| `textDocument/didSave` | forwarded when this stream holds the document |
| `textDocument/didClose` | Documents rule |
| responses (to forwarded `workspace/applyEdit`) | id mapped back, forwarded to the server |
| `initialize`, `initialized`, `shutdown`, `exit` | requests → error `InvalidRequest` (-32600); notifications dropped |
| any other request / notification | request → `MethodNotFound` (-32601) from the daemon; notification dropped (logged once per method and stream) |

Before `ready`, notifications are queued in order (≤ 32 MiB per stream, else ERROR `LSP_LIMIT`
"too much queued before the server was ready") and flushed after `initialized`.

## Documents (per server)

The daemon keeps `uri → {holders, driver, version}` (no text):

1. `didOpen` of a URI not open on the server → forwarded with `version: 1`; holders = {S}, driver S.
2. `didOpen` by S of a URI held by others → the server receives `didChange` with one full-text change
   (S's text) and the next version; S joins holders and becomes driver; the previous driver receives
   `$/divider/documentTaken {uri}`.
3. `didChange` from the driver → forwarded with the next version.
4. `didChange` from a holder that is not the driver → forwarded (S becomes driver, previous driver
   gets `documentTaken`) only if its first content change has no `range` (full text); otherwise
   dropped and S receives `documentTaken`.
5. `didChange`/`didSave` for a URI the stream does not hold → dropped.
6. `didClose` by S, or S detaching → S leaves holders; empty holders → `didClose` to the server;
   S was driver → driver none (the next change from a holder must be full text: it receives
   `documentTaken` at its next incremental change by rule 4).
7. A server restart clears the table; streams re-open their documents after status `ready` with
   `restarted: true`.

Clients: on `documentTaken`, the next change of that document is sent as one full-text change.
`version` values sent by clients are ignored; `publishDiagnostics` lose their `version`; results with
versioned document identifiers are passed unchanged and clients ignore those versions.

## Daemon → client

| Message | Rule |
|---|---|
| responses | to the stream that sent the request |
| `textDocument/publishDiagnostics` | URI canonicalised, `version` removed, stored in the server's cache (≤ 500 diagnostics per file kept, ≤ 20,000 per server; beyond: dropped and `$/divider/truncated {uri}` / `{}` sent once until it fits again), sent to every attached stream |
| `$/progress` | sent to every attached stream; active tokens (between `begin` and `end`) cached as the last `begin` merged with later `report`s |
| `window/showMessage` | sent to every attached stream (also generated from `window/showMessageRequest`) |
| `workspace/applyEdit` request | to the stream marked by `workspace/executeCommand` within 10 s, with a daemon id; its response mapped back; no such stream → the daemon answers `{applied: false, failureReason: "no editor is waiting for this edit"}` |
| `$/divider/status` | on attach; on every state change (`starting`, `ready` with `capabilities`, `positionEncoding`, `serverInfo`, `restarted`; `restarting`, `failed` with `message` and `data` of code 102, `stopped`) |
| `$/divider/documentTaken`, `$/divider/truncated` | as above |
| `$/divider/diagnosticRefresh {}` | sent to every attached stream when the server asks `workspace/diagnostic/refresh`; clients pull their open documents again |

Server-to-client requests the daemon answers itself (never forwarded): `workspace/configuration`
(per item: the `section`'s value from host settings `[lsp.servers.<name>.settings]`, the whole table
without section, else `null`), `client/registerCapability` and `client/unregisterCapability` (`null`,
recorded), `window/workDoneProgress/create` (`null`), `workspace/workspaceFolders` (`[{uri: root,
name: <folder name>}]`), `window/showMessageRequest` (`null`), `window/showDocument` (`{success:
false}`), `workspace/diagnostic/refresh` (`null`, plus `$/divider/diagnosticRefresh` to every
stream), others → `MethodNotFound`. `window/logMessage` and `telemetry/event` go to the server log;
other server notifications are dropped.

## Attach and detach

- Attach after `ready`: the stream receives `$/divider/status {state: "ready", …}`, then the cached
  `publishDiagnostics` of every file with diagnostics (in path order), then the cached active
  `$/progress` begins.
- Detach (END, CANCEL, connection end): pending requests from the stream get `$/cancelRequest` at
  the server and their responses are dropped; its documents are closed by rule 6; a pending forwarded
  `workspace/applyEdit` is answered `{applied: false}`; the server's idle timer starts when no stream
  remains.

## URIs

Canonical form (`divider_proto::lsp::uri`): `file://` + absolute path with each byte outside
`A–Z a–z 0–9 - . _ ~ /` percent-encoded (upper-case hex). Unix `file:///home/kc/a%20b.rs`; Windows
hosts `file:///C:/Users/kc/a.rs` (drive letter upper-case, `\` → `/`, `:` after the drive literal),
UNC `file://server/share/x.rs`. Decoding accepts `%3a`/`%3A`, lower-case drive letters, an empty or
`localhost` authority and unencoded characters. The daemon rewrites every JSON string value beginning
with `file:` in server messages, and every key of a `changes` object, to the canonical form, then
applies its alias table (real path of the root and of each open document whose real path differs →
the path the client used; longest prefix first). Client messages pass unchanged; clients build URIs
only with the same encoder from host paths received from the daemon.

## Positions

`positionEncoding` in the `ready` status is the server's choice (absent in its capabilities =
`utf-16`). The daemon never converts positions; clients convert between their editor's columns and
that encoding.

## Handover and reconnects

Streams end with their connection (009). After reconnecting, clients re-open their streams (the server
is the same process if it was still running) and re-send `didOpen` for every document with its
current text; after a handover the server starts anew (contracts/servers.md "Handover").
