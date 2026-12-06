# Research: Agent Changes

Inputs: docs/research-m2.md Q4 (Conductor, T3 Code, Emdash), docs/decisions.md round 9 #3,
round 11 order, ADR-001/003/008/014/017/018/020; spec 003 (turn counter, Claude Code hooks,
status tracker), spec 004 (CLI conventions, agent manual), spec 005 (TUI, `SessionInfo.project`),
spec 009 (streams, capabilities, handover, instances); spec 015 on branch `015-remote-files`
(watch hub, atomic replacement, `RpcError.data`, explorer card, file card, codes 70–79); sibling
code ranges 20–99 (010–019); gpui-kit 0.11 `diff` module sources (read from the extracted
`gpui-component-0.11.0/src/diff/`); git 2.43 experiments on the dev VPS (below).

## R1 — Protocol surface

- One capability, `changes`, announced by every 017 daemon (Linux, macOS, Windows) together with
  `streams`. A client uses it only when both are negotiated; otherwise `divider-client` fails with
  `CHANGES_UNSUPPORTED` (110) without sending anything (015's pattern). `PROTOCOL_VERSION` is not
  bumped (009 versioning rule).
- Bounded answers are RPCs: `changes.list` (files of a scope), `changes.turns` (timeline),
  `changes.restore` (revert/undo), `changes.watch` / `changes.unwatch`, notification
  `changes.changed`. Diffs are unbounded (up to 4 MiB, frames are ≤ 1 MiB) and are content, so
  they travel as a 009 stream kind `changes.diff` at Bulk priority: one JSON header line, then the
  patch bytes.
- Considered: a separate `changes.status` method for "since HEAD" — dropped; `changes.list` with
  scope `head` carries the HEAD/branch information, one method fewer. Considered: client-side
  refresh through 015's `fs.watch` — rejected: watches are non-recursive and per folder, the
  client would have to know which folders matter, and the TUI/CLI would duplicate the logic
  (constitution I: the daemon owns git). The daemon combines 015's watch hub, spec 003 status
  events and a bounded poll (R9) and sends one `changes.changed`.
- Paths: requests name a working tree by any absolute host path (or `~…`) inside it (015 path
  rules, `.`/`..` refused); the daemon answers with the normalised working-tree root. File paths
  inside results are repo-relative with `/` (git's form) **and** absolute in host-native form
  (`abs`), so clients never compose host paths (015 FR-007).

## R2 — Running git

- **Shell out to the `git` binary.** research-m2 Q4 recommends it; it is the only way to get the
  owner's exact semantics for ignore rules, `.gitattributes` filters (line endings, Git LFS),
  submodules, sparse checkouts, split/sparse indexes and the SHA-1/SHA-256 object format.
  Rejected: `gix` (filters and `add -A` with attributes incomplete; large dependency), `git2`
  (C library in the static musl build, LFS/filter-process semantics differ), `git stash create`
  (does not include untracked files and refreshes the index).
- **Version**: ≥ 2.20 (porcelain v2, `--no-optional-locks` since 2.15, `cat-file --filters`
  since 2.11, pathspec `:(exclude)` magic). Checked once per daemon with `git --version`; older
  or missing → `GIT_UNAVAILABLE` (112) with "git 2.20 or newer is needed on <host> (found 2.17)" /
  "git is not installed on <host>".
- **Environment of every git child**: inherited variables `GIT_DIR`, `GIT_WORK_TREE`,
  `GIT_INDEX_FILE`, `GIT_OBJECT_DIRECTORY`, `GIT_ALTERNATE_OBJECT_DIRECTORIES`, `GIT_NAMESPACE`,
  `GIT_CEILING_DIRECTORIES`, `GIT_PREFIX` removed; `GIT_OPTIONAL_LOCKS=0`, `GIT_TERMINAL_PROMPT=0`,
  `GIT_PAGER=cat`, `LC_ALL=C`, `GIT_CONFIG_PARAMETERS` unset; no stdin unless used. Every command
  gets `-c core.quotePath=false -c color.ui=false -c gc.auto=0 -c maintenance.auto=false
  -c core.hooksPath=<empty Divider folder>` plus `-c core.fsmonitor=false` for commands using
  Divider's scratch index (R4), and `-C <worktree root>`. The `core.hooksPath` override matters:
  `update-ref` runs the `reference-transaction` hook (git ≥ 2.28) and any index write runs
  `post-index-change` (≥ 2.23) — without it the owner's hooks would run on every checkpoint. The
  owner's config otherwise applies (attributes, filters, `core.autocrlf`, excludes files,
  `core.fsmonitor` for listing).
- **Locks**: no command ever writes the owner's index: listing uses `diff`, `status` with
  `GIT_OPTIONAL_LOCKS=0` (which skips git's opportunistic index refresh write and its
  `index.lock`), `rev-parse`, `ls-tree`, `cat-file`; captures use a separate index file (its
  lock is `<scratch>/index.lock`). Reference updates take only Divider's own ref locks.
- **Timeouts**: list 30 s, capture 60 s, diff 30 s, restore 30 s → kill the child,
  `GIT_TIMEOUT` (117). **Concurrency** per daemon: one capture or restore at a time per working
  tree (mutex), at most 4 git processes for diffs/lists at once; a list request while one is
  running for the same working tree and scope joins it.
- **Experiment (git 2.43, dev VPS)**: copying `.git/index` to a scratch file, `GIT_INDEX_FILE=…
  git add -A`, `write-tree`, `commit-tree --no-gpg-sign -p HEAD` with Divider's identity in
  `GIT_AUTHOR_*`/`GIT_COMMITTER_*`, `update-ref <ref> <commit> ""` produced a checkpoint holding
  a modified tracked file and an untracked file; the owner's `git status` was unchanged
  (` .M` + `?`), and `git log --all` listed the checkpoint commit (expected, see R5). A blob-pair
  `git diff <blob> <blob>` produced normal `@@` hunks (R7).

## R3 — "Since the last commit" list

- **Definition**: working tree vs HEAD (index ignored) + untracked non-ignored files. Matches the
  Clarification (no staged/unstaged split) and Emdash's "Changed" list without "Staged".
- **Commands** (two, both read-only):
  1. `git diff HEAD --raw --numstat -z -M --no-ext-diff --no-textconv --ignore-submodules=none`
     → tracked changes with kinds, rename pairs and line counts (`-\t-` = binary). With no
     commits: diff against the empty tree (`git hash-object -t tree /dev/null`, which also gives
     the SHA-256 empty tree).
  2. `git status --porcelain=v2 -z --untracked-files=all --ignore-submodules=none --no-renames`
     → only `?` lines (untracked) and `u` lines (conflicted kind). `status` is git's fastest path
     for untracked files (uses the owner's untracked cache and fsmonitor when configured, read-only
     here).
  Untracked sizes come from `lstat`; untracked line counts are not computed (shown as size).
- **HEAD info**: `git rev-parse --abbrev-ref HEAD` / `--verify -q HEAD` → branch, detached
  commit, or unborn (`No commits yet`).
- **Cap**: 5,000 entries (Changed first, by path), `total` and `capped` reported; git still
  enumerates everything (counts are complete).
- **Fingerprint**: SHA-256 of both raw outputs; `changes.changed {list: true}` only when it
  differs from the last one sent to watchers (R9).

## R4 — Checkpoint capture

- **Scratch index per working tree**: `~/.divider/state/changes/<wt>/index`, `<wt>` = 16 hex of
  SHA-256 of the canonical working-tree root path. It persists across captures, so `add -A` only
  re-hashes files whose stat changed (git's index stat cache) — this is what makes captures fast
  on large repositories (SC-003). `meta.json` beside it: `{root, git_common_dir, created_ms,
  last_used_ms}` (used by the sweep, R11).
- **Seeding** (first capture, or scratch index missing/corrupt): copy the owner's index file
  (plain read, never locked) unless a split index is in use (`core.splitIndex` true or
  `sharedindex.*` files in the git dir — the copy would point at a shared file relative to the
  wrong place); then `git read-tree HEAD` into the scratch index (first capture hashes every file
  once). Unborn HEAD: empty scratch index (contracts/git.md).
- **Large untracked files**: before `add`, `git ls-files -z --others --modified
  --exclude-standard` against the scratch index lists candidates; `lstat` each; regular files
  over 16 MiB are excluded with `:(exclude,literal,top)<path>` pathspecs and force-removed from
  the scratch index (`git update-index -z --force-remove --stdin`), so a stale earlier version is
  never presented as current; they are recorded in the `Divider-Skipped` trailer and reported as
  "not captured". More than 100 such files, or more than 10,000 candidate new files → capture
  skipped (`Divider-Error` reason on the turn; FR-008). Command lines stay far below Windows' 32 KiB
  limit with ≤ 100 exclusions.
- **Capture**: `GIT_INDEX_FILE=<scratch> git -c core.fsmonitor=false add -A --ignore-errors --
  . <exclusions>` → `GIT_INDEX_FILE=<scratch> git write-tree` → tree id. `--ignore-errors` keeps
  unreadable files from failing the capture; git's warnings are logged (path only).
- **Commit**: `git commit-tree --no-gpg-sign [-p <HEAD>] -F -` (message on stdin, R5) with
  `GIT_AUTHOR_NAME=Divider`, `GIT_AUTHOR_EMAIL=divider@localhost`, same for committer, dates = now.
  `commit-tree` runs no hooks; `--no-gpg-sign` overrides `commit.gpgSign`. Parent = HEAD commit
  (context for `git show`; HEAD is reachable anyway, so no extra retention cost).
- **Reference**: `git update-ref <ref> <commit> ""` — empty old value = create only, so two
  daemons can never overwrite each other's checkpoint.
- **Equal content**: if the tree equals the previous checkpoint's tree in the namespace, the new
  commit reuses it (commit objects are ~300 bytes; no blob is written because `add` found
  nothing new) — "no new file data" (FR-008).
- **Coalescing**: requests queue per working tree; an end(N) and a start(N+1) waiting together
  use one tree. A capture never blocks status processing: it runs on a blocking task; the status
  tracker only enqueues.
- **Live tree** (not a checkpoint): the same steps up to `write-tree`, used to list a running
  turn (R8). Writes blobs for changed files only; unreferenced ones are pruned by git's own gc.

## R5 — References and metadata

- **Layout**: `refs/divider/checkpoints/<ns>/<turn>/start` and `…/<turn>/end`, where
  `<ns>` = `<lineage>-<session id>` (009 `lineage`: equal across handovers, new for a fresh
  daemon whose session ids restart at 1 — so namespaces of different daemon lifetimes never
  collide). Revert backups: `refs/divider/reverts/<wt>/<epoch ms>`.
- **Why one ref per edge** rather than one ref per session with a parent chain: retention by
  deleting refs works only when old checkpoints are not ancestors of kept ones; per-edge refs keep
  each checkpoint independently reachable; listing a namespace is one `git for-each-ref
  refs/divider/checkpoints/<ns>/` call. Thousands of loose refs are normal for git; the owner's own
  `gc` packs them.
- **Commit message** (subject + trailers; parsed back by `for-each-ref --format` with
  `%(contents:subject)` and `%(trailers:key=…,valueonly)`):

  ```text
  Divider checkpoint: <session name> turn 12 start

  Divider-Session: <ns>
  Divider-Name: <session name>
  Divider-Agent: claude
  Divider-Turn: 12
  Divider-Edge: start | end
  Divider-Time: <epoch ms>
  Divider-Worktree: <absolute root>
  Divider-Head: <commit or "unborn">
  Divider-Late: true                       (only when captured after a handover/restart, R18)
  Divider-Skipped: <path>                  (one per file not captured)
  Divider-Overlap: <ns> <name>             (end only; one per overlapping session)
  Divider-Stats: <files> <adds> <dels>     (end only; diff-tree numstat start..end)
  Divider-Error: <reason>                  (only on a skipped capture: a commit of HEAD's tree)
  ```
- **Visibility**: refs under `refs/divider/` are not fetched or pushed by default refspecs; they
  do show in `git log --all` and graph views (accepted by ADR-008; the subject makes them
  recognisable; `git log --all --exclude='refs/divider/*'` hides them).
- **Worktrees**: `refs/divider/*` live in the common git dir, so all worktrees of a repository
  share them; `Divider-Worktree` ties each namespace to the working tree it was captured in, and
  `changes.turns` filters by it (R13).

## R6 — Turn tracking

- **Observer**: the changes service registers an in-daemon observer on the spec 003 status
  tracker (same publication lock as `status.subscribe`, so it sees every roll-up change in order,
  unthrottled by the 50 ms client coalescing). Per session it keeps `TurnTrack {turn, open,
  last_state}`.
- **Edges**: turn counter rises (from N to N+1) → if turn N is open, end(N); then start(N+1).
  State leaves {working, blocked} for {idle, done, error} (the underlying, unseen state), the
  session exits or is removed → end(N). `unknown` after `working` (RIS, clear) → end(N).
  `blocked → working` does nothing (same turn, spec 003 rule).
- **Which sessions**: own sessions (not relayed, `SessionInfo.instance` absent) whose `project`
  is a git working tree (`git rev-parse --show-toplevel` equals `project`; cached per project).
  Relayed sessions are captured by their own daemon if it supports `changes`.
- **Hook wait (FR-007)**: when `status.report {state: "working"}` from `divider hook claude`
  raises the turn counter of a session with a working tree, the daemon answers the RPC only after
  start(N+1) is recorded or 2 s passed (then the capture continues and the turn is not marked
  late). Claude Code runs `UserPromptSubmit` hooks synchronously with a 5 s timeout (spec 003
  claude-hooks.md), so the agent cannot touch a file before the snapshot. OSC 7501 and screen
  sources cannot be held back (the status comes from the output stream); their race is
  documented (spec edge case).
- **Overlap**: per working tree, the set of sessions in a turn; at end(N) the sessions whose
  turns intersected [start, end] are written as `Divider-Overlap`.
- **Coalescing and flapping**: no debounce — spec 003 already ignores `blocked` and the counter
  only rises from non-working states; tiny turns cost one ~300-byte commit each when nothing
  changed (R4 "Equal content").

## R7 — Per-file diff engine

- **Blob pair**: for a file and a scope the daemon resolves the older blob (`git rev-parse
  <commit>:<path>` with `ls-tree` for mode; HEAD or the turn's start checkpoint) and the newer blob
  (end checkpoint, live tree, or the working file: `git hash-object -w --path=<path> -- <path>`,
  which applies the same clean filters as `add`). It runs `git diff --no-color --no-ext-diff
  --no-textconv --histogram -U3 <old> <new>` (empty blob for an absent side), drops git's header
  lines up to the first `@@` (or keeps the `Binary files … differ` marker) and writes its own
  header: `diff --git a/<old> b/<new>`, `new file mode` / `deleted file mode` / `old mode`/`new
  mode` / `rename from`/`rename to`, `index <a>..<b>[ <mode>]`, `--- a/<old>` or `/dev/null`,
  `+++ b/<new>` or `/dev/null`. Paths containing `"`, `\`, control characters or non-UTF-8 bytes
  are C-quoted as git does. This gives git-produced hunks, a header gpui-kit's `DiffFile::parse`
  reads, one code path for every scope, and the exact hunks the restore recomputes (R10).
- **Algorithm**: `--histogram` fixed (independent of the owner's `diff.algorithm`), so display and
  restore always agree.
- **Binary**: git's own detection (NUL in the first 8000 bytes or `-diff` attribute) → header
  `binary: true` + sizes (`cat-file -s`), no hunks.
- **Cap**: the patch is collected up to 4 MiB + 1; beyond → `too_large: true`, no patch bytes.
  Memory bound: ≤ 4 diffs at once × 4 MiB.
- **Header metadata**: `hunks: [{old_start, old_lines, new_start, new_lines, header}]` (parsed
  from the `@@` lines), `old`/`new`/`current` `{blob, mode}` or null, sizes, `restore: {file,
  hunks, reason?}`.
- **Symlinks**: diff of the link target text (git's behaviour). **Submodules**: one-line
  "Subproject commit a → b" pseudo-hunk from git; not restorable.

## R8 — Turn file lists

- **Ended turn**: `git diff-tree -r -M --raw --numstat -z --no-ext-diff <start> <end>`; cached in
  memory per commit pair (LRU 64 entries). Counts for the timeline come from the end commit's
  `Divider-Stats` trailer (written at capture), so `changes.turns` never diffs.
- **Running turn**: `<start>` vs a live tree (R4) computed on request; a new live tree is made at
  most every `max(2 s, 10 × last live-tree time)` — requests in between reuse the last one, so a
  watched running turn on a large repository never keeps a core busy.
- **Interrupted turn** (start without end and the session is not live with that turn open): vs
  the namespace's next checkpoint (start of N+1) when present, else a live tree; the result says
  which (`to: {kind: "next" | "live"}`).
- **Not captured**: paths in either side's `Divider-Skipped` are reported with `skipped: true` and
  kind from the side that has them, never as added/deleted; their diffs answer "not captured".
- **Skipped capture** (`Divider-Error`): the turn lists no files and shows the reason.

## R9 — Refresh (`changes.watch`)

- A daemon-side `TreeWatch` per watched working tree, alive while ≥ 1 connection watches it.
- **Triggers**:
  1. 015's watch hub through an in-daemon subscriber (extension of 015's `WatchHub` with
     `subscribe_internal(paths) → Receiver`): the working-tree root folder, the git dir (direct
     entries: `HEAD`, `index`, `ORIG_HEAD`, `MERGE_HEAD`, `packed-refs`), the folder of the current
     branch's ref file, and the folders containing listed entries (≤ 256 folders, most recently
     changed first); hub `rescan` → trigger.
  2. Status observer: any status change of a session whose project is this working tree, and
     every checkpoint written there (→ `turns: true`).
  3. Poll: every `max(2 s, 10 × last list duration)` while a session of this working tree is
     working or blocked, every `max(10 s, 10 × last list duration)` otherwise, capped at 60 s.
     Catches files created in folders nobody watches (e.g. by the owner's own editor).
- **Debounce** 300 ms after the last trigger; at most one list computation per working tree at a
  time; fingerprint (R3) compared; `changes.changed {root, list, turns}` sent to the watching
  connections only when something differs. Rate: ≤ 1 per second per working tree and connection.
- Latency: a change in a watched folder (root, listed entries' folders, git dir) or by a working
  session ≈ 300 ms–2.5 s; a new file in an unwatched folder while no session works ≤ 10 s plus the
  list time → FR-004 / SC-002 (3 s while agents work or in watched folders, 10 s otherwise).
- Watches end with their connection; a protocol-1 connection or one without `changes` never gets
  `changes.changed`.

## R10 — Restore (revert and undo)

- **Source** = older side of the scope: HEAD (`head`), the turn's start checkpoint (`turn`), a
  backup commit (`backup`, undo only).
- **Precondition**: `current` = blob of the working file as now (`hash-object` with filters;
  null if absent) must equal the `expect` the client sends (the `current` from the diff header it
  displayed) → else `CHANGED_SINCE` (115, `data: {current}`).
- **Whole file**: content = `git cat-file --filters --path=<path> <source>:<path>` (the bytes a
  checkout would write: smudge filters, line endings), mode from `ls-tree` (100755 → executable
  bit set, 100644 → cleared, 120000 → symlink to the blob text; Windows: refused), absent in the
  source → delete the file (empty parent folders are left in place).
- **Hunk**: allowed only when (a) `current` equals the diff's newer blob (so the hunks are the
  ones shown) and (b) `hash-object --no-filters` of the file equals `current` (no conversion
  between disk and git). The daemon recomputes the blob-pair diff source → current (R7), checks
  that hunk `index` exists and its `@@` header string equals the one sent, and splices: the
  file's lines `[new_start, new_start + new_lines)` are replaced by the hunk's old-side lines
  (byte-exact, keeping each line's ending; "No newline at end of file" handled).
- **Backup first**: a live tree of the working tree is committed (`commit-tree`, subject "Divider
  revert backup: <path>") and referenced as `refs/divider/reverts/<wt>/<ms>`; the response returns
  `{backup, path, current}` so undo = restore from scope `backup` with `expect` = the new current.
- **Write**: through 015's replacement core (temporary file in the same folder, fsync, rename,
  keep permission bits or attributes; symlink target replaced, hard links rewritten in place),
  then the mode adjustment. The precondition is checked again immediately before the rename.
- **Never**: the index (a staged version of the file stays staged; the list then shows the file
  only if its working content differs from HEAD), submodules, files outside the working tree,
  non-UTF-8 names, skipped files.
- **Racing writers**: an agent writing between the second check and the rename can still lose
  that write — the same window as any editor's save; 015 accepts it (atomic replace, no locks on
  POSIX).

## R11 — Retention and cleanup

- **Registry**: every working tree the daemon captured in or restored in has
  `~/.divider/state/changes/<wt>/meta.json`.
- **Sweep**: at daemon start (after 60 s), then hourly, and after every end capture for that
  working tree when its last sweep is > 1 h old. For each registered working tree:
  1. root gone or no longer a working tree → delete every namespace whose `Divider-Worktree` is
     that root (`git update-ref -d` through `--stdin` transactions in the common dir, if it still
     exists), and the state folder;
  2. live namespaces (this daemon's lineage and a live session; relayed sessions' lineages from
     009 relay `hello`) → delete turns older than the newest 200;
  3. other namespaces → delete when the newest checkpoint is older than 7 days;
  4. `refs/divider/reverts/<wt>/*` older than 7 days → delete.
- One `git update-ref --stdin` transaction per working tree (`delete <ref> <old>` lines, so a
  concurrent recreation is never deleted).
- **No gc**: Divider never runs `git gc`/`prune`/`repack` (they would take the owner's locks and
  rewrite their object store). Unreferenced blobs and commits become loose garbage that git's own
  auto-gc (triggered by the owner's commits) prunes after `gc.pruneExpire` (2 weeks default).
  Captures of large changing untracked files are bounded by the 16 MiB rule. Risk noted in plan.

## R12 — Large repositories and binaries

- Costs per operation on a 100,000-file repository [INFERENCE from git's stat-based design, to be
  measured by T040]: list = `diff HEAD` + `status` (both stat every tracked file; ~0.2–0.6 s warm
  on ext4); capture with a warm scratch index = one `add -A` stat pass + hashing changed files
  (~0.3–1 s); seeding without a copyable index hashes everything once.
- Caps: 5,000 listed entries; 4 MiB diff; 16 MiB untracked capture; 10,000 new files per capture;
  ≤ 100 excluded large files; poll interval scaled by list cost (R9).
- WSL `/mnt/c` and network filesystems: slow stat → the adaptive poll interval grows to its 60 s
  cap; refresh still works on status events and F5.

## R13 — Worktrees

- `git rev-parse --show-toplevel --git-dir --git-common-dir` per request root (cached 10 s).
- Scratch index per working-tree root; list per working tree; refs shared in the common dir and
  filtered by `Divider-Worktree` (R5).
- A scope naming a namespace captured in another working tree is unknown in this one
  (`CHANGES_NO_SUCH_TURN`) for list, diff and restore alike, so a restore can only write into the
  working tree its checkpoint came from.
- T3 Code's bug (threads moving between worktrees break checkpoints, research-m2 Q4) cannot happen
  here: a session's working tree is fixed by its project at start (spec 005), and diffs are
  tree-to-tree, independent of where the files are now.

## R14 — Errors

| Code | Rust constant | Name | `data` |
|---|---|---|---|
| 110 | `CHANGES_UNSUPPORTED` | client side: `changes`/`streams` not negotiated | — |
| 111 | `CHANGES_NOT_A_REPOSITORY` | path not inside a git working tree | — |
| 112 | `CHANGES_GIT_UNAVAILABLE` | git missing or older than 2.20 | `{found}` when known |
| 113 | `CHANGES_GIT_FAILED` | git exited non-zero | `{stderr}` (first 4 lines, ≤ 1 KiB) |
| 114 | `CHANGES_NO_SUCH_TURN` | unknown/expired namespace, turn or backup | — |
| 115 | `CHANGES_CHANGED_SINCE` | restore precondition failed | `{current}` blob or null |
| 116 | `CHANGES_NOT_RESTORABLE` | restore refused (reason in message) | `{reason}` machine word |
| 117 | `CHANGES_GIT_TIMEOUT` | git exceeded its time limit | — |

118–119 stay unused. Rust names carry the `CHANGES_` prefix (015's lesson: generic names collide
across parallel specs). `data` uses 015's `RpcError.data` (reused if merged, otherwise added
identically, skipped when absent). Ranges of other specs (009 10–12, 010 20–29, 011 30–39, 012
40–49, 013 50–59, 014 60–69, 015 70–79, 018 80–89, 019 90–99) do not overlap; 016 and 020 hold
100–109 and 120–129 by the integrator's numbering [assumption].

## R15 — Desktop

- **Placement**: a third mode of 015's explorer card header ("Files · Search · Changes"),
  Ctrl+Shift+G (Cmd+Shift+G), palette "Show changes". It shares the card's root (following the
  focused session), so no new dock region, surface or contrast test. A separate card was
  rejected (more chrome; VS Code's SCM view lives in the same side bar as the explorer).
- **List**: gpui-kit `Tree` (same as 015's explorer) with rows: group headers ("CHANGED · 5",
  "UNTRACKED · 2", "TURNS", 11 px SemiBold uppercase per DESIGN.md), file rows, session rows,
  turn rows, turn-file rows (loaded on expand with `set_items`, 015 R12 pattern).
- **Diff card**: gpui-kit `Diff` over `DiffState` (verified in sources: `DiffFile::parse`,
  `DiffState::new/set_files/set_mode/scroll_to_line/next_change/previous_change`,
  `DiffMode::{Unified, Split}`, `Diff::line_number/syntax_highlight/hunk_separator/
  change_indicator/hover_highlight`, `gutter_markers` + `render_gutter_marker` ("return a
  focusable control such as a small ghost button"), `on_line_click` with `ClickEvent`
  (double-click by click count), `DiffFile::with_language`, `is_binary`). Hunk structs are
  crate-private, so hunk positions come from the daemon's header (R7) and the "Revert this
  change" control is a `DiffGutterMarker` at each hunk's first changed line (new side if it has
  lines, else old side), id = hunk index.
- **Colours**: `Diff` tints removed lines with `theme.danger` (Divider sets it to the error token
  `#F0508A`/`#BE185D`, cool magenta-red) and added lines with `theme.success` (not set by Divider
  today → gpui-kit default). Divider sets `theme.success` to the ANSI green of DESIGN.md
  (night OKLCH L .76 C .115 h150, dawn L .50 C .12 h150): no warm hue, already a palette value;
  tints are low-alpha backgrounds behind text, so `glass.rs` gains a test that text on the
  strongest tint keeps ≥ 4.5:1 on the content surface. `theme.warning` (warm amber by default) is
  used by `Diff` only for decorations/span highlights without explicit colours — this feature
  sets none (FR-025). Signs (`DiffChangeIndicator::Signs`) and line-number gutters carry the
  meaning without colour.
- **Open file**: the desktop's file-open entry (015 `FileCard` reuse rules: `open_file(host,
  path, line)`) — spec 016 replaces the card body with its editor; 017 calls the same entry, so
  "via 016 if present" needs no branching in 017.
- **Settings**: `changes.diff_mode` (`unified` default | `split`) in `desktop.json`.

## R16 — TUI

- `^B D` (free: 005 uses `d` for quit; 011 `R`, 015 `f`, 019 `/`) opens an overlay like the goto
  picker: header line, Changed/Untracked rows (`M src/main.rs  +12 −3`), then "Turns of <focused
  session>" rows (`12  working`, `11  4m  3 files  +40 −2`). Enter on a file →
  `session.create` in a new tab with `sh -c 'divider changes --root R [--session S --turn N]
  --path P --patch --color always | ${PAGER:-less -R}'` (Windows host: `more`); the tab closes
  when the pager exits (spec 005 tab rules for ended programs). Enter on a turn → its files.
- No revert in the TUI (keeps the TUI conservative like 015's: one overview, diffs through the
  CLI).

## R17 — CLI and the agent manual

- `divider changes` (spec 004 rules: `--host`, JSON when piped, error JSON, existing exit codes):
  root = `--root`, else the current folder when talking to the local daemon (inside a session or
  `--host local`), else usage error "give --root with --host"; session for `--turn`/`--turns` =
  `--session`, else `$DIVIDER_SESSION`, else exit 7 `needs_target`. `--turn last` = the session's
  newest turn (running or ended). Unknown/expired turn or session → exit 3 `not_found`. Not a
  repository / git missing / older daemon → exit 1 with the message. No new exit codes.
- `--patch` prints the concatenated per-file patches (one `changes.diff` stream per file, 4
  concurrent); binary/too large/not captured files as one comment line each
  (`# src/logo.png: binary file 12 KB → 14 KB`). `--color auto|always|never` (default auto =
  terminal) colours `+`/`-` lines with ANSI green/magenta and headers bold — never red/yellow
  (DESIGN.md TUI/CLI rules).
- Manual section (≤ 450 bytes), contracts/cli.md.

## R18 — Long-lived daemon resources and handover (spec 009)

| Resource | Lives | At handover (Unix) | Windows / no handover | Restored by |
|---|---|---|---|---|
| Checkpoint refs, backups | repository (disk) | untouched | untouched | — |
| Scratch indexes, `meta.json` | `~/.divider/state/changes/` | untouched; a stale `index.lock` of a killed capture is removed by B at start (no capture runs yet) | untouched | — |
| Turn tracking (`TurnTrack`, overlap sets) | memory | dropped | old instance keeps its own sessions' tracking | B rebuilds per session from the restored 003 status (turn counter, state) + refs: a turn whose start ref exists without an end ref is open; overlap sets start with the sessions working now |
| Capture queue / running capture | memory + git child | A stops accepting new captures at the freeze and waits ≤ 2 s for the running one (they are short); after 2 s it kills the git child | — | B: open turn without a start ref while the session works → start captured now with `Divider-Late`; ended turn without an end ref → end captured now, `Divider-Late` |
| Running restore | memory + git child | A finishes it before the freeze (≤ 2 s budget shared with captures; the response is queued before connections close); not yet started → `HANDOVER` (10) | — | client retries after reconnect (precondition makes a retry safe) |
| Pending hook acknowledgement (FR-007) | RPC in flight | answered when the capture finishes or the 2 s limit hits, before the freeze completes | — | — |
| `TreeWatch` + watch-hub subscriptions | memory | dropped (015: OS watches end at the freeze) | — | clients re-send `changes.watch` after reconnect (`divider-client` does it, like `status.subscribe`) and re-read |
| `changes.diff` streams | per connection | cancelled with the connection (009) | same | client re-requests |
| Diff/list caches, live trees | memory | dropped | — | recomputed on demand |
| Sweep schedule | memory | dropped | — | B sweeps 60 s after start |

Nothing is added to the 009 handover state or `--check-handover`. The `lineage` is kept across
handover, so B writes into the same namespaces. Relay (instances): `changes.*` is not forwarded;
the client's own (newest) daemon serves lists, diffs and restores for every repository of the
host, including turns captured by an older 017 daemon (refs are in the repository).

## R19 — Native Windows hosts

- Git for Windows ≥ 2.20 on `PATH` (`git.exe`); spawned with `CREATE_NO_WINDOW`.
- `-c core.quotePath=false`; `abs` paths built by the daemon (`root` + `/`→`\`).
- `core.autocrlf=true` is the Git for Windows default: diffs compare normalised content; whole-
  file restore writes CRLF through `cat-file --filters`; hunk restore refused for converted files
  (R10). Symlink restore refused (FR-015).
- Sharing violations on write: the restore write goes through 015's replacement core; its
  `io::Error` classification is reused and reported as `CHANGES_NOT_RESTORABLE` (`reason:
  "busy"`) with "<file> is in use by another program".

## R20 — Dependencies

None new. `tokio::process` (git children), `sha2` (working-tree ids; already used), `serde_json`.
The git binary is a host prerequisite (as `ssh` is for the client). gpui-kit's `diff` module is
part of the already-used `gpui-kit` 0.11 (no feature flag needed; `tree-sitter-*` language
features already chosen by 015/016 are reused for diff syntax colouring).

## R21 — Budgets

Daemon memory: per watched working tree < 1 MB (fingerprints, 256 watched folders, caches);
diff buffers ≤ 16 MiB transient; LRU of 64 turn file lists ≈ 1–3 MB → SC-009 (< 20 MB with three
trees). Disk: scratch index ≈ size of the owner's index (≈ 100 bytes per file: 10 MB at 100,000
files) per working tree; checkpoint objects only for changed content.

## Decisions

(Owner reachable only through the integrator; taken from round 9 #3, ADR-008, research-m2 Q4,
specs 003/009/015 and conservative defaults.)

1. Capability `changes` (+ `streams`); RPCs `changes.list`, `changes.turns`, `changes.restore`,
   `changes.watch`/`unwatch`, notification `changes.changed`; stream kind `changes.diff` (R1).
2. Shell out to git ≥ 2.20 with a sanitised environment, no optional locks, fixed diff options;
   never write the owner's index, HEAD, branches, stash or config; never run gc (R2, R11).
3. "Since last commit" = working tree vs HEAD + untracked; no staged/unstaged split (R3).
4. Turn = spec 003 turn counter; start at the counter's rise, end when leaving working/blocked,
   on exit or at the next turn (R6).
5. Checkpoints through a persistent per-working-tree scratch index, `add -A` (16 MiB untracked
   cap, 10,000 new-file cap), `write-tree`, `commit-tree --no-gpg-sign`, create-only `update-ref`
   (R4).
6. Refs `refs/divider/checkpoints/<lineage>-<sid>/<turn>/{start,end}` with trailer metadata;
   backups `refs/divider/reverts/<wt>/<ms>` (R5).
7. Claude Code hook acknowledgement waits ≤ 2 s for the start checkpoint (R6).
8. Diffs = git hunks from blob pairs with a Divider-written header, histogram, 4 MiB cap; hunk
   metadata for the UI and restore (R7).
9. Refresh in the daemon: 015 watch hub (in-daemon subscriber) + status events + poll ≥ 2 s while
   a session of the tree works, adaptive; fingerprinted notifications (R9).
10. Restore whole file or hunk to the scope's older side with a current-version precondition,
    backup ref for undo, 015's atomic replacement; never the index (R10).
11. Retention: 200 turns per live session, 7 days after a session ended, 7 days for backups,
    immediate for vanished worktrees (R11).
12. Desktop: "Changes" mode in 015's explorer card + reusable diff card with gpui-kit `Diff`,
    Unified/Split remembered, gutter-marker hunk reverts, cool diff tints (R15).
13. TUI `^B D` overview + pager tab; no revert (R16). CLI `divider changes`, in the agent manual
    (R17).
14. Handover: nothing in the handover state; refs and scratch files on disk; captures/restores
    finish or are redone "late"; watches and streams re-established by clients (R18).
15. Worktrees handled separately; namespaces tied to their working tree (R13).
16. ADR-030 records the lasting parts: capability, ref layout and trailers, capture method, turn
    definition, retention, error codes 110–117.

## Decisions taken during implementation

(2026-12-05, implementation agent; the owner is reachable only through the integrator, so each
choice is the conservative one and is listed here for review.)

1. **T001 prerequisites** (specs 009–016 merged): 015's `WatchHub`, the replacement primitives
   (`fs::platform::{replace, identity, mode_of, umask, sync_dir}`), `RpcError.data`, the explorer
   card and file-open entry exist. Codes 100–105 belong to 016; 110–117 are free and used. Dev VPS:
   git 2.43.0. The musl `divider` size is not recorded this round (no release builds before 020).
2. **Hub extension**: `FsService.hub` became `Arc<WatchHub>`; `WatchHub::subscribe_internal`
   registers an internal subscriber id (≥ 2^62) sharing the ref-counted OS watches and the 100 ms
   batches; `WatchSubscription::set_paths` replaces its set, dropping it releases the watches.
3. **Status observer**: `status::hub::Hub::observe()` sends every live status first and then each
   publication under the same lock. A `working` hook report carries an acknowledgement
   (`Cmd::Hook(params, Some(ack))`): the session publishes a raised turn at once (skipping the
   50 ms coalescing) and answers the new turn; `status.report` then waits for the start
   checkpoint (≤ 2 s) on a spawned task. Other reports answer at once as before.
4. **Rebuild only for adopted sessions**: `ChangesService::adopted(ids)` (called by
   `Daemon::adopt`) marks sessions restored by a handover; only they are rebuilt from refs (late
   edges). A new session's first turn is never marked late.
5. **No end+start tree sharing**: each edge runs its own `add -A`/`write-tree`; with nothing
   changed the scratch index's stat pass is cheap and `write-tree` returns the same tree id, which
   is the "equal content" reuse (no extra code).
6. **Object format**: the empty tree/blob come from `git hash-object` (works for SHA-1 and
   SHA-256); `extensions.objectFormat` is not read.
7. **Blob-pair diffs have no path**, so `.gitattributes` `-diff`/`binary` do not apply to the
   binary check; git's content check (NUL bytes) decides.
8. **Renames**: reverting the new path restores the source's content at that path (absent → the
   file is deleted); the old path is listed as deleted and restored on its own. The backup ref
   and Undo cover a mistaken revert.
9. **Other daemons' namespaces**: `Relay` now records the far daemon's lineage from `hello`;
   their sessions map to local ids. A turn without an end is `running` only when it is that live
   namespace's newest turn (their open state is not visible here), else `interrupted`.
10. **Handover**: `quiesce()` stops new captures/restores and waits ≤ 2 s for running ones, then
    answers pending hook waits. A git child still running is not killed (the process execs; B
    removes a stale scratch `index.lock` at start, before any capture). Queued edges are dropped
    by A and recorded late by B's rebuild. An aborted handover thaws and resumes the queues.
11. **Sweep**: one `update-ref --stdin` transaction per working tree; if any ref changed since the
    listing the transaction fails and nothing is deleted (next sweep retries). Vanished working
    trees are detected without the 10 s resolution cache.
12. **Not implemented** (bounded by the 4-slot limit instead): joining identical concurrent list
    requests. The poll watches the root, git dir, `refs/heads` and ≤ 256 entry folders (not the
    current branch's nested ref folder; the poll and git dir events catch branch updates).
13. **Diff stream**: everything (resolution and the diff) is computed before the stream is
    accepted, so git failures are refusals with the JSON error object rather than `ERROR` after
    acceptance.
14. **CLI**: sizes print as `2.1 KB`; `--turn last` on a namespace without turns exits 3.
15. **TUI**: the "older Divider" / "not a repository" sentences are shown inside the overlay box
    (one line, any key closes) rather than replacing the hint bar, matching 015's finder.
16. **Desktop layout**: the rules (Changes model, diff card choices, revert wording) live in
    `crates/divider-desktop/src/changes/{model,diff_card}.rs` and are tested without GPUI; both
    GPUI views (the Changes mode and the diff card) are in `ui/changes.rs`, because the crate
    keeps every GPUI view under `ui/` behind the `gui` feature (as 015 and 016 do).
17. **Fourth mode**: 016 had already added Problems, so the header reads "Files · Search ·
    Problems · Changes". Ctrl+Shift+G always selects Changes (no toggle back, unlike
    Ctrl+Shift+M). The mode watches only while the card is shown with Changes selected.
18. **Language**: `DiffFile::with_language` is not called: gpui-kit detects the language from
    the path, which is the "by extension" rule.
19. **Navigation**: F7 / Shift+F7 walk the daemon's hunks (wrapping) and scroll with
    `scroll_to_line` rather than `next_change`/`previous_change`, which move relative to the
    viewport and expose no index; so the card always knows the hunk Alt+R reverts (the first
    when none was chosen). A click on a line also makes its hunk current. A live re-fetch
    scrolls back to the last navigated or clicked line (`DiffState` exposes no top line).
20. **Revert dialog**: no Enter shortcut — Cancel comes first and the revert needs a press on
    "Revert". Undo stays as long as the notification (gpui-kit's default duration; setting an
    action turns autohide off, so it is turned back on; the ×2 duration is not configurable).
    "Revert file…" in the list fetches the diff header first (the `expect` precondition), then
    shows the same dialog; the list refreshes from `changes.changed`, the card re-fetches.
21. **Timeline marks**: live sessions draw the hollow ring, ended ones the dashed ring (the
    session's live status is not looked up in the roster); a running turn draws the tracking arc,
    still (the list does not animate).
22. **Keyboard menu**: gpui-kit `Tree` context menus open by pointer only, the same limit as
    015's explorer; Enter / Ctrl+Enter open diffs and the diff card's buttons revert and open the
    file, but "Copy path" and "Copy turn diff command" need the pointer.
23. **Closing**: Ctrl+Shift+W closes the focused diff card (its own handler of the workspace's
    close action, as editor cards do); "Open file" opens pinned at the mapped line.
24. **Tint contrast**: gpui-kit draws muted line numbers on the 12 % row tint only and code text
    on the 30 % inline tint above it; the `glass.rs` test checks each where it is drawn (muted
    on the 30 % layer would be about 2.5:1, but gpui-kit never draws it there).
25. **Clippy fixes** found by `scripts/xwin.sh clippy` (toolchain 1.100): an unreachable
    statement after the non-Unix symlink refusal, complex types (now aliases), a `while let`
    loop, `contains`, and the TUI's large `Mode::Changes` variant (now boxed).

## Long runs (T035, 020 release gate, 2026-12-06)

Dev VPS (aarch64, shared load), `crates/divider-core/src/changes/tests.rs` ignored tests, debug
build unless noted; captures, lists and diffs run the real git 2.43.

| Check | Result |
|---|---|
| SC-003 warm end capture (10 changed files + a 2,000-line rewrite) | 107 ms at 10,000 files (≤ 300 ms); 512 ms at 100,000 files (≤ 2 s). Cold first capture 113 ms / 436 ms. |
| SC-001 at 100,000 files | head list 164 ms (≤ 1 s); 2,000-line diff 27 ms (≤ 500 ms). |
| SC-004 interleaving | 250 turns = 500 captures, 500 lists, 250 restores in 50 s while the owner loop made 2,847 commits (`add -A` + `commit`): no lock collision, every turn listed its change, every restore applied. |
| SC-005 hook path | 50 turns with a write right after each acknowledgement: every turn shows exactly its file; slowest acknowledgement 1.13 s (< 2 s). |
| SC-007 handovers | 20 handovers at random points (8 before the start capture, 5 mid-turn, 7 at the end): every turn has its start and end, exactly its file, 40 refs, none duplicated. |
| SC-008 timeline and sweep | 50 namespaces × 200 turns (20,000 refs): `changes.turns` 925 ms in release (1.16 s debug; ≤ 1 s asserted in release); one sweep removed the 10,000 refs of 25 ended namespaces older than 7 days in 3.7 s and kept the 25 live ones. |
| SC-009 memory | process RSS 24,188 → 24,372 KiB with three watched 10,000-file trees (+184 KiB, < 20 MB); unchanged after unwatch. |
