# Quickstart: Screenshot Paste

Contracts: [protocol](contracts/protocol.md), [storage](contracts/storage.md),
[paste-text](contracts/paste-text.md), [client-api](contracts/client-api.md),
[cli](contracts/cli.md), [desktop](contracts/desktop.md), [tui](contracts/tui.md).

## 1. Automated (dev VPS)

```sh
. scripts/dev-env.sh
cargo test -p divider-proto paste                       # params/result serde, last_input_ms default
cargo test -p divider-core --lib -- paste upload        # sanitiser, quoting table, upload checks, sweep/cap with a fake clock, unsafe folder, send/paste order, host link
cargo test -p divider-client paste                      # MIME sniffing and limits
cargo test -p divider-cli --test e2e -- v2::paste       # in-process daemons: upload, refusals, cancel, restart after a cut (one file, one paste), relay
DIVIDER_OLD_BIN=<a 009-011 divider> cargo test -p divider-cli --test e2e -- --ignored an_older_daemons   # relayed older daemon refuses
cargo test -p divider-desktop --no-default-features paste settings   # classification, Ctrl+V/Alt+V routing (SC-002), BMP/TIFF → PNG, job queue, settings
cargo test -p divider-cli --bin divider paste           # CLI inputs, target choice, insta: paste hint rows
cargo test -p divider-cli --test e2e -- paste_files_over_ssh pastes_survive_a_handover   # throwaway sshd (SC-005, SC-007)
cargo test -p divider-cli --test e2e -- --ignored paste_upload_keeps                     # long: 100 MiB upload while a terminal echoes (SC-003)
scripts/xwin.sh clippy -p divider-core -p divider-client -p divider-cli -p divider-desktop -- -D warnings
```

The e2e test starts a session running `cat -v` (shows what it receives) and another running a
fake agent that reports `agent: omp` through OSC 7501, runs `divider paste --host <sshd> --to …
shot.png notes.txt`, and checks: two files under `~/.divider/paste/<lineage>-<id>/` with modes
0600 in a 0700 folder, names `<ts>-<sha8>-shot.png` / `<ts>-<sha8>-notes.txt`, the agent receives each
path once followed by a space (bracketed in the agent session, `@` prefix for omp), nothing under
the session's working directory, `SessionInfo.last_input_ms` set; then a second build connects
during a 30 MiB upload (handover) and the upload ends with exactly one file and one paste.

## 2. Owner — Windows 11 PC, desktop, agents on the VPS (primary)

Prepare: the new desktop build from `artifacts/001/` (and `divider.exe` from `artifacts/002/` for §3); in the desktop open the VPS host and start
three sessions there: `claude`, `codex`, `omp` (spare: a plain shell).

| # | Do | Expect |
|---|---|---|
| 1 | Win+Shift+S, select a region; click the `claude` pane; press **Ctrl+V** | Within ~1 s Claude's prompt shows `[Image #1]` (Claude turned the pasted path into an attachment); nothing was submitted. Type "what is this?" + Enter: Claude describes the screenshot. |
| 2 | On the VPS: `ls -la ~/.divider/paste/*/` | One folder `<16 hex>-<id>` with mode `drwx------`, the file `-rw-------`, named `2026…Z-<8 hex>.png`. Nothing new in the session's project (`git status` clean). |
| 3 | Repeat 1 with **Alt+V**, **Ctrl+Shift+V**, **right click** | Each attaches one more image. |
| 4 | Copy some text; press **Ctrl+V** in the `claude` pane | Same as before this build (Claude reacts to its own Ctrl+V: "no image found" or similar). Ctrl+Shift+V pastes the text. |
| 5 | In the `codex` pane: paste two screenshots one after the other, then Enter | Codex lists two images (one paste per image). Repeat 10× across steps 1/5 for SC-006: every try attaches. |
| 6 | In the `omp` pane: paste a screenshot mid-sentence (`look at ` + Ctrl+V + `please`) | omp shows the image as attached (`@…png`). If omp only shows the path as text, note it: the omp row of contracts/paste-text.md needs changing. |
| 7 | In a shell pane: type `file `, press Ctrl+V with a screenshot, then Enter | `file` reports a PNG image: the path is valid on the VPS. |
| 8 | Ctrl+Shift+K → "Turn off image paste on Ctrl+V and Alt+V"; Ctrl+V with a screenshot in the `claude` pane | Claude receives the plain key (its own message, no upload). Ctrl+Shift+V still attaches. Turn it back on. |
| 9 | Drag two PNG files and one folder from Explorer onto the `claude` pane | While dragging: a ring and "Paste 3 files into claude on vps"; after the drop: two images attached, a notification says the folder was skipped. |
| 10 | Drag a 90 MB zip onto the shell pane; press **Esc** while "Uploading file · … of 90 MB" shows | Upload stops, nothing pasted; on the VPS `ls ~/.divider/paste/.tmp` is empty. Drop it again and let it finish: the path appears; typing in another pane stays responsive during the upload. |
| 11 | Copy a 25 MB image (e.g. a huge PNG opened in Paint, Ctrl+A, Ctrl+C) and Ctrl+V | Notification "image is 25 MB; the limit is 20 MB"; nothing uploaded. |
| 12 | Start `claude` on **This computer** (native Windows host) and paste a screenshot | Path `C:\Users\<you>\.divider\paste\…png` (quoted if your profile name has a space); Claude attaches it. |
| 13 | Start `claude` in a **WSL** distro host and paste | Path `/home/<you>/.divider/paste/…png`; attached. |
| 14 | Open a session that belongs to an older Divider build (listed with the old build mark) and paste | Notification: it belongs to an older Divider that cannot receive pastes. |

## 3. Owner — TUI in Windows Terminal + `divider paste` on the PC

| # | Do | Expect |
|---|---|---|
| 1 | In Windows Terminal: `ssh vps`, `divider tui`, open the `claude` session and type a few letters | — |
| 2 | Second Windows Terminal tab (local PowerShell): Win+Shift+S, then `divider paste --host vps` | Prints `pasted clipboard image into claude (id N): /home/…png`; the TUI pane shows `[Image #…]` in Claude's prompt after your letters. |
| 3 | `divider paste --host vps C:\Users\<you>\Pictures\a.png .\b.png` | Two lines printed, two attachments, in that order. |
| 4 | `divider paste --host vps --to codex` with a screenshot | Goes to the `codex` session instead. |
| 5 | Copy text; `divider paste --host vps` | Exit 1: "the clipboard holds text, not an image; paste it as usual". |
| 6 | Drag `a.png` from Explorer into the TUI window | The path text reaches the agent as before, and the hint bar says the file is on your computer, with the `divider paste` command. |
| 7 | `divider paste --host vps \| Out-String` | JSON with `session`, `name`, `files`. |

## 4. Retention (VPS)

1. End a session that has pasted files (`divider kill vps <id>`): `ls ~/.divider/paste/` still shows
   its folder with `.ended`; about an hour later (≤ 70 min) the folder is gone.
2. Age rule without waiting a day: `touch -d '25 hours ago' ~/.divider/paste/<folder>/<file>`;
   within 10 minutes the file is gone while its session still runs.
3. Cap: `divider paste --host vps big1.bin … big6.bin` (each ~95 MB): `du -sh ~/.divider/paste`
   never exceeds 512 MB; the oldest files disappear first.

## 5. Update while pasting (VPS, handover)

1. With a session that has a pasted file, install the next build and connect with it (spec 009):
   the file is still at the same path; pasting again works; ending the session removes its folder an
   hour later.
2. Start dropping a 90 MB file, and while it uploads connect a newer build from another machine
   (or the CLI): the desktop shows the host reconnecting, the upload restarts by itself, and the
   path is pasted exactly once.

## 6. Privacy note for the owner

Pasted files are readable only by you on the host and deleted after 24 h (1 h after the session
ends). Claude Code and Codex keep their own copy of attached images in their session transcripts
(`~/.claude/projects/…`, `~/.codex/sessions/…`); deleting those is up to you.
