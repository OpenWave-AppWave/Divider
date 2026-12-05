# Data Model: Agent Changes

Rules and rationale: research.md (R-numbers). Wire contracts: contracts/protocol.md; git storage:
contracts/git.md.

## Protocol (`crates/divider-proto/src/changes.rs`)

Serde: `snake_case`, optional fields skipped when absent, unknown fields ignored.

### Scope

Tagged by `kind`:

| Variant | JSON | Used by |
|---|---|---|
| Head | `{"kind": "head"}` | list, diff, restore (source = HEAD) |
| Turn | `{"kind": "turn", "ns": "<lineage>-<sid>", "turn": 12}` | list, diff, restore (source = start checkpoint) |
| Backup | `{"kind": "backup", "backup": "<commit hex>"}` | restore only (undo) |

`ns`: `^[0-9a-f]{16}-[0-9]{1,20}$`; `turn` ≥ 1; `backup`: 40 or 64 hex. Otherwise
`INVALID_PARAMS`.

### HeadInfo

| Field | Type | Rule |
|---|---|---|
| `commit` | `Option<String>` | Full hex; absent when unborn. |
| `branch` | `Option<String>` | Short name; absent when detached or unborn-without-name. |
| `unborn` | bool | No commits yet. |

### ChangeEntry

| Field | Type | Rule |
|---|---|---|
| `path` | String | Repo-relative, `/` separators, UTF-8 (lossy → `lossy: true`). |
| `abs` | String | Absolute host-native path (015 rule: clients never compose host paths). |
| `old_path` | `Option<String>` | Renames/copies: the old repo-relative path. |
| `group` | `"changed" \| "untracked"` | Untracked only in scope `head`. |
| `kind` | `"modified" \| "added" \| "deleted" \| "renamed" \| "copied" \| "typechange" \| "conflicted" \| "submodule"` | From git's raw status letter (`M A D R C T U`) and gitlink mode. Untracked → `added`. |
| `adds`, `dels` | `Option<u32>` | Absent for binary, untracked and skipped entries. |
| `binary` | bool | numstat `-\t-`. |
| `size` | `Option<u64>` | Untracked entries: `lstat` size. |
| `skipped` | bool | Not captured in a checkpoint of this scope (R8). |
| `lossy` | bool | Path bytes not valid UTF-8 (shown with U+FFFD; not openable/restorable). |

### ListResult (`changes.list`)

`{root, head: HeadInfo, scope, entries: [ChangeEntry], total: u32, capped: bool, to: ToSide}`;
`entries` ≤ 5,000, changed before untracked, each by `path`. `ToSide` =
`{kind: "work" | "end" | "next" | "live", at_ms?: u64}` (head: `work`; ended turn: `end`;
running turn: `live`; interrupted: `next` or `live`). Skipped capture: `entries: []` and
`error: String` (the `Divider-Error` reason).

### TurnsResult (`changes.turns`)

`{root, namespaces: [Namespace]}`, namespaces ordered: live sessions by newest turn, then ended by
newest turn.

`Namespace`:

| Field | Type | Rule |
|---|---|---|
| `ns` | String | `<lineage>-<sid>`. |
| `session` | `Option<u64>` | Local id when the session is live in this daemon (own or relayed with a known lineage). |
| `name`, `agent` | String, `Option<String>` | From the newest checkpoint's trailers (live sessions: current name). |
| `ended` | bool | No live session for `ns`. |
| `turns` | `[Turn]` | Newest first. |

`Turn`:

| Field | Type | Rule |
|---|---|---|
| `turn` | u64 | Spec 003 turn number. |
| `state` | `"running" \| "ended" \| "interrupted"` | running = start, no end, session live with this turn open; interrupted = start, no end, otherwise. |
| `start_ms`, `end_ms` | u64, `Option<u64>` | From `Divider-Time`. |
| `files`, `adds`, `dels` | `Option<u32>` | From `Divider-Stats` (ended turns only). |
| `late` | bool | Either edge has `Divider-Late`. |
| `overlap` | `[String]` | Session names from `Divider-Overlap`. |
| `skipped` | u32 | Count of `Divider-Skipped` paths on either edge. |
| `error` | `Option<String>` | `Divider-Error` reason of a skipped capture. |

### DiffHeader (first line of a `changes.diff` stream)

| Field | Type | Rule |
|---|---|---|
| `path`, `old_path` | String, `Option<String>` | As in ChangeEntry. |
| `old`, `new`, `current` | `Option<Side>` | `Side {blob, mode}`; `old` = older side, `new` = newer side, `current` = working file now (null = absent). For head/running turn `current == new`. |
| `old_size`, `new_size` | `Option<u64>` | |
| `binary`, `too_large`, `skipped`, `submodule` | bool | `too_large`: patch > 4 MiB (no bytes follow). |
| `hunks` | `[Hunk]` | `Hunk {old_start, old_lines, new_start, new_lines, header}`; `header` = the exact `@@ … @@` line. |
| `restore` | `Restorable` | `{file: bool, hunks: bool, reason?: String}` — reasons as `NOT_RESTORABLE` words (R10, contracts/protocol.md). |
| `patch_len` | u64 | Bytes that follow the header line. |

### RestoreParams / RestoreResult (`changes.restore`)

Params: `{root, scope, path, expect: Option<String> /* blob or null = absent */, hunk?: u32,
hunk_header?: String}` (`hunk` and `hunk_header` together; not with `backup`).
Result: `{path, abs, deleted: bool, current: Option<String>, backup: String}`.

### Watch

`changes.watch {root}` → `{root}`; `changes.unwatch {root}` → `{}`; notification
`changes.changed {root, list: bool, turns: bool}`.

### Constants

`CAPABILITY = "changes"`, `DIFF_KIND = "changes.diff"`, `MAX_ENTRIES = 5000`,
`MAX_PATCH = 4 << 20`, `MAX_CAPTURE_FILE = 16 << 20`, `MAX_NEW_FILES = 10_000`,
`MAX_SKIPPED = 100`, `KEEP_TURNS = 200`, `KEEP_DAYS = 7`, `HOOK_WAIT = 2 s`. Codes 110–117
(`code::CHANGES_*`, research R14).

## Daemon (`crates/divider-core/src/changes/`)

### ChangesService (in `Server`)

| Field | Type | Rule |
|---|---|---|
| `git` | `OnceCell<Result<GitBin, String>>` | Path + version, checked on first use (R2). |
| `trees` | `Mutex<HashMap<PathBuf, Arc<Tree>>>` | Keyed by canonical working-tree root; created on first use. |
| `tracks` | `Mutex<HashMap<u64 /* session id */, TurnTrack>>` | Own sessions with a working tree. |
| `git_slots` | `Semaphore(4)` | Diff/list git processes. |
| `diffs` | `Semaphore(4)` | Diff buffers (≤ 4 MiB each). |
| `state_dir` | PathBuf | `~/.divider/state/changes/` (0700); holds `no-hooks/` (empty, 0500) used as `core.hooksPath`. |
| `lineage` | String | 009 lineage of this daemon. |

### Tree (one working tree)

| Field | Type | Rule |
|---|---|---|
| `root`, `git_dir`, `common_dir` | PathBuf | From `rev-parse` (R13). |
| `id` | String | 16 hex of SHA-256(root) — scratch folder name and backup ref component. |
| `job` | `tokio::Mutex<()>` | One capture or restore at a time (R2). |
| `queue` | `Mutex<Vec<CaptureReq>>` | Pending edges; coalesced (R4). |
| `last_tree` | `Mutex<HashMap<String /* ns */, String /* tree id */>>` | Equal-content reuse. |
| `live` | `Mutex<Option<(Instant, String)>>` | Last live tree (reused ≤ 2 s). |
| `working` | `Mutex<HashMap<u64, Instant>>` | Sessions in a turn here (overlap, poll gate). |
| `overlap` | `Mutex<HashMap<String /* ns */, BTreeSet<(String, String)>>>` | Overlapping (ns, name) per open turn. |
| `watch` | `Mutex<Option<TreeWatch>>` | Present while watched. |
| `list_cache` | `Mutex<LruCache<(String, String), Arc<Vec<ChangeEntry>>>>` | Turn file lists by commit pair (64). |
| `last_sweep` | `Mutex<Option<Instant>>` | R11. |

### CaptureReq

`{ns, session, name, agent, turn, edge: Start | End, late: bool, at_ms, done:
Option<oneshot::Sender<()>> /* hook wait */}`.

### TurnTrack (per own session)

| Field | Type | Rule |
|---|---|---|
| `tree` | `Arc<Tree>` | The session project's working tree. |
| `turn` | u64 | Last seen 003 counter. |
| `open` | bool | Start recorded (or queued) without end. |
| `state` | `SessionState` | Last underlying state. |

Transitions (R6): counter N→N+1 → `[End(N) if open], Start(N+1)`; state working/blocked →
idle/done/error/unknown, exit, removal → `End(N)` if open. Rebuilt after handover/restart from
the restored status + refs (R18).

### TreeWatch

| Field | Type | Rule |
|---|---|---|
| `conns` | `HashSet<ConnId>` | Watching connections; empty → dropped. |
| `hub` | `WatchSubscription` | 015 `WatchHub::subscribe_internal` handle (root, git dir, branch ref folder, ≤ 256 entry folders). |
| `fingerprint` | `Option<[u8; 32]>` | Of the last list outputs (R3). |
| `turns_mark` | u64 | Count of checkpoints written here (changes → `turns: true`). |
| `interval` | Duration | `max(2 s, 10 × last list time)` while a session of the tree is in a turn, else `max(10 s, 10 × …)`; ≤ 60 s (R9). |
| `last_sent` | `HashMap<ConnId, Instant>` | ≤ 1 notification per second. |

### On disk

| Path | Content |
|---|---|
| `~/.divider/state/changes/<id>/index` | Scratch index (git index format). |
| `~/.divider/state/changes/<id>/meta.json` | `{root, common_dir, created_ms, last_used_ms}`. |
| `<common_dir>/refs/divider/checkpoints/<ns>/<turn>/{start,end}` | Checkpoint refs (contracts/git.md). |
| `<common_dir>/refs/divider/reverts/<id>/<ms>` | Revert backups. |

## Client (`crates/divider-client/src/changes.rs`)

`FileDiff {header: DiffHeader, patch: String /* UTF-8 lossy for display */}`; `ChangesWatcher`
re-subscription list per `Client` (roots), re-sent after reconnect followed by one synthetic
`changes.changed {list: true, turns: true}` per root. Contract: contracts/client-api.md.

## Desktop (`crates/divider-desktop/src/changes/`)

### ChangesModel (`Entity`, one per explorer card)

| Field | Type | Rule |
|---|---|---|
| `host` | String | Explorer host. |
| `root` | `Option<String>` | Normalised working-tree root of the explorer root; `None` + `reason` when not a repository / git missing / unsupported. |
| `head` | `Option<HeadInfo>` | Header line. |
| `since_head` | `ListResult` | Changed/Untracked rows. |
| `turns` | `Vec<Namespace>` | Timeline. |
| `turn_files` | `HashMap<(String, u64), ListResult>` | Loaded on expand. |
| `expanded` | `HashSet<RowKey>` | Group/session/turn rows; focused session + its newest turn expanded by default. |
| `selected` | `Option<RowKey>` | Re-applied after `set_items`. |
| `connected` | bool | False → kept, marked disconnected. |
| `seq` | u64 | Drops out-of-order answers. |

`RowKey = Group(Changed|Untracked|Turns) | File(scope, path) | Session(ns) | Turn(ns, turn)`.

### DiffCard (`Entity`, dock panel)

| Field | Type | Rule |
|---|---|---|
| `host`, `root`, `scope`, `path`, `old_path` | | Identity; reuse replaces them. |
| `state` | `Entity<DiffState>` | gpui-kit; `set_files([DiffFile])`, `set_mode`. |
| `header` | `Option<DiffHeader>` | Restore preconditions and hunk markers. |
| `view` | `Diff \| Binary{old_size,new_size} \| TooLarge \| NotCaptured \| NoLongerChanged \| Error(String)` | Body choice. |
| `connected` | bool | |
| `pending` | `Option<RestoreAction>` | Confirmation dialog open. |

### Settings (`desktop.json`)

| Field | Type | Default |
|---|---|---|
| `changes.diff_mode` | `"unified" \| "split"` | `"unified"` |

### Keys (`keys.rs`)

`CHANGES = pick("cmd-shift-g", "ctrl-shift-g")` (global); diff card context: `F7` / `Shift+F7`
next / previous change, `Alt+R` revert hunk at the cursor's change (opens the confirmation).
Full table: contracts/desktop.md "Keys".

## TUI (`crates/divider-cli/src/tui/changes.rs`)

`ChangesOverlay {root, head, since_head: Vec<ChangeEntry>, turns: Option<Namespace>, drill:
Option<(u64, Vec<ChangeEntry>)>, selected, loading, error}`; opened by prefix + `D`.

## CLI (`crates/divider-cli/src/changes.rs`)

Args: `root`, `session`, `turn: Option<TurnSel /* N | last */>`, `turns: bool`, `patch: bool`,
`paths: Vec<String>`, `color: Auto|Always|Never`, `json: bool`, `host`. Output shapes:
contracts/cli.md.
