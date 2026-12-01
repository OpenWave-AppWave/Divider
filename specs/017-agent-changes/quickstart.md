# Quickstart: Agent Changes

Contracts: [protocol](contracts/protocol.md), [git](contracts/git.md),
[client-api](contracts/client-api.md), [desktop](contracts/desktop.md), [tui](contracts/tui.md),
[cli](contracts/cli.md).

## 1. Automated (dev VPS)

```sh
. scripts/dev-env.sh
cargo test -p divider-proto changes                      # serde round trips, scope validation, header line
cargo test -p divider-core changes                       # list, capture invariants, turns, diff header, restore, watch, sweep
cargo test -p divider-client changes                     # diff stream framing, re-watch, retries
cargo test -p divider-desktop changes keys settings glass # model, diff card, revert dialogs, keys, tint contrast
cargo test -p divider-cli tui changes                    # insta: overlay; CLI parser/formatting
cargo test -p divider-cli --test e2e changes             # throwaway sshd: scripted agent turns, hook path, handover mid-turn, --host
cargo test -p divider-cli --test e2e -- --ignored changes # long: 100,000-file repo timings, 10,000 refs timeline, memory
scripts/xwin.sh clippy                                   # Windows: core changes (git.exe spawn), desktop
```

The core tests build fixture repositories with the real `git` under `.dev/tmp` and assert after
every operation that `.git/index`, `HEAD`, `refs/heads`, `refs/tags`, `refs/stash` and `config`
are byte-identical, while a parallel loop runs `git add`/`git commit` in the same repository
without a single `index.lock` failure. The e2e test runs a scripted "agent" in a session that
reports `working`/`done` by OSC 7501 and edits files per turn, checks `divider changes --turns`
and `--turn N --patch` against the expected patches, repeats through the `divider hook claude`
path (start checkpoint before the first write), and starts a second build mid-turn (handover):
the turn keeps its start and gets its end.

## 2. Owner — Windows 11 PC, desktop, VPS host (primary)

Prepare: the desktop build from `artifacts/017/` and the matching `divider` on the VPS (the
desktop installs it). On the VPS have a git repository with a few commits and an agent session
(`claude`) whose working directory is inside it.

| # | Do | Expect |
|---|---|---|
| 1 | Select the `claude` session, press **Ctrl+Shift+G** | The explorer card switches to **Changes**: repository name, branch; "No changes since the last commit" (or the current changes). |
| 2 | In the terminal: `echo x >> README.md; echo hi > new.txt; git mv a.txt b.txt` (any tracked file) | Within ~3 s, without clicking: Changed lists `README.md` (M, +1 −0) and `b.txt` (R, renamed from a.txt); Untracked lists `new.txt` with its size. |
| 3 | Click `README.md` | A diff card opens beside the terminal: line numbers, `+` line tinted green with a `+` sign. Toggle **Split** → side by side instantly; restart the app → Split is remembered. |
| 4 | Ask claude: "add a function to <file> and create notes.md" | The TURNS section shows **Turn N · Working** (moving arc) while it works, then "Turn N · 1m · 2 files +… −…". Expand it: exactly those two files. |
| 5 | Ask claude a second task; then open Turn N (the first) | Its files are still those of the first task only; the newer turn shows the second task's files. |
| 6 | In a terminal: `git status`, `git stash list`, `git branch -a`, `git log --oneline -3` | Nothing staged by Divider, no stash, no new branches, no new commits on your branch. `git log --all --oneline` shows "Divider checkpoint: …" commits (expected). |
| 7 | In a diff with several changes, click the undo icon next to one change → **Revert** | Dialog says which lines go back to how they were before turn N; after Revert only that hunk changed back; notification "Reverted a change in …" with **Undo** → Undo brings it back. |
| 8 | "Revert file…" on a file the turn created | The dialog says the file will be deleted; after confirming it is gone from disk and from the list. |
| 9 | Open a diff, then in the terminal append a line to that file, then press Revert | Refused: "… changed since the diff was shown"; the diff refreshes with your line. |
| 10 | Double-click a line in a diff | The file opens at that line (editor of spec 016 if installed, else the read-only file card). |
| 11 | Commit everything in the terminal (`git commit -am x`) | Changed/Untracked empty; the turns are still listed and still show their diffs. |
| 12 | Exit claude (`/exit`) | Its session row says "ended" (after the session is gone); turns stay listed. |
| 13 | Create a 20 MB untracked file during a turn (`head -c 20M /dev/urandom > big.bin`) | Since last commit: listed with size; in the turn: "not captured" (tooltip: larger than 16 MB); no revert offered for it. |

## 3. Owner — update while an agent works (VPS, handover)

1. Give claude a long task; while it is working (Turn N · Working), install the next build and
   connect with it (spec 009 handover).
2. Expect: the desktop reconnects; Turn N is still "Working"; when claude finishes, Turn N ends
   normally with its files (it may say "captured late" if the update hit the exact moment of a
   snapshot). The Changes list keeps refreshing after the update.

## 4. Owner — native Windows host, WSL, worktrees

| # | Do | Expect |
|---|---|---|
| 1 | On **This computer** (native Windows host, Git for Windows installed), open a session in a repository with `core.autocrlf=true`, modify a file | Changes lists it; the diff shows only your change (no whole-file CRLF noise). "Revert file…" works; the per-change undo icons are absent, with the tooltip explaining line-ending conversion. |
| 2 | Same host without git on PATH | "git is not installed on This computer". |
| 3 | In a **WSL** distro, repeat §2 rows 1–4 | Works as on the VPS. A repository under `/mnt/c/…` refreshes more slowly (seconds); F5 refreshes at once. |
| 4 | On the VPS: `git worktree add ../wt2`, start a second claude session in `../wt2`, give each claude a task | Each working tree's Changes view shows only its own changes and its own session's turns. |
| 5 | Two claude sessions in the **same** repository working at once | Both turns are marked "overlapped with <other>". |

## 5. Owner — TUI over SSH and the CLI

| # | Do | Expect |
|---|---|---|
| 1 | `ssh vps`, `divider tui`, select the space of the repository, **Ctrl+B** then **D** (Shift+d) | Overlay "Changes · ~/repo · main" with Changed/Untracked rows and the focused session's turns. |
| 2 | Enter on a file | A new tab shows the coloured diff in `less`; `q` closes the tab. |
| 3 | Enter on a turn, then Esc | That turn's files; Esc returns. |
| 4 | Inside the claude session ask it to run `divider changes --turn last --patch` | It prints the diff of its current turn. `divider changes --turns` lists turns. Piped (`| cat`) → JSON. |
| 5 | Local PowerShell: `divider changes --host vps --root ~/repo` | The list from the PC. Without `--root`: "give --root with --host". |
