# Contract: usage sources read by the daemon

Implements FR-004–FR-010, FR-021. Research R3–R9, R14, R15. Module `crates/divider-core/src/usage/`.
Every parser skips unknown fields and unknown line types, and skips (never fails on) malformed lines.

## Which agent, which home

A session is tracked when its `SessionStatus.agent` (spec 003) is `claude`, `codex`, `omp` or
`gemini`. Account homes come from the session's spawn environment:

| Agent | Home | Default |
|---|---|---|
| claude | `CLAUDE_CONFIG_DIR` | `~/.claude` |
| codex | `CODEX_HOME` | `~/.codex` |
| omp | — | `~/.omp/agent` |
| gemini | — | `~/.gemini` |

(`~` = the daemon user's home; Windows `%USERPROFILE%`.)

## Allowed paths (enforced by `usage/files.rs::allowed`, tested)

| Agent | Pattern (after canonicalisation) |
|---|---|
| claude | `<home>/projects/*/*.jsonl`, `<home>/projects/*/*/subagents/*.jsonl`; settings lookup files of contracts/claude-statusline.md (read by the hook command, not the daemon) |
| codex | `<home>/sessions/*/*/*/rollout-*.jsonl` |
| omp | `<home>/sessions/*/*.jsonl`, `<home>/sessions/*/*/*.jsonl` |
| gemini | `<home>/tmp/*/chats/session-*.jsonl` |
| Divider | `~/.divider/state/usage.json`, `<config>/divider/prices.toml` |

Any other path is refused before opening. Never opened: `.credentials.json`, `~/.claude.json`,
`auth.json`, `oauth_creds.json`, keychains, omp credential stores.

## Claude Code transcripts

- Files: every `transcript_path` reported for the session (contracts/claude-statusline.md) plus
  `<dir>/<stem>/subagents/*.jsonl` next to it (`<stem>` = file name without `.jsonl`).
- Records: lines with `type == "assistant"` and `message.usage`. Key `message.id + ":" +
  requestId` (either missing → the line's `uuid`). Last record per key wins.
- Tokens: `input_tokens` → input, `output_tokens` → output, `cache_creation_input_tokens` →
  cache_write, `cache_read_input_tokens` → cache_read. Model: `message.model` of the newest record.
- Cost: agent cost (`ClaudeReport.cost_usd`, summed over conversations) when any report carried
  one; else price table per record (model of that record).

## Codex rollouts

- Discovery (R14): Linux — `rollout-*.jsonl` among `/proc/<pid>/fd/*` of the session's foreground
  process and its descendants; otherwise / not found — the newest `<home>/sessions/Y/M/D/rollout-*.jsonl`
  (today and yesterday's folders) created at or after the Codex process start whose first line is
  `session_meta` with `payload.cwd` equal to the session's cwd. More than one candidate →
  `ambiguous` (no usage). Retried every 5 s for 2 minutes after the process starts.
- Records: `type == "turn_context"` → model `payload.model`. `type == "event_msg"` with
  `payload.type == "token_count"`:
  - `payload.info.total_token_usage` → tokens (cumulative; the last one wins): input =
    `input_tokens − cached_input_tokens`, cache_read = `cached_input_tokens`, output =
    `output_tokens` (includes `reasoning_output_tokens` upstream; not added twice), cache_write = 0;
  - `payload.rate_limits` → account windows of the session's Codex account (until `account/read`
    has given the identity: a provisional `merge: host` account keyed by `CODEX_HOME`, rekeyed
    later, as for Claude in contracts/rpc.md): for each of `primary`,
    `secondary` that is non-null with `used_percent` and `window_minutes`: window `minutes =
    window_minutes`, `used_pct = used_percent`, `resets_ms = resets_at × 1000` (when present),
    `observed_ms` = the line's `timestamp`, source `codex_rollout`. Skip the whole snapshot when
    `limit_id == "premium"` or both windows are null. `plan_type` → plan and billing
    `subscription`.
- Cost: price table.

## omp session logs

- Discovery: as Codex, in `<home>/sessions/<slug>/` where `<slug>` = omp's encoding of the session
  cwd (`/` → `-`, wrapped in `--…--`; derived from existing folders, research R6): the newest
  `*.jsonl` created after the omp process start, plus the files of its `<stem>/` folder.
- Records: `type == "message"` with `message.role == "assistant"` and `message.usage`; each line
  counts once (key: the line's `id` when present, else file + offset). Tokens: `input`, `output`,
  `cacheWrite`, `cacheRead`. Cost: `usage.cost.total` (agent cost). Model `message.model`.
- Account: the session links to an omp account only when omp has exactly one account for
  `message.provider`.

## Gemini CLI chats [format verified 2026-12-04 against upstream `d2d10b90`, research R16]

- Discovery: newest `<home>/tmp/*/chats/session-*.jsonl` modified after the gemini process start
  whose first record's `projectHash` equals sha256(session cwd); ambiguous → none.
- JSONL, read incrementally like the other logs: message records (`type == "gemini"`, `id`,
  `model`, `tokens {input, output, cached, thoughts, tool}`) — a message is appended again with
  the same `id` when its tokens arrive, so key = `id`, last wins; `$set.messages` records carry
  messages the same way. Tokens: input = `input − cached + tool`, cache_read = `cached`, output =
  `output + thoughts`.
- Cost: price table. No account.

## Probes (run tools; never for Claude limits)

Common: start only when due (data-model `ProbeState`); environment = daemon environment + the home
variable; stdin closed unless stated; stdout ≤ 1 MiB; 10 s limit then kill the process tree;
exit status ≠ 0 or unparseable output → logged, `last_run_ms` set (no retry before 5 min).

### `claude auth status --json`

Run with `CLAUDE_CONFIG_DIR=<home>` (only when the session set it). Keep `email`, `orgId`,
`orgName`, `subscriptionType`, `planTier`, `authMethod`, `apiProvider`; drop the rest at parse
time. `loggedIn == false` → identity unknown. Identity → account key (research R8); label
`Claude <plan>` + `· ` + masked email (`m…@d…`); billing `subscription` when `authMethod ==
"claude.ai"`, `api` for API-key methods, else `unknown`. Due: first Claude session per home, then
every 30 min while Claude sessions of that home exist.

### `codex app-server`

Binary: the executable of the last Codex foreground process seen on this host (when it still
exists), else `codex` on the daemon's `PATH`; none → never due. Exchange (newline-delimited
JSON-RPC on stdin/stdout, without the `jsonrpc` member as upstream clients send it):

1. → `{"id":1,"method":"initialize","params":{"clientInfo":{"name":"divider","version":"<ver>"}}}`
2. → `{"method":"initialized"}`
3. → `account/read` (id 2) → identity (`email`), plan, billing (`chatgpt` → subscription,
   `apiKey` → api).
4. → `account/rateLimits/read` (id 3) → `rateLimits` windows `{usedPercent, windowDurationMins, resetsAt}` (same rules as rollouts; source
   `codex_app_server`, `observed_ms` = arrival).
5. Close stdin; wait ≤ 2 s for exit, then kill.

Result field names are pinned in T002 from upstream `app-server-protocol` v2 types (fixtures
`usage/testdata/codex-app-server/*.jsonl`). An error result or no account → back off 1 h.
Due: a Codex rollout or session was seen on this host within 7 days, and no reading of that home
is newer than 5 min.

### omp

Binary: `omp` on the daemon's `PATH`, or the executable of the last omp foreground process; none →
never due. Due: an omp session log exists under `<home>/sessions` modified within 7 days, and no
omp-sourced reading is newer than 5 min.

1. `omp usage accounts --json` → providers.
2. For each provider other than `anthropic`: `omp usage --json --provider <provider>` → for each
   report: identity from `metadata` (`accountId`, `email`, `orgId`), label from
   `metadata.subscriptionPlan`, windows from `limits[]` with `amount.unit == "percent"`:
   `minutes = window.durationMs / 60000`, `scope = scope.tier`, `used_pct = amount.usedFraction
   × 100`, `resets_ms = window.resetsAt`, `observed_ms = fetchedAt`, source `omp`. Provider family:
   `openai-codex` → `openai`; others as is.
3. If `anthropic` is among the providers: `omp usage --history --json --days 1` → for each
   `(accountKey, limitId)` the entry with the largest `recordedAt`. Identity: history entries
   carry `email` and `accountId` but no `orgId`, so the entry joins the Anthropic account on this
   host whose identity has the same lowercase email when exactly one exists (from
   `claude auth status` or the stored file); otherwise it gets an email-only account (research R8
   row "anthropic, email only"), folded into the org account as soon as exactly one org account
   with that email appears on this host. Window from `limitId` (`anthropic:5h` → 300,
   `anthropic:7d` → 10080, a third segment → `scope`), `used_pct = usedFraction × 100`,
   `resets_ms = resetsAt`, `observed_ms = recordedAt`, source `omp_history`.
   **Never** `omp usage --json` without `--provider`, and never with `--provider anthropic`.

## Price table

Format: data-model.md `PriceTable`. Cost of a record = Σ kind tokens × price / 1e6. Matching:
override entries, then shipped entries, first `match` hit on the model id (exact, or prefix for a
trailing `*`). Shipped table:
`crates/divider-core/src/usage/prices.toml`, one entry per current model family of Anthropic,
OpenAI (Codex models) and Google (Gemini), copied from the providers' public price pages with
`source` and `as_of` (task T006). A test checks every entry has a source URL and a date.
