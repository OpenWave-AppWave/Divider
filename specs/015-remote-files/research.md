# Research: Remote Files

Inputs: docs/research-m2.md Q1–Q3 (and Q6's notes on drag), docs/decisions.md round 9 (#1, #6),
round 11 order, ADR-001/002/003/013/019/020, spec 009 contracts (streams, protocol-v2, handover,
instances), spec 012 (branch `012-screenshot-paste`: `paste.put`, `upload.rs`), spec 011
(branch: host links, error codes 30–39), gpui-kit 0.11 / gpui-pre 0.3.14 sources (Tree, DockArea,
`external_drag_payload`, `start_external_drag`), the vendored `gpui-pre-windows`.

## R1 — Protocol surface

**Decision**: one capability `files` (requires `streams`), announced by every 015 daemon on all
platforms. RPC methods for small, bounded operations: `fs.info`, `fs.list`, `fs.stat`,
`fs.watch`, `fs.unwatch`, `fs.create`, `fs.rename`, `fs.move`, `fs.delete`, `fs.find`; one
notification `fs.changed`. Stream kinds for everything unbounded: `fs.read` (file content or a
folder archive, daemon → client), `fs.write` (file content or a folder archive, client → daemon),
`fs.search` (JSON lines, daemon → client). Client-side error `FILES_UNSUPPORTED` (70) when
`files` or `streams` is not negotiated. No `PROTOCOL_VERSION` bump (009 versioning rule).

**Rationale**:
- Control frames are capped at 1 MiB and sent at `Control` priority, above terminal output
  (009 protocol-v2.md). File content, archives and search results can be large or many, so they
  go on streams at `Bulk` priority and get credit flow and cancellation for free; a lost
  connection cancels them (009). A search result flood as notifications would overtake terminal
  output.
- `fs.read`/`fs.write` as stream kinds keep the brief's names while giving one code path for the
  editor's small reads/saves and for multi-GB transfers (same verification, same atomic commit).
- `fs.find` stays an RPC: a query over an in-memory index answers in milliseconds with ≤ 200
  items; cancelling is unnecessary (the client discards out-of-order answers).

**Alternatives**: inline content in `fs.read` RPC results (frame cap, JSON escaping, no
progress); separate upload/download kinds besides read/write (two verification paths);
notifications for search (priority inversion, see above).

## R2 — Paths and names

**Decision**:
- Requests carry absolute host paths in the host's native form, or `~`/`~/…` (`~\…` on Windows)
  which the daemon expands to the user's home (`paths::home_dir()`). Components `.` and `..` are
  refused (`INVALID_PATH`): clients never build them, and lexical `..` resolution disagrees with
  the OS when links are involved.
- Results always carry absolute paths (`Entry.path`), and creating/renaming takes a folder path
  plus a *name*, so clients never join host paths. `fs.info` returns `home` and `platform`
  (`unix`/`windows`) for display and for the TUI's editor command.
- Names (create, rename, upload, archive entries): 1–255 bytes, no separator (`/`; Windows also
  `\`), no NUL, not `.`/`..`. Windows hosts additionally: none of `< > : " | ? *` or U+0001–U+001F,
  no trailing dot or space, not a reserved device name (`CON PRN AUX NUL COM1–9 LPT1–9`, any
  extension, any case).
- Entries whose names are not valid Unicode (Unix bytes, Windows unpaired surrogates) are listed
  with U+FFFD and `lossy: true`; their paths cannot round-trip, so operations on them answer
  `NOT_FOUND`/`INVALID_PATH` — the UI disables actions on them.
- Windows: case-insensitive, case-preserving. The daemon never compares path strings to decide
  "same file": rename/move "destination exists" checks compare file identity (volume serial +
  file index; Unix `dev`+`ino`), so a case-only rename is allowed. Long paths: std adds the
  `\\?\` prefix for absolute paths itself. UNC paths are accepted as given.

**Rationale**: one place for host path rules (constitution VII); the client cannot get them wrong.

**Alternatives**: client-side path joining with a separator from `fs.info` (every client
reimplements Windows rules); relative paths against a root (the explorer root changes).

## R3 — Listing and the `ignored` flag

**Decision**: `fs.list` reads the folder with two `ignore::WalkBuilder` passes at `max_depth(1)`:
pass A with `standard_filters(false)` (everything), pass B with the standard git filters
(`.gitignore` at every level up to the repository root via `parents(true)`, `.git/info/exclude`,
global gitignore, `.ignore`) but `hidden(false)` (dotfiles are not "ignored"). `ignored = in A and
not in B`. The `.git` folder is always `ignored`. Children of a folder the parent listing marked
ignored are ignored too (pass B would not descend). `require_git` stays default (true): outside a
repository `.gitignore` files are not applied, matching git and ripgrep. Sorting: folders (and
links to folders) first, then everything else, each by case-insensitive name then exact name.
Paging: `offset`/`limit` (default and maximum 5,000) over the sorted listing; `total` returned.
Metadata: `symlink_metadata` per entry; for links, `metadata` once more for `target`.

**Rationale**: research-m2 Q2 proposes `WalkBuilder` depth 1 with an `ignored` flag; the walker
filters rather than flags, and two passes at depth 1 cost two `readdir`s on an already-cached
folder — far less code than maintaining a matcher stack per folder. `ignore` is already in the
lock file (0.4.35).

**Alternatives**: `ignore::gitignore::Gitignore` per folder with a hand-built parent chain
(re-implements what the walker does); hiding ignored entries (round 9 #1 says show dimmed).

## R4 — Version tags (etags)

**Decision**: `etag = "<dev>-<ino>-<size>-<mtime_ns>-<sha16>[-r]"` (decimal; `sha16` = first 16
hex digits of the SHA-256 of the content, `-` when not hashed; `-r` = racy). Windows: `dev` =
volume serial number, `ino` = 64-bit file index (`GetFileInformationByHandle`), `mtime_ns` =
`LastWriteTime` × 100. The tag is opaque to clients.

- `fs.read` of a file ≤ 16 MiB reads it whole, hashes it and checks that `stat` before and after
  agree (else retries once, then fails `CONFLICT` "changed while reading"); larger files are
  streamed and carry `sha16 = -`. The same rule makes the tag returned by a commit (R5).
- Racy: the tag is marked `-r` when the file's mtime is less than 2 s before the moment the tag
  was made (a later write in the same timestamp tick could keep size and mtime).
- Matching `if_match` against the current file: stat part equal and tag not racy → match without
  hashing; otherwise, when the tag has a hash, hash the current content and compare `sha16`
  (equal → match, even if the stat part differs: an agent rewrote identical bytes, no update can
  be lost); a tag without hash (files > 16 MiB) matches on the stat part only.

**Rationale**: research-m2 Q2 ("(dev, inode, size, mtime_ns) plus a content hash; mtime alone is
unreliable"). The 2-second racy window is git's racy-clean rule: same-size writes within one
timestamp tick are caught by hashing. SHA-256 is already a dependency (`sha2`, hardware
accelerated on x86 and, since 0.11 (T044), on aarch64); 16 hex digits make an accidental collision
irrelevant.

**Alternatives**: xxhash (new dependency for a few ms on ≤ 16 MiB); mtime-only (fails SC-008);
always hashing (needless reads for every save of an unchanged big file).

## R5 — Atomic save and commit

**Decision** (one module, used by `fs.write` and by 012's `paste.put` through `upload.rs`):
1. Resolve the target: a symlink is followed to its final target (`canonicalize` of the link),
   so the link stays and its target is replaced.
2. Temporary file: for resumable uploads (R9) `~/.divider/upload/<upload_id>.part` when it is on
   the same device as the target's folder; otherwise (and for saves) `.<name>.<16 hex>.divider-tmp`
   in the target's folder. Created `O_CREAT|O_EXCL|O_NOFOLLOW` (Windows `CREATE_NEW`), mode 0600
   while written.
3. Write, verify size and SHA-256, `fsync` (Windows `FlushFileBuffers`).
4. Permissions: replacing → copy the target's mode bits (Unix; owner/group are kept by the user
   owning both or are lost — documented: Divider runs as the user); new file → `params.mode &
   0o777` if given (uploads from Unix clients keep the exec bit), else `0o666 & !umask`.
5. Commit:
   - replace (`if_match` tag or `*`, target exists): Unix `rename`; Windows `ReplaceFileW`
     (keeps attributes, ACL, creation time; sharing violation → `BUSY`). Target with
     `nlink > 1` (Unix) → rewrite in place (`O_TRUNC`, write, `fsync`) — hard links survive,
     not atomic (documented).
   - create (`if_match: null`, or "keep both"): no-replace rename — Linux `renameat2(RENAME_NOREPLACE)`
     (fallback `link` + `unlink` on filesystems without it), macOS `renamex_np(RENAME_EXCL)`,
     Windows `MoveFileExW` without `MOVEFILE_REPLACE_EXISTING`. `EEXIST` → `EXISTS`; with "keep
     both" the next name `name (n).ext` (n = 1…999) is tried.
6. `fsync` the folder (Unix).
7. `if_match` is checked at open (refuse before data) and again right before step 5 (R4); a
   mismatch at step 5 keeps a resumable temp so "Overwrite" can commit it without re-sending.

**Rationale**: research-m2 Q2 (temp, fsync, rename, preserve mode; fall back to in place for
hard links and symlinks). Following symlinks to their target replaces content without breaking
links. No-replace renames close the window in which an agent creates the same name.

**Alternatives**: in-place writes always (torn reads by agents); `std::fs::rename` on Windows
(`MoveFileExW` with replace: loses ACL/creation time, fails when the target is open without
`FILE_SHARE_DELETE` the same way).

## R6 — Watching

**Decision**: `notify` 8 (already in the lock file) with the platform's recommended watcher
(inotify; FSEvents on macOS; `ReadDirectoryChangesW` on Windows), every watch
`RecursiveMode::NonRecursive`. A watched *file* is watched through its parent folder (OS watch on
the folder, events filtered to that name), because editors and agents save by renaming a new file
over the old one and an inode watch would go silent after the first such save. Our own coalescing
("debouncer"): events are mapped to the watched path they affect (the folder whose direct entry
changed, or the watched file itself), collected
per connection, and flushed every 100 ms as one `fs.changed {paths, rescan}`; a path is reported
at most twice per second. `fs.changed` says *which watched path changed*, not how: clients re-list
a folder or re-read/re-stat a file — the listing is the truth, so event kinds and rename pairing
are not needed. `Event::need_rescan()` (inotify `IN_Q_OVERFLOW`, Windows buffer overflow, FSEvents
`MustScanSubDirs`) or a watcher error → `rescan: true` to every connection with watches; clients
re-read everything they watch. OS watches are reference-counted across connections; a
connection's set ends with it. Limits: 4,096 watched paths per daemon; beyond that, or when the OS
refuses (`ENOSPC` on inotify), the path is returned in `refused` with a reason and the explorer
marks it "not live".

**Rationale**: brief and research-m2 Q2 (scoped watches, ~100 ms like Zed, rescan on overflow).
Because the protocol reports only "changed", `notify-debouncer-full`'s rename matching and file-id
cache bring nothing; ~60 lines of batching on the existing `notify` dependency are smaller than a
new crate.

**Alternatives**: `notify-debouncer-full` (new crate, `file-id`), `notify-debouncer-mini` (does
not expose overflow reliably); recursive watches of the whole project (inotify limits; Zed
issue #62545); polling (cost and latency).

**Known gaps** (documented, edge cases): network filesystems and `/mnt/c` inside WSL deliver no
events → Refresh; on Windows a watched folder cannot be renamed by other programs while watched
(RDCW holds a handle) [INFERENCE: standard RDCW behaviour; `notify` opens with
`FILE_SHARE_DELETE`, which allows rename of the folder itself but not of its parent on some
versions] — verified in quickstart §4.

## R7 — Path index and quick open

**Decision**:
- Index per root, built on the first `fs.find` for that root with `ignore::WalkBuilder::build_parallel`
  (standard filters, `hidden(false)`, `.git` skipped, `follow_links(false)`), files only, relative
  paths with the host separator stored in one `String` arena with `u32` offsets (≈ 60 B per
  file: ~18 MB at 300,000 files). Cap 300,000 files (`capped: true`).
- Freshness: a query on an index whose last walk ended > 10 s ago starts a background re-walk;
  queries meanwhile use the old index. `fs.changed`-producing events under the root patch the
  index (created/removed files in watched folders). An index unused for 10 min is dropped; at most
  4 indexes (LRU).
- Matching: `nucleo-matcher` 0.3 (the matcher crate of `nucleo`, no thread pool): `Pattern::parse`
  (fzf syntax: `'exact`, `^prefix`, `suffix$`, `!not`), `CaseMatching::Smart`,
  `Normalization::Smart`, `Config::DEFAULT.match_paths()`; scoring over the arena on a blocking
  thread; top `limit` (default 50, max 200) by score, ties by shorter path then name; positions
  returned as char indices into `rel`.
- While the first walk runs, `fs.find` answers from what was found so far with `complete: false`;
  the client repeats the current query every 250 ms until `complete`.
- Empty query: the desktop shows files opened in this window under this root (≤ 20), the daemon
  is not asked.

**Rationale**: research-m2 Q2 ("index on the daemon, nucleo, only top N back; the TUI reuses
it"). `nucleo-matcher` alone is enough: a single-threaded match over 300,000 short strings takes
tens of milliseconds [INFERENCE from nucleo's published benchmarks; measured in T041], and the
full `nucleo` adds a worker pool and injector we do not need for request/response queries. A
recursive watch to keep the index exact is avoided (R6); the 10-second re-walk keeps it fresh
enough for "file created a moment ago" (US2 #3: a re-walk of 100,000 files takes well under a
second on the VPS [INFERENCE; measured in T041]).

**Measured (T041, 2026-12-05, VPS aarch64, 100,000 files, round trip over the local socket)**:
the first walk completes in 196 ms (release) / 623 ms (debug); a warm query takes 9.4 ms / 76 ms
(median of 11). Both inferences above hold.

**Alternatives**: client-side index (research Q1 lesson: never copy the tree to the client);
`fuzzy-matcher`/skim (worse path ranking); a streaming find session with notifications (more
protocol for no visible gain).

## R8 — Content search

**Decision**: stream kind `fs.search` (daemon → client). The daemon walks the root with
`ignore::WalkParallel` (≤ 4 threads; ignore rules unless `ignored: true`; `include` globs as
`ignore::overrides`), searches each file with `grep-searcher` (`BinaryDetection::quit(0)`, line
numbers, memory maps when safe) and a `grep-regex` matcher (`fixed_strings` unless `regex`,
`case_smart`/`case_insensitive`, `word`), and sends JSON lines: one record per file (all its
matches, ≤ 100, `more` flag), then a summary record, then END. Caps: 10,000 matches total, 500
bytes of line text centred on the first match, match ranges as byte offsets into `text`. Cancel =
stream CANCEL (or the connection ending); workers check a shared flag between files and every
1,000 lines. Concurrency: 2 searches per connection, 4 per daemon (REFUSED `BUSY` beyond). An
invalid regex is refused before credit (`INVALID_PARAMS` with the parser's message).

**Rationale**: brief ("grep-searcher streamed + cancellable"), research-m2 Q2; the stream gives
Bulk priority and cancellation without new protocol.

**Alternatives**: running `rg` (not installed on every host; Windows); plain `regex` line loop
(no binary detection, BOM/UTF-16 handling or mmap).

## R9 — Transfers (`fs.read`, `fs.write`)

**Decision**:
- `fs.read {path, offset, if_match, archive}`: the daemon's first bytes are one JSON header line
  (`\n`-terminated) — file: `{kind: "file", size, etag, binary, mtime_ms, mode}`; folder (with
  `archive: true`): `{kind: "archive", files, bytes}` from a pre-walk (progress). Then raw bytes
  from `offset` (files) or a tar stream (folders), then END. Files are stat-checked after reading:
  changed → ERROR `CONFLICT` ("changed while downloading"). Resume = `offset` + `if_match` of the
  first attempt; mismatch → REFUSED `CONFLICT` and the client restarts from 0 once.
- `fs.write {path, size, sha256, if_match, upload_id, mode, keep_both}` (file) or `{path,
  archive: true, bytes}` (folder): validation at open (R2 names, parent folder exists, `if_match`
  condition, free space `size + 64 MiB` via `statvfs`/`GetDiskFreeSpaceExW`), then the daemon's
  first data is one JSON line `{offset}` (0, or the bytes of an existing resumable part, which
  the daemon re-hashes). The client sends the rest, END; the daemon verifies and commits (R5) and
  answers one JSON line `{entry, etag}` then END.
- Resume identity: `upload_id` = 32 hex digits = SHA-256 of `(client-side absolute source path,
  size, mtime, destination path)` truncated — deterministic, so a reconnect, an app restart or
  re-running the same `divider files put` continues the same part. Parts live in
  `~/.divider/upload/` (0700) only when on the target's device (R5); otherwise the upload is not
  resumable (temp beside the target, removed on interruption). Every daemon sweeps
  `~/.divider/upload/*.part` older than 24 h at start and hourly.
- Archives: `tar` 0.4 (already in the lock file), ustar + GNU long names. Daemon → client
  includes regular files, folders (also empty) and symlinks as symlink entries; unreadable files
  abort the stream (ERROR `PERMISSION_DENIED` naming the file) rather than producing an incomplete
  folder. Client → daemon extraction (and client-side extraction of downloads) accepts only
  regular files and folders whose relative path has no root, prefix, `..` or invalid name
  (R2/R14); symlinks, hard links and special entries are skipped and counted (`skipped_links`).
  Extraction goes into a temporary folder (`~/.divider/upload/<16 hex>.dir` or
  `.<name>.<16 hex>.divider-tmp` beside the target) and is renamed (no-replace) into place after
  the end-of-archive marker; any failure removes it. Archives are not resumable (restart).
- Folders are never replaced or merged (Clarifications): the archive destination must not exist,
  or `keep_both` picks `name (n)`.
- `paste.put` (012) is unchanged on the wire; its handler becomes `fs.write`'s receive-verify-commit
  core with a fixed folder, `if_match: null`, the image magic check and no resume. 012's
  `upload.rs` gains `resume`, `commit(Replace | Create | KeepBoth)` and mode handling here.

**Rationale**: research-m2 Q2 transfer rules (temp, sha256, rename, resume from an offset,
directories as tar); 009 streams (the acceptor may send first; results travel on the same
stream, as 012 R2 does). Deterministic resume ids need no state on the client.

**Alternatives**: random upload ids stored by the client (state to persist; CLI re-runs could not
resume); resumable archives (needs per-entry bookkeeping); a separate commit RPC (a window where
the file exists without an answer — 012 R2 rejected it too).

## R10 — Errors

**Decision**: codes 70–79 (spec 009 uses 10–12, 010 20–29, 011 30–39, 012 40, 013 50–59, 014
60–69):

| Code | Name | Meaning |
|---|---|---|
| 70 | `FILES_UNSUPPORTED` | client side: `files`/`streams` not negotiated |
| 71 | `NOT_FOUND` | path (or its folder) does not exist |
| 72 | `EXISTS` | destination exists |
| 73 | `CONFLICT` | version tag mismatch, or the file changed while read |
| 74 | `PERMISSION_DENIED` | the OS denied access |
| 75 | `WRONG_KIND` | folder where a file is needed or the reverse; "other" entries |
| 76 | `NO_SPACE` | not enough free space (refused upload, or the disk filled up) |
| 77 | `INVALID_PATH` | relative path, `.`/`..`, invalid name for the host, lossy name, folder into itself, deleting home/root |
| 78 | `BUSY` | in use by another program (Windows sharing violation, `ETXTBSY`), or too many searches |
| 79 | `IO_ERROR` | anything else (message carries the OS error), incl. crossing filesystems and read-only filesystems |

`RpcError` gains an optional `data` field (JSON-RPC 2.0 standard member; serde default, skipped
when absent; protocol-1 decoders ignore it): `CONFLICT` → `{"etag": current | null}`, `EXISTS`
→ `{"path": existing}`. For `fs.*` stream kinds, the StreamClose REFUSED/ERROR message is that
same error object as JSON (`{"code":73,"message":"…","data":{…}}`, ≤ 4,096 bytes); clients that
cannot parse it show it as text. CLI: `NOT_FOUND` → exit 3 (`not_found`), everything else → 1.
Rust constants: `code::FILES_UNSUPPORTED` and `code::FS_<NAME>` for 71–79 — the prefix avoids
collisions with generic names that specs 016–020 (developed in parallel) may want.

**Rationale**: machine-readable conflicts are required by FR-004/FR-013; reusing the RPC error
shape on streams keeps one decoder. 012 keeps plain-text messages for `paste.put` (its contract).

**Alternatives**: plain-text stream messages with prefixes (fragile); new frame fields (009 is
merged).

## R11 — Desktop layout and keys

**Decision**:
- **Explorer card** = a panel in the dock's *Left* placement (`DockPlacement::Left`, resizable
  handle, default 280 px, 200–480 px, visibility and width in `desktop.json`), between the
  sidebar card and the content cards, 8 px gaps. Surface: the sidebar tint (ink 30 %) — the
  text colours used (text, muted, recency floor) are already contrast-tested there (DESIGN.md).
  Header (42 px): "Files" / "Search" switch (two text buttons, the active one in text colour
  SemiBold, the other muted), then the root line: host · root folder name (tooltip: full path) ·
  "Following <agent>" or a "Follow focused session" ghost button · Refresh · "…" (Open folder…,
  Upload…, Collapse all). Footer: transfers (R14).
- **File card**: a dock card like a terminal pane (title-bar tab with a file icon from the
  gpui-kit set and the file name); header 42 px: name SemiBold · relative folder · host (muted)
  · right: state phrase ("Read-only", "Reloaded · 3s", "Deleted on disk" in error colour, "Not
  connected"). Body: gpui-kit code input in read-only mode, Geist Mono 13.5 px, line numbers,
  built-in find. One card is reused for each open (the most recently focused file card);
  "Open to the side" (Ctrl+Enter in quick open, context menu) splits a new one to the right of
  the focused card (spec 008 split rules: no tab strip inside cards).
- **Keys** (added to `keys.rs` and its collision tests): quick open `ctrl-p` bound in the explorer,
  file card and empty-state contexts plus `ctrl-shift-p` global (macOS `cmd-p` global); search
  `ctrl-shift-f` (`cmd-shift-f`); explorer toggle `ctrl-shift-e` (`cmd-shift-e`). Ctrl+Shift+letter
  is safe globally: legacy terminal encoding cannot distinguish it from Ctrl+letter, so programs
  never relied on it, and 008 already takes Ctrl+Shift+K/W/L. Inside the explorer: arrows, Enter
  (open), F2, Delete, F5, context-menu key / Shift+F10.
- Palette commands: "Go to file…", "Search in files…", "Show files" / "Hide files",
  "Open folder on <host>…".

**Rationale**: status first (PRODUCT principle 1): the sidebar with agents stays visible; the
explorer is a separate, resizable card (gpui-kit DockArea already supports Left docks).
Reusing one file card avoids splitting the content area on every open (008 makes every card a
split). The read-only card is the spec 016 editor's seed (016 owns editing, highlighting, tabs).

**Alternatives**: explorer inside the sidebar card (hides the status list); a tab strip in a file
card (contradicts 008's "no tab strip inside a card" until 016 decides); plain Ctrl+P globally
(steals readline's previous-history from terminals).

## R12 — Lazy tree on gpui-kit `Tree`

**Decision**: `TreeState` items are rebuilt from a desktop-side model (`ExplorerModel`: map from
path to loaded listing + expanded set). Folder items always get children so the Tree draws them as
folders (`TreeItem::is_folder` = non-empty children): an unloaded folder has one disabled
placeholder child `"<path>\u{0}loading"` ("Loading…"), an empty folder one disabled
`"(empty)"` child, a folder with more than 5,000 entries a last "Show N more" item. Item ids are
absolute paths (stable, domain-derived — gpui-kit Coding Guides "Stable identity"). `TreeEvent::Expanded(id)`
→ `fs.list` + `fs.watch`; `Collapsed` → `fs.unwatch`. `set_items` clears the selection (gpui-base
`tree.rs`), so the model re-applies it with `set_selected_item` after every rebuild. Rendering per
row: icon (folder/file/link from the gpui-kit icon set), name (text or recency floor colour when
ignored; tooltip "Ignored by .gitignore" / "Link to …").

**Rationale**: research-m2 Q3: "children are built eagerly, so lazy loading means calling
`set_items` on expand". Placeholders are the smallest way to get folder affordances for unloaded
folders.

**Alternatives**: a custom virtual list (re-implements keyboard navigation and accessibility the
Tree already has).

## R13 — Drag-out to Windows Explorer

**Facts** (gpui-pre 0.3.14 sources): `Interactivity::external_drag_payload(resolver)` registers a
resolver called *once per drag*, when the pointer leaves the window, returning
`ExternalDragPayload::Files(FileDragPaths)` — local paths only. The window then calls
`PlatformWindow::can_start_external_drag()` / `start_external_drag(&payload)`; the defaults return
`false`, only Wayland implements them; the Windows crate (vendored) does not. When the platform
drag ends, the platform must deliver `PlatformInput::FileDrop(FileDropEvent::Ended)` so GPUI
calls `end_platform_drag`; a drag returning into the source window is restored as an internal
drag by GPUI (`restore_platform_drag` on `FileDropEvent::Entered`).

**Decision**:
1. Desktop: an explorer row's `on_drag` creates `%TEMP%\Divider\drag\<16 hex>\` and starts the
   download (R9: file or archive extracted there) immediately, unless the item is larger than
   256 MiB (file size; folders: the archive header's `bytes`, cancelled if over). While the
   download runs, a marker file `<dragdir>\.pending` exists; it is removed on success and replaced
   by `.failed` (with the reason) on failure. The resolver returns `Files([(<dragdir>\<name>,
   is_dir)])` at once.
2. Vendored `gpui-pre-windows` patch 3 ("Divider patch: drag-out"): `can_start_external_drag →
   true`; `start_external_drag` stores the payload and `PostMessageW`s a private window message,
   returning `true` (so `DoDragDrop`'s modal loop never runs inside GPUI's borrowed event
   dispatch); the message handler calls `SHDoDragDrop(hwnd, data_object, None,
   DROPEFFECT_COPY)` with our `IDataObject` and the shell's default drop source and drag image,
   then posts `FileDropEvent::Ended` to the window.
3. Our `IDataObject` offers `CF_HDROP` (a `DROPFILES` block in an `HGLOBAL`) and `Preferred
   DropEffect = DROPEFFECT_COPY`, aggregates the free-threaded marshaler and implements
   `IDataObjectAsyncCapability` (`GetAsyncMode → TRUE`). `GetData(CF_HDROP)`: when no `.pending`
   marker exists in any payload folder → answer; when called after `StartOperation` (async
   extraction, Explorer's background thread) → wait for the marker to disappear (poll 50 ms; up to
   30 min; `.failed` → `E_FAIL`); when called synchronously → wait at most 1 s, then
   `DV_E_FORMATETC` (the drop does nothing) and post a private message so the desktop shows "The
   download of <name> was still running; use Download to… for large files".
4. Temporary drag folders older than 24 h are removed at app start and hourly (never one with
   `.pending`); Explorer copies asynchronously after the drop, so they are not removed at drop.
5. Self-drop: GPUI restores the drag as internal on re-entry; the explorer's and terminal's
   external-drop handlers ignore paths under `%TEMP%\Divider\drag\` (so 012's pane drop does not
   upload the temporary copy).
6. macOS/Linux: drag-out where gpui-pre implements it (Wayland today), resolver returns a payload
   only when the download is complete (no delayed-extraction equivalent).

**Rationale**: round 9 #6 requires drag-out to Explorer in M2; the brief fixes "downloaded to a
temp dir first" (GPUI's payload is local paths; `ExternalDragPayload` lives in the non-vendored
`gpui-pre` crate, so virtual files via `CFSTR_FILECONTENTS` would mean vendoring gpui-pre).
`SHDoDragDrop` supplies the drop source and the drag image. Posting the drag out of the event
dispatch avoids re-entrant borrows of the window state during the modal loop.

**Unverified (spike T028–T030 on the owner's PC, started early)**: that Explorer uses
`IDataObjectAsyncCapability` with `CF_HDROP` from another process and calls `GetData` on its
background thread through the free-threaded marshaler; that GPUI keeps rendering during the modal
loop (the window procedure is still pumped). If async extraction is not used, the fallback in
step 3 (1 s, then refuse with a message) is the shipped behaviour and quickstart says so.

**Alternatives**: virtual files (`CFSTR_FILEDESCRIPTORW` + `CFSTR_FILECONTENTS` with `IStream`s
fed by the download — best UX, needs a new payload variant in gpui-pre); blocking `GetData` on the
UI thread (freezes Divider and Explorer); refusing drags until the download finished before the
pointer leaves the window (fails for anything larger than a few MB).

## R14 — Transfer UI, conflicts, local names

**Decision**:
- Upload preflight: `fs.stat` of the destination names; conflicts → one dialog "N items already
  exist in <folder>" listing them, buttons "Replace" (files only), "Keep both", "Skip", with
  "Apply to all" checked by default. Folders get "Keep both"/"Skip". Replace = `if_match: "*"`;
  Keep both = `keep_both: true` (daemon picks the name atomically); new items = `if_match: null`
  (a race yields `EXISTS` → the same dialog for that item).
- Downloads: local conflicts likewise (Replace files, Keep both, Skip). Local names from the host
  are sanitised for the PC (Windows: `< > : " / \ | ? *` and controls → `_`, reserved device names
  prefixed with `_`, trailing dots/spaces trimmed, empty → `_`); renamed items are listed in the
  completion notification. Local writes: `<name>.divider-part` beside the target (hidden
  attribute on Windows), renamed into place at the end; folders extracted into
  `.<name>.divider-part` and renamed.
- Transfers list: explorer footer, collapsible "Transfers (n)"; row = direction icon, item name,
  "1.2 of 3.4 GB · 12 MB/s", gpui-kit progress bar, cancel icon button (accessible label "Cancel
  upload of <name>"). Finished rows disappear after 60 s; failed rows stay with the reason and a
  "Retry" button until dismissed. Notifications for completed downloads ("Show in folder" via
  `cx.reveal_path`) and for failures.
- Concurrency: one transfer per host at a time per direction, queued in order (two directions in
  parallel), so progress is understandable and the SSH window is not split many ways.
- Reconnect: on `Disconnected`/`HANDOVER` the transfer waits for the host's supervisor to
  reconnect (≤ 30 s), then resumes (R9) — regardless of `lineage`, because files are host state;
  at most 3 automatic resumes per transfer.

**Rationale**: FR-013–FR-019, FR-026–FR-028; VS Code-like conflict choices; one-at-a-time
queues keep SC-005 comparable with `scp`.

## R15 — TUI

**Decision**: prefix + `f` (free in spec 005's key map) opens a picker overlay styled like the
goto picker: input line, up to 20 results (`fs.find` on the active space's project root, else
`fs.info.home`), matched characters bold, footer "indexing…" while `complete` is false. Enter
creates a session (`session.create`) in a new tab of the space with cwd = the root and command:
Unix `sh -c 'exec "${VISUAL:-${EDITOR:-vi}}" "$1"' divider-edit <path>`; Windows
`powershell -NoProfile -Command "& { param($p) if ($env:EDITOR) { & $env:EDITOR $p } elseif
(Get-Command edit -ErrorAction SilentlyContinue) { edit $p } else { notepad $p } }" <path>` (by
`fs.info.platform`). Hint bar adds `^B f file`. A host without `files` → the picker shows "This
host runs an older Divider without file features".

**Rationale**: conservative (brief): one key, no tree, reuses quick open and sessions; editors
run where the files are (ADR-001).

## R16 — CLI

**Decision**: `divider files ls|get|put` in `crates/divider-cli/src/files.rs` on top of the
client library (contracts/cli.md). `get`/`put` share the desktop's transfer code (client
library), so the VPS e2e tests exercise resume, archives, conflicts and handover. Not in
`divider --skill` (agents use the filesystem; `run --on` covers remote work).

## R17 — Long-lived daemon resources and handover (spec 009)

| Resource | Lives | At handover (Unix) | Windows / no handover | Restored by |
|---|---|---|---|---|
| OS watches (`notify`) | per daemon, ref-counted by connection watch sets | dropped at the freeze (inotify/kqueue fds are close-on-exec; threads end at `exec`) | old instance keeps its own until its connections end | clients re-send `fs.watch` after reconnect and re-read watched paths (treated as `rescan`) |
| Path indexes | memory, ≤ 4 | dropped | — | next `fs.find` rebuilds (`complete: false` meanwhile) |
| Searches (`fs.search` streams) | per connection | cancelled with the connection | same | desktop re-runs the active search once after reconnect |
| `fs.read` streams | per connection | cancelled | same | client resumes with `offset` + `if_match` |
| `fs.write` streams | per connection | cancelled; resumable part stays in `~/.divider/upload/` | same | client reopens with the same `upload_id` |
| Upload parts | disk, ≤ 24 h | untouched | untouched | swept by any daemon |
| Drag temp folders | PC disk | — | — | desktop sweep |

Files are host state, so the 009 `instances` relay and 011 host links do not forward `fs.*`
methods or kinds: the desktop and CLI talk to the daemon of the host they show; on Windows the
client's own (newest) daemon serves files while an older instance keeps only its sessions. 015
adds nothing to the handover state or `--check-handover`.

## R18 — Native Windows hosts

Summarised from R2–R9 (one module per concern in `divider-core::fs`): drive-letter and UNC paths,
case-insensitive/preserving names and identity-based "same file" checks, Windows name rules,
etag identity from `GetFileInformationByHandle`, `ReplaceFileW` commits, `MoveFileExW` without
replace for create, `FlushFileBuffers`, sharing violations → `BUSY`, `ReadDirectoryChangesW`
through `notify` with buffer overflow → rescan, no mode bits (`mode` absent; uploads ignore
`params.mode`), hidden/system attributes not treated as ignored, junctions and symlinks reported
as `symlink`, free space via `GetDiskFreeSpaceExW`, long paths via std. `windows-sys` gains
`Win32_Storage_FileSystem` in `divider-core`.

## R19 — Dependencies and licences

| Crate | Where | Status | Licence | Why |
|---|---|---|---|---|
| `ignore` 0.4 | core | in lock (0.4.35) | MIT/Unlicense | gitignore-aware walking (listing, index, search) |
| `notify` 8 | core | in lock (8.2.2) | CC0/MIT/Apache-2.0 | inotify / FSEvents / RDCW |
| `grep-searcher`, `grep-regex`, `grep-matcher` 0.1 | core | new | MIT/Unlicense | streamed search with binary detection |
| `nucleo-matcher` 0.3 | core | new | MPL-2.0 | fuzzy path matching (Helix) |
| `tar` 0.4 | core, client | in lock (0.4.46) | MIT/Apache-2.0 | folder archives |
| `windows-sys` features | core | existing crate | MIT/Apache-2.0 | file identity, ReplaceFileW, free space |
| `windows` feature `Win32_System_Com_Marshal` (the other drag-out features were already enabled) | vendored gpui-pre-windows | existing crate | MIT/Apache-2.0 | `IMarshal` forwarding in the drag source |

MPL-2.0 is file-level copyleft: using `nucleo-matcher` unmodified as a dependency is compatible
with distributing Divider under Apache-2.0 (its source stays available from crates.io). T001
outcome: the repository has no `deny.toml` and `cargo-deny` is not installed, so there is no
licence gate to extend; MPL-2.0 is accepted on the reasoning above. The server binary grows by
the search and matcher crates [INFERENCE: ~1 MB; measured in T040, deferred to the 016 gate].

**Measured (T040, 2026-12-05)**: the musl `divider` grew from 11.4 to 20.4 MB on aarch64 (+79 %)
and from 13.2 to 22.2 MB on x86_64 (+69 %) between the 013 release (`0.0.1-preview.166`) and
`0.0.1-preview.207` (aarch64 `.text` 8.7 → 13.7 MB, unwind tables 1.3 → 4.4 MB). That span holds
014, 015 and 016 together, so the ~1 MB for the 015 crates is not isolated. Other hosts: macOS
12.5 → 25.7 MB (aarch64) and 13.7 → 26.9 MB (x86_64; CoreServices bindings since 015), Windows
14.9 → 25.6 MB (x64) and 12.5 → 20.9 MB (arm64).

## R20 — Budgets

- Index ≈ 60 B per file (arena + offset) → ≤ 18 MB at the 300,000 cap; 4 indexes worst case
  72 MB, typical one index of 10–100k files ≤ 6 MB (SC-010).
- Listing: ≤ 5,000 entries × ~150 B JSON ≤ 750 KB per page (< 1 MiB frame).
- Watches: inotify ≈ 1 KB kernel memory each; 4,096 cap.
- Search: per stream bounded by the 1 MiB credit window plus one file's matches.
- Transfers: memory bounded by the stream windows (≤ 1 MiB each side) and 64 KiB chunks; hashing
  runs inline on the receive path.

**Measured at the 016 gate (T041, 2026-12-05, VPS aarch64, 16 cores)**. In-process daemon over its
local socket unless noted; debug test build unless noted (the tests assert timing budgets only in
release builds; "release" below is a release test build without LTO):

- **SC-001/003/004**, 100,000 files (100 folders × 1,000, one in 100 with 100 `needle` lines, an
  ignored folder of 1,000 more), release / debug: `fs.list` of 1,000 entries 19 / 72 ms (budget
  100 ms); quick open first results 16 / 31 ms cold (≤ 2 s), complete walk 196 / 623 ms, warm query
  9.4 / 76 ms (≤ 100 ms); first search result 14 / 26 ms (≤ 1 s); a cancelled search frees its slot
  9 / 28 ms later (≤ 200 ms). Ignored files were never indexed or returned. **Met.**
- **SC-006**: 50 transfers of 16 MiB (uploads and downloads in turn), each cut at a random point
  (5–95 %), all resumed by themselves and ended byte-identical; at most 134,276 bytes crossed the
  link twice, protocol overhead included (budget 2 MiB). **Met.**
- **SC-007**: 100 writes of 2 MiB over four names, 80 with faults (cancel or connection cut half
  way, checksum error, full disk through the injected free space; every other one a resumable
  upload): 513 reads of the final names by a polling reader, none partial or mixed; every name
  held its last saved content; no temp file left. **Met.** (No real `ENOSPC` mid-write: the
  injected free space refuses at open; no tmpfs was mounted for the test.)
- **SC-010**: explorer (two listings and a watch), quick open, an unread search and a 64 MiB upload
  at once: +19.1 MiB RSS for daemon and client together (budget 60 MB). After closing them, the
  idle drop run 15 minutes later (injected clock) and tokio's 10 s blocking-thread keep-alive:
  +13.4 MiB, +9.2 MiB after `malloc_trim` (glibc keeps freed pages; the release hosts are musl).
  The test asserts < 15 MiB after the trim. **Met** on that reading.
- **SC-005**, through the local sshd against `scp -O` (the test sshd has no sftp subsystem), 512
  MiB release / 256 MiB debug instead of 1 GiB (the disk had < 2.2 GB free; `DIVIDER_BIG_MIB` sets
  the size): upload 72 / 74 MB/s vs scp 287 / 224 MB/s (**25 %** / 33 %), download 132 / 125 MB/s
  vs scp 287 / 251 MB/s (**46 %** / 50 %); keystroke echo median 1.67 ms quiet, 1.60 ms during the
  upload, 1.17 ms during the download (≤ 2×, met). The 80 % throughput budget was not met then.
  Announcing 1 MiB windows instead of 256 KiB (`DEFAULT_WINDOW`, tried and reverted) left the
  upload unchanged and raised the download to 56 %. The guessed cause (a per-chunk wait on the
  client link → ssh stdin → host proxy path) was wrong: see implementation decision 14 (T044).
  **After T044**, 1 GiB, release test build, same sshd: upload 241 / 241 MB/s vs scp 300 / 299
  MB/s (**80 %** / **81 %**), download 267 / 261 MB/s vs scp 299 / 296 MB/s (**89 %** / **88 %**);
  echo median 1.50 / 1.59 ms quiet, 1.63 / 1.64 ms uploading, 2.45 / 2.37 ms downloading. With
  both ends' files on tmpfs (`DIVIDER_BIG_DIR=/dev/shm`, the link without the disk): upload 264 /
  260 MB/s vs scp 297 / 297 MB/s (89 % / 88 %), download 305 / 303 MB/s vs scp 300 / 296 MB/s
  (101 % / 102 %), echo 1.57–1.62 ms quiet, ≤ 1.61 ms uploading, ≤ 2.12 ms downloading. **Met.**

## Decisions

(Owner reachable only through the integrator; taken from round 9, research-m2 and conservative
defaults.)

1. Capability `files`; RPCs for bounded operations, stream kinds `fs.read`, `fs.write`,
   `fs.search` for unbounded ones; `fs.changed` notifications (R1).
2. Absolute host paths or `~`; names, not paths, for create/rename; `.`/`..` refused (R2). (The
   "no client-side path composition" part is superseded by implementation decision 9.)
3. `ignored` = all entries minus git-filtered entries at depth 1; `.git` ignored; hidden files are
   not ignored (R3).
4. Etag with stat + SHA-256 prefix, git's racy rule; equal content matches (R4).
5. Atomic save through a no-follow exclusive temp, fsync, `rename`/`ReplaceFileW`, mode kept,
   symlinks followed, hard links rewritten in place; no-replace renames for creates (R5).
6. `notify` without a debouncer crate; "path changed" notifications; rescan on overflow; 4,096
   watch cap (R6).
7. Daemon path index per root with `nucleo-matcher`; 300,000-file cap, 10 s background refresh,
   4 indexes, 10 min idle drop; client polls while indexing (R7).
8. Search as a stream of JSON lines with caps 10,000 / 100 per file / 500 bytes (R8).
9. Uploads resumable through deterministic `upload_id`s and `~/.divider/upload/` parts (same
   device only), 24 h sweep; downloads resumable with `offset` + `if_match`; folders as tar,
   never replaced or merged, links skipped on extraction; 64 MiB free-space reserve (R9).
10. Error codes 70–79 and `RpcError.data`; JSON error objects in fs stream close messages (R10).
11. One reused read-only file card; Ctrl+P outside terminals + Ctrl+Shift+P everywhere,
    Ctrl+Shift+F, Ctrl+Shift+E (R11). (The explorer is a plain card, not a Left dock panel:
    implementation decision 8.)
12. Explorer root follows the focused session's project; "Open folder…" pins (Clarifications).
13. Permanent delete with confirmation; home and filesystem roots protected (Clarifications).
14. Drag-out: download to `%TEMP%\Divider\drag` from drag start, `SHDoDragDrop` posted outside
    GPUI's dispatch, async extraction when Explorer offers it, else 1 s and refuse; 256 MiB per
    drag; spike first (R13).
15. One transfer per host and direction at a time; up to 3 automatic resumes (R14).
16. TUI: `^B f` picker → `$EDITOR` in a new tab; CLI `divider files ls|get|put`, not in the
    agent manual (R15, R16).
17. No relay of file operations through other instances or host links; nothing added to the
    handover state (R17).
18. Single selection in the explorer; no copy/duplicate, no trash, no multi-root, no persisted
    expansion state, no polling fallback for filesystems without notifications (Ponytail; edge
    cases document the gaps).
19. ADR-026 records the lasting parts: capability and kinds, error codes, etag rule, ignored rule,
    resume identity, drag-out patch.

## Decisions taken during implementation

Re-check of the plan against the merged specs 009–014 (2026-12-04, before any code):

1. **`RpcError.data` already exists** (spec 010 added it with the same serde rules). T002 reuses it;
   015 changes nothing in `RpcError`.
2. **Stream openers have no connection identity** (009 `Opener = Fn(Value, StreamIo)`). The
   per-connection search limit (2) needs one: `streams::Table` takes the connection id and
   `StreamIo::conn()` returns it. Openers keep their signature.
3. **012's `upload.rs` and `paste.put` are merged.** `paste.put` commits with a plain `rename`
   onto a content-addressed name (timestamp + SHA prefix); keeping its wire behaviour means keeping
   that replace semantics (a same-second re-paste of identical bytes replaces identical bytes),
   not switching it to "create only" as streams.md "Relation to paste.put" said. It runs on the
   extended core with `Commit::Replace` and no resume.
4. **Clients must ask for `files`**: the daemon intersects the client's hello capabilities with its
   own (`conn.caps`); the `fs.*` methods (and therefore `fs.watch` and the `fs.changed`
   notifications it produces) are gated on the negotiated set, so the client adds `files` to its
   hello list. The stream kinds `fs.read`, `fs.write`, `fs.search` are **not** gated per
   connection: 009 registers kinds daemon-wide and its opener has no access to the negotiated set.
   That is harmless — the capability is a compatibility signal, not an authorisation boundary
   (every connection is the same user over SSH), and `divider-client` never opens them without
   `files` (`FILES_UNSUPPORTED` locally).
5. **Relay and host links**: the daemon forwards only the session-scoped methods in `FORWARDED`
   (`server.rs`); `fs.*` are not in it, so 009 instances and 011 host links never forward them by
   construction. T037 pins this with tests.
6. **Upload folder**: `~/.divider/upload/` = `Paths::root/upload`, created and checked with 012's
   `paste::store::ensure_dir` (0700, owned, no symlink). The 24 h sweep runs in the daemon's
   existing housekeeping loop (start, after `--resume`, hourly).
7. **Process rule (owner, 2026-12-04)**: no release and no long ignored runs for this spec; they
   move to the 016 gate. T028 (owner drag-out artifact), T029–T030 (spike result), T040 (musl
   binary sizes), T041 (long ignored tests) and T043 (artifacts) are deferred to that gate; the
   drag-out code ships compile- and clippy-verified only, its behaviour on Windows is an owner check.
8. **The explorer is a plain card next to the sidebar**, not a gpui-kit `DockArea` Left panel:
   the workspace's dock holds the panes and file cards with its own layout persistence and pane
   focus rules, which the explorer must not take part in (it is toggled with Ctrl+Shift+E, keeps
   its own width in `explorer.width`, and is never closed or moved like a pane). The look
   (sidebar glass surface, card radius) is the same as planned.
9. **The client composes child paths with the host's separator** (`divider_client::join_remote`:
   `\` on Windows hosts, `/` elsewhere and under `~`; desktop and CLI infer a Windows host from a
   `\` in the folder path the daemon returned), for upload targets, the desktop's pre-upload
   conflict check and messages. The daemon still validates every path (absolute or `~`, no
   `.`/`..`), and create/rename still take a folder + name, so a wrong separator can only be
   refused, not escape. Asking the daemon to join would cost a round trip per entry.
10. **`paste.put` keeps its replace commit** (decision 3 above): streams.md "Relation to
    `paste.put`" is corrected accordingly.
11. **Drag-out patch details** (contracts/drag-out-windows.md, vendor/README.md patch 3):
    windows-rs has no COM aggregation, so the data object implements `IMarshal` by forwarding to
    a free-threaded marshaler created with it as the outer unknown. A refused synchronous drop is
    reported through a `.late` marker written by the patch (a window message cannot reach the
    application through GPUI); the desktop polls for it, cancels the copy and shows the "Download
    to…" notice. An async `GetData` that still arrives on the UI thread pumps messages while it
    waits. The window's own drop target uses the known paths instead of `GetData`. A drag ending
    elsewhere inside the window cannot be told apart from a finished platform drag, so only a
    drop on a tree row cancels its copy; other copies finish and are swept after 24 h.
12. **TUI hint bar priority**: spec 005 requires the hint bar to keep quit and the keys hint. The
    keys hint (`^B ?`) is now pinned like the way out (also while a note is shown); the other
    hints are dropped from the right when the bar is too narrow, so `^B f file` never pushes
    `^B ? keys` off (it pushed it off at 120 columns before).
13. **016 release gate (2026-12-05; owner away, conservative choices)**: T040, T041 and T043 ran
    after 016 merged. T041's 1 GiB transfers ran at 512 MiB (release test build) and 256 MiB
    (debug), set by `DIVIDER_BIG_MIB`, because the VPS disk had < 2.2 GB free; SC-010's "back to
    its previous level" is read after the injected idle drop and `malloc_trim` (glibc test
    process; musl hosts return freed pages), with 15 MiB tolerance. The full-suite failures on a
    nearly full disk were the 64 MiB free-space reserve reading `statvfs`, which reports 0
    available to non-root users: tests now inject the free space (`set_free_space` in process,
    `DIVIDER_TEST_FREE_SPACE` for sshd daemons, read only in `testkit` builds). T043's artifacts
    are the `0.0.1-preview.207` release (`artifacts/001` desktop, `artifacts/002` hosts), not a
    separate `artifacts/015`. SC-005's throughput budget is not met (R20); T044 tracks it. The
    release's macOS hosts first failed to link: `notify`'s FSEvents backend needs CoreServices, so
    `scripts/macos-sdk-stubs.sh` now writes that stub too.
14. **T044, transfer throughput (2026-12-05)**. Measured with timestamps around each phase
    (128 MiB, `big_transfers_keep_up_with_scp`, `perf` is not installed on the VPS). Before: upload
    = client pre-hash 517 ms + sending 962 ms (864 ms of it waiting for credit) + commit 383 ms,
    against scp's ~700 ms; download = receiving 612 ms + final fsync 342 ms. Causes and fixes:
    - **SHA-256 in software.** `sha2` 0.10 uses the ARMv8 SHA instructions only with its `asm`
      feature, so on aarch64 every hash ran at ~250 MB/s: the client's pre-hash (`WriteParams.sha256`
      goes before the first byte) and the daemon's hash of each received chunk, which ran inline on
      the runtime and held back credit. Now `sha2` 0.11 (already in the lock file through
      `rust-i18n`), which detects the instructions at run time: 1.6 GB/s on the VPS's Neoverse-N1
      (x86 used SHA-NI before and still does). Hashing loops read 256 KiB at a time instead of
      `io::copy`'s 8 KiB (0.11 dropped `io::Write` for hashers).
    - **The whole file was flushed at the end.** Linux keeps a large write in dirty pages until the
      commit's fsync, so the fsync wrote it all after the transfer (≈ 3 s per GiB on this volume).
      The daemon's upload and the client's download now start writeback every 8 MiB
      (`sync_file_range(SYNC_FILE_RANGE_WRITE)`, no waiting; Linux only, as other systems write
      dirty pages back on their own), so the final fsync waits for the tail: 383 → 65 ms and
      342 → 49 ms at 128 MiB. Durability is unchanged (the fsync before rename stays).
    - **Credit window.** `DEFAULT_WINDOW` 256 KiB → 1 MiB (009's maximum; old peers accept it):
      with the hashing fixed, the sender still spent ~85 % of the send loop waiting for credit at
      256 KiB. A 4 MiB experiment (outside the contract) was much slower on upload and was not
      pursued. Echo stays within budget (R20): a full window of Bulk bytes in the OS buffers adds
      under 1 ms during a download.
    - **Daemon writes off the runtime.** `fs.write` hands chunks to one blocking thread (bounded
      channel of 16) that writes and hashes, so receiving, granting credit and terminal traffic do
      not wait for the disk. The thread holds the `upload_id` until it has dropped the part, so a
      resume after a disconnect never races the last writes.
    - **Pre-hash overlap.** The client reads the next 1 MiB while a second thread hashes (0.94 →
      0.68 s per GiB).
    **Ceilings on this VPS**: the pre-hash is sequential and before the first byte by contract (≈
    0.68 s per GiB, ~20 % of scp's time at 300 MB/s); removing it needs a protocol change (the
    digest after the data). The volume writes ~265 MB/s with fsync (`dd conv=fdatasync`), below
    the loopback ssh link (~300 MB/s), while scp's copy is deleted before it reaches the disk, so
    on disk Divider cannot pass ~88 % of scp; `DIVIDER_BIG_DIR=/dev/shm` measures the link alone.
    Numbers in R20.
