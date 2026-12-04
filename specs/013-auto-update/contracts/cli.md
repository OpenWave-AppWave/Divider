# Contract: `divider update`, TUI notice, host settings

Implements FR-023–FR-026. Extends spec 004 `contracts/cli.md` (output conventions: human on a
terminal, JSON when piped or with `--json`; errors on stderr prefixed `divider: `).

## Synopsis

```text
divider update [--check] [--channel stable|preview] [--from SOURCE] [--json]
```

- `SOURCE`: folder path, `file://…`, `http://…`, `https://…` (data-model.md "Source"). Default:
  `[update] source` in `settings.toml` of `divider_core::config_dir()` (`$XDG_CONFIG_HOME/divider`,
  else `~/.config/divider` on every platform, Windows `%USERPROFILE%\.config\divider`).
- `--channel`: default `[update] channel`, else `stable`.
- Works on any machine with a host install layout (Linux, macOS, Windows). Takes no `--host`: it
  updates the machine it runs on (other hosts are updated by clients connecting, FR-021).

## Steps

1. Refuse when `current_exe()` is inside a managed desktop install (desktop-install.md): exit 1,
   `divider: this divider belongs to the Divider app, which updates itself (Updates… in the app)`.
2. No source: exit 1, `divider: no update source: pass --from DIR|URL or set [update] source in
   <settings path>`.
3. Check (feed.md "Verification") for `kind = host`, this platform. `--check` stops here.
4. Install: download the package into `~/.divider/bin/.tmp.<pid>-update/`, verify every file, rename
   the folder to `~/.divider/bin/<version>-<sha16>/` (an existing complete folder of that id is
   kept; a concurrent installer's win is accepted, as spec 002/007). Unix: `chmod 755` on `divider`.
5. Hand over: run `~/.divider/bin/<id>/divider connect local` with stdout/stderr captured (spec
   006: the new build's proxy hands sessions over on Unix, or starts the new daemon which relays the
   old one on Windows). Then connect once more with this process's client library to the new
   build's endpoint and list sessions: `moved` = own sessions, `older` = sessions with `instance`.
6. Links: for `~/.local/bin/divider` and `~/.local/bin/dv`, when the entry is a symlink into
   `~/.divider/`, repoint it to `bin/<id>/divider` (temp link + rename). Other files are left alone;
   when `divider` on `PATH` is not one of these links, print once:
   `divider: <path> is not managed by Divider; the new build is ~/.divider/bin/<id>/divider`.
7. Cleanup: `divider_core::prune` with the new build as "own" (host-cleanup.md); its report is
   included.
8. Write the check cache (data-model.md "CLI check cache").

## Output

Human:

```text
$ divider update
divider 0.3.0 installed (was 0.2.1, stable)
local: 5 sessions now run on 0.3.0
removed 2 old builds (38 MB)

$ divider update               # Windows host, or handover refused
divider 0.3.0 installed (was 0.2.1, stable)
local: 0.3.0 started; 2 sessions keep running on 0.2.1 until they end

$ divider update
divider 0.3.0 is up to date (preview)

$ divider update --check
divider 0.3.0 is available (you have 0.2.1, stable)
```

Notes are printed after "available"/"installed" when stdout is a terminal (at most 8 lines,
indented two spaces).

JSON (one object):

```json
{"current":"0.2.1","latest":"0.3.0","channel":"stable","available":true,"installed":true,
 "install_id":"0.3.0-1a2b3c4d5e6f7a8b","moved":5,"older":0,
 "removed":["0.1.0-aaaaaaaaaaaaaaaa"],"bytes_freed":39845888}
```

(`installed`, `install_id`, `moved`, `older`, `removed`, `bytes_freed` omitted with `--check` or
when up to date.)

## Exit codes

| exit | name | when |
|---|---|---|
| 0 | ok | installed, up to date, or `--check` finished |
| 1 | failure | no source, bad source, unreachable, no package for this platform, install or handover error (message names the step) |
| 50 | `untrusted` | any feed.md `UntrustedReason` (stderr: `divider: update rejected: <reason>`); code range 50–59 is allocated to spec 013 |

A handover that does not happen (Windows, refused) is not a failure; the output says where the
sessions are.

## Client too old

Every CLI command meeting `PROTOCOL_MISMATCH` prints `divider: <host> runs a newer Divider
(<version>) that this version cannot talk to; update this computer (divider update)` and exits 1.

## TUI notice (spec 005 hint bar)

- At TUI start: read `~/.divider/update/check.json`; if `latest` is newer than `VERSION`, append to
  the hint bar ` · update <latest>: divider update` (muted; truncated first when the bar is too
  narrow). Clicking it does nothing (the owner runs the command; no install from inside the TUI).
- When `[update] source` is set and the cache is missing or older than 6 h: a background task runs
  steps 2–3 (`--check` semantics, signature verified, no download) and rewrites the cache; failures
  are silent (logged to the TUI log only).

## Settings (`settings.toml`)

```toml
[update]
source = "https://updates.example.net/divider"   # or a folder, or file://
channel = "preview"                              # stable | preview
```

Unknown keys are ignored; a wrong type is an error naming the key (same as `[status]`,
`[helpers]`).

## Agent manual

No change: `divider update` is an owner command; `divider --skill` does not mention it.
