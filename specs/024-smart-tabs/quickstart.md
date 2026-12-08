# Quickstart: Smart File Tabs (owner test on Windows 11)

Prerequisites: a build of `024-smart-tabs` (`artifacts/`), a host with a git repository `R` and a task
worktree (spec 020) or a second worktree `R.worktrees/x` on another branch, an agent (Claude Code,
Codex or omp) that can edit files.

## 1. Recency switcher (US1)

1. Open `a.rs`, `b.rs`, `c.rs` (double-click so they are kept). Ctrl+Tab quickly → `b.rs`; again →
   `c.rs`. No list flashes.
2. Hold Ctrl, press Tab twice: the list "Recently used" shows `c, b, a` with `a` highlighted; release
   → `a.rs`. Hold Ctrl+Tab, press Esc → nothing changes.
3. Ctrl+PgDn walks the strip by position.

## 2. Search (US2)

Open ~10 files. Ctrl+E, type 3–4 letters of a name: ranked, folder shown, letters emphasised; Enter
focuses. In a terminal, Ctrl+E still moves to the end of the line.

## 3. Names (US3)

Open three `mod.rs` from different folders: each tab shows `mod.rs · <folder>`.

## 4. Limit and pins (US4)

In `%APPDATA%\Divider\desktop.json` set `"editor": { …, "tab_limit": 4 }`,
restart. Open 4 files, right-click one → Pin tab (pin icon), edit another without saving, open 2 more:
the least recently used plain tabs close; the pinned and unsaved stay. Ctrl+K Shift+Enter unpins.

## 5. Paths in terminal output (US5)

In a terminal in `R`: `echo src/main.rs:3:5`, `echo $PWD/Cargo.toml:2`,
`printf 'file://%s/README.md:4\n' "$PWD"`. Hold Ctrl over each (underline), click: the file opens
(or its tab is focused) with the cursor on that line/column. `cargo build` errors (` --> file:l:c`)
work the same.

## 6. Groups (US6)

Open files from `R/crates/…`, `R/docs/…` and another repository: labelled groups with colour dots;
click a label to collapse/expand. With files from one folder only, no labels.

## 7. Agent counter (US7)

Focus an agent session in `R`, ask it to edit 2–3 files. When the turn ends, the status line shows
"Agent changed N files" and nothing opened. Click: the files open as a group "<session> · turn <n>" and
a diff card shows the first file. The counter is gone; × on a later turn hides it without opening.

## 8. Tab sets (US8)

With a session in `R` (main) focused, open 2 files and pin one. Focus a session in the worktree `x`:
the editor shows no files ("No files on x" + "Back to main"); open a file there. Click "Back to main":
the two files return, pin and active tab kept. Focus `x`'s session: its file returns. Edit a file
without saving, switch sets: it stays visible. Restart Divider: cards return with their sets.

Report: anything that differs, with a screenshot.
