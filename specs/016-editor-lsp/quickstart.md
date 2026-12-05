# Quickstart: Main Editor with Language Servers

Contracts: [protocol](contracts/protocol.md), [lsp-stream](contracts/lsp-stream.md),
[servers](contracts/servers.md), [client-api](contracts/client-api.md),
[desktop](contracts/desktop.md), [cli](contracts/cli.md).

## 1. Automated (dev VPS)

```sh
. scripts/dev-env.sh
cargo test -p divider-proto lsp                           # language table, URI tables (unix+windows), capabilities, serde
cargo test -p divider-core lsp settings                   # framing, roots, discovery, login env, mux/documents/caches with the fake server, lifecycle, handover commit
cargo test -p divider-client lsp                          # LspConn, events, encoding tables
cargo test -p divider-desktop --no-default-features editor keys settings glass   # pure editor logic, keys, settings, contrast
cargo test -p divider-cli lsp                             # argument parsing, table snapshot
cargo test -p divider-cli --test e2e lsp                  # throwaway sshd: lsp ls/stop, reconnect keeps the server, handover stops it
cargo test -p divider-cli --test e2e -- --ignored lsp     # real rust-analyzer when on PATH: diagnostics, definition into a dependency, rename in 3 files
scripts/xwin.sh clippy                                    # Windows: core lsp (job objects, registry PATH, .cmd), desktop editor views
```

The e2e test writes a host `settings.toml` naming the fake server (a re-executed test binary, script
in `.fake-lsp.json` at the root), opens an `lsp` stream from a test client, checks `divider lsp ls
--host <sshd>` (JSON piped) lists it, cuts the SSH connection, reconnects and checks the same pid
serves the new stream with cached diagnostics replayed, starts a second build (handover) and checks
that no fake-server process remains afterwards and a new stream starts a new one, then `divider lsp
stop --all`.

## 2. Owner — Windows 11 PC, desktop, VPS host (primary)

Prepare: the desktop build from `artifacts/016/` and the matching `divider` on the VPS (the desktop
installs it). On the VPS: a Rust project (e.g. a checkout of Divider) with `rust-analyzer` on your
login PATH (`rustup component add rust-analyzer`); optionally a TypeScript project with
`npm i -g typescript typescript-language-server` and a Python file with `pyright`. An agent session
(`claude`) in the Rust project.

| # | Do | Expect |
|---|---|---|
| 1 | Select the agent's session; in the explorer click `src/main.rs` (or any `.rs`) | An editor card opens beside the terminal with a muted (preview) tab; Rust highlighting, line numbers, fold arrows. The path bar shows "Starting rust-analyzer…", then "rust-analyzer · Indexing …", then "rust-analyzer". |
| 2 | Click another file in the explorer | It replaces the preview tab. Double-click it → the tab becomes permanent (normal label). |
| 3 | Type something | The tab shows a dot instead of ×; the title-bar tab too. Undo back → the dot disappears. |
| 4 | Introduce a type error (`let x: u32 = "a";`) | A wavy underline within seconds; hover shows "Error: mismatched types … rustc(E0308)"; Problems (Ctrl+Shift+M) lists it under the file. |
| 5 | Type `x.` or press Ctrl+Space after an identifier | Completions appear; accept one that needs an import → the `use` line is added. |
| 6 | Hover a function; then put the cursor on it and press Ctrl+K Ctrl+I | Documentation popover both times. |
| 7 | F12 on a type from a dependency (e.g. `serde::Deserialize`) | The dependency's source opens (under `~/.cargo/registry`) at the definition; hovering there still works (no second rust-analyzer: `divider lsp ls --host vps` shows one). |
| 8 | Shift+F12 on a function used in several files | The explorer card switches to Search: "References to … · N in M files"; click one → opens there; "Back to search" restores your previous search. |
| 9 | F2 on a function used in 3 files, one of them not open; type a new name, Enter | All occurrences renamed; the not-open file is saved on the host (`git diff` in the terminal shows it); open files you hadn't modified are saved, a modified one keeps its dot. Notification "Renamed … in 3 files". |
| 10 | Ctrl+. on an unused import warning | "Remove unused import" (or similar); choosing it removes the line. |
| 11 | Shift+Alt+F on badly formatted code | rustfmt formatting as one undo step. Palette "Toggle format on save", edit, Ctrl+S → formatted and saved. |
| 12 | Ctrl+S on a file with CRLF line endings and on a script with the executable bit | On the VPS: `file x.txt` still says CRLF; `ls -l` keeps `x`. |
| 13 | Open a file and leave it unmodified; in the terminal run `echo '// agent' >> <file>` | Within a second the tab shows the new line, the cursor stays, the path bar says "Reloaded · 1s". |
| 14 | Modify the tab (don't save); run the `echo` again | A bar: "… changed on disk since you opened it. Your changes are kept." Compare → a side-by-side tab "On disk ↔ Your changes". Overwrite on disk → your text is on disk (`cat`). |
| 15 | Repeat 14 and choose Reload from disk → Reload; then Ctrl+Z | The disk version appears; Ctrl+Z brings your text back. |
| 16 | Modify the tab; in the terminal `rm <file>`; Ctrl+S | Path bar "Deleted on disk"; on save a bar "… was deleted on vps" with Recreate. |
| 17 | Close a modified tab (Ctrl+W); close the window with two modified tabs | "Save changes to …?" with Save / Don't save / Cancel; for the window, the list of files. |
| 18 | Ctrl+D twice on a word, type | Three cursors edit all three occurrences. Ctrl+/ comments the line; Ctrl+G 120 jumps to line 120; Ctrl+H replaces. |
| 19 | In a terminal pane press Ctrl+W, Ctrl+D, Ctrl+/ | They reach the shell as usual (delete word, EOF/logout warning, `^_`). |
| 20 | Open a Python file in a project without pyright installed | The editor works; the path bar says "No language server" with a tooltip naming the commands looked for. |
| 21 | Open a 300,000-line log (`seq 300000 > /tmp/big.txt`) and a 3 MB single-line JSON | Read-only large-file view ("Large file — read-only · 300,000 lines"); scroll is smooth; Ctrl+F finds; Ctrl+G 250000 jumps; "Edit anyway" offered for the JSON; "Open in terminal editor" opens `$EDITOR` in a new tab. |
| 22 | Open a PNG, a 100 MB file and a Latin-1 file (`printf 'caf\xe9\n' > l1.txt`) | Summaries with "Download to…" for the first two; the Latin-1 file opens read-only with "Not UTF-8 — read-only". |
| 23 | Disconnect the network for ~30 s, keep typing, reconnect | Tabs keep your text; saving while disconnected says your changes are kept; after reconnecting saving works and rust-analyzer does not re-index (the path bar never shows "Indexing" again; `divider lsp ls` shows the same PID). |
| 24 | Path bar server menu → "Open server log", then "Restart language server" | The log opens read-only; after restart the server indexes again and diagnostics return. |

## 3. Owner — update while editing (VPS, handover)

1. With a modified (unsaved) Rust tab and Problems showing errors, install the next build and connect
   with it (spec 009 handover).
2. Expect: the desktop reconnects; the tab still has your unsaved text; the path bar shows
   rust-analyzer starting and indexing again; diagnostics and Problems return; on the VPS
   `ps -u $USER | grep rust-analyzer` shows exactly one process (the new one).

## 4. Owner — native Windows host, WSL, another server

| # | Do | Expect |
|---|---|---|
| 1 | On **This computer** (native Windows host) open a TypeScript project file (typescript-language-server installed with npm, i.e. a `.cmd` shim) | Language features work; Problems show `C:\…` paths; Ctrl+click opens files under `C:\…`. |
| 2 | Close all editor tabs of that project and wait 10 minutes; Task Manager | The `node` processes of the server are gone. |
| 3 | In a **WSL** host open a Go file with gopls installed in `~/go/bin` (only on your shell's PATH) | gopls is found; edit another Go file of the package in the terminal → diagnostics in the open file update. |
| 4 | Edit a Python file whose project has `pyright` installed; in the terminal change a function signature in another (not open) file | Diagnostics in the open file update within a few seconds (records whether pyright watches by itself — research R8). Repeat with a TypeScript and a C++ (clangd) project if you use them. |

## 5. Owner — CLI

| # | Do | Expect |
|---|---|---|
| 1 | Local PowerShell: `divider lsp ls --host vps` | Table with rust-analyzer, state, PID, memory, root `~/…`. Piped (`| Out-String`) → JSON. |
| 2 | `divider lsp stop --host vps 1` | `stopped rust-analyzer (id 1) in ~/…`; an open Rust tab's path bar shows "rust-analyzer stopped"; its menu → Restart starts it again. |
