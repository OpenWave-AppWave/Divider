# Contract: Text pasted for a stored file

Implemented once in `crates/divider-core/src/paste/text.rs`; the owning daemon puts it in
`PasteResult.text`. Clients paste `text` as is (via `session.paste`), one file per paste.

## Inputs

- `path`: the absolute stored path.
- `host`: the daemon's platform (Unix — Linux, macOS, WSL — or Windows).
- `agent`: `SessionStatus.agent` (spec 003 R7) when the upload completes; may be absent.

## Quoting

| Host | Bare when | Otherwise |
|---|---|---|
| Unix | every byte in `[A-Za-z0-9_./@%+=:,-]` | `'` + path with each `'` as `'\''` + `'` |
| Windows | no space and none of ``& ( ) [ ] { } ^ = ; ! ' + , ` ~`` | `"` + path + `"` |

## Per agent

| `agent` | `text` |
|---|---|
| `omp` | `@` + quoted path + ` ` |
| any other value or absent (`claude`, `codex`, shells, unknown programs) | quoted path + ` ` |

## Examples

| Host / agent | `text` |
|---|---|
| Linux, `claude` | `/home/kc/.divider/paste/0f3a9c21d4e5b6a7-7/20261201T101502Z-ab12cd34.png ` |
| Linux, `omp` | `@/home/kc/.divider/paste/0f3a9c21d4e5b6a7-7/20261201T101502Z-ab12cd34.png ` |
| Windows, `codex`, profile `C:\Users\Jan Kowalski` | `"C:\Users\Jan Kowalski\.divider\paste\0f3a9c21d4e5b6a7-3\20261201T101502Z-ab12cd34.png" ` |
| Linux, shell, home `/home/o'neil` | `'/home/o'\''neil/.divider/paste/…/20261201T101502Z-ab12cd34.png' ` |

## Verification

Unit tests cover every row above. Agent behaviour (attachment as an image) is checked by hand in
quickstart §2; a wrong rule is fixed by editing this table and its test only.
