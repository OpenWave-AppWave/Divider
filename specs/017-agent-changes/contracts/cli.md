# Contract: `divider changes` and the agent manual

Implements FR-027/FR-028 in `crates/divider-cli/src/changes.rs`; spec 004 conventions (host
selection, JSON when piped, error output, exit codes).

## Synopsis

```text
divider changes [--root PATH] [--path P]... [--patch] [--color auto|always|never] [--json] [--host HOST]
divider changes --turn N|last [--session S] [--root PATH] [--path P]... [--patch] [--color …] [--json] [--host HOST]
divider changes --turns [--session S] [--root PATH] [--json] [--host HOST]
```

- **Host**: spec 004 rule (`--host`, else inside a session its daemon, else exit 1 "no host
  given (and not inside a Divider session)").
- **Root**: `--root`, else the current folder when the daemon is local (inside a session, or
  `--host local`/`wsl:…` from that machine); with a remote `--host` and no `--root` → exit 2
  "give --root with --host".
- **Session** (for `--turn`/`--turns`): `--session` (id or name, spec 002 rule), else
  `$DIVIDER_SESSION`, else exit 7 `needs_target`. Ended sessions: their namespace `ns` from
  `--turns` output is accepted as `--session`.
- `--turn last`: the session's newest turn (running or ended). `--turns` without `--session`
  outside a session → all namespaces of the working tree.
- `--path`: limit to these repo-relative paths (repeatable); unknown paths are ignored.
- `--patch`: print diffs (git unified format, one `changes.diff` per file, 4 at a time, in list
  order); binary / too large / not captured / submodule files as one comment line each
  (`# assets/logo.png: binary file, 12 KB → 14 KB`).
- `--color`: `auto` (default: terminal) colours patch lines (`+` ANSI green, `-` ANSI magenta,
  `@@` dim, headers bold) — never red/yellow (DESIGN.md). Tables use muted for counts.

## Output

Terminal (table):

```text
~/api · main · 5 changed, 2 untracked
M  src/main.rs            +12 −3
R  src/new.rs ← src/old.rs  +0 −0
?  notes.md               2.1 KB
```

```text
claude-1 (id 4) · turn 11 · ended 4m ago · 3 files +40 −2 · overlapped with reviewer
M  src/main.rs            +30 −1
```

`--turns`:

```text
claude-1 (id 4)
  12  working   started 1m ago
  11  ended     4m ago   3 files  +40 −2
reviewer (ended)  ns 9f3c…-7
  2   ended     2h ago   1 file   +5 −0
```

JSON (piped or `--json`): the protocol result objects — `ListResult` (`changes`, `--turn`),
`TurnsResult` (`--turns`); with `--patch` and JSON: `{"root", "scope", "files": [{"path",
"header": DiffHeader, "patch": "…"}]}`. `--patch` on a pipe without `--json` prints the plain
patch (the patch is the result, like `read`).

## Exit codes (spec 004 table; no new codes)

| exit | when |
|---|---|
| 0 | success (also when nothing changed) |
| 1 | not a repository, git missing/old/failed/timeout, host without `changes`, connection errors |
| 2 | usage (bad flags, `--root` missing with a remote `--host`) |
| 3 | `not_found`: unknown session, or turn unknown/expired (`CHANGES_NO_SUCH_TURN`) |
| 7 | `needs_target`: `--turn`/`--turns` needs a session and none is implied (only `--turn`; `--turns` lists all) |

Errors: `divider: MESSAGE` on stderr; piped also `{"error": {"code": "<name>", "message": …}}`.

## Agent manual (`crates/divider-proto/src/skill.md`) — added section (≤ 450 bytes)

```text
## Review changes

divider changes                    # files changed since the last commit (incl. untracked)
divider changes --turn last --patch   # what your current turn changed, as a diff
divider changes --turns --session reviewer   # a helper's turns; then --turn N
Divider snapshots the repo at every turn; nothing touches git's index or branches.
```

The manual stays under 8 KiB with the other specs' additions (spec 004 SC-006 test); every
`divider …` line parses with the shipped CLI parser (existing test).

## Tests

Parser (flag combinations, `last`, mutually exclusive `--turn`/`--turns`), output formatting
(table, JSON, comment lines, colour on/off), e2e through the throwaway sshd: `changes` in a fixture
repository, a scripted agent session with two turns (`--turns`, `--turn 1 --patch` equals the
expected patch), `--host` with `--root`, exit 3 for a pruned turn, exit 1 outside a repository.
