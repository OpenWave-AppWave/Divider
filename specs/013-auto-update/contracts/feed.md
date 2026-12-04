# Contract: Update feed, manifest, signature, verification

Implements FR-001–FR-008. Types: data-model.md "Feed". Producer: `scripts/release.sh`
(release.md). Consumers: desktop updater, `divider update`, TUI check (client-api.md).

## Layout

```text
<feed>/
├── stable/manifest.json
├── stable/manifest.json.minisig
├── preview/manifest.json
├── preview/manifest.json.minisig
├── files/<version>/desktop-windows-x86_64/{Divider.exe, divider-desktop.exe, divider.exe,
│                                           conpty.dll, OpenConsole.exe, CONPTY-LICENSE.txt}
├── files/<version>/host-<platform>/divider            (linux-*, macos-*)
├── files/<version>/host-windows-x86_64/{divider.exe, conpty.dll, OpenConsole.exe, CONPTY-LICENSE.txt}
└── Divider-<version>-windows-x86_64.zip               (first install, desktop-install.md)
```

The desktop package's `divider-hosts/<platform>/…` entries point at the `host-<platform>` files of
the same version (stored once).

## Manifest example (format 1)

```json
{
  "format": 1,
  "product": "divider",
  "channel": "preview",
  "version": "0.3.0-preview.412",
  "commit": "9098398c0ffee0000000000000000000000000ab",
  "published": "2026-12-01T12:00:00Z",
  "protocol": 2,
  "min_protocol": 1,
  "notes": "feat(013): automatic updates\nfix(011): reconnect after handover",
  "packages": [
    {
      "kind": "desktop",
      "platform": "windows-x86_64",
      "files": [
        { "path": "Divider.exe", "url": "../files/0.3.0-preview.412/desktop-windows-x86_64/Divider.exe", "size": 241664, "sha256": "…64 hex…" },
        { "path": "divider-desktop.exe", "url": "../files/0.3.0-preview.412/desktop-windows-x86_64/divider-desktop.exe", "size": 31457280, "sha256": "…" },
        { "path": "divider.exe", "url": "../files/0.3.0-preview.412/host-windows-x86_64/divider.exe", "size": 9437184, "sha256": "…" },
        { "path": "conpty.dll", "url": "../files/0.3.0-preview.412/host-windows-x86_64/conpty.dll", "size": 1, "sha256": "…" },
        { "path": "OpenConsole.exe", "url": "../files/0.3.0-preview.412/host-windows-x86_64/OpenConsole.exe", "size": 1, "sha256": "…" },
        { "path": "CONPTY-LICENSE.txt", "url": "../files/0.3.0-preview.412/host-windows-x86_64/CONPTY-LICENSE.txt", "size": 1, "sha256": "…" },
        { "path": "divider-hosts/linux-x86_64/divider", "url": "../files/0.3.0-preview.412/host-linux-x86_64/divider", "size": 1, "sha256": "…" },
        { "path": "divider-hosts/linux-aarch64/divider", "url": "../files/0.3.0-preview.412/host-linux-aarch64/divider", "size": 1, "sha256": "…" },
        { "path": "divider-hosts/macos-aarch64/divider", "url": "../files/0.3.0-preview.412/host-macos-aarch64/divider", "size": 1, "sha256": "…" },
        { "path": "divider-hosts/macos-x86_64/divider", "url": "../files/0.3.0-preview.412/host-macos-x86_64/divider", "size": 1, "sha256": "…" }
      ]
    },
    { "kind": "host", "platform": "linux-x86_64",
      "files": [ { "path": "divider", "url": "../files/0.3.0-preview.412/host-linux-x86_64/divider", "size": 1, "sha256": "…" } ] }
  ]
}
```

(`size: 1` placeholders above stand for the real sizes.) Field rules: data-model.md "Manifest",
"Package", "FileEntry". JSON is UTF-8 without BOM; the producer writes keys in the order shown with
two-space indentation (not required by consumers).

## Signature

`manifest.json.minisig` is a minisign signature of the exact bytes of `manifest.json`:

```text
untrusted comment: signature from rsign secret key
<base64: "ED" | key id (8) | Ed25519 signature over BLAKE2b-512(manifest)>
trusted comment: divider preview 0.3.0-preview.412 2026-12-01T12:00:00Z
<base64: global signature over (signature || trusted comment)>
```

Public keys (`crates/divider-client/src/update/keys.rs`):

```rust
/// Primary (signs releases) and backup (offline; signs only a rotation release).
pub(crate) const TRUSTED_KEYS: [&str; 2] = ["RW…primary…", "RW…backup…"];
```

## Verification (client, in this order; first failure wins)

1. Resolve the manifest location from the source and channel (data-model.md "Source").
2. Read the signature (≤ 4 KiB, else `TooLarge`) and the manifest (≤ 1 MiB, else `TooLarge`).
   Fetch failures → `Unreachable`.
3. Decode the signature; find the trusted key with its key id (else `UnknownKey`); verify the
   signature and the global signature over the trusted comment (else `BadSignature`).
4. Parse the manifest JSON (else `BadManifest`); `format == 1` (else `UnknownFormat`);
   `product == "divider"` (else `WrongProduct`); `channel` == requested (else `WrongChannel`);
   validate every field rule (`BadPath`, `BadManifest`).
5. Trusted comment == `divider <channel> <version> <published>` of the manifest (else
   `CommentMismatch`).
6. Version: not newer than `VERSION` → `UpToDate`; its id in `failed` → `Skipped`.
7. Package for `(kind, this platform)`; absent → `NoPackage`.
8. Download each file (below); mismatches → `Checksum`/`Size` and the file is deleted.

Nothing from the feed is executed, renamed into an install location, or shown as "ready" before
step 8 completed for every file of the package.

## Fetch and download

| Source | Fetch |
|---|---|
| Folder / `file://` | `std::fs` read of the resolved path; downloads copy in 64 KiB chunks while hashing. |
| `http(s)://` | `curl --fail --silent --show-error --location --proto =http,https --proto-redir =http,https --connect-timeout 15 --max-time <t> --max-filesize <limit> --output <tmp> -- <url>`; `<t>` = 60 s for manifest/signature, none for files (stall detection: `--speed-limit 1024 --speed-time 60`); resume with `-C -` when `<tmp>` exists; Windows: `%SystemRoot%\System32\curl.exe`, `CREATE_NO_WINDOW`. Missing `curl` → `Unreachable("curl not found; use a folder source or install curl")`. |

Files are written to `<staging>/<path>.part`, hashed (SHA-256) as they arrive or after a resumed
download (the whole file is re-hashed), checked against `size` and `sha256`, then renamed to
`<staging>/<path>`. A file already complete in staging with the right hash is not downloaded again.
Identical files across packages of one run (same `url`) are fetched once.

## Key rotation

1. Primary compromised or lost: build a release whose `keys.rs` holds `[backup, new]` (or
   `[new primary, new backup]`), sign its manifest with the backup key, publish. Old builds verify
   it with their backup key and install it.
2. From then on sign with the new primary. Builds that never installed the rotation release cannot
   verify new releases; the owner reinstalls them from the zip (documented in quickstart).
3. `keygen` never overwrites keys; rotation uses `keygen --keys <new dir>`.

## Compatibility

Additions within format 1: new optional fields only (consumers ignore unknown fields). Anything a
format-1 consumer would misinterpret (new package kinds it must install, changed path rules)
requires `format: 2`; format-1 consumers then report `UnknownFormat` ("this release needs a newer
Divider; install it from the zip").
