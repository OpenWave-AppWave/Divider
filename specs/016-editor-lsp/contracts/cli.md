# Contract: `divider lsp`

Extends spec 004 `contracts/cli.md` (target host, errors, JSON when piped). Implemented in
`crates/divider-cli/src/lsp.rs` on the client library (contracts/client-api.md). Not part of the
agent manual (`divider --skill`).

```text
divider lsp ls   [--host HOST]
divider lsp stop [--host HOST] (ID | --all)
```

## Common

- `--host HOST`: `local`, `wsl:<distro>`, an SSH host (specs 006/011). Without it: inside a Divider
  session the session's daemon (`DIVIDER_SOCKET`), outside one exit 1 `no host given (and not inside a
  Divider session)` (spec 004 rule).
- The host must offer `lsp` → else exit 1 `<host> runs an older Divider without language features`.

## `ls`

Human (one line per server, columns aligned, root shortened with `~`):

```text
ID  SERVER                      STATE     PID     CLIENTS  DOCS  MEMORY  ROOT
1   rust-analyzer               ready     41233   2        5     1.4 GB  ~/src/divider
3   typescript-language-server  starting  41502   1        1     -       ~/src/site
```

`failed` rows add the message on the next line, indented. No servers: `no language servers running`.
JSON (piped): `{"servers": [ServerInfo…]}` (data-model.md).

## `stop`

`stop ID` → `stopped rust-analyzer (id 1) in ~/src/divider`; `stop --all` → `stopped 2 language
servers`. JSON: `{"stopped": 1}`. Unknown id → exit 3 `not_found` "no language server with id 7".
Neither ID nor `--all` → exit 2 (usage).

## Exit codes

Existing codes only (spec 004): 0, 1 (connection, older daemon, `LSP_DISABLED`), 2 usage, 3 `not_found`.

## Tests

`cli` unit tests for argument parsing and table formatting (insta snapshot of the human table with a
failed row); e2e through the throwaway sshd: start a fake server via an `lsp` stream opened by a test
client, `divider lsp ls --host <sshd>` lists it (JSON piped), `divider lsp stop --all` stops it (the
fake server's process is gone).
