# Feature Specification: Main Editor with Language Servers

**Feature Branch**: `016-editor-lsp`

**Created**: 2026-12-01

**Status**: Draft

**Input**: Integrator brief: "Feature 016 main editor with LSP. Decision round 9 #2: the main editor
already in M2, WITH LSP; language servers run by the daemon on the host. Research: docs/research-m2.md
Q3 (gpui-kit 0.11 EditorState: ropey, multi-cursor, search/replace, folding, diagnostics + LSP
provider hooks for completion/hover/definition/code actions/semantic tokens; tree-sitter languages —
pick a set; ~50K-line limit → large-file fallback). Scope: editable file card upgrading 015's
read-only card (tabs, dirty state, save via 015 fs.write with etag; conflict UI when an agent changed
the file: reload/compare/overwrite; autoreload clean buffers on fs.changed), daemon LSP manager
(server discovery per language on PATH, per project root, lifecycle/idle shutdown, LSP JSON-RPC over
a 009 byte stream kind, path mapping, file sync via didOpen/didChange from the client, diagnostics,
completion, hover, go to definition/references, rename, format on save optional, code actions),
problems list, behaviour across handover (restart servers, reopen docs), keymap (VS Code-like
defaults), large files, binary. Codes 100–109, ADR-029."

## Context

The owner wants to close VS Code for agent work (PRODUCT.md). Spec 015 gives a host file explorer,
quick open, search and a read-only file card; round 9 #2 decided that the main editor ships already
in M2 and that language servers run on the host, started by the daemon (ADR-001: the server owns the
workspace; the code and its toolchains live there, not on the PC). The editor's defining risk is that
agents write the same files the owner edits: a save must never silently overwrite an agent's change,
and a file the owner is only reading must follow the agent's edits by itself. Research
(docs/research-m2.md Q3) found that the toolkit's editor brings multi-cursor editing, search and
replace, folding, diagnostics and hooks for completion, hover, definition and code actions, but is
designed for files up to about 50,000 lines, so larger files need another view.

## Clarifications

### Session 2026-12-01

Owner reachable only through the integrator: answers come from docs/decisions.md (round 9 #2, round 1
#6, round 11 order), docs/research-m2.md Q3, spec 015 and conservative defaults. Details: research.md
"Decisions".

- Q: How do several open files appear, given that spec 008 forbids a tab strip inside a card? → A: The file card becomes an editor card holding a group of file tabs (the one exception to 008's rule, as in every code editor); "Open to the side" creates a second editor card. A file is open at most once per window: opening it again focuses its tab.
- Q: Does a single click open a permanent tab? → A: No, it opens a preview tab (as in VS Code; it continues 015's "reused card"): the next preview open replaces it; editing it, double-clicking it or its tab makes it permanent.
- Q: What happens when an agent changes a file the owner has open? → A: Unchanged buffer: it reloads by itself and says so. Buffer with unsaved changes: a bar appears at once (not only at save) offering Compare, Reload from disk (discards the owner's changes after confirmation; undo brings them back) and Overwrite on disk; saving an outdated buffer is refused by the host and shows the same bar.
- Q: Which language servers, and does the owner have to configure them? → A: No configuration: the host's daemon looks for well-known servers (rust-analyzer, typescript-language-server, pyright/basedpyright/pylsp, gopls, clangd, JSON/YAML/TOML/CSS/HTML/Bash/Markdown servers) on the owner's login PATH on that host. A missing server is named with the commands tried; the editor still works without it. An optional `[lsp]` section of the host's existing settings file overrides commands, adds servers, disables them or passes server settings.
- Q: One server per file, per window or per project? → A: Per server and project root on each host, shared by all of the owner's windows and clients on that host; it keeps running while any editor uses it and stops after 10 idle minutes, so a dropped connection does not lose its warm index.
- Q: What is the project root of a file? → A: The outermost folder, between the file and its repository root, that contains one of the server's marker files (e.g. `Cargo.toml`, `package.json`, `go.mod`, `pyproject.toml`); else the repository root; else the file's folder. Never the home folder or a filesystem root. A file reached by "Go to definition" outside that root (a library) stays with the server that pointed to it.
- Q: Format on save? → A: Off by default; one setting turns it on. A format that does not finish within 2 seconds is skipped and the file is saved as is, with a note.
- Q: Where are problems listed? → A: In the explorer card as a third view, "Problems" (Ctrl+Shift+M), beside Files and Search, grouped by file; "Find all references" uses the Search view's result list.
- Q: What does a rename do to files that are not open? → A: As VS Code's default: edits in open files stay in their buffers (and are saved if the buffer had no other unsaved changes); files that are not open are changed and saved on the host with conflict protection; a file an agent changed meanwhile is skipped and named in the summary.
- Q: Which keys? → A: VS Code defaults where they do not take keys that spec 008/015 already gave to the workspace or to terminals (Ctrl+S, Ctrl+W, Ctrl+Tab, Ctrl+F/H, Ctrl+G, Ctrl+D, Ctrl+/, Ctrl+Space, Ctrl+., F12, Shift+F12, F2, Shift+Alt+F, F8, Ctrl+Shift+M, Ctrl+K S, Ctrl+K Ctrl+I, Alt+Z). Ctrl+Shift+P stays quick open (015), Ctrl+Shift+K stays the palette (008), Alt+arrows keep moving pane focus (008).
- Q: Files over the editor's limits, binary files, files that are not UTF-8? → A: Text over 50,000 lines, 4 MiB or with a line over 20,000 characters opens in a read-only large-file view (up to 64 MiB; with find, go to line, copy and "Open in terminal editor"); "Edit anyway" is offered when the file is at most 4 MiB. Binary files keep 015's summary with "Download to…". Text that is not valid UTF-8 opens read-only with replacement characters.
- Q: What happens to language servers when the host's Divider is updated (spec 009 handover)? → A: Servers are stopped cleanly just before the switch and started again on demand; the desktop reconnects, re-opens its documents (including unsaved changes) and diagnostics return when the servers are ready. Unsaved buffers are never touched by a handover or a disconnect.
- Q: Terminal UI and CLI? → A: The TUI keeps opening files in the host's `$EDITOR` (015). The CLI gets `divider lsp ls` and `divider lsp stop` to see and stop running servers (memory, a hung server).
- Q: Are open tabs restored after restarting the app, and are unsaved changes kept if the app crashes? → A: Not in this feature: closing a tab, a card, a window or the app with unsaved changes always asks first; tab restore and crash recovery of unsaved text are recorded as not done.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Edit and save a file on a host (Priority: P1)

The owner opens a file from the explorer or quick open; it opens in an editor card as a tab with
syntax highlighting, line numbers, folding, multi-cursor editing and find/replace. Edited tabs show
that they are modified; Ctrl+S saves to the host, keeping the file's line endings and permissions.
Several files open as tabs; closing a modified tab, card or the app asks whether to save.

**Why this priority**: Round 9 #2 — the owner's main editor; without editing nothing else matters.

**Independent Test**: On a VPS host, open three files, edit two, close one (dialog), save the other,
check on the host that content, CRLF line endings, a UTF-8 BOM and the executable bit survived;
undo back to the saved text clears the modified mark.

**Acceptance Scenarios**:

1. **Given** a text file on a host within the editor's limits, **When** the owner opens it, **Then** it appears as a tab in an editor card with highlighting for its language (plain text for languages without a grammar), line numbers, folding and find/replace.
2. **Given** an open tab, **When** the owner types, **Then** the tab and the card's tab in the title bar show a "modified" mark (shape, with an accessible name), and undoing back to the saved text removes it.
3. **Given** a modified tab, **When** the owner presses Ctrl+S, **Then** the file on the host holds exactly the buffer's text with the file's original line ending style and byte-order mark, its permissions are unchanged, and the mark disappears.
4. **Given** a single click in the explorer or quick open, **When** a file opens, **Then** it opens as a preview tab that the next preview open replaces, until the owner edits it or double-clicks it.
5. **Given** modified tabs, **When** the owner closes the tab, the card, the window or the app, **Then** a dialog names the files and offers Save, Don't save and Cancel; nothing is discarded without that choice.
6. **Given** the host disconnects, **When** the owner keeps editing, **Then** buffers stay intact; saving says the host is not connected and keeps the changes; after reconnecting saving works.
7. **Given** a file already open in the window, **When** it is opened again (any way), **Then** its existing tab is focused.

---

### User Story 2 - An agent changes a file the owner has open (Priority: P1)

While the owner reads or edits a file, an agent rewrites it. If the owner had not changed the tab, it
reloads by itself, keeps the cursor and scroll position, and says it reloaded. If the owner has
unsaved changes, a bar says the file changed on disk and offers Compare (side by side, disk versus
mine), Reload from disk and Overwrite on disk. A save of an outdated buffer is refused instead of
overwriting the agent's work.

**Why this priority**: Agents and the owner edit the same files all day (research-m2 risk 5); losing
either side's work breaks "never lose work".

**Independent Test**: Open a file; let a script rewrite it (also with the same size in the same
second): the clean tab reloads. Edit the tab, rewrite the file again: the bar appears; Compare shows
both versions; Overwrite writes mine; repeat and choose Reload, then undo; delete the file on the
host while a tab is open.

**Acceptance Scenarios**:

1. **Given** an unmodified tab, **When** the file changes on the host, **Then** the tab shows the new content within 1 second, keeps the cursor line and scroll position, and the card says "Reloaded".
2. **Given** a modified tab, **When** the file changes on the host, **Then** within 1 second a bar offers Compare, Reload from disk and Overwrite on disk, and the buffer is untouched.
3. **Given** the bar, **When** the owner chooses Compare, **Then** a read-only side-by-side comparison of the disk version and the buffer opens, offering the same choices.
4. **Given** the bar, **When** the owner chooses Reload from disk and confirms, **Then** the buffer shows the disk version, and Undo restores the owner's previous text.
5. **Given** the bar, **When** the owner chooses Overwrite on disk, **Then** the buffer is saved over exactly the version that was compared; if the file changed again meanwhile, the bar returns for the newer version instead.
6. **Given** a modified tab whose file changed on the host, **When** the owner saves, **Then** the save is refused by the host and the bar appears — even when the change kept the size and modification second.
7. **Given** an open tab, **When** the file is deleted on the host, **Then** the tab says "Deleted on disk" and keeps its content; saving creates the file again only after the owner confirms.

---

### User Story 3 - Language intelligence from the host (Priority: P1)

In a Rust, TypeScript, Python or Go project on a host, the owner sees errors and warnings underlined
as they type, completions as they type or on Ctrl+Space, documentation on hover (also by keyboard),
jumps to definitions (also into other files and libraries), lists all references, renames a symbol
across the project, applies quick fixes, and formats the file — all computed by language servers
running on the host with the host's toolchain, without installing anything on the PC.

**Why this priority**: Round 9 #2 explicitly includes LSP; round 1 #6 asked for "tree + preview +
diff + edit + LSP".

**Independent Test**: On a VPS with rust-analyzer on the login PATH, open a file of a Cargo project:
introduce a type error (underline within seconds of the server being ready), complete a method,
hover a function, F12 into a dependency's source, Shift+F12, F2 rename used in three files (one of
them not open), Ctrl+. on an unused import, Shift+Alt+F.

**Acceptance Scenarios**:

1. **Given** a file whose language has a server installed on the host, **When** the owner opens it, **Then** a server for its project root starts (or is reused) and the card shows the server's name and progress ("Indexing 45 %") until it is ready.
2. **Given** a ready server, **When** the owner types code with an error, **Then** the error is underlined in the editor and listed in Problems within 2 seconds of the server publishing it, with severity stated in text (hover, list), not by colour alone.
3. **Given** a ready server, **When** the owner types a trigger character or presses Ctrl+Space, **Then** completions appear; accepting one inserts its text and any import it brings.
4. **Given** the cursor or the mouse on a symbol, **When** the owner hovers or presses Ctrl+K Ctrl+I, **Then** its documentation is shown; diagnostics at that position are included.
5. **Given** a symbol, **When** the owner presses F12 or Ctrl+clicks it, **Then** its definition opens at the right line — in the same tab, another file or a library file outside the project; several definitions offer a choice; none says so.
6. **Given** a symbol, **When** the owner presses Shift+F12, **Then** all references are listed grouped by file with their line text, and picking one opens it.
7. **Given** a symbol, **When** the owner presses F2, types a new name and confirms, **Then** every occurrence is renamed: open files in their buffers (saved when they had no other unsaved changes), files not open changed and saved on the host; files changed by someone meanwhile are skipped and named.
8. **Given** a diagnostic or a cursor position with fixes, **When** the owner presses Ctrl+., **Then** the available fixes are listed and the chosen one is applied (also fixes that change other files).
9. **Given** a server that can format, **When** the owner presses Shift+Alt+F (or saves with format on save enabled), **Then** the document is formatted as one undoable step; a format that takes over 2 seconds at save is skipped and the file is saved unformatted with a note.
10. **Given** a language whose server is not installed on the host, **When** the owner opens a file, **Then** the editor works without language features and the card says which commands were looked for.

---

### User Story 4 - See every problem in the project (Priority: P2)

The owner opens Problems (Ctrl+Shift+M) and sees the errors and warnings that the host's language
servers report for the project — including files that are not open — grouped by file, with counts,
and jumps to each; F8 moves through the problems of the current file.

**Why this priority**: Agents leave broken builds; seeing them at a glance helps review, but the
inline underlines of US3 come first.

**Independent Test**: In a Cargo project with errors in two files (one not open), open Problems:
both files listed with counts, filters by severity, click opens at the position, fixing the error
removes it from the list.

**Acceptance Scenarios**:

1. **Given** running servers for the explorer's host, **When** Problems is shown, **Then** it lists their errors, warnings and information messages grouped by file (file name, folder, counts), each with message, source, code and position, and the view's label shows the total.
2. **Given** a problem row, **When** the owner activates it, **Then** the file opens with the problem's range selected.
3. **Given** a problem fixed in the code or by an agent, **When** the server reports again, **Then** the row disappears.
4. **Given** a file with problems, **When** the owner presses F8 / Shift+F8, **Then** the cursor moves to the next / previous problem and its message is shown.
5. **Given** the desktop reconnects to a host whose servers kept running, **When** Problems is shown, **Then** the problems already known on the host appear at once without waiting for a new analysis.

---

### User Story 5 - Language servers are managed by the host (Priority: P2)

The owner never starts, stops or configures language servers by hand: they start when needed, stay
warm across reconnects, restart after a crash, stop when unused, are restarted cleanly by a Divider
update, and can be listed or stopped from the CLI or the editor.

**Why this priority**: Makes US3 reliable over days of unattended use; most of it is invisible.

**Independent Test**: Open a Rust file (server starts), disconnect the network for 30 s and reconnect
(no re-indexing), kill the server process (it restarts, documents re-opened), close all files and
wait 10 minutes (it stops), `divider lsp ls --host vps` before and after; run a handover with a
modified buffer open (server restarted, buffer intact, diagnostics back).

**Acceptance Scenarios**:

1. **Given** two windows or clients editing files of the same project on a host, **When** both use the same language, **Then** one server serves both.
2. **Given** a connection drop shorter than the idle time, **When** the desktop reconnects, **Then** the same server process is reused and the documents are re-opened with their current (also unsaved) text.
3. **Given** a server that exits unexpectedly, **When** it happens, **Then** it is restarted (at most 3 times in 5 minutes) and the open documents are re-sent; after that it is shown as failed with "Restart" and its log.
4. **Given** no editor using a server, **When** 10 minutes pass, **Then** the server is shut down.
5. **Given** a Divider update with handover on the host, **When** it happens, **Then** servers are stopped cleanly before the switch, no server process is left behind, and after reconnecting servers start again and documents are re-opened; unsaved buffers are unchanged.
6. **Given** `divider lsp ls`, **When** run (JSON when piped), **Then** every running server is listed with its name, project root, state, process id, clients and documents; `divider lsp stop` stops one or all.
7. **Given** a server or language disabled or overridden in the host's settings, **When** a file of that language is opened, **Then** the setting is honoured.

---

### User Story 6 - Large, binary and non-UTF-8 files (Priority: P2)

Opening a 200 MB log, a minified bundle, a 300,000-line generated file, an image or a Latin-1 file
never freezes the window: each opens in a view that fits it, with a way to get the content.

**Why this priority**: Agents produce logs and generated files; the editor's 50K-line design limit
(research-m2 risk 4) must not hang the app.

**Independent Test**: Open a 300,000-line text file, a 3 MB single-line JSON, a 40 MB log, a 200 MB
file, a PNG and a Latin-1 file; scroll, find and go to line in the large view; "Open in terminal
editor".

**Acceptance Scenarios**:

1. **Given** a text file with more than 50,000 lines, more than 4 MiB, or a line longer than 20,000 characters (and at most 64 MiB), **When** opened, **Then** a read-only large-file view shows it with line numbers, smooth scrolling, find, go to line and copy, and says why it is read-only.
2. **Given** the large-file view of a file of at most 4 MiB, **When** the owner chooses "Edit anyway", **Then** it opens in the editor.
3. **Given** a file over 64 MiB or binary, **When** opened, **Then** a summary with kind, size and "Download to…" is shown (spec 015), never its bytes.
4. **Given** a text file that is not valid UTF-8, **When** opened, **Then** it is shown read-only with replacement characters and says so; it cannot be saved from the editor.
5. **Given** a large-file view, **When** the owner chooses "Open in terminal editor", **Then** a new terminal tab on the host opens the file in the host's `$EDITOR` (spec 015 rule).

---

### User Story 7 - Familiar keys (Priority: P2)

The owner, used to VS Code, edits with the keys they know; keys that Divider already uses for the
workspace or terminals keep working, and every editor action is reachable by keyboard.

**Why this priority**: Familiar where it counts (PRODUCT principle 5); keyboard-complete
(accessibility).

**Independent Test**: In an editor tab, use each key of the editor key table (contracts/desktop.md);
in a terminal pane, Ctrl+W, Ctrl+D and Ctrl+/ still reach the program.

**Acceptance Scenarios**:

1. **Given** focus in an editor, **When** the owner uses a key of the editor table, **Then** its action happens.
2. **Given** focus in a terminal, **When** the owner presses keys the editor uses (Ctrl+W, Ctrl+D, Ctrl+/, Ctrl+G, F2, F8, F12), **Then** they reach the terminal program unchanged.
3. **Given** the workspace keys of specs 008/015 (palette, quick open, search, explorer, pane focus, split, close card), **When** pressed in an editor, **Then** they do what they do elsewhere, except on macOS where, inside an editor, Cmd+D adds the next occurrence and Cmd+Alt+Up/Down add cursors (as in VS Code); pane splitting and focus moves stay in the palette and in terminal focus.

### Edge Cases

- The same file open in two windows on the same or different PCs: each window has its own buffer; saving in one makes the other reload (clean) or show the bar (modified); the host's language server follows the window that edited last.
- A file renamed or moved on the host while open: the tab says "Deleted on disk" (the old path is gone); the owner can save it under the old path or close it.
- A file without write permission: saving fails with "permission denied", the buffer stays modified.
- A save while the previous save is still running: the second waits for the first.
- A file whose content changes to binary or over the limits while open: the bar says the new version cannot be shown in the editor and offers Reopen and Overwrite on disk.
- Mixed line endings: the file opens with the dominant style, the card notes "Mixed line endings", saving writes the dominant style.
- A language server that never becomes ready (60 s): its start counts as failed; the editor keeps working without it.
- A server that floods diagnostics (more than 500 in a file or 20,000 per server): the excess is not kept and the list says the problems were truncated.
- More than 8 servers needed on one host: the least recently used idle server is stopped; if none is idle, the new one is refused with a message and the editor works without it.
- A server that sends requests Divider does not support, or messages over 16 MiB: answered with an error / dropped and logged, never crashing the daemon.
- Go to definition into a file over the editor's limits or binary: it opens in the matching view without language features.
- A folder that is a symbolic link to the project: locations reported through the real path open under the path the owner used.
- The host runs a Divider without language features (older): the editor works, the card says "Language features need a newer Divider on <host>".
- Native Windows host: drive-letter paths, CRLF files, servers installed as `.cmd` shims (npm) work; a server's child processes stop with it.
- A language server crashes repeatedly: after 3 restarts in 5 minutes it stays failed (with its log) until the owner chooses Restart.
- The owner's login shell prints text or takes long when started: the host falls back to the daemon's own PATH plus common tool folders after 10 seconds.

## Requirements *(mandatory)*

### Functional Requirements

**Editor and files**

- **FR-001**: Opening a file (explorer, quick open, search result, problem, reference, definition, compare) MUST show it in an editor card as a tab; the file card of spec 015 becomes the editor card; a file MUST be open at most once per window (re-opening focuses its tab).
- **FR-002**: An editor card MUST hold a group of tabs (preview tab replaced by the next preview open; made permanent by editing or double-click), with keyboard switching and closing; "Open to the side" MUST create a new editor card to the right; the title-bar tab of an editor card MUST show its active file and modified state.
- **FR-003**: UTF-8 text files of at most 4 MiB, 50,000 lines and 20,000 characters per line MUST open editable with syntax highlighting for the supported language set (plain text otherwise), line numbers, code folding, multi-cursor editing, find and replace, auto-indent and the file's detected indentation (tabs or 2/4/8 spaces; default 4 spaces).
- **FR-004**: The editor MUST track modified state per tab against the last saved or loaded text (undo back to it clears it) and show it by shape with an accessible name.
- **FR-005**: Saving MUST write the buffer through spec 015's conditional save naming the version the buffer is based on, restoring the file's original line ending style (LF or CRLF; mixed → dominant) and UTF-8 byte-order mark, so that permissions and an agent's concurrent change are protected; saves of one file MUST be serialised; Save All MUST save every modified tab of the window.
- **FR-006**: Closing a modified tab, an editor card, a window or the app MUST ask (Save / Don't save / Cancel, listing the files); a disconnect, reconnect or daemon handover MUST never modify or discard a buffer.

**Changes on disk**

- **FR-007**: Every open file MUST be watched (spec 015); on a change, rescan or reconnect the editor MUST re-read it and: equal content → only refresh the version; unmodified buffer → reload within 1 second keeping cursor line and scroll, and say "Reloaded"; modified buffer → keep it and show the conflict bar; file gone → "Deleted on disk", content kept.
- **FR-008**: The conflict bar MUST offer Compare (read-only side-by-side diff of disk version and buffer), Reload from disk (after confirmation, as one undoable change) and Overwrite on disk (a save conditioned on the disk version that was shown; a newer change brings the bar back); a save refused as a conflict MUST show the bar; saving a file deleted on disk MUST ask before recreating it.

**Language features**

- **FR-009**: For each open editable document whose language has a server available on its host, the desktop MUST keep the host's server for that document's project root informed of open, changes, save and close, re-sending the full text whenever the server or the connection restarts.
- **FR-010**: The editor MUST show the server's diagnostics as underlines with the message and severity on hover; completions (on trigger characters, identifier typing and Ctrl+Space, plain-text insertion with additional edits such as imports); hover documentation (mouse and keyboard); go to definition (same file, other files, files outside the project; choice when several); find all references with line text; rename across files (FR-011); code actions including those that run a server command and edit other files; document formatting on demand and, when enabled (default off), on save with a 2-second limit.
- **FR-011**: Edits to several files (rename, code actions) MUST be applied to open buffers (each file one undoable step, saved when it had no other unsaved changes) and to files that are not open by reading, editing and conditionally saving them on the host; a file changed meanwhile MUST be skipped and reported; a result computed for a buffer that changed while waiting MUST be discarded with a message.
- **FR-012**: The editor card MUST show the language server's name and state (starting, indexing with progress, ready, restarting, failed, none found with the commands tried, disabled, host too old) and offer Restart language server and Open server log.
- **FR-013**: Language features MUST be available only when both the client and the host's daemon support them; with an older daemon the editor MUST work without them and say why; older clients MUST keep working with the new daemon.

**Problems**

- **FR-014**: The explorer card MUST offer a Problems view (Ctrl+Shift+M) listing, for the explorer's host, the errors, warnings and information messages that its running language servers reported — also for files that are not open — grouped by file with counts, severity filters, message, source, code and position, opening the file at the range on activation; F8 / Shift+F8 MUST move through the current file's problems.
- **FR-015**: The host MUST keep the latest diagnostics per file of each running server (at most 500 per file and 20,000 per server, truncation stated) and give them to a client that attaches, so problems appear without waiting for a new analysis.

**Language servers on the host**

- **FR-016**: The daemon MUST determine a file's language from its name, the server for it (host settings first, then the built-in list, first command found on the owner's login PATH on that host) and its project root (the root rule in Clarifications; a loose file in the home folder has none), without starting anything, and report "none found" with the commands tried.
- **FR-017**: The daemon MUST run at most one server process per server and project root, shared by all clients of the host, started on first use, initialised by the daemon on behalf of every client, kept while any client uses it, shut down after 10 idle minutes (configurable), restarted after unexpected exits (at most 3 times in 5 minutes, then failed), limited to 8 running servers per host (least recently used idle server stopped first), and every server's child processes MUST stop with it.
- **FR-018**: The daemon MUST carry each client's language-server traffic over a spec 009 byte stream above file-transfer priority, keep each client's requests and responses apart, answer server requests that need no user (configuration, capability registration, progress creation, workspace folders) itself, forward server edits requested by a client's command to that client, forward progress and messages to all clients of the server, and refuse methods outside the supported set.
- **FR-019**: The daemon MUST map every file location exchanged with a server to the host path form the clients use (including paths reached through symbolic links and Windows drive-letter spellings), so a location always matches the open tab of that file.
- **FR-020**: When two clients have the same document open, the server MUST follow the client that edited it last, and the other client MUST re-send its full text at its next edit.
- **FR-021**: The host's existing settings file MUST accept an optional `[lsp]` section: on/off for the host, idle minutes, server limit, and per server: command, languages, root markers, on/off, initialisation options and settings returned to the server's configuration requests.
- **FR-022**: Language servers MUST start in the project root with the owner's login environment on that host (resolved once by starting the login shell, 10-second limit, with a fallback), MUST NOT receive vault secrets or Divider session variables, and their output on the error stream MUST go to a per-server log on the host (at most 2 MiB kept).
- **FR-023**: The CLI MUST offer `divider lsp ls` and `divider lsp stop [ID|--all]` with `--host` (spec 004 rules: JSON when piped, existing exit codes).

**Large, binary and non-UTF-8 files**

- **FR-024**: Text files over the editable limits and at most 64 MiB MUST open in a read-only large-file view (line numbers, scrolling, find with match count, go to line, copy of selected lines, the reason it is read-only, "Open in terminal editor", and "Edit anyway" when at most 4 MiB); it MUST reload on change when at most 16 MiB, otherwise offer Reload.
- **FR-025**: Binary files and files over 64 MiB MUST show spec 015's summary with "Download to…"; text that is not valid UTF-8 MUST open read-only with replacement characters and a note, without language features.

**Keys**

- **FR-026**: The editor MUST provide the VS Code-like key table of contracts/desktop.md in editor focus only, never changing what terminal panes receive, and keep the global keys of specs 008/015 (documented macOS exceptions: Cmd+D and Cmd+Alt+Up/Down inside an editor); every editor action MUST be reachable by keyboard and listed in the palette.

**Robustness and platforms**

- **FR-027**: Across a daemon handover (spec 009) the daemon MUST stop every language server cleanly before switching (no process left behind) and add nothing to the handover state; clients MUST re-open their language streams and documents after reconnecting; servers on hosts without handover follow the client's newest daemon (no relay of language features through other daemons or host links).
- **FR-028**: Native Windows hosts MUST be supported in one place per concern: server commands installed as `.cmd`/`.bat` shims, PATH from the user's and system environment, child processes ended with the server, drive-letter paths and file URIs.
- **FR-029**: Logs MUST record server lifecycle, method names, sizes and durations, never document text, completions or diagnostics messages (the server's own error stream goes only to its log).

### Key Entities

- **Document**: one file open in a window: host, path, buffer, the version it is based on, line ending and byte-order-mark style, modified flag, disk state (in sync, changed on disk, deleted), read-only reason, language.
- **Editor card**: a dock card with an ordered group of tabs, the active tab and at most one preview tab.
- **Language server**: on a host, one running process per server name and project root, with its state, capabilities, clients, open documents and latest diagnostics.
- **Language stream**: one client's channel to one language server; carries that client's documents and requests.
- **Problem**: one diagnostic of a server for a file: range, severity, message, source, code.
- **Server settings**: the host's optional overrides for servers and languages.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Typing in a 50,000-line file keeps the frame work within the 120 Hz budget (8.3 ms) on the owner's PC; opening a 10,000-line file from a host 100 ms away shows it within 500 ms.
- **SC-002**: A change made on the host to an open file reaches the tab (reload or conflict bar) within 1 second in 95 % of trials.
- **SC-003**: In 100 automated interleavings of owner edits, saves and agent writes (including same-size, same-second rewrites and deletions), no save ever overwrites an unseen change and no buffer text is ever lost.
- **SC-004**: With a ready server on a host 100 ms away, completions appear within 300 ms plus the server's own time, also while a 1 GiB transfer runs on the same connection (at most 2× the time without it).
- **SC-005**: After a connection drop under 10 minutes, the same server process serves the reconnected editor (no re-indexing) in 100 % of trials; after a handover no language server process of the old daemon remains in 100 % of trials and diagnostics return once the new server is ready.
- **SC-006**: Opening a 64 MiB or 1,000,000-line text file never blocks the window for more than 100 ms at a time, and scrolling it stays within the frame budget.
- **SC-007**: A rename across 20 files (half of them not open) completes and every file holds the new name, in each of 10 tries, with skipped files named when an agent changed them meanwhile.
- **SC-008**: The owner, used to VS Code, performs open, edit, save, find/replace, go to definition, rename, quick fix and format with the default keys without consulting help (owner check on Windows).
- **SC-009**: The daemon's own memory (excluding server processes) grows by less than 20 MB with 4 servers and 100 open documents, and language servers stop within 10 minutes of the last editor closing.

## Assumptions

- Spec 009 (merged) provides streams, capabilities and handover. Spec 015 (planned, branch
  `015-remote-files`) provides `files`: `fs.stat`, `fs.watch`/`fs.changed`, `fs.read` with version
  tags (content hash ≤ 16 MiB), conditional `fs.write` with `CONFLICT` carrying the current tag,
  quick open, search panel, explorer card and the read-only file card that this feature replaces.
- The owner's language servers are installed on the hosts (Divider does not install them); their
  commands are on the login PATH or named in the host's settings.
- The daemon runs as the owner's user with full access (round 1 #14); language servers execute
  project code (build scripts, macros) exactly as when the owner runs them in a terminal, and start
  only when the owner opens a file in the editor.
- One window per host connection is the common case; several windows or PCs at once are supported
  but not optimised (edge case above).
- Tab restore across app restarts, crash recovery of unsaved text, keymap customisation (ADR-007 M5),
  signature help, inlay hints, outlines, workspace symbol search, debugging and merge editing are
  outside this feature.
