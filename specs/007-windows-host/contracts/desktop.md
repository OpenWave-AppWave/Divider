# Contract: desktop on Windows (FR-006)

- At start (live mode, no replay or `--remote`): the local host's detached sessions are reopened
  (spec 006 behaviour) on every OS; with a replay or `--remote`, the local host is watched.
- "+", split of a non-remote pane and the host dialog's "This computer" row open daemon sessions
  on `local` ("New terminal", "Reopen"), as for every host.
- There is no local pty pane: `TerminalPane::local`, `SourceKind::Local`, "PowerShell (not
  persistent)" and the "not persistent" sidebar note are gone, together with the code only they
  used (`LocalPty`, `pty_io`, `process`, `process_windows`, `shell`, `LocalTerminalOptions`).
- The local host's label is `HostAddress::Local.label()`: "This computer", or "This computer
  (administrator)" when the desktop runs elevated (its daemon is then the elevated one).
- Packaging: `divider-desktop.exe` ships with `divider-hosts/windows-x86_64/{divider.exe,
  conpty.dll, OpenConsole.exe}` (the local host's bundle) and `CONPTY-LICENSE.txt`.
