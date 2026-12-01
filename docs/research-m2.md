# Research M2 (2026-12-01)

Scout research before M2 specs. Owner answers: docs/decisions.md (round 9).


## Summary

- **The protocol is the main blocker for M2.** The v1 wire protocol has no file, stream or port frames. Frames are capped at 1 MiB, there are only four send priorities, and any new frame kind bumps the protocol version (`specs/002-daemon-ssh-reattach/contracts/protocol.md`).
- **Upgrades can hide running agents.** Each Divider version runs its own daemon instance (`run/<version>-<sha>/`), and other instances are "reported, never killed" (`specs/002…/data-model.md:38`). Every M2 release that changes the protocol therefore starts a new daemon, and the agents in the old one keep running but disappear from the new client.
- **gpui-kit 0.11 covers most of the UI** (read from the vendored sources in `.dev/cargo-home/registry/src/…`):
  - Built in: an editor, a read-only split/unified diff view, a virtualized tree and drop-in from the OS.
  - Gaps: the editor docs say it handles "large text up to about 50K lines", not the 200k that ADR-004 claims. Dragging files out of the window has no Windows backend.

## Q1 — What VS Code Remote-SSH users rely on, and how Zed does it

**Daily VS Code features** (my judgement, no usage data):
- Must have: terminal, explorer tree, Ctrl+P quick open, editor with syntax highlighting, search across files, ports panel with auto-forward and "open in browser", drag-and-drop upload and download.
- Nice to have: the git SCM view.
- Rarely needed for agent work: the problems panel, because it needs LSP, which is planned for M4.

**How VS Code finds ports** ([test plan #180696](https://github.com/microsoft/vscode/issues/180696)):
- *process* polls `/proc` for processes listening on a port. It forwards each one with process info and stops forwarding when the process exits.
- *output* scans terminal and debug output for URLs that look like ports.
- *hybrid* forwards from output immediately and uses `/proc` polling for process info and for stopping.
- After 20 or more auto-forwarded ports, VS Code switches itself to hybrid, which users report as confusing ([#10926](https://github.com/microsoft/vscode-remote-release/issues/10926), [#200795](https://github.com/microsoft/vscode/issues/200795)).

**How Zed does remote projects:**
- The headless `remote_server` runs a full `Project`. Every operation is an RPC, and file operations, LSP and terminals share one connection ([wiki](https://factory.com/open-source-wikis/zed?page=features%2Fremote-development.md)).
- The worktree scanner keeps a snapshot of entry metadata, not file contents. Ignored directories stay `UnloadedDir` until expanded (`expand_entry`). Updates go out in chunks via `split_worktree_update`, and the watcher latency is `FS_WATCH_LATENCY = 100ms` ([worktree.rs](https://raw.githubusercontent.com/zed-industries/zed/v1.18.1/crates/worktree/src/worktree.rs)).
- [INFERENCE] The file finder seems to run on the client against the replicated snapshot.

**Where Zed's approach fails:**
- One user saw 5.8M entries in the snapshot with only 5,103 visible, which froze the UI for 20+ s; excluding `node_modules` fixed it ([#62545](https://github.com/zed-industries/zed/issues/62545)).
- The remote explorer goes stale on slow filesystems ([#56156](https://github.com/zed-industries/zed/issues/56156)).

**Lesson for Divider:** don't copy a full tree to the client. Index on the daemon and send only results.

## Q2 — Remote file protocol for the daemon

**Prior art:** distant's `Request` enum has FileRead/Write, DirRead, Watch and Search, with native or polling watching ([docs](https://docs.rs/distant-protocol/latest/distant_protocol/enum.Request.html), [config](https://distant.dev/reference/cli/config/server)).

**Proposed design:**
- **`fs.list`**: lazy, one directory per call. Use the `ignore` crate's `WalkBuilder` with depth 1 and return `ignored: bool` instead of hiding entries, so the explorer can dim them.
- **`fs.read` / `fs.write`**:
  - Read returns an etag made of `(dev, inode, size, mtime_ns)` plus a content hash. mtime alone is unreliable because of coarse granularity on some filesystems.
  - Write takes `if_match`. A mismatch returns a conflict, and the editor shows a diff against the version on disk.
  - Write via a temp file, `fsync`, then rename, preserving mode. Fall back to writing in place for hardlinks and symlinks.
- **Binary and large files:** sniff for NUL bytes like ripgrep's `BinaryDetection` ([grep-searcher](https://docs.rs/grep-searcher)). Open files over a size threshold read-only, or as a hex/"open anyway" view.
- **Watching (`fs.watch`):**
  - Use `notify` with [notify-debouncer-full](https://docs.rs/notify-debouncer-full), which matches renames and coalesces events, at about 100 ms like Zed.
  - Watch only the directories that are expanded or have open files, plus the git index and HEAD.
  - inotify watch and queue limits are finite ([inotify(7)](https://man7.org/linux/man-pages/man7/inotify.7.html)). On queue overflow, rescan.
- **Quick open:**
  - The daemon builds a path index with `WalkParallel` per project root, keeps it in memory and updates it from the watcher.
  - Matching uses [nucleo](https://github.com/helix-editor/nucleo) on the daemon, and only the top N results stream back, keyed by request id and cancellable.
  - This keeps the client thin (ADR-001) and lets the TUI reuse it.
- **Search:** run `grep-searcher` + `grep-regex` over the same walker on the daemon. Stream results, cap them, and cancel on a new query.
- **Transfers:**
  - Add a generic byte-stream channel with Open, Data (≤64 KiB), Credit and Close frames, plus a new `Bulk` priority below background output so terminals never stall.
  - Each stream gets its own credit window of 256 KiB–1 MiB.
  - Uploads go to a temp file, are checked with sha256, then renamed. Allow resume from an offset. Directories travel as a tar stream.
  - Port forwarding (Q5) reuses the same channel.
- **Throughput:** limited by the SSH channel window divided by RTT. [unverified: OpenSSH's default window is about 2 MiB, which gives roughly 20 MB/s at 100 ms RTT.]

## Q3 — gpui-kit 0.11 capabilities

**Editor** (`EditorState` lives in gpui-base, `input/base/state.rs:13889-13900`):
- Rope-based (ropey), with line numbers, folding, indent guides, soft wrap and a built-in search panel (`searchable`, `Search`/`Replace` actions).
- Multi-cursor exists: there are multi-cursor tests and code paths in the input state and undo manager.
- Has diagnostics (`diagnostics_mut`) and LSP provider hooks: completion, hover, definition, code actions and semantic tokens.
- Read-only mode keeps selection and copy.
- The docs say: "aims at simple code editing … handles large text up to about 50K lines". Plan a fallback for larger files.

**Syntax highlighting:**
- The `tree-sitter` feature (JSON included) plus 35 per-language features: astro, bash, c, cmake, cpp, csharp, css, diff, ejs, elixir, erb, go, graphql, html, java, javascript, jsdoc, kotlin, lua, make, markdown, php, proto, python, ruby, rust, scala, sql, svelte, swift, toml, tsx, typescript, yaml, zig. All of them come with `tree-sitter-languages`.
- There is also an alternative `syntect` backend.
- [INFERENCE] Each grammar adds binary size, so pick a set rather than enabling all.

**Diff view (`Diff`)**, documented as "readonly, virtualized patch display":
- Input is `DiffFile::parse` on a unified or git patch.
- `DiffMode::Split` and `DiffMode::Unified`, syntax highlighting, hunk separators, annotations for review comments, conflict rendering, and line click/hover callbacks.

**Tree:** `TreeState`/`TreeItem` on a uniform virtualized list with expand events. Children are built eagerly, so lazy loading means calling `set_items` on expand.

**Drag and drop:**
- *Into the window:* the Windows backend has an `IDropTarget` that produces `FileDropEvent` with `ExternalPaths` (`vendor/gpui-pre-windows/src/window.rs:1154-1290`).
- *Out of the window:* `external_drag_payload` exists in gpui-pre 0.3.14. Only Wayland implements `start_external_drag`; Windows and X11 fall back to `false`. macOS support came in [zed#58161](https://github.com/zed-industries/zed/discussions/63013) but is copy-only.
- The payload is a local `PathBuf`, so a remote file has to be downloaded to a temp folder before it can be dragged out.

## Q4 — Showing what agents changed

**Prior art:**
- **Conductor:** before each agent reply, it captures the working state in a private git ref; checkpoints let you see per-turn changes and revert ([docs](https://www.conductor.build/docs/reference/checkpoints)).
- **T3 Code:** every turn is wrapped in hidden git checkpoints for per-turn diffs and "edit from here" ([deep dive](https://flaviocopes.com/t3-code)). [unverified: the exact capture mechanism.] There are bugs when a thread moves between worktrees ([#30972](https://github.com/pingdotgg/t3code/pull/30972)).
- **Emdash:** Changed/Staged lists that refresh from file and git events, unified/split toggle, and inline editing on the modified side of unstaged diffs ([docs](https://emdash.sh/docs/diff-view)).

**Recommendation:**
- M2 shows "changes since HEAD", i.e. the working tree plus untracked files. The daemon runs git and produces the patch, and the client renders it with `Diff`.
- Per-turn snapshots use ADR-008 refs (`refs/divider/checkpoints/*`). Capture them on OSC 7501/hook transitions to working, using a temporary `GIT_INDEX_FILE`, `add -A`, `write-tree` and `commit-tree`. This never touches the user's index.
- Shell out to git for patches. Use `imara-diff` (Histogram) only for comparing in-memory buffers ([docs](https://docs.rs/imara-diff/latest/imara_diff/)); `similar` is a slower but friendlier alternative.

## Q5 — Port forwarding

**Detection:**
- Linux: parse `/proc/net/tcp{,6}` for LISTEN sockets every 1–2 s. That is cheap. The inode → pid mapping means scanning `/proc/*/fd`, so do it only for new ports.
- Map a pid to a Divider session by its session id (field 6 of `/proc/<pid>/stat`). [INFERENCE] This works if each PTY child is a `setsid` leader; otherwise walk the parent chain.
- macOS and Windows: [`listeners`](https://github.com/GyulyVGC/listeners) 0.6 covers all three OSes with pid and name.
- Ports owned by root or Docker get no pid; show them without attributing them to a session.
- Hybrid like VS Code: a URL seen in a session's output forwards immediately, and polling detects when the process exits.

**Forwarding details:**
- The daemon should dial both `127.0.0.1` and `::1`. [INFERENCE] Node binds `localhost` to `::1`.
- Raw TCP over the stream channel carries WebSockets/HMR. No HTTP rewriting is needed if the client keeps the same port number.
- If the local port is taken, or below 1024, pick the next free port and show the mapping. Host-header checks (Vite `allowedHosts`) and OAuth callbacks can break when the port changes. [unverified]
- Open the browser with `cx.open_url`, which the desktop already uses (`terminal/state.rs:891`).

## Q6 — Host list and attach

**Divider today:** `hosts.rs:140-170` reads only `Host` lines from `~/.ssh/config`. It ignores `Include`, `Match`, `Host=x` and multiple `-F` files.

**Recommendation:** list hosts with a small parser that follows `Include` (globs, relative to `~/.ssh`) and skips patterns. Resolve each host with `ssh -G <alias>` to get the effective HostName, User and ProxyJump. Libraries are fragile here ([veeso](https://blog.veeso.dev/blog/en/one-does-not-simply-write-a-ssh-config-parser-in-rust)).

**Comparable apps:**
- **herdr:** "Local" opens without waiting; each machine reconnects on its own with backoff up to 2 minutes; a lost machine shows dimmed cached state; problems show an `! auth`/`! error` badge with a CLI fix; background connections never prompt ([docs](https://herdr.dev/docs/connecting-machines)).
- **Tern:** a Hosts tab in the palette, an "Add remote host" dialog with setup steps (login → inspect → install → service → route), states connected/connecting/stalled/reconnecting/failed/verify, and import from ssh config ([SDK](https://docs.stencil.so/tern/scripts/remote.html), [review](https://www.bitdoze.com/tern-terminal)).

**Auto-connect policy:** connect automatically only to hosts that were used before or pinned, and never prompt in the background. Attaching to existing sessions already exists via the roster and `reopen` (`workspace.rs:451`).

## Recommended split of M2

| Spec | Scope | Depends on |
|---|---|---|
| **009 Hosts and attach** | `Include`-aware host list plus `ssh -G`, per-host state badges, pinning and auto-connect policy, attach picker; `run --on <host>` | — |
| **010 Daemon file core and streams (protocol v2)** | `fs.list/read/write/watch`, path index with nucleo, grep search, byte-stream channel with Bulk priority, upload/download with progress | ideally a decision on the version/handover risk below |
| **011 Explorer and editor** | lazy Tree, Ctrl+P, search panel, gpui-kit Editor with etag conflicts, drop-in upload, "Download to…", drag-out only where GPUI supports it | 010 |
| **012 Agent changes** | git status/diff RPC, Changes list plus `Diff` split/unified, per-turn checkpoint refs at status transitions | 010 (watch); 011 for "open in editor" |
| **013 Ports** | listener polling plus URL scan, session attribution, auto-forward policy, local port choice, open in browser | 010's stream channel only |

Order: 009 and 010 can run in parallel, then 011, 013 and 012.

## Risks, most serious first

1. **A new version hides running agents.** Every protocol-v2 release starts a new daemon, so agents keep running but drop out of view. That breaks "never lose work" in practice. Fixes: daemon handover (ADR-003), or a client that also attaches to older instances.
2. **One SSH stream is shared.** Transfers, indexing and search results compete with terminals for one SSH channel window. This needs the Bulk priority, per-stream credit and cancellation.
3. **Big repositories.** `node_modules` and millions of entries (the Zed issues above), inotify limits and slow filesystems. Mitigate with a lazy watch scope and ignore-aware walking.
4. **The editor tops out at about 50K lines,** below what ADR-004 assumed. Needs a read-only or plain-text fallback.
5. **Edits racing with agents.** Agents write files while the owner edits them; you need etags, autoreload of clean buffers and a conflict UI.
6. **Port noise and attribution.** Docker/root listeners, IPv6, local port collisions, and the "20+ ports" noise VS Code hit.
7. **Drag-out on Windows.** No GPUI backend; it would need a patch to the vendored `gpui-pre-windows` (`DoDragDrop`).
8. **Native Windows hosts.** Different path and case semantics, and `ReadDirectoryChangesW` buffer overflows. [INFERENCE]

## Questions only the owner can answer

1. How big is your largest repo on the VPS (file count, `node_modules`)? Should ignored files show (dimmed) or be hidden?
2. Is the M2 editor for quick fixes only, with LSP waiting for M4, or should it be your main editor?
3. For diffs in M2, is "changes since HEAD" enough, or do you need per-turn checkpoints right away?
4. Ports: auto-forward everything the agent sessions open, or ask first? Open the browser automatically?
5. At startup, should Divider connect only to pinned/recent hosts, or to all hosts in ssh config (more 2FA prompts)?
6. What file sizes do you upload and download? Do you need to drag files out to Windows Explorer in M2, or is a "Download to…" dialog enough?
7. Must M2 ship daemon handover, or is it acceptable that a new version starts a new daemon and old agents stay hidden until they finish?
8. For `run --on B` from host A: should A's daemon SSH to B itself (needs keys on the VPS), or should it go through the desktop client (works only while you're connected)?

## Files

- `specs/002-daemon-ssh-reattach/contracts/protocol.md` — frame format, priorities, credit and versioning.
- `specs/002…/data-model.md:24-38` — per-instance run directory and `other_daemons`.
- `crates/divider-proto/src/rpc.rs:15-53` — the current methods (session, status, layout); no fs or ports yet.
- `crates/divider-client/src/hosts.rs:114-170` — the host list and its simple ssh config parser.
- `crates/divider-desktop/src/remote.rs:147-207` — one client per host, and `watch_host`.
- `crates/divider-desktop/src/ui/workspace.rs:268-290, 451, 780` — host watching, reopen and the host list.
- gpui-kit sources: `gpui-component-0.11.0/src/{input/editor.rs,diff/mod.rs,tree.rs,Cargo.toml}` and `gpui-base-0.11.0/src/input/base/state.rs:13735-13945`.
- `vendor/gpui-pre-windows/src/window.rs:1154-1290` — drop-in on Windows.
- `gpui-pre-0.3.14/src/elements/div.rs:665` — the drag-out API.