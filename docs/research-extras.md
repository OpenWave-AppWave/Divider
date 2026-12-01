# Research: screenshots, usage limits, issue tasks, history search, auto-update (2026-12-01)

Four scout reports before the specs. Owner answers: docs/decisions.md (round 11).

---


## Summary

No terminal protocol can carry the client's clipboard image to a program running on the far side of SSH. OSC 52 only carries text. The kitty clipboard protocol, OSC 5522, can carry other MIME types, but only kitty and libghostty-vt implement it ([table](https://control-codes.page/osc/kitty-clipboard/)). I don't think Windows Terminal supports it [unverified]. Every agent's own Ctrl+V or Alt+V reads the clipboard **of the machine the agent runs on**. Over SSH there is no clipboard there, so it fails.

What does work everywhere is a **bracketed paste of an image path that exists on the host**. Emdash v1.2.6 ships exactly this for remote terminals: it uploads the file first, then inserts the path ([changelog](https://emdash.com/changelog)). Divider should do the same.

## Findings

| Agent / tool | Clipboard key | Pasted path |
|---|---|---|
| Claude Code | Ctrl+V; Alt+V on Windows. On Linux it calls `xclip`/`wl-paste`. | A pasted or dragged path is attached straight away as `[Image #N]`. It accepts PNG/JPEG/GIF/WebP and downscales anything over 2000 px ([harnessnotes](https://harnessnotes.com/image-input), [docs](https://code.claude.com/docs/en/common-workflows)). |
| Codex CLI | Ctrl+V or Alt+V. It reads X11 directly (arboard). | Only a **single** pasted path is attached, and only if Codex can read the image's dimensions. A path typed as text stays text, which the agent can open with `view_image` ([harnessnotes](https://harnessnotes.com/image-input)). |
| omp | Ctrl+V; Alt+V on Windows Terminal. Supports `OMP_CLIPBOARD_IMAGE_COMMAND`. | `@path` attaches the image. A plain path is read later by the agent's read tool ([keybindings](https://github.com/can1357/oh-my-pi/blob/main/docs/keybindings.md), [PR #12929](https://github.com/can1357/oh-my-pi/pull/12929)). |
| Warp | Image paste over SSH is broken ([#8692](https://github.com/warpdotdev/warp/issues/8692)). | – |
| T3 Code | A chat composer with real attachments. Its mobile web version can't add images ([#2803](https://github.com/pingdotgg/t3code/issues/2803)). [unverified, from a synthesized search answer] | – |
| VS Code Remote | Needs third-party extensions such as [ssh-image-paste](https://github.com/fergmar/ssh-image-paste). | – |

- **Clipboard shims are another route.** [cc-clip](https://github.com/ShunmeiCho/cc-clip) installs fake `xclip`/`wl-paste` on the host and fetches the image back through an SSH reverse tunnel. Codex reads X11 itself, so cc-clip has to run Xvfb for it. That's a fragile route; keep it for v2.
- **One claim I don't trust.** A [Claude Code issue](https://github.com/anthropics/claude-code/issues/69330) says remote paste once worked "via OSC 52". OSC 52 carries only text, so treat that report as anecdote.
- **GPUI on Windows already reads clipboard images.** `gpui-fast-windows-0.1.19/src/clipboard.rs:92-130` returns the first image format it finds: PNG, JFIF or GIF, or CF_DIB converted to BMP. It also returns file lists (CF_HDROP as `ExternalPaths`). Divider's paste today (`crates/divider-desktop/src/terminal/state.rs:577`) only takes text.
- **Protocol limit.** Spec 009 frames are at most 1 MiB (`contracts/protocol-v2.md:8`), so a screenshot needs a byte stream, not a single RPC.
- **Numbering conflict.** `streams.md` says specs **011 (files) and 014 (ports)** add the first production stream kinds. `decisions.md:139` puts files at **012** and ports at **015**. This should be fixed in the docs.

## Recommended v1 design

**Daemon**
- Adds one stream kind, `paste.put`, with params `{session, name_hint, mime, size, sha256}`. It accepts PNG, JPEG, WebP and GIF up to 20 MiB, and other files up to 100 MiB for drag-and-drop.
- Writes to a temp file, checks the sha256, then renames. This follows the upload rules in `research-m2.md:61`, so spec 012 can extend the kind instead of adding a second upload convention.
- Replies with the absolute host path:
  - Unix: `~/.divider/paste/<session>/<utc-ts>-<sha8>.png`, directory `0700`, files `0600`.
  - Windows host: `%USERPROFILE%\.divider\paste\…`.
- Use `paste/`, not `run/<inst>`. Files under `run/<inst>` would be orphaned when spec 009 hands the session to a new daemon version.
- Never write into the worktree, so nothing ends up in a commit.
- Cleanup: a sweep at startup and every hour deletes files older than 24 h, and a session's folder 1 h after the session ends. A per-host cap of 512 MiB evicts the oldest files first.

**Desktop**
- Triggers: Ctrl+Shift+V, right-click and Shift+Insert. Also Ctrl+V and Alt+V, but only when the clipboard holds an image and no text; otherwise the key reaches the program as it does today (FR-005).
- Format handling: BMP or DIB from the Windows clipboard, and TIFF from macOS, are re-encoded to PNG with the `image` crate the desktop already depends on. PNG, JPEG, WebP and GIF go through unchanged; the agents resize them themselves.
- Uploads go over `Client::open_stream` with a progress chip, and Esc cancels.
- When the upload finishes, the desktop bracket-pastes the path through the existing `TerminalInput::Paste`, without Enter.
- What gets pasted depends on the agent kind from spec 003:
  - Claude Code and Codex: the quoted path plus a space. Several images become **separate pastes**, because Codex only attaches a single path.
  - omp: `@path` [unverified that `@` attaches mid-prompt].
  - A shell or an unknown program: a shell-quoted path.
- Files dropped onto a terminal pane use the same flow. Drops onto the explorer belong to spec 012.

**CLI**
- New command `divider paste [--host H] [SESSION] [FILE]`. Run on the owner's own machine, it reads the local clipboard with arboard, or takes FILE, uploads it, and pastes into the target session.
- With no SESSION given, it targets the session with the most recent owner input.
- The daemon needs either a `session.paste {session, text}` RPC or `session.send {submit:false}`, because spec 004's `send` always presses Enter.

**TUI**
- The TUI runs on the server, so it **cannot** get the client's image. OSC 52 reads are text-only, and Windows Terminal won't answer them anyway [unverified].
- When an image-only clipboard or a dropped `C:\…` path arrives that doesn't exist on the host, the TUI shows a hint: "run `divider paste` locally".
- Reading the clipboard over OSC 5522 in kitty or Ghostty, with a permission prompt, can wait for v2.

**v2, not v1**
- Shims for `xclip`, `wl-paste` and omp's `OMP_CLIPBOARD_IMAGE_COMMAND` in the session's PATH, so the agents' own Ctrl+V works.
- The desktop answering OSC 5522 reads through libghostty-vt's clipboard callbacks.

## Dependencies

- **009 (hard):** byte streams and the Bulk priority. A fallback without streams would need 1 MiB chunked RPCs.
- **012:** shares the upload kind and decides who handles a drop on a pane versus the explorer.
- **003:** agent kind, for the per-agent paste format.
- **004:** paste without Enter, for the CLI.
- **005:** the TUI hint.
- **010, 011, 013–015:** none. 014 gets a small benefit: the paste folder sits outside the worktree, so it never shows up in diffs.

## Risks, ranked

1. **Agents change how they handle pasted paths.** These rules are heuristics and change between versions, for example Codex attaching only a single path that it can read. Mitigation: keep the per-agent table, and a fallback plain path that the agent can still open with Read or `view_image`.
2. **Timing.** Shipping this before 009 lands means writing throwaway chunking.
3. **Privacy.** Screenshots can contain secrets. Claude Code and Codex copy pixels into their own transcripts (Codex stores them inline as base64), so Divider's 24 h deletion doesn't erase them. This must be documented.
4. **Clipboard quirks.** GPUI takes the first image format it finds, so it may get a DIB without alpha. DIBV5, HEIC and multi-image clipboards may also misbehave.
5. **Ctrl+V interception.** Intercepting it could surprise users of programs that bind Ctrl+V.
6. **Quoting.** Windows `USERPROFILE` can contain spaces, and WSL hosts use Linux paths.

## Questions for the owner

1. **How long should pasted files be kept?** My recommendation: 24 h, plus 1 h after the session ends, with the time configurable.
2. **Should Ctrl+V and Alt+V be intercepted when the clipboard holds an image?** My recommendation: yes, on by default, with a setting to turn it off.
3. **Ship before or after 012?** My recommendation: right after 009, as a small spec whose `paste.put` is designed as a subset of 012's upload.
4. **Downscale or re-encode screenshots on the client?** My recommendation: no. Only convert BMP and TIFF to PNG, and cap at 20 MiB; the agents resize anyway.
5. **Is a local `divider paste` command an acceptable answer for the TUI in Windows Terminal?** My recommendation: yes for v1, with the clipboard shim in v2.

Unverified items are marked inline. I made no repo edits and ran no probes.
---


## Findings

**Claude Code**
- **Statusline JSON** ([docs](https://code.claude.com/docs/en/statusline)):
  - `rate_limits.five_hour` and `rate_limits.seven_day`, each with `used_percentage` (0–100) and `resets_at` (Unix seconds). Added in v2.1.80.
  - It appears only for Pro, Max and Ultra subscribers, and only after the session's first API response. Each window can be missing on its own, and Claude Code drops a window once its `resets_at` passes. Behind a gateway there is also `rate_limits.spend_limit`.
  - Per session: `cost.total_cost_usd` (a client-side estimate at list price), `context_window.*` token totals, `session_id` and `transcript_path`.
  - It runs on events, plus an optional `refreshInterval`.
- **`/usage`** (aliases `/cost`, `/stats`) is interactive only; I found no JSON output ([commands](https://code.claude.com/docs/en/commands)).
- **`api.anthropic.com/api/oauth/usage`** is undocumented and needs a spoofed `claude-code/<ver>` User-Agent. It is heavily rate-limited ([#31637](https://github.com/anthropics/claude-code/issues/31637)), and calling it with a subscription token from another tool conflicts with the [legal terms](https://code.claude.com/docs/en/legal-and-compliance) ("exclusively for Claude Code and Claude.ai"; see [claude-hud #287](https://github.com/jarrodwatts/claude-hud/issues/287)). **Do not use it.**
- **Transcripts** `~/.claude/projects/*/*.jsonl`: each assistant line has `message.usage` (input, output, cache create, cache read), `message.id` and `requestId`. The same request is written several times, and the last line holds the final `output_tokens`. Dedupe on `message.id:requestId` and keep the last ([ccusage #888](https://github.com/ccusage/ccusage/issues/888)).
- **ccusage and Claude-Code-Usage-Monitor only estimate.**
  - ccusage starts a block at the first message rounded down to the hour, for 5 hours ([blocks](https://ccusage.com/guide/blocks-reports)).
  - The Monitor uses fixed token caps or a P90 of the last 8 days ([repo](https://github.com/Maciek-roboblog/Claude-Code-Usage-Monitor)).
  - Neither is authoritative now that `rate_limits` exists.

**Codex**
- Every `token_count` event in `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl` carries `info.{total,last}_token_usage` and a `rate_limits` snapshot ([agent-top](https://agenttop.dev/blog/codex-rate-limits)):
  - `primary` and `secondary` windows, each with `used_percent`, `window_minutes` and `resets_at`.
  - `plan_type`, `limit_id`, `rate_limit_reached_type` and `credits`.
- The figures come from the server's `x-codex-*` response headers ([rate_limits.rs](https://github.com/openai/codex/blob/main/codex-rs/codex-api/src/rate_limits.rs)).
- Parsing traps:
  - Classify windows by `window_minutes` (300 = 5h, 10080 = weekly), not by slot. Weekly-only plans put the weekly window in `primary`.
  - Ignore snapshots with `limit_id:"premium"` and null windows; reading them as 0% is a known bug.
  - Older rollouts may be compressed to `.jsonl.zst`.
- **Live read without a session:** `codex app-server` → `account/rateLimits/read` ([discussion #56932](https://github.com/openai/codex/discussions/56932)). It needs ChatGPT sign-in and answers in under a second. The signed-in response is **unverified** by the author of that thread. `/status` exists only in the TUI.

**omp** ([CLI reference](https://github.com/can1357/oh-my-pi/blob/main/docs/cli-reference.md))
- `omp usage --json` reports normalized limits per authenticated account, defined in [usage.ts](https://github.com/can1357/oh-my-pi/blob/main/packages/ai/src/usage.ts): `UsageLimit{scope.accountId, window{durationMs,resetsAt}, amount{usedFraction,unit}}` plus banked resets.
- `omp usage accounts --json` gives account identity keys and no tokens.
- `omp stats` gives tokens and cost; session logs are in `~/.omp/agent/sessions`.
- Reports are cached; ClaudeBar polls at most every 5 minutes ([ClaudeBar](https://github.com/tddworks/ClaudeBar/blob/main/docs/providers/omp/README.md)).
- omp can share a Claude account with Claude Code, so the same pool can show up twice.

**Gemini CLI**
- Since 2026-06-18 the free and Google One tiers moved to Antigravity CLI ([quota docs](https://geminicli.com/docs/resources/quota-and-pricing)). Limits are daily request counts.
- `/stats model` shows quota interactively only. I found no machine-readable or on-disk source (**unverified**), so v1 shows tokens only for Gemini.

## Exact vs estimated

| Value | Source | Quality |
|---|---|---|
| Claude 5h/7d % and reset | statusline `rate_limits` | Exact server figure, as of the last response |
| Codex 5h/weekly % and reset | rollout `rate_limits`, app-server | Exact, as of the last response or call |
| omp per-account limits | `omp usage --json` | Exact, up to 5 minutes old |
| Session tokens | transcript, rollout, omp logs | Exact after dedupe |
| $ cost | statusline cost, omp | Estimate at list price; not a bill on subscriptions |
| Window start, burn rate, time to limit | derived | Estimate |
| Gemini quota | none | Not available |

## Recommended v1 design

**Daemon (`divider-core`)**
- New module `usage/` that keeps one `UsageRecord` per session and one per account on the host.
- **Claude:** add `statusLine: {command: "divider hook claude-statusline"}` to the session-only `--settings` file that `crates/divider-core/src/status/hooks.rs:46` already writes.
  - `--settings` takes precedence over the user's settings, so the hook must chain. It reads stdin, sends `rate_limits`, cost, context and `session_id` to the daemon, then runs the user's own `statusLine` command (resolved from their user and project settings) with the same stdin and prints its output.
  - The existing Stop and UserPromptSubmit hooks already receive `transcript_path`. The daemon tails that file (dedupe as above) for token totals.
- **Codex:** find the session's rollout (by thread id from notify, or the newest rollout under that cwd: **[INFERENCE]**) and tail it for `token_count`. When no Codex session is live, call `codex app-server account/rateLimits/read` on demand, at most once every 5 minutes. That uses Codex's own binary and credentials.
- **omp:** run `omp usage --json` and `omp usage accounts --json` on demand, cached for at least 5 minutes.
- **Account key** is non-secret metadata only: provider, email or account id from `omp usage accounts` or Codex `plan_type`, or for Claude the `oauthAccount` block in `~/.claude.json` (**unverified field names**). If none is available, fall back to a label the owner sets per config dir (`CLAUDE_CONFIG_DIR` / `CODEX_HOME`).
- **Never** read `.credentials.json`, `auth.json` or keychains. Never call `/api/oauth/usage`. Never persist tokens.
- **RPC:** add `usage.snapshot` and `usage.changed` notifications that ride along with `status.subscribe`, the same pattern as `status.snapshot`/`status.changed` in `divider-proto/src/rpc.rs`. Each snapshot carries `observed_at` and a source tag (`exact` or `est`).

**`divider-client`**
- Merge account records across observed hosts by account key, keeping the freshest `observed_at` per window. Server percentages are global to the account, so the newest reading wins and is never summed.
- Session tokens are summed per agent, per project and per account.

**Desktop sidebar**
- Account chips, for example "Claude · 5h 62% ↻1:14 · wk 81%", colored at 75% and 90%.
- A per-session token line in the session row.
- Show staleness, and once `resets_at` has passed show "reset" rather than the old figure.

**TUI**
- Same data in a compact sidebar footer.

**CLI**
- `divider usage [--json] [--host]` for agents and scripts; it also goes into the skill text.

## Dependencies on specs 009–015

- **009:** the new notifications must use the v2 framing. Usage state does not need to survive daemon handover; it can be rebuilt by re-tailing the files.
- **010:** nothing to add. State explicitly that agent OAuth tokens are never vault material.
- **011:** aggregating across hosts needs the observed and pinned host set and its states.
- **012, 013, 014, 015:** no dependency. The daemon reads these files directly, and only the daemon's local files.
- Builds on spec 003: the hook pipeline, `status.subscribe` and the Windows argv-injection path.

## Risks (highest first)

1. **The statusline injection could break.** It can override the owner's statusline. Org settings `allowManagedHooksOnly` or `disableAllHooks` would silently remove it, and with it the Claude limit data.
2. **Account identity is weak.** Wrong merges are likely with several accounts, with the same account on WSL plus Windows, or with Claude Code and omp sharing a pool. The Codex slot quirk and null `premium` snapshots add to this.
3. **Figures go stale.** They only update when an agent makes a request. Usage on claude.ai or another device stays invisible until the next response.
4. **File formats can change.** Transcripts and rollouts are undocumented, the duplicate-line behaviour has changed before, and rollouts may be zst-compressed.
5. **Dollar cost can mislead.** It is a list-price estimate, which subscription users can mistake for a bill.
6. **ToS creep.** There will be pressure to "just poll" Claude's endpoint.

## Questions for the owner

1. **Should dollar cost show for subscription sessions?** I recommend tokens by default, dollars only for API-key sessions, with a toggle for "API-equivalent (est.)".
2. **May Divider spawn `codex app-server` and `omp usage` to refresh idle accounts?** I recommend yes: on demand, at most once every 5 minutes, and never anything equivalent for Claude.
3. **If you already have a Claude statusline, should Divider chain it or skip injecting?** I recommend chaining, with a config switch to turn it off.
4. **Should v1 include history (daily totals across all sessions, ccusage-style)?** I recommend no: Divider sessions plus the latest account snapshot. History fits better with the session-history search feature.
5. **Should limits trigger alerts or actions?** I recommend a desktop notification at 90% and when a limit is hit, with no automatic pausing or account switching in v1.

The Atlassian MCP server says it is running on the deprecated `/v1/mcp` endpoint, which will be removed on 2027-03-01. Point the MCP configuration at `https://mcp.atlassian.com/v2/mcp` ([migration guide](https://support.atlassian.com/atlassian-ai-gateway/docs/how-to-upgrade-from-atlassian-rovo-mcp-v1-to-atlassian-rovo-mcp-v2/)).
---


## Summary
- **Task from issue.** No spec in 009–015 covers this. Worktree creation (ADR-008) is planned for M4, and no spec owns it yet. The pattern that fits Divider is the one Emdash and Conductor use: pick an issue, edit a generated prompt, create a branch and worktree, start an agent. The cloud tools use a different pattern (assign the issue to a bot that receives webhooks). That needs a public endpoint, which ADR-002 rules out.
- **Search.** Nothing is saved to disk today. Each session holds a 4 MiB raw ring (`crates/divider-core/src/ring.rs:7`) and an emulator with 10,000 lines of history, capped at 24 MiB (`crates/divider-core/src/vt.rs:10-16`). When a program exits, the session stays in RAM as `Exited` (`session.rs:935-960`) until `kill` removes it (`server.rs:577`). A daemon restart loses all of it. `vt::plain_text` (`vt.rs:169`) already produces clean, unwrapped text, which is the right input for search.
- **Spec numbering conflict.** The 009 spec text says files are spec 011 and ports 014. `docs/decisions.md` round 9 says files are 012 and ports 015, and `research-m2.md` uses yet another numbering. This should be fixed before 010+ is specified.

## Prior art
| Tool | How it works |
|---|---|
| [Emdash](https://emdash.com/docs/issues) | "From Issue" in the new-task dialog. Shows an **editable** prompt pill with identifier, title, URL, description, status and assignees. Uses Linear's `branchName` for the branch. Optional worktree. Jira login is site URL + email + API token; Linear uses a personal API key; GitHub uses OAuth, a `gh` CLI import or device flow. Supports 12 trackers. |
| [Conductor](https://www.conductor.build/docs/guides/issue-to-pr) | GitHub and Linear issue → workspace + branch → plan mode → diff → PR. |
| [Copilot coding agent](https://docs.github.com/en/copilot/how-tos/copilot-on-github/use-copilot-agents/kick-off-a-task) | Gets title, body and existing comments **at assignment time** only. Always opens a PR. |
| [Cursor/Grok Build × Linear](https://cursor.com/docs/integrations/linear) | Assign the issue or mention `@Cursor`. Picks the repo from `[repo=…]` in the text, then labels, then a default. Live status in Linear. Built on the [Linear agent API](https://linear.app/developers/agents), which needs webhooks. |
| Paseo | **[UNVERIFIED]** I found no issue-import docs. |
| [cass](https://github.com/Dicklesworthstone/coding_agent_session_search) | Searches Claude Code, Codex and other agent transcripts with Tantivy BM25, keeping SQLite as the source of truth. Remote hosts are rsynced to the local machine. |

Transcript locations:
- **Claude Code:** `~/.claude/projects/<cwd-slug>/*.jsonl`. Deleted after 30 days by default (`cleanupPeriodDays`, [settings](https://code.claude.com/docs/en/settings-reference)).
- **Codex:** `~/.codex/sessions/YYYY/MM/DD/rollout-*.jsonl`. The first line is `session_meta` (third-party docs, [UNVERIFIED]).
- **omp:** `~/.omp/agent/sessions/<cwd-slug>/<ts>_<uuid>/*.jsonl` (checked on this VPS), plus `history.db` (SQLite).

Jira auth: [scoped API tokens](https://support.atlassian.com/atlassian-account/docs/manage-api-tokens-for-your-atlassian-account/) work only through `api.atlassian.com/ex/jira/{cloudId}`. The cloudId comes from `https://<site>/_edge/tenant_info`. Classic tokens use `<site>.atlassian.net` with Basic auth (email:token).

## Recommended v1

### Task from issue
- **Shared crate `divider-tracker`.** One `IssueRef` and `IssueContext` type, with GitHub REST, Jira REST v3 and Linear GraphQL providers. Jira descriptions arrive as ADF and are converted to markdown.
- **Desktop and CLI fetch and post; the daemon never does.** Tokens come from the vault (spec 010, which keeps the main vault on the desktop). For GitHub there is a fallback: `gh auth token` run on the host through a daemon RPC, so the TUI and CLI work without the vault.
- **Daemon: new `task.create` RPC.** Input is the repo folder (the vault's "project"), base branch, `worktree: bool`, branch name, agent profile and prompt.
  - Branch name: `<KEY>-<slug>`, or Linear's `branchName`.
  - It runs `git worktree add`, starts the agent, and delivers the prompt exactly once (the existing `run --task` path).
  - It saves a task record in `~/.divider/state/tasks/`: issue reference, URL, branch, worktree, session id. Every client then sees the link back.
- **Prompt.** Title, body, comments (with authors) and URL, wrapped as `<issue source="jira" trust="external">…</issue>`. Shown for editing before start, like Emdash.
- **Status sync.**
  - On start, optionally post a comment or Jira remote link with the branch.
  - When the session reaches `Done`, or exits, or a PR appears (spec 014): the desktop proposes a comment and/or Jira transition. One click by default; automatic is opt-in. If offline, it is queued in the task record.
  - Linear agent sessions need webhooks, so poll instead.
- **Surfaces.**
  - Desktop: "New task → From issue" with search and a list of issues assigned to me.
  - TUI: a picker.
  - CLI: `divider task new jira:PROJ-123 [--worktree] [--agent claude]`.

### Search
- **Daemon journal.** Plain text from the emulator, written when a line leaves the screen and when the session ends. Stored under `~/.divider/history/<session>/` with a monotonic line number counted from session start. Retention defaults to 30 days or 2 GiB, configurable.
  - Text comes from the emulator, not the raw ring. Agent TUIs repaint the screen, so raw bytes are useless for search.
  - Full-screen (alternate-screen) programs never write scrollback, so for them transcripts are the main source.
- **Index: SQLite FTS5 with the [trigram tokenizer](https://sqlite.org/fts5.html)** via bundled `rusqlite`, one file at `~/.divider/index.db`, mode 0600.
  - Substring matching behaves like grep and suits code, paths and Polish text. Queries need at least 3 characters.
  - Sort by time; ranking is not needed.
  - Ingestion is incremental per (path, inode, offset), since JSONL files only grow. Per-agent extractors unescape the JSON and record role, tool, timestamp and resume id.
  - The index can always be rebuilt from its sources.
  - Why not Tantivy: more weight and segment management, and word tokenizing is poor for code. Why not plain ripgrep: it searches escaped JSON and slows down on GB-scale `~/.claude` folders.
- **Privacy.**
  - Values of `env`-mode vault keys are replaced with `«key:NAME»` before indexing. `proxy`-mode values never reach output at all.
  - Optional gitleaks-style patterns.
  - Per-project and per-session "do not record".
  - The index never leaves the host. Windows admin sessions get a separate index.
- **API.** `history.search {query, filters, limit}` returns streamed, cancellable hits (spec 009 streams, Bulk priority). The client fans out to connected hosts only (round 9 #5), merges by time, and shows per-host "offline" or "indexing".
- **UI.**
  - Desktop palette "Search history": results grouped by host, session and transcript.
  - Enter on a live session attaches and scrolls to the line. On a finished session it opens a read-only viewer. On a transcript it opens the viewer or **Resume** (ADR-006 command).
  - TUI: `/` in goto. CLI: `divider search Q [--all-hosts] [--json]`, which agents can use to recall past work.

## Dependencies on 009–015
- **009:** streams for search results, capability flags, and handover of the journal and indexer state (flush, then reopen).
- **010:** tracker tokens (`proxy` mode for `api.github.com`, `api.atlassian.com`, `api.linear.app`) and the redaction list.
- **011:** which hosts are pinned or connected for fan-out; `run --on` to start a task on another host.
- **012:** read-only viewer and opening files from hits. `grep-searcher` stays for file search only.
- **014:** PR and diffs as the "done" signal for sync.
- **Missing spec:** worktree creation (ADR-008). It has to be pulled forward or included in the task spec.

## Risks, ranked
1. **Prompt injection.** Issue text from outsiders goes to an agent with full permissions (round 1 #14). Mitigations: show the prompt before start, the `trust="external"` frame, and filtering comments by author.
2. **Leaking secrets into the index.** Agents echo keys; redaction only catches literal matches (`research-vault.md` §53).
3. **Transcript formats are undocumented** and change between agent versions. Extractors need tests on real samples, and unknown lines should be skipped, not crash ingestion.
4. **Disk on the owner's VPS**, which is nearly full. The FTS index could be about 2–3× the size of the text [UNVERIFIED]. Needs quotas and a visible usage figure.
5. **rusqlite bundled cross-compiled** to musl via zigbuild and to MSVC via xwin [UNVERIFIED], plus a larger binary.
6. **Line anchors drift** when the emulator prunes its history. Mitigated by the monotonic line number.

## Questions for the owner (my recommendation in brackets)
1. **Who posts back to Jira, GitHub and Linear?** [Only the desktop or CLI, with a vault token, one click by default. Automatic comments opt-in.]
2. **Which comments go into the prompt?** [All, with authors, framed as external. Option "only my team".]
3. **Should finished sessions' history be saved to disk on the host?** [Yes: 30 days / 2 GiB, plus a per-session "do not record" switch.]
4. **Index agent transcripts (Claude, Codex, omp) or only Divider sessions?** [Transcripts too, read-only, on the host. Never copied to the PC.]
5. **First tracker?** [Jira, since you use Atlassian, then GitHub via `gh`, then Linear.]
---


## Summary

- **Desktop app.** Build a small updater of our own, modelled on Zed: one signed manifest per channel, background download, versioned side-by-side install folders, apply on restart. Leave Velopack for later, as an option for when we want a real installer and delta updates.
- **Host daemons.** Keep the current flow: the client carries host binaries and installs them on connect, and spec 009 handover moves the sessions. Add cleanup of old versions on each host and a defined rollback path. Daemons should never download updates from the internet themselves.
- **Feed.** Serve static files over HTTPS from the owner's VPS. Manifests use absolute URLs, so the files can move to GitHub Releases later without changing the format.
- **Two kinds of signing.**
  - Our own ed25519 (minisign) signature on the manifest. This is the actual trust anchor.
  - OS code signing (Authenticode, Apple notarization). This only reduces SmartScreen and Gatekeeper warnings.

## Findings

**Repo today**
- `crates/divider-client/src/bootstrap.rs:158-200`: the client looks for host binaries in `divider-hosts/<platform>/divider[.exe]` next to its own exe. On Windows it also needs `conpty.dll` and `OpenConsole.exe` there.
- `bootstrap.sh` installs a build atomically into `~/.divider/bin/<ver>-<sha>/` (decisions.md:165).
- Spec 009 (`.dev/worktrees/009/specs/009-protocol-v2-handover/contracts/handover.md`): handover is all-or-nothing, with a `--check-handover` dry run before `execv`. It only goes forward: `version(b) ≥ version(a)`. Windows has no handover; `instances.md` relays the sessions of other daemon versions, including "a newer build than the client".
- Owner decision, round 9 #7: updates must not interrupt agents.
- Outside sessions, the server CLI is a link in `~/.local/bin` (spec 004 FR-012).
- There are no release or packaging scripts yet (`scripts/` holds only build helpers).

**Options**

| Option | What it offers | What doesn't fit Divider |
|---|---|---|
| [self_update](https://docs.rs/crate/self_update/latest) 1.3 | Has a `manifest` backend for any static server. Verifies signatures with zipsign. Built on `self-replace`. | Fine for the CLI. Doesn't cover a GUI with a bundle of files. |
| [Velopack](https://docs.velopack.io/distributing/overview) | Rust crate, delta updates, channels, Setup.exe or portable zip, static HTTP feed. Can [cross-pack Windows and Linux packages from Linux](https://docs.velopack.io/packaging/cross-compiling) and sign with Azure from any OS. | Needs the .NET `vpk` tool. macOS packages have to be built on a Mac. The feed only carries hashes, so projects add their own `.sig` ([example](https://github.com/sesori-ai/sesori_apps_monorepo/blob/main/docs/desktop/update-signing.md)). [Unverified: whether newer versions sign feeds natively.] |
| [Tauri updater](https://v2.tauri.app/plugin/updater) | Good model: signing is mandatory (minisign) and the public key is built into the binary. | Tied to Tauri. |
| Zed | On Windows you can't overwrite a running exe, so Zed runs a separate `auto_update_helper` after quitting ([blog](http://zed.dev/blog/windows-progress-report), [helper with apply/rollback jobs](https://github.com/zed-industries/zed/blob/main/crates/auto_update_helper/src/updater.rs)). | Also shows the failure mode: [update left unfinished](https://github.com/zed-industries/zed/issues/42620). |
| [gpui-updater](https://docs.rs/gpui-updater/latest/gpui_updater/install/index.html) | A GPUI updater crate: renames the exe to `.old.exe`, detects installs owned by a package manager, supports a Sparkle adapter. | Young project [unverified maturity]. Worth evaluating. |

**Signing**
- [Microsoft (Oct 2026)](https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/code-signing-options): Azure Artifact Signing costs about $9.99/month. Individuals can only use it in the US and Canada; organisations can in the EU and UK.
- OV certificates cost $150–300 a year and need an HSM.
- EV no longer skips SmartScreen. Every option starts with warnings until reputation builds up.
- SignPath Foundation signs for free, but only for public OSS projects.
- macOS: the Apple Developer Program is $99 a year, and [rcodesign](https://gregoryszorc.com/docs/apple-codesign/main/apple_codesign_rcodesign_notarizing.html) can sign and notarize from the Linux VPS.

## Recommended v1 design

**Release (VPS, a new `scripts/release.sh`)**
- Builds every target: Windows via xwin, musl via zigbuild, macOS [unverified: needs Mac SDK / osxcross].
- Writes `<feed>/<channel>/manifest.json` with:
  - version, sha, `min_protocol`, release notes URL;
  - per platform: `desktop` zip (exe plus `divider-hosts/*`), `cli` binary, `sha256`, size.
- Signs it as `manifest.json.minisig`. The key is kept offline. Two public keys are built into the binary so the key can be rotated.
- Feed URL: `https://updates.<domain>/divider/{stable,preview}/` served by Caddy as static files.

**New crate `divider-update`** (used by the desktop app and the CLI)
- Fetches the manifest (on start, then every 6 h).
- Verifies with `minisign-verify`, rejects any version below the current one, checks sha256.
- Resumable download into a staging folder.
- Must not touch the vault (spec 010).

**Desktop app**
- Install layout: `%LOCALAPPDATA%\Divider\app-<ver>-<sha>\` (macOS: `.app` swap; Linux: folder or AppImage), plus a small stable launcher `Divider.exe` that reads a `current` file.
- Apply: write the new `current`, then show a "Restart to update" prompt. It never restarts on its own.
- Restarting is cheap: sessions live in the daemons, so the desktop just reattaches.
- Health check: if the new version doesn't write `first-run-ok` within 30 s, the launcher switches back to the previous folder. The last 2 versions are kept, which also makes manual rollback possible.
- Windows file locks shouldn't matter: the local Windows daemon runs from its own copy in `~/.divider/bin`, not from the app folder [inference].

**CLI / TUI on servers**
- `divider update [--channel]`: installs the new build into `~/.divider/bin/<ver>-<sha>/` (the same layout bootstrap uses) and relinks `~/.local/bin`.
- The next connection takes over through handover.
- It only checks for updates when asked, or shows a notice when the TUI starts. It never updates silently.

**Host daemons**
- No updates from the internet: servers may have no outbound access, and the client stays the source of trust.
- An updated client installs its build on the next connection, and handover moves the sessions (Linux/macOS). On Windows, the old instance keeps running and is relayed until its sessions end.
- New: an "Update hosts" action for pinned hosts (round 9 #5 limits automatic connections to those).
- New: cleanup that keeps 2 versions on each host and never deletes a version that still has a live `run/` folder. This matters because the VPS disk is nearly full.
- Rollback: an older client can't hand over to an older daemon, so it falls back to `instances` relay. Agents survive, but the newer daemon stays in place until its sessions end. This needs to be documented and tested.

**Channels**
- `stable`: tagged releases.
- `preview`: every merge to main. Switchable in settings.

## Dependencies on specs 009–015

- **009** (hard dependency): handover, `instances` relay, protocol negotiation. Rule: always support protocol N‑1 for one release.
- **011**: host state shows the installed version and "update pending"; pinned hosts drive "Update hosts".
- **010**: vault format versioning. [Unverified] Does handover need to carry a vault that is unlocked on the host? If not, the user has to unlock it again after every update.
- **012**: transfer of the update stream over the Bulk channel, if host binaries move from the pre-protocol `sh -s` stream to the protocol. Optionally, download only the host platforms that are actually needed instead of shipping all of them.
- **013–015**: LSP and port-forward processes started by the daemon must survive handover. Each spec needs to state this.

## Risks, ranked

1. **Feed or key compromise.** Someone could push malware to every machine. Mitigation: minisign signature, offline key, two built-in keys, HTTPS on top.
2. **Bad version stops starting (bricking).** Mitigation: side-by-side folders, launcher rollback, never deleting the running version.
3. **Version skew across devices and hosts.** A new client may meet old daemons, or old clients a new daemon. Mitigation: N‑1 protocol support, `min_protocol` in the manifest.
4. **Handover bug.** Lost sessions would break the "agents survive updates" promise. Mitigation: the dry run in 009, relay fallback, long tests on every release.
5. **SmartScreen / Gatekeeper friction.** The eligibility rules above may push the owner to OV or SignPath.
6. **Disk fills up with old versions on hosts.**
7. **macOS builds can't be fully done on the VPS** [unverified].

## Questions for the owner

1. **Where should the feed live?** My recommendation: the VPS over HTTPS on your own subdomain now; mirror to GitHub Releases once the repo is public.
2. **Signing budget and legal entity:** individual in the EU, or a company? My recommendation: minisign plus unsigned builds while you are the only user. Before sharing, pick an OV cloud-HSM certificate (about €200 a year), or SignPath if the repo goes public. Apple ($99 a year) only if you actually use macOS.
3. **Apply policy?** My recommendation: download in the background, show a restart prompt, no forced restarts. Hosts update automatically on the next connection, with an opt-out per host.
4. **Channels?** My recommendation: stable plus preview, with you on preview.
5. **Windows install format?** My recommendation: a per-user install without admin rights (launcher plus versioned folders), with a portable zip as a secondary option. Skip MSIX and the Store, because the Store re-signs the package and would take over updates.