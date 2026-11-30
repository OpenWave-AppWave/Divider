<!--
Sync Impact Report
- Version: 1.0.0 → 1.1.0 (2026-11-30)
- Modified principle: VII "Cross-Platform Clients, Linux-First Servers" → "Every Machine Is a Host"
  (the owner's own computer — Windows natively and WSL distros, macOS, Linux — is a host like any
  server; sessions survive closing the client there too)
- Templates: no changes needed
- Earlier: (template) → 1.0.0 added principles I–VII, Technology Constraints, Development Workflow,
  Governance; performance budgets are initial targets confirmed by the M0 spike
-->

# Divider Constitution

## Core Principles

### I. The Server Owns the Workspace
Processes, PTYs, files, git, worktrees, agent sessions and their state live in `dividerd` on the host
where the code is. Clients (desktop, TUI, CLI) are views. A client crash, a closed laptop or a dropped
SSH connection MUST NOT stop or lose any running work. A client MUST NOT substitute its own filesystem,
credentials or machine state for the host's.

### II. One Protocol, Many Clients
Every capability is exposed through the versioned protocol in `divider-proto` before any client uses it.
The desktop, the TUI and the `dv` CLI talk to the daemon only through that protocol; there are no
client-private side channels. Agents drive Divider through the same CLI humans use. Protocol changes
are breaking unless proven otherwise and require a version bump plus a compatibility note.

### III. Smallest Complete Change (Ponytail)
Before writing code, stop at the first rung that holds: does it need to exist → already in the codebase
→ standard library / platform → an installed dependency → one line → only then the minimum that works.
No speculative abstraction, option or "for later" code. A new dependency is justified in the plan
(why not std / an existing crate). Never cut: validation at trust boundaries, data-loss handling,
security, accessibility.

### IV. Agent-Agnostic, Standards-First
Divider hosts agents; it is not a harness. Integrations use open standards first (OSC 7501 for status,
ACP for structured sessions, MCP for tools), agent-specific adapters second, screen heuristics last.
Divider MUST NOT proxy or store provider OAuth tokens; it runs the official agent CLIs, which own
their own authentication.

### V. Test What Can Break
Logic with a branch, a loop, a parser, concurrency, persistence or security leaves a test behind.
Mandatory coverage areas: protocol encoding/decoding and version negotiation, PTY lifecycle,
reconnect/resume without gaps or duplicates, SSH bootstrap, status parsing (OSC 7501 and heuristics),
git/worktree operations. UI is verified by GPUI headless integration tests and TUI snapshot tests
(`insta`). Trivial glue needs no test.

### VI. Lightweight by Design
Native rendering only (GPUI, ratatui) — no webview, no Electron. Work that is not visible is not done:
clients stream full terminal output only for visible panes; everything else receives status and
metadata. Initial budgets (confirmed or revised by the M0 spike): `dividerd` idle RSS < 30 MB plus
per-session cost, desktop frame work within the 120 Hz budget (~8.3 ms) during heavy terminal output,
single static `divider` binary for servers.

### VII. Every Machine Is a Host
The desktop client is first-class on Windows, macOS and Linux; Windows is the primary development
client. The daemon runs on servers (Linux x86_64/aarch64, macOS) and on the owner's own computer —
natively on Windows, inside WSL distros, and on local macOS/Linux — with the same session model:
closing a client never stops work. Platform differences (ConPTY vs Unix PTY, named pipes vs Unix
sockets, Win32-OpenSSH limits, WSL transport) are handled in one place per concern, never scattered
through features.

## Technology Constraints

- Language: Rust (stable) for daemon, protocol, client runtime, CLI, TUI and desktop. TypeScript for
  plugins only.
- Desktop: GPUI via `gpui-kit`. TUI: `ratatui`. Terminal emulation: `libghostty-vt`.
- Transport: the system OpenSSH client; one long-lived SSH process per host carries the whole
  multiplexed protocol (no reliance on ControlMaster — unsupported by Win32-OpenSSH).
- License: Apache-2.0. Dependencies MUST be license-compatible (checked by `cargo deny`).

## Development Workflow

1. **Size the change.**
   - *Large feature* — a new user-visible capability, a protocol change, a new crate or module, a new
     dependency, or anything beyond roughly a day of work: full Spec Kit flow
     (`/speckit-specify` → `/speckit-clarify` → `/speckit-plan` → `/speckit-tasks` → `/speckit-analyze`
     → `/speckit-implement`).
   - *Small change* — bug fix, wording, refactor inside one module, config tweak: just make the change,
     with a test if Principle V applies.
2. **Before any code** (both sizes, scaled to the change):
   research how to do it well (prior art, docs, upstream code) → look for skills and packages that
   help (`npx skills find`, crates.io) → ask the owner **at least three** questions that change the
   outcome. Record answers in the spec or in `docs/decisions.md`.
3. Decisions with lasting impact are recorded as ADRs in `docs/decisions.md`.
4. Every change passes `cargo fmt --check`, `cargo clippy -- -D warnings` and the tests of the code it
   touches before it is committed. Commits follow Conventional Commits.

## Governance

This constitution supersedes other practice documents. `AGENTS.md` is the runtime guide and MUST NOT
contradict it. Amendments go through `/speckit-constitution`, are versioned semantically
(MAJOR: principle removed or redefined; MINOR: principle or section added; PATCH: wording) and are
recorded in the Sync Impact Report above. Every plan's Constitution Check gates on these principles;
a violation must be justified in the plan's Complexity Tracking table or the plan is rejected.

**Version**: 1.1.0 | **Ratified**: 2026-11-30 | **Last Amended**: 2026-11-30
