# Contract: Window state on disk (spec 021)

Folder: the folder of `desktop.json` (`crate::settings::path()` parent): `%APPDATA%\Divider\` on
Windows, `$XDG_CONFIG_HOME/divider/` (else `~/.config/divider/`) elsewhere. Field rules:
data-model.md.

## `windows.json`

```json
{
  "version": 1,
  "windows": [
    {
      "id": 8812734512,
      "placement": {
        "monitor_uuid": "6f1c2c43-2c5e-5e39-9a7e-2b8f1f0a4d11",
        "monitor_bounds": { "x": 1707.0, "y": 0.0, "w": 2560.0, "h": 1440.0 },
        "offset": { "x": 120.0, "y": 80.0 },
        "size": { "w": 1600.0, "h": 1000.0 },
        "maximized": false
      },
      "focus_mode": false,
      "sidebar": { "width": 300, "collapsed": false },
      "explorer": {
        "visible": true,
        "side": { "width": 280, "collapsed": false },
        "host": "vps",
        "root": "/home/me/divider",
        "mode": "files"
      },
      "layout": {
        "split": {
          "axis": "row",
          "children": [
            { "size": 0.6, "node": { "card": { "terminal": { "pane": {
              "host": "vps", "lineage": "a1b2", "id": 12, "instance": "i-77",
              "name": "claude", "created_ms": 1764990000000 } } } } },
            { "size": 0.4, "node": { "card": { "editor": {
              "host": "vps", "files": ["/home/me/divider/Cargo.toml"], "active": 0 } } } }
          ]
        }
      },
      "focused": 0
    }
  ],
  "quake": {
    "height": 0.5,
    "window": { "id": 99, "placement": null, "focus_mode": false,
                "sidebar": { "width": 300, "collapsed": false },
                "explorer": { "visible": false, "side": { "width": 280, "collapsed": false },
                              "host": null, "root": null, "mode": "files" },
                "layout": null, "focused": null }
  }
}
```

- `placement` is `null` only in the quake record. Unknown fields are ignored (forward
  compatibility within version 1); missing optional fields take their defaults.
- Writing: serialise → `write_atomic` (temp + rename) → never partial. Errors are logged and shown
  once as a notification ("Window layout not saved: <error>"); the app keeps running.
- Reading: missing → defaults; unreadable, invalid or `version > 1` → defaults, logged once, file
  left until the next save overwrites it.
- Privacy: session names, host aliases and file paths only; no secrets, no terminal text. Same
  protection as `desktop.json` / `hosts.json` (user profile).

## `windows.lock`

Empty file, created if missing, `File::try_lock()` (exclusive) for the process lifetime; released
by the OS when the process exits. Never deleted.

## `desktop.json` additions

```json
{ "quake": { "hotkey": "ctrl-`", "pass_through": ["Code.exe", "Code - Insiders.exe"] } }
```

`#[serde(default)]` like every other section; read once at start (a change applies after a
restart, as the notice says). `explorer.visible` / `explorer.width` keep their meaning as
last-used defaults for new windows.

## `restart.json` (spec 013, legacy)

No longer written. Read once by `updater::take_restart` only when `windows.json` is missing, then
deleted (existing behaviour). Remove the reader in the first release after 021 ships to everyone
(tracked in tasks.md polish).
