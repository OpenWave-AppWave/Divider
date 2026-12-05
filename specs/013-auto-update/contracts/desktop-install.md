# Contract: Desktop install, apply, launcher, rollback, restart

Implements FR-009–FR-020. Types: data-model.md "Desktop install", "Launcher states", "Desktop
update state", "Restart record". Platform today: Windows (`.exe` names below); the same layout
without `.exe` applies to macOS/Linux desktop builds when they exist.

## Layout

`<root>` = the launcher's directory (recommended `%LOCALAPPDATA%\Divider`):

```text
Divider.exe                     launcher (divider-launcher crate)
current  previous  trial  failed
app-<version>-<sha16>\          divider-desktop.exe, divider.exe, conpty.dll, OpenConsole.exe,
                                CONPTY-LICENSE.txt, divider-hosts\<platform>\…, .complete
staging\app-<id>.partial\       download in progress
```

The desktop and its sibling `divider.exe` work unchanged inside `app-<id>\` (spec 007 bundle lookup:
sibling `divider.exe`, `divider-hosts\` next to the client).

## First install (zip)

`Divider-<version>-windows-x86_64.zip` contains `Divider.exe`, `current` (`app-<id>`) and
`app-<id>\…` with `.complete`. The owner extracts it into an empty folder and runs `Divider.exe`.
No registry, no shortcuts, no admin rights. (Start menu / taskbar: the owner pins `Divider.exe`.)

## Check schedule (desktop)

- First check 10 s after the main window's first frame; then every 6 h (wall clock, from the last
  check start); "Check now" any time. Only when `updates.source` is set and `auto_check` is true
  (Check now ignores `auto_check`).
- One task at a time on a background thread (blocking I/O and `curl` off the UI thread); progress
  posted to the UI at most every 250 ms.

## Download and apply (managed install)

1. Verified release with `package = desktop/<this platform>` (feed.md "Verification").
2. Staging: delete `staging\*` entries that are not `app-<id>.partial`; download every file into
   `staging\app-<id>.partial\<path>` (feed.md "Fetch and download"); write `.complete`.
3. Rename `staging\app-<id>.partial` → `app-<id>` (an existing complete `app-<id>` is reused).
4. Apply, each write atomic (`.tmp` + rename):
   1. `trial` ← `app-<id>`;
   2. `previous` ← the running folder;
   3. `current` ← `app-<id>`.
5. Launcher replacement, only if the package's `Divider.exe` hash differs from `<root>\Divider.exe`:
   copy to `Divider.exe.new`, rename `Divider.exe` → `Divider.exe.old` (replacing an old `.old`),
   rename `Divider.exe.new` → `Divider.exe`. Any failure: restore the old name, keep the old
   launcher, log (the update still applies; the launcher is retried at the next update).
6. State `Ready { version, notes, previous }`; show the prompt (desktop-ui.md).

A newer release while `Ready`: steps 1–6 again with the new id; at step 4 `previous` stays the
*running* folder, and the superseded `app-<old ready id>` is deleted.

Errors at any step: delete the partial folder for disk-space errors (`ENOSPC`, `ERROR_DISK_FULL`:
"Not enough disk space for the update (needs N MB)"), keep it otherwise (resume next time); state
`Idle { last: Failed(reason) }`; the running install is untouched.

## Restart to update

1. Confirm when needed (desktop-ui.md "Restart confirm"); "Later" cancels.
2. Write `restart.json` (data-model.md) with every open pane in tab order.
3. Spawn `<root>\Divider.exe` detached (`DETACHED_PROCESS`, no handle inheritance), then quit the
   app normally (connections close; daemons and agents keep running, constitution I).

Unmanaged copies have no restart action.

## Launcher (`Divider.exe`)

```text
Divider.exe [--previous] [ARGS…]
```

Algorithm: data-model.md "Launcher states". Details:

- Starting a version: `<root>\<folder>\divider-desktop.exe ARGS…` (plus `--rolled-back <version>`
  after a rollback), working directory `<root>\<folder>`, no handle inheritance.
- Waiting: poll every 250 ms for `trial` removal or child exit, up to 30 s; "hang" = child alive at
  30 s → `TerminateProcess`, then roll back.
- `current` missing or naming a folder without `.complete`: pick the complete `app-*` folder with
  the highest version (data-model version precedence on the folder's version part), write `current`.
  None → message box "Divider is not installed correctly in <root>: no complete version folder.
  Reinstall from the release zip." and exit 1.
- `--previous` without `previous`: message box "There is no previous version to go back to." exit 1.
- The launcher never deletes anything except `trial`; it writes only `current`, `previous`,
  `failed`, `trial`.

## Confirmation and cleanup (app)

After the main window presented its first frame:

1. If `trial` names the running folder → delete `trial` (confirmation).
2. If started with `--rolled-back <version>` → notification (desktop-ui.md "Rolled back").
3. Cleanup (background): delete `app-*` folders other than `current` and `previous`; delete
   `staging\*` not matching a download in progress; delete `Divider.exe.old`. Failures (locked
   files) are ignored and retried at the next start.
4. Read and delete `restart.json` if present (below).

## Use previous version (Updates panel)

Confirm "Go back to <previous version>? Divider restarts; agents keep running." → write
`failed += running folder`, `current ⇄ previous` (atomic writes, `trial` removed), then the
"Restart to update" steps 2–3. The newer version is then `previous` and `failed`, so it is not
offered again (feed.md step 6) until a newer release exists.

## Restoring panes

On start, `restart.json` younger than 10 minutes: for each pane in order, wait for its host's
first session list (local: at start; others: when their watch connects, up to 60 s), match
(data-model.md "Restart record") and open it as a tab; focus the pane marked `focused`. Panes not
matched when their host's first list arrived (or after 60 s) are counted; one notification:
"2 panes were not reopened: their sessions ended" (or "…: <host> is not reachable" for hosts that
did not connect). Panes of hosts outside the startup policy connect as an owner action (policy
`Initial`, spec 011) because the owner had them open.

## Crash safety (SC-009)

Power loss after any single write of "Download and apply" 2–5 or "Use previous version" leaves:
`current` naming a complete folder (old or new), `trial` either absent, naming `current`
(probation) or naming another folder (stale, removed by the launcher). The test kills the process
after each of the 8 writes and runs the launcher logic against the result.
