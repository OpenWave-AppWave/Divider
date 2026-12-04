# Research: Usage and Subscription Limits Counter

Inputs: `docs/research-extras.md` "Usage" (scout report, 2026-12-01), `docs/decisions.md` round 11
#3–#5, specs 003/004/005/008 on main, spec 009 (branch `009-protocol-v2-handover`), 010
(`010-key-vault`), 011 (`011-hosts-attach`). Probes in this document were run on the dev VPS on
2026-12-01 with Claude Code 2.1.333 and omp 19.4.0, printing only field names or redacted values;
Codex and Gemini CLI are not installed there.

## What exists today

- `crates/divider-core/src/status/hooks.rs` `install()` writes one per-instance
  `run/<instance>/claude-settings.json` with `hooks` only, the `claude` wrapper and the skill
  plugin; the wrapper and the Windows argv injection (spec 007 `contracts/sessions.md`) pass
  `--settings <file>`. `divider hook claude` already connects to `DIVIDER_SOCKET` and sends
  `status.report`.
- `crates/divider-core/src/settings.rs`: `settings.toml` with `[status] claude_hooks` and
  `[helpers] reports`, read at each session start.
- `status.subscribe` → `status.snapshot` + `status.changed` at Control priority under one lock
  (spec 003 `contracts/status-rpc.md`); `SessionStatus.agent` identifies the agent
  (reported app > hook agent > foreground process > command); `status/fg.rs` finds the foreground
  process of a session.
- `divider-client` re-subscribes after reconnect; the desktop roster (`roster.rs`, `ui/sidebar.rs`)
  and the TUI (`divider-cli/src/tui/`) render status; `divider status` prints it.
- Nothing reads agent transcripts, rollouts or logs today.

## R1 — Sources and their quality

| Value | Source | Quality |
|---|---|---|
| Claude 5h / 7d used % and reset | status line input `rate_limits.five_hour` / `seven_day` (`used_percentage`, `resets_at` Unix s) | exact, as of the last response |
| Claude session cost | status line `cost.total_cost_usd` | Claude Code's own estimate at list price |
| Claude tokens, model | transcript `message.usage`, `message.model` | exact after dedupe |
| Claude account identity, plan, billing | `claude auth status --json` | non-secret metadata from the official CLI |
| Codex windows, plan | rollout `token_count` → `rate_limits` | exact, as of the last request |
| Codex windows without a session | `codex app-server` → `account/rateLimits/read` | exact, as of the call |
| Codex tokens, model | rollout `token_count.info.total_token_usage`, `turn_context.model` | exact (cumulative) |
| omp accounts (non-Anthropic) | `omp usage --json --provider P` | exact, ≤ 5 min (omp caches) |
| omp accounts (Anthropic) | `omp usage --history --json --days 1` (latest entry per limit) | exact, as of omp's recording (≤ ~1 h) |
| omp tokens, cost | session log `message.usage` incl. `cost.total` | exact; omp's own cost |
| Gemini tokens | chat files (R7) | exact if the format holds; no quota |
| Window start, burn rate, time to limit | — | not shown (estimates; out of scope) |

Decision: show only values an agent or its tool reports; derive nothing except the dollar
estimate the owner asked for (R9).

## R2 — Claude Code status line, chained

**Facts** ([statusline docs](https://code.claude.com/docs/en/statusline)): the `statusLine`
setting `{type: "command", command, padding?, refreshInterval?}` runs the command with a JSON
object on stdin after each assistant message (debounced) and shows its stdout; the input carries
`session_id`, `transcript_path`, `cwd`, `workspace.{current_dir, project_dir}`, `model.{id,
display_name}`, `cost.total_cost_usd`, `context_window.*` and, for Pro/Max subscribers after the
first response, `rate_limits.{five_hour, seven_day}` (since 2.1.80; each optional; a window is
dropped once its `resets_at` passed). `--settings` outranks user and project settings; managed
settings outrank `--settings`. `disableAllHooks` also disables the custom status line.

**Design.** The per-instance settings file gains
`"statusLine": {"type": "command", "command": "<bin> hook claude-statusline"}`. The command:

1. reads stdin (≤ 1 MiB);
2. starts the owner's status line command (below) with the same bytes on its stdin;
3. concurrently sends a trimmed `usage.report` to the daemon (≤ 500 ms budget; failures logged
   once per process, never shown);
4. copies the owner's stdout unchanged, waits ≤ 5 s for it (then kills it), exits with its code
   (0 when there is none).

Owner's command lookup, first match wins, skipping any entry whose command contains
`hook claude-statusline` (loop guard): `<project>/.claude/settings.local.json`,
`<project>/.claude/settings.json`, `<config>/settings.json` — `<project>` =
`workspace.project_dir`, else `cwd`; `<config>` = `$CLAUDE_CONFIG_DIR`, else `~/.claude`. These
are settings files (no secrets); they are read as JSON and only `statusLine` is kept. Managed
settings are not consulted: if they define a status line, Claude Code uses theirs instead of ours
and nothing reaches Divider (documented limitation).

How the owner's command runs: Unix `/bin/sh -c <command>`, cwd = input `cwd`, environment
inherited from Claude Code. Windows: Claude Code runs shell commands through Git Bash
[UNVERIFIED for status lines]: `$CLAUDE_CODE_GIT_BASH_PATH` if set, else `bash.exe` of Git for
Windows (`<git>\..\..\bin\bash.exe` from the `git.exe` on `PATH`), else `cmd.exe /d /s /c`.
Verified on the owner's Windows in quickstart §3 (task T040).

**Switch.** Two settings variants are written: `claude-settings.json` (hooks + statusLine) and
`claude-settings-hooks.json` (hooks only). The daemon picks the file per session at spawn
(`[usage] claude_statusline`, default `true`); the argv injection and `BASH_FUNC_claude%%` use the
chosen path directly and the session environment gets `DIVIDER_CLAUDE_SETTINGS=<chosen path>`,
which the wrapper prefers over its built-in path. No status line when hooks are off (they share
the settings file).

**Known limits** (recorded, accepted): the owner's `padding` and `refreshInterval` are not applied
(our entry sets neither; the settings file is per instance, theirs may be per project); an empty
line is shown when the owner has no status line (Claude Code reserves the row).

Alternatives rejected: polling `api.anthropic.com/api/oauth/usage` (undocumented, rate-limited,
conflicts with Anthropic's terms — round 11 #4); replacing the owner's status line; editing the
owner's settings files (spec 003 rule: session-only).

## R3 — Claude transcripts

- Lines `type: "assistant"` carry `message.id`, `requestId`, `message.model` and `message.usage`
  with `input_tokens`, `output_tokens`, `cache_creation_input_tokens`,
  `cache_read_input_tokens` (verified on this VPS; more keys exist and are ignored). The same
  request is written several times; the last line holds the final `output_tokens`. Key
  `message.id + ":" + requestId`; keep the last values (ccusage #888).
- Subagents: `<projects>/<slug>/<session-id>/subagents/agent-*.jsonl` next to
  `<session-id>.jsonl` (verified). Counted into the parent Divider session.
- Which transcript: the status line input and the hook input both carry `session_id` and
  `transcript_path`. `divider hook claude` adds a `usage.report {claude: {session_id,
  transcript_path}}` on `UserPromptSubmit` and `Stop` so tokens are counted with the status line
  switched off. A Divider session collects every `transcript_path` it is told about (`/clear`,
  `--resume` change it).
- Path check: the daemon accepts a transcript path only if it canonicalises to a regular file
  under `<config>/projects/` with extension `.jsonl` (`<config>` from `CLAUDE_CONFIG_DIR` of the
  session's environment, else `~/.claude`) — the report comes from inside the session and is not
  trusted to name arbitrary files.

## R4 — Claude account identity without credentials

`claude auth status --json` (verified offline under `unshare -n`, so it reads local state only)
prints `loggedIn`, `authMethod` (`claude.ai` here), `apiProvider`, `email`, `orgId`, `orgName`,
`subscriptionType` (`max`), `planTier` (`max_20x`), `configDirectory`, `loginExpiresAt` and a few
flags — no token. Divider keeps `email`, `orgId`, `orgName`, `subscriptionType`, `planTier`,
`authMethod`, `apiProvider` and discards the rest.

Run: with the session's `CLAUDE_CONFIG_DIR` (if any) on the first Claude session per config
folder, then at most every 30 minutes while Claude sessions exist; 10 s timeout; failure →
identity unknown (R8 fallback).

Rejected: `~/.claude.json` `oauthAccount` (the research's suggestion) — that file is not a settings
file and older Claude Code versions stored a Console API key in it (`primaryApiKey`)
[UNVERIFIED for current versions]; FR-008 forbids reading files that may hold keys.
`.credentials.json` and the keychain are never touched.

Billing: `authMethod == "claude.ai"` → subscription; an API key method → api; a session whose
environment names `ANTHROPIC_API_KEY` or `ANTHROPIC_AUTH_TOKEN` (spawn environment or a spec 010
key badge `env`) → api for that session; a session that received `rate_limits` → subscription.

## R5 — Codex

**Rollouts** `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-*.jsonl` (`CODEX_HOME` default `~/.codex`):
`event_msg` payload `type: "token_count"` with `info.total_token_usage` (`input_tokens`,
`cached_input_tokens`, `output_tokens`, `reasoning_output_tokens`, `total_tokens`; cumulative) and
`rate_limits` (`primary`, `secondary`: `used_percent`, `window_minutes`, `resets_at`; plus
`plan_type`, `limit_id`, `credits`) — from [rate_limits.rs](https://github.com/openai/codex/blob/main/codex-rs/codex-api/src/rate_limits.rs)
and [agent-top](https://agenttop.dev/blog/codex-rate-limits); `turn_context` payload carries
`model`. [UNVERIFIED on a real file here; task T002 builds fixtures from upstream's protocol types
at a pinned commit.]

Rules: classify each window by `window_minutes` (300 → 5h, 10080 → week, anything else kept with
its length); skip a snapshot whose `limit_id` is `"premium"` or whose windows are null; tokens =
the last `total_token_usage`. `.jsonl.zst` files are older, closed rollouts — never live, never
read (no zstd dependency).

**Which rollout belongs to a session** (R14 discovery rule): the foreground process of the session
is `codex`; on Linux the rollout is the `rollout-*.jsonl` among `/proc/<pid>/fd` links of that
process and its children [INFERENCE: Codex keeps the rollout open for appending]; elsewhere, or if
none is open, the newest rollout whose first line (`session_meta`) has `cwd` equal to the session's
working directory and whose file was created after the process started; two candidates → none.

**App server probe.** `codex app-server` speaks JSON-RPC over stdio (newline-delimited JSON):
`initialize {clientInfo: {name: "divider", version}}` → `initialized` notification →
`account/read` → `account/rateLimits/read` → close stdin. [UNVERIFIED result shapes: the account
(`type`, `email`, `planType`) and the snapshot (`primary`/`secondary` with used percent, window
minutes, reset) are taken from upstream `app-server-protocol` v2 types in T002; the signed-in
response is unverified upstream too (discussion #56932).] 10 s limit, then killed. Not signed in /
API-key mode → no windows, billing from `account/read`, back off 1 h. Uses Codex's own binary and
credentials; Divider sees only the JSON results.

## R6 — omp

Verified with omp 19.4.0:

- `omp usage --json` → `{generatedAt, reports: [{provider, fetchedAt, metadata, limits: [{id,
  label, scope: {provider, windowId, tier?, shared?}, window: {id, durationMs, resetsAt},
  amount: {used, limit, usedFraction, unit}, status}], resetCredits}], accountsWithoutUsage,
  disabledCredentials, capacity}`. Anthropic `metadata` holds `accountId`, `email`, `orgId`,
  `orgName`, `subscriptionPlan`, `credentialId`, **`endpoint: "https://api.anthropic.com/api/oauth/usage"`**.
- omp caches: offline (`unshare -n`) the command returned the cached Anthropic report.
- `omp usage --history --json --days 1` works offline and returns `{entries: [{recordedAt,
  provider, accountKey, email, accountId, limitId, label, windowLabel, usedFraction, status,
  resetsAt}]}` (hourly recordings of omp's own readings).
- `omp usage accounts --json` → `{accounts: [{provider, identityKey, orgName?}]}`; identity keys
  are account identifiers (email-like), not tokens.
- Session logs `~/.omp/agent/sessions/<cwd-slug>/<ts>_<uuid>.jsonl` (+ subagent logs in the
  `<ts>_<uuid>/` folder): `type: "message"` lines with `message.role: "assistant"`,
  `message.model`, `message.provider`, `message.usage {input, output, cacheRead, cacheWrite,
  totalTokens, cost: {…, total}}`.

**Conflict with round 11 #4.** A live `omp usage` for Anthropic makes omp call the undocumented
endpoint whenever its cache is stale; Divider asking every 5 minutes would make Divider the cause.
Decision: live probes only per non-Anthropic provider (`omp usage --json --provider P` for each
provider of `omp usage accounts` other than `anthropic`); Anthropic accounts known to omp are read
from `--history` (local; whatever omp recorded on its own). Account readings carry the recording
time, so an old reading shows its age.

omp windows: `window.durationMs / 60000` = minutes; `scope.tier` (e.g. a model-specific weekly
window) becomes the window's `scope`; `amount.usedFraction × 100` = used %; `resetsAt` ms.
Only `unit: "percent"` limits are shown (others skipped until seen).

omp session log discovery: as Codex (R14), with the session cwd slug folder.

## R7 — Gemini CLI

Quota for free and Google One tiers moved to Antigravity CLI on 2026-06-18
([quota docs](https://geminicli.com/docs/resources/quota-and-pricing)); `/stats model` is
interactive only. Tokens: Gemini CLI records chats in `~/.gemini/tmp/<project-hash>/chats/
session-*.json` with per-message `tokens {input, output, cached, thoughts, tool, total}` and
`model` [UNVERIFIED: T002 checks a real file or upstream source; if the format is not there,
Gemini sessions show no usage line and the parser is dropped]. Gemini has no account chip.

## R8 — Account key

`key = "ak_" + hex(sha256(provider_family + "\n" + identity))[..16]`:

| Provider family | Identity | From |
|---|---|---|
| `anthropic` | `orgId + "\n" + lowercase(email)` | `claude auth status`, omp report metadata |
| `anthropic`, email only | `"email\n" + lowercase(email)` | omp history entries (they carry no `orgId`) without a known org account with that email; folded into the org account on the same host once exactly one with that email exists; across hosts the two keys stay separate — a duplicate chip, never a wrong merge |
| `openai` | `lowercase(email)` | `codex app-server` `account/read`, omp `openai-codex` metadata [UNVERIFIED field] |
| other omp providers | `provider + "\n" + (accountId or lowercase(email))` | omp metadata |
| unknown identity | `"local\n" + hostname + "\n" + config folder` | host-scoped; never merges across hosts |

Verified: for the owner's Claude account, `claude auth status` `orgId`/`email` equal omp's
`metadata.orgId`/`metadata.email` (compared without printing), so Claude Code and omp collapse to
one chip. Hashing keeps keys fixed-length and free of e-mail addresses; the label carries the
readable part (`Claude Max 20x · m…@…`, plan from `planTier`/`subscriptionPlan`/`plan_type`).

## R9 — Dollars

- Agent cost first: Claude status line `cost.total_cost_usd` (kept per conversation `session_id`,
  summed over the conversations of a Divider session), omp `usage.cost.total` (summed).
- Otherwise tokens × price table: Codex, Gemini, Claude with the status line off (and any session
  whose agent gave no cost). Codex `cached_input_tokens` are part of `input_tokens` upstream: cost =
  (input − cached) × input + cached × cache read + output × output [INFERENCE from Codex's usage
  semantics; checked in T002].
- Label: every amount is an estimate (`≈`); `billing != api` adds "API price".
- Price table: TOML shipped in the binary (`divider-core/src/usage/prices.toml`), override
  `<config>/divider/prices.toml` (same format, entries replace by `match`). Each entry: `match`
  (exact model id or a prefix ending in `*`), USD per million tokens for `input`, `output`, `cache_write`, `cache_read`,
  `source` (URL), `as_of` (date). Values are copied from the providers' price pages when T006 is
  done — none are written in this spec. First matching entry wins; override file first.
- No price → "no price" (FR-010); never a guess.

## R10 — Protocol

- New capability `usage` (spec 009 rule: every new method/notification needs one).
- Delivery alongside status: `status.subscribe {usage: true}` queues `status.snapshot`, then
  `usage.snapshot`, then the response; afterwards `usage.changed`. Reusing the status subscriber
  list and lock keeps one subscription, one re-subscribe path after reconnect, and ordering
  between `status.removed` and usage. A separate `usage.subscribe` was rejected (second subscriber
  registry, second reconnect path).
- `usage.changed` carries replaced records (`accounts`, `sessions`), coalesced to ≤ 1/s per
  connection (status uses 50 ms; usage changes come from file appends and status line runs, and
  1 s is invisible on a counter).
- `usage.get {refresh}` for the CLI (runs due probes, answers within 5 s).
- `usage.report {session, claude}` for the status line and hook commands.
- Error code 60 `USAGE_UNSUPPORTED`: client-side mapping when the daemon lacks the capability
  (010 uses 20–29, 011 30–39; 60–69 follows the per-spec decade).
- Relay (009 `instances`, 011 host links): the relaying daemon subscribes with `usage: true` when
  the other daemon offers `usage` and republishes session records with mapped ids; account records
  are merged only from same-host instances (FR-020).

## R11 — Persistence, restart, handover

`~/.divider/state/usage.json` (0600, atomic write, ≤ 1 write / 10 s): accounts (no secrets) and,
per session, `lineage`, id, agent, log paths, conversation ids and agent cost per conversation.
On start or `--resume` the daemon loads it: accounts always (dropped after 8 days without a
reading); session entries only when `lineage` matches (handover keeps ids and lineage — 009
`handover.md` step 8.4), then re-reads their files from offset 0 (dedupe makes it idempotent).

Rejected: adding usage to the 009 handover state (couples 014 to the handover format; the file is
needed for restarts anyway).

## R12 — Client merge

`UsageBoard` in `divider-client` keeps per host the last snapshot + changes. `accounts()` groups by
key; per window identity `(minutes, scope)` it takes the reading with the largest `observed_ms`
(ties: the host listed first), keeps that reading's `host` for the tooltip; `label`/`plan`/`billing`
from the freshest record. Never summed. Host disconnected or offline: its records stay with their
age (the desktop shows cached rows of offline hosts too, spec 011). Session records stay keyed by
`(host, session)` and are dropped on `status.removed` / a new snapshot without them.

## R13 — Look (Observatory)

- Account chips sit in a "Limits" block pinned to the bottom of the sidebar card, below the
  scrolling session list, one 30 px line per account: label (12 px SemiBold) then per
  shown window `5h 62%` with a 24 × 3 px meter (track faint, fill text) and `↻ 1h14` / `↻ Thu`
  (muted). Shown windows: the shortest unscoped window and the weekly unscoped window; scoped and
  other windows in the tooltip. More than 3 accounts: the block scrolls inside a 3-line maximum.
- No colour thresholds: DESIGN.md "one warm hue" (red-light = needs you) and round 11 #5 (no
  alerts). A full window reads `100%` with a full meter, weight unchanged.
- Session line: row line 2 = `host · message` left, `41k · ≈$1.20*` right (muted, tabular), message
  truncates first; omitted on needs-you rows. `*` marks an API-price estimate (subscription or
  unknown billing) and the Limits block then ends with a muted legend line `* ≈$ at API list price,
  not a bill` — the decision's "marked" must be visible, not only in a tooltip, and the row has no
  room for the words. Tooltip: kinds, model, cost source, "Estimate at API list price — not a
  bill" / "Estimate".
- TUI: sidebar footer lines `claude 5h 62% ↻1h14m · wk 81%` (muted; numbers in default fg),
  pane title adds `· 41k ≈$1.20*` (`*` as on the desktop; legend row `* ≈$ at API price` in the
  footer when any is shown).
- Contrast: chip and line text use existing tokens (text, muted) on the sidebar surface, already
  covered by the `glass.rs` contrast tests; the meter fill uses text, track faint (non-text, ≥ 3:1
  hairline rule applies to the fill).

## R14 — Reading cost (Principle VI)

- Discovery of a session's log runs when the session's agent becomes Codex/omp/Gemini, then every
  5 s until found, for at most 2 minutes after the agent starts.
- Tailing: per tracked file keep `(path, inode/file id, offset, partial line)`; read new bytes when
  the session's status changes and every 5 s while it is `working`; a line > 4 MiB is skipped;
  a file that shrank or changed identity is re-read from 0 with the dedupe map reset.
- Probes and `claude auth status` run only while ≥ 1 connection subscribed with usage or a
  `usage.get` is pending; one probe per account home at a time; 10 s limit; killed with the
  process tree on timeout.
- Idle cost: no subscriber → no probes; files are read only on status changes of live agent
  sessions.

## R15 — Security notes

- Allowed reads: Claude transcripts under `<config>/projects/`, Claude settings files for the
  status line lookup (`statusLine` only), Codex `sessions/` rollouts, omp `agent/sessions/` logs,
  Gemini `tmp/*/chats/`, Divider's own state and price files. Everything else is out of bounds —
  enforced by one path check in `usage/files.rs` and a test (SC-006).
- Never read: `~/.claude/.credentials.json`, `~/.claude.json`, keychains, `$CODEX_HOME/auth.json`,
  omp's credential stores, Gemini `oauth_creds.json`. Probes run the tools, which read their own
  credentials.
- Spawned tools get the daemon's environment plus the account home variable (`CODEX_HOME`,
  `CLAUDE_CONFIG_DIR`) — no session secrets (spec 010 values never reach probes).
- `usage.report` comes from inside a session (same user): sizes bounded (16 KiB), numbers range-
  checked (0–100 %, timestamps within ±1 year), strings sanitised, transcript path checked (R3).
- Agent OAuth tokens are never vault material (spec 010 research #14) and never pass through
  Divider.

## R16 — Dependency contracts assumed

| Spec | Point used | Status |
|---|---|---|
| 009 | `HelloParams/HelloResult.capabilities` and the capability rule (`contracts/protocol-v2.md`); `lineage`; handover keeps ids and lineage (`contracts/handover.md` step 8.4); `instances` relay forwarding table (`contracts/instances.md`) | merged; `capability::{STREAMS,HANDOVER,INSTANCES}`, `HelloResult.lineage` (`Daemon::build` keeps it on `--resume`), `relay.rs` republishes status with mapped ids through the status hub |
| 010 | `SessionInfo.keys[].env` (`data-model.md` "Key badge") to classify API billing | merged; key env values are part of the spawn environment `Daemon::create` builds, so the spawn-environment check sees them — no separate badge lookup |
| 011 | desktop `HostState`, startup watch set and cached rows (`contracts/desktop.md`, `contracts/hosts.md` "Startup policy"); host links reuse the 009 relay (research R9) | merged; the desktop's `remote::watch_host` feeds every watched host (local, pinned, recent, opened) — usage rides on that feed; host links are `relay::Mode::Link` |
| 003 | settings file and wrapper (`contracts/claude-hooks.md`), `status.subscribe` ordering (`contracts/status-rpc.md`) | on main; `status/hooks.rs` `install`/`setup_for`/`windows_setup` (argv, PowerShell function, `BASH_FUNC_claude%%`) |
| 004 | `--host` rule, error output, exit codes (`contracts/cli.md`), manual limits (`contracts/skill.md`) | on main |
| 012/013 | error codes 40 (paste) used; 50–59 unused; 60 free | `USAGE_UNSUPPORTED = 60` |

Drift found when implementing (2026-12-04, upstream pinned in fixture headers):

- Codex `codex-rs` at `6943c606257ab7c04937708cbd88bfc47fc725ef`: rollout `TokenUsage` gained
  `cache_write_input_tokens`; app-server v2 `account/rateLimits/read` returns
  `{rateLimits: {primary, secondary, planType, limitId…}, rateLimitsByLimitId}` with windows
  `{usedPercent, windowDurationMins, resetsAt}`; `account/read` returns `{account: {type: "chatgpt",
  email, planType} | {type: "apiKey"} | null, requiresOpenaiAuth}`. Upstream's own clients send
  JSON-RPC messages without the `jsonrpc` member; Divider does the same.
- Gemini CLI at `d2d10b90a3213704c77c31b58cbb5669cfdadecd`: chats are now JSONL
  (`<home>/tmp/<project id>/chats/session-*.jsonl`), the project folder is a registry short id
  instead of the path hash, the first record carries `projectHash` = sha256(project root), and a
  message is appended again (same `id`) when its `tokens` arrive; `$set.messages` rewrites the list.
  Parser and discovery follow this (decision 13 below).
- omp session folders: `--<cwd without the leading "/", "/" → "-">--` (verified on the VPS).

## Decisions taken while the owner was away

1. Dollars always shown, `≈` on every amount, "API price" label unless billing is known to be an
   API key (round 11 #3).
2. Status line chained via the session-only settings; global switch `[usage] claude_statusline`;
   no per-session switch beyond spec 003's `--no-hooks` (round 11 #4).
3. No alerts, no colour thresholds (round 11 #5, DESIGN.md).
4. omp's live Anthropic reading is never triggered by Divider; omp history is used instead (R6).
5. Claude identity from `claude auth status --json`, not `~/.claude.json` (R4).
6. Codex `app-server` and omp probes only while a client watches usage or the CLI asks, ≤ 1 per
   5 min per account home; no switch to disable them (they use the owner's own tools and
   credentials; no speculative option).
7. No usage history, burn rate or time-to-limit estimates in v1.
8. Error code range 60–69; capability `usage`; ADR-025.
9. Prices are not written into the spec; the table is filled from providers' pages at
   implementation time with source and date per entry.

## Decisions taken during implementation

10. Removing an account (rekey of a provisional account, 8-day expiry) makes the next coalesced
    push a full `usage.snapshot` instead of `usage.changed`; clients already replace a host's
    records on a snapshot, so a provisional chip never lingers. No protocol change.
11. Codex `cache_write_input_tokens` is treated as part of `input_tokens` (input price), like
    upstream's `non_cached_input()`; cache_write stays 0 for Codex.
12. The `codex app-server` exchange omits the `jsonrpc` member (upstream clients do); it reads
    `rateLimits` (the single-bucket view) and ignores `rateLimitsByLimitId`.
13. Gemini: only the JSONL chat format is read (legacy whole-file `.json` chats are closed
    files of older versions); discovery = newest `session-*.jsonl` under `<home>/tmp/*/chats/`
    modified after the agent was first seen whose first record's `projectHash` equals
    sha256(session cwd); dedupe by message `id`, last wins; tokens: input = `input − cached +
    tool`, cache_read = `cached`, output = `output + thoughts`.
14. The process start time of the cwd/time discovery rule is the time Divider first saw the agent
    in the session minus 5 s (the foreground poll runs every second); Linux tries the `/proc` fd
    scan of the session's process tree first.
15. Binaries for probes: the executable of the last agent process seen in a session (Linux
    `/proc/<pid>/exe`, dropped once the file is gone, e.g. after a Claude Code update), else daemon
    `PATH`, else `~/.local/bin` (Claude Code's native install) — the same rule for `claude`,
    `codex` and `omp`.
16. The usage worker is one daemon thread (file reads and probe bookkeeping never run on the async
    runtime); probes run on their own threads and report back to it.
17. Desktop tests (T019/T020/T026): GPUI does not build on the Linux VPS, so the Limits block, row
    usage text and "Show usage" overlay are tested through their view models in `roster.rs`
    (`AccountChip`, `ChipLayout`, `RowUsage`, `UsageOverview`: 1 account with scoped windows,
    reset, stale, truncation order, needs-you rows, removal); the GPUI code is compile- and
    clippy-checked through `scripts/xwin.sh`. The overlay lists every session with usage, needs-you
    ones included (the row hides its text, the overlay is the full table), and follows the roster
    while open.
18. Found in the live run (T039): `usage.json` is shared by the host's daemons, so saving merges
    the accounts already in the file — which brought back accounts this daemon had removed (the
    rekeyed provisional host account, the folded email-only account) on every save and restart.
    The daemon now remembers the keys it removed and drops their stored copies when saving;
    email-only copies in a loaded file fold at start.

## Live runs

**2026-12-04, VPS (T039, reduced scope: one tiny Claude prompt, no 30-minute run).** The debug build
of `divider` against a fresh local daemon in the owner's `~/.divider`; real `claude` and `omp`,
no Codex or Gemini installed. Identifiers left out.

- `divider usage --host local --json` before any session (refresh): answered in 1.2 s with one
  Anthropic account from omp's local history (`Claude · <masked email>`): `wk` 9 % and `wk fable`
  10 %, both resetting in about 123 h, read 4 min earlier. No session records.
- One Claude Code session, one prompt ("reply ok"): the owner's own status line showed unchanged
  inside Claude Code (chained). The counter then showed one account `Claude Max 20x` (plan from
  `claude auth status`), `wk` 8 % from the Claude Code status line (fresher than omp's 9 %, not
  summed) and `wk fable` 10 % from omp's history; the email-only omp account folded into it. The
  status line input carried no 5-hour window at that moment. Session: `claude`, model
  `claude-fable-5-2`, 54k tokens (32.1k cache write, 22.0k cache read), ≈$0.52 as Claude Code's own
  estimate, billing subscription.
- The first status line report came before the transcript file existed, so its path was refused
  once (logged); later reports added it and the totals came from the file.
- Divider's files (`state/usage.json`, settings files, logs) contain no email address and nothing
  token-like; labels hold only the masked email.
- Finding: the stored file kept the removed provisional and email-only accounts (decision 18).
  Re-checked with the fix and no prompt (a Claude session only, for the identity probe): the
  email-only copy folded at start, the provisional account went after the probe, and
  `usage.json` then held the one real account. The daemon was stopped and the files of this run
  removed from `~/.divider`.
