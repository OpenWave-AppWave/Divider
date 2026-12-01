# Contract: Vault file (format version 1)

Owner: `divider-client::vault`. Readers and writers: the desktop app and the `divider` CLI/TUI.
Daemons never read it. Field rules: data-model.md (Vault, Identity, ProjectEntry, Project, Item).

## Location

| Platform | Path |
|---|---|
| Windows | `%APPDATA%\Divider\vault.json` |
| macOS, Linux | `$XDG_CONFIG_HOME/divider/vault.json`, else `~/.config/divider/vault.json` |

Siblings: `vault.json.lock` (lock file, empty), `vault.json.tmp` (during a write), `vault.json.bak`
(previous good file), `vault-audit.jsonl` (+ `.1`). The directory is created 0700 on Unix; files
0600. On Windows the directory inherits the user profile ACL (owner-only).

## Envelope (plaintext JSON, UTF-8)

```json
{
  "format": "divider-vault",
  "version": 1,
  "generation": 7,
  "identities": [
    {
      "id": "owner",
      "recipient": "age1qyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqszqgpqyqs3290gq",
      "secret": "-----BEGIN AGE ENCRYPTED FILE-----\n…\n-----END AGE ENCRYPTED FILE-----\n"
    }
  ],
  "projects": [
    { "id": "6f1c…", "blob": "-----BEGIN AGE ENCRYPTED FILE-----\n…" }
  ]
}
```

- `identities[].secret`: age file, single scrypt recipient (the master password, work factor
  2^18), plaintext = the identity string `AGE-SECRET-KEY-1…`.
- `projects[].blob`: age file encrypted to every string in the decrypted `Project.recipients`
  (v1: the owner's recipient); plaintext = the Project JSON below.
- Unknown envelope fields are preserved on rewrite (forward compatibility of v1 readers).

## Project blob plaintext (JSON)

```json
{
  "id": "6f1c…",
  "name": "shop",
  "locations": [ { "host": "vps", "path": "/home/kc/code/shop" } ],
  "recipients": [ "age1qyqs…" ],
  "items": [
    {
      "id": "b2a0…",
      "name": "OpenAI",
      "env": "OPENAI_API_KEY",
      "value": "sk-proj-…",
      "mode": "hidden",
      "inject": { "hosts": ["api.openai.com"], "methods": null, "header": null },
      "version": 3,
      "created_ms": 1764547200000,
      "updated_ms": 1764550800000,
      "updated_by": "owner",
      "origin": "typed"
    }
  ]
}
```

## Operations

| Operation | Effect on the file |
|---|---|
| create | new envelope, `generation = 1`, fresh X25519 identity, `secret` under the password |
| unlock | decrypt `identities[0].secret` with the password; wrong password → error, audit `unlock_failed` |
| edit (any item/project change) | lock → re-read → reload if `generation` changed → apply → re-encrypt only the changed project blob → `generation + 1` → atomic write |
| change password | re-encrypt `identities[0].secret` only |
| show recovery key | password typed again → decrypt `identities[0].secret` → display the identity string (data-model.md Identity, recovery key rules); file unchanged; client audit `recovery_shown` |
| recover | recovery key (checksum valid, public key = `identities[0].recipient`) + new password twice → re-encrypt `identities[0].secret` under the new password (the file may be the current one or a backup restored first); audit `recovered` / `recovery_failed` |
| replace recovery key | password required → new X25519 identity → re-encrypt every project blob to the new recipient (old one removed from `Project.recipients`) → rewrite `identities[0]` → one atomic write; audit `recovery_replaced` |
| delete project | remove its entry |
| backup | copy the current file (as is, encrypted) to a path the owner chooses |
| restore | offered when `vault.json` fails to parse or decrypt and `vault.json.bak` succeeds |

Atomic write: write `vault.json.tmp`, `fsync`, rename `vault.json` → `vault.json.bak`, rename
`vault.json.tmp` → `vault.json`, `fsync` the directory (Unix). The lock is `File::try_lock` on
`vault.json.lock`, retried every 100 ms for 5 s, then "the vault is busy in another Divider window".

## Errors (shown to the owner)

| Condition | Message |
|---|---|
| `format` ≠ `divider-vault` | "this file is not a Divider vault" |
| `version` > 1 | "this vault was made by a newer Divider; update" |
| wrong password | "wrong password" |
| blob decrypt failure / id mismatch | "project <n> is damaged"; other projects stay usable; `.bak` offered |

## Team readiness (not built in v1)

Adding a member or device = add its recipient to `Project.recipients`, re-encrypt that blob;
optionally add an identity entry for another device. A server would store the envelope's projects
and a signed membership log (research-vault §4); the v1 envelope needs no migration.
