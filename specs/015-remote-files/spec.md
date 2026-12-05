# Feature Specification: Remote Files

**Feature Branch**: `015-remote-files`

**Created**: 2026-12-01

**Status**: Draft

**Input**: Integrator brief: "Feature 015 remote files: daemon file API (lazy one-directory
listing with a gitignore-aware `ignored` flag — ignored entries shown dimmed, loaded on expand,
excluded from quick open; read/write with version tags and conflict detection, atomic replace
preserving permissions; binary/large detection; change watching scoped to expanded folders and
open files with overflow → rescan; a path index on the daemon for Ctrl+P; streamed, cancellable
content search; create/rename/delete/move), transfers over spec 009 byte streams (upload with
checksum, temporary file, rename and resume; directories as archives; download with progress),
desktop explorer (lazy tree), Ctrl+P quick open, search panel, drag-in upload, 'Download to…',
and drag-out to Windows Explorer in M2 (the remote file is downloaded to a temporary folder
first); TUI minimal, decided conservatively; optional `divider files ls/get/put`; native Windows
hosts (path and case rules, their change notifications). Error codes 70–79, ADR-026."

## Context

The owner wants to close VS Code Remote-SSH for agent work (PRODUCT.md). After terminals and agent
status, the daily need is files: see what an agent produced, jump to a file by name, search the
project, and move files between the PC and the host. Round 9 decided: ignored files visible but
dimmed and loaded on expand, kept out of quick open (#1); upload by dropping onto the window,
"Download to…", and dragging files out of the window into Windows Explorer already in M2 (#6).
Research (docs/research-m2.md Q1–Q3) showed that copying a whole project tree to the client
freezes large repositories (Zed issue with 5.8 M entries), so the host's daemon owns listing,
indexing and searching and sends only what is shown. The main editor with language servers is
spec 016; this feature provides what the editor builds on (reading, saving without losing an
agent's concurrent change, change notifications) and a read-only file view.

## Clarifications

### Session 2026-12-01

Owner reachable only through the integrator: answers come from docs/decisions.md (round 9 #1, #6;
round 11 order), docs/research-m2.md and conservative defaults. Details: research.md "Decisions".

- Q: What does opening a file do before the editor (spec 016) exists? → A: A read-only file card in the dock with line numbers and find-in-file; one card is reused for successive opens ("Open to the side" makes another). Spec 016 turns it into the editor.
- Q: Which folder does the explorer show? → A: The project of the focused session (its repository root, else its working directory, else the host's home), following focus; "Open folder…" pins another folder on that host until the owner chooses to follow again.
- Q: Which keys open quick open and search, given that plain Ctrl+letter belongs to the terminal (spec 008)? → A: Ctrl+P when focus is outside a terminal; Ctrl+Shift+P everywhere (Cmd+P on macOS); Ctrl+Shift+F search, Ctrl+Shift+E explorer. Palette commands for each.
- Q: Delete to a trash or permanently? → A: Permanently, after a confirmation naming the item and, for folders, stating that everything inside goes too (servers have no desktop trash; VS Code Remote behaves the same). The daemon refuses to delete the home folder or a filesystem root.
- Q: Upload size limit? → A: None besides free space: the host refuses an upload that would leave less than 64 MiB free. Interrupted uploads and downloads resume.
- Q: Folder conflicts on upload or download? → A: Files: Replace, Keep both, Skip. Folders: Keep both or Skip — a folder is never replaced or merged by a transfer.
- Q: How does drag-out work when the file is remote? → A: The download into a temporary folder on the PC starts as soon as the drag starts; Windows Explorer receives those local files. If the download is not finished at the drop, Explorer waits for it (with its own progress) where it supports delayed extraction; otherwise the drop is refused with a message pointing to "Download to…". Drag-out is limited to 256 MiB per drag.
- Q: How much in the TUI? → A: A find-file picker (prefix key then `f`) that opens the chosen file in the host's `$EDITOR` in a new tab. No tree, no transfers in the TUI.
- Q: CLI commands? → A: `divider files ls`, `divider files get`, `divider files put` (they are also the surface the dev VPS can test end to end). Not part of the agent manual: agents use the filesystem directly.
- Q: Do file operations follow the relay to sessions of an older daemon or to helpers on other hosts? → A: No: files belong to a host, not to a daemon or session; each client talks to the daemon of the host it shows.
- Q: Explorer multi-select? → A: Not in this feature: operations act on one item; several items arrive only by dropping files from the PC.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Browse what agents produced (Priority: P1)

The owner selects an agent's session. Beside the terminals, an explorer shows that session's
project on its host as a tree. Folders open instantly, one level at a time, even in repositories
with huge dependency folders; files and folders that the project ignores (build output,
dependencies) are shown dimmed and load only when opened. When an agent creates, changes or
deletes files in an open folder, the tree updates by itself. Opening a file shows it read-only
with line numbers; if an agent changes it, the view reloads; binary and very large files show a
summary with "Download to…" instead of their content.

**Why this priority**: Seeing the agents' work without a second tool is the first reason to
replace VS Code Remote-SSH.

**Independent Test**: On a host with a repository containing a 200,000-file ignored dependency
folder, open the explorer, expand folders (ignored ones dimmed), let a script create and delete
files in an expanded folder and modify an open file, and check the tree and view follow within a
second; open a binary and a 50 MB text file.

**Acceptance Scenarios**:

1. **Given** a focused session whose working directory is inside a repository on a host, **When** the explorer is shown, **Then** it lists the repository root's entries, folders first, with ignored entries dimmed and marked as ignored for assistive technology.
2. **Given** an ignored folder with 200,000 files, **When** the owner expands its parent, **Then** the parent opens as fast as any small folder and the ignored folder's contents are read only when it is expanded.
3. **Given** an expanded folder, **When** a program on the host creates, renames or deletes entries in it, **Then** the tree shows the change within 1 second without the owner doing anything.
4. **Given** a text file opened read-only, **When** a program on the host rewrites it, **Then** the view shows the new content within 1 second and says it reloaded; **When** the file is deleted, **Then** the view says so and keeps the last content.
5. **Given** a binary file, or a text file over the preview limit, **When** the owner opens it, **Then** a summary (kind, size) with "Download to…" is shown instead of content.
6. **Given** the focused session changes to one in another project or host, **When** the explorer follows, **Then** it shows that project; **Given** the owner opened another folder, **Then** the explorer stays on it until the owner chooses to follow the focused session again.
7. **Given** a folder whose change notifications are lost (the host's notification queue overflowed), **When** that happens, **Then** every folder and file the owner has open is re-read so the view is correct again.

---

### User Story 2 - Jump to any file by name (Priority: P1)

The owner presses the quick-open key, types part of a file name or path, and picks from fuzzy
matches ranked as they type; Enter opens the file (with `:line`, at that line). Ignored files are
not offered. Results appear immediately on repositories of normal size and within a couple of
seconds the first time on a very large one.

**Why this priority**: Quick open is the most used navigation in the editor the owner is leaving.

**Independent Test**: In a 100,000-file repository on a host 100 ms away, open quick open, type
fragments, verify ranking and highlighting, that ignored files never appear, that a file created
by an agent a moment ago is found, and `name:42` opens at line 42.

**Acceptance Scenarios**:

1. **Given** the explorer's folder on a host, **When** the owner opens quick open and types, **Then** matching files of that folder (not ignored ones) are listed, best first, with the matched characters emphasised, updated on every keystroke.
2. **Given** a repository not yet indexed, **When** quick open is first used, **Then** results appear as soon as indexing has found matches and complete within a few seconds, with a visible "indexing" note until then.
3. **Given** a file created on the host after indexing, **When** the owner searches for it shortly after, **Then** it is found.
4. **Given** a query ending in `:N`, **When** the owner presses Enter, **Then** the file opens scrolled to line N.

---

### User Story 3 - Move files between the PC and the host (Priority: P1)

The owner drags files or folders from Windows Explorer onto a folder in the explorer, and they
are uploaded there with visible progress and a cancel button. "Download to…" on any file or folder
saves it into a chosen folder on the PC. Large transfers survive a dropped connection or a Divider
update by continuing where they stopped, never leave half-written files under their final names,
and never slow down the terminals.

**Why this priority**: Round 9 #6; agents need input files and produce artefacts the owner needs
locally.

**Independent Test**: Upload a 1 GiB file and a folder with nested files and an empty folder;
cut the connection in the middle; check the upload continues after reconnecting, the files on the
host are identical (checksum), no partial file is visible under the final name, and typing in a
terminal stays responsive throughout. Download the same folder back and compare.

**Acceptance Scenarios**:

1. **Given** files and folders dropped onto a folder of the explorer, **When** the upload runs, **Then** progress (bytes, items) and cancel are shown, and on completion the items appear in the tree with identical content.
2. **Given** a dropped item whose name already exists in the target folder, **When** the upload is about to start, **Then** the owner chooses Replace (files only), Keep both or Skip, for one or all conflicts.
3. **Given** an upload or download in progress, **When** the connection drops or the host's Divider is updated, **Then** the transfer continues from where it stopped after the reconnect, without the owner doing anything, and the result is identical to an uninterrupted transfer.
4. **Given** a transfer that is cancelled or fails, **When** it stops, **Then** no file exists under the final name that was not there before, and replaced files keep their previous content.
5. **Given** "Download to…" on a folder, **When** it completes, **Then** the chosen PC folder contains the folder with all files and empty subfolders, and a notification offers to show it.
6. **Given** a host whose disk would have less than 64 MiB free after the upload, **When** the upload is started, **Then** it is refused before any data is sent, with the sizes in the message.
7. **Given** a transfer of several hundred megabytes, **When** the owner types in a terminal of the same host, **Then** echo stays as fast as without the transfer.

---

### User Story 4 - Search the project's contents (Priority: P2)

The owner opens the search panel, types text or a regular expression (case and whole-word toggles,
optional file patterns, optional inclusion of ignored files) and sees matching lines grouped by
file as they are found; clicking a match opens the file at that line. Changing the query or
pressing Esc stops the previous search at once.

**Why this priority**: Daily need, but quick open and browsing cover more cases first.

**Independent Test**: In a 100,000-file repository, search a common word: first results within a
second, results capped with a note, Esc stops the search immediately; search a regex; an invalid
regex shows the reason.

**Acceptance Scenarios**:

1. **Given** a query, **When** the search runs, **Then** results stream in grouped by file with line numbers and the matched text emphasised, and a summary shows counts and whether results were capped.
2. **Given** a running search, **When** the owner edits the query or presses Esc, **Then** the previous search stops on the host within a moment.
3. **Given** "include ignored files" off (default), **When** searching, **Then** ignored files are not searched; binary files are never listed.
4. **Given** an invalid regular expression, **When** the search starts, **Then** the reason is shown and nothing runs.

---

### User Story 5 - Drag files out to Windows Explorer (Priority: P2)

The owner drags a file or folder from the explorer onto the Windows desktop or an Explorer window,
and a copy of it appears there, as with a local file.

**Why this priority**: Round 9 #6 requires it in M2; "Download to…" already covers the need, so it
ranks after it.

**Independent Test**: On Windows 11, drag a 5 MB file and a small folder from the explorer onto
the desktop; both appear with identical content; drag a 200 MB file and drop quickly; drag a 1 GB
file (over the limit).

**Acceptance Scenarios**:

1. **Given** a remote file, **When** the owner drags it outside the window and drops it on Explorer, **Then** a copy with identical content appears at the drop location.
2. **Given** a remote folder, **When** dropped on Explorer, **Then** the folder with its files and empty subfolders appears.
3. **Given** a drop before the download finished, **When** Explorer supports waiting, **Then** the copy completes when the download does; **otherwise** the drop is refused and a notification explains it and offers "Download to…".
4. **Given** an item over 256 MiB, **When** the owner drags it out, **Then** no download starts and a notification suggests "Download to…".
5. **Given** a drag that returns into the window, **When** dropped there, **Then** it behaves as an in-window drag (no upload of the temporary copy).

---

### User Story 6 - Manage files (Priority: P2)

From the explorer's context menu and keys, the owner creates files and folders, renames, moves
(dragging inside the tree, with confirmation) and deletes (with confirmation) items on the host,
and copies an item's absolute or relative path.

**Why this priority**: Small corrections without a terminal; agents do most file changes.

**Independent Test**: Create, rename (including a case-only rename on a Windows host), move by
dragging and delete a file and a folder; try to create a name that exists, a name invalid on the
host, and to move a folder into itself.

**Acceptance Scenarios**:

1. **Given** a folder, **When** the owner creates a file or folder with a name that is free and valid on the host, **Then** it appears in the tree; an existing or invalid name is refused with the reason.
2. **Given** an item, **When** renamed (also only in letter case on a case-insensitive host), **Then** the tree shows the new name; renaming onto another existing item is refused.
3. **Given** an item dragged onto another folder in the tree, **When** the owner confirms, **Then** it moves; a name conflict, a move into itself or onto another filesystem is refused with the reason and nothing changes.
4. **Given** delete on a folder, **When** the confirmation (naming the folder and saying that everything inside is deleted) is accepted, **Then** the folder is removed permanently; the home folder and filesystem roots cannot be deleted.

---

### User Story 7 - Saving never overwrites an unseen change (Priority: P2)

A client that saves a file (the editor of spec 016, CLI uploads that replace a file) tells the
host which version it last read. If an agent changed the file since then, the save is refused as a
conflict, with the current version, instead of silently overwriting the agent's work. A save that
goes through replaces the file atomically — readers see either the old or the new content — and
keeps its permissions.

**Why this priority**: Agents write files while the owner edits; the editor (016) depends on it.
In this feature it is exercised by the CLI and tests.

**Independent Test**: Read a file, change it on the host (also with the same size within the same
second), then save with the old version: refused as a conflict; save with the current version:
replaced, permissions unchanged, a concurrent reader never sees a mix.

**Acceptance Scenarios**:

1. **Given** a version read earlier, **When** the file changed on the host since, **Then** a save naming that version is refused with a conflict carrying the current version — even when size and modification second are unchanged.
2. **Given** an unchanged file, **When** saved, **Then** the new content replaces it atomically and its permission bits (Unix) or attributes (Windows) stay as they were.
3. **Given** a save that must create a new file, **When** a file of that name appeared meanwhile, **Then** the save is refused as "exists".

---

### User Story 8 - Files from the TUI and the command line (Priority: P3)

In the TUI the owner presses the prefix key then `f`, picks a file of the current space's project
by fuzzy name, and it opens in the host's `$EDITOR` in a new tab. On any machine,
`divider files ls|get|put --host HOST` lists, downloads and uploads files and folders with the same
checks, resume and progress as the desktop.

**Why this priority**: Laptop/phone access over SSH and scripting; the desktop covers the owner's
main workflow.

**Independent Test**: In the TUI, `^B f`, type a fragment, Enter: a new tab runs `$EDITOR` on the
file. From the PC: `divider files put --host vps ./dir ~/x`, `divider files get --host vps ~/x/dir .`,
`divider files ls --host vps ~/x` with JSON when piped.

**Acceptance Scenarios**:

1. **Given** the TUI attached to a host, **When** the owner uses the find-file picker and picks a file, **Then** a new tab in the space opens the file in the host's configured editor (a sensible default when none is set).
2. **Given** `divider files put` of a file and a folder, **When** run twice with the connection cut during the first run, **Then** the second run continues the interrupted file instead of starting over; existing destinations need `--force` (files) and are never merged (folders).
3. **Given** `divider files get` or `ls` with stdout not a terminal, **When** run, **Then** results are JSON as for every other command (spec 004).

### Edge Cases

- A folder with more than 5,000 entries: the first 5,000 are listed with a "Show more" row; quick open still finds everything indexed.
- Entries whose names are not valid Unicode: listed (with replacement characters and a note) but cannot be opened, renamed or transferred.
- Symbolic links: shown as links; a link to a folder expands to the target's contents; a broken link is marked; indexing and search never follow links (no cycles); transfers store links as links on the host side and skip them on the PC side with a count in the result.
- Sockets, devices, pipes: listed as "other", never read.
- Files without read permission: listed; opening reports "permission denied".
- A watched folder is deleted or renamed: its node shows the change in the parent; the explorer's root disappearing shows "Folder no longer exists" with "Open folder…".
- Filesystems without change notifications (network mounts, `/mnt/c` inside WSL): the tree is correct after "Refresh" (button and F5) or re-expanding; no promise of live updates there.
- The host's limit on watched folders is reached: folders beyond it are marked "not live" and refresh on expand.
- A file changes while it is being downloaded: the download fails with "changed while downloading" and can be retried; it never yields a mix of versions.
- Two uploads of the same file to the same place at once (two windows): the second is refused while the first runs; neither leaves a partial file.
- A file in use by another program on a Windows host (sharing violation): replace/rename/delete fail with "in use by another program".
- Names that Windows forbids (`CON`, `aux.txt`, trailing dot or space, `<>:"|?*`): refused when creating, renaming or uploading to a Windows host; when downloading to the PC they are made valid and the change reported.
- Case: on a Windows host `a.txt` and `A.txt` are the same file; a case-only rename works; on Linux they are two files and both are listed.
- Paths longer than 260 characters on Windows (host or PC) work.
- Moving across filesystems is refused (download and upload instead).
- The quick-open index of a repository larger than 300,000 files is capped, with a note.
- Search results beyond 10,000 matches are cut, with a note; lines longer than 500 bytes are shortened around the match.
- A host running an older Divider without the file features: the explorer, quick open and transfers say the host needs updating; terminals keep working.
- The connection drops while the explorer is open: the tree keeps its content, marked as disconnected; after reconnecting it re-reads every open folder.
- Disk full while an upload is written: the upload fails with the host's message; nothing is left under the final name.

## Requirements *(mandatory)*

### Functional Requirements

**File access on the host**

- **FR-001**: The host's daemon MUST list one folder per request (name, kind, size, modification time, link target kind, whether ignored), folders first, at most 5,000 entries per page with paging; reading a folder MUST NOT read its subfolders.
- **FR-002**: An entry MUST be marked ignored when the project's ignore rules (repository ignore files at every level, the repository's exclude file, the user's global git ignore, `.ignore` files) exclude it or one of its parents; the repository's metadata folder (`.git`) MUST be marked ignored. Ignored entries MUST still be listed.
- **FR-003**: Reading a file MUST return its content with a version tag that changes whenever the content changes — also for changes that keep size and modification time — and whether the file is binary (a NUL byte in its first 8 KiB) and its size.
- **FR-004**: Saving a file MUST be conditional on a version tag (replace only that version), on absence (create only), or unconditional; a failed condition MUST be refused with "conflict" (with the current version) or "exists" without touching the file, checked both before receiving the content and again immediately before replacing.
- **FR-005**: A save MUST write a temporary file in a location from which an atomic rename onto the target is possible, flush it to disk, and rename it onto the target, so readers observe the old or the new content only; it MUST keep the target's permission bits (Unix) or attributes and security (Windows); for a symbolic link it MUST replace the link's target and keep the link; a file with several hard links MUST be rewritten in place (documented as not atomic).
- **FR-006**: The daemon MUST offer creating files and folders, renaming within a folder, moving into another folder, and deleting (recursively, permanently); each MUST refuse existing destinations, invalid names for the host's platform, moves of a folder into itself, moves across filesystems, and deleting the home folder or a filesystem root, with a distinct reason.
- **FR-007**: Paths in requests MUST be absolute host paths or start with `~` (the user's home); paths with `.` or `..` components MUST be refused; results MUST carry absolute paths, so clients never compose host paths themselves.
- **FR-008**: The daemon MUST notify a client, within 1 second (batched about every 100 ms), of changes to the folders and files that client asked to watch (non-recursive: a folder's direct entries), MUST share operating-system watches between clients, and MUST tell clients to re-read everything they watch when notifications were lost; a client's watches MUST end with its connection.
- **FR-009**: The daemon MUST keep, per project folder requested, an in-memory index of its non-ignored files (not following links, at most 300,000 files, flagged when capped), built on first use, refreshed in the background when used after 10 seconds of age and patched from watched changes; at most 4 indexes MUST be kept and an index unused for 10 minutes MUST be dropped.
- **FR-010**: Quick-open queries MUST return the best matches (fuzzy, smart case, path-aware) with the matched character positions, the number of matches and whether indexing is complete, for each keystroke without noticeable delay on indexes up to 300,000 files.
- **FR-011**: Content search MUST stream results (file, line number, line text, match ranges) as they are found, skip binary files, respect ignore rules unless asked to include ignored files, accept literal or regular-expression queries with case and whole-word options and file patterns, cap results (10,000 matches, 100 per file, 500 bytes per line) with a note, and stop within one round trip when cancelled or when the connection ends.
- **FR-012**: Every file operation MUST be available only when both the client and the daemon support the file feature; clients of older daemons MUST show that the host needs updating, and older clients MUST keep working with the new daemon.

**Transfers**

- **FR-013**: Uploading a file MUST send its size and checksum first, write to a temporary file, verify size and checksum, and only then create or replace the destination atomically under the conditions of FR-004 (Replace = unconditional, Keep both = the next free name `name (n).ext` chosen atomically by the host, Skip = not sent).
- **FR-014**: An interrupted upload MUST continue from the bytes already received when the same transfer is started again (after a reconnect, a handover, or re-running the same CLI command), keeping its partial data for 24 hours; a cancelled upload MUST discard it.
- **FR-015**: Downloading a file MUST report its size first for progress, write to a temporary local file and rename it into place after completion; an interrupted download MUST continue from where it stopped if the file is unchanged on the host, and restart otherwise; a file that changes during the download MUST fail the download rather than produce a mixed copy.
- **FR-016**: Folders MUST be transferred as one archive stream in both directions, including empty folders; extraction on either side MUST accept only plain files and folders inside the destination (no absolute paths, no `..`, no links; links are skipped and counted) and MUST create the folder under its final name only after the whole archive arrived intact. Folders are never replaced or merged by a transfer.
- **FR-017**: The host MUST refuse an upload, before receiving data, when it would leave less than 64 MiB free.
- **FR-018**: Transfer data MUST travel below terminal traffic (spec 009 Bulk priority), so terminal input and output keep their responsiveness during transfers; cancelling MUST stop the transfer within one round trip on both sides.
- **FR-019**: Names received from the host when downloading to the PC MUST be made valid for the PC's filesystem (Windows: forbidden characters, reserved device names, trailing dots and spaces), and every such change MUST be reported.

**Desktop**

- **FR-020**: The desktop MUST show an explorer card (toggle Ctrl+Shift+E, resizable, remembered) with a lazy tree of one host folder: the focused session's project by default (repository root, else working directory, else home), following focus until the owner opens another folder ("Open folder…" with recent folders per host), and a "Follow focused session" action to return.
- **FR-021**: Ignored entries MUST be drawn in the dimmed text colour already proven legible on the card's surface and announced as ignored in their tooltip and accessible name; expanding loads a folder on demand; the tree MUST keep expansion and selection when folders reload.
- **FR-022**: The explorer MUST watch exactly its expanded folders and open files, apply changes within 1 second, re-read everything on a rescan or reconnect, and offer Refresh (button, F5).
- **FR-023**: Opening a file MUST show it in a read-only file card (line numbers, find in file, monospaced) reused for the next open unless opened "to the side"; text up to 4 MiB and 50,000 lines is shown, invalid UTF-8 with replacement characters and a note; binary and larger files show kind, size and "Download to…"; the card MUST reload when the file changes and say so, and say when it was deleted.
- **FR-024**: Quick open (Ctrl+P outside terminals, Ctrl+Shift+P everywhere, Cmd+P on macOS, palette "Go to file…") MUST search the explorer's folder on the daemon on each keystroke, show file name and folder with matched characters emphasised by weight (not colour alone), support `:line`, open with Enter or to the side with Ctrl+Enter, and show indexing and capped notes.
- **FR-025**: The search panel (Ctrl+Shift+F, in the explorer card) MUST search as the owner types (after 300 ms; Enter at once), with case, whole-word and regex toggles, a files-to-include field and an include-ignored option, show grouped results and a summary, cancel on edit or Esc, and open a match at its line.
- **FR-026**: Dropping files or folders from the OS onto an explorer folder (or onto a file: its folder; onto empty space: the root) MUST upload them there after resolving name conflicts (FR-013); a context menu "Upload files…/Upload folder…" MUST offer the same through the OS picker.
- **FR-027**: "Download to…" on a file or folder MUST ask for a PC folder through the OS picker, resolve local name conflicts (Replace for files, Keep both, Skip), download, and notify on completion with "Show in folder".
- **FR-028**: Active and failed transfers MUST be listed in the explorer card with item, bytes done and total, and a cancel button; finished ones disappear after a minute; failures stay with their reason until dismissed.
- **FR-029**: On Windows, dragging an explorer item out of the window MUST start a native file drag of a local copy that is downloaded into a temporary folder from the moment the drag starts (limit 256 MiB per drag); the drop MUST receive complete files only (waiting where Explorer supports delayed extraction, otherwise refusing the drop with a notification); temporary copies MUST be removed after 24 hours. Other desktop platforms offer drag-out where the toolkit supports it, with complete files only.
- **FR-030**: Explorer actions MUST include New file, New folder, Rename (F2), Delete (Del, with confirmation), move by dragging within the tree (with confirmation), Copy path, Copy relative path, Download to…, Upload…, Open to the side, Find in folder and Refresh; every action MUST be reachable by keyboard and its failures shown with the reason.

**TUI and CLI**

- **FR-031**: The TUI MUST offer a find-file picker (prefix, then `f`) over the current space's project (else the host's home) using the daemon's quick open, opening the chosen file in a new tab running the host's `$VISUAL`/`$EDITOR` (Unix default `vi`; Windows: `%EDITOR%`, else `edit` when installed, else `notepad`) in the project folder.
- **FR-032**: The CLI MUST offer `divider files ls [PATH]`, `divider files get REMOTE... LOCAL`, `divider files put LOCAL... REMOTE_DIR` with `--host` (spec 004 rules), `--force` for replacing files, progress on a terminal, Ctrl+C cancelling, JSON when stdout is not a terminal and existing exit codes only (`not_found` for a missing remote path); re-running an interrupted `put` MUST continue it (FR-014).

**Platforms and robustness**

- **FR-033**: Native Windows hosts MUST be supported with their own rules in one place: paths with drive letters or UNC, case-insensitive names with case-preserving rename, Windows name rules, file identity from volume serial number and file index for version tags, atomic replace keeping attributes and security, "in use by another program" for sharing violations, change notifications with overflow → rescan, and long paths.
- **FR-034**: Watches, indexes, searches and transfers MUST be released when their connection ends; across a daemon handover (spec 009) clients MUST re-establish watches and re-read watched folders, indexes MUST be rebuilt on demand, an interrupted search MUST be re-run once by the desktop, and transfers MUST resume (FR-014, FR-015); this feature MUST add nothing to the handover state.
- **FR-035**: Logs MUST record operations, paths, sizes and outcomes, never file contents or search queries' matched text.

### Key Entities

- **Entry**: one item of a folder on a host: name, absolute path, kind (file, folder, link, other), link target kind, size, modification time, ignored flag.
- **Version tag**: identifies one version of a file's content (file identity, size, modification time and a content hash); used to detect conflicting saves and changed downloads.
- **Watch set**: the folders and files one client watches; notifications report which of them changed or that all must be re-read.
- **Path index**: per project folder on a host, the list of its non-ignored files used for quick open; lives only in the daemon's memory.
- **Search**: one running content search with its query, options and streamed results; cancellable.
- **Transfer**: one upload or download of a file or folder with its total, progress, resume identity and outcome.
- **Explorer root**: the host folder the explorer shows, following the focused session or pinned by the owner.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: Expanding a folder of 1,000 entries on a host 100 ms away shows its contents within 300 ms; the root of a repository with a 500,000-file ignored dependency folder opens as fast as that of a 100-file repository.
- **SC-002**: A change made on the host to an expanded folder or open file appears in the desktop within 1 second in 95 % of trials.
- **SC-003**: Quick open shows results within 100 ms of a keystroke (plus one round trip) on an indexed 100,000-file repository, and its first results within 2 seconds on a cold one; ignored files appear in 0 % of results.
- **SC-004**: Content search shows its first results within 1 second on a 100,000-file repository, and stops on the host within 200 ms (plus one round trip) of cancelling.
- **SC-005**: A 1 GiB upload or download over a link of known capacity reaches at least 80 % of the throughput `scp` achieves on that link, while keystroke echo in a terminal of the same host stays within 2× of its median without the transfer.
- **SC-006**: After a connection cut or handover in the middle of a transfer, the transfer completes by itself, re-sending at most the data in flight at the cut (≤ 2 MiB), and the result is byte-identical in 100 % of 50 fault-injected runs.
- **SC-007**: In 100 fault-injected transfers and saves (cancel, disconnect, checksum error, disk full), no file ever appears under its final name with partial or mixed content, and replaced files always hold either the old or the new content.
- **SC-008**: Conflicting saves are detected in 100 % of tests, including changes that keep the size and the modification second.
- **SC-009**: The owner drags a 10 MB file and a 50-file folder from the explorer to the Windows desktop and gets identical copies, in each of 10 tries.
- **SC-010**: With the explorer, a search and a transfer active, the daemon's memory grows by less than 60 MB for a 100,000-file repository, and returns to its previous level within 15 minutes of closing them.

## Assumptions

- Spec 009 (merged) provides streams, Bulk priority, capabilities and handover; spec 012 (planned) adds the shared receive-verify-rename upload core and `paste.put`, which stays as 012 defines it and becomes a subset of this feature's upload; if 015 is implemented before 012 merges, 015 creates that core.
- The daemon runs as the owner's user and may access whatever that user can (round 1 #14): no path sandbox.
- The explorer follows SessionInfo's project (spec 005) and working directory; spec 011's host list and connections are reused unchanged.
- Spec 016 (editor) replaces the read-only file card's body and consumes reading, saving and watching from this feature; it decides editing limits and tabs.
- The owner's VPS has a modern Linux kernel whose default watch limits suffice for expanded folders; watch limits beyond that are handled as "not live".
- Drag-out relies on patching the vendored Windows platform crate (ADR-013 precedent); Windows Explorer's delayed extraction behaviour is verified on the owner's PC before the fallback is chosen as final.
