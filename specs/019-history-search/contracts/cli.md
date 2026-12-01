# Contract: CLI (`divider` / `dv`)

Extends spec 004 `contracts/cli.md` (target host, JSON when piped, `{"error": …}`, exit codes) and
spec 011 `contracts/cli.md`. Module `crates/divider-cli/src/history.rs`.

## Verbs

```text
divider search [--host HOST | --all-hosts] [--sessions | --transcripts] [--agent AGENT]...
               [--project DIR] [--since WHEN] [--until WHEN] [--in REF] [--limit N] [--json] QUERY
divider history [--host HOST] [--json]                       # state and disk usage
divider history show [--host HOST] [--around N] [--json] REF
divider history show [--host HOST] [--from N] [--lines N] [--json] SOURCE
divider history forget [--host HOST] (SESSION | SOURCE)
divider history record (on|off) [--host HOST] SESSION
divider run … [--no-record] …     divider new … [--no-record] …
```

Target host (spec 004): `--host HOST`, else inside a session its daemon, else exit 1
`no host given (and not inside a Divider session)`. `search --all-hosts` (D8): `local` plus every
pinned host of spec 011 `hosts.json` (when the file exists), each connected with
`PromptPolicy::Never` and a 10 s deadline; inside a session the serving daemon replaces `local`.

### `search`

- QUERY: one argument (quote phrases); ≥ 3 characters else exit 2 `type at least 3 characters`.
- `--sessions`/`--transcripts` → `filters.kind`; `--agent` (repeatable) → `filters.agent`;
  `--project DIR` → `filters.project`, an absolute path on the target host (inside a session
  without `--host`, a relative DIR is resolved against the current directory; otherwise relative
  → exit 2 `--project needs an absolute path on HOST`); `--since/--until WHEN`: `30m`, `2h`, `7d`
  (relative to now) or `YYYY-MM-DD` (local midnight); `--in REF|SOURCE` → `filters.source`;
  `--limit N` 1–1000 (default 100).
- Terminal output, newest first, grouped by source:

```text
claude · shop · vps · ended 2h ago · s:4f1c9a7e2b3d5f60-7
  1234  ERROR: relation "orders_v2" does not exist
  1240  hint: did you run the orders_v2 migration?
omp transcript · ~/code/shop · vps · agent · 3d ago · t:/root/.omp/agent/sessions/…/x.jsonl
  #57   … ran `psql -c 'select * from orders_v2'` and got …
vps: 3 hits · indexing 42 %
```

  The match is shown in bold (no colour; DESIGN.md TUI/CLI rules; plain when `NO_COLOR` or not a
  terminal). Host states other than done are printed on stderr: `pc: not reachable (sign in
  needed)`, `old-vps: older Divider without history`.
- JSON (piped or `--json`): one object

```json
{"hosts": [{"host": "vps", "state": "done", "hits": 3, "more": false, "progress": null,
            "note": null}],
 "sources": [{"host": "vps", "source": {SourceInfo}}],
 "hits": [{"host": "vps", "ref": "s:4f1c9a7e2b3d5f60-7#1234", "hit": {Hit}}]}
```

- Exit: 0 at least one hit; 3 (`not_found`) none (stderr `no matches`); 1 every target failed
  (connection, older daemon → `divider: HOST runs an older Divider without history`); 2 usage.

`divider search --help` and `divider history --help` end with (FR-023):

```text
History keeps the text sessions print, on this host only, for 30 days (settings: [history] in
settings.toml). Values of env-mode keys held by sessions and common token formats are replaced
by «key:NAME» / «secret»; anything else a program prints is kept as shown, and agent transcripts
written before a key was given to a session keep it. Use --no-record or `divider history record
off` for sessions that print secrets, and `divider history forget` to delete a session's text.
```

### `history`

Terminal:

```text
vps   recording · indexing 42 % (310 MB of 740 MB)
      history 1.2 GB of 2.0 GB · disk free 1.6 GB · kept 30 days
      248 sessions · 913 transcripts · 12 transcript lines skipped
```

`paused: disk almost full (0.9 GB free; resumes at 1.5 GB)` replaces the state when paused.
JSON: `HistoryState` plus `"host"`. Exit 0 / 1.

### `history show`

- `REF` (`<source>#<pos>`): prints `--around N` (default 10) lines before and after `pos`; the
  hit line marked with `>` in the gutter. `SOURCE` with `--from N --lines N` (default from the
  first stored line, 200 lines; ≤ 2,000).
- Journal lines print as `  <line>  <text>`; transcript messages as `#<pos> <role> <time>` then the
  text indented. Gaps print as `  ──── not recorded ────` / `──── disk almost full ────` /
  `──── earlier lines removed (size limit) ────`.
- JSON: `ReadResult`. Exit 3 for `NO_SUCH_SOURCE` (`no such history: REF`).

### `history forget`

SESSION (id or name of a live or ended session, spec 004 addressing) or SOURCE. Prints
`forgot NAME (1.4 MB)`; JSON `{"source": …, "bytes": n}`. Transcript SOURCE → exit 1 with the
daemon's message. Unknown → exit 3.

### `history record on|off`, `--no-record`

`record off SESSION` → `session.record false`; prints `NAME (id ID): not recording`. `on` while
the host disables recording → exit 1 `recording is turned off on HOST ([history] record = false in
settings.toml)`. `run`/`new --no-record` sends `CreateOptions.record = false` (helpers of a
non-recording parent inherit it without the flag).

## Agent manual (`divider --skill`, `crates/divider-proto/src/skill.md`) — added section

```text
## Recall past work

`divider search TEXT` finds TEXT in the recorded output of Divider sessions on this host (also
ended ones, up to 30 days) and in Claude Code, Codex and omp transcripts. It matches literally,
ignoring case, at least 3 characters; newest first. Narrow it with --sessions / --transcripts,
--agent claude, --project DIR, --since 2d. JSON when piped: each hit has a "ref".
`divider history show REF` prints the lines around a hit (--around 30 for more).
Secrets: known key values and common token formats appear as «key:NAME» / «secret»; do not try
to recover them. Sessions started with --no-record leave no history.
Exit codes: 0 hits · 3 no matches.
```
