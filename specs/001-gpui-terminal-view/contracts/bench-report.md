# Contract: benchmark report

Written to `<out>/bench-<YYYYMMDD-HHMMSS>.json` and `.txt` (same basename).

## Scenarios and gates

Budget: 144 Hz → one frame 6.944 ms, two frames 13.889 ms (owner, round 4). Frame time is
main-thread draw + present per frame from GPUI's profiler; dropped frames are
Σ max(0, ⌈frame / 6.944 ms⌉ − 1), as a share of frames + dropped. A frame-based gate needs at
least 30 frames, otherwise it is `invalid` (counts as failed).

| Scenario | Layout | Feed | Gate |
|---|---|---|---|
| `flood_dense` | 1 pane 200×50 | `dense_cells` once | SC-001: mean ≤ 6.9 ms, P95 ≤ 13.9 ms |
| `flood_scroll` | 1 pane 200×50 | `scrolling` once | SC-001 (same) |
| `flood_unicode` | 1 pane 200×50 | `unicode` once | SC-001 (same) |
| `flood_sync` | 1 pane 200×50 | `sync_output` once | SC-001 (same) |
| `dump_100mb` | 1 pane 200×50 | `dump_100mb` once | SC-002: wall ≤ 1.5 × `--wt-dump-secs`; manual without it |
| `agent_tui` | 1 pane 120×40 | `agent_tui` at recorded pace | SC-004: dropped < 5% |
| `panes20_stream4` | 20 panes 100×30 (5×4 grid) | 4 panes loop `scrolling` for 15 s | SC-005: P95 ≤ 13.9 ms |
| `idle20` | same 20 panes, sources finished | nothing, 10 s | SC-006: CPU < 1% (machine share) |
| `memory10` | 10 panes 100×30 | `scrollback_fill` in each | SC-007: private bytes ≤ 300 MB; each pane ≥ 10,000 scrollback rows |

Every replayed workload's final-screen digest is compared with `manifest.json` (SC-008,
automated part); a mismatch fails `SC-008-digest` for that workload.

Manual items always listed: SC-002 (unless `--wt-dump-secs`), SC-003 (echo latency, needs
spec 002), SC-008 visual checklist, SC-009 (glass), SC-010 (ADR-004 verdict).

## JSON

```json
{
  "schema": 1,
  "started": "2026-12-01T10:00:00Z",
  "finished": "2026-12-01T10:04:12Z",
  "build": { "version": "0.0.1", "git_sha": "…", "profile": "release", "target": "x86_64-pc-windows-msvc" },
  "machine": { "os": "Windows 11 26100", "cpu": "…", "logical_cpus": 16, "gpu": "…", "refresh_hz": 144.0, "scale": 1.5 },
  "glass": true,
  "budget_ms": { "frame": 6.944, "p95": 13.889 },
  "scenarios": [
    {
      "id": "flood_dense",
      "frames": 812, "frame_mean_ms": 4.1, "frame_p95_ms": 7.9, "frame_max_ms": 21.0,
      "dropped": 15, "dropped_pct": 1.8,
      "cpu_pct": 9.5, "cpu_core_pct": 152.0, "private_mb": 141.2,
      "wall_s": 3.2, "mb_per_s": 5.0,
      "digests": [ { "workload": "dense_cells", "expected": "…", "actual": "…", "ok": true } ],
      "gates": [ { "id": "SC-001", "metric": "frame_mean_ms", "op": "<=", "threshold": 6.9, "value": 4.1, "result": "pass" } ],
      "error": null
    }
  ],
  "verdict": { "automated": "pass", "failed": [], "manual": ["SC-002", "SC-003", "SC-008-visual", "SC-009", "SC-010"] }
}
```

Unmeasurable metrics (e.g. no frames) are `null`. `result` ∈ `pass` | `fail` | `invalid` |
`manual`. `verdict.automated` is `pass` only when every non-manual gate passed.

## Text summary

First line: `Divider benchmark: automated gates PASS` (or `FAIL (n)`); then one line per failed
gate naming criterion, scenario, measured value and threshold (US2-3), then a table of all
scenarios, the manual items with what to do, machine and build info.
