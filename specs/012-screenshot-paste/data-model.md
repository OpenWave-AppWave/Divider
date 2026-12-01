# Data Model: Screenshot Paste

## Protocol (`crates/divider-proto/src/rpc.rs`, capability `paste`)

### PasteParams (StreamOpen params of kind `paste.put`)

| Field | Type | Rule |
|---|---|---|
| `session` | string | Id (decimal) or name, as every session param (spec 002). |
| `mime` | string | `image/png`, `image/jpeg`, `image/webp`, `image/gif`, or `application/octet-stream`. |
| `size` | u64 | 1 ..= 20,971,520 for images; 1 ..= 104,857,600 otherwise. |
| `sha256` | string | 64 lowercase hex digits of the whole content. |
| `name` | string? | Original file name (≤ 255 bytes); sanitised by the daemon (R4). Absent for clipboard images. |

### PasteResult (the one StreamData the daemon sends before END)

| Field | Type | Rule |
|---|---|---|
| `path` | string | Absolute path on the host (Unix or Windows form). |
| `text` | string | What to paste for this session (contracts/paste-text.md). |

### SessionPasteParams / SessionPasteResult (`session.paste`)

| Field | Type | Rule |
|---|---|---|
| `session` | string | Id or name. |
| `text` | string | 1 ..= 65,536 bytes. |
| → `session` | u64 | Resolved id. |
| → `bracketed` | bool | Whether the program had bracketed paste on. |

### SessionInfo (added field)

| Field | Type | Rule |
|---|---|---|
| `last_input_ms` | u64 | Unix ms of the owner's last input (attached Input frames that are not only terminal replies; `session.paste`); 0 = never. Serde default 0 (older daemons). Moves with a handover inside `SessionState.info`. |

### Constants

`CAP_PASTE = "paste"`, `STREAM_PASTE_PUT = "paste.put"`, `PASTE_IMAGE_MAX = 20 MiB`,
`PASTE_FILE_MAX = 100 MiB`, `PASTE_TEXT_MAX = 64 KiB`, client-side error code
`PASTE_UNSUPPORTED = 40`.

## Daemon (`crates/divider-core`)

### Paste store (`paste/store.rs`)

| Field | Type | Rule |
|---|---|---|
| `root` | PathBuf | `paths::home_dir()/.divider/paste`. |
| `lineage` | String | The daemon's lineage (spec 009). |
| `reserved` | Mutex<u64> | Bytes of uploads in progress, counted against the cap. |
| `clock` | fn() -> SystemTime | Injected for tests. |

Operations: `session_dir(id)`, `begin(params) -> Upload` (cap check + eviction + reservation),
`sweep(now, live_ids)`, `mark_ended(id)`, `purge_own_temps()`.

### Upload (`upload.rs`, shared with spec 015)

| Field | Type | Rule |
|---|---|---|
| `temp` | PathBuf | `paste/.tmp/<lineage>-<n>.part` (`n` from a daemon-wide counter; the next `n` on collision), created `O_EXCL|O_NOFOLLOW`, 0600. |
| `expected_size`, `received` | u64 | Data beyond `expected_size` → error. |
| `hasher` | sha2::Sha256 | Over every byte received. |
| `expected_sha` | [u8; 32] | From params. |
| `magic` | Option<ImageKind> | Checked once ≥ 12 bytes (or all bytes) arrived. |

States: `Receiving` → (`END`, size and sha match) `Committed(final path)` | `Failed(reason)`
(temp removed) | `Cancelled` (temp removed). Drop removes the temp file unless committed.

### Paste folder layout (host disk)

```text
~/.divider/paste/                       0700
├── .tmp/                               0700
│   └── <lineage>-<n>.part              0600   (in progress)
└── <lineage>-<session id>/             0700
    ├── 20261201T101502Z-ab12cd34.png   0600
    ├── 20261201T101733Z-9f00e1c2-report.pdf
    └── .ended                          (empty; mtime = session end)
```

Deletion rules (R5): file mtime ≥ 24 h → delete; `.ended` mtime ≥ 1 h → delete folder (own lineage
only); own-lineage folder of an unknown session without `.ended` → create it; `.part` ≥ 1 h →
delete; other-lineage empty folder ≥ 24 h → delete; cap 512 MiB, oldest finished files first.

### Session (added state, `session.rs`)

| Field | Type | Rule |
|---|---|---|
| `info.last_input_ms` | u64 | Updated by the owner thread on owner input and `Cmd::Paste`. |

`Cmd::Paste { text, reply }` — written through the owner's input queue in arrival order relative to
`Cmd::Send` (never inside a send's paste-Enter gap); replies `{bracketed}` or `EXITED`.

### Relay (added state, `relay.rs`)

| Field | Type | Rule |
|---|---|---|
| `streams` | local stream id ↔ far stream id | Piped `paste.put` streams; removed on close/abort. |

## Client (`crates/divider-client`)

```rust
pub struct PasteUpload<'a> { pub session: &'a str, pub mime: &'a str, pub name: Option<&'a str>, pub bytes: &'a [u8] }
pub struct Pasted { pub path: String, pub text: String }
```

Rules in contracts/client-api.md.

## Desktop (`crates/divider-desktop`)

### Settings (`settings.rs`, `desktop.json`)

| Field | Type | Rule |
|---|---|---|
| `image_paste_keys` | bool | Default `true`; Ctrl+V / Alt+V take over image or file clipboards. |

### ClipboardContent (`terminal/paste.rs`, pure)

`Text(String)` | `Files(Vec<PathBuf>)` | `Image { format, bytes }` | `Nothing` — classification
rule in research R11.

### PasteJob (per pane, FIFO)

| Field | Type | Rule |
|---|---|---|
| `items` | Vec<PasteItem> | Each `{label, mime, name?, bytes}`; a file's bytes are read when its item starts. |
| `done` | usize | Items pasted so far. |
| `sent`, `total` | u64 | Bytes of the current item, for progress. |
| `started` | Instant | Progress shows after 300 ms. |
| `cancel` | handle | Button or Esc while shown. |

States: `Queued` → `Uploading(i)` → `Pasting(i)` → … → `Done` | `Failed(reason, done)` |
`Cancelled`. Reconnect restarts happen inside the client library (contracts/client-api.md), not
in the job.

## CLI (`crates/divider-cli/src/paste.rs`)

`PasteSource`: `Files(Vec<PathBuf>)` (arguments, or clipboard file list) | `ClipboardImage(png bytes)`.
Target resolution: `--to` → that session; else max `last_input_ms > 0` among running sessions of
`session.list`.

## TUI (`crates/divider-cli/src/tui/`)

`PasteHint { text: String, until: Instant }` in the app state; shown in the hint bar for 10 s.
