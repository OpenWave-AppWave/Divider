# Contract: Transcript sources and extractors

Implements FR-008–FR-012, FR-029. Research R7, R8. Module
`crates/divider-core/src/history/transcripts/` (`claude.rs`, `codex.rs`, `omp.rs`, shared
`mod.rs`). Read-only: files are opened only through spec 014 `usage::files::open` (allow-list,
canonicalise-then-match, refuse before open); nothing is ever written, renamed or deleted there.

## Homes and files

| Agent | Homes | Files (allow-listed globs, spec 014 contracts/sources.md) | Top-level? |
|---|---|---|---|
| claude | `~/.claude`; every `CLAUDE_CONFIG_DIR` seen in a Divider session's spawn environment | `<home>/projects/*/*.jsonl` | yes |
| | | `<home>/projects/*/*/subagents/*.jsonl` | no (sub-agent; `parent` = `<home>/projects/<p>/<stem>.jsonl`) |
| codex | `~/.codex`; every `CODEX_HOME` seen | `<home>/sessions/*/*/*/rollout-*.jsonl` | yes |
| omp | `~/.omp/agent` | `<home>/sessions/*/*.jsonl` | yes |
| | | `<home>/sessions/*/*/*.jsonl` | no (sub-agent; `parent` = `<home>/sessions/<slug>/<dir>.jsonl` when it exists) |

(`~` = the daemon user's home; Windows `%USERPROFILE%`.) Seen homes are stored in the index
`home` table after the same canonicalisation; a home that no longer exists is dropped from the
scan (its sources are cleaned when their files are gone).

Scan: every 15 s, stat only; directories whose mtime is unchanged since the last scan are not
re-listed. Files with mtime older than the retention window are ignored (and removed from the
index if present). Only when `HistorySettings.transcripts` is true.

## Reading

`TrackedFile` tail reader (spec 014 data-model): from `source.offset`; complete lines only; a line
> 4 MiB is skipped to the next newline (counted as skipped). Rewrite detection per research R7
(`file_id`, size < offset, `head_hash` of the first 4 KiB) → delete the source's chunks, read
from 0. Message numbers (`pos`) count accepted messages from the file start, so re-indexing
yields the same numbers.

## Extraction (common)

Per accepted message: `role` (user / agent / tool), `ts_ms` (the line's `timestamp`, RFC 3339 →
Unix ms; absent/unparseable → previous message's time, else the file mtime), text = parts joined
with `\n`:

| Part | Indexed as |
|---|---|
| user / assistant text | as is |
| tool call | `<name> <arguments as compact JSON>`, cut at 4 KiB (UTF-8 boundary) |
| tool result | first 1 KiB of its text (string, or the `text` items of an array, joined) |
| reasoning / thinking, images, attachments, system prompts, usage/meta records | not indexed |

Then redaction (contracts/storage.md), then chunks of ≤ 4 KiB (`part` 0, 1, …). Empty text →
no chunk (message number still consumed). A line that is not JSON, or JSON of an unknown `type`,
or missing required fields → skipped and counted in `skipped.<agent>` (never an error).

Source metadata (`SourceInfo`): `cwd`, conversation id, title, `started_ms` = first message time,
`resume` per the table below.

## Claude Code

- Messages: lines with `type` `"user"` or `"assistant"`; `message.content` is a string (text) or
  an array of parts: `{"type":"text","text"}`, `{"type":"tool_use","name","input"}` (tool call),
  `{"type":"tool_result","content"}` (tool result; role tool), `{"type":"thinking"}` (skipped).
  A `user` line made only of `tool_result` parts has role tool.
- Metadata: `sessionId` and `cwd` from the first line carrying them; title = first user text
  (80 chars, whitespace collapsed).
- Resume (top-level only): `["claude", "--resume", <sessionId>]` in `cwd`.

## Codex

[Shapes pinned by T003 from upstream source and fixtures before implementation.]

- Metadata: first line `{"type":"session_meta","payload":{"id","cwd",…}}`.
- Messages: `{"type":"response_item","payload":…}` with payload `type`:
  `message` (`role` `user`/`assistant`; `content[]` items `input_text`/`output_text` `.text`),
  `function_call` (`name`, `arguments` string → tool call, role agent),
  `function_call_output` (`output` → tool result, role tool); `reasoning` skipped.
  User messages that are Codex-injected context (`<environment_context>…`, `<user_instructions>…`
  at the start of the text) are skipped.
- Title: first real user text.
- Resume: `["codex", "resume", <id>]` in `cwd`.

## omp

- Metadata: `{"type":"session","id","cwd"}`; title from the last `{"type":"title","title"}`.
- Messages: `{"type":"message","message":{"role","content"}}` with role `user`, `assistant`,
  `toolResult` (role tool); `content` string or parts `text`, `toolCall` (`name`, `arguments`),
  `thinking` (skipped). Other line types (`session_init`, `model_usage`, `custom`,
  `credential_pin`, `model_change`, …) skipped silently (not counted: known non-message types).
- Resume (top-level only): `["omp", "--resume", <id>]` in `cwd`.

## Resume rules (all agents)

Offered (`SourceInfo.resume`) only when: top-level transcript, id matches
`^[A-Za-z0-9_-]{1,128}$`, `cwd` is an existing directory on the host at the time the source info
is produced. The client starts it with `session.create {command: argv, cwd}` on the same host (no
shell; the daemon resolves the program on its `PATH` as for any session). A missing program fails
with the existing `SPAWN_FAILED` message.

## Tests (fixtures under `crates/divider-core/src/history/testdata/`)

Per agent: a trimmed real (Claude, omp) or upstream-derived (Codex) transcript with every part
type; expected messages (role, time, text, cuts at 4 KiB / 1 KiB); unknown line type skipped and
counted; malformed JSON line skipped; partial last line not ingested until completed; truncation
and rewrite re-index; sub-agent `parent` link; resume present/absent cases (sub-agent, bad id,
missing folder); a path outside the allow-list refused before open (symlink escape).
