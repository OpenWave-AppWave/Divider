# AGENTS.md — Divider

Divider is a remote-first, agent-first workspace: a daemon on each server (`dividerd`) that owns
terminals, agents, files and git, plus a native desktop client (GPUI), a TUI and a CLI that talk to it
over SSH. Read before working here:

- `.specify/memory/constitution.md` — the rules. This file never overrides it.
- `docs/decisions.md` — ADRs and the roadmap.
- `docs/research.md` — landscape and prior art (herdr, OMP, T3 Code, Zed, OSC 7501, ACP).
- `docs/stack.md` — chosen packages and installed skills.
- `DESIGN.md` — the visual system ("Obserwatorium" night-observatory glass, spec 008). Any UI, TUI or CLI output follows it.

## Workflow (mandatory)

1. **Size it.** Large feature (new capability, protocol change, new crate/module, new dependency,
   > ~1 day) → full Spec Kit: `/speckit-specify` → `/speckit-clarify` → `/speckit-plan` →
   `/speckit-tasks` → `/speckit-analyze` → `/speckit-implement`. Small change (bug fix, wording,
   refactor inside one module, config) → just make it.
2. **Before writing any code:** research how to do it well → look for skills (`npx skills find <q>`)
   and crates that help → ask the owner **at least 3** questions that change the outcome. Write the
   answers into the spec or `docs/decisions.md`.
3. **Ponytail is always on** (`.claude/skills/ponytail`): the smallest complete change, no speculative
   code, never cut validation, data-loss handling, security or accessibility. End replies with what
   was skipped or unchecked and any risk.
4. Lasting decisions → new ADR in `docs/decisions.md`.
5. Before committing: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, tests of the
   touched crates. Conventional Commits.

The owner writes in Polish; reply in Polish. Code, identifiers, commits and specs are in English.

## Skills in this repo (`.claude/skills`, also read by omp)

| Skill | Use for |
|---|---|
| `speckit-*` | Spec-driven flow, git feature branches, agent-context refresh |
| `ponytail`, `ponytail-review`, `ponytail-audit`, `ponytail-debt` | Minimal changes, reviews, repo audits |
| `gpui-kit`, `gpui-kit-design-guides` | Any desktop UI work (read the Coding/Design Guides first) |
| `rust-best-practices`, `rust-async-patterns`, `rust-testing` | Rust idioms, tokio, tests |

User-level skills used for UI: `impeccable`, `frontend-design` (read `DESIGN.md` first).

Pinned versions: `skills-lock.json` (restore with `npx skills experimental_install`).

## Layout

```
.specify/          Spec Kit: constitution, templates, scripts, extensions (git, agent-context)
.claude/skills/    Skills (Claude Code + omp)
.omp/commands/     Spec Kit commands for omp
docs/              research, decisions (ADR), stack
specs/NNN-*/       Feature specs, plans, tasks (created by /speckit-specify)
crates/            Rust workspace members (`Cargo.toml` at root globs `crates/*`; see ADR-010)
```

## Toolchain (dev VPS, Linux aarch64)

- Rust stable (≥ 1.96, required by `ghostty-vt`) + targets: `x86_64-pc-windows-msvc`, `{aarch64,x86_64}-unknown-linux-musl`, `{aarch64,x86_64}-apple-darwin`.
- Zig 0.17.1 in `.dev/tools/zig` (required by `ghostty-vt-sys` source builds); `cargo-xwin`, `cargo-zigbuild` in `.dev/cargo-home/bin`.
- Before any cargo command: `. scripts/dev-env.sh` — everything stays inside the repo: build output, cargo home, caches, tools and TMPDIR under `.dev/`, release artifacts under `artifacts/` (both gitignored). The VPS root disk is nearly full; never write to `/tmp`.
- The target dir is shared by all checkouts/worktrees, and path crates get the same artifact names in each: never build two checkouts at the same time.
- Windows: `scripts/xwin.sh build --release -p divider-desktop` (prebuilt libghostty + `zig rc`); static Linux: `cargo zigbuild --target <musl>`.
- The VPS cannot run Windows binaries or build GPUI for Linux; the owner tests on Windows 11. Artifacts: `artifacts/` (`$DIVIDER_ARTIFACTS`).

<!-- SPECKIT START -->
For additional context about technologies to be used, project structure,
shell commands, and other important information, read the current plan
at specs/009-protocol-v2-handover/plan.md
<!-- SPECKIT END -->
