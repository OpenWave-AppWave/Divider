# Contract: Protocol additions (capability `lsp`)

Extends spec 009 `contracts/protocol-v2.md` and `streams.md`, spec 015 `contracts/protocol.md`
(paths, `RpcError.data`, codes 70–79). Types: `crates/divider-proto/src/lsp.rs` (data-model.md
"Protocol"). Stream kind: contracts/lsp-stream.md. Server rules: contracts/servers.md.

## Capability

`lsp` — methods `lsp.resolve`, `lsp.list`, `lsp.stop`, `lsp.lines` and stream kind `lsp`. Announced by
every 016 daemon (Linux, macOS, Windows) together with `streams` and `files`. A client uses them only
when `lsp`, `files` and `streams` are all negotiated; otherwise `divider-client` fails with
`LSP_UNSUPPORTED` (100, client-side) without sending anything. `PROTOCOL_VERSION` is not bumped
(009 versioning rule).

## Stream priority (009 addition, additive)

A stream kind may declare the priority of its data frames; `lsp` declares `Background` for
StreamData and END in both directions (009's default for every other kind stays `Bulk`).
StreamOpen/Credit/CANCEL/ERROR/REFUSED stay `Control`. Implemented as a priority chosen by the
opener's and acceptor's kind registration — no wire change (priority is local to each sender).

## Paths

Path parameters follow 015 "Paths" (absolute host path or `~`; `.`/`..` refused → `INVALID_PATH`
77). Results carry absolute host paths. File URIs inside `lsp` streams follow the canonical form of
`divider_proto::lsp::uri` (contracts/lsp-stream.md "URIs").

## Methods

Every method may also answer `INVALID_PARAMS` (-32602), `LSP_DISABLED` (105, host setting
`[lsp] enabled = false`; not for `lsp.list`/`lsp.stop`) and `HANDOVER` (10).

### `lsp.resolve`

`{paths}` (1–100) → `{items: [Resolved]}`, same order. Pure: reads settings, file names, marker files
and the discovery cache; never starts a server.

- `language`: `languages::language_for(file name)`; none → `available: false, reason:
  "unknown_language"`, `server`/`root` null.
- `server`: the first candidate (contracts/servers.md "Discovery") found on the login PATH →
  `available: true`; none found → `server` = first candidate's name, `available: false, reason:
  "no_server"`, `tried` = every candidate's command name; disabled in settings (all candidates)
  → `reason: "disabled"`; no usable root (contracts/servers.md "Roots") → `reason: "no_root"`,
  `root: null`.
- `root`: contracts/servers.md "Roots" (also computed when not available, for display).
- A path that does not exist is resolved by its name (a new, unsaved file still gets a language);
  invalid paths → `INVALID_PATH` naming the first.

### `lsp.list`

`{}` → `{servers: [ServerInfo]}` sorted by `id`: every server in any state except removed.
`rss` (bytes) on Linux from `/proc/<pid>/status` `VmRSS` of the server process (not its children);
absent elsewhere.

### `lsp.stop`

`{id}` or `{all: true}` → `{stopped: n}`. Stops gracefully (contracts/servers.md "Stop"); attached
streams receive `$/divider/status {state: "stopped"}` then END. Unknown id → `LSP_NO_SERVER` (101)
with message "no language server with id <id>".

### `lsp.lines`

`{locations: [{path, line}]}` (1–1,000; `line` 0-based) → `{lines: [string | null]}`, same order.
For each location: the line's text without its line break, cut to 500 bytes at a UTF-8 boundary with
`…` appended when cut; `null` when the file is missing, unreadable, binary (NUL in its first 8 KiB),
over 16 MiB or the line does not exist. Files are read once per call (grouped by path), at most 8 MiB
total read per call (later locations `null`).

## Error codes (added)

Rust constants carry an `LSP_` prefix (`code::LSP_NO_SERVER`, …). Codes 106–109 are reserved for
later language-feature work.

| Code | Name | Where | `data` |
|---|---|---|---|
| 100 | `LSP_UNSUPPORTED` | client side only | — |
| 101 | `LSP_NO_SERVER` | `lsp` REFUSED, `lsp.stop` | `{language?, tried: [string]}` |
| 102 | `LSP_START_FAILED` | `$/divider/status` `failed` message; `lsp` REFUSED when the server failed < 60 s ago | `{server, reason, stderr: string /* last 4 KiB */}` |
| 103 | `LSP_SERVER_EXITED` | LSP error responses to requests pending when a server exits | — |
| 104 | `LSP_LIMIT` | `lsp` REFUSED (server limit; > 16 streams on the connection) | `{max}` |
| 105 | `LSP_DISABLED` | methods, `lsp` REFUSED | `{server?}` |

Messages are complete sentences shown to the owner as is ("No language server for Python on vps
(looked for pyright-langserver, basedpyright-langserver, pylsp).").

## Compatibility

- A daemon never sends anything `lsp`-related to a protocol-1 connection or to a connection without
  `lsp` (009 rule). Older clients are unaffected.
- A 016 client with a 015 daemon (`files` without `lsp`): the editor works without language
  features ("Language features need a newer Divider on <host>"); with an older daemon (no `files`):
  015's message.
- The 009 `instances` relay and 011 host links do not forward `lsp.*` methods or kinds: language
  servers belong to the host; each client talks to the daemon of the host it shows.
- Handover (009): nothing is added to the handover state; `lsp.*` calls pending at the freeze are
  answered `HANDOVER`; streams end with the connection (contracts/servers.md "Handover").

## Logging

Method, server, root, sizes, outcome, duration; never document text, completion items, hover text or
diagnostic messages (FR-029).
