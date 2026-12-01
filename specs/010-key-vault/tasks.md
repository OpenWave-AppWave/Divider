# Tasks: Key Vault (hidden keys for agent sessions)

**Input**: `specs/010-key-vault/` — plan.md, spec.md, research.md, data-model.md, contracts/,
quickstart.md. **Tests**: required (constitution V: parsers, crypto file handling, concurrency,
security rules, persistence guarantees).

Format: `- [ ] T### [P?] [US?] description — file`. `[P]` = no dependency on an unfinished task
and a different file. Field rules are cited as `data-model.md Entity.field`; the data model is
the canonical source, tasks state only additions.

## Phase 1: Setup

- [ ] T001 Module skeletons registered: `crates/divider-core/src/vault.rs` with children
  `vault/{project,ca,proxy,scrub,audit,harden,tests}.rs` (in `crates/divider-core/src/lib.rs`);
  `crates/divider-proto/src/vault.rs` (in `crates/divider-proto/src/lib.rs`);
  `crates/divider-client/src/vault.rs` with `vault/{path,dotenv,hints,audit,grant}.rs` (in
  `crates/divider-client/src/lib.rs`); `crates/divider-cli/src/vault.rs` (in `main.rs`);
  `crates/divider-desktop/src/ui/vault.rs` (in `ui/mod.rs`).
- [ ] T002 Dependencies (research R17): `crates/divider-core/Cargo.toml` + `hyper` (server, client,
  http1), `hyper-util` (tokio), `rustls` (default-features off, `ring`, `std`, `tls12`),
  `tokio-rustls` (ring), `rustls-native-certs`, `rcgen` (ring, pem); `crates/divider-client/Cargo.toml`
  + `age` (armor; x25519 + scrypt are default); `crates/divider-proto/Cargo.toml` + `zeroize`;
  `cargo deny check licenses` passes; `cargo tree -p divider-cli -i aws-lc-sys` is empty.
- [X] T003 Spec 009 re-check: before T034, re-read `specs/009-protocol-v2-handover/` as merged
  and compare with contract points P1–P9 of `specs/010-key-vault/contracts/handover.md` (published
  009 documents of 2026-12-01: capability list, `daemon.handover` params, header JSON, inherited
  fds and close-on-exec lists, `--check-handover`, macOS memory file, relay forwarding table, codes
  10–12); update that contract and research.md R13 for any difference. Blocks T034–T036 and the
  relay part of T037 only.

## Phase 2: Foundational (blocks every story)

- [ ] T004 [P] Wire types in `crates/divider-proto/src/rpc.rs` (contracts/rpc.md): `Secret`
  (`zeroize` on drop, `Debug`/`Display` = `***`, serde transparent string); `GrantMode`
  (data-model.md Item.mode); `KeySource` (data-model.md Grant.source); `Grant` with fields of
  data-model.md Grant.item, Grant.version, Grant.project, Grant.value and the Item rule fields
  (validation lives in core, T005); `KeyBadge` (data-model.md Key badge.name, Key badge.env,
  Key badge.mode, Key badge.source); `CreateOptions.grants` (default empty); `SessionInfo.keys`
  (`serde(default)`, skipped when empty); methods `vault.grants|revoke|audit|resolve` with
  params/results; codes `KEY_REJECTED`=20, `KEY_PROJECT_MISMATCH`=21, `NO_SUCH_GRANT`=22;
  capability constant `"vault"`. Tests: round trips, older `SessionInfo` without `keys`,
  `format!("{:?}", grant)` contains no value.
- [ ] T005 [P] `crates/divider-proto/src/vault.rs` (one copy, used by the client while the owner
  types and by the daemon at grant time): validation of data-model.md Item.env
  (incl. the reserved list), Item.value (hidden-mode header bytes), Item.inject.hosts (pattern
  grammar, IDNA lower-case, port default 443), Item.inject.methods, Item.inject.header, per-session
  uniqueness of Grant.env, ≤ 32 grants; `host_matches(pattern, host, port)`. Tests: every rule's
  accept/reject cases incl. `*`, `*.com`, `*.example.com` vs `example.com`, IP literal, `:8443`,
  `PATH`, `https_proxy`, `LC_ALL`, CR/LF in a hidden value.
- [ ] T006 [P] `crates/divider-core/src/vault/project.rs`: `matches(session_project, grant_project)`
  per research R4 (equal, or linked worktree → `gitdir:` → `commondir` → main folder) and
  `resolve(path)` returning data-model.md Location.path semantics (`project`, `main`). Tests with
  temp repos: plain repo, linked worktree, nested independent repo (no match), non-repo folder,
  missing path.
- [ ] T007 [P] `crates/divider-core/src/vault/audit.rs`: append JSONL with fields of data-model.md
  Audit entry.t, Audit entry.event (host set), Audit entry.host, Audit entry.session, Audit
  entry.project, Audit entry.key, Audit entry.mode, Audit entry.domain, Audit entry.method, Audit
  entry.status, Audit entry.reason, Audit entry.count; file 0600 at
  `~/.divider/state/vault-audit.jsonl`, `O_APPEND` single-write lines, rotation at 10 MB to `.1`;
  reader newest-first across both files with `limit` 1–2000 and `before`. The entry type has no
  field able to hold a value (compile-time guarantee: only names, ids, domain, method, status).
  Tests: rotation, reader order/limits, concurrent appends from two threads stay line-atomic.
- [ ] T008 [P] `crates/divider-core/src/vault/harden.rs`: Linux `prctl(PR_SET_DUMPABLE, 0)`,
  macOS `setrlimit(RLIMIT_CORE, 0)`, best-effort `mlock`/`munlock` helpers for secret buffers
  (one log line on failure, no data); called at daemon start in `crates/divider-core/src/daemon.rs`.
  Test (Linux): after `harden()`, `/proc/self/status` shows the process non-dumpable (in a forked
  child).
- [ ] T009 `crates/divider-core/src/vault.rs` GrantStore: add (validated via T005), placeholder per
  research R5 (data-model.md Grant.placeholder), share with a session (data-model.md Grant.sessions,
  Grant.source), remove a session (zeroize data-model.md Grant.value when data-model.md
  Grant.sessions becomes empty), revoke (item / session / both), list rows, counters
  (data-model.md Grant.uses, Grant.last_use_ms). Tests: placeholder keeps the prefix rule and
  length, ≥ 32 random base62 characters, 1000 placeholders distinct; zeroize on last session end.
- [ ] T010 [P] `crates/divider-client/src/lib.rs`: `capabilities()` from 009's
  `HelloResult.capabilities`, refuse non-empty `grants` without `vault` (error
  text T-TOO-OLD of contracts/ui.md), `vault_grants`, `vault_revoke`, `vault_audit`,
  `vault_resolve`; re-export the new types. Test: `create_session_with` with non-empty `grants`
  against a fake `hello` without `vault` fails before anything is sent.
- [ ] T011 `crates/divider-core/src/server.rs`: dispatch `vault.resolve` (T006) and `vault.audit`
  (T007); `capability::VAULT` added to the daemon's `hello` capabilities (spec 009 constants in
  `crates/divider-proto/src/rpc.rs`).

**Checkpoint**: wire types, rules, project matching, audit, hardening and the grant store compile
and are tested; clients can detect vault support.

## Phase 3: User Story 1 — Keep keys in one encrypted vault (P1) 🎯 MVP part 1

**Goal**: create/unlock/edit/import/lock the vault on any machine; file reveals nothing.
**Independent test**: spec US1 independent test (CLI and desktop), byte search of `vault.json`.

- [ ] T012 [P] [US1] `crates/divider-client/src/vault/path.rs`: per-OS location of
  contracts/vault-file.md (directory 0700 on Unix); test with overridden `APPDATA`/`XDG_CONFIG_HOME`.
- [ ] T013 [US1] `crates/divider-client/src/vault.rs`: format v1 per contracts/vault-file.md —
  create (data-model.md Vault.format, Vault.version, Vault.identities, Vault.projects, Identity.id,
  Identity.recipient, Project.id,
  Identity.secret with scrypt work factor 2^18), unlock/lock with zeroize (data-model.md Vault
  states and idle range), projects (data-model.md ProjectEntry.id, ProjectEntry.blob, Project.name,
  Project.locations, Project.recipients, Project.items, Location.host, Location.path), items
  (data-model.md Item.id, Item.name, Item.env, Item.value, Item.mode, Item.inject.hosts,
  Item.inject.methods, Item.inject.header, Item.version, Item.created_ms, Item.updated_ms,
  Item.updated_by, Item.origin, Item.needs_domains — validated with the T005 functions), edit = lock →
  re-read → reload if data-model.md Vault.generation changed → apply → atomic write with `.bak`
  (research R3), password change rewrites only the identity, backup, restore from `.bak`, unknown
  envelope fields preserved; recovery key per data-model.md Identity recovery key rules and
  contracts/vault-file.md (show = identity string in groups of 6 after the password is typed again;
  confirm 3 random groups; recover = normalise, check Bech32 checksum and match against
  data-model.md Identity.recipient, then new password → Identity.secret; replace = new identity,
  every project blob re-encrypted, data-model.md Project.recipients updated, one atomic write).
  Tests: round trip; wrong password; tampered blob id → that project damaged, others usable; two
  writers interleaved keep both edits; `.bak` restore; unlock time in 0.3–3 s on the test machine
  (SC-003, `#[ignore]` on slow CI); recovery with the right key and a new password keeps every item;
  one wrong character / another vault's key → refused, file byte-identical; after replace the old
  key fails on the current file but opens a backup taken before (SC-009); the recovery key string
  never appears in the vault file, `.bak`, `.tmp` or the client audit log; byte search of the file
  for every test name, env, value, domain, folder → none.
- [ ] T014 [P] [US1] `crates/divider-client/src/vault/dotenv.rs` and `vault/hints.rs`: parser of
  research R15 producing data-model.md Import entry.line, Import entry.env, Import entry.value,
  Import entry.selected, Import entry.suggested_hosts, Import entry.warnings; hint table (≈ 12
  services). Tests: `export`, comments, single/double quotes, multi-line double quotes, escapes,
  ` #` cut, `${X}` warning, invalid names, duplicate names (last wins + warning), CRLF files.
- [ ] T015 [P] [US1] `crates/divider-client/src/vault/audit.rs`: client log `vault-audit.jsonl`
  with data-model.md Audit entry.event (client set), 0600, rotation at 10 MB; test that no entry
  type can carry a value.
- [ ] T016 [US1] `crates/divider-cli/src/vault.rs` + `crates/divider-cli/src/main.rs`: password
  prompt (research R16; no terminal → exit 2), `vault init|status|projects|project add|project
  rm|list|add|edit (incl. --move-to)|rm|reveal|import|passwd|backup|recovery-key [--new]|recover
  [--file]` per contracts/cli.md (init prints T-RECOVERY and the key once, asks 3 groups back,
  offers a backup path), mode label `env — agent can read this`, `--env-mode` prints T-ENV-CONFIRM
  and asks `y`, JSON when piped (never for the recovery key, which is printed only to a terminal);
  `divider vault --help` long text carries T-HIDDEN-HELP, T-HIDDEN-LIMITS and T-SAME-USER
  (FR-020–FR-022); every command records its client audit event through T015. Tests in
  `crates/divider-cli/tests/local.rs` (private HOME, scripted pseudo-terminal for the password):
  init (confirm groups) → add → import → move → list → wrong password → passwd → list → recover
  with the printed key and a new password → list; wrong confirm groups → init not finished; no
  terminal refused; the local audit log has one entry per command.
- [ ] T017 [US1] `crates/divider-desktop/src/ui/vault.rs` (+ `ui/palette_view.rs` `Keys…`,
  `settings.rs` `vault_idle_lock_minutes`): unlock dialog with `Forgot password?` recovery, create
  flow with the recovery sheet (T-RECOVERY, print, save backup copy, 3-group confirmation), manager,
  key editor (incl. moving to another project) with T-HIDDEN-HELP/T-HIDDEN-LIMITS/T-SAME-USER, env
  switch behind T-ENV-CONFIRM, import review, delete, change password, `Recovery key…` (show /
  replace, password again), back up, lock now, idle lock timer (contracts/ui.md); client audit events
  through T015.
- [ ] T018 [US1] Desktop headless tests (`crates/divider-desktop`): env switch does nothing until
  confirmed; env rows always show the open-eye glyph + T-ENV-LABEL; idle lock forgets the vault;
  create cannot finish without the correct 3 groups; `Recovery key…` asks for the password even
  when unlocked.

## Phase 4: User Story 2 — Give a session a hidden key (P1) 🎯 MVP part 2

**Goal**: placeholder in the session, real key only in HTTPS headers to allowed domains.
**Independent test**: quickstart "Hidden key in a session" (automated twin in T022/T026).

- [ ] T019 [P] [US2] `crates/divider-core/src/vault/ca.rs`: P-256 CA (data-model.md Certificate
  authority.key, Certificate authority.cert, Certificate authority.fingerprint), leaf cache
  (data-model.md Certificate authority.leaves), public files `ca-<fp>.pem` and `bundle-<fp>.pem`
  (host roots via `rustls-native-certs` + CA) under `~/.divider/run/vault/` (0700 dir, 0644 files),
  cleanup of its own files on clean exit (no age-based deletion: another daemon's long-lived CA
  files must survive; stale public certificates are harmless). Tests: leaf
  verifies against the CA for the host name; bundle contains the CA; key never serialized except by
  T033.
- [ ] T020 [P] [US2] `crates/divider-core/src/vault/scrub.rs`: streaming replacer (research R7);
  tests: value split across 2 and 3 chunks, several values, value at end of body, hold-back is
  zero bytes when no suffix is a prefix, header scrubbing.
- [ ] T021 [US2] `crates/divider-core/src/vault/proxy.rs` per contracts/proxy.md: per-session
  listener (data-model.md Session proxy.listener, Session proxy.port, Session proxy.open ≤ 256,
  Session proxy.state), CONNECT-only (405 otherwise), inspect vs blind tunnel by T005
  `host_matches`, client TLS with T019 leaves (ALPN `http/1.1`), upstream TLS with a root store
  parameter (production: host roots; never the CA), per-request replacement and refusals
  (`host`, `method`, `header` → 403 + `x-divider-refused`), `accept-encoding: identity` + T020
  scrubbing for requests that carried values, Upgrade handshakes, head limit/timeouts, 502 texts,
  audit `use`/`refuse` via T007, counters via T009; blind tunnels use a hand-written copy loop that
  can stop with its buffer flushed and park its two sockets (data-model.md Session proxy.tunnels,
  needed by T034).
- [ ] T022 [US2] Proxy end-to-end tests in `crates/divider-core/src/vault/tests.rs` (local TLS
  service with a test root, resolver override): replacement in `authorization` and `x-api-key`;
  placeholder to a non-matching inspected host → 403 `host`; method/header restriction → 403;
  non-allowed domain is tunnelled byte-for-byte (service sees the placeholder); GET without CONNECT
  → 405; echo endpoint returns the placeholder (plain and chunked/streamed); gzip echo marked
  `scrub: skipped`; WebSocket handshake replaced; revoke → next request carries the placeholder
  (SC-008); p95 added connect latency ≤ 50 ms over 100 connections (SC-006); exactly one audit
  entry per use/refusal and none contains a value (SC-007); upstream with an invalid certificate
  (wrong name, untrusted root, and the daemon CA itself as upstream issuer) → 502 + audit
  `upstream_tls`, the value never sent (FR-017); 257th concurrent connection refused (`limit`).
- [ ] T023 [US2] `crates/divider-core/src/server.rs` `create()` + `crates/divider-core/src/session.rs`:
  steps 1–7 of contracts/rpc.md `session.create` — validate (T005), project check (T006 →
  `KEY_PROJECT_MISMATCH`), placeholders and grants (T009), listener (T021) and CA (T019) for hidden
  grants, environment additions exactly as contracts/proxy.md, `SessionInfo.keys` (data-model.md Key
  badge), drop + zeroize on spawn failure, release grants and listener on session end, audit
  `grant`/`end`. Parse and validation errors of `session.create` never echo request text (a
  generic message plus `data.item`/`data.reason` only), so a value cannot come back in an error
  or reach `log!`; test with a malformed grant whose value is a marker string.
- [ ] T024 [US2] Session tests in `crates/divider-core/src/session/tests/vault.rs` (real PTYs):
  hidden grant → `env` shows the placeholder, never the value, plus the proxy/trust variables;
  session without hidden grants has none of them; invalid grant / wrong project → no session and
  no retained value; two grants with the same env → `KEY_REJECTED`.
- [ ] T025 [US2] `crates/divider-client/src/vault/grant.rs`: picked items of a project → proto
  `Grant`s (refuse data-model.md Item.needs_domains; project = data-model.md Location.path),
  client audit `grant_sent`; test of the mapping.
- [ ] T026 [US2] `--key` on `divider new` and `divider run` (`crates/divider-cli/src/main.rs`,
  `crates/divider-cli/src/agent.rs`, `crates/divider-cli/src/vault.rs`) per contracts/cli.md; tests
  in `crates/divider-cli/tests/local.rs`: `new --key` against a local TLS service (hidden works,
  `env` shows placeholder), unknown key → exit 2, no terminal → exit 2, and the final byte search of
  every file under the private `HOME` and `TMPDIR` for values and placeholders → none (SC-001);
  after the creating CLI disconnects, a second connection runs `curl` in the session and the hidden
  key still works (FR-024).
- [ ] T027 [US2] Desktop: `New session in project…` dialog (none ticked by default, env label,
  `needs domains` disabled, T-TOO-OLD), `crates/divider-desktop/src/remote.rs` create with `cwd` +
  `grants`, key badge in `ui/sidebar.rs` and `ui/pane.rs` (contracts/ui.md); headless test that a
  fresh dialog has no key ticked (SC-005 flow: one dialog).
- [ ] T028 [US2] Compatibility test (SC-002) in `crates/divider-cli/tests/local.rs`: in a real
  session with a hidden key, `curl`, `python3` + `requests`, `node` ≥ 24.5 `fetch`, and `git ls-remote`
  over HTTPS with an `http.extraHeader` token reach the local TLS service with the real value; each
  tool skipped (reported) when absent.
- [ ] T029 [P] [US2] Skill paragraph in `crates/divider-proto/src/skill.md` (contracts/cli.md); the
  existing size test (< 8 KB) and command-validity test still pass.

## Phase 5: User Story 3 — Env mode, labelled honestly (P2)

**Goal**: real value in env for non-HTTP secrets; "agent can read this" everywhere.
**Independent test**: spec US3 independent test.

- [ ] T030 [US3] Env grants in `crates/divider-core/src/server.rs` (value in env, no proxy unless a
  hidden grant exists) and `exposed` in `vault.revoke`; session test in
  `crates/divider-core/src/session/tests/vault.rs`: env grant → value visible in `env`; revoke →
  `exposed` lists it.
- [ ] T031 [US3] Label consistency: CLI tables, `divider list` (new keys column from
  `SessionInfo.keys`: names with `env` marked `agent can read this`, FR-028) and the `--key`
  pre-start line (`crates/divider-cli/src/vault.rs`, `crates/divider-cli/src/main.rs`), desktop
  picker rows and T-REVOKE-ENV after revoke (`crates/divider-desktop/src/ui/vault.rs`), session card
  tooltip; test in `crates/divider-cli/tests/local.rs` that every env row printed (vault list,
  grants, `divider list`) contains `agent can read this`.

## Phase 6: User Story 4 — Helpers and handover (P2)

**Goal**: same-project helpers share hidden keys; keys survive a 009 handover memory to memory.
**Independent test**: spec US4 independent test.

- [ ] T032 [US4] Inheritance in `crates/divider-core/src/server.rs` `create()` (research R12):
  same project → share hidden grants (data-model.md Grant.sessions, Grant.source = `inherited`),
  own listener; env never; audit `inherit`; revoke cascades. Session tests in
  `crates/divider-core/src/session/tests/vault.rs`: helper same project has the placeholder and a
  working proxy; helper in another project has nothing; env key not inherited; outliving helper
  keeps the grant after the parent ends; revoke on the parent affects the helper.
- [ ] T033 [US4] Handover header field `vault` (format 1) encode/decode in
  `crates/divider-core/src/vault.rs` (contracts/handover.md): CA, grants (incl. data-model.md
  Grant.value, Grant.placeholder, Grant.sessions, Grant.uses), proxies and tunnels with their
  descriptor numbers; rides 009's memory file on Linux and macOS (T003: 009's macOS file is an
  unlinked `shm_open` object); buffers zeroized after use.
  Unit tests: round trip equals; buffer zeroed after drop; unknown format rejected.
- [ ] T034 [US4] Handover integration in `crates/divider-core/src/handover.rs` and
  `crates/divider-core/src/server.rs` (009 contract points P2–P6 of contracts/handover.md):
  optional `capabilities` in `daemon.handover` params (`crates/divider-proto/src/rpc.rs`; the
  client's proxy sends its build's list) and refusal while grants are live without `vault` (audit
  `veto`); prepare in 009 step 6.1 (data-model.md Session proxy.state `draining`: stop accept,
  pause tunnels after flushing, ≤ 2 s for inspected requests, then close); resume on thaw; vault
  fds added to `handover::Header::fds()` (009's single close-on-exec list); `--check-handover`
  decodes and validates the field (the checker does not inherit the fds, T003); restore after
  sessions in step 8 (re-`harden()` first, listeners and tunnels from descriptors checked with
  `fstat`, PEM files re-checked), audit `handover`.
- [ ] T035 [US4] Handover test in `crates/divider-cli/tests/local.rs` using 009's handover harness:
  hidden keys work after the handover with the same placeholders and ports; `SessionInfo.keys`
  and `vault.grants` counters preserved; a tunnelled download running across the handover arrives
  complete and in order; byte search of every file modified under `HOME`/`TMPDIR`/run directory
  during the test → no value or placeholder (SC-004).
- [ ] T036 [US4] Refusal test in `crates/divider-cli/tests/local.rs`: `daemon.handover` without
  `vault` in `capabilities` while a grant is live → `HANDOVER_REFUSED`; sessions and keys stay with
  the old daemon and keep working.

## Phase 7: User Story 5 — See and revoke; audit without values (P2)

**Goal**: grants view with revoke; audit logs on both sides.
**Independent test**: spec US5 independent test.

- [ ] T037 [US5] `crates/divider-core/src/server.rs`: `vault.grants` (one row per session and grant,
  data-model.md Grant.uses, Grant.last_use_ms, Grant.granted_ms, `shared_with`) and `vault.revoke`
  in its three forms (contracts/rpc.md; `NO_SUCH_GRANT`); a session whose last hidden grant is
  revoked keeps its listener as a blind tunnel; `crates/divider-core/src/relay.rs` (spec 009)
  forwards both methods to relayed instances that negotiated `vault` (ids mapped, rows merged —
  contracts/handover.md P8). Tests: forms, cascade, counters, one audit entry per revoked row, a
  relayed instance's grants listed and revoked through the relaying daemon.
- [ ] T038 [US5] CLI `vault grants|revoke|audit [--local]` in `crates/divider-cli/src/vault.rs`;
  tests in `crates/divider-cli/tests/local.rs`.
- [ ] T039 [US5] Desktop `Session keys on <host>…` (grants table, revoke, revoke all, audit tab) and,
  in the manager, live-grant counts, "N live grants hold an older version" (compare data-model.md
  Item.version with grant versions), delete-key → offer revoke on connected hosts
  (`crates/divider-desktop/src/ui/vault.rs`).

## Phase 8: User Story 6 — TUI-only host vault (P3)

**Goal**: pick keys, unlock, see and revoke grants from the TUI on a server.
**Independent test**: quickstart "TUI-only host vault".

- [ ] T040 [US6] TUI in `crates/divider-cli/src/tui/{app.rs,keys.rs,view.rs}`: binding `S` (new tab
  with keys: masked password prompt, project lookup by the connected host address and the space
  project/main folder, checklist with env label and disabled `needs domains`), binding `V` (grants
  view: `r`, `R`, `a`, `L`), unlocked vault forgotten on exit and after `[vault] idle_lock_minutes`
  (`crates/divider-core/src/settings.rs` reader), sidebar `⚿N`/`k:N` + ` env`, help overlay line
  pointing to `divider vault`.
- [ ] T041 [US6] `insta` snapshots in `crates/divider-cli/src/tui/view/tests.rs`: password prompt,
  checklist (hidden, env, needs-domains rows), grants view, sidebar badge in truecolor and fallback.

## Phase 9: Polish & cross-cutting

- [ ] T042 Run the automated part of `specs/010-key-vault/quickstart.md`; fix gaps; record results
  in `specs/010-key-vault/research.md` ("Implementation notes").
- [ ] T043 Measure the static musl `divider` size before/after (research R17); record in
  research.md; if growth > 4 MB, record the cause and the owner decision needed.
- [ ] T044 [P] Docs: ADR-021 in `docs/decisions.md` (vault, hidden mode, recovery key, the
  client-held vault as the owner-accepted round 10 exception to spec 002 / constitution I, honest
  limits; spec 009 holds ADR-020), status line in the plan section; pointer in
  `specs/002-daemon-ssh-reattach/plan.md` principle IV row to ADR-021.
- [ ] T045 Verification: `cargo fmt --check`; clippy `-D warnings` for proto/core/client/cli and the
  desktop (host `--no-default-features`, `scripts/xwin.sh` for Windows); `cargo test` for the four
  crates; the ignored handover tests once 009 is merged.
- [ ] T046 Security review of the diff (reviewer agent with the `security-review` skill): secrets
  in logs/Debug/panics, proxy refusal paths, host-pattern matching, file permissions, zeroize
  coverage; fix findings before merge.

## Dependencies

- Phase 1 → Phase 2 → stories. T003 blocks only T034–T036 and the relay part of T037.
- Implementation starts after spec 009 is merged (T010/T011 need its `capabilities`; the shared
  `target` directory rules out building both in parallel).
- US1 (T012–T018) and the core half of US2 (T019–T024) can proceed in parallel after Phase 2;
  T025–T027 need T013; T026 needs T016.
- US3 needs T023. US4 needs T023 (T032) and T003 (T034–T036). US5 needs T023. US6 needs T013,
  T025 and T037.
- Polish last (T044 any time after the contracts are final).

## Parallel examples

- Phase 2: T004, T005, T006, T007, T008, T010 together (different files).
- After Phase 2: T012, T014, T015 (client) alongside T019, T020 (core).
- T029 (skill) and T044 (docs) any time.

## Implementation strategy

MVP = Phases 1–4 (vault + hidden keys via CLI and desktop): the owner's main test (quickstart
step 2) passes. Then US3 (env mode), US5 (grants view/audit), US4 (helpers now; handover as soon
as 009 lands), US6 (TUI), polish.
