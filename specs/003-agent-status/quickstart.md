# Quickstart: validating agent status (spec 003)

Prerequisites: the spec 002 setup (`divider` client, a host reachable over `ssh`), an agent that
reports OSC 7501 (Claude Code ≥ 2.1.295, omp, Codex ≥ 0.164, Pi, OpenCode ≥ 2.1) installed and
logged in on the host. Below, `vps` is the host.

## 1. Status in the listing (US1)

```sh
divider new vps --name a -d -- claude
divider attach vps a          # ask: "create the file x.txt with the text hi"; detach with Ctrl+\
divider list vps              # a: blocked:permission  claude   (while the dialog is shown)
divider attach vps a          # approve; detach again
divider list vps              # working, then done; after you attached once more: idle (seen)
```

Expected: transitions within a second of what the agent shows; `idle` after you viewed it.
`divider status vps a` shows the summary and the records (source `program` and `hook`).

## 2. Probe answered by the daemon, any client terminal (US1 scenario 2)

Start `claude` in a session (a) with no client attached, (b) attached from Windows Terminal,
(c) attached from the desktop app. In each case `divider status vps <s>` reports `program` status
once Claude Code shows its UI; Claude Code receives one probe answer (unit/session tests prove the
single answer and its order: `cargo test -p divider-core probe`).

## 3. Live feed (US2)

```sh
divider status vps --follow          # terminal 1: snapshot, then one line per change
divider new vps -d -- omp            # terminal 2: drive an agent; terminal 1 shows each change
```

Kill the `ssh` process of terminal 1 (or drop the network): after reconnect it prints a new
snapshot, then live changes. Each change carries `turn`, which goes up once per task.

## 4. Claude Code hooks (US3)

```sh
sha256sum ~/.claude/settings.json            # on the host, before
divider new vps -d --name h                  # a shell
divider attach vps h                         # type: claude ; press Esc mid-turn; answer a question dialog
divider status vps h                         # records include source hook
sha256sum ~/.claude/settings.json            # identical
divider new vps -d --no-hooks -- claude      # runs with exactly that command line (no --settings)
```

Global off switch: `~/.config/divider/settings.toml` → `[status]` `claude_hooks = false`.

## 5. Inferred status (US4)

Start `gemini` (or `cursor-agent`) in a session: `divider list` shows `working (inferred)` while it
works, `blocked:permission (inferred)` at a confirmation box, `idle (inferred)` at its prompt.
Copy `crates/divider-core/src/status/rules/gemini.toml` to `~/.config/divider/agent-detection/`
and edit a string: the change applies within seconds, no restart.

## 6. Automated checks

```sh
. scripts/dev-env.sh
cargo test -p divider-proto -p divider-core -p divider-client -p divider-cli
cargo test -p divider-core -p divider-cli -- --ignored     # long exact-resume runs with status traffic
DIVIDER_LIVE=1 cargo test -p divider-cli --test live -- --ignored --nocapture   # live claude/omp runs (owner accounts)
```
