# Quickstart: validating spec 004

Prerequisites: this branch built (`. scripts/dev-env.sh && cargo build -p divider-cli`), a host
(the VPS itself: `--host local`, or inside any Divider session where `--host` is not needed).
Contracts: [cli.md](contracts/cli.md), [rpc.md](contracts/rpc.md), [report.md](contracts/report.md),
[skill.md](contracts/skill.md).

## Automated

```sh
. scripts/dev-env.sh
cargo test -p divider-proto -p divider-core -p divider-client -p divider-cli
cargo test -p divider-cli --test local -- agent        # verbs end to end on this computer
```

Covers: paste framing and Enter (bracketed / plain / kitty), draft protection, blocked refusal,
readiness queueing, first task delivered once (50 slow-starting fake agents, SC-003), wait reasons
and exit codes within 1 s (SC-002), read with history and the incomplete flag, helper subtree ends
within 3 s and outliving helpers survive (SC-005), report framing and delivery, skill size and
every command in it parsed (SC-006), skill install idempotence, `~/.local/bin` links.

## US1 — run, wait, read

```sh
divider run --host local --bg --name tests "sleep 2; echo all tests passed"
divider wait --host local tests ; echo "exit $?"      # → tests (id N): exited with code 0, exit 11
divider read --host local tests --lines 40            # → all tests passed (no escape codes)
divider run --host local --timeout 1 "sleep 5"; echo $?   # → [divider] still running as …, 124
```

## US2 — steer

Inside a Divider session running a shell: `divider run --bg --name sh2 bash`, then
`divider send sh2 "echo hi"` and `divider read sh2` (shows `hi`); `divider keys sh2 ctrl+c`.
Attach to `sh2` from another terminal, type `abc` without Enter, run `divider send sh2 "echo x"`:
it waits; press Enter in the attached terminal and the send goes through afterwards.

## US3 — helper trees and reports

Inside a Claude Code session in Divider: ask it to run `divider run --bg --name helper "sleep 3"`.
After ~3 s its input receives `<divider from="N helper" state="exited:0">…</divider>`.
`divider ls` shows `└ helper` under the Claude Code session; `divider kill <claude session>` ends
`helper` within 3 s.

## US4 — skill

```sh
divider --skill | wc -c                # < 8192
divider skill install --claude         # installed ~/.claude/skills/divider/SKILL.md
divider skill install --claude         # up to date
```

Live delegation trial (SC-001, owner-approved, tiny prompts): in a Divider session start
`claude` (or `omp`) and ask: "Run `divider --skill`, then use Divider to get a second opinion from
another claude on what 2+2 is, wait for it, read its answer and tell me." Pass = it runs a helper,
waits, reads, and answers without further help.

## US5 — short name, JSON

`dv ls | jq .` inside a session (when no other `dv` exists); `divider send … | jq .delivered`.
