# Contract: TUI find-file picker

Extends spec 005 `contracts/tui.md` (key map, hint bar, pickers, palette). Implemented in
`crates/divider-cli/src/tui/finder.rs` (+ key map entry in `tui/keys.rs`, overlay drawing in
`tui/view`).

## Key and hint

- Prefix (default Ctrl+B) then `f`: open the picker. `f` is unused in spec 005's key map; the key
  map (`^B ?`) lists `f  find a file and open it in $EDITOR`.
- Hint bar: Normal mode adds `^B f file` after `^B i inbox`; Prefix mode adds `f file` after
  `i inbox`; spec 005's rule applies (items dropped from the right when narrow, "quit" kept). The
  picker's own hint row: `↑↓ move` · `enter open in $EDITOR` · `esc close`.

## Picker

- Overlay like the goto picker (rounded frame, title ` Find file · <root> `, root shortened with
  `~`): an input line, up to 20 result rows, a footer.
- Root: the active space's project (`SessionInfo.project` of its sessions, spec 005), else
  `fs.info.home`.
- Each keystroke → `fs.find {root, query, limit: 20}`; stale answers dropped; while `complete` is
  false the query repeats every 250 ms and the footer shows `indexing… 12,345 files`; otherwise
  `<matched> of <indexed> files` (+ ` · capped at 300,000`).
- Rows: `rel` with matched characters bold (shape signal, colour unchanged per DESIGN.md TUI
  rules); the selected row reversed. ↑/↓ or Ctrl+P/Ctrl+N move, Enter opens, Esc closes.
- Host without `files`: the picker shows `This host runs an older Divider without file features.`
  and closes on any key.

## Opening

Enter → `session.create` on the same daemon, as a new tab of the active space, cwd = root, name =
the file name, command by `fs.info.platform`:

- Unix: `["sh", "-c", "exec \"${VISUAL:-${EDITOR:-vi}}\" \"$1\"", "divider-edit", <path>]`
- Windows: `["powershell", "-NoProfile", "-Command", "& { param($p) if ($env:EDITOR) { & $env:EDITOR $p } elseif (Get-Command edit -ErrorAction SilentlyContinue) { edit $p } else { notepad $p } }", <path>]`

The tab closes like any session tab when the editor exits (spec 005 behaviour for exited
sessions).

## Tests (insta)

Picker overlay snapshots: indexing footer, results with bold matches, older-daemon message,
narrow terminal hint bar without `^B f`; unit test of the editor command per platform.
