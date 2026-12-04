# Quickstart: validating the usage counter

Artifacts: `artifacts/014/` (`divider-desktop.exe`, `divider.exe` for Windows; `divider` for the
VPS). Automated checks run on the VPS first (§1); the owner's steps (§2–§6) need the owner's
logged-in Claude Code, and Codex/omp where installed. Every step says what to look for; nothing
here changes the owner's agent settings files.

## 1. Automated (VPS, implementer)

```sh
. scripts/dev-env.sh
cargo test -p divider-proto -p divider-core -p divider-client -p divider-cli usage
cargo test -p divider-cli --test usage          # fake claude/codex/omp, status line chain, CLI
cargo test -p divider-core status::statusline
cargo test -p divider-proto skill                # manual < 8 KB, commands parse
cargo test -p divider-cli tui                    # insta snapshots incl. usage footer
scripts/xwin.sh clippy -p divider-desktop -p divider-core --all-targets -- -D warnings
```

Expected: all green; `usage::files` allow-list test reports no opened path outside the list.

## 2. Claude Code limits on the VPS (owner, from Windows)

1. Start `divider-desktop.exe`; the VPS is pinned or recent (spec 011), so it connects.
2. In the VPS terminal pane: `claude`, send `say hi`.
3. Look at the bottom of the sidebar: a line `Claude Max 20x  5h NN% ▬ ↻ …  wk MM% ▬ ↻ …`.
4. In Claude Code run `/usage`: the 5-hour and weekly percentages match the chip (± 1 point;
   Claude rounds) and the reset times agree.
5. Hover the chip: the tooltip says `from Claude Code status line on vps` and an age.
6. Hover the session's usage text on its sidebar row (`… · ≈$…`): the tooltip says
   "estimate at API list price; not a bill on a subscription".

## 3. Your own status line still shows (owner)

1. If you have a `statusLine` in `~/.claude/settings.json` on the VPS (or a project's
   `.claude/settings.json`): in step 2's Claude Code session your line looks exactly as outside
   Divider. If you have none: the status line row stays empty.
2. On the VPS: create `~/.config/divider/settings.toml` with
   ```toml
   [usage]
   claude_statusline = false
   ```
   Open a **new** terminal pane, run `claude`, send a prompt: Divider no longer sits in front (your
   line, if any, comes straight from Claude Code); the session row still shows tokens and a dollar
   amount (from the price table); the chip does not update from this session.
3. Remove the file again.
4. Windows host (optional, if Claude Code is installed natively on Windows): in a "This computer"
   pane run `claude` and repeat 1 — this checks how your command runs on Windows (Git Bash or
   cmd). Report what the status line shows if it differs from outside Divider.

## 4. Tokens and dollars per session (owner)

1. In the VPS pane run `omp`, send a short prompt.
2. Its sidebar row shows `NNk · ≈$…`; `omp stats` (or omp's own footer) shows the same order of
   tokens and cost.
3. Run `divider usage --host vps` in a Windows terminal: accounts table plus a session table with
   the Claude and omp sessions; `divider usage --host vps --json | jq .sessions` gives the same
   numbers.
4. Inside the Claude Code session on the VPS ask Claude: "run `divider usage --json` and tell me
   my weekly window" — it answers from the JSON.

## 5. One chip per account across hosts and tools (owner)

1. If omp is signed in to the same Claude account as Claude Code: there is still one Claude chip
   (omp's readings join it; the tooltip may show `omp (recorded)` for a model-specific weekly
   window).
2. If you use the same Claude account on another host (Mac, WSL): connect it; still one chip, and
   the tooltip names the host each window came from.
3. Codex (only where you use it): run `codex` in a Divider session and send a prompt; a Codex chip
   appears with the windows `/status` shows. Close the session, wait 5 minutes with the desktop
   open: the chip's age resets once (refreshed through `codex app-server`), not more often.

## 6. TUI (owner, from Windows Terminal)

1. `divider tui --host vps` with the Claude session running.
2. The sidebar ends with `claude 5h NN% ↻… · wk MM%`; the Claude pane title ends with
   `· NNk ≈$…*`, and the footer explains `* ≈$ at API price`.

## Report back

Steps 2.4, 3.1, 3.4 and 5.3 are the ones the VPS cannot check. For each: OK, or what differed.
