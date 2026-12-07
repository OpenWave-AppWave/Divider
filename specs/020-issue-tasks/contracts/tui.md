# Contract: TUI — task picker and tasks view

Extends spec 005 `contracts/tui.md` (picker frame, prompt line, hint bar, marks). Data from the
TUI's own daemon (the host the TUI is connected to). Tokens: the vault of the machine running the
TUI (host vault on a server, password prompt on first use, spec 010) or `gh` on the host.
Host without `tasks` → both keys show `Divider on <host> is too old for tasks` in the hint bar.

## Key map (prefix, then)

| Key | Action |
|---|---|
| `t` | new task from an issue (picker) |
| `T` | tasks view |

`t` and `T` are free in specs 005, 010 (`S`, `V`), 011 (`a`, `R`), 015 (`f`), 018 (`P`), 019 (`/`,
`W`). Key map help (`^B ?`) lists `t  new task from an issue` and `T  tasks`. Hint bar, prefix
mode, adds `t task` after `i inbox`.

## Task picker (`^B t`)

1. **Account** (skipped when only one): rows `name  tracker  site/token source`.
2. **Issues**: title `Issues · <account>`; `Tab` toggles `assigned to me` ↔ `search`; in search,
   typing sets the query (`tracker.search` 300 ms after the last key, ≥ 2 characters; an issue key
   or URL resolves directly). GitHub: `ctrl+a` toggles "this repository" (the space's project
   `origin`) ↔ all. Rows: key, title, status (muted), updated age (muted). `Enter` → step 3.
   Errors replace the list with one line (e.g. `gh is not signed in on vps: run gh auth login`).
3. **Task form** (a full-pane overlay, same frame):
   - Header: `KEY · title` and T-EXTERNAL in text colour, T-INVISIBLE / T-HTML / T-CUT in muted.
   - Fields (`↑ ↓` select, `Enter` edits on the prompt line, `Space` toggles):
     `repository` (default: the space's project; must be a git repository), `branch`, `base`,
     `worktree [x]`, `agent`, `write-back [x]`, `finish status` (Jira; `Enter` cycles through
     `none` and the issue's transitions), `keys` (`Enter` → spec 010 checklist, password prompt if
     locked).
   - Below: the prompt, read-only, scrollable (`PgUp`/`PgDn`).
   - `e` edits the prompt in `$VISUAL`/`$EDITOR` (`vi` fallback): the TUI leaves the alternate
     screen, runs the editor on a temp file (0600, removed after), and comes back.
   - `s` starts (`task.create`); errors appear in the header in error colour with the reason.
   - `Esc` back to step 2.
4. On success: switch to the worktree's space (created if new, named after the branch) and open a
   tab on the new session (spec 005 "Opening a session").

Hint bar (picker): `↑↓ move` · `enter open` · `tab mine/search` · `esc close`; (form): `↑↓ field` ·
`enter edit` · `space toggle` · `e edit prompt` · `s start` · `esc back`.

## Tasks view (`^B T`)

Picker frame titled `Tasks · <host>`, rows from `task.list {git: true}` refreshed every 5 s:
session mark (spec 005 shapes; lost = `◌`), key, title, branch (muted), write-back state text
(`posted 3m`, `pending · retry 4m`, `sign-in needed`, `failed`, `settling 2m`, `off`), git flags
(`dirty`, `↑2` unpushed, `merged`, `missing`). Order: running, then newest.

| Key | Action |
|---|---|
| `Enter` | open the task's session (or show "session ended") |
| `f` | finish now |
| `r` | retry write-back (re-arms from this machine's accounts first) |
| `d` | deliver the prompt (only when not delivered) |
| `w` | write-back on/off |
| `x` | remove — prompt line `remove PROJ-12 worktree? y/N`; refusals show reasons and offer `F force` |
| `C` | clean up — prompt line `remove 3 merged worktrees (PROJ-1, PROJ-4, 12)? y/N` |
| `y` | copy the issue URL (OSC 52) |
| `Esc` | close |

## Panes and sidebar

Sessions with `SessionInfo.task`: sidebar line 2 shows `KEY title` (muted) when the session has no
status message; pane title adds ` · KEY`.

## Tests

insta snapshots: picker steps 1–3 (Jira and GitHub, narrow 80 columns), notes lines, error line,
tasks view with every write-back state and git flag, prefix-mode hint bar with `t task`.
