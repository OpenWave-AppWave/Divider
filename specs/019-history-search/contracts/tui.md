# Contract: TUI (`divider tui`)

Extends spec 005 `contracts/tui.md` (picker, copy mode, prompt line, hint bar) and DESIGN.md
"TUI / CLI". Modules `crates/divider-cli/src/tui/history.rs` (search mode, viewer pane) and
additions in `tui/app.rs`, `tui/keys.rs`, `tui/view.rs`. The TUI searches only its own
connection's host.

## Entering history search

- In the goto picker (`^B g`), `/` switches the picker to history mode; `^B /` opens the picker
  directly in history mode (new prefix key; `/` is free in spec 005's map).
- Picker title `History · HOST`; first row is the query line `/ <query>▏`. Typing edits the query;
  the search runs 250 ms after the last key (≥ 3 characters, else the list shows `type at least 3
  characters`); a new query cancels the previous stream.
- `Tab` cycles the kind filter all → sessions → transcripts (as goto's Tab cycles status).

## List

```text
 History · vps                                         Tab: all
 / orders_v2▏
 ◌ claude · shop                                 ended 2h ago
     1234  ERROR: relation "orders_v2" does not exist
     1240  hint: did you run the orders_v2 migration?
 ◆ api · shop                                          live
     8812  orders_v2 rollback requested
 ▤ omp transcript · ~/code/shop                      3d ago
     #57 agent  … ran `psql -c 'select * from orders_v2'` and …
 3 hits · indexing 42 % · history 1.2 GB / 2.0 GB · free 1.6 GB
```

- Source rows: status mark of the live session (◆ ◔ ✓ × ○ per DESIGN.md), `◌` for ended,
  `▤` for transcripts; name, project; age right-aligned (muted).
- Hit rows: gutter (line, or `#pos role`) muted; matches bold + underline (no colour needed;
  the terminal's own colours untouched).
- Bottom row: host state (data-model.md HostSearch) and usage from `history.state`.
- `↑ ↓` move over hit and source rows; `Enter` opens; `Ctrl+R` resumes the selected transcript
  (or the linked transcript of an ended session); `Esc` returns to the goto list (second `Esc`
  closes).

## Opening

- Live hit with a recorded line: open the session per spec 005 "Opening a session", call
  `history_locate`, enter copy mode with the cursor on the target row (via `nearest_row`), the
  match shown in reverse video until copy mode is left. `LINE_GONE`/no row → viewer.
- On-screen hit: open the session.
- Ended session or transcript: viewer pane.

## Viewer pane

A read-only pane in a new tab of the current space, tab label `history: NAME` (not saved in the
layout). Content from `history.read` (window of 1,000 around the target, extended at the edges);
gutter with line numbers / message headers; gap lines as in the desktop. Keys = copy mode (`↑ ↓
← →`/`h j k l`, `PgUp`/`PgDn`, `g`/`G` first/last *stored* line, `v` select, `y`/`Enter` copy via
OSC 52), plus `r` resume (transcripts with `resume`), `F` forget (journals; prompt `forget
everything recorded from NAME? y/N`), `q`/`Esc` close the tab.

## Recording controls

- Prefix `W` (free in spec 005, 010, 011 maps): prompt line `history of NAME: o recording on/off
  (now on) · f forget recorded history · Esc`; `o` calls `session_record`, `f` asks the y/N prompt
  above. `HISTORY_OFF` → prompt line message `recording is turned off on HOST`.
- Pane title shows `· not recording` when `record` is false.
- `^B C` (new tab running a command) prompt accepts a leading `!` meaning "do not record"
  (`!htop` → `record: false`), shown in the prompt label `command (! = do not record)`.
- Hint bar, prefix mode, adds `/ history` and `W record`.

## Tests (insta snapshots, spec 005 harness)

History mode list with mixed sources and host state; under-3-characters text; `Tab` filter;
viewer with gap lines; `W` prompt; `!command` creates with `record: false` (fake client asserts
params); locate → copy-mode cursor row.
