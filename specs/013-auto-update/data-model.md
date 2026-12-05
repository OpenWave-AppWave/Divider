# Data Model: Automatic Updates

Types: `crates/divider-proto` (`version.rs`, `rpc.rs` additions), `crates/divider-client/src/update/`
(feed, verification, download, host install), `crates/divider-core/src/prune.rs` (host cleanup),
`crates/divider-desktop/src/updater.rs` (desktop state, apply, restart), `crates/divider-launcher`
(launcher state machine). Rules are tested where they are defined.

## Version (`divider_proto::version`)

| Item | Rule |
|---|---|
| `VERSION: &str` | `option_env!("DIVIDER_VERSION")` else `env!("CARGO_PKG_VERSION")`; the product version everywhere (install id, `hello.client_version`, relay hello, `--version`, manifest comparison). |
| `cmp(a, b)` | SemVer 2.0 precedence (`semver` crate); build metadata ignored; unparsable → `None` (never "newer"). |
| `newer(candidate, running)` | `cmp == Greater`. |
| Preview form | `<major>.<minor>.<patch>-preview.<N>`, `N` = commit count. |
| `running()` | `VERSION`; in debug builds `DIVIDER_UPDATE_TEST_RUNNING` overrides it for the update comparison only (end-to-end tests). |
| Invariant | The manifest `version`, the `DIVIDER_VERSION` every file of the release was built with, and the version part of every install directory name are identical (spec 009 `instance_id()` accepts an install directory only when it starts with `<VERSION>-`). |

## Wire (`divider_proto::rpc`, capability `retire`)

| Item | Fields | Rules |
|---|---|---|
| `capability::RETIRE` | `"retire"` | Announced by daemons (in `hello` result) and by relay connections (in `hello` params). Clients never announce it. |
| `method::DAEMON_RETIRE` | `"daemon.retire"` | Params `{}`. |
| `RetireResult` | `retired: bool`, `reason: Option<String>` | `reason` set when `retired` is false: `"N sessions"`, `"a client is connected"`, `"caller is not newer"`. |

No other protocol change (contracts/rpc.md).

## Feed (`divider_client::update::feed`)

### Manifest (format 1)

| Field | Type | Rule |
|---|---|---|
| `format` | u32 | `1`; any other value → reject (`UnknownFormat`). |
| `product` | string | `"divider"`. |
| `channel` | `Channel` | `"stable"` \| `"preview"`; must equal the requested channel. |
| `version` | string | Valid SemVer; must be newer than `running()` to be offered. |
| `commit` | string | 40 lowercase hex. |
| `published` | string | RFC 3339 UTC (`YYYY-MM-DDTHH:MM:SSZ`). |
| `protocol` | u32 | The build's `PROTOCOL_VERSION`. |
| `min_protocol` | u32 | The build's `MIN_PROTOCOL`; `≤ protocol`. |
| `notes` | string | Plain text, ≤ 2,000 chars; control characters other than `\n` stripped when shown. |
| `packages` | [Package] | 1–32 entries; unique `(kind, platform)`. |

Unknown fields are ignored (forward-compatible additions within format 1). Size of the manifest
file ≤ 1 MiB (checked before parsing).

### Package

| Field | Type | Rule |
|---|---|---|
| `kind` | string | `"desktop"` \| `"host"`; a package of another kind is ignored (room for later kinds within format 1). |
| `platform` | string | `windows-x86_64`, `windows-aarch64`, `linux-x86_64`, `linux-aarch64`, `macos-x86_64`, `macos-aarch64` (bootstrap `KNOWN`); a package of another platform is ignored. |
| `files` | [FileEntry] | 1–64 entries; unique `path`. Desktop: must contain `divider-desktop[.exe]` and `Divider[.exe]` (launcher). Host: must contain `divider[.exe]`; Windows host also `conpty.dll`, `OpenConsole.exe`. |

### FileEntry

| Field | Type | Rule |
|---|---|---|
| `path` | string | Install name relative to the package folder: 1–8 components joined by `/`, each matching `^[A-Za-z0-9][A-Za-z0-9._-]{0,99}$`, none equal to `.`/`..`; otherwise the whole manifest is rejected (`BadPath`). |
| `url` | string | URI reference resolved against the manifest URL (RFC 3986 §5.2); result must be `file:` or `http(s):`; for folder sources resolved as a path relative to the manifest's folder. |
| `size` | u64 | 1 ..= 512 MiB. |
| `sha256` | string | 64 lowercase hex. |

### Signature and keys

| Item | Rule |
|---|---|
| Signature file | `<manifest>.minisig`, ≤ 4 KiB, minisign format, algorithm `ED` (prehashed). Legacy `Ed` accepted by the library; not produced. |
| Trusted comment | `divider <channel> <version> <published>`; must match the manifest's fields (checked after the signature verifies). |
| `TRUSTED_KEYS` | `[PublicKey; 2]` (primary, backup) in `update/keys.rs`, base64 minisign public keys with their 8-byte key ids. |
| Debug extra key | `DIVIDER_UPDATE_TEST_KEY` (base64 public key), read only when `cfg(debug_assertions)`. |

### Source (`UpdateSource`)

| Variant | From | Manifest location |
|---|---|---|
| `Folder(PathBuf)` | an absolute path (Windows drive or UNC, Unix `/…`, `~/` expanded) | `<path>/<channel>/manifest.json` |
| `FileUrl(PathBuf)` | `file:///…` (percent-decoded) | same as Folder |
| `Http(String)` | `http://…` or `https://…` (no userinfo, ≤ 2,048 chars) | `<url>/<channel>/manifest.json` (one `/` inserted) |

Anything else → `BadSource` with the accepted forms.

### Release (accepted check result)

| Field | Rule |
|---|---|
| `manifest` | Verified `Manifest`. |
| `package` | The package for `(kind, this platform)`; absent → `NoPackage { platform, version }`. |
| `id` | Desktop: `app-<version>-<sha16 of divider-desktop[.exe]>`; host: `<version>-<sha16 of divider[.exe]>` (equals the bootstrap install id). |

### Check outcome

`UpToDate { latest }` · `Available(Release)` · `Skipped { version }` (in `failed`) · error
(`UpdateError`: `Unreachable(String)`, `Untrusted(UntrustedReason)`, `NoPackage`, `BadSource`,
`Io(String)`). `UntrustedReason` = `BadSignature`, `UnknownKey`, `CommentMismatch`,
`WrongChannel`, `WrongProduct`, `UnknownFormat`, `BadPath`, `TooLarge`, `BadManifest(String)`,
`Checksum { path }`, `Size { path }`.

## Settings

### Desktop (`desktop.json`, field `updates`)

| Field | Type | Default | Rule |
|---|---|---|---|
| `source` | string? | absent | Parsed as `UpdateSource` on use; invalid → state `Failed(BadSource)`. |
| `channel` | `Channel` | `stable` | |
| `auto_check` | bool | `true` | Checks at start and every 6 h only when true and `source` set. |

### Host (`settings.toml`, table `[update]`)

| Key | Type | Default |
|---|---|---|
| `source` | string | absent |
| `channel` | `"stable"` \| `"preview"` | `"stable"` |

### CLI check cache (`~/.divider/update/check.json`)

| Field | Type | Rule |
|---|---|---|
| `checked_ms` | u64 | Last successful check. |
| `channel` | Channel | |
| `current` | string | `VERSION` at check time. |
| `latest` | string | Version of the verified manifest. |

Written atomically; unreadable → treated as absent.

## Desktop install (`<root>` = launcher directory)

| Path | Content | Writer |
|---|---|---|
| `Divider.exe` | Launcher | zip, apply (rename dance) |
| `Divider.exe.new` / `.old` | Launcher being replaced / replaced | apply; `.old` deleted after a confirmed start |
| `current` | `app-<id>\n` | zip, apply, launcher (rollback, `--previous`) |
| `previous` | `app-<id>\n` | apply, launcher (`--previous`) |
| `trial` | `app-<id>\n` + `started\n` per unconfirmed start | apply (create), launcher (append), app (remove on confirm), launcher (remove on rollback) |
| `failed` | `app-<id>\n` per line, ≤ 50 lines (oldest dropped) | launcher |
| `app-<id>\` | One complete version | staging rename |
| `staging\app-<id>.partial\` | Download in progress | updater |

All one-line files: write `<name>.tmp`, flush, rename over `<name>`. A version folder is
"complete" when every file of its package exists with its manifest size (the updater writes
`app-<id>\.complete` last; the launcher's fallback only picks folders with it).

### Managed install test

`current_exe()` = `<root>\app-<id>\divider-desktop.exe`, and `<root>\current` and
`<root>\Divider.exe` exist → managed, running folder = `app-<id>`. Otherwise unmanaged.

### Launcher states (one start)

```text
Plain ── trial absent or ≠ current ──▶ start current, exit
Probation(n) ── trial == current, n "started" lines
   n ≥ 2 ──▶ RolledBack
   n < 2 ──▶ append "started", start, Waiting
Waiting ── trial removed ──▶ Confirmed (exit)
        ── child exited ──▶ RolledBack
        ── 30 s, alive ──▶ kill ──▶ RolledBack
RolledBack ── previous exists ──▶ current ← previous, failed += trial, remove trial,
                                   start current --rolled-back <version>, exit
           ── no previous ──▶ remove trial, start current (nothing to go back to), exit
Previous (--previous) ── previous exists ──▶ swap current/previous, failed += old current,
                                              remove trial, start current, exit
```

## Desktop update state (`updater::State`)

| State | Shown as | Next |
|---|---|---|
| `NoSource` | "Set an update source to get updates" | `Checking` when a source is set |
| `Idle { last: Option<Check> }` | "Up to date · checked HH:MM" or "Update check failed · HH:MM · reason" | `Checking` (timer, start, Check now) |
| `Checking` | "Checking…" | `Idle`, `Downloading`, `Unmanaged` |
| `Downloading { version, done, total }` | "Downloading 0.3.0 · 42 %" | `Ready`, `Idle` (error) |
| `Ready { version, notes, previous }` | "0.3.0 is ready · Restart to update" | `Downloading` (newer release), restart |
| `Unmanaged { latest }` | "0.3.0 is available. This copy isn't installed with the Divider launcher; install from <feed>/Divider-0.3.0-windows-x86_64.zip" | `Checking` |

`Check` = `{ at_ms, result: UpToDate | Failed(reason) }`. One check or download at a time; a
check while `Downloading` the same version is a no-op.

## Restart record (`restart.json`, next to `desktop.json`)

| Field | Type | Rule |
|---|---|---|
| `written_ms` | u64 | Ignored when older than 10 minutes. |
| `from_version` | string | |
| `panes` | [PaneRef] | Tab order. |

PaneRef: `host` (address, spec 006), `lineage` (009, may be empty), `id` (u64), `instance`
(string? — the daemon instance that owned the session), `name`, `created_ms`, `focused` (bool).
Match on restore: same host and (`lineage` and `id` equal) or (a session whose `SessionInfo.instance`
equals `instance` and whose `name` and `created_ms` equal). Read once, then deleted.

## Host builds (`divider_core::prune`)

| Item | Rule |
|---|---|
| Candidate | Entry of `<home>/.divider/bin/` whose name passes 009 `valid_instance`. |
| In use | own instance; or live `run/<id>[-admin]/daemon.pid`; or endpoint answers within 1 s; or `bin/<id>` mtime < 10 min. |
| Keep | in use ∪ two newest candidates (version precedence, then mtime, newest first). |
| Remove | others: relink `~/.local/bin/{divider,dv}` that resolve into it → newest kept; rename to `bin/.trash-<id>-<pid>`; delete; delete `run/<id>[-admin]/`, `log/daemon-<id>[-admin].log`. |
| Lock | `bin/.prune.lock`, `try_lock`; held → skip. |
| `PruneReport` | `kept: Vec<String>`, `removed: Vec<String>`, `bytes_freed: u64`, `failed: Vec<(String, String)>`. |

## Retire bookkeeping (daemon)

| Field | Where | Rule |
|---|---|---|
| `Relay.empty_since` | relaying daemon, per relayed instance | Set when the relayed daemon's own session list becomes empty; cleared when non-empty. |
| `Relay.retire` | relaying daemon | Instance negotiated `retire` and `version::newer(VERSION, instance version)`. |
| `Connection.retire` | relayed daemon | The connection's `hello` negotiated `retire`. |
| `Daemon.retiring` | relayed daemon | Set under the state lock when it accepted; new connections are closed at once. |
