# Data Model: Smart File Tabs

All client-side, in `crates/divider-desktop`. Ids are document entity ids (`u64`); compare tabs use
ids with the top bit set (spec 016).

## Tabs (`editor::model::Tabs`, extended)

| Field | Type | Rule |
|---|---|---|
| `tabs` | `Vec<u64>` | drawn order (kept contiguous by group) |
| `active` | `usize` | index into `tabs` |
| `preview` | `Option<u64>` | spec 016 preview tab |
| `recent` | `Vec<u64>` | most recently active first; same members as `tabs` |
| `pinned` | `Vec<u64>` | explicit pins; subset of `tabs` |

Operations: `open` (adds, touches; a replaced preview leaves `recent`/`pinned`), `focus`, `select(id)`,
`keep(id)` (was `pin`: preview → kept), `toggle_pinned(id)` (also keeps), `close` (removes everywhere),
`cycle` (positional, touches), `recent_order()`, `regroup(key)` (stable by first appearance).

## Switcher (`editor::tabs::Switcher`)

`order: Vec<u64>` (recency at open), `selected: usize`, `opened: Instant` (UI). `new(order, forward)`:
`None` with < 2 entries; selected 1 (forward) or `len-1` (backward). `step(forward)` wraps.
`target()` → id.

## Search hit (`editor::tabs::search`)

Input entries `(name, path)`; output `Vec<Hit { index, score, positions }>` — positions are char
indices into `rel` (= path shown), best first; empty query → all in input (recency) order.

## Labels (`editor::tabs::suffixes`)

Input `(host_label, path)` per tab → `Vec<Option<String>>` distinguishing suffix (`a/x`, host label) or
`None` for unique names.

## Eviction (`editor::tabs::evict`)

Input: `recent` (most recent first), `count` (document tabs), `limit` (0 = off), `closable(id)`
(document, not pinned, not modified, not active). Output: ids to close, least recent first, at most
`count - limit`.

## Group (`editor::tabs::GroupKey`, `group_of`)

`GroupKey::Agent(label) | Repo { host, root, folder: Option<String> } | Other { host }`.
`group_of(host, path, roots)` picks the longest root on the same host containing the path (separator
boundary, `/` or `\`), folder = first segment below it (none for root-level files).
`Group { key, label, colour: u8 (0–3, per repo), ids }` from `groups(...)`; labels drop the repo prefix
when all groups share one repo.

## Tab sets

`SetKey { host, root, branch: Option<String> }` (serde). `TabStash { key, files: Vec<String>, pinned:
Vec<u32>, recent: Vec<u32>, active: u32 }` (serde). `Sets` per card: `current: Option<SetKey>`,
`stashes: Vec<TabStash>` (≤ 8, least recently stashed dropped). `switch(new key, tabs, keep)` stashes
the shown set and returns `SwitchPlan { close: Vec<tab index>, open: Option<TabStash> }`; `previous()`
= the set stashed last ("Back").
Label: branch, else the root's last folder.

## Agent turn (`editor::tabs::AgentTurn`, `newest_turn`)

`{ host, root, ns, turn, session, files }`; `newest_turn(namespaces, session_id)` = namespace with
`session == id`, first (newest) turn with `state == Ended` and `files > 0`. Seen set:
`(host, root, ns, turn)` per window run.

## Path reference (`terminal::links`)

`PathRef { path, line: Option<u32>, col: Option<u32> }` parsed from a terminal token; carried in
`Link.url` as `path:<path>[:line[:col]]`; `file_link` returns `FileLink::Host(path, Option<(line,
col)>)`.

## Persisted card (`windowing::layout::CardRef::Editor`, extended)

```json
{"editor": {"host": "vps", "files": ["/r/a.rs", "/r/b.rs"], "active": 1,
  "pinned": [0], "recent": [1, 0],
  "set": {"host": "vps", "root": "/r", "branch": "main"},
  "sets": [{"key": {"host": "vps", "root": "/r.worktrees/x", "branch": "x"},
            "files": ["/r.worktrees/x/c.rs"], "pinned": [], "recent": [0], "active": 0}]}}
```

New fields default empty and are skipped when empty; indices out of range are dropped at load; a card
with no files but stashes is kept.

## Settings

`desktop.json` → `"editor": {"tab_limit": 12}` (`u8`, 0 = off, clamped to 64; absent = 12).
