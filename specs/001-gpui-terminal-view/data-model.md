# Data Model: GPUI Terminal View Spike

No persistence: everything lives in memory for the life of the window, except workload files,
`manifest.json` and benchmark reports on disk (formats in [contracts/](contracts/)).

## Workspace

A title-bar tab. Holds one gpui-kit `DockArea` (tab groups, horizontal/vertical splits,
resizable dividers, drag to rearrange).

| Field | Type | Rules |
|---|---|---|
| id | u64, unique per window | stable `ElementId` source |
| name | string | "Workspace N", or the benchmark scenario name |
| dock | `Entity<DockArea>` | ≥ 20 panes supported (FR-006) |

Exactly one workspace is active; switching hides the others' panes (their terminals keep
parsing but stop publishing frames — ported visibility/credit logic).

## Pane (`TerminalPane`)

A dock panel showing one terminal.

| Field | Type | Rules |
|---|---|---|
| id | u64 | unique per window; tab/element identity |
| title | string | program title (OSC 0/2) or the source label |
| terminal | `Entity<TerminalState>` | owns frame, selection, focus |
| source kind | `Local` / `Replay(path)` / later `Remote` | label shown in the tab |
| focused | bool | only the focused pane draws the spectral 2 px top edge (One Edge Rule) |

State transitions (from `TerminalStatus`): `Starting → Live → Exited(code)` or `→ Failed(msg)`.
Exited/failed panes stop accepting input and show the status pill; other panes are unaffected
(US4-2). Closing a pane closes its source (kills the local process tree via the job object).

## Terminal (`TerminalState`, ported)

| Field | Rules |
|---|---|
| frame | latest `TerminalFrame` from the engine (latest-wins slot) |
| grid | from the element's bounds and the cell size; or fixed (`TerminalConfig::with_fixed_grid`) in the benchmark |
| scrollback | ≥ 10,000 lines (engine options: 10,000-line limit, 64 MB byte cap) (FR-002) |
| selection | cell range; copied to the clipboard when the drag ends (FR-005) |
| colours | Pryzmat terminal palette of the current mode; replaced live on OS theme change |

Mouse routing (pure function `terminal::clipboard::route_press`):

| mouse reporting | Shift | Left | Right | Middle |
|---|---|---|---|---|
| off | any | select (copy on release) | paste | ignore |
| on | no | program | program | program |
| on | yes | select | paste | ignore |

Keys: Ctrl+Shift+C copy, Ctrl+Shift+V and Shift+Insert paste, Ctrl+C always to the program.

## ByteSource

The seam where bytes enter (contract: [contracts/byte-source.md](contracts/byte-source.md)).

| Kind | Module | Notes |
|---|---|---|
| Replay | `replay::ReplaySource` | raw `.vt` (as fast as backpressure allows) or asciicast v2 `.cast` (timed); deterministic; input is discarded; resize is ignored (the recorded program cannot reflow); exits with code 0 after the last byte |
| Local shell | `terminal::LocalPty` (ported) | ConPTY via portable-pty; smoke test only, outside the gate |
| Remote | (spec 002 `divider-client` adapter, later) | attach snapshot bytes first, then live chunks; input/resize forwarded |

## Workload

| Field | Type | Rules |
|---|---|---|
| name | string | `[a-z0-9_]+`, unique in the manifest |
| file | path relative to the workloads dir | `.vt` raw or `.cast` asciicast v2 |
| bytes | u64 | file size |
| fnv64 | hex (FNV-1a 64 of the file) | checked before a run; mismatch → workload error (integrity only; avoids a sha2 dependency) |
| grid | (cols, rows) | the grid the digest was taken at |
| screen_digest | hex (FNV-1a 64) | final screen text + attributes + cursor at `grid` |
| shipped | bool | false only for `dump_100mb` (regenerated on the PC from the same generator) |

## Benchmark scenario

| Field | Rules |
|---|---|
| id | `flood_dense`, `flood_scroll`, `flood_unicode`, `flood_sync`, `dump_100mb`, `agent_tui`, `panes20_stream4`, `idle20`, `memory10` |
| layout | panes and fixed grids (200×50 single; 20 × 100×30; 10 × 100×30) |
| workload(s) | which files feed which panes, looping or once |
| measures | frames (mean, P95, max, dropped %), CPU %, private bytes, wall time, MB/s, digest match |
| gates | SC ids with thresholds (see [contracts/bench-report.md](contracts/bench-report.md)) |

## Benchmark report

Per scenario: measurements and gate results (pass/fail with measured value and threshold).
Global: machine (OS build, CPU, logical cores, GPU name if known, display refresh rate, scale
factor), build (version, git sha, profile, target), started/finished timestamps, glass on/off,
automated verdict, manual items list. Written as `bench-<timestamp>.json` and
`bench-<timestamp>.txt` in the output directory.
