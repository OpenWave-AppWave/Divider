# Contract: TUI changes overview (`^B D`)

Implements FR-026 in `crates/divider-cli/src/tui/changes.rs`; extends spec 005
`contracts/tui.md`. Colours and marks: spec 005 theme (DESIGN.md TUI rules).

## Opening

Prefix then `D` (shift-d; `d` stays "quit"). Root = the active space's project (spec 005
`SessionInfo.project` of the focused pane's session), else the focused session's `cwd`. Host
without `changes` → one-line message in place of the hint bar: "<host> runs an older Divider
without changes"; not a repository → "<folder> is not in a git repository".

## Overlay

Full-size bordered box (rounded, faint) over the panes, like the goto picker:

```text
╭ Changes · ~/api · main ───────────────────────────────────────────╮
│ CHANGED 5                                                         │
│ M src/main.rs                                          +12 −3     │
│ R src/new.rs ← src/old.rs                               +0 −0     │
│ M assets/logo.png                                      binary     │
│ UNTRACKED 2                                                       │
│ ? notes.md                                              2.1 KB    │
│ TURNS · claude-1                                                  │
│ ◔ 12  working                                                     │
│   11  4m   3 files  +40 −2                                        │
│   10  1h   no file changes                                        │
╰───────────────────────────────────────────────────────────────────╯
```

- Group headers bold; kind letter, path, counts right-aligned (muted). Turn rows: the working mark
  `◔` for the running turn, `late`, `overlap: reviewer`, `not captured: …` suffixes muted.
- Turns shown: the focused session's namespace only (others via the CLI); none → "No turns for
  <session> (not an agent session in this repository)".
- `capped` → last row "and N more" (muted).

## Keys

| Key | Action |
|---|---|
| `↑ ↓` / `j k`, `PgUp PgDn`, `g G` | move |
| `Enter` on a file | new tab in the active space running the diff command below |
| `Enter` on a turn | list that turn's files (header "Turn 11 · claude-1"); `Esc` back |
| `r` | refresh |
| `Esc` / `q` | close |

The overlay watches the root (`changes_watch`) while open and refreshes on `changes.changed`.

Diff tab command (`session.create`, `sh -c`), Unix hosts:

```sh
divider changes --root '<root>' [--session '<ns>' --turn N] --path '<path>' --patch --color always | ${PAGER:-less -R}
```

Windows hosts: `cmd /c "divider changes … --patch --color always | more"`. The tab's session ends
when the pager exits (spec 005 tabs close with their only session).

## Hint bar

Prefix mode adds `D changes` after 015's `f file`; the overlay mode shows `↑↓ move · enter open ·
r refresh · esc close`. Normal mode unchanged (space).

## Tests (insta)

Overlay with both groups and three turns (running, ended, empty), capped list, drill-down into a
turn, "not a repository" and "older Divider" messages, narrow terminal (80 columns: paths
truncated from the left with `…`), hint rows; unit test of the diff command quoting (paths with
spaces and `'`).
