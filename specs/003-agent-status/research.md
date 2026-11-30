# Research: Agent Status (spec 003)

Inputs: `docs/research-m1.md` (OSC 7501 rev 0.4, probe/DA1, hooks, herdr manifests),
`docs/decisions.md` round 5, spec Clarifications. Facts checked on this VPS on 2026-11-30 are marked
**[observed]**.

## R1 — Where status is computed

- **Decision**: in the session owner thread of `dividerd`, on the output stream, before the resume
  ring and the emulator.
- **Rationale**: the owner already sees every byte in order and owns the emulator; answering the
  probe there is ordered with the emulator's own DA1 answer (no client) and precedes any client's
  DA1 answer (network round trip). Status is then identical for zero, one or many clients.
- **Alternatives**: in clients (status would depend on the client terminal — the problem the spec
  exists to fix); a separate scanning thread (needs another copy of the stream and ordering with
  the emulator's replies).

## R2 — OSC 7501 parsing: own scanner and parser

- **Decision**: own streaming scanner (`status/scan.rs`) and report parser (`status/osc7501.rs`),
  own base64 decoder (standard alphabet, padding optional).
- **Rationale**: `ghostty-vt 0.9` identifies OSC 7501 but exposes no event (`terminal.rs`
  `Event` has no variant; the C option `GHOSTTY_TERMINAL_OPT_PROGRAM_STATUS` is not bound). We must
  also *remove* probes from the byte stream, which no parser crate does. `osc7501-parser` 0.1.0
  (MIT, one release, 45 downloads, parses one sequence body) would cover only the easiest third;
  the body grammar is ~120 lines with the limits. `base64` crate rejected for a 25-line decoder.
- **Scanner states**: ground → `ESC` → { `]` OSC, `[` CSI, `P X ^ _` string (DCS/SOS/PM/APC,
  skipped to ST so `ESC c` inside them is not RIS), `c` RIS, other two-byte escapes }. In ground
  it jumps to the next `ESC` with `memchr`. OSC bodies are buffered only while they can still be
  `7501;…` or `133;…`, capped at 4096 bytes (longer: discarded, still passed through). `CAN`/`SUB`
  abort a sequence; `ESC` inside a sequence ends it (ST or abort).
- **Alternatives**: hooking libghostty's C callback through `ghostty-vt-sys` (unsafe FFI next to
  the safe binding, still no probe removal).

## R3 — Probe answer and removal (FR-002, SC-002)

- **Observed**: Claude Code 2.1.332 writes `ESC ] 7501 ; ? BEL` immediately followed by `ESC [ c`
  in one write, with any `TERM_PROGRAM`; with an answer before DA1 it then reports
  (`state=blocked:app=claude-code:kind=permission:msg=…` for the folder-trust dialog, `state=clear`
  on exit); without it, it never reports. omp 19.3.0 reports (`state=idle:app=omp`) without
  probing. **[observed]**
- **Decision**: the scanner removes every complete `OSC 7501 ; ? ST` from the output and the owner
  writes `ESC ] 7501 ; ? : states=idle,working,done,blocked,error : kinds=permission,question,auth
  ESC \` to the PTY before feeding the chunk to the emulator (so before the emulator's DA1 answer
  when no client is attached; any client's DA1 answer needs a network round trip). Clients never
  see the probe, so their terminals cannot answer it a second time.
- **Split probes**: when a chunk ends inside something that can still become a probe
  (a prefix of `ESC ] 7501 ; ? ESC`, ≤ 10 bytes, started in ground state), those bytes are held
  back and prepended to the next chunk. A 20 ms timer (and EOF) releases held bytes unchanged;
  a probe completed after its start was released is still answered but cannot be removed
  (documented edge, never observed: programs write the probe in one call).
- **Positions**: `seq` counts bytes of the stream clients receive (probes removed). Ring,
  emulator, snapshot and replay all use that same stream, so exact resume is unaffected
  (verified by the spec 002 suites with probes in the workload).

## R4 — Records, lifetime, roll-up (FR-001, FR-003)

- **Decision**: records keyed by id path (root = empty), each report replaces its record; `clear`
  removes the subtree (no id: all); `app` inherited from the nearest ancestor; 256 records, least
  recently updated evicted; working/blocked dropped on program exit, OSC 133 `A`, and when the
  foreground agent process ends; RIS clears everything. Summary state = highest of
  blocked > error > working > done > idle over all records; kind/message/progress from the most
  recently updated record of that state.
- **Rationale**: spec rev 0.4 verbatim; roll-up order from the spec's edge cases.

## R5 — Source ranking and freshness (FR-006)

- **Decision**: three sources — `program` (7501 roll-up), `hook` (last hook event), `screen`
  (inferred). Each carries a logical timestamp of its last change; the summary uses the source
  with the most recent change ("a lower source never overrides a fresher higher one"; "the
  program's report wins unless the hook event is newer"). Ties go to the higher source. Screen
  inference runs only while the current agent has sent no 7501 report (reset when the agent exits
  or RIS), and an inferred state only counts as changed when the inferred state changes, so a
  re-evaluation never "freshens" it.
- **Alternatives**: strict priority (program always wins) — would keep Claude Code's known stale
  `working` during AskUserQuestion (#104945) over a newer hook `blocked`.

## R6 — Screen rules (FR-009, US4)

- **Decision**: TOML per agent, shipped in the binary (`gemini`, `cursor`), override directory
  `$XDG_CONFIG_HOME/divider/agent-detection/<agent>.toml` (default `~/.config/...`), checked for
  changes (directory and file mtimes) at most every 2 s when rules are used — no watcher thread.
  Rules are ordered; first match wins; no match → `idle` (herdr's strict-blocked policy). Matchers:
  `contains` (all of) and `any` (one of nested matchers), case-insensitive, over the bottom `lines`
  non-empty rows of the live screen and optionally `title`. Strings adapted from herdr's
  Apache-2.0 manifests (`src/detect/manifests/{gemini,cursor}.toml`, versions 2026.06.10.1 and
  2026.08.03.1), regex rules replaced by substrings.
- **Rationale**: owner-editable, no regex dependency, enough for the shipped screens.
- **Alternatives**: `regex` (+ ~1 MB binary, only two herdr rules use it); a file watcher (`notify`,
  a thread per daemon for a 2 s mtime check).

## R7 — Agent identity (FR-008)

- **Decision**: name = the `app` of the most recently reported 7501 record, else the hook's agent
  (`claude`), else the foreground process if it is a known agent (rules' `processes` plus a
  built-in list: claude, codex, omp, pi, opencode, gemini, cursor-agent, copilot, crush, qwen,
  goose, droid, amp), else the session command if known. Foreground process: `tcgetpgrp` on the
  PTY master → group leader → Linux `/proc/<pid>/{comm,cmdline}` (argv0 and, for node/bun/deno/
  python interpreters, argv1; path components checked too), macOS `proc_pidpath` basename.
  Checked on output at most every 250 ms and every 1 s while running.
- **Rationale**: needed to pick rules and to clear working/blocked when an agent typed into a shell
  exits without a shell prompt mark.

## R8 — Performance (SC-006)

- **Decision**: scanner cost is measured against `vt_write` on the same workloads (test
  `scanner_is_cheap_next_to_the_emulator`, release-mode numbers in "Measurements"); status
  publishing coalesced to ≥ 50 ms per session; screen rules debounced to 250 ms after output.

### Measurements (SC-006)

`cargo test --release -p divider-core --lib scanner_is_cheap -- --ignored --nocapture`, this VPS
(Neoverse-N1, 2.0 GHz), the three test workloads with probes (11.2 MB, ~1.03 M `ESC`, one every
~11 bytes: almost all CSIs):

| Code | Scanner | Emulator | Scanner / emulator |
|---|---|---|---|
| Before, as first measured (chunk copy timed, one run) | 581 MB/s | 84 MB/s | 14.5 % |
| Before, current benchmark (chunk copy outside the timer, best of 5) | 611 MB/s | 87 MB/s | 14.3 % |
| After, current benchmark (two runs) | 2,500–2,650 MB/s | 85–87 MB/s | 3.3–3.4 % |

At 100 MB/s of session output the scanner now takes ~4 % of one core (100 / 2,500), and 3.4 % of
what the emulator spends on the same bytes. The fast path (`skip_ground` in `status/scan.rs`)
tests eight bytes at a time (SWAR) for an `ESC` not followed by `[`, skipping text and CSIs
without looking at them; a CSI's bytes are checked only when the next non-CSI `ESC` (or the end of
the buffer) needs to know whether it is still open. Behaviour is unchanged: the existing scanner
tests pass, and `fast_path_matches_byte_by_byte` compares whole-buffer, byte-at-a-time (state
machine only) and random-cut feeding on 300 random streams of complete, cut-off and aborted
sequences. The benchmark copies chunks before timing because the PTY reader allocates each chunk
in the daemon anyway.

## R9 — Claude Code hooks (FR-007, US3)

- **Decision**: per daemon instance, write `claude-settings.json` (hooks only) and a POSIX `claude`
  wrapper into `~/.divider/run/<instance>/`. Sessions (when enabled) get:
  1. `PATH=<agent-bin>:$PATH`;
  2. `BASH_FUNC_claude%%=() { '<wrapper>' "$@"; }` — bash imports exported functions, which win
     over `PATH`; needed because startup files often prepend `~/.local/bin` (where Claude Code's
     installer puts it) ahead of our directory **[observed on this VPS: interactive bash PATH puts
     `/root/.local/bin` before inherited entries]**;
  3. argv injection when the session program's basename is `claude` with a path
     (`/x/claude` → `/x/claude --settings <file> …`); a bare `claude` resolves to the wrapper
     through `PATH` (portable-pty searches the child's `PATH`).
  The wrapper finds the real `claude` on `PATH` minus its own directory and adds
  `--settings <file>` only when stdin and stdout are terminals and `DIVIDER_SESSION` is set
  (a `claude -p` run by an agent's tool without a terminal must not report into the session);
  otherwise it execs the real program with the exact arguments. Hooks: UserPromptSubmit → working,
  PostToolUse → working, PreToolUse[AskUserQuestion] → blocked/question, PermissionRequest →
  blocked/permission, Notification (permission_prompt → blocked/permission, elicitation_dialog →
  blocked/question, others ignored), Stop → done (SessionEnd is not used: the agent's exit is
  seen through the foreground process, decision 8). Synchronous, timeout 5 s,
  output nothing (never a permission decision), always exit 0.
- **Session identity**: `DIVIDER_SESSION=<id>` and `DIVIDER_SOCKET=<socket path>` in every
  session's environment; `divider hook claude` reads the hook JSON on stdin (≤ 1 MiB), maps it, and
  sends `status.report` over the socket. Failures (no socket, sandbox) append one line to the
  daemon log and exit 0.
- **Disable**: globally `[status] claude_hooks = false` in `settings.toml`; per session
  `divider new --no-hooks` (`session.create` option `hooks: false`). Disabled → none of 1–3, the
  program runs with exactly the given command line.
- **Owner files**: never written; tested with a fake HOME (tree hash before/after) and on the
  live run (sha256 of `~/.claude/settings.json`).
- **Alternatives**: `CLAUDE_CONFIG_DIR` (moves credentials too); editing `~/.claude/settings.json`
  (forbidden); `PROMPT_COMMAND` re-prepending PATH (bash-only and overwritten by many rc files);
  plugin dir (`--plugin-dir` has the same argv problem as `--settings`).

## R10 — Protocol compatibility (constitution II)

- **Decision**: protocol version stays 1. Changes: new methods `status.subscribe`,
  `status.unsubscribe`, `status.get`, `status.report`, `session.focus`; new notifications
  `status.snapshot`, `status.changed`, `status.removed`; new optional field `SessionInfo.status`
  (`#[serde(default)]`); new optional `session.create` param `hooks`. Proof of compatibility: old
  clients ignore unknown fields (no `deny_unknown_fields`) and unknown notifications (the client
  sink drops unknown methods); new clients against an old daemon get `-32601` for new methods and
  a default status; frame layout untouched. The client always installs its exact daemon anyway.
- **Rust API**: `CreateParams`/`AttachParams` keep their fields (clients build them with struct
  literals); the per-session hook switch travels in a separate `CreateOptions`
  (`Client::create_session_with`) and focus through `Attachment::set_focused`.

## R11 — Seen (FR-010)

- **Decision**: attachments carry a `focused` flag (`session.focus {channel, focused}`; the CLI's
  `attach` sets it, the desktop will when a pane is focused in a visible window). A done roll-up is
  shown as `idle` with `seen: true` once a focused attachment exists after the done report
  (immediately if one is focused when done arrives). Re-sent after reconnect.

## R12 — Session environment (FR-013)

- **Decision**: `TERM=xterm-256color` (terminfo present on every host, unlike `xterm-ghostty`),
  `COLORTERM=truecolor`, `TERM_PROGRAM=ghostty`, `TERM_PROGRAM_VERSION=<libghostty version>` (the
  daemon's emulator is Ghostty's; same as the desktop's local PTY and hc), plus `DIVIDER_SESSION`,
  `DIVIDER_SOCKET`.

## Recorded streams

- Claude Code and omp: recorded live on this VPS through the daemon and reduced to their status
  sequences (OSC 7501, OSC 133, RIS) in order with filler text, so no account details or transcript
  text are committed (`crates/divider-core/src/status/testdata/`).
- Codex, Pi, OpenCode: synthesized from their documented sequences (research-m1 §2: Codex
  working/blocked/done/error, Pi the same, OpenCode no done/error → idle).
- Gemini CLI / Cursor screens: synthesized from the UI strings in herdr's manifests, each frame
  annotated with the expected state.

## Decisions taken during implementation

(Owner reachable only through the integrator; conservative choices, listed for review.)

1. Turn counter increments when the roll-up enters `working` from unknown/idle/done/error (not from
   blocked: approving a permission continues the same turn).
2. `done` → `idle` (seen) is a presentation of the roll-up; the record stays `done` until replaced,
   so `status.get` still shows what the agent reported.
3. Hook events are kept as one pseudo-record (source `hook`, id `""`) and shown in `status.get`.
4. Per-session hook disable travels as a separate `CreateOptions`, not a new `CreateParams` field,
   to keep `divider-client` callers compiling (R10).
5. zsh/fish users whose startup files put another `claude` ahead of ours on `PATH` get 7501-only
   status (bash is covered by the exported function); documented in contracts/claude-hooks.md.
6. A user-supplied `--settings` on the command line comes after ours; Claude Code then uses the
   user's file and our hooks are not active for that run (7501 still works).
7. Status notifications are coalesced per session to one per 50 ms; intermediate states can be
   skipped, the turn counter still advances.
8. Claude Code's `SessionEnd` hook is not used: Claude Code sends `state=clear` itself on exit
   (observed), and the foreground-process check clears working/blocked of an agent that ends; a
   hook `done` therefore stays visible after Claude Code exits until it is seen.
9. A malformed `id` pair (byte outside the value set) discards the report instead of skipping the
   pair, so it can never fall back to overwriting the root record (spec: "falling back to the root
   record would let a malformed id overwrite it").
10. The scanner follows the VT parser: `ESC` inside a DCS/APC payload ends the string, so a probe
    inside tmux passthrough (`ESC P tmux; ESC ESC ] 7501;? …`) is seen and answered like the
    emulator would see it.
11. Live runs used `claude --permission-mode default` (a command-line flag, not the owner's
    settings) so a permission prompt appears regardless of the owner's auto mode.
12. A new folder opens Claude Code's trust dialog on "No, exit"; the live test moves to "Yes".
    The dialog itself is reported as `blocked/permission` ("trust this folder") — observed.

## Live runs (2026-11-30, this VPS, owner's accounts)

`DIVIDER_LIVE=1 cargo test -p divider-cli --test live -- --ignored --nocapture --test-threads=1`
(real daemon from this branch, real HOME, tiny prompt "Run the shell command touch
divider-live.txt and then reply with only the word ok."):

| Agent | Client | Observed summary transitions | Sources seen | Result |
|---|---|---|---|---|
| Claude Code 2.1.332 | none (daemon answers queries) | idle → working → blocked/permission ("approve Bash: touch divider-live.txt") → working → done, turn 1 | program + hook (UserPromptSubmit, PermissionRequest, PostToolUse, Stop) | pass |
| Claude Code 2.1.332 | ghostty-vt terminal-like client (answers DA1 etc.) | same | program + hook | pass |
| omp 19.3.0 | none | idle → working → done, turn 1 (no permission prompt: omp runs shell tools without asking) | program | pass |
| omp 19.3.0 | terminal-like client | same | program | pass |

- The program status appeared from the first frame in every run: the daemon answered Claude
  Code's probe (`ESC]7501;?BEL ESC[c`) before DA1, with and without a client; the client never
  saw the probe.
- `sha256 ~/.claude/settings.json` identical before and after (SC-007); the owner's own
  `PermissionRequest`/`Notification` hooks kept running next to ours.
- An earlier run, before the trust-dialog fix, showed the trust dialog as program
  `blocked/permission` and Claude Code exiting (code 1) when "No, exit" was confirmed.
- The reduced recordings are `crates/divider-core/src/status/testdata/{claude,omp}.txt`.
