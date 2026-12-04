# Contract: Desktop UI for updates

Implements FR-011–FR-015, FR-018, FR-022 in `crates/divider-desktop`. Look: DESIGN.md
("Obserwatorium") and `.impeccable/surfaces/crates-divider-desktop-src-ui-mod-rs.md`. Copy is
English (UI language of the app); sentence case; no exclamation marks.

## Rules

- Updates are never status: no red-light, no status marks, no row fills. Update text uses `text`
  and `muted`; failures use `muted` text with the reason (an update failure is not an agent error,
  so not the `error` colour either).
- Icons from the gpui-kit set only (`ArrowUp`/`Download`-style; no glyphs or emoji).
- Overlays at 97 % (DESIGN.md glass table); keyboard-complete; focus ring = text colour; reduced
  motion: progress is a number, not an animation.

## Palette commands

| Command | Shown | Action |
|---|---|---|
| "Updates…" | always | open the Updates panel |
| "Check for updates" | source set | start a check, open the Updates panel |
| "Restart to update" | state `Ready` | restart flow |

## Updates panel

gpui-kit dialog, 480 px wide, title "Updates", opened from the palette or the status-line item.

```text
Divider 0.2.1 · stable                                  (13 px SemiBold / muted channel)
Up to date · checked 14:02                              (12 px muted; state line)

Update source
[ C:\divider-feed                                    ]  [Choose folder…]
Folder, file:// or https:// address of the release folder      (12 px muted hint)

Channel     (•) Stable   ( ) Preview
[x] Check for updates automatically

[Check now]  [Restart to update]            Use previous version (0.2.0)
```

- State line texts: data-model.md "Desktop update state" (`Unmanaged` adds the zip location as a
  selectable line). `Downloading` shows "Downloading 0.3.0 · 42 % · 37 of 88 MB".
- When `Ready` or an update is available: a muted 12 px block under the state line with
  "What's new in 0.3.0" and the manifest `notes` (max 8 lines, scrollable, selectable).
- Source field: committing (Enter or blur) saves `desktop.json` and, when changed and non-empty,
  starts a check; an invalid source shows the `BadSource` text under the field. "Choose folder…" opens
  the system folder picker (GPUI `prompt_for_paths`, directories only).
- Channel radio and the checkbox save immediately; changing the channel starts a check.
- "Check now": primary button; disabled while `Checking`/`Downloading`.
- "Restart to update": shown only in `Ready`; secondary button.
- "Use previous version (X)": ghost button, shown when `previous` exists and differs from the
  running folder; opens the confirm in desktop-install.md "Use previous version".
- `NoSource`: the state line reads "Set an update source to get updates" and the source field has
  focus when the panel opens.
- Keyboard: Tab order source → Choose folder → channel → checkbox → buttons; Esc closes.

## Ready prompt

- Notification (gpui-kit, once per version per run): "Divider 0.3.0 is ready. Agents keep running
  while Divider restarts." with action "Restart" and dismiss. Not repeated on later checks of the
  same version.
- Status line (right side, before the mark counts): a muted item with the update icon and
  "Restart to update"; click opens the Updates panel; shown only in `Ready`. Tooltip:
  "Divider 0.3.0 is ready".

## Restart confirm

Shown only when at least one applies; otherwise "Restart" restarts at once.

```text
Restart to update to 0.3.0?
· Your key vault will lock; you'll need your master password again.     (vault open, spec 010)
· 0.3.0 can't show sessions that keep running on today's daemons on:    (min_protocol > ours)
    This computer (3 sessions), win-box (1 session)
  They keep running and stay reachable from 0.2.1.
                                                     [Later]  [Restart now]
```

The host list: connected hosts whose `Client::capabilities()` lacks `handover`, plus hosts with
relayed sessions (`SessionInfo.instance` set), each with its session count; hosts with zero
sessions are omitted.

## Rolled back

Started with `--rolled-back <v>`: persistent notification "Divider <v> did not start, so <running>
was restored. <v> won't be offered again." with "Updates…".

## Hosts view (spec 011 desktop.md, row line 2)

Connected hosts append " · <daemon version>" (from `hello.daemon_version`) and, when sessions of
older builds are shown, " · N on <version>" (grouped by `SessionInfo.instance` version, oldest
first, at most two groups then "…"). Example: `kc@203.0.113.7 · 0.3.0 · 2 on 0.2.1`. Not shown for
hosts that are not connected. Without spec 011 merged: the same suffix in the existing Hosts
dialog's rows.

## Client too old (FR-023)

A connection failing with `PROTOCOL_MISMATCH` (after the protocol-1 fallback of spec 009) shows
the host error "<host> runs a newer Divider (<version>) that this version cannot talk to; update
this computer" — `<version>` is the version part of the daemon instance named in the error message
(spec 009 `server.rs` hello: "daemon <instance> speaks protocols …"), omitted when absent. Spec 011
problem class `error`, not fatal; fix `divider update` (CLI) and an "Updates…" action (desktop).
