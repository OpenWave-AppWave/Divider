# Contract: `divider usage` and the agent manual

Follows spec 004 `contracts/cli.md` (target host rule, error output, exit codes, JSON when piped).

## `divider usage [--json] [--host HOST] [--no-refresh]`

- Target: `--host HOST` (`local`, `wsl:<distro>`, an SSH host); without it, inside a Divider
  session the session's daemon (`DIVIDER_SOCKET`); outside one, exit 1 `no host given (and not
  inside a Divider session)` (spec 004 rule).
- Calls `usage.get {refresh: true}` (`--no-refresh`: `false`); prints the result.
- Daemon without `usage`: exit 1, `divider: the Divider daemon on HOST is older than this client
  (no usage)`; JSON error code `usage_unsupported`.

### Terminal output

```text
ACCOUNT                        WINDOW    USED  RESETS          SOURCE                AGE
Claude Max 20x · m…@d…         5h         62%  in 1h14m        claude status line    2m
                               wk         81%  Thu 09:00       claude status line    2m
                               wk fable   11%  Thu 09:00       omp (recorded)        41m
Codex plus · j…@e…             wk         12%  Mon 18:30       codex app-server      4m

SESSION  NAME      AGENT   MODEL              TOKENS   COST
7        api       claude  claude-opus-5-5      412k   ≈$3.10 API price est.
9        reviewer  codex   gpt-5-codex           88k   ≈$0.41 API price est.
12       notes     gemini  gemini-3-pro          12k   no price
```

- `USED` right-aligned integer percent; a passed reset prints `reset` in `USED` and `-` in
  `RESETS`; `AGE` = age of the reading (`now`, `2m`, `3h`, `2d`); a reading older than 10 min
  has its age in the default colour, newer ones muted.
- `RESETS`: `in 1h14m` under 24 h, weekday + local time under 7 days, else date.
- No accounts: `no limit readings yet`; no sessions: the session table is left out.
- Colours: muted for `SOURCE`, `AGE` (fresh) and the cost label; nothing else coloured
  (no thresholds); plain when not a terminal or `NO_COLOR`.

### JSON (piped or `--json`)

The `UsageSnapshot` exactly as received (data-model.md), one document:

```json
{"now_ms": 1796111251023,
 "accounts": [{"key": "ak_3f9c0a1b2c3d4e5f", "provider": "anthropic", "label": "Claude Max 20x · m…@d…",
   "plan": "max_20x", "billing": "subscription", "merge": "global", "observed_ms": 1796111131023,
   "windows": [{"minutes": 300, "used_pct": 62.0, "resets_ms": 1796115691000,
                "observed_ms": 1796111131023, "source": "claude_statusline"}]}],
 "sessions": [{"session": 7, "agent": "claude", "account": "ak_3f9c0a1b2c3d4e5f",
   "model": "claude-opus-5-5", "tokens": {"input": 812, "output": 40211, "cache_write": 51022,
   "cache_read": 320114}, "cost_usd": 3.1, "cost_source": "agent", "billing": "subscription",
   "observed_ms": 1796111131023}]}
```

### Exit codes

0 success; 1 connection/daemon error or older daemon; 2 usage (clap). Nothing else.

## Agent manual (`crates/divider-proto/src/skill.md`)

Adds one short section (≤ 400 bytes), keeping the whole manual < 8192 bytes (spec 004 SC-006 test):

```text
## Usage and limits
divider usage --json      # your accounts' 5h/weekly windows (used %, reset) and each session's tokens and ≈$ cost
Check it before starting several helpers. Dollars are estimates, not bills.
```

Every `divider …` line in it parses with the shipped CLI parser (existing test).

## `divider hook claude-statusline` (hidden)

contracts/claude-statusline.md.
