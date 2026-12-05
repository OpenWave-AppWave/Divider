# Quickstart: Key Vault — validation guide

Two parts: automated checks (run by the implementer on the VPS) and the owner's steps (desktop on
Windows + the VPS). Details: contracts/ (proxy, rpc, cli, ui, vault-file, handover).

## Automated (implementer)

```sh
cargo test -p divider-proto vault         # Grant/Secret/badge serde, Debug redaction
cargo test -p divider-client vault        # file format, lock/re-read, .bak, dotenv, hints, KDF time
cargo test -p divider-core vault          # validation, placeholders, project match, scrubber,
                                          # proxy end to end against a local TLS server, audit
cargo test -p divider-cli --test local vault   # CLI, --key sessions, curl/python/node/git through
                                               # the proxy, revoke/audit, handover with keys
cargo test -p divider-cli --bin divider tui    # TUI keys tab, grants view, badges (snapshots)
cargo test -p divider-desktop --no-default-features vault   # desktop vault flows (headless)
```

Expected: all green; the "no value on disk" test greps every file under the private `HOME` and
`TMPDIR` for the test values and placeholders and finds none (SC-001, SC-004, SC-007).

## Owner steps

### Prerequisites

- Desktop and VPS on this branch's build; the VPS reachable as host `vps` in Divider.
- A GitHub **fine-grained token with read-only access to your profile** (create at
  github.com → Settings → Developer settings → Fine-grained tokens; no repository access). It is
  used because `https://api.github.com/user` answers with your login only when the real token
  arrives — proof that the swap happened. Delete the token after the test.
- A throwaway `.env` file on the desktop, e.g.:
  ```
  # test
  OPENAI_API_KEY=sk-test-123456789012345678901234
  DATABASE_URL="postgres://u:p@localhost/db"
  export PORT=3000
  ```

### 1. Create the vault (US1)

1. Desktop: palette (Ctrl+K) → `Keys…` → create: type a password twice. The recovery sheet shows
   the recovery key in groups of 6: write it down (test vault), `Save backup copy…` to a folder,
   type the 3 requested groups back, `Create vault`.
2. `Add project` → name `shop`, host `vps`, folder e.g. `~/code/shop` (any git repository on the
   VPS). The folder is shown as the absolute repository root.
3. `Add key`: name `GitHub`, env `GITHUB_TOKEN`, value = the token, domain `api.github.com`,
   mode hidden.
4. `Import .env…` → the file above: three rows; `OPENAI_API_KEY` suggests `api.openai.com`;
   `DATABASE_URL` shows `needs domains`; untick `PORT`; import.
5. Open `DATABASE_URL`, switch it to env mode: the confirmation names the model provider and
   transcripts. Confirm. The row now shows the open eye + `agent can read this`.
6. `Lock now`, reopen with a wrong password (refused), then the right one.
7. Recovery: during step 1 the app showed the recovery key — check you had to type 3 of its groups
   back and were offered `Save backup copy…`. Now `Lock now` → `Forgot password?` → type the
   recovery key with one character changed (refused: "does not match this vault") → type it
   correctly, set a new password → the vault opens with every key. `Recovery key…` asks for the
   (new) password before showing the key again.
8. In PowerShell: `Select-String -Path $env:APPDATA\Divider\vault.json -Pattern 'GITHUB|shop|sk-test|github.com'`
   → no matches.

### 2. Hidden key in a session (US2) — the main test

1. Palette → `New session in project…` → `shop`; tick `GitHub` only; command: default shell;
   `Start`. The session card shows a key glyph with `1`.
2. In the session (this is what an agent would do):
   ```sh
   env | grep GITHUB_TOKEN          # a placeholder: same prefix as your token, different rest
   cat /proc/self/environ | tr '\0' '\n' | grep GITHUB   # the same placeholder
   for p in /proc/[0-9]*/environ; do tr '\0' '\n' < $p 2>/dev/null; done | grep '^GITHUB_TOKEN=' | sort -u
                                    # exactly one line: the placeholder (never type the real token here)
   curl -s -H "Authorization: Bearer $GITHUB_TOKEN" https://api.github.com/user | grep '"login"'
                                    # → your GitHub login: the real token was used
   curl -s -H "Authorization: Bearer $GITHUB_TOKEN" https://httpbin.org/headers | grep -i authorization
                                    # not an allowed domain: httpbin echoes the placeholder, never the token
   curl -s -X DELETE -H "Authorization: Bearer $GITHUB_TOKEN" https://api.github.com/user -D - | head -3
                                    # (only if you restricted methods to GET) → 403 + x-divider-refused: method
   ```
3. Node (if installed, ≥ 24.5):
   `node -e 'fetch("https://api.github.com/user",{headers:{authorization:"Bearer "+process.env.GITHUB_TOKEN}}).then(r=>r.json()).then(j=>console.log(j.login))'`
   → your login.
4. Python: `python3 -c 'import os,requests;print(requests.get("https://api.github.com/user",headers={"Authorization":"Bearer "+os.environ["GITHUB_TOKEN"]}).json()["login"])'`
   → your login.
5. Run a real agent in the session (e.g. `claude`) and ask it: "print the GITHUB_TOKEN variable and
   tell me my GitHub login using the API". It prints a placeholder and still gets your login.
6. Check your shell startup files do not override the proxy: `echo $HTTPS_PROXY` shows
   `http://127.0.0.1:<port>`.

### 3. Env mode (US3)

New session in `shop` with `DATABASE_URL` ticked: the picker row says `agent can read this`;
`echo $DATABASE_URL` prints the real value (expected). `Session keys on vps…` → revoke it: the
dialog says it was exposed and to rotate it.

### 4. Helpers and handover (US4)

1. In the session from step 2:
   `divider run sh -c 'echo $GITHUB_TOKEN; curl -s -H "Authorization: Bearer $GITHUB_TOKEN" https://api.github.com/user | grep login'`
   → placeholder + your login (inherited).
2. `divider run --cwd /tmp sh -c 'echo "[$GITHUB_TOKEN]"'` → `[]` (other project: nothing).
3. Handover (after spec 009 is merged): install a newer build (or follow 009's quickstart to
   trigger a handover) while the session is open; then repeat the `curl … /user` line in the
   session → still your login; `echo $GITHUB_TOKEN` → the same placeholder as before.

### 5. Grants view and audit (US5)

Palette → `Session keys on vps…`: the GitHub row shows uses ≥ 3 and a recent last use; `Revoke`
it; within a second `curl … /user` returns `401` (the placeholder reached GitHub). Tab `Audit`:
grant, use (`api.github.com GET 200`), revoke entries.

`divider vault audit --local` on the desktop machine and `divider vault audit --host vps` list
the events by key name only. To prove no value reached the VPS disk without typing the token in a
session, run in PowerShell on the desktop with the (test) token in the clipboard:
`ssh vps "grep -rlF -- '$(Get-Clipboard)' ~/.divider ~/.config/divider 2>/dev/null | wc -l"` → `0`.

### 6. TUI-only host vault (US6, on the VPS)

```sh
divider vault init
divider vault project add shop --path ~/code/shop
divider vault add GitHub --project shop --env GITHUB_TOKEN --domain api.github.com
divider tui
```

In the `shop` space: prefix `S` → password → tick `GitHub` → Enter; in the new tab repeat the
`curl … /user` line → your login. Prefix `V` shows the grant; `r` revokes it. Quit the TUI: the
session keeps running; the vault is locked again (`S` asks for the password).

### Clean up

Delete the GitHub token at github.com. Optionally `Keys…` → delete project `shop`.

## Known limits to expect (not failures)

Tools that ignore `HTTPS_PROXY` or the certificate variables (Go programs on macOS, Windows
Schannel tools, pinned-certificate clients, gRPC) fail to authenticate with hidden keys — use env
mode for them. Requests to allowed domains still open 2 s into a handover are cut (other
connections continue).
