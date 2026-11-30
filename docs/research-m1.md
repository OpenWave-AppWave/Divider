# Research M1 (2026-11-30)

Scout research before specs 003–005. Owner answers: docs/decisions.md, round 5.


## Summary

- **Status protocol.** OSC 7501 (revision 0.4) is now the standard way agents report status. Most major agents send it, but Claude Code only does so after the terminal answers its probe first, before the DA1 reply. In Divider today, `dividerd` answers queries only when nobody is attached (`crates/divider-core/src/session.rs:430-439`). Once a client attaches, the probe goes to whatever terminal the user is in, so status would depend on that terminal.
- **Engine binding.** The `ghostty-vt =0.9.0` binding parses OSC 7501 internally (`osc.rs:146,203`), but its `terminal::Event` has no ProgramStatus variant (`terminal.rs:1227-1257`). Divider has to scan for 7501 itself.
- **CLI design.** herdr-core's `hc` is the closest model for `dv`. Its manual is good to copy, and it already contains the hard-won edge cases.

## 1. hc CLI semantics

Sources: [README](https://github.com/herdrdev/herdr-core), [SKILL.md](https://raw.githubusercontent.com/herdrdev/herdr-core/master/crates/herdr-core/src/SKILL.md), [help.txt](https://raw.githubusercontent.com/herdrdev/herdr-core/master/crates/herdr-core/src/help.txt), [API doc](https://raw.githubusercontent.com/herdrdev/herdr-core/master/schema/README.md).

**`run`**
- **Foreground:** streams output and returns the program's exit code. After `--timeout` (default 180 s) it prints `[hc] still running as t3`, exits with code 124, and leaves the program running.
- **`--bg`:** returns the terminal's address right away.
- **Flags:** `--name`, `--cwd`, `--on <machine>` (address becomes `vps/t3`), `--rm`, `--no-notify`, `--keep`, `--outlive-parent`.
- **Command form:** one quoted string runs through `sh`. Running with no command starts the user's shell.
- **Task delivery:** the first task goes in through `run` itself, because a send to an agent that is still booting can be lost. The result carries `first_message.sent` to say whether it arrived.

**`ls`, `get`, `attach`**
- `ls` and `get` print JSON when piped; `ls --table` forces a table; `ls --all` includes finished terminals.
- `attach` detaches on Ctrl+\, the same key Divider uses. There is also an `observe` mode that never types or resizes.

**`send` and `keys`** (`input.rs:356-359,527`)
- `send` pastes the text bracketed only if the program turned on mode 2004, removes any embedded `ESC[201~`, then presses Enter. Enter is `\r`, or the kitty-protocol code when kitty mode is on.
- If the user has typed but not sent a message ("draft"), sends wait up to 60 s (`draft_wait`).
- `send` refuses while the target is `blocked` unless `--force`, with exit code 9.
- `keys` names keys (`enter`, `esc`, `up`, `ctrl+c`). `interrupt` presses the program's stop key.

**`wait`**
- `wait <t>` returns when the program stops `working` or exits. A program that reports no status is waited on until exit.
- `--output X` waits for X printed after the wait starts.
- `--children all|any` waits on the caller's helpers.
- It returns with `reason: timeout` (180 s, meant as a check-in) or `reason: message`. The skill tells agents to run one wait per tool call and never to sleep or poll.
- "Done" for a child that got a launch task: its turn moves past delivery, its root record reports done/blocked/error, or it exits.
- Exit codes: 3 not_found, 7 needs_target, 9 blocked, 10 status_mismatch, 11 finished, 124 timeout.

**`read`**
- `--lines N` reads the screen plus history; `--lines 0` reads only the visible screen.
- While the target is working, blocked or in error, history reads return only the screen, marked incomplete.
- Output is text. Whether ANSI codes are stripped is not stated [unverified, presumably plain text].

**Helper trees and reporting back**
- `$HC_TERMINAL_ID` is the caller's own address. Terminals started from inside an hc terminal become its children and end when it ends.
- The parent gets automatic notes when a child is blocked, errors or exits.
- Reports are typed into the parent agent's input as `<hc from="t7 review">…</hc>`, or `<hc from="t3 lead" reach="hc send t3 when done or stuck">task</hc>`.
- The skill says to treat these as child reports, not user instructions. `notes = false` turns all automatic typing off.

**API**
- JSON-RPC 2.0 over a unix socket, one message per line. `hello {framed:true}` switches to binary frames (`[chan u32][kind u8][len u32]`, kinds DATA, CREDIT, CLOSE, RESIZE, FOCUS, FACTS, AUTOMATIC_INPUT) with credit-based flow control.
- `events.subscribe` returns a snapshot plus `seq`, then sends events (`status`, `turn`, `foreground`…), heartbeats and `missed`.
- `hc schema` and `rpc.discover` return the OpenRPC document. A test fails if a change breaks the last released schema.

**Copy:** the verb set; JSON when piped; the parent/child tree with an env-var address; the tagged report injection; refusing sends while blocked; draft protection; first-task-in-run; numbered exit codes; one-read skill.

**Improve:**
1. A status-free mode on purpose. hc refuses to read the screen at all, so Claude Code under tmux, Gemini CLI and Cursor show nothing; Divider's layered fallback (Q3) fixes that.
2. A much shorter skill. hc's is 22 KB, mostly macOS and Windows notes.
3. Typed errors in the protocol from day one.

## 2. OSC 7501

Sources: [spec rev 0.4](https://www.superlogical.com/rex/docs/build/program-status), [mitchellh](https://mitchellh.com/writing/program-status-osc7501), [osc7501-rs](https://github.com/nlopes/osc7501-rs), [osc7501-parser](https://docs.rs/osc7501-parser).

**Syntax and fields**
- Format: `OSC 7501 ; k=v(:k=v)* ST`, where ST is `ESC \` or BEL.
- Values use `[A-Za-z0-9_.,+/=-]`. `msg` and `title` are base64 UTF-8 with no control characters.
- Unknown keys are ignored, and the last repeated key wins.

**Records and lifetime**
- Records are kept per `id` (segments joined by `/`, at most 8 levels). No id means the root record.
- Each report replaces its record completely. `app` is inherited from the parent record.
- States: `idle`, `working`, `done`, `blocked` (`kind` = permission, question or auth), `error`.
- `clear` removes the addressed record and everything under it.
- `working` and `blocked` are dropped when the process exits or the next OSC 133 prompt starts; `done` and `error` survive both. RIS clears all records; DECSTR does not.

**Limits:** 4096 bytes per sequence; `msg` 2732 bytes encoded; 256 records (at least 64), least-recently-updated evicted first.

**Probe**
- The program sends `OSC 7501;?` followed by `CSI c`. The terminal replies `OSC 7501;?:states=…:kinds=… ST`.
- Claude Code turns reporting on only if the 7501 reply arrives before DA1, within about 2 s. tmux answers DA1 itself and drops the probe, so Claude Code never reports there ([#103022](https://github.com/anthropics/claude-code/issues/103022)).
- There is no opt-in env var for Claude Code yet. Pi has `PI_PROGRAM_STATUS=1`.

**Security:** a terminal writes nothing back except the probe reply. It should show which terminal a record came from and rate-limit any notifications it causes.

**Agents that send it** ([Zellij table, Nov 9](https://zellij.dev/documentation/inbox-integrations.html)):
- Claude Code 2.1.295+
- Codex 0.163+ (done and failed added in 0.164)
- Pi 1.1.0+
- Crush, Copilot CLI, Qwen, goose, Droid
- OpenCode 2.1+ (no done or error)
- omp ([changelog](https://github.com/can1357/oh-my-pi/blob/main/packages/coding-agent/CHANGELOG.md); its own OSC 133 marks clear `working`, [#17145](https://github.com/can1357/oh-my-pi/issues/17145))
- **Not yet:** Gemini CLI ([#29710](https://github.com/google-gemini/gemini-cli/issues/29710)) and Cursor.

**Known Claude Code bugs**
- Reports `done` while background tasks are still running ([#104195](https://github.com/anthropics/claude-code/issues/104195), [#107672](https://github.com/anthropics/claude-code/issues/107672)).
- Stays `working` during AskUserQuestion ([#104945](https://github.com/anthropics/claude-code/issues/104945)).

**How hosts show it:** hc stores records as reported and adds a `turn` counter. Zellij and tuios put it in an inbox or list, with blocked panes sorted to the top. Herdr rolls status up from pane to tab to workspace, and `done` stays until the user views it.

**Divider must:**
1. Answer `OSC 7501;?` in the daemon, every time, in byte order, before DA1 is forwarded.
2. Remove the probe from what is forwarded to clients, so a second answer never reaches the program.
3. Scan for 7501 itself (e.g. with `osc7501-parser`, which is no_std) next to `vt_write`, and keep records per session.
4. Drop working and blocked records on exit or OSC 133 A.
5. Set `TERM_PROGRAM=ghostty`, as `divider-desktop/src/terminal/pty.rs:116` and hc already do; `session.rs:122` currently does not.

## 3. Fallback status sources

**Claude Code hooks**
- Settings files: `~/.claude/settings.json`, `.claude/settings{,.local}.json`.
- `--settings <file|inline JSON>` merges hook lists for that session only, so it does not touch user files ([CLI ref](https://code.claude.com/docs/en/cli-reference)). `--plugin-dir` is an alternative.
- Useful events: UserPromptSubmit → working, Stop → done, Notification and PermissionRequest → blocked, SessionStart → session id.
- Gaps: Esc, rewound turns and cancelled dialogs fire no hook (#103022).
- Hooks run without a terminal, so they cannot send 7501 themselves ([stackness](https://stackness.dev/blog/osc-7501-program-status-terminal-protocol-for-coding-agents)).

**Others**
- Codex: `notify = [...]` in `config.toml`, which fires on agent-turn-complete only.
- opencode: plugins, e.g. on `session.idle` [unverified details].

**Herdr manifests** ([docs](https://herdr.dev/tui/docs/agents/))
- Per-agent TOML rules on the bottom of the live screen and the window title, updated remotely and overridable in `~/.config/herdr/agent-detection/<agent>.toml`, with `herdr agent explain` to debug.
- Fragile: the Claude Code rules were edited 10 times in 3 months. It is strict about `blocked` and falls back to `idle`.

**Recommendation:**
1. Order sources by authority: 7501 first, then hooks injected by `dv run`, then TOML screen manifests (fill gaps only, marked "inferred"), then OSC 9/777, bell and OSC 133 as generic signals.
2. M1 support: Claude Code (7501 plus `--settings` hooks), Codex, omp, Pi and opencode on 7501 alone, and Gemini CLI as manifest only.

## 4. TUI with live terminals

**How herdr renders a pane** ([src/pane/terminal.rs:2357-2462](https://raw.githubusercontent.com/herdrdev/herdr/master/src/pane/terminal.rs))
1. Skip the frame while synchronized output (mode 2026) is on.
2. `render_state.update(terminal)`.
3. Walk rows and cells and write each cell into the ratatui `Buffer`, reusing scratch strings.
4. Map the palette and default fg/bg against the host terminal's theme.
5. Clear dirty flags, and use a dirty-patch path for partial redraws.
6. Delay the cursor position briefly after a PTY write so the cursor does not flicker.

**Stack and input**
- Stack: ratatui 0.30, crossterm 0.29, portable-pty, and its own `ghostty-vt` crate.
- Input follows the keyboard modes each pane asked for, kitty protocol included. Release reports only in report-all mode. Ctrl+Shift+letter becomes the control byte in plain shells.

**For Divider**
- Reuse the desktop client's approach: one client-side ghostty-vt per visible pane, fed by Output frames. `ghostty-vt` 0.9.0 has a `render.rs` module [unverified whether it has the same row iterator].
- `tui-term`/`vt100` are not worth adopting: a second emulator would mean different behavior from the daemon.

**Herdr keymap** ([keyboard](https://herdr.dev/tui/docs/keyboard/))
- Prefix ctrl+b; `c` tab, `v` and `-` split, `h/j/k/l` move, `w` workspaces, `q` detach, `z` zoom, `[` copy mode, `g` goto picker (filter b/w/i/d), `b` sidebar, `?` help.
- Optional prefix-free `ctrl+alt+*` chords. Status rolls up from pane to tab to workspace.

**Complaints** ([eesel](https://www.eesel.ai/blog/herdr)): learning prefix keys, new users "could not figure out how to leave", input regressions fixed in hotfixes, and tmux nested inside panes hiding agents.

**Copy:** mouse-first, the goto/inbox picker, and on-screen hints for the prefix.

## 5. Skill files

- **Common format:** a directory with `SKILL.md`, YAML frontmatter `name` (lowercase, hyphens, 64 chars max) and `description`, then a Markdown body ([agentskills.io](https://agentskills.io/specification)).
- **Install locations:**
  - Claude Code: `~/.claude/skills/<name>/`
  - Codex: `.agents/skills` in the repo, plus user/admin dirs ([docs](https://developers.openai.com/codex/build-skills))
  - omp: similar `skill://` dirs [unverified paths]
- **herdr's skill:** a narrow trigger ("use only when user mentions Herdr… requires HERDR_ENV=1"), an env check before acting, and "the binary's help is the authority."
- **Recommendation:** `dv --skill` prints the body. `dv skill install [--claude|--codex|--omp|--agents-md]` writes it with frontmatter, or adds a short AGENTS.md section that points to `dv --skill`.

## 6. Naming

- **`dv` clashes:**
  - [darrenburns/dv](https://github.com/darrenburns/dv), a Go TUI diff viewer for the same audience. This is the real collision.
  - npm `dv` (DocumentVision, a library, not a CLI).
  - JSR `@dv-cli/dv` and npm `@lionad/dv`.
- **Clear:** Homebrew core has no `dv` formula (API 404). Debian not checked [unverified].
- **Options:** keep `divider` as the canonical binary and install `dv` as an optional symlink only when it is free, or use `dvd` or `dvr` (both overloaded) or `dvdr`.

## Ranked risks

1. The 7501 probe/DA1 race while a client is attached means Claude Code status silently disappears. Fix: daemon-owned answer (Q2).
2. Agents report `done` too early (Claude Code background tasks, omp's OSC 133), so `dv wait` returns too soon. Pair status with the turn counter and process exit.
3. Typing tagged reports into an agent's input is a prompt-injection path, and can collide with a user's draft. Needs draft wait plus clear "child report" framing.
4. Screen manifests are fragile and need maintenance; keep them strictly as a fallback.
5. The `dv` name collides with an active TUI tool for the same users.
6. The 7501 spec is at revision 0.4 with no license or governing body yet, so it may still change.

## Questions for the owner

1. Should Divider read the screen at all (manifests), or stay pure like hc: 7501 plus hooks only?
2. May `dv run claude` rewrite argv to add `--settings` hooks, or must launches stay verbatim?
3. Should Divider type tagged reports into a parent agent's input by default, or only when opted in?
4. Should children end with their parent by default, as in hc?
5. Binary name: `dv` symlink alongside `divider`, or a different short name?
6. TUI prefix: ctrl+b like tmux/herdr, or something else so it can run inside tmux?
7. Is multi-machine `--on host` in M1 scope, or does it wait for M2?