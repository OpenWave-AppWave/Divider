# Data Model: Usage and Subscription Limits Counter

Times are Unix milliseconds (`*_ms`) unless named otherwise. Percentages are `f32` 0.0–100.0.

## Protocol (`divider-proto/src/rpc.rs`, capability `usage`)

### UsageSnapshot (`usage.snapshot` params, `usage.get` result)

| Field | Type | Rule |
|---|---|---|
| `now_ms` | u64 | daemon clock when built (clients compute ages against it, not their own clock) |
| `accounts` | [AccountUsage] | ordered by `key` |
| `sessions` | [SessionUsage] | ordered by `session` |

### AccountUsage

| Field | Type | Rule |
|---|---|---|
| `key` | string | `ak_` + 16 lowercase hex (research R8); identity of the merge |
| `provider` | string | `anthropic` \| `openai` \| an omp provider id, `[a-z0-9-]{1,32}` |
| `label` | string | ≤ 80 chars, e.g. `Claude Max 20x · m…@…`; shown as is |
| `plan` | string? | ≤ 40 chars (`max_20x`, `plus`, `Max 20x`) |
| `billing` | enum | `subscription` \| `api` \| `unknown` |
| `merge` | enum | `global` (identity known) \| `host` (fallback key, never merged across hosts) |
| `windows` | [LimitWindow] | ≤ 16; ordered by `minutes`, then `scope` |
| `observed_ms` | u64 | newest `observed_ms` of its windows or identity |

### LimitWindow

| Field | Type | Rule |
|---|---|---|
| `minutes` | u32 | window length, 1–525600; identity part 1 |
| `scope` | string? | model-specific window (`fable`), `[A-Za-z0-9_.-]{1,32}`; identity part 2 |
| `used_pct` | f32 | 0–100, clamped |
| `resets_ms` | u64? | absent when the source gives none |
| `observed_ms` | u64 | time of the reading (status line arrival, rollout record time, probe end, omp `recordedAt`/`fetchedAt`) |
| `source` | enum | `claude_statusline` \| `codex_rollout` \| `codex_app_server` \| `omp` \| `omp_history` |

Derived (clients): `label` = 300 → `5h`, 10080 → `wk`, 1440 → `day`, multiple of 60 below 48 h →
`<h>h`, else `<d>d`; scope appended (`wk fable`). `is_reset` = `resets_ms ≤ now_ms`.
`is_stale` = `now_ms − observed_ms > 600000`.

### SessionUsage

| Field | Type | Rule |
|---|---|---|
| `session` | u64 | session id on this daemon (relayed sessions: the mapped id) |
| `agent` | string | `claude` \| `codex` \| `omp` \| `gemini` |
| `account` | string? | `AccountUsage.key` when known |
| `model` | string? | last model seen, ≤ 64 chars |
| `tokens` | Tokens | totals over every conversation of the session |
| `cost_usd` | f64? | ≥ 0; absent = no price |
| `cost_source` | enum | `agent` (agent's own figure) \| `table` \| `none` |
| `no_price_model` | string? | set with `cost_source: none`: the model without a price |
| `billing` | enum | as AccountUsage, per session (research R4) |
| `observed_ms` | u64 | last change |

### Tokens

`{input: u64, output: u64, cache_write: u64, cache_read: u64}`; `total` = sum (derived). Codex:
`input` excludes cached input, `cache_read` = cached input, reasoning output counted in `output`.

### Params

| Type | Fields |
|---|---|
| `StatusSubscribeParams` (spec 003, extended) | `usage: bool` (default `false`; sent only when `usage` is negotiated) |
| `UsageGetParams` | `refresh: bool` (default `true`) |
| `UsageChanged` (`usage.changed` params) | `now_ms`, `accounts: [AccountUsage]`, `sessions: [SessionUsage]` — each replaces the record with the same key / session |
| `UsageReportParams` | `session` (id or name, spec 002), `claude: ClaudeReport` |
| `ClaudeReport` | `session_id` (≤ 64, `[A-Za-z0-9-]`), `transcript_path?` (≤ 4096), `model?` (≤ 64), `cost_usd?` (0–100000), `rate_limits?: {five_hour?: Rl, seven_day?: Rl}`; `Rl` = `{used_percentage: 0–100, resets_at?: Unix s}`. Whole params ≤ 16 KiB. |

Error code 60 `USAGE_UNSUPPORTED` (client side: capability not negotiated).

## Daemon (`divider-core/src/usage/`)

### UsageHub (`mod.rs`)

| Field | Rule |
|---|---|
| `accounts` | map key → AccountState |
| `sessions` | map session id → SessionTracker |
| `dirty` | accounts/sessions changed since the last publish; flushed ≤ 1/s to subscribers with usage |
| `probes` | map account home (`CODEX_HOME`, omp agent dir, `CLAUDE_CONFIG_DIR`) → ProbeState |
| `store` | path of `state/usage.json`; last write time (≤ 1 write / 10 s) |

Published under the status hub's lock so a subscriber sees `status.snapshot`, `usage.snapshot`,
then later changes in order (spec 003 ordering rule).

### AccountState

`key`, `provider`, `label`, `plan`, `billing`, `scope`, `identity_source` (`claude_auth` |
`codex_account` | `omp` | `fallback`), `windows: map (minutes, scope) → LimitWindow`.

Update rule: a reading replaces a window only if its `observed_ms` ≥ the stored one. A reading
that omits a window leaves it. Dropped when every `observed_ms` is older than 8 days.

### SessionTracker

| Field | Rule |
|---|---|
| `agent` | from `SessionStatus.agent` when it is one of the four |
| `home` | account home from the session's spawn environment (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`), default per agent |
| `files` | [TrackedFile] ≤ 64 (transcripts + subagent files, rollout, omp logs, Gemini chat) |
| `requests` | Claude/omp: map request key → Tokens (last values win); Codex: last cumulative Tokens |
| `conversation_cost` | map conversation id → USD (agent-reported) |
| `api_env` | the session environment names `ANTHROPIC_API_KEY`/`ANTHROPIC_AUTH_TOKEN`/`OPENAI_API_KEY`/`CODEX_API_KEY` (names only, spawn env or 010 key badges) |
| `discovery` | `searching {until_ms}` \| `found` \| `ambiguous` \| `none` |

### TrackedFile

`path` (canonical), `file_id` (inode/dev or Windows file index), `offset: u64`, `partial: Vec<u8>`
(≤ 4 MiB; longer line → skipped until the next newline).

### ProbeState

`kind` (`claude_auth` | `codex_app_server` | `omp_live` | `omp_history`), `last_run_ms`,
`running: bool`, `backoff_until_ms` (1 h after "not signed in"). Due when no reading of its
accounts is newer than 5 min (30 min for `claude_auth`), not running, not backed off, and a
subscriber with usage exists or a `usage.get` waits.

### Stored file `~/.divider/state/usage.json` (mode 0600)

```json
{"version": 1,
 "accounts": [AccountUsage, …],
 "sessions": [{"lineage": "…", "session": 7, "agent": "claude", "home": "/home/kc/.claude",
               "files": ["/home/kc/.claude/projects/…/abc.jsonl"],
               "conversation_cost": {"abc": 1.23}}]}
```

Unknown `version` → ignored and rewritten. No token counts are stored (rebuilt from files).

### PriceTable (`prices.rs`, `prices.toml`)

```toml
[[model]]
match = "claude-opus-*"          # exact model id, or a prefix ending in `*`
input = 0.0                      # USD per million tokens (values filled in T006)
output = 0.0
cache_write = 0.0
cache_read = 0.0
source = "https://…"
as_of = "2026-12-01"
```

Override `<config>/divider/prices.toml` read at daemon start and on `usage.get`; entries of the
override are tried first. Invalid file → logged, shipped table only.

### Settings (`settings.rs`, extended)

`[usage] claude_statusline: bool` (default `true`).

## Client (`divider-client/src/usage.rs`)

### UsageBoard

| Field | Rule |
|---|---|
| `hosts` | map host address → `{now_ms, received_at: Instant, accounts: map key → AccountUsage, sessions: map id → SessionUsage}` |

- `apply(host, UsageEvent)`: `Snapshot` replaces the host's maps; `Changed` replaces records.
- `remove_session(host, id)` on `status.removed`; `forget(host)` only when the owner removes the
  host (offline hosts keep their records).
- Ages shown use the host's `now_ms` plus the time since `received_at`, so the client's own
  clock never matters. Freshness across hosts compares `observed_ms` directly (host clocks are
  assumed NTP-synchronised; a skewed host can at worst win a tie it should lose by its skew).

### MergedAccount

`key`, `label`, `plan`, `billing`, `windows: [MergedWindow]` (ordered as LimitWindow),
`hosts: [String]` (every host that reported the account). `merge: host` accounts are merged only
within their host (key already contains the host).

### MergedWindow

LimitWindow fields + `host` (where the chosen reading came from) + `age_ms`.

## Desktop (`divider-desktop`)

### AccountChip (view model, `roster.rs`)

`label`, `windows_shown` (shortest unscoped + weekly unscoped, at most 2), per window
`text` (`5h 62%` / `5h reset`), `meter` (0.0–1.0; none when reset), `reset_text` (`↻ 1h14` under
24 h, `↻ Thu` under 7 days, else date), `stale_text` (`12m ago` when stale), `tooltip` lines.

### Row (spec 008, added)

`usage: Option<String>` (`41k · ≈$1.20*`, `41k · ≈$1.20` for API billing, `41k · no price`), `usage_tooltip: Vec<String>`; `None`
for needs-you rows and non-agent sessions.

Number format: tokens `999`, `1.2k`, `41k`, `1.2M`; dollars `≈$0.04`, `≈$1.20`, `≈$12`, `≈$1.2k`.

## CLI (`divider-cli/src/usage.rs`)

Table columns and JSON: contracts/cli.md.

## TUI (`divider-cli/src/tui/`)

Footer lines (contracts/ui.md "TUI"), pane-title suffix.
