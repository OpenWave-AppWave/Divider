# Contract: Git usage and checkpoint storage

What the daemon runs and stores in a repository. Rationale: research R2–R13. Module:
`crates/divider-core/src/changes/git.rs` (process runner) and siblings.

## Invariants (tested)

1. The owner's index file, `HEAD`, `refs/heads/*`, `refs/tags/*`, `refs/stash`, `config`, hooks
   and working files are never written, except working files by a confirmed `changes.restore`.
2. No command takes `<git_dir>/index.lock` (`GIT_OPTIONAL_LOCKS=0`; captures use the scratch
   index).
3. Only references under `refs/divider/` are created or deleted; creation is create-only.
4. No hook (also `reference-transaction` and `post-index-change`: every command runs with an
   empty `core.hooksPath`), signing program, external diff, textconv or pager runs.
5. No `gc`, `prune`, `repack`, `pack-refs`, `fsck` or `maintenance` is run.

## Process runner

```text
git -C <root> -c core.quotePath=false -c color.ui=false -c gc.auto=0 -c maintenance.auto=false \
    -c core.hooksPath=<~/.divider/state/changes/no-hooks (empty, 0500)> [extra -c] <args>
    (scratch commands: extra -c core.fsmonitor=false)
env: remove GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY
            GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_NAMESPACE GIT_CEILING_DIRECTORIES GIT_PREFIX
            GIT_CONFIG_PARAMETERS GIT_CONFIG_COUNT
     set    GIT_OPTIONAL_LOCKS=0 GIT_TERMINAL_PROMPT=0 GIT_PAGER=cat LC_ALL=C
            (scratch commands also GIT_INDEX_FILE=<scratch index>)
stdin: null unless the command reads it; stdout captured (bounded per command); stderr ≤ 64 KiB
timeouts: list 30 s, capture 60 s, diff 30 s, restore 30 s → kill → CHANGES_GIT_TIMEOUT
Windows: git.exe, CREATE_NO_WINDOW
```

Version probe once per daemon: `git --version` → `git version X.Y.Z…`; < 2.20 or spawn failure →
`CHANGES_GIT_UNAVAILABLE`.

## Resolve a root

`git rev-parse --show-toplevel --absolute-git-dir --git-common-dir` and
`git config --get extensions.objectFormat` (absent → `sha1`; `sha256` → 64-hex ids), both
available on git 2.20. Cached 10 s per input path.

## List: scope `head`

```text
git rev-parse --verify -q HEAD                       → commit, or exit 1 = unborn
git symbolic-ref -q --short HEAD                     → branch, or exit 1 = detached
git diff <HEAD|EMPTY_TREE> --raw --numstat -z -M --no-ext-diff --no-textconv \
         --ignore-submodules=none
git status --porcelain=v2 -z --untracked-files=all --ignore-submodules=none --no-renames
```

`EMPTY_TREE` = `git hash-object -t tree --stdin </dev/null` (once per object format). From
`status` only `? <path>` (untracked) and `u …` (conflicted: kind of that path) records are used.

## Scratch index

`~/.divider/state/changes/<id>/index`, `<id>` = 16 hex of SHA-256(root path bytes).

Seed when missing or unreadable (`GIT_INDEX_FILE=<scratch> git ls-files -s` fails):
- split index in use (`git config --type=bool --get core.splitIndex` prints `true`, or the git
  dir holds a `sharedindex.*` file) or no owner index → `GIT_INDEX_FILE=<scratch> git read-tree
  <HEAD>` (unborn: `git read-tree --empty`); the first capture then hashes every file once;
- otherwise copy the owner's index file to the scratch path (plain read; no lock taken).

## Capture (one edge, or a live tree)

```text
GIT_INDEX_FILE=<scratch> git -c core.fsmonitor=false ls-files -z --others --modified \
                         --exclude-standard
  → lstat each; regular file > 16 MiB → excluded; > 100 excluded or > 10,000 "others" → skip
GIT_INDEX_FILE=<scratch> git -c core.fsmonitor=false add -A --ignore-errors -- . \
                         [':(exclude,literal,top)<path>' …]
GIT_INDEX_FILE=<scratch> git update-index -z --force-remove --stdin   (excluded paths, if any)
GIT_INDEX_FILE=<scratch> git write-tree                                → <tree>
```

Live tree: stops here. Checkpoint (unless `<tree>` equals the namespace's previous tree, then
the previous commit's tree is reused and only a new commit is made):

```text
GIT_AUTHOR_NAME=Divider GIT_AUTHOR_EMAIL=divider@localhost
GIT_COMMITTER_NAME=Divider GIT_COMMITTER_EMAIL=divider@localhost
git commit-tree --no-gpg-sign [-p <HEAD>] -F - <tree>       (message on stdin, below) → <commit>
git update-ref -m "divider checkpoint" refs/divider/checkpoints/<ns>/<turn>/<edge> <commit> ""
```

End edges additionally compute `Divider-Stats` before the commit:
`git diff-tree -r -M --numstat -z --no-ext-diff <start commit> <tree>` (files, Σ adds, Σ dels;
binary files count as files only).

Skipped capture (limits, R4): commit of HEAD's tree (or the empty tree) with `Divider-Error` and
no `Divider-Skipped`; the turn lists no files.

`update-ref` failing because the ref exists (another daemon wrote it) → log, keep the existing
one.

## Checkpoint commit message

```text
Divider checkpoint: <session name, ≤ 80 chars, control chars removed> turn <N> <start|end>

Divider-Session: <lineage>-<sid>
Divider-Name: <session name>
Divider-Agent: <agent>                    (omitted when unknown)
Divider-Turn: <N>
Divider-Edge: <start|end>
Divider-Time: <epoch ms>
Divider-Worktree: <absolute root, host-native>
Divider-Head: <commit hex | unborn>
Divider-Late: true                        (optional)
Divider-Stats: <files> <adds> <dels>      (end only)
Divider-Overlap: <ns> <name>              (end only, repeated)
Divider-Skipped: <repo-relative path>     (repeated)
Divider-Error: <reason>                   (skipped capture only)
```

Trailer values are single lines; paths with newlines are never captured (git cannot store them
portably either — such files are excluded and listed as not captured with a C-quoted name).

Read back with one command per working tree:

```text
git for-each-ref --format='%(refname)%00%(objectname)%00%(contents:subject)%00%(trailers:unfold,only)%00' \
    refs/divider/checkpoints/
```

## Turn file lists

```text
git diff-tree -r -M --raw --numstat -z --no-ext-diff <start> <end|next|live-tree>
```

## Per-file diff

```text
older blob:  git rev-parse --verify -q <source commit>:<old path or path>   (absent → none)
             git ls-tree -z <source commit> -- <path>                        (mode)
newer blob:  end/next: same on that commit; live/head: git hash-object -w --path=<path> -- <path>
             (absent file → none; mode from lstat: 100755 if any x bit, 120000 for symlinks,
              160000 if a gitlink in the index)
patch:       git diff --no-color --no-ext-diff --no-textconv --histogram -U3 \
                  <older|EMPTY_BLOB> <newer|EMPTY_BLOB>
```

`EMPTY_BLOB` = `git hash-object -t blob --stdin </dev/null`. Output lines before the first `@@`
(or the `Binary files` line) are replaced by Divider's header (research R7):

```text
diff --git a/<old> b/<new>
[new file mode <m> | deleted file mode <m> | old mode <m1>\nnew mode <m2>]
[rename from <old>\nrename to <new>]                       (renames; no similarity line)
index <a7>..<b7>[ <mode>]
--- a/<old> | --- /dev/null
+++ b/<new> | +++ /dev/null
```

Submodules: `Subproject commit <a>` / `<b>` lines as git prints for gitlinks (no blob diff).

## Restore

```text
current:     git hash-object --path=<path> -- <path>          (with filters; absent → null)
raw check:   git hash-object --no-filters -- <path>           (hunk restore only; must equal current)
content:     git cat-file --filters --path=<path> <source>:<path>      (whole file)
backup:      live tree (Capture steps) → commit-tree -F - (subject "Divider revert backup: <path>",
             trailers Divider-Worktree, Divider-Time) →
             git update-ref refs/divider/reverts/<id>/<epoch ms> <commit> ""
```

Hunk splice and write: research R10; atomic replacement through spec 015's commit core.

## Sweep

```text
git for-each-ref --format='%(refname)%00%(objectname)%00%(trailers:key=Divider-Session,valueonly)%00%(trailers:key=Divider-Time,valueonly)%00%(trailers:key=Divider-Worktree,valueonly)' refs/divider/
git update-ref --stdin            # one transaction: "delete <ref> <old-oid>" per expired ref
```

Rules: research R11 (200 newest turns per live namespace; 7 days after the newest checkpoint of an
ended namespace; 7 days for backups; namespaces of a vanished working tree at once).
