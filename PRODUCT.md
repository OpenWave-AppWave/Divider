# Product

<!-- impeccable:product-schema 1 -->

## Platform

adaptive

Native desktop application (Rust, GPUI via gpui-kit) on Windows 11 (primary), macOS and Linux, plus a
terminal UI (ratatui) and a CLI. Not a web app. "adaptive" here means one product whose surfaces
follow each desktop OS's window conventions (Windows 11 Acrylic and Snap Layouts, macOS vibrancy).

## Users

Developers like the owner who run many coding agents (Claude Code, Codex, omp, OpenCode…) on VPS
servers and on their own machine. They work for hours a day in front of a large monitor, keep many
agents running in parallel, and occasionally check on them from a laptop or a phone over SSH.
Their job: delegate work to agents, notice immediately which agent needs a decision, answer it,
review what agents produced, and keep everything running when they disconnect.

## Product Purpose

One place to run and watch coding agents on every machine — servers over plain SSH and this
computer — replacing the current "VS Code Remote-SSH just to open a terminal, then herdr inside it"
workflow. Success: the owner closes VS Code for agent work, sees at a glance who is waiting, and
never loses an agent's work to a disconnect.

## Positioning

Agents live in a daemon on each machine, so work survives disconnects and is reattached exactly from
any device; the daemon owns status (who is working, who is blocked on you, who is done), and the
same workspace carries a light IDE (files, diffs, ports) instead of a separate editor. Divider runs
the agents the owner already uses; it is not an agent itself.

## Operating Context

- Long sessions at a desk, large monitor, Windows 11 with Acrylic/transparency effects; dark and
  light mode follow the OS.
- Dozens of sessions across several hosts; most of the time agents work unattended, the owner
  steps in when one is blocked.
- Keyboard-heavy terminal work alongside mouse use; terminals stream heavy output.
- Remote access from a laptop or phone through the TUI.

## Capabilities and Constraints

- Shipped: daemon with persistent sessions and exact reattach, SSH bootstrap, CLI, desktop spike with
  dock of live terminal panes and benchmark mode. In progress: agent status (OSC 7501, hooks, screen
  fallback), local host (macOS/Linux, WSL), agent CLI, TUI, native Windows host.
- Planned (M2+): file explorer, editor, diffs, git, port forwarding, multi-host sidebar,
  notifications, structured agent view, worktrees and PR flow, plugins.
- Rendering constraints: GPUI blurs only the whole window (no per-element backdrop blur); terminals
  need high text contrast; 144 Hz frame budget; must work with blur unavailable (opaque fallback).
- Terminology: host, session, pane, space (project), tab, agent, status (working, blocked, done,
  error, idle), helper.

## Brand Commitments

- Name: Divider.
- A glass (translucent, blurred) window material is binding.
- The v0 "Pryzmat" palette is replaceable material, not a commitment.
- References the owner admires: Stencil's Tern and the herdr app.

## Evidence on Hand

- Real product: the running desktop spike (`artifacts/001/`), daemon and CLI (`artifacts/002/`).
- No customers, testimonials, benchmarks of record or pricing exist; none may be invented.

## Product Principles

1. Status first: who needs the owner is visible without opening anything.
2. Never lose work: closing, disconnecting or crashing a client never stops an agent.
3. Every machine is a host: remote and local behave the same.
4. Fast and light: native rendering, terminal-grade responsiveness.
5. Familiar where it counts: standard controls and terminal behaviour; distinctiveness lives in
   material, colour and one signature move.

## Accessibility & Inclusion

Text contrast at least WCAG AA on every translucent surface; status never conveyed by colour alone;
keyboard-complete; reduced motion respected.
