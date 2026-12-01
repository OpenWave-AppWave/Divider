# Quickstart: Remote Files

Contracts: [protocol](contracts/protocol.md), [streams](contracts/streams.md),
[client-api](contracts/client-api.md), [desktop](contracts/desktop.md),
[drag-out-windows](contracts/drag-out-windows.md), [cli](contracts/cli.md), [tui](contracts/tui.md).

## 1. Automated (dev VPS)

```sh
. scripts/dev-env.sh
cargo test -p divider-proto fs                          # serde round trips, RpcError.data, v1 decoding
cargo test -p divider-core fs upload                    # paths/names, ignored, etag, commit, ops, watch, index, search, transfer kinds
cargo test -p divider-core paste                        # 012 tests unchanged on the extended upload core
cargo test -p divider-client files                      # typed calls, resume, restart on change, sanitiser, tar safety
cargo test -p divider-desktop files keys settings       # explorer model, transfers, quick open, search, file card, keys
cargo test -p divider-cli tui                           # insta: finder overlay, hint rows
cargo test -p divider-cli --test e2e files              # throwaway sshd: files put/get/ls, resume after kill, handover mid-upload, conflicts
cargo test -p divider-cli --test e2e -- --ignored files # long: 1 GiB vs echo (SC-005), 100k-file index/search timings (SC-003/004), memory (SC-010)
scripts/xwin.sh clippy                                  # Windows: core fs/platform, desktop, vendored drag-out patch
```

The e2e test creates a fixture repository (nested `.gitignore`, a 20,000-file ignored
`node_modules`, a symlink, an empty folder), checks `divider files ls --host <sshd>` marks the
ignored entries, uploads a 64 MiB file, kills the SSH connection at ~30 %, re-runs the same
`put` and checks it resumed (`resumed_from > 0`) with an identical SHA-256, round-trips the folder
with `get` (empty folder present, link skipped and counted), starts a second build during a 30 MiB
upload (handover) and checks the upload completes once, and checks a stale-version save is refused
with `CONFLICT` after the file was rewritten with the same size in the same second.

## 2. Owner — Windows 11 PC, desktop, VPS host (primary)

Prepare: the desktop build from `artifacts/015/` and the matching `divider` on the VPS (the desktop
installs it). On the VPS have a repository with `node_modules` (or `npm i` in any JS project) and
an agent session (`claude`) whose working directory is inside it.

| # | Do | Expect |
|---|---|---|
| 1 | Open the desktop, select the `claude` session | The explorer card (left of the terminals) shows the repository root of that project, folders first; `node_modules`, `.git`, build output are dimmer; the root line says "Following claude". |
| 2 | Hover a dim entry | Tooltip ends with "ignored by .gitignore". |
| 3 | Expand `src`, then `node_modules` | `src` opens instantly; `node_modules` shows "Loading…" briefly then its entries (dim). |
| 4 | In the `claude` terminal: `touch src/new.txt; mkdir src/d; rm src/new.txt` (or let the agent work) | The tree follows each change within about a second, without clicking. |
| 5 | Open a source file (Enter / double-click) | A file card opens beside the terminal: line numbers, monospaced, "Read-only"; Ctrl+F finds text. In the terminal: `echo // x >> <that file>` → the card shows the new line and "Reloaded · 1s". |
| 6 | Open a PNG and a 20 MB log | "Binary file · … KB" / "Too large to preview · 20 MB" with "Download to…". |
| 7 | Press **Ctrl+Shift+P** (also Ctrl+P while the explorer has focus); type part of a file name | Matches appear as you type, best first, matched letters bold; no `node_modules` files. Type `main.rs:10` + Enter → opens at line 10. In a terminal, plain Ctrl+P still goes to the program (shell history). |
| 8 | Create a file in the terminal, then search it with Ctrl+Shift+P within ~10 s | Found. |
| 9 | **Ctrl+Shift+F**, type a word used in the project | Results grouped by file stream in; summary "N results in M files"; click a result → file card at that line. Type a regex with the `.*` toggle; type `(` → the reason is shown. Press Esc during a long search → it stops. |
| 10 | Drag two files and a folder (with an empty subfolder) from Explorer onto `src` | Overlay "Upload 3 items to src on vps"; after the drop the Transfers footer shows progress; items appear in the tree. On the VPS: `sha256sum` matches your PC's `Get-FileHash`; the empty subfolder exists. |
| 11 | Drop the same files again | Dialog "3 items already exist in src": Replace (files only), Keep both, Skip. Keep both → `name (1).ext`. |
| 12 | Drop a 1–2 GB file; while it uploads, type in a terminal of the VPS; then pull the network cable / disable Wi-Fi for ~10 s and reconnect | Typing stays responsive; the row shows "Waiting for vps…" then continues from where it stopped (not from 0). The final file's hash matches. Cancel another big upload midway → nothing named like it remains in the folder (`ls -la`). |
| 13 | Right-click a folder → **Download to…** → pick Downloads | Notification "Downloaded <folder> to …\Downloads" with "Show in folder"; contents identical, empty subfolders present. Repeat → Replace/Keep both/Skip dialog (Replace absent for folders). |
| 14 | **Drag-out**: drag a ~5 MB file from the explorer onto the Windows desktop | A copy appears on the desktop; identical hash. Repeat with a small folder. |
| 15 | Drag-out a ~200 MB file and drop immediately | Either Explorer shows its own copy progress and the file appears when the download ends, or a notification says the download was still running and suggests "Download to…" (note which one happened — it decides the final behaviour, research R13). |
| 16 | Drag-out a file over 256 MB | Notification: limited to 256 MB, use Download to…. |
| 17 | Drag a file out of the window and back onto a terminal pane | Nothing is uploaded or pasted from the temporary copy. |
| 18 | New file / New folder / Rename (F2) / move by dragging onto another folder (confirm) / Delete (confirm) | Each works; creating an existing name shows "… already exists"; moving a folder into itself is refused; the delete dialog says it is permanent. |
| 19 | "Open folder…" → `~/` → pick another project | Root line shows the pinned folder and "Follow focused session"; selecting another session does not change it until you click that button. |
| 20 | Ctrl+Shift+E | Hides/shows the explorer; width (drag its edge) is remembered after restarting the app. |

## 3. Owner — update while working (VPS, handover)

1. With the explorer expanded on several folders, a file card open, and a 1 GB upload running,
   install the next build and connect with it (spec 009 handover).
2. Expect: the desktop shows the host reconnecting; afterwards the tree and file card are current
   (create a file in the terminal: it appears), the upload continued from where it was, and a
   running search was re-run.

## 4. Owner — native Windows host and WSL

| # | Do | Expect |
|---|---|---|
| 1 | Open a session on **This computer** (native Windows host) in a git repository; use the explorer | Paths like `C:\Users\…`; ignored entries dimmed; changes made in Explorer or PowerShell appear live. |
| 2 | Rename `readme.md` to `README.md` (case only) | Works. Creating `con.txt` or `a.` is refused with the Windows rule in the message. |
| 3 | Open a file in Notepad++ (or Word) that holds it open, then rename or delete it from Divider | "… is in use by another program". |
| 4 | Upload into a folder deep enough that the path exceeds 260 characters | Works. |
| 5 | In a **WSL** distro host, open a project under `/home/…` | Live updates work. Open a folder under `/mnt/c/…`: changes made on the Windows side need Refresh (F5) — expected (no notifications there). |
| 6 | Expand a folder in the explorer of the native Windows host, then rename that folder (and its parent) in Windows Explorer | Both renames work and the tree shows them; if Windows reports the folder "in use", note it (research R6 known gap). |

## 5. Owner — TUI over SSH and the CLI

| # | Do | Expect |
|---|---|---|
| 1 | Windows Terminal: `ssh vps`, `divider tui`, select a space, press **Ctrl+B** then **f** | Picker "Find file · ~/project"; typing narrows results (matches bold); "indexing…" may show briefly on a big repo. |
| 2 | Enter on a file | A new tab opens the file in your `$EDITOR` (or `vi`); quitting the editor closes the tab. |
| 3 | Local PowerShell: `divider files put --host vps .\some-folder ~/drop` | Progress line, then `uploaded … → /home/…/drop/some-folder`. Running it again: exit 1 "… exists on vps" (folders are never merged). |
| 4 | `divider files put --host vps .\big.iso ~/drop`, Ctrl+C at ~50 %, run again | The second run continues ("resumed from …" in JSON: `divider files put … \| Out-String`). |
| 5 | `divider files get --host vps ~/drop/some-folder .` and `divider files ls --host vps ~/drop` | Folder downloaded; listing printed; piped → JSON. |
