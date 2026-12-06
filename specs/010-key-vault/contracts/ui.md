# Contract: Desktop and TUI surfaces

Owners: `divider-desktop::ui::vault` and `divider-cli::tui`. Visual language: ADR-016
"Observatory" (glass dialogs via `overlay_dialog`, state by shape). The warm red is reserved for
"waits for you" and is NOT used for env mode; env mode uses an open-eye glyph plus the text
"agent can read this" (never colour alone, WCAG AA on every surface).

## Fixed texts

| Id | Text |
|---|---|
| T-ENV-LABEL | `agent can read this` |
| T-ENV-CONFIRM | "In env mode every program in the session — including the agent — can read this key. Whatever the agent reads can be sent to its model provider and saved in the agent's transcripts on disk. Use env mode only for secrets that cannot be hidden (database URLs, SSH or signing keys, tools that ignore proxy settings)." Buttons: `Use env mode` / `Keep hidden` |
| T-HIDDEN-HELP | "Hidden: the session sees a placeholder. Divider puts the real key into HTTPS request headers sent to the allowed domains only. The agent can use the service with this key's permissions, but cannot read the key." |
| T-HIDDEN-LIMITS | "Only keys sent in HTTPS headers can be hidden. Tools that ignore proxy settings, pin certificates, or use gRPC will fail to authenticate (the key does not leak) — use env mode for them." |
| T-SAME-USER | "Divider cannot protect keys from other programs running under your own account on that host (outside Divider sessions)." |
| T-RECOVERY | "This is your recovery key. With it and your vault file (or a backup copy), you can set a new password if you forget yours. Print it or write it down and keep it away from this computer. Anyone holding it and a copy of your vault file can open your vault. It will not be shown again unless you ask for it with your password." |
| T-REVOKE-ENV | "<name> was in env mode: its value is already inside the session and may have been read. Rotate it at its service." |
| T-TOO-OLD | "Divider on <host> is too old for keys. Update it (reconnect installs the current version)." |
| T-NO-PROJECT | "Keys belong to projects. Start the session in a project folder that is in your vault." |

T-HIDDEN-HELP, T-HIDDEN-LIMITS and T-SAME-USER appear in the vault's help panel and next to the
mode choice of the key editor.

## Desktop

**Palette commands** (added to `PaletteCommand`): `Keys…` (vault manager), `New session in
project…`, `Session keys on <host>…` (grants and audit of a connected host).

**Unlock dialog**: password field, `Unlock`; wrong password → inline "wrong password"; link
`Forgot password?` → recovery dialog (recovery key field, optional "use a backup file…", new
password twice; mistyped or foreign key → "this recovery key does not match this vault", nothing
changed). First use → create flow: password twice → recovery sheet (T-RECOVERY, key in groups of
6, `Print…`, `Save backup copy…`) → type 3 random groups back → `Create vault`. Idle lock after
15 min (setting
`vault_idle_lock_minutes` in `desktop.json`); `Lock now` in the manager.

**Vault manager** (`Keys…`):
- Left: projects (name, host, folder), `Add project` (name, host picker from connected/known hosts,
  folder field → normalised by `vault.resolve`; host offline → refuse with "connect to <host> first").
- Right: keys of the selected project: name, env, mode badge (`hidden` or open-eye + T-ENV-LABEL),
  domains, `needs domains` marker, live-grant count, "N live grants hold an older version".
- Key editor: name, env, project (moving a key to another project; live grants unaffected), value
  (masked; `Reveal` button, audit), mode switch (env requires
  T-ENV-CONFIRM), domains (chips, validated as typed), methods (checkboxes, default any), header
  (optional), T-HIDDEN-HELP / T-HIDDEN-LIMITS.
- `Import .env…`: file picker → review table (selected, env, value masked, suggested domains,
  warnings) → `Import N keys`.
- Delete key: confirmation; if live grants exist on connected hosts, a checkbox "Also revoke it in
  N running sessions" (default on).
- Footer: `Change password…`, `Recovery key…` (password again → recovery sheet; `Replace recovery
  key…` with the note that older backups still open with the old key), `Back up…`, `Lock now`,
  help link.

**New session in project…**: one dialog — project list (host + folder; offline hosts disabled),
command (default shell; recent agent commands), keys of the project as checkboxes, **none ticked
by default**, env-mode rows show T-ENV-LABEL, `needs domains` rows disabled with the reason,
`Start`. Host without `vault` capability → T-TOO-OLD and keys disabled. Creates the session with
`cwd` = project folder and `grants`.

**Session keys on <host>…**: table from `vault.grants` (session name, key, mode badge, source,
uses, last use), `Revoke` per row and `Revoke all in session`; env rows → T-REVOKE-ENV after
revoking; tab `Audit` with `vault.audit` entries (newest first).

**Session card and pane header**: a key glyph with the number of keys when `SessionInfo.keys` is
non-empty; tooltip lists names and modes; the open-eye glyph is added when any key is env mode.

## TUI (`divider tui`)

| Binding (after prefix, default Ctrl+B) | Action |
|---|---|
| `S` | new tab with keys in the current space: password prompt if locked → checklist of the space project's keys (Space toggles, Enter starts). `K` is taken (resize up). |
| `V` | keys view: grants on this host (from `vault.grants`), `r` revoke selected, `R` revoke all in the selected session, `a` audit list, `L` lock the vault |

- Password prompt: the prompt line with masked input; wrong password → "wrong password", stays open.
- The space's project resolves to a vault project with location `(host address the TUI is
  connected to, project or its main folder)`; none → T-NO-PROJECT in the status line.
- Checklist rows: `[ ] OpenAI  OPENAI_API_KEY  hidden`, env rows end with `agent can read this`,
  `needs domains` rows not selectable.
- The unlocked vault lives in the TUI process: forgotten on exit and after the idle lock (same
  setting `[vault] idle_lock_minutes` in `settings.toml`).
- Sidebar entries of sessions with keys end with `⚿N` (N keys), plus ` env` when any key is in env
  mode; the 256-colour/ASCII fallback uses `k:N` and ` env`.
- Key management on a server is done with `divider vault` commands (contracts/cli.md) in any tab;
  the help overlay says so.
