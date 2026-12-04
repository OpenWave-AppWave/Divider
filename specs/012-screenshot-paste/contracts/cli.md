# Contract: `divider paste`

Extends spec 004 `contracts/cli.md` (target host, errors, JSON when piped) and spec 011
`contracts/cli.md` (exit 12). Implemented in `crates/divider-cli/src/paste.rs`.

```text
divider paste [--host HOST] [--to SESSION] [FILE]...
```

Run on the owner's computer (where the screenshot was copied). Uploads each file to HOST and
pastes its path into SESSION, without Enter.

## Arguments

- `--host HOST`: `local`, `wsl:<distro>`, an SSH host (spec 006/011). Without it, inside a Divider
  session the CLI uses that session's daemon (`DIVIDER_SOCKET`); outside one: exit 1 `no host
  given (and not inside a Divider session)` (spec 004 rule).
- `--to SESSION`: id or name. Without it: the running session with the most recent owner input
  (`SessionInfo.last_input_ms`, largest non-zero, own, relayed and cross-host sessions alike); none
  → exit 7 `no session has had input yet; name one with --to SESSION`.
- `FILE...`: files to paste, in order. Folders → exit 2 `<path> is a folder; paste files`.
  Without FILE: the clipboard — copied files if any, else the image (encoded as PNG); text only →
  exit 1 `the clipboard holds text, not an image; paste it as usual`; nothing → exit 1 `nothing to
  paste: the clipboard has no image or files`; no clipboard available (no display) → exit 1
  `no clipboard on this machine; run divider paste on the computer where you copied the image`.

## Behaviour

1. Read every input and check limits before connecting (20 MiB images, 100 MiB files): over →
   exit 1 `<label> is <n> MB; the limit is <m> MB`.
2. Connect (spec 002 rules, interactive prompts allowed); resolve the target; require the `paste`
   capability → else exit 1 `<host> runs an older Divider that cannot receive pastes`.
3. For each item: `paste_upload` then `paste_text(result.text)`; stop at the first failure.
4. Progress: on a terminal and when an upload runs longer than 1 s, one updating stderr line
   `uploading <label> · <sent> of <total> MB`; Ctrl+C cancels the current upload (nothing pasted
   for it) and exits 130.

## Output

Human (stdout), one line per file: `pasted <label> into NAME (id ID): PATH`. `<label>` is the file
name or `clipboard image`.

JSON (stdout not a terminal):
`{"session": 7, "name": "claude", "files": [{"label": "shot.png", "path": "/home/kc/.divider/paste/…", "size": 183204}]}`.
On failure after some files: the error object (spec 004) plus `"files"` with those pasted.

## Exit codes

Existing codes only: 0 success; 1 error (connection, clipboard, limits, refused upload, older
daemon); 2 usage (folders, bad flags); 3 `not_found` (`--to` unknown); 7 `needs_target`; 11
`exited` (the session ended before the paste); 12 `unreachable` (cross-host helper's host down,
spec 011); 130 interrupted.

## Help text (excerpt)

```text
Paste an image or files into a session's prompt on HOST, without pressing Enter.
Run it on the computer where you copied the screenshot (e.g. while using the TUI over SSH).
Files are kept on HOST for 24 hours (1 hour after the session ends); agents may keep their own
copy of an image in their transcript.
```

`divider paste` is not part of the agent manual (`divider --skill`): agents have no clipboard.
