# Contract: desktop host list and local panes

Minimal functional change; the visual redesign is separate.

## Title bar

- "+ Shell": macOS/Linux → a new session on `local`; Windows → the PowerShell pane (not
  persistent).
- "Hosts…" (was "Remote…") opens the host dialog.

## Host dialog

> Superseded by spec 011 (`specs/011-hosts-attach/`): the Hosts view replaces this dialog and
> attaching to existing sessions replaces "Reopen".

Rows, in order (from `divider_client::hosts()`):

1. **This computer** — macOS/Linux: "New terminal" and "Reopen"; Windows: one button
   "PowerShell (not persistent)".
2. **<distro> (WSL)** per visible distro (Windows) — "New terminal", "Reopen".
3. **<alias>** per `~/.ssh/config` host — "New terminal", "Reopen".
4. A text field for any SSH host or `user@host` (any address form) with "Connect".

"Reopen" connects (if needed), lists the host's sessions and opens a pane attached to each one with
no attached client; when there is none, a notification says so. Errors go to a notification.

## Start

Without `--remote`/`--replay`: macOS/Linux reopen the detached `local` sessions, or create one when
there is none; if the local host fails, a notification shows the error and a non-persistent local
shell opens. Windows: the PowerShell pane as before.

## Labels

Pane titles fall back to: `This computer`, `<distro> (WSL)`, the SSH name, `PowerShell · not
persistent` (Windows local shell), `Local shell · not persistent` (fallback shell elsewhere).
While connecting to a WSL distro the status pill reads `Starting WSL distro…`.
