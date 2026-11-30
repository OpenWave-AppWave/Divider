# Contract: layout storage and session project (protocol additions)

Protocol version stays **1**; both additions are additive (an older peer ignores the field or
answers `METHOD_NOT_FOUND`).

## `SessionInfo.project`

`project: string` — omitted when empty. The repository root of the session's start directory
(nearest ancestor containing `.git`, directory or file), else the start directory itself; the start
directory is `cwd` or, when none was given, the daemon's `$HOME`. Set at spawn, never changes.

## `layout.get`

| Params | Result |
|---|---|
| `{key: string}` | `{key: string, layout: <any JSON> \| null}` |

`null` when nothing was saved under `key`, or the stored file is unreadable/corrupt (logged).

## `layout.set`

| Params | Result |
|---|---|
| `{key: string, layout: <any JSON>}` | `{}` |

Stores `layout` under `key` in `~/.divider/state/layout-<key>.json` (0600, atomic replace).

## Errors

| Code | When |
|---|---|
| `INVALID_PARAMS` (-32602) | key not `[a-z0-9_-]{1,32}`; serialized layout over 262,144 bytes |
| `INTERNAL` (-32603) | the file cannot be written (message carries the OS error) |

## Client API (`divider-client`)

```rust
impl Client {
    /// The layout saved under `key` on this host (`None` if never saved).
    pub async fn get_layout(&self, key: &str) -> Result<Option<serde_json::Value>, Error>;
    /// Saves `layout` under `key` on this host.
    pub async fn set_layout(&self, key: &str, layout: serde_json::Value) -> Result<(), Error>;
}
```
