# Implementation Plan: Hosts, Attaching Existing Sessions, Cross-Host Helpers

**Branch**: `011-hosts-attach` | **Date**: 2026-12-01 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/011-hosts-attach/spec.md`

## Summary

The host list becomes complete and honest: a ~150-line parser in `divider-client` collects aliases
from the user's ssh config following `Include` like ssh (globs, `~`, `${VAR}`, relative to
`~/.ssh`, depth 16, cycles) and skipping patterns and `Match`; `ssh -G` (3 s, ≤ 4 at once, cached by
file mtimes, never when the config uses `Match exec`) gives each alias its effective
`user@host:port via jump`. One client-side classifier turns every connection failure into a
`Problem` (offline / sign-in needed / error, fatal or not, message, one-line fix command), and a
per-connection `PromptPolicy` (`Always` for CLI, `Initial` for owner actions, `Never` for
background, `Unattended` for daemons) guarantees that background attempts never prompt: a refused
prompt ends the attempt as "sign-in needed" and stops retries. The supervisor's backoff becomes
250 ms, then 1 s doubling to 2 min.

The desktop gets a Hosts view (pinned / recent / this computer & WSL / ssh config sections, state
marks in the Observatory rules, pin toggle, Sign in / Retry now / Copy fix), a per-host attach
picker built on the palette's gpui-kit `Command`, a `hosts.json` with pins, recency and a cached
session list (shown dimmed while offline), and a startup policy that watches only this computer,
pinned and recently used hosts with policy `Never`.

Daemons get **host links**: spec 009's relay running over a stream that `divider-cli` dials with
`divider-client`'s transports in `Unattended` mode (`BatchMode=yes`, no askpass, forwarded agent
dropped). Links serve the TUI's attach picker (`host.list`, `session.list {host}`) and
cross-host helpers: `session.create {on, parent}` creates the session on the far host, maps it to a
local id and records a `RemoteHelper` on the parent's daemon, which builds spec 004 reports from
the far status feed (with `host="…"`), ends helpers with their parent (retried while unreachable),
keeps them through link loss and through spec 009 handovers. `divider run/new --on HOST` and
`divider hosts` (targets) complete the CLI; vault grants never travel over a link (spec 010).

## Technical Context

**Language/Version**: Rust stable (workspace toolchain), edition 2024.

**Primary Dependencies**: existing only — tokio (process, time, sync), serde/serde_json,
gpui-kit 0.11 (`Command`, dialog, icons), ratatui 0.30. No new crate: include globbing is one
directory-level wildcard matcher over `std::fs::read_dir` (research R1); `ssh -G` runs through
`tokio::process` like `ssh.rs`.

**Storage**: desktop `hosts.json` next to `desktop.json` (pins, recency, cached session metadata;
atomic write). Daemon: in memory; remote helper records also in the spec 009 handover state.

**Testing**: `cargo test` — client: parser fixture (contracts/ssh-config.md), `ssh -G` parsing and
`Match exec` skip, failure table against captured Linux OpenSSH and Win32-OpenSSH stderr fixtures,
prompt policy and backoff against the fake `ssh` used by `lib.rs` tests; core: two in-process
daemons with an in-memory dial (create on, list host, forwarding, reports, parent end, kill
pending, link loss, lineage self-link, handover field round trip); CLI e2e through the throwaway
sshd with two homes (real SSH link); TUI `insta` snapshots; desktop GPUI headless tests (Hosts view,
picker, startup policy with a fake watcher, badges, dedupe, `hosts.json` round trip). Windows:
`scripts/xwin.sh` clippy.

**Target Platform**: desktop Windows 11 (primary), macOS, Linux; daemons on Linux x86_64/aarch64,
macOS, Windows 11 (spec 007) — a Windows daemon dials with Win32-OpenSSH (`ssh.exe`) or `wsl.exe`.

**Project Type**: Rust workspace (proto, core, client, cli incl. TUI, desktop).

**Performance Goals**: host list < 50 ms for 500 aliases without `ssh -G` (SC-001); badges final
within 30 s at startup (SC-002); helper reports within 3 s of the far state change (SC-005).

**Constraints**: no prompt outside owner actions; no secrets on disk; no grants over links; host
addresses validated before reaching argv; one SSH connection per host per client/daemon (ADR-002);
daemon crate stays free of SSH code (constitution VII).

**Scale/Scope**: tens of hosts per owner, ≤ 500 aliases in configs, ≤ 100 sessions per host,
a handful of links per daemon.

## Constitution Check

| Principle | Gate | Status |
|---|---|---|
| I. Server owns the workspace | Helpers on B keep running through link loss and A's restart; records live in A's daemon, sessions in B's | ✅ |
| II. One protocol | All new capability behind `hosts` (009 negotiation); desktop, TUI and CLI use the same RPCs; agents use `divider run --on`; compatibility rules in contracts/rpc.md | ✅ |
| III. Smallest complete change | Relay reused for links (R9); palette component reused for the picker (R8); no new crate; no host wizard, no pinning outside the desktop | ✅ |
| IV. Agent-agnostic | `--on` is a CLI flag any agent can use; no provider tokens; vault keys never forwarded | ✅ |
| V. Test what can break | Parser, classifier, prompt policy, backoff, link forwarding, reports, kill cascade, handover field, e2e over real SSH, UI snapshots/headless | ✅ |
| VI. Lightweight | Links open on demand and close after 10 min idle; backoff to 2 min; `ssh -G` bounded and cached; no output buffered by the relay | ✅ |
| VII. Every machine is a host | SSH/WSL dialing only in `divider-client` (one place), injected into the daemon by `divider-cli`; Windows daemons dial the same way | ✅ |

Post-design re-check: unchanged (design adds no principle conflict). Constitution workflow item
"ask the owner ≥ 3 questions": the owner is reachable only through the integrator; answers were
taken from rounds 4/9/10 and recorded (spec Clarifications, research "Decisions taken while the
owner was away").

## Dependencies

### Spec 009 (protocol v2, relay, handover) — assumed contract

Taken from `.dev/worktrees/009/specs/009-protocol-v2-handover/` (tasks published, not
implemented). 011 implementation starts after 009 is merged; where 009 lands differently, adjust
the listed 011 tasks only:

| Assumption | 011 relies on it in | If 009 differs |
|---|---|---|
| `hello` negotiates `capabilities`; `HelloResult.lineage` | T004, T010, T020, T033 | lineage absent → dedupe and self-link detection fall back to `(host, id)`; T020/T033 adjust |
| `relay.rs`: async client over a stream, id/channel mapping, forwarding table of `instances.md` | T020–T022 | T005 extracts a `Relay::over(stream)` constructor first |
| Handover header takes optional top-level fields (010 adds `vault`); a prepare step before freeze | T029 | 011 adds its own prepare hook |
| Error codes 10–19 (009), 20–29 (010) | T004 (30–32) | renumber in proto only |
| `HANDOVER` (10) answers to send/wait | T020 | — |
| `session.create` with a relayed `parent` refused | T026 | unchanged; 011 adds the opposite case |

### Spec 010 (key vault)

Rules used, nothing changed in 010: projects are `(host, path)` (cross-host helpers never inherit,
010 R12); keys only at session start by the owner (010 FR-009). 011 adds: CLI refuses `--key` with
`--on` (T030), daemon refuses `grants` with `on` and on mapped ids (`KEYS_NOT_FORWARDED`, T020,
T026). If 010 lands after 011, T030 adds its check when `--key` exists; the daemon check needs no
010 types (T020/T026 look for a `grants` key in the raw request params).

## Project Structure

### Documentation (this feature)

```text
specs/011-hosts-attach/
├── spec.md, plan.md, research.md, data-model.md, quickstart.md, tasks.md, analysis.md
├── checklists/requirements.md
└── contracts/ ssh-config.md, hosts.md, client-api.md, rpc.md, cli.md, desktop.md, tui.md
```

### Source Code (repository root)

```text
crates/divider-proto/src/
├── rpc.rs            # capability `hosts`, host.list/host.connect, HostInfo, LinkInfo, RemoteRef,
│                     #   SessionInfo.{remote,origin}, CreateOptions.{on,origin}, ListParams.host,
│                     #   session.detached reason, codes 30–32
└── skill.md          # `--on` paragraph
crates/divider-client/src/
├── sshconfig.rs      # NEW: alias scan with Include (contracts/ssh-config.md)
├── hosts.rs          # hosts() via sshconfig; resolve() with ssh -G; SshTarget
├── problem.rs        # NEW: failure classes + fixtures/ (contracts/hosts.md)
├── askpass.rs        # policy-aware answers, refused-kind record
├── ssh.rs            # Unattended: BatchMode, env
├── bootstrap.rs      # current_exe() as same-platform install source
└── lib.rs            # PromptPolicy, ConnectionState::{SignIn, Reconnecting.next_in}, backoff,
                      #   retry_now, dial(), host_list/host_connect/list_sessions_on, capabilities
crates/divider-core/src/
├── hostlink.rs       # NEW: links over the 009 relay, mapped ids, RemoteHelper, reports, kills
├── server.rs         # routes: host.*, session.list {host}, session.create {on}, parent end cascade
├── daemon.rs         # accepts the dial closure
└── handover.rs       # optional `hosts` field; prepare closes links
crates/divider-cli/src/
├── main.rs           # daemon wiring (dial), `--on`, `hosts` TARGET/--no-resolve, exit 12
├── agent.rs          # run/new --on, wait retry on unreachable, list suffixes, foreground reattach
└── tui/{app,view,keys}.rs  # attach picker (^B a), ^B R, host marks, remote rows
crates/divider-desktop/src/
├── hostprefs.rs      # NEW: hosts.json (pins, recency, cache)
├── remote.rs         # watcher with policy + backoff, HostEvent::State, retry/sign-in commands
├── roster.rs         # HostState (replaces HostLink), cached rows, remote rows + dedupe, counts
└── ui/
    ├── hosts_view.rs # NEW: Hosts view + attach picker (moved out of workspace.rs)
    ├── workspace.rs  # startup policy, last_used stamping, status line, sign-in flow
    ├── palette_view.rs  # host rows with state; Enter → picker
    └── pane.rs       # header "Sign in" button, link-detached phrase
crates/divider-cli/tests/e2e.rs          # `hosts` test: two homes, real link
docs/decisions.md                         # ADR-022
```

**Structure Decision**: SSH knowledge stays in `divider-client`; the daemon receives a dial
closure from `divider-cli` (the only crate that links both). The desktop keeps direct connections;
the TUI and agents use daemon links.

## Complexity Tracking

| Item | Why needed | Simpler alternative rejected because |
|---|---|---|
| Daemon host links (on top of the 009 relay) | Round 9 #8: A's daemon reaches B itself; the TUI on a server has no other credentials | CLI dialing B (helper relation lives nowhere, prompts in agent terminals); desktop relaying (works only while connected) |
| Four prompt policies | CLI must keep prompting, desktop owner actions prompt once, background never, daemons in batch mode | One "background" flag (cannot express batch mode nor first-attempt-only prompting) |
| Cached session list in `hosts.json` | FR-011 dimmed cached sessions while offline | Showing nothing for offline hosts (herdr pattern the owner asked for) |

## Risks

1. **009 drift**: relay/handover APIs may differ from the published documents; dependency table
   above names the affected tasks.
2. **Owner keys on servers**: cross-host helpers from the VPS need a key on the VPS that reaches
   B without a prompt; many owners keep keys only on their laptop. The failure is explicit (exit
   12 + fix), but the feature may be unusable from the VPS until the owner adds a key or an
   `IdentityAgent`.
3. **stderr matching**: OpenSSH wording differs across versions and Win32-OpenSSH; unknown text
   falls back to a transient "error" with `divider connect <host>` as fix (never wrong, sometimes
   vague). Fixtures cover OpenSSH 9.x (Linux, macOS) and Win32-OpenSSH 9.x.
4. **Orphans on B**: if A's daemon dies without a handover, helpers on B keep running (labelled
   with `origin`); the owner ends them on B.
5. **Different platforms**: `run --on` to a host of another platform without A's build installed
   fails until the desktop connects there once.
6. **Missed intermediate reports**: during link loss only the final state is reported.
7. **`Match exec` configs** show no targets (by design, to avoid running the owner's commands).
