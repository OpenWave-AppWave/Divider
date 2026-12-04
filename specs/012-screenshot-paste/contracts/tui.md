# Contract: TUI paste hint

Extends spec 005 `contracts/tui.md`. Implemented in `crates/divider-cli/src/tui/app.rs`
(`on_paste`) and the hint bar.

## Rule

Every paste is forwarded to the pane exactly as today (`encode_paste`). Then, if the pasted text —
split on newlines, each line trimmed and unquoted (`'…'`, `"…"`) — is one or more absolute paths
(`X:\…` or `X:/…`, `\\server\share\…`, or starting with `/`):

| TUI connection | Condition | Hint (10 s, hint bar, muted text) |
|---|---|---|
| remote host (`--host H`, H not this machine) | every path exists on this computer | `That file is on this computer. Paste it with: divider paste --host H "<first path>"` |
| this machine's daemon (no `--host`, or `local`) | no path exists here | `That file is on your computer. Run there: divider paste --host <host> <file>` |

Otherwise no hint. A key press dismisses it early. The hint never blocks input.

## Not covered

- An image-only clipboard: Windows Terminal (and most terminals) send nothing for Ctrl+V, and
  Alt+V reaches the agent as a key; the TUI cannot see either.
- Reading the clipboard through OSC 5522 (kitty, Ghostty) — later work.

## Tests

`insta` snapshots of the hint bar for both rows; unit tests of the path recogniser (Windows,
UNC, POSIX, quoted, mixed text → no hint).
