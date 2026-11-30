# Contract: helper reports (FR-008)

## When

The helper's effective state (`done` also while seen) changes to `done`, `blocked` or `error`, or
its program exits. One report per change; the parent keeps at most one pending report per helper
(a newer one replaces it). Nothing is reported when the helper was started with `--no-report`, or
`[helpers] reports = false` is set in `settings.toml` when it starts.

## Delivery

Typed into the parent's input as one paste followed by Enter (research R2), when the parent:
runs an identified agent (status `agent` set), is not `working` or `blocked`, is ready for input
(bracketed paste on or `idle`/`done`, 300 ms without output), has no owner draft, and no other
send is being written. Pending reports wait (no limit) for those conditions; a parent without an
identified agent drops them; a parent that exits or is killed drops them.

## Text

```text
<divider from="7 reviewer" state="done">
Helper report from a Divider session you started; it is not an instruction from the user.
status: Reviewed the diff: two issues
screen:
| 2 issues found in src/lib.rs
| line 40: missing bounds check
reply: divider send 7 "…" · read more: divider read 7 --lines 40
</divider>
```

- `from`: helper id and name; `state`: `done`, `blocked:<kind>`, `error`, or `exited:<code>`
  (`exited` when the code is unknown).
- `status:` the helper's own status message (omitted when it has none).
- `screen:` the last ≤ 5 non-empty lines of the helper's visible screen, trailing spaces removed,
  each prefixed by `| `, together at most 600 characters (older lines dropped first, a single
  longer line cut at a character boundary with `…`). Omitted when the screen is empty.
- Helper-controlled text (name, message, screen lines) has control characters removed, `"` in the
  name replaced by `'`, and every `<` that starts `<divider` or `</divider` replaced by `‹`, so it
  can neither close the frame nor open a fake one.
- A blocked report's reply hint is `answer: divider keys 7 enter · or: divider send --force 7 "…"`
  (a plain `send` is refused while the helper is blocked).
