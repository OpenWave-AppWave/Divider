# Quickstart: Session History Search — validation guide

Automated checks first (implementer, on the VPS), then the owner's steps on Windows 11 (desktop,
native local host) and the VPS (server host, TUI, CLI).

## Automated (implementer)

```sh
. scripts/dev-env.sh
# Gate (T002) before anything else: bundled SQLite cross-builds
cargo zigbuild --target x86_64-unknown-linux-musl -p divider-cli
cargo zigbuild --target aarch64-unknown-linux-musl -p divider-cli
scripts/xwin.sh build -p divider-cli                       # x86_64-pc-windows-msvc
XWIN_TARGET=aarch64-pc-windows-msvc scripts/xwin.sh build -p divider-cli
# Tests
cargo test -p divider-proto history          # types, fold/find, SourceId
cargo test -p divider-core history           # journal, files, redact, index, indexer, extractors
cargo test -p divider-client history         # SearchStream, MultiSearch, nearest_row
cargo test -p divider-cli history            # in-process daemons (v2: shared store, relay), CLI e2e (private HOME), TUI snapshots
DIVIDER_BENCH_MB=100 cargo test --release -p divider-core --lib -- --ignored history::tests::bench_   # SC-001/003/004/009 numbers
cargo test -p divider-cli --test e2e -- --ignored handover::history_journal_survives_a_handover_flood  # SC-002 across a handover
```

Record the benchmark numbers and the static binary size before/after in research.md
("Implementation notes").

## Owner steps

### Prerequisites

- Windows 11 with the new desktop build from `artifacts/019/` (it brings the matching `divider`
  for the VPS and for this computer).
- The VPS pinned in the desktop's host list and connected; `claude` and/or `omp` used there before
  (they have transcripts).
- On the VPS the root disk has about 1.6 GB free. History pauses itself when free space drops
  below 1 GB; to test without hitting that, either free space first or lower the limit:
  `printf '[history]\nmax_gb = 0.5\n' >> ~/.config/divider/settings.toml` (on the VPS).

### 1. Find text from a finished session (US1, US2) — the main test

1. Desktop → new terminal on the VPS → run:
   `for i in $(seq 1 30000); do echo "probe-019 line $i"; done; echo "orders_v2 missing"`
2. Type `exit` (the session ends).
3. Press **Ctrl+Shift+H** (or Ctrl+Shift+K → "Search history…") and type `probe-019 line 12345`.
   Expect within a second: the VPS group, the ended session with a dashed ring, one hit with its
   line number.
4. Press **Enter**: a "History · …" card opens at that line with the text highlighted; scroll up
   and down; select and copy a few lines (Ctrl+C) and paste into Notepad — plain text.
5. Search `orders_v2` → found, marked "ended".
6. Restart the VPS daemon with no sessions running there (`divider list` shows none, then
   `kill $(cat ~/.divider/run/*/daemon.pid)` in an SSH shell), reconnect from the desktop, repeat
   step 3 → still found.

### 2. Jump into a live session (US2)

1. In a VPS terminal: `echo jump-target-019; seq 1 500`.
2. Ctrl+Shift+H → `jump-target-019` → Enter → the same pane scrolls up and highlights the line.
3. Run `seq 1 20000` in that pane, search again → Enter opens the viewer instead (the line left the
   terminal's 10,000-line scrollback).
4. Type something that is only on screen now (e.g. `echo screen-only-019`), search → hit marked
   "on screen"; Enter just shows the pane.

### 3. Agent transcripts and Resume (US3)

1. Search for a phrase you remember from a Claude Code or omp conversation on the VPS last week
   (even one started outside Divider). Expect a transcript row (file icon) with agent, folder,
   "you"/"agent"/"tool" and time.
2. Enter → viewer with the conversation; **Ctrl+Enter** (or the "Resume" button) → a new pane runs
   `claude --resume …` / `omp --resume …` in that folder and continues the conversation.
3. A sub-agent transcript hit shows Resume disabled with the reason.

### 4. Recording switches, forget, disk (US4)

1. VPS SSH shell: `divider run --no-record --bg --name secret-019 -- sh -c 'echo nothing-019; seq 1 100; sleep 600'`.
   Search `nothing-019` → no hit (not even "on screen"); its pane header shows "not recording".
2. In a recording VPS pane: pane menu → untick "Record history"; run `echo quiet-019; seq 1 100`;
   tick it again; run `echo loud-019; seq 1 100`. Search `quiet-019` → no hit; `loud-019` → hit;
   Enter → the viewer shows a "──── not recorded ────" line before it.
3. Same pane menu → "Forget recorded history…" → Forget → search `loud-019` → gone.
4. `divider history` on the VPS: shows "history … of …, disk free …, kept 30 days", and
   "indexing NN %" during the first transcript indexing, or "paused: disk almost full" when free
   space is under 1 GB (expected on this VPS unless space was freed — see Prerequisites).
5. Hover the VPS chip in the search overlay → the same usage figures.

### 5. TUI and CLI, agents recalling work (US5) — on the VPS

1. `divider tui` → **Ctrl+B /** (or Ctrl+B g, then `/`) → type `probe-019 line 2` → hits;
   **Enter** on the ended session → read-only view; `q` closes it.
2. In the list, select a transcript hit → **Ctrl+R** resumes it in a new tab.
3. **Ctrl+B W** on a pane → `o` turns recording off (pane title shows "· not recording").
4. `divider search probe-019 --limit 3` → three hits; `divider search probe-019 --json | head -c 400`
   → JSON with `ref`s; `divider history show '<a ref from the JSON>'` → lines around it.
5. `divider search zzz-no-such-019; echo $?` → `no matches`, `3`.
6. In an agent session (Claude or omp) ask: "Use `divider search` to find what we printed with
   probe-019 earlier and tell me the last line number." The agent finds it (manual: `divider
   --skill`).

### 6. This computer, several hosts, update (US6) — on Windows

1. Open a terminal on **This computer** (Windows host, spec 007), run
   `1..3 | % { "win-019 $_" }`, then `cls` is fine (lines were recorded before the clear).
2. Search `019` → two groups: "This computer" and the VPS; a pinned host that is not connected
   shows "not connected" (and no password prompt appears).
3. When the next Divider build arrives (spec 013 update), in a VPS pane run
   `i=0; while [ $i -lt 200000 ]; do echo "upd-019 $i"; i=$((i+1)); done`, let the update happen
   meanwhile, then `divider search "upd-019 199999"` and `divider search "upd-019 100000"` → each
   found exactly once.

### Clean up

`divider history forget <session>` for test sessions you do not want to keep (or leave them: they
expire after 30 days). Remove the `[history] max_gb` line if you added it.

## Known limits to expect (not failures)

- Full-screen programs (vim, htop) leave no history; agents in full-screen mode are found through
  their transcripts.
- A key value printed split over lines, encoded, or shorter than 8 characters is not hidden; an
  agent transcript written before the key was given to a session keeps the value.
- Matching ignores letter case but not diacritics (`zolw` does not find `żółw`).
- The line number of an "on screen" hit is provisional.
- Searches cover only hosts the desktop is connected to at that moment.
- Indexing GBs of transcripts the first time takes minutes; results fill in as it progresses.
