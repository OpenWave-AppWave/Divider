# Tasks: Port Forwarding

**Input**: `specs/018-port-forwarding/` — plan.md, spec.md, research.md, data-model.md,
contracts/, quickstart.md. **Tests**: required (constitution V: parsers, concurrency, security,
protocol encoding, reconnect); each task lists its tests. Windows-only code: compile + clippy via
`scripts/xwin.sh`; macOS-only code: `cargo check --target aarch64-apple-darwin -p divider-core`
where the toolchain allows, otherwise owner-verified (quickstart §4). Prerequisite: spec 009
merged (streams, capabilities, lineage, handover, relay) — it is on `main`.

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = different file, no dependency on an
unfinished task.

## Phase 1: Setup

- [x] T001 Dependencies: `divider-core` gains `listeners = "0.6"` under
  `[target.'cfg(target_os = "macos")'.dependencies]` and windows-sys features
  `Win32_NetworkManagement_IpHelper`, `Win32_Networking_WinSock`; `divider-client` gains
  `socket2` (the version already in Cargo.lock, features `all`); run `cargo deny check licenses` —
  `crates/divider-core/Cargo.toml`, `crates/divider-client/Cargo.toml`.

## Phase 2: Foundational (blocks every story)

- [x] T002 [P] Protocol: `capability::PORTS`, method/notification constants, `STREAM_PORT_CONNECT`,
  `PORT_WINDOW`, `MAX_PORT_STREAMS`, `PortInfo` (+ `PortState`, `Attribution`, reason strings),
  `PortsListParams/Result`, `PortsSnapshot`, `PortsChanged`, `PortsRemoved`, `PortConnectParams`,
  codes `PORTS_UNSUPPORTED = 80`, `LOCAL_PORT_UNAVAILABLE = 81`, `PORT_SCAN_FAILED = 82`; tests:
  round trips, optional fields omitted, unknown fields ignored, `all` default false —
  `crates/divider-proto/src/ports.rs`, `crates/divider-proto/src/rpc.rs`.
- [x] T003 [P] URL scanner: escape skipper state machine, 2 KiB line buffer, URL parser, host
  acceptance (incl. host name injection for tests), normaliser, per-session hint list (newest per
  port, ≤ 16); tests: every example in contracts/detection.md "URL hints", escape sequence split
  across chunks, URL split across chunks, OSC 8 hyperlink around a URL, 3 KiB line, CRLF —
  `crates/divider-core/src/ports/url.rs`.
- [x] T004 [P] Linux scan: parse `/proc/net/tcp{,6}` text (LISTEN only; IPv4 little-endian words,
  IPv6 four words, v4-mapped) into `(address, port, uid, inode)`; ephemeral range from
  `/proc/sys/net/ipv4/ip_local_port_range`; `Source` trait (`scan() -> Result<Vec<Socket>>`) with
  a fixture implementation for tests; tests: captured fixtures (incl. 1,000 non-listening lines),
  malformed lines skipped, range parsing — `crates/divider-core/src/ports/scan/linux.rs`,
  `crates/divider-core/src/ports/scan/mod.rs`.
- [x] T005 Linux attribution: own-uid `/proc/<pid>/fd` walk for new inodes (newest pid first,
  stop when found, ≤ 64 per scan), `getsid`, parent chain from `/proc/<pid>/stat` (parse after the
  last `)`), environment marker (`DIVIDER_SESSION` + `DIVIDER_SOCKET` only, buffer dropped), `comm`;
  `Owner::{Session, Outside, Foreign}`; inputs: session program pids, own/inherited endpoint
  paths, relay endpoint map (empty until T031); tests with real children: program leader,
  grandchild, `setsid` grandchild with env kept, double-forked daemon with env, env cleared →
  outside, process outside any session → outside, foreign uid via fixture —
  `crates/divider-core/src/ports/attribution.rs` (depends on T004).
- [x] T006 Ports table: entries from scans + hints, session preference, `url` choice,
  eligibility table (fake clock), announced expiry (60 s), `new` re-evaluation, change detection,
  250 ms per-port coalescing, subscriber registry with snapshot-then-changes under one lock,
  poller only while subscribed, back-off (> 50 ms doubles to 5 s, recovers), immediate scan on a
  new hint (≤ 1 extra per 250 ms), exclusion of the daemon's own sockets (`/proc/self/fd`;
  spec 010 key proxies), table cap 4,096, `last_error`; tests: eligibility rows, announced →
  listening → removed, hint for an already listening port → no `announced` phase, two listeners
  on one port, own listener never listed, coalescing, back-off with a slow fixture source, no
  polling without subscribers — `crates/divider-core/src/ports/mod.rs` (depends on T003–T005).
- [x] T007 Server wiring: announce `ports` with `streams`; `ports.list` (on-demand scan when no
  poller; `PORT_SCAN_FAILED`), `ports.subscribe`/`unsubscribe` (connection end unsubscribes);
  feed every session's output to its `UrlScanner` (after probe removal) and drop hints when a
  session is removed; never send `ports.*` to connections without the capability; tests: in-process
  daemon — subscribe gets snapshot then a change when a test server starts in a session; protocol-1
  connection sees nothing; list `all` filter — `crates/divider-core/src/server.rs`,
  `crates/divider-core/src/session.rs` (depends on T006).
- [x] T008 `port.connect` opener: params validation, allowed targets (loopback or a current
  listener address of the port), target order, 3 s total connect budget, acceptance with 1 MiB
  credit, pumps within credit, FIN ↔ END with `shutdown(Write)`, errors ↔ ERROR, CANCEL closes, ≤ 256
  per connection, port owned only by the daemon refused; register the kind; tests: echo through a
  stream, half-close both ways, server on `::1` only and on `127.0.0.1` only, refused port
  message, non-listener address refused, daemon-owned port refused, 257th stream refused, cancel
  mid-transfer closes the socket — `crates/divider-core/src/ports/connect.rs`,
  `crates/divider-core/src/server.rs` (depends on T006).
- [x] T009 [P] Client API: `list_ports`, `subscribe_ports` (`PortFeed` re-subscribing after
  reconnect, as `StatusFeed`), `connect_port`; `PORTS_UNSUPPORTED` without a request when `ports`
  or `streams` is missing; tests against the in-process daemon incl. a capability-masked daemon —
  `crates/divider-client/src/ports/mod.rs` (depends on T002).
- [x] T010 [P] Local listeners: `bind_local` candidates (same, +1…, privileged +8000…, 100, then
  0), wildcard probe, both loopback families on one number, IPv6-absent fallback, platform socket
  options via `socket2`, `Exact` → 81 with the OS reason; tests (Linux): free, taken on v4, taken
  on v6 only, wildcard listener elsewhere, privileged start on Linux, Exact busy, TIME_WAIT left
  by a previous own listener does not push the port — `crates/divider-client/src/ports/local.rs`.
- [x] T011 Forwarder: feed task, reconcile (first snapshot silent), Changed/Removed rules,
  stopped marks keyed `(port, pid, session)`, cap 20 with Paused/Resumed, switch semantics
  (`set_auto(true)` silent), notify rule (announced → notified once when listening), kinds
  Remote/Local/Wsl (direct probe 300 ms), accept loop with ≤ 10 s wait for `Connected` (≤ 64
  waiting), pumps, connection counts, events, `close()`; tests per contracts/client-api.md
  "Tests" plus the notify rule — `crates/divider-client/src/ports/forward.rs` (depends on T009, T010).

**Checkpoint**: a client library can list, watch and forward host ports on Linux hosts.

## Phase 3: User Story 1 — dev server → notification → Open (P1) 🎯 MVP

- [x] T012 [P] [US1] Setting `ports_auto_forward` (serde default true) and its palette toggle
  wording; tests: old `desktop.json` → true, round trip — `crates/divider-desktop/src/settings.rs`.
- [x] T013 [US1] Forwarder per watched host: create after the host's first connect with
  `HostKind` from the address, close on host removal/exit, relay `ForwardEvent`s into the
  workspace — `crates/divider-desktop/src/remote.rs`, `crates/divider-desktop/src/ui/workspace.rs`
  (depends on T011).
- [x] T014 [US1] Notifications: texts per contracts/desktop.md table, 1 s grouping per host,
  `.action("Open")` + `.autohide(true)`, Open → URL opener (injected for tests) then dismiss,
  dismiss on port removal, "Show ports" placeholder action wired in T019; tests (headless): text
  table, grouping with a fake clock, recording opener gets exactly one call per click and zero
  for a scripted run without clicks (SC-002) — `crates/divider-desktop/src/ui/workspace.rs`
  (depends on T013).
- [x] T015 [US1] e2e through the throwaway sshd: session starts `python3 -m http.server` → a
  `Forwarder` (library level) forwards within 3 s; a session printing a Vite-style URL forwards
  within 1 s before listening; fetch through `localhost` works for a `::1`-only server — 
  `crates/divider-cli/tests/e2e.rs` (depends on T011).

## Phase 4: User Story 2 — continuity across reconnects and handover (P1)

- [x] T016 [US2] Handover: `Header.ports` (`#[serde(default)]`) written by A (listeners, hints,
  announcements), decoded by `--check-handover`, restored by B; B's first scan keeps known
  identities (same `first_seen_ms`, owner); tests: header round trip, header without `ports`
  (older A) → empty, restored table equals the original's `PortInfo`s —
  `crates/divider-core/src/handover.rs`, `crates/divider-core/src/ports/mod.rs` (depends on T006).
- [x] T017 [US2] e2e: forward open with a long download and an idle keep-alive connection; kill
  the SSH connection → connections closed, listener kept, a request during the outage succeeds
  after reconnect; then a real handover (second build) → same local port, no `Started {notify}`
  event, fetch within 5 s (SC-004) — `crates/divider-cli/tests/e2e.rs` (depends on T011, T016).

## Phase 5: User Story 3 — Ports view and manual forwards (P2)

- [x] T018 [P] [US3] Ports view overlay: filter, per-host groups, rows (two lines, marks, state
  phrases), Other listeners collapsed, actions (Open, Copy URL, Stop/Forward), keyboard, host
  problem lines, footer "Forward a port…" (parse `3000` / `3000:9000`, inline errors) and the
  switch; tests (headless): rows from a fixed list, filter, parsing, inline error texts —
  `crates/divider-desktop/src/ui/ports_view.rs` (depends on T013).
- [x] T019 [US3] Entry points: palette "Ports…" and the switch command, status line `· n port(s)`,
  notification "Show ports", pane header links (≤ 2, `+n`, tooltip) — 
  `crates/divider-desktop/src/ui/workspace.rs`, `crates/divider-desktop/src/ui/pane.rs` (depends on T018).
- [x] T020 [US3] Manual forward persistence: read `desktop-ports` after a host connects and
  restore (`Exact`/`Same`), rewrite on every manual change; failure notification; tests: layout
  value round trip, restore order — `crates/divider-desktop/src/remote.rs` (depends on T013).

## Phase 6: User Story 4 — noise control (P2)

- [x] T021 [US4] Noise matrix (daemon): fixture foreign listener, real outside process, session
  test binding port 0 (ephemeral), sub-2 s listener, URL claim on a foreign port → only the claim
  and the dev server are `auto` (SC-005) — `crates/divider-core/src/ports/tests.rs` (depends on T007).
- [x] T022 [US4] Noise matrix (client): first snapshot of 5 ports → no `notify`; 3 ports within
  1 s → one grouped notification (desktop test); 21st eligible port → Paused, listed not forwarded
  — `crates/divider-client/src/ports/forward.rs` tests, `crates/divider-desktop/src/ui/workspace.rs`
  tests (depends on T011, T014).

## Phase 7: User Story 5 — CLI (P3)

- [x] T023 [P] [US5] `divider ports [--all] [--host]`: table (columns, NOTE texts, empty
  messages), JSON when piped, errors (`ports_unsupported`, scan failure) — `crates/divider-cli/src/ports.rs`,
  `crates/divider-cli/src/main.rs` (depends on T009).
- [x] T024 [US5] `divider forward [--host] [--auto] [PORT[:LOCAL]]...`: argument parsing, usage
  errors (none given, `local`), lines per contracts/cli.md, `[divider] reconnecting…` from the
  client state, Ctrl+C → close and exit 0, 81 → exit 1 — `crates/divider-cli/src/ports.rs`
  (depends on T011, T023).
- [x] T025 [US5] CLI tests: e2e (sshd) table/JSON/`--all`, forward round trip, mapping line,
  `PORT:LOCAL` busy, `--auto` `+`/`-` lines, older daemon text; local: `--host local` refused —
  `crates/divider-cli/tests/e2e.rs`, `crates/divider-cli/tests/local.rs` (depends on T024).

## Phase 8: User Story 6 — TUI (P3)

- [x] T026 [US6] Ports list overlay, chip `n ports`, prefix `P`, hint bar entry, keys (Enter →
  goto session, `y` → OSC 52, Tab, Esc), live updates keeping the selection, unsupported text —
  `crates/divider-cli/src/tui/app.rs`, `crates/divider-cli/src/tui/view.rs`,
  `crates/divider-cli/src/tui/keys.rs` (depends on T009).
- [x] T027 [US6] `insta` snapshots and key tests per contracts/tui.md —
  `crates/divider-cli/src/tui/view/tests.rs` (depends on T026).

## Phase 9: Other host platforms and relay attribution

- [x] T028 [P] macOS source: `listeners::get_all()` adapter (TCP, pid, name), uid and ppid via
  `proc_pidinfo(PROC_PIDTBSDINFO)`, ephemeral range via `sysctlbyname`, 2 s interval; tests on a
  captured sample (cfg-independent mapping function) — `crates/divider-core/src/ports/scan/macos.rs`,
  `crates/divider-core/src/ports/attribution.rs` (depends on T006).
- [x] T029 [P] Windows source: `GetExtendedTcpTable` v4/v6 (buffer sizing loop), ports in
  network byte order, `IsProcessInJob` against session jobs, Toolhelp parent chain with creation
  time check, image name; tests: row decoding on a captured buffer (cfg-independent decoder);
  xwin clippy — `crates/divider-core/src/ports/scan/windows.rs`,
  `crates/divider-core/src/ports/attribution.rs` (depends on T006).
- [x] T030 Relay attribution (Linux): map `DIVIDER_SOCKET` of a relayed instance's endpoint to
  the relay's local id for the foreign `DIVIDER_SESSION`; test with two in-process daemons where a
  session of the relayed one runs a server → attributed to the mapped local id —
  `crates/divider-core/src/relay.rs`, `crates/divider-core/src/ports/attribution.rs` (depends on T005).

## Phase 10: Polish & cross-cutting

- [x] T031 [P] Long tests (ignored): 100 MB through a forward while a visible terminal echoes —
  echo latency within +10 % (SC-006); scan cost with 200 listeners and 1,000 connections (< 1 %
  CPU over 60 s, < 2 MB table memory; SC-003) — `crates/divider-cli/tests/e2e.rs`,
  `crates/divider-core/src/ports/tests.rs`. *Status (020 release gate, 2026-12-06): SC-006 echo
  median 2.15 ms quiet → 2.48 ms during a 100 MiB download through a forward over the local sshd
  (+0.33 ms, debug build; within the 1 ms noise allowance asserted in release). SC-003 first
  missed (1.18 % of a core in release: the kernel formats every socket into `/proc/net/tcp`,
  7.6 ms per scan); the Linux source now asks `sock_diag` netlink for LISTEN sockets only (R1),
  `/proc` stays the fallback: 0.22 % of a core over 60 s, RSS +456 KiB.*
- [x] T032 [P] DESIGN.md "Components": Ports view row and pane-header port link (words and
  metrics from contracts/desktop.md); docs/decisions.md M2 status line once merged — `DESIGN.md`,
  `docs/decisions.md`.
- [ ] T033 Run quickstart §1 (fmt, clippy Linux + `scripts/xwin.sh clippy`, the listed tests);
  build `artifacts/018/` (desktop `.exe`, `divider.exe`, Linux musl) and a second build for the
  handover row — repository root. **Checks done on the branch** (fmt, clippy Linux, Windows and
  macOS `aarch64` for core/client, tests); the artifacts are built with the 020 release.

## Dependencies & Execution Order

- Setup → Foundational (T002–T011) → stories. Within Foundational: T002, T003, T004, T010 in
  parallel; T005 after T004; T006 after T003–T005; T007, T008 after T006; T009 after T002; T011
  after T009 + T010.
- US1 (T012–T015) needs T011. US2 needs T006 (T016) and T011. US3 needs T013. US4 needs T007 and
  T011/T014. US5 needs T009/T011. US6 needs T009. Phase 9 needs T006 (T030 needs T005).
- Desktop tasks share `ui/workspace.rs` (T013, T014, T019, T022 tests): run them in order.
- The shared `target` dir: never build two checkouts at once (AGENTS.md).

## Parallel opportunities

- T002 ∥ T003 ∥ T004 ∥ T010 (four files).
- After T011: T012, T018 (desktop), T023 (CLI), T026 (TUI), T028, T029 (platforms) touch
  different files.

## Implementation strategy

1. MVP = Phases 1–3 on Linux hosts with the desktop on Windows: the owner's main loop (agent
   starts a server → click Open).
2. Then US2 (continuity — the core promise), US3/US4, US5/US6, Phase 9, Polish.
3. Stop and validate after each story with its quickstart rows.
