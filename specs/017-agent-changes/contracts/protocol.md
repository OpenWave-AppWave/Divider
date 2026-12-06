# Contract: Protocol additions (capability `changes`)

Extends spec 009 `contracts/protocol-v2.md` and `streams.md`, spec 002 `contracts/protocol.md`,
and uses spec 015's path rules and `RpcError.data`. Types: `crates/divider-proto/src/changes.rs`
(data-model.md "Protocol"). Git storage: contracts/git.md.

## Capability

`changes` — methods `changes.*`, notification `changes.changed`, stream kind `changes.diff`.
Announced by every 017 daemon (Linux, macOS, Windows) together with `streams`. A client uses any
of them only when both `changes` and `streams` are negotiated; otherwise `divider-client` fails
with `CHANGES_UNSUPPORTED` (110, client-side) without sending anything. `PROTOCOL_VERSION` is not
bumped (009 versioning rule).

## Roots and paths

- `root` parameter: an absolute host path or `~…` (spec 015 rules; `.`/`..` components, empty, NUL
  → `INVALID_PARAMS` naming the rule) of any folder inside a git working tree. The daemon resolves
  the working tree (`rev-parse --show-toplevel`) and every result carries the normalised `root`.
  Not inside a working tree → `CHANGES_NOT_A_REPOSITORY` (111).
- `path` parameter: repo-relative with `/`, no leading `/`, no `.`/`..`/empty components, no NUL,
  ≤ 4,096 bytes → else `INVALID_PARAMS`.
- Results: `path` repo-relative (`/`), `abs` absolute host-native.

## Methods

Every method may also answer `INVALID_PARAMS` (-32602), `CHANGES_GIT_UNAVAILABLE` (112),
`CHANGES_GIT_FAILED` (113), `CHANGES_GIT_TIMEOUT` (117) and `HANDOVER` (10, 009 rule: retry after
reconnecting).

### `changes.list`

`{root, scope}` → `ListResult`.

- `scope.kind = "head"`: working tree vs HEAD (index ignored) plus untracked non-ignored files
  (research R3). Unborn HEAD → compared with the empty tree, `head.unborn: true`.
- `scope.kind = "turn"`: files changed between the turn's start and end checkpoints; running turn
  → start vs a live tree; interrupted → start vs the namespace's next checkpoint, else a live
  tree (R8). `to.kind` says which. A skipped capture → `entries: []` + `error`.
- `scope.kind = "backup"` → `INVALID_PARAMS`.
- Unknown namespace/turn in this working tree (never existed, expired, or captured in another
  working tree) → `CHANGES_NO_SUCH_TURN` (114).
- At most 5,000 entries (`capped`, `total`).

### `changes.turns`

`{root}` → `TurnsResult`: every checkpoint namespace whose `Divider-Worktree` is `root`, with
its turns (newest first, all retained ones, ≤ 200 per live namespace). Cost: one
`for-each-ref` over `refs/divider/checkpoints/`; no diff is computed.

### `changes.restore`

`{root, scope, path, expect, hunk?, hunk_header?}` → `RestoreResult`.

Order of checks (first failure answers):
1. Scope resolvable in this working tree → else `CHANGES_NO_SUCH_TURN` (a namespace captured in
   another working tree is unknown here, as for `changes.list`).
2. Path restorable: not a submodule (`"submodule"`), not skipped in the source or newer side
   (`"not_captured"`), valid UTF-8 (`"lossy_name"`), not a symlink target on a Windows host
   (`"symlink"`), inside the working tree after resolving its parent folder (`"outside"`).
3. `expect` equals the current working file's blob (null = absent) → else
   `CHANGES_CHANGED_SINCE` (115, `data: {current}`).
4. Hunk only (`hunk` + `hunk_header`; refused with scope `backup` → `INVALID_PARAMS`): the file has
   no disk/git conversion (`"converted"`), the recomputed source→current diff has hunk `hunk` with
   exactly `hunk_header` (else `CHANGES_CHANGED_SINCE`), not binary (`"binary"`).
5. Backup recorded (`refs/divider/reverts/<id>/<ms>`), file written atomically (015 core; a write
   failure → `CHANGES_NOT_RESTORABLE` with the OS reason: `"busy"`, `"permission"`, `"io"`), mode
   set, precondition re-checked just before the rename (→ 115, nothing written).

Never touches the index, HEAD or references other than the backup ref. Undo = the same method
with `scope: {kind: "backup", backup: <result.backup>}`, `expect: <result.current>`.

### `changes.watch`, `changes.unwatch`, notification `changes.changed`

- `changes.watch {root}` → `{root}` (normalised). Adds the working tree to this connection's set
  (≤ 16 per connection → else `INVALID_PARAMS` "too many watched repositories"). Idempotent.
- `changes.unwatch {root}` → `{}`; unknown roots ignored.
- `changes.changed {root, list, turns}` (daemon → client, Control priority): `list` — the
  `head` list's fingerprint changed (or a running turn's files may have: any change while a turn
  is running sets `list` too); `turns` — a checkpoint was written or deleted in this working tree.
  ≤ 1 per second per root and connection; changes within that second are merged.
- The set is per connection and ends with it. Protocol-1 connections and connections without
  `changes` never receive `changes.changed`.

### `status.report` (spec 003, behaviour change, wire unchanged)

When a `status.report {state: "working"}` raises the turn counter of an own session whose project
is a git working tree, its response (`{}`) is sent after the start checkpoint is recorded or 2 s
passed, whichever is first. Other reports answer as before.

## Stream kind `changes.diff`

Opened by the client (009 streams), `params`: `{root, scope, path, old_path?}` (`scope.kind`
`head` or `turn`). Refusals (`StreamClose REFUSED`, message = JSON `{"code": n, "message": "…"}`
as 015's fs kinds): invalid params, unknown turn, not a repository, git unavailable, more than 4
diff streams running on this daemon (`CHANGES_GIT_FAILED` "busy, retry").

Daemon → client data: one UTF-8 JSON line (`DiffHeader`, data-model.md) terminated by `\n`, then
exactly `patch_len` bytes of patch (git unified diff, research R7), then END. `too_large`,
`binary`, `skipped`, `submodule` without hunks → `patch_len: 0`. The client sends no data; it
sends END right after its first credit, or CANCEL to stop. An error after acceptance → `ERROR`
with the same JSON message. Priority: Bulk (009).

`path` not changed in the scope → header with `old: null, new: null` equal sides
(`patch_len: 0`, `hunks: []`), so a card can say "No longer changed".

## Error codes (added)

| Code | Rust constant | `data` | Example message |
|---|---|---|---|
| 110 | `CHANGES_UNSUPPORTED` | — (client side) | "vps runs an older Divider without the changes view" |
| 111 | `CHANGES_NOT_A_REPOSITORY` | — | "/home/kc/notes is not in a git repository" |
| 112 | `CHANGES_GIT_UNAVAILABLE` | `{found}`? | "git 2.20 or newer is needed on vps (found 2.17.1)" |
| 113 | `CHANGES_GIT_FAILED` | `{stderr}` | "git failed: fatal: detected dubious ownership in repository at …" |
| 114 | `CHANGES_NO_SUCH_TURN` | — | "turn 12 of claude-1 is no longer kept" |
| 115 | `CHANGES_CHANGED_SINCE` | `{current}` | "src/main.rs changed since the diff was shown" |
| 116 | `CHANGES_NOT_RESTORABLE` | `{reason}` | "src/vendor is a submodule; Divider does not revert submodules" |
| 117 | `CHANGES_GIT_TIMEOUT` | — | "git took longer than 30 s in /home/kc/big" |

`reason` words: `submodule`, `not_captured`, `lossy_name`, `symlink`, `outside`, `converted`,
`binary`, `busy`, `permission`, `io`.

## Compatibility

- Protocol-1 connections never receive `changes.changed` or codes 110–117 (009 rule); clients
  check `changes` + `streams`; older daemons answer nothing new (the desktop shows "<host> runs
  an older Divider without the changes view").
- The 009 instances relay and 011 host links do not forward `changes.*` or `changes.diff`: git
  repositories belong to the host; the client's own daemon serves them, including turns captured
  by other 017 daemons of the host (refs live in the repository).
- Handover (009): nothing is added to the handover state. Calls pending at the freeze are
  answered `HANDOVER` except a restore already writing and a hook acknowledgement already
  waiting, which complete first (≤ 2 s); streams and watches end with the connection (research
  R18).

## Logging

Each operation logs method, root, scope (namespace/turn), path for restores, entry counts, git
duration and outcome; never file contents, patch text or git's stdout. git's stderr is logged
truncated to 1 KiB.
