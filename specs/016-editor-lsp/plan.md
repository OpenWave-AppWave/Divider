# Implementation Plan: Main Editor with Language Servers

**Branch**: `016-editor-lsp` | **Date**: 2026-12-01 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/016-editor-lsp/spec.md`

## Summary

Each host's daemon gains a language-server manager behind the new capability `lsp`: it resolves a
file's language, server and project root (one table in `divider-proto`, servers found on the owner's
login PATH, roots by outermost marker within the repository), runs one server process per (server,
root) shared by all clients, initialises it once with a fixed capability set, and multiplexes clients
over a new spec 009 stream kind `lsp` carrying LSP JSON-RPC as JSON lines at `Background` priority:
request ids rewritten, an allowlist of methods, server requests answered by the daemon, canonical
file URIs with symlink/Windows mapping, a last-editor-drives document rule, diagnostics and progress
cached and replayed. Servers restart after crashes, stop after 10 idle minutes, are limited to 8, and
are stopped cleanly at a handover's commit point (nothing added to the handover state). The desktop
turns 015's read-only file card into an editor card with tabs (preview tab), modified state,
conditional saves through 015's `fs.write`, a proactive conflict bar (Compare via `similar` + gpui-kit
`Diff`, Reload with undo, Overwrite), autoreload of clean buffers, gpui-kit editor providers for
completion, hover, definition and code actions plus our references, rename, formatting, workspace-edit
application, a Problems view in the explorer card, a large-file view, and VS Code-like keys in editor
focus. The CLI gets `divider lsp ls|stop`. Error codes 100–105 (106–109 reserved), ADR-029.

## Technical Context

**Language/Version**: Rust stable ≥ 1.96 (edition 2024)

**Primary Dependencies**: existing — tokio, serde/serde_json, gpui-kit 0.11 (code editor
`InputBaseState<EditorMode>`, `Lsp` providers, `Diff`, `Command`, dialogs, notifications,
`uniform_list`), 015's `files` client/daemon modules, 007's job-object helper, `windows-sys`.
**Already in the lock file, new to these crates**: `which` 8 (core), `lsp-types` 0.97, `ropey`
2.0.0-beta.1, `similar` 2.7 (desktop, not behind `gui`). **New**: gpui-kit grammar features
(15 tree-sitter grammars, desktop only). Justification: research R21, Complexity Tracking.

**Storage**: host — `settings.toml [lsp]` (owner-edited, read only), server logs
`~/.divider/log/lsp/*.log` (≤ 2 MiB each). Desktop — `desktop.json` `editor.*`. No new persistent
daemon state; nothing in the handover state.

**Testing**: cargo test — proto (language table, URI encode/decode tables for both platforms,
capability constant shape, serde round trips), core unit tests (framing, roots, discovery with a fake
clock and fake PATH, login-env parsing, settings) and in-process tests with a fake LSP server helper
binary (multiplexing, documents, caches, restart/idle/limit, stop with a server ignoring `shutdown`,
handover commit), client tests (conn, events, encoding tables), desktop pure-logic tests without
`gui` (text, sync, model state machine, workspace edits, problems, keys, settings), CLI insta + e2e
through the throwaway sshd (`divider lsp ls/stop`, a real rust-analyzer when installed: ignored test).
Windows code (job objects, registry PATH, `.cmd`) and all GPUI views: compile + clippy via
`scripts/xwin.sh`; behaviour in quickstart owner steps.

**Target Platform**: hosts Linux x86_64/aarch64, macOS, Windows 11; desktop Windows (primary),
macOS, Linux; CLI everywhere; TUI unchanged.

**Project Type**: Rust workspace (proto, core, client, cli, desktop).

**Performance Goals**: SC-001 (8.3 ms frames while typing at 50,000 lines; 500 ms open at 100 ms RTT),
SC-002 (≤ 1 s change → reload/bar), SC-004 (completion ≤ 300 ms + server time, ≤ 2× during a 1 GiB
transfer), SC-006 (large view never blocks > 100 ms), SC-009 (< 20 MB daemon overhead).

**Constraints**: client never composes host paths (015) and builds URIs only with the shared encoder;
no document text on the daemon or in logs; servers never started from project-local binaries; every
server child stops with it; 009 compatibility rules; shared cargo target dir (no parallel builds).

**Scale/Scope**: ≤ 8 servers per host, ≤ 16 `lsp` streams per connection, ≤ 500 diagnostics per file /
20,000 per server, documents ≤ 4 MiB editable, large view ≤ 64 MiB, ~100 open documents per window.

## Constitution Check

| Principle | Gate | Status |
|---|---|---|
| I. Server owns the workspace | Language servers run on the host with the host's toolchain and login environment; the daemon owns their lifecycle, roots and diagnostics cache; buffers are views that save through 015's conditional write; nothing about the workspace is substituted from the PC | ✅ |
| II. One protocol | Capability `lsp` with methods, one stream kind, extension notifications, codes 100–105, all in `divider-proto`; payload is LSP 3.17 (an open standard); compatibility rules in contracts/protocol.md; the 009 priority addition is local to each sender (no wire change) | ✅ |
| III. Smallest complete change | No LSP framework crate (~300 lines of framing/routing), no text on the daemon, no client file watching, plain-text completions (no snippet engine), problems and references reuse the explorer card and 015's result list, Compare reuses `similar` + gpui-kit `Diff`, no tab restore / crash recovery / keymap customisation / merge editor; grammar set limited to 15 | ✅ |
| IV. Agent-agnostic, standards-first | LSP as the standard; agents unaffected (they keep editing files; the editor protects their writes); `divider lsp` not pushed into the agent manual | ✅ |
| V. Test what can break | Parsers (framing, URIs, settings, login env), concurrency (multiplexing, documents, restart/idle/limit), persistence/data loss (save/conflict state machine, workspace edits, line endings/BOM round trips), security (no project-local binaries, env filtering, message limits) tested; UI logic tested without GPUI | ✅ |
| VI. Lightweight | Servers only while used (idle stop, limit), daemon overhead < 20 MB, incremental sync, Background priority below visible terminals, large files never loaded into the editor | ✅ |
| VII. Every machine is a host | Windows specifics confined to `lsp::discover` (registry PATH, `.cmd`), `lsp::server` (job objects via 007), `proto::lsp::uri` (drive letters, tested on every OS); no handover on Windows handled by the same "no relay" rule as 015 | ✅ |

Re-checked after design: no change. AGENTS.md's "ask the owner ≥ 3 questions": round 9 #2 answered
the research's editor question (main editor with LSP in M2); remaining choices are in spec
Clarifications and research "Decisions" (owner reachable only through the integrator).

## Project Structure

### Documentation (this feature)

```text
specs/016-editor-lsp/
├── spec.md, plan.md, research.md, data-model.md, quickstart.md, tasks.md, analysis.md
├── checklists/requirements.md
└── contracts/ protocol.md, lsp-stream.md, servers.md, client-api.md, desktop.md, cli.md
```

### Source Code (repository root)

```text
crates/divider-proto/src/
├── lsp.rs                 # NEW: params/results, ServerInfo, status, codes, limits, client capabilities
├── lsp/languages.rs       # NEW: language + built-in server table (ids, names, grammar, comment, markers)
├── lsp/uri.rs             # NEW: canonical file URIs (unix/windows)
└── rpc.rs                 # capability `lsp`, method names, codes 100–105
crates/divider-core/src/
├── lsp/mod.rs             # NEW: LspService, RPCs, stream kind registration, connection cleanup
├── lsp/framing.rs         # NEW: Content-Length codec
├── lsp/discover.rs        # NEW: candidates, which_in, cache; Windows registry PATH
├── lsp/env.rs             # NEW: login environment resolution + filtering
├── lsp/root.rs            # NEW: roots
├── lsp/server.rs          # NEW: process, initialize, lifecycle, restart, stop, logs
├── lsp/mux.rs             # NEW: ids, allowlist, server requests, documents, URI rewrite, caches
├── settings.rs            # [lsp] section
├── streams.rs             # per-kind data priority (009 addition)
├── handover.rs            # commit step: stop language servers before execv
└── server.rs              # capability, dispatch, per-connection limits
crates/divider-core/src/testkit.rs     # fake_lsp: scripted fake language server, run by re-executing a test binary
                                       # (settings command = [test exe, "--exact", "fake_lsp_entry", "--nocapture"]; script = `.fake-lsp.json` in its cwd, the root)
crates/divider-client/src/
├── lsp.rs                 # NEW: typed RPCs, LspConn, events, encoding
├── files.rs               # read_file max cap 64 MiB
└── stream.rs              # per-kind data priority (client side)
crates/divider-cli/src/
├── lsp.rs                 # NEW: divider lsp ls|stop
└── main.rs                # subcommand wiring
crates/divider-desktop/src/
├── editor/text.rs         # NEW (pure): decode/encode, line endings, BOM, indentation, limits
├── editor/sync.rs         # NEW (pure): InputEdits → LSP changes, encodings
├── editor/model.rs        # NEW (pure): document state machine, open rules, save queue
├── editor/workspace_edit.rs # NEW (pure): WorkspaceEdit planning and summary
├── editor/problems.rs     # NEW (pure): ProblemsModel
├── editor/mod.rs          # NEW: open(), EditorRegistry, palette commands, keys wiring
├── editor/card.rs         # NEW: EditorCard view (tabs, path bar, bars)
├── editor/document.rs     # NEW: Document entity, EditorState setup, save/reload/conflict flows
├── editor/compare.rs      # NEW: compare tab (similar + Diff)
├── editor/large_view.rs   # NEW: large-file view
├── editor/lsp_hub.rs      # NEW: LspHub, providers (completion, hover, definition, code actions)
├── editor/actions.rs      # NEW: references, rename, format, Ctrl+D, Ctrl+/, go to line, F8
├── editor/problems_view.rs # NEW: Problems mode of the explorer card
├── files/file_card.rs     # REMOVED (015's read-only card, replaced by the editor card)
├── files/explorer.rs, files/search.rs  # switch "Problems", references result set, open() calls
├── keys.rs, settings.rs   # editor key table + tests; editor settings
├── glass.rs               # error mark on the content surface ≥ 3:1 test
└── ui/theme.rs            # syntax colours from ANSI-16, DiagnosticColors
crates/divider-desktop/Cargo.toml  # lsp-types, ropey, similar; gpui-kit tree-sitter features
docs/decisions.md          # ADR-029
```

**Structure Decision**: daemon language-server logic in `divider-core/src/lsp/`, one module per
concern (Windows specifics only in `discover.rs` and `server.rs`); everything both sides must agree on
(language table, URI canon, client capabilities) in `divider-proto::lsp`; the client library carries
framing and ids only; the desktop splits pure editor logic (testable on the Linux host) from GPUI
views in a new `editor/` module next to 015's `files/`; no new crate.

## Complexity Tracking

| Item | Why needed | Simpler alternative rejected because |
|---|---|---|
| Daemon-side multiplexer (ids, documents, caches) | One warm server shared across windows and reconnects (SC-005), diagnostics available at attach (FR-015), URI mapping (FR-019) | A byte pipe per client: cold index after every reconnect, N× memory, no mapping |
| 009 per-kind data priority | Completions must not queue behind transfers (SC-004) | `Bulk` FIFO: up to a credit window (≤ 1 MiB) ahead of each LSP message |
| Login-shell environment resolution | Servers live in rustup/nvm/Go paths the daemon's `sh -s` environment lacks | Daemon PATH only: "no server found" for most owners; asking the owner to configure paths contradicts "no setup" |
| 15 tree-sitter grammars | Highlighting for the owner's languages (Rust, TS/JS, Python, Go, C/C++, config formats) | All 35 (binary size); none (unreadable code); `syntect` (second highlighting stack, regex-based, slower on big files) |
| Large-file view | gpui-kit editor designed for ≤ 50K lines (research-m2 risk 4) | Summary only: logs and generated files unreadable in Divider |
| `lsp.lines` RPC | Reference and definition lists need line text of files that are not open | Client reads each whole file (up to 4 MiB × N over SSH) |

## Risks

1. **gpui-kit editor gaps** (completion `additionalTextEdits`, keyboard hover anchor, rebinding
   macOS Cmd+Shift+F, `InputEditsEvent` positions with multi-cursor): verified first in T021/T022;
   fallbacks named in research R11 (apply edits ourselves, popover at `cursor_bounds`).
2. **Servers that do not watch files themselves** when the client does not (pyright, tsserver, clangd
   [INFERENCE]): diagnostics in open files could go stale while agents edit other files; T030 checks
   each; gopls gets `fileWatcher: "fsnotify"`. If one fails, its built-in entry gets the server's own
   watcher option (as gopls) — no client-side watching.
3. **Login shell quirks** (slow rc files, interactive prompts, fish/nushell): 10 s limit with fallback;
   the marker protects parsing; owners can name absolute commands in settings.
4. **Memory of language servers** (rust-analyzer GBs): bounded by `max_servers` and idle stop only;
   `divider lsp ls` shows RSS on Linux.
5. **Sibling branches change shared files** (`rpc.rs` codes/capabilities, `server.rs`, `streams.rs`,
   `handover.rs`, desktop `keys.rs`, `settings.rs`, 015's `files/` modules): merge conflicts at
   integration; additive changes only. 016 must land after 015 (it edits 015's file card and search
   panel).
6. **Handover adds up to 2 s** to the commit step while servers stop; within 009's limits, measured in
   T042.
7. **No crash recovery of unsaved text**: a desktop crash loses unsaved edits (prompted on every
   orderly close); recorded in research Decisions 19.
8. **Desktop binary size** grows with 15 grammars (several MB [INFERENCE]); T045 measures.
