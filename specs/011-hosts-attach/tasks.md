# Tasks: Hosts, Attaching Existing Sessions, Cross-Host Helpers

**Input**: `specs/011-hosts-attach/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required (constitution V: parser, security-relevant policy, protocol,
reconnect/resume, UI via headless tests and `insta`). Windows-only code: compile + clippy via
`scripts/xwin.sh`. Prerequisite: spec 009 merged (plan.md "Dependencies").

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = different file, no dependency on an
unfinished task. Field rules are cited as `data-model.md Entity.field`.

## Phase 1: Setup

- [X] T001 Confirm preconditions: spec 009 merged (relay, `HelloResult.{capabilities,lineage}`,
  handover header with optional fields); note any drift against plan.md "Dependencies" in
  research.md R14 ("R14 check against the merged code"); no new dependency needed — `Cargo.toml`
  (workspace, read only).
- [X] T002 [P] Capture stderr fixtures, one file per row of contracts/hosts.md "Failure classes",
  from OpenSSH 9.x on Linux (dev VPS, throwaway sshd and unroutable/invalid aliases) and from
  Win32-OpenSSH 9.x texts (documented upstream messages), named `<row>-<platform>.txt` —
  `crates/divider-client/src/problem/fixtures/`.

## Phase 2: Foundational (blocks every story)

- [X] T003 [P] Alias scanner per contracts/ssh-config.md (lines, quotes, `=`, `Host` patterns,
  `Match` + `exec` detection, `Include` with `${VAR}`/`%d`/`%u`/`~`/relative/wildcards, depth,
  cycles, limits) producing `data-model.md SshConfigScan.aliases`, `SshConfigScan.files`,
  `SshConfigScan.match_exec`; tests: the contract fixture (SC-001 exact list), CRLF/BOM, missing
  include, depth 17, cycle, 500-alias timing < 50 ms — `crates/divider-client/src/sshconfig.rs`.
- [X] T004 [P] Protocol: capability `hosts`; methods `host.list`, `host.connect`; types
  `HostInfo` (`data-model.md HostInfo.kind`, `HostInfo.target`), `LinkInfo` (`data-model.md
  LinkInfo.state`, `LinkInfo.attempt`, `LinkInfo.next_in_ms`, `LinkInfo.problem`), `RemoteRef` (`data-model.md
  RemoteRef.host`, `RemoteRef.id`, `RemoteRef.lineage`, `RemoteRef.reachable`);
  `SessionInfo.remote`, `SessionInfo.origin` (`data-model.md SessionInfo.origin` ≤ 128);
  `CreateOptions.on` (`data-model.md CreateOptions.on` ≤ 255 bytes) and `CreateOptions.origin`;
  `ListParams.host` (`data-model.md ListParams.host`); `session.detached` `reason`; codes 30–32;
  wire types `Problem`/`ProblemClass`/`SignInKind` (re-exported by the client, R14 check);
  tests: 009/v1 JSON decodes unchanged, new fields omitted when unset — `crates/divider-proto/src/rpc.rs`.
- [X] T005 [P] Relay over any stream: `Relay::over(read, write, …)` constructor used by the
  instance discovery (`Relay::connect` dials `ipc::connect` then calls it) and a *link mode* for
  host links (ids from a per-host table, no automatic listing, `reason: "link"` on loss — R14
  check); test with an in-memory duplex — `crates/divider-core/src/relay.rs`.
- [X] T006 [P] Failure classifier per contracts/hosts.md (rows evaluated in order) producing
  `data-model.md Problem.class`, `Problem.kind`, `Problem.fatal`, `Problem.message` (sanitised,
  ≤ 300 chars), `Problem.fix` (non-empty); tests over every T002 fixture (SC-007) —
  `crates/divider-client/src/problem.rs`.
- [X] T007 Prompt policy: `ConnectOptions.prompts` (`data-model.md PromptPolicy`), askpass answers
  by policy and records the refused kind, `Error::SignIn` (`data-model.md SignInKind`),
  `ConnectionState::SignIn` and `data-model.md ConnectionState.Reconnecting` (`next_in`), supervisor backoff 250 ms → 1 s doubling →
  120 s with reset, stop on fatal problems, `Client::retry_now(policy)`; `Initial` → `Never` after
  the first success; tests with the fake `ssh` of `lib.rs` tests: password prompt under `Never`
  with and without cache, 2FA never cached, host-key prompt refused, retry schedule, retry_now —
  `crates/divider-client/src/lib.rs`, `crates/divider-client/src/askpass.rs`.
- [X] T008 `Unattended`: `BatchMode=yes`, no `SSH_ASKPASS*`, `SSH_AUTH_SOCK` removed; public
  `dial(opts)` returning the raw stream after `DIVIDER1 PROXY` (rejects other policies);
  bootstrap streams `current_exe()` when the bundle lacks the reported platform and it equals
  ours; tests: argv/env of the fake ssh, dial against the fake host, install source choice —
  `crates/divider-client/src/ssh.rs`, `crates/divider-client/src/lib.rs`,
  `crates/divider-client/src/bootstrap.rs`.
- [X] T009 `hosts()` from `SshConfigScan.aliases` (spec 006 order and `ssh:` rule kept);
  `resolve()` running `ssh -G` (3 s, ≤ 4 concurrent, cache keyed by `SshConfigScan.files`, none
  when `SshConfigScan.match_exec`) into `data-model.md SshTarget.hostname`, `SshTarget.port`
  (22 default), `SshTarget.user`, `SshTarget.proxy_jump`, `SshTarget.proxy_command`; `Display`;
  `ssh_config_uses_match_exec()`; tests with a fake `ssh -G` (values, `none`, failure, timeout,
  Match exec skip) — `crates/divider-client/src/hosts.rs`.
- [X] T010 Client RPC helpers: `capabilities()`, `lineage()`, `host_list()`, `host_connect()`,
  `list_sessions_on()`, `CreateOptions.on` guard (`HOSTS_UNSUPPORTED` without the capability) —
  `crates/divider-client/src/lib.rs`.

**Checkpoint**: client, proto and relay ready; stories can start (US1/US2 desktop work in
parallel with US3/US4 daemon work).

## Phase 3: US1 — A complete, honest host list (P1)

Goal: the desktop lists every host with its effective target. Independent test: spec US1.

- [X] T011 [US1] Hosts view replacing `open_hosts_dialog`: overlay per contracts/desktop.md (this
  computer/WSL and SSH config sections, two-line rows, target line filled asynchronously from
  `resolve`, filter, keyboard, Match exec footer, address field + Connect; "New terminal" and the
  existing "Reopen" kept until T023); headless test: fixture config → rows and targets, no
  connection started by opening — `crates/divider-desktop/src/ui/hosts_view.rs`,
  `crates/divider-desktop/src/ui/workspace.rs`.

## Phase 4: US2 — Hosts connect quietly and say what is wrong (P1)

Goal: quiet startup, badges, sign in, backoff, pinning. Independent test: spec US2.

- [X] T012 [P] [US2] `hosts.json` load/save (atomic, ≤ 10 s debounce + exit) with
  `data-model.md HostPrefs.version`, `HostPrefs.hosts` (≤ 500, oldest unpinned dropped),
  `HostPrefs.pinned`, `HostPrefs.last_used_ms`, `HostPrefs.cache` (pinned or recent only),
  `HostPrefs.cache.sessions` (≤ 200, `data-model.md CachedSession` fields only); recent set
  (14 days, ≤ 10, not pinned); tests: round trip, bad file → empty, limits, recent set —
  `crates/divider-desktop/src/hostprefs.rs`.
- [X] T013 [US2] `HostState` replaces `HostLink` (`data-model.md HostState` transitions;
  `HostState.Reconnecting` vs `HostState.Offline` by "connected this run", their `attempt`/
  `next_at_ms`; `HostState.SignIn` `kind`/`fix`; `HostState.Error` `next_at_ms: None` = fatal);
  cached rows (`data-model.md Row.cached`: dashed ring, recency floor, group Idle, never the last
  mark); counts by problem for the status line; tests — `crates/divider-desktop/src/roster.rs`.
- [X] T014 [US2] Watcher: connects with the given policy (`Never` background, `Initial` owner
  action), maps `ConnectionState`/first-connect errors through `problem()` into
  `HostEvent::State`, uses the client backoff (no fixed 30 s), handles `retry_now` commands
  ("Sign in" = `Initial`, "Retry now" = `Never`), feeds session lists to the prefs cache —
  `crates/divider-desktop/src/remote.rs`.
- [X] T015 [US2] Startup policy (contracts/hosts.md: local, pinned, recent, policy `Never`);
  `last_used_ms` stamped on new/attach/open; owner actions on a host in `SignIn` call
  `retry_now(Initial)`; status line problem counts and click → Hosts view —
  `crates/divider-desktop/src/ui/workspace.rs`.
- [X] T016 [US2] Hosts view: Pinned, Recent and "Not in ssh config" sections, pin toggle (writes
  prefs), state marks and labels per research R17 / contracts/hosts.md "States shown", Sign in /
  Retry now / Copy fix (clipboard of `Problem.fix`), "…" overflow —
  `crates/divider-desktop/src/ui/hosts_view.rs`.
- [X] T017 [P] [US2] Pane header phrases from `HostState` with a "Sign in" button in `SignIn`;
  palette host rows with state mark and label — `crates/divider-desktop/src/ui/pane.rs`,
  `crates/divider-desktop/src/ui/palette_view.rs`.
- [X] T018 [US2] Headless tests (as model tests in `hosts_flow.rs`, research decision 13): startup with four pinned fake hosts (key ok, password, 2FA,
  unreachable) → zero prompter calls before an owner action and final badges (SC-002); "Sign in"
  prompts exactly once and connects; offline host shows cached rows dimmed; unpin affects only the
  next start; contrast of new labels via the `glass.rs` test helpers —
  `crates/divider-desktop/src/ui/hosts_view.rs` (tests module).
- [X] T019 [P] [US2] TUI own connection: policy `Initial`; `^B R` → `retry_now(Initial)`; chip
  texts `sign in needed (^B R)` and `reconnecting (n) · 40s`; key map/hint updates; `insta`
  snapshots — `crates/divider-cli/src/tui/app.rs`, `crates/divider-cli/src/tui/keys.rs`,
  `crates/divider-cli/src/tui/view.rs`.

## Phase 5: US3 — Attach to an existing session on any host (P1)

Goal: one-click attach (desktop) and the TUI picker through the daemon. Independent test: spec US3.

- [X] T020 [US3] Daemon host links: `data-model.md HostLink.host` (one per host), `HostLink.state`
  (on demand, backoff, fatal stop until a new request), `HostLink.lineage`, `HostLink.last_used`
  (10 min idle close), hello `divider-link/<version>`; mapped ids per `data-model.md Mapped id`
  (stable for the daemon's life; lineage change → fresh ids),
  `host.list` (daemon machine's `hosts()` + `resolve()` ≤ 3 s + `LinkInfo` from `problem()`),
  `host.connect`, `session.list {host}` (own sessions of the far daemon, excluding its `remote`
  ones, `RemoteRef` set), forwarding of requests on mapped ids per contracts/rpc.md (grants →
  `KEYS_NOT_FORWARDED`, 10 s reconnect → `HOST_UNREACHABLE`, far `HANDOVER` retried after redial),
  `session.detached {reason: "link"}` on link loss, self-lineage link closed —
  `crates/divider-core/src/hostlink.rs`, `crates/divider-core/src/server.rs`.
- [X] T021 [US3] Dial injection: `daemon::run` takes `Option<Dial>`; `divider daemon` passes a
  closure over `divider_client::dial` with `PromptPolicy::Unattended`, the daemon machine's
  `ssh` and `HostAddress` parsing (no leading `-`) — `crates/divider-core/src/daemon.rs`,
  `crates/divider-cli/src/main.rs`.
- [X] T022 [US3] Core tests with two in-process daemons and an in-memory dial: `session.list
  {host}` mapping, attach + input through the link, link dropped → `session.detached {reason}` →
  reattach by the same id with exact resume (FR-014), redial to a far daemon with the same lineage
  keeps every mapped id (FR-024, the 009 handover case), `host.list` states for a failing dial per
  problem class, grants refused, self-link → local — `crates/divider-core/src/hostlink/tests.rs`.
- [X] T023 [US3] Desktop attach picker (gpui-kit `Command`, contracts/desktop.md "Attach picker"):
  groups, "open elsewhere"/"open", filter, Enter → `open_row`, "Open all detached" (replaces
  "Reopen", removed from rows), connecting/problem states in place, opened from Hosts view, palette
  Hosts Enter and cached rows (connect `Initial`, preselect, "has ended" notification) —
  `crates/divider-desktop/src/ui/hosts_view.rs`, `crates/divider-desktop/src/ui/palette_view.rs`,
  `crates/divider-desktop/src/ui/workspace.rs`.
- [X] T024 [P] [US3] TUI attach picker (`^B a`, two steps per contracts/tui.md, 2 s refresh,
  `host.connect`, fix line for sign-in, `HOST:` space prefix, pane title ` · on HOST`,
  link-detached phrase and reattach); `insta` snapshots of both steps and every host state —
  `crates/divider-cli/src/tui/app.rs`, `crates/divider-cli/src/tui/view.rs`,
  `crates/divider-cli/src/tui/keys.rs`.
- [X] T025 [US3] Desktop headless tests (model tests, decision 13): picker lists and orders sessions, click opens a pane,
  second click focuses it (SC-004), "Open all detached", non-connected host shows progress then
  the list — `crates/divider-desktop/src/ui/hosts_view.rs` (tests module).

## Phase 6: US4 — An agent starts a helper on another host (P2)

Goal: `run --on` with spec 004 semantics. Independent test: spec US4.

- [X] T026 [US4] `session.create {on}` in the order of contracts/rpc.md (local short-cut, grants →
  `KEYS_NOT_FORWARDED`, `RemoteHelper.parent` must be local, name unused on this daemon, link
  deadline 60 s → `HOST_UNREACHABLE` with `LinkInfo`, forward without parent/grants, `origin` per
  `data-model.md SessionInfo.origin` only to `hosts` daemons); record `data-model.md
  RemoteHelper.local`, `RemoteHelper.parent`, `RemoteHelper.outlive`, `RemoteHelper.report`; far
  side: accept `data-model.md CreateOptions.origin` only from `divider-link/` connections, sanitised —
  `crates/divider-core/src/hostlink.rs`, `crates/divider-core/src/server.rs`.
- [X] T027 [US4] Helper life: link-level `status.subscribe`; `data-model.md RemoteHelper.info`
  refreshed from far events (`RemoteHelper.host`, `RemoteHelper.lineage`, `RemoteHelper.remote`
  locate it); reports through the spec 004 builder with `host` attribute (screen via forwarded
  `session.read`), `data-model.md RemoteHelper.last_reported`; parent end → forwarded kills,
  `data-model.md RemoteHelper.kill_pending` retried on
  reconnect; link loss → `RemoteRef.reachable = false`, pending waits `HOST_UNREACHABLE`; reconnect
  → at most one report per helper; `wait --children` support —
  `crates/divider-core/src/hostlink.rs`, `crates/divider-core/src/session/agent.rs`,
  `crates/divider-core/src/server.rs`.
- [X] T028 [US4] Core tests (two in-process daemons): helper listed under parent with `remote`;
  far `origin` set; report text with `host` and local reply hints (sanitised far text); parent end
  kills within 5 s; outlive survives; link down at parent end → killed after restore; link down
  while the helper finishes → exactly one report after restore (SC-006); name taken on either
  side — `crates/divider-core/src/hostlink/tests.rs`.
- [X] T029 [US4] Handover: optional `hosts` field (`data-model.md` "Handover state") written and
  read; prepare closes links (kill + reap `ssh`); after resume links redial on demand and helpers
  keep ids; round-trip test and an in-process freeze/resume test —
  `crates/divider-core/src/handover.rs`, `crates/divider-core/src/hostlink.rs`.
- [X] T030 [US4] CLI: `--on` for `run`/`new` (serving daemon rule, no cwd unless `--cwd`, `--bg`
  output, JSON `remote`), `--key` + `--on` → exit 2 before sending, exit 12 `unreachable` with
  state and fix, foreground reattach on link detach, `wait` retry every 5 s on
  `HOST_UNREACHABLE`, `list` suffixes (`· on HOST`, `· from ORIGIN` from `data-model.md SessionInfo.origin`); tests of argument handling and output formatting —
  `crates/divider-cli/src/agent.rs`, `crates/divider-cli/src/main.rs`.
- [X] T031 [P] [US4] Agent manual paragraph (contracts/cli.md); the spec 004 test keeps the
  manual < 8 KB and its commands valid — `crates/divider-proto/src/skill.md`.
- [X] T032 [US4] E2E `hosts` through the throwaway sshd with homes `a` and `b` (quickstart §1):
  run --on, list tree, origin on b, report, read/send/wait, parent end, outlive, link `ssh` killed
  60 s (SC-005, SC-006), `--key` refusal — `crates/divider-cli/tests/e2e.rs`,
  `crates/divider-cli/tests/sshd/mod.rs`.
- [X] T033 [P] [US4] Desktop: rows with `data-model.md Row.remote` labelled "B via A"; hidden when
  a watched host has the same lineage and lists the id (research R16); opening such a row attaches
  through A when B is not connected; "from ORIGIN" on rows, pane header and picker rows
  (`data-model.md SessionInfo.origin`); tests — `crates/divider-desktop/src/roster.rs`,
  `crates/divider-desktop/src/ui/pane.rs`.
- [X] T034 [P] [US4] TUI: cross-host helpers under their parent with ` @HOST`, `◌` +
  `unreachable` when `data-model.md RemoteRef.reachable` is false; ` ← ORIGIN` for sessions with
  `SessionInfo.origin` in sidebar, pickers and pane title; snapshots —
  `crates/divider-cli/src/tui/view.rs`.

## Phase 7: US5 — Host details for scripts and agents (P3)

- [X] T035 [US5] `divider hosts`: TARGET column, `--json` items with `target`, `--no-resolve`,
  Match exec line (contracts/hosts.md); tests of table and JSON with a fake `ssh -G` —
  `crates/divider-cli/src/main.rs`.

## Phase 8: Polish & cross-cutting

- [X] T036 Docs: spec 006 `contracts/desktop.md` gets a pointer that "Reopen" and the Hosts dialog
  are superseded by spec 011; `docs/decisions.md` M2 status line for 011 after merge —
  `specs/006-local-host/contracts/desktop.md`, `docs/decisions.md`.
- [X] T037 Verify: `cargo fmt --check`, `cargo clippy -- -D warnings` (Linux and
  `scripts/xwin.sh`), tests of every touched crate, quickstart §1 —
  (no file).
- [X] T038 Owner artifacts: Windows desktop/CLI and macOS builds per the existing artifact
  scripts; quickstart §2–§4 checked for exact commands — `artifacts/` (gitignored),
  `specs/011-hosts-attach/quickstart.md`.

## Dependencies

- Phase 2 blocks everything. Within it: T007 before T008; T003 before T009; T004 before T010.
- US1 (T011) → US2 (T012–T019; T016 extends T011's view).
- US3: T020 → T021 → T022; T023 needs T011 and T014; T024 needs T020/T021.
- US4 needs T020/T021 (links): T026 → T027 → T028; T029 after T026; T030 after T026; T032 after
  T027 and T030; T033/T034 need T004 only.
- US5 (T035) needs T009 only.
- Polish last.

## Parallel examples

- After Phase 2: desktop track (T011 → T012–T018) beside daemon track (T020–T022 → T026–T029).
- In US2: T012, T017, T019 together. In US3: T024 beside T023. In US4: T031, T033, T034 beside T027.

## Implementation strategy

MVP = Phases 1–4 (honest list, quiet startup, badges, sign in) — usable on the owner's PC without
any daemon change. Then US3 (attach, links), then US4 (cross-host helpers), then US5 and polish.
Commit at phase boundaries (`feat(011): …`).
