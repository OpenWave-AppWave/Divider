# Contract: desktop — Hosts view, attach picker, badges, startup

Implements FR-005–FR-012, FR-015 in `crates/divider-desktop`. Look: DESIGN.md and the direction
contract (`.impeccable/surfaces/crates-divider-desktop-src-ui-mod-rs.md`); badge mapping:
research R17. Types: data-model.md `HostState`, `HostPrefs`, `Row`.

## Hosts view (replaces the Hosts dialog; title-bar "Hosts…" and palette command)

An overlay (97 % glass, 640 px wide, gpui-kit dialog) with a filter field on top and sections:

1. **Pinned** — pinned hosts in host-list order.
2. **Recent** — recent set (data-model `HostPrefs`), newest first.
3. **This computer** and **WSL** (Windows) — unless already shown above.
4. **SSH config** — remaining aliases in config order.
5. **Not in ssh config** — pinned/recent addresses no longer listed (pin toggle, "Forget").
6. Address field ("ssh host, user@host, wsl:<distro> or local") with "Connect" (unchanged).

Row (46 px, two lines, sidebar row metrics):

- Line 1: state mark (R17) · label (SemiBold; recency floor colour when `Idle`) · pin toggle
  (gpui-kit pin icon button, tooltip "Pin: connect at startup" / "Unpin") · actions.
- Line 2 (muted): target (`SshTarget` display) or kind ("This computer", "WSL distro") · state
  label (contracts/hosts.md "States shown").
- Actions: "New terminal", "Attach…"; plus "Sign in" (`SignIn`), "Retry now" (`Offline`,
  `Reconnecting`, `Error`), "Copy fix" (`SignIn`, `Error`: copies `Problem.fix` to the clipboard;
  tooltip shows the command). At most three buttons are visible; the rest go into a "…" menu.
- Keyboard: ↑↓ move, Enter = "Attach…", Ctrl+Enter = "New terminal", Ctrl+P = pin toggle.
- When `ssh_config_uses_match_exec()`: a muted footer line "Targets not shown: your ssh config uses
  Match exec".

Opening the view does not connect anything. Targets resolve in the background (contracts/
ssh-config.md) and fill line 2 as they arrive.

## Attach picker

gpui-kit `Command` overlay (as the palette, 600 px, research R8) for one host:

- Title: host label + state mark/label. While connecting: the tracking arc and "Connecting…"; on a
  problem: the state label, "Sign in"/"Retry now"/"Copy fix" in place of the list.
- Groups in sidebar order: Needs you, Working, Done, Idle, Exited. Row = palette agent row (mark ·
  agent or name · project, second line host · message) plus "open elsewhere" (muted) when
  `attached > 0` and no pane of this window shows it, "open" when a pane here shows it.
- Filter by name, agent, project, cwd.
- Enter / click: `Workspace::open_row` (focus the existing pane, else attach in a new pane);
  overlay closes.
- Footer: "Open all detached" (every session with `attached == 0` and no pane here → one pane
  each; then closes) and the key hints.
- Opened from: Hosts view "Attach…"/Enter; palette Hosts group Enter (the palette keeps "New
  terminal on <host>" as a command); clicking a cached row of an offline host (picker opens with
  that session preselected once connected; if it no longer exists, notification "<name> on <host>
  has ended").
- Opening the picker of a non-connected host is an owner action: watch with policy `Initial`.

## Startup

contracts/hosts.md "Startup policy". The window opens without waiting for any host (local reopen
unchanged). Background watches use policy `Never`.

## Sidebar and roster

- Rows of hosts in `Offline`/`Reconnecting`/`SignIn`/`Error` keep their last live rows while this run
  had them, else show cached rows; both drawn with the dashed ring and the name at the recency
  floor, line 2 "host · offline" / "host · reconnecting" / "host · sign in needed"; never their last
  status mark (no stale red-light). They sort into Idle.
- Cross-host helper rows (with `remote`): host label "B via A"; hidden when the desktop watches a
  host with the same lineage that lists the same id (research R16).
- Cached rows are replaced by live rows when the host connects.
- Sessions with `SessionInfo.origin` (started from another host): line 2 and the pane header add
  "from ORIGIN" (muted); the attach picker row shows it too (FR-023).

## Status line

Left: `N hosts` followed by non-zero problem counts: `· 1 offline`, `· 1 reconnecting`,
`· 1 sign-in needed`, `· 1 error`, then sessions (existing summary). Clicking the host part opens
the Hosts view.

## Panes

The pane header's connection phrase follows `HostState` (contracts/hosts.md "States shown"); in
`SignIn` the header shows a "Sign in" button (owner action, policy `Initial`) instead of retrying.
A pane whose attachment ended with `reason: "link"` (session reached through another host) shows
"host unreachable — click to reattach".

## Palette

Hosts group rows show the state mark and the state label as the second line; Enter opens the
attach picker; "New terminal on <host>" remains a command per host.

## Persistence

`hosts.json` (data-model `HostPrefs`): pin toggle writes immediately; `last_used_ms` stamped when a
pane opens on a host (new or attached); the cache is refreshed from each host's session list,
written at most every 10 s and at exit.
