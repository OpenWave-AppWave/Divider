# Contract: screen rules (inferred status)

Used only for a session whose identified agent (data-model.md, R7) has a rule set and has sent no
OSC 7501 report since it started. Result is marked `source: "screen"` and never replaces a fresher
program or hook status.

## Files

- Shipped (compiled in): `crates/divider-core/src/status/rules/gemini.toml`, `cursor.toml`.
- Owner overrides: `$XDG_CONFIG_HOME/divider/agent-detection/<name>.toml` (default
  `~/.config/divider/agent-detection/`). A file whose `agent` equals a shipped one replaces it; other
  agents are added. Changes apply within 2 s of the next evaluation, no restart. Invalid files:
  one log line, ignored.

## Format

```toml
agent = "gemini"            # rule set id
processes = ["gemini"]      # names that select it (default [agent])

[[rule]]                    # ordered: first match wins; no match → idle
state = "blocked"           # idle | working | blocked | done | error
kind = "permission"         # with blocked: permission | question | auth
lines = 0                   # bottom non-empty rows searched; 0 = whole visible screen
contains = ["allow execution"]           # all must appear (case-insensitive)
any = [{ contains = ["yes"] }, { any = [{ contains = ["waiting for user confirmation"] }] }]
title = []                  # all must appear in the window title
```

A rule with neither `contains`, `any` nor `title` never matches.

## Evaluation

On output, at most every 250 ms and once 250 ms after the last output: the live screen (not the
scrolled history) as plain text, lower-cased, trailing blank rows dropped.
