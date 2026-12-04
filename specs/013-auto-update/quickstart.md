# Quickstart: Automatic Updates (spec 013)

Owner checks on Windows 11 and the dev VPS after implementation. Build and automated checks run on
the VPS; the PC only runs what the VPS produced. Expected results are written as the owner will see
them; numbers in brackets are success criteria (spec.md).

## 1. Prepared on the VPS (integrator, T042)

```text
artifacts/013/
├── feed-A/        preview release A = 0.0.1-preview.166            + Divider-0.0.1-preview.166-windows-x86_64.zip
├── feed-B/        feed-A plus preview release B = 0.0.1-preview.167 (A's commit + 1)
├── feed-C/        feed-B plus release C = 0.0.1-preview.170, the newest of all, whose desktop
│                  program (exits-at-once.exe) exits at once
├── feed-bad/      feed-B plus release D = 0.0.1-preview.168 (signed normally), then one byte of
│                  D's divider-desktop.exe changed in the folder after signing
├── feed-E/        feed-B plus a good release E = 0.0.1-preview.169 for the vault-restart check
└── exits-at-once.exe   C's desktop program
```

Version order: A < B < D < E < C (C is newest so the rollback test works from any earlier step).
A is also the release in `artifacts/feed/` and in `artifacts/001` (desktop) and `artifacts/002`
(CLI and hosts). Each version is about 118 MB of files plus a 47 MB first-install zip; the folders
share files through hard links on the VPS (about 740 MB in all), `scp` copies them in full (1.9 GB).

Signing keys (once, before the first release): on the VPS run `scripts/release.sh keygen`. Type a
password for the backup key, then copy `~/.config/divider-release/backup.key` to offline storage
(USB stick / password manager) and delete it from the VPS. The primary key stays in
`~/.config/divider-release/` (0600). Never put either file in the repository.

Copy the folder to the PC, e.g. `scp -r vps:divider/artifacts/013 C:\divider\013`.

## 2. Automated checks (VPS)

```sh
. scripts/dev-env.sh
cargo fmt --check
cargo clippy -p divider-proto -p divider-core -p divider-client -p divider-cli -p divider-launcher --all-targets -- -D warnings
cargo clippy -p divider-desktop --no-default-features --all-targets -- -D warnings
cargo test -p divider-proto -p divider-core -p divider-client -p divider-cli -p divider-launcher
cargo test -p divider-desktop --no-default-features
scripts/release-test.sh
scripts/xwin.sh clippy -p divider-core -p divider-client -p divider-cli -p divider-desktop -p divider-launcher -- -D warnings
cargo deny check licenses
```

These cover: version order, manifest rules, the tamper matrix [SC-002], key rotation, resume and
checksum failures, the launcher state machine and fake-app runs [SC-003 logic], crash safety at
each write [SC-009], Updates panel states, pane-restore matching, prune decisions [SC-006],
retire with two daemons [SC-007 logic], `divider update` end to end with a session, release
script output [SC-008].

## 3. Windows: first install and update (US1, US2)

| # | Step | Expected |
|---|---|---|
| 1 | Extract `feed-A\Divider-A-windows-x86_64.zip` into `%LOCALAPPDATA%\Divider` (Explorer: Extract All). SmartScreen may warn once when starting it ("More info → Run anyway"). Start `Divider.exe`. | The app opens (version A). No admin prompt. `%LOCALAPPDATA%\Divider` holds `Divider.exe`, `current`, `app-A-…\`. |
| 2 | Palette (Ctrl Shift K) → "Updates…". | Panel: "Divider A · stable", "Set an update source to get updates", source field focused. |
| 3 | Choose folder… → `C:\divider\013\feed-A`; channel Preview. | "Up to date · checked HH:MM". |
| 4 | Start an agent (or `ping -t localhost`) in a pane on this computer, and one on the VPS (pinned host). Open both as panes, split side by side. | Both running. |
| 5 | Change the source to `C:\divider\013\feed-B`. Keep typing in the local terminal while it downloads. | "Downloading B · …%", typing stays smooth [SC-004]; then a notification "Divider B is ready. Agents keep running while Divider restarts." and a muted "Restart to update" in the status line. Nothing restarts by itself. |
| 6 | Wait a minute, keep working. | Still version A, prompt still there. |
| 7 | Click "Restart to update". | App closes and reopens within 10 s [SC-001] as B ("Updates…" shows B). Both panes are back (as tabs, the focused one focused). The local agent is listed as running on build A; the VPS agent is in B's daemon with the same id; both kept running (no restart in their output). |
| 8 | Hosts view (spec 011) row of the VPS and of This computer. | VPS: "… · B"; This computer: "… · B · 1 on A". |
| 9 | On the VPS: `ls ~/.divider/bin/`. | A and B (plus anything still in use); nothing older than the two newest unless in use. |
| 10 | Set the source to `C:\divider\013\feed-bad`, Check now. | "Update check failed · … · divider-desktop.exe does not match its fingerprint"; no "ready" prompt; `staging\` holds no executable. |
| 11 | Edit one character in `feed-bad\preview\manifest.json` with Notepad, Check now. | "… not signed by Divider"; nothing downloaded. |
| 12 | Open the key vault (spec 010, if merged), set the source to `C:\divider\013\feed-E`, Check now, then "Restart to update". | The restart asks first: "Your key vault will lock…"; after the restart (E) the vault is locked; keys given to running sessions still work. |

## 4. Windows: rollback (US3)

| # | Step | Expected |
|---|---|---|
| 1 | Source `C:\divider\013\feed-C`, Check now, Restart to update. | Within 35 s [SC-003] Divider B is running again with "Divider C did not start, so B was restored. C won't be offered again." |
| 2 | Check now. | "Up to date" (C is skipped). |
| 3 | Updates panel → "Use previous version (A)" → confirm. | Divider restarts on A; agents untouched. B is not offered again until a newer release exists. |
| 4 | Close Divider. In a terminal: `%LOCALAPPDATA%\Divider\Divider.exe --previous`. | B starts (switches back to the previous version). |
| 5 | Optional power-loss test: during "Downloading", pull the plug / kill the app in Task Manager, start `Divider.exe`. | A complete version starts; the download resumes at the next check. |

## 5. VPS: `divider update` (US5) and cleanup (US6)

Copy `feed-B` to the VPS as a folder (it is already there: `artifacts/013/feed-B`). With a session
running on the VPS under build A (connect once from a client of build A, or `divider connect local`
with A's binary):

| # | Step | Expected |
|---|---|---|
| 1 | `divider update --check --from ~/divider/artifacts/013/feed-B --channel preview` | `divider B is available (you have A, preview)` |
| 2 | `divider update --from ~/divider/artifacts/013/feed-B --channel preview` | `divider B installed (was A, preview)`, `local: N sessions now run on B`, `removed … old builds`. The session's program kept running (same output stream, `ps` pid unchanged). |
| 3 | `divider --version`; `readlink ~/.local/bin/divider` | B; the link points into `~/.divider/bin/B-…/` (only if `~/.local/bin` is on PATH). |
| 4 | Corrupt one byte of a host file in a copy of the feed and update from it. | `divider: update rejected: …`; exit code 50; nothing installed. |
| 5 | Put `[update] source = "…/feed-B"` and `channel = "preview"` into `~/.config/divider/settings.toml`; run `divider tui` with a cache older than 6 h. | After the background check, the hint bar ends with `update B: divider update` (when B is newer than the TUI's build). |
| 6 | `ls ~/.divider/bin ~/.divider/run` after several updates. | At most the two newest builds plus builds in use (a running daemon, a handed-over build whose endpoint is still served) [SC-006]. |

## 6. Windows: old daemon retires (US6)

| # | Step | Expected |
|---|---|---|
| 1 | After §3 step 7, end the local session that runs on build A (type `exit`). | Within 2 minutes [SC-007] Task Manager shows one `divider.exe` daemon fewer (build A's), as long as no other client of build A is open. |
| 2 | Restart Divider once more (or wait 24 h). | `%USERPROFILE%\.divider\bin\` no longer holds A once it is not among the two newest. |

## 7. Release (US4, integrator on the VPS)

```sh
scripts/release.sh --channel preview            # build all targets, publish to artifacts/feed
scripts/release.sh publish --channel preview    # re-publish an existing dist (no build)
scripts/release.sh --channel stable             # stable; also mirrored to preview when newer
```

Expected: the summary names the version, files added and versions removed; `artifacts/feed/` has
`stable/` and/or `preview/` manifests with `.minisig`, `files/<version>/…`, the zip. With
uncommitted changes, a missing key or an already-published version the command stops before
writing anything.

## Notes for the owner

- Until the HTTPS server exists, updating = copying the VPS's `artifacts/feed` folder to the PC
  (or pointing the source at an `http://` address of a static server on the VPS); the app does the
  rest.
- The restart never happens by itself; a ready update is also used the next time Divider starts.
- If the primary key is ever lost or leaked: tell the integrator; a rotation release is signed with
  your offline backup key (contracts/feed.md "Key rotation").
