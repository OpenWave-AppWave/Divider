# Contract: CLI (`divider vault`, `--key`)

Owner: `divider-cli::vault`. The vault opened is the one of the machine the CLI runs on
(contracts/vault-file.md). Every command that needs the vault asks for the password on the
controlling terminal with echo off; no terminal → exit 2 with `divider: the vault password can only
be typed on a terminal`. There is no `--password` flag, environment variable or stdin form.
Output follows spec 004: a readable table on a terminal, JSON when stdout is not a terminal.
Values are never printed except by `reveal`.

## `divider vault`

| Command | Effect |
|---|---|
| `vault init` | create the vault: password twice; prints the recovery key once (T-RECOVERY), asks for 3 randomly chosen groups back; offers `vault backup` to a path the owner types |
| `vault status` | file path, whether it exists, project and key counts (no password needed: counts come from the envelope) |
| `vault projects` | list projects: name, host, folder, key count |
| `vault project add <name> [--host H] [--path P]` | add a project; `P` defaults to the current directory, `H` to `local`; folder normalised with `vault.resolve` on `H` |
| `vault project rm <name>` | remove a project and its keys (asks `y`) |
| `vault list [--project N]` | keys: project, name, env, mode label, domains, methods, header, version, `needs domains` |
| `vault add <name> --project N --env VAR [--domain D]… [--method M]… [--header H] [--env-mode]` | add a key; the value is typed with echo off (twice); `--env-mode` prints the env-mode warning and asks `y` |
| `vault edit <name> --project N [--rename X] [--move-to P] [--env VAR] [--domain D]… [--clear-domains] [--method M]… [--header H] [--hidden \| --env-mode] [--value]` | change fields; `--move-to` moves the key to project `P` (live grants are unaffected); `--value` prompts for a new value |
| `vault rm <name> --project N` | delete; then offers to revoke its live grants on reachable hosts (`--host` list from the project's location) |
| `vault reveal <name> --project N` | print the value (terminal only); client audit entry `reveal` |
| `vault import <file> --project N [--yes]` | parse `.env`, show the review table (line, env, selected, suggested domains, warnings); `--yes` accepts the defaults; imported keys are hidden |
| `vault passwd` | change the master password |
| `vault backup <path>` | copy the encrypted file |
| `vault recovery-key [--new]` | show the recovery key (password typed again); `--new` replaces it (contracts/vault-file.md) and asks for 3 groups back |
| `vault recover [--file PATH]` | forgotten password: type the recovery key (terminal, echo off), then a new password twice; `--file` recovers a backup copy into place first (the current file is kept as `.bak`) |
| `vault grants [--host H] [SESSION]` | `vault.grants` on the host: session, key, mode label, source, uses, last use |
| `vault revoke [--host H] SESSION [KEY]` / `vault revoke [--host H] --key KEY` | `vault.revoke`; env-mode rows print the rotation advice |
| `vault audit [--host H] [--limit N] [--local]` | host log via `vault.audit`, or the local client log with `--local` |

Mode label in tables: `hidden` or `env — agent can read this`.

## `--key` on `divider new` and `divider run`

`divider new|run [--host H] [--cwd DIR] --key NAME [--key NAME]… …`

1. Connect to `H`; require the `vault` capability (else exit 1, "host's Divider is too old for keys").
2. Resolve the session's project on `H` (`vault.resolve` of `--cwd`, default the current
   directory when the CLI runs on `H`, else the host's home) and find the vault project whose
   location is `(H, project-or-main)`; none → exit 2 "no project in the vault for <H>:<path>".
3. Ask for the password (terminal only), look up each `NAME` (item name or env name) in that project;
   unknown or `needs domains` → exit 2 naming it.
4. Env-mode keys print `KEY: agent can read this` before the session starts.
5. Send `grants`; audit `grant_sent` locally.

Inside a Divider session these flags work the same (a terminal is required); helpers started with
`run`/`new` inside a session also inherit the parent's hidden keys of the same project without
`--key`.

## Exit codes (new)

| Code | Meaning |
|---|---|
| 2 | usage, no terminal for the password, unknown key/project, wrong password |
| 1 | host refused (`KEY_REJECTED`, `KEY_PROJECT_MISMATCH`, too old), I/O errors |

## Skill manual addition (`crates/divider-proto/src/skill.md`)

One paragraph: environment variables holding keys may be Divider placeholders that only work for
HTTPS requests to the key's service through the session proxy; do not try to print, decode or
"fix" them; if a request is refused with `x-divider-refused`, report it to the owner; agents
cannot obtain keys themselves — helpers inherit the parent's hidden keys in the same project.
