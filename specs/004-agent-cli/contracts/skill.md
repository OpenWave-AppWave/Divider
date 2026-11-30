# Contract: the agent manual and its installation (FR-010, US4)

## Text

The manual is `crates/divider-proto/src/skill.md` (the shipped text; this contract does not copy
it). Requirements, checked by tests:

- under 8 KB (8192 bytes) — SC-006;
- every line in a code block that starts with `divider ` parses with the shipped CLI parser
  (comments after `#` and quotes handled like `sh`) — SC-006;
- it contains: the verbs `run`, `wait`, `read`, `send`, `keys`, `interrupt`, the exit-code table,
  the report format, and the rule "one `divider wait` per tool call, never `sleep` or poll".

## `divider --skill`

Prints the manual to stdout, exit 0. Works anywhere (no host, no daemon).

## `divider skill install [--claude] [--codex] [--omp] [--agents-md [FILE]]`

| flag | writes |
|---|---|
| `--claude` | `~/.claude/skills/divider/SKILL.md` |
| `--codex`, `--omp` | `~/.agents/skills/divider/SKILL.md` (Codex's user skill location; omp also loads it) |
| `--agents-md [FILE]` | a section between `<!-- divider:start -->` and `<!-- divider:end -->` in FILE (default `./AGENTS.md`, created if missing) |
| none | `--claude` and `--codex` |

`SKILL.md` = frontmatter, a blank line, then the manual:

```yaml
---
name: divider
description: Run programs and helper agents in persistent Divider terminal sessions — start (divider run), wait (divider wait), read (divider read), type (divider send). Use when DIVIDER_SESSION is set, the user mentions Divider or dv, or to delegate work or get a second opinion from another agent.
---
```

The AGENTS.md section: a heading `## Divider` and two lines: this project runs under Divider; run
`divider --skill` once to learn `run`/`wait`/`read`/`send` before delegating.

Idempotent: a file or section is rewritten only when its content differs; output lists each path
with `installed`, `updated` or `up to date`. Files are written atomically (temp file + rename);
an existing symlinked skill directory is written through.

## Session-only skill for Claude Code

The daemon writes, per instance, `~/.divider/run/<instance>/claude-plugin/` containing
`.claude-plugin/plugin.json` (`{"name": "divider", "description": …, "author": {"name": "Divider"}}`)
and `skills/divider/SKILL.md` (as above). The spec 003 wrapper and argv injection add
`--plugin-dir <that directory>` next to `--settings <file>`, under the same conditions (hooks on,
terminal on stdin and stdout, `DIVIDER_SESSION` set). Claude Code lists it as `divider:divider`.
No owner file is written.
