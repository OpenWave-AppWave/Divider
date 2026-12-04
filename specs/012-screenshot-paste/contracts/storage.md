# Contract: Paste storage on the host

Implemented in `crates/divider-core/src/paste/store.rs` and `crates/divider-core/src/upload.rs`.

## Paths

| Item | Unix | Windows host |
|---|---|---|
| Root | `$HOME/.divider/paste/` | `%USERPROFILE%\.divider\paste\` |
| Temp | `<root>/.tmp/<lineage>-<n>.part` (`n`: daemon-wide counter, next on collision) | same |
| Session folder | `<root>/<lineage>-<session id>/` | same |
| File | `<folder>/<YYYYMMDDTHHMMSSZ>-<sha8>[-<name>]` | same |
| End marker | `<folder>/.ended` (empty, mtime = end time) | same |

- `lineage`: the daemon's 16-hex lineage (spec 009); `session id`: the owning daemon's id.
- `sha8`: first 8 hex digits of the content's SHA-256; timestamp: UTC at commit.
- `name`: sanitised original name — basename after the last `/` or `\`; bytes outside
  `[A-Za-z0-9._-]` → `_`; runs of `_` collapsed; leading `.` stripped; ≤ 80 bytes (the extension
  kept); empty → omitted.
- Image kinds always end in `.png`, `.jpg`, `.webp` or `.gif`: appended when the sanitised name
  does not already end in it (case-insensitive; `.jpeg` accepted for JPEG).
- Same timestamp and checksum (same content in the same second): the rename replaces the
  identical file; both answers name it.
- WSL hosts are Unix hosts (paths inside the distribution).

## Permissions and safety

- Unix: root, `.tmp` and session folders created with mode 0700; temp files created with
  `O_CREAT|O_EXCL|O_NOFOLLOW` and mode 0600; the rename keeps the mode. Existing folders with wider
  modes are narrowed to 0700 when used.
- Before each upload, `lstat` of root, `.tmp` and the session folder: each must be a directory
  (not a symlink) owned by the daemon's uid; otherwise REFUSED "paste folder is not safe".
- Windows: no permission bits are set (spec 007: `%USERPROFILE%` grants only the user and SYSTEM);
  reparse points at these paths are refused the same way.
- Never inside a repository, worktree or the session's working directory (the root is fixed).
- Logs: `paste: session <id> <size> bytes stored` / `… refused: <reason>`; never contents.

## Retention

Run by every daemon: at start and resume, every 10 minutes, at a session's end (marker), and
before each upload (cap only).

| Rule | Scope |
|---|---|
| File mtime ≥ 24 h → delete | all files under the root except `.tmp` and markers |
| `.part` mtime ≥ 1 h → delete | `.tmp`; at start/resume every `.part` of the own lineage |
| Session ends (program exit seen or session removed, first of both) → create `.ended` if the folder exists | own lineage |
| `.ended` mtime ≥ 1 h → delete the folder | own lineage |
| Own-lineage folder of a session the daemon does not know, without `.ended` → create `.ended` | own lineage |
| Empty folder with mtime ≥ 24 h → delete | other lineages |
| Cap: finished files + uploads in progress ≤ 512 MiB; before accepting `size`, delete finished files oldest (mtime) first until it fits; else refuse | whole root |

Missing files and folders during deletion are ignored (concurrent sweeps). A session that exited
and is later removed keeps its first end time.
