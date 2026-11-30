//! Benchmark mode (US2): the scenario table, the gates and their evaluation
//! (contracts/bench-report.md). The runner that drives the window is `runner` (GUI).

pub mod report;
#[cfg(feature = "gui")]
pub mod runner;
pub mod stats;

use std::time::Duration;

use report::{GateResult, Outcome, ScenarioResult};
use stats::FRAME_BUDGET;

/// SC-001 / SC-005 thresholds: one and two frames at 144 Hz, as the spec rounds them.
pub const MEAN_LIMIT_MS: f64 = 6.9;
pub const P95_LIMIT_MS: f64 = 13.9;
/// A frame-based gate needs at least this many frames to mean anything.
pub const MIN_FRAMES: usize = 30;

/// How panes are laid out and fed in a scenario.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// One pane at the workload's grid, fed once.
    Single { workload: &'static str },
    /// `panes` panes at `grid` in a `columns`-wide grid; the first `streaming` loop
    /// `workload` for `seconds`.
    Grid {
        panes: usize,
        columns: usize,
        grid: (u16, u16),
        streaming: usize,
        workload: &'static str,
        seconds: u64,
    },
    /// The previous scenario's panes, left alone for `seconds`.
    Idle { seconds: u64 },
    /// One remote pane (`--remote`) under output load; `probes` keystrokes are typed and their
    /// echo timed (SC-003).
    Echo { probes: usize },
    /// `panes` panes each fed `workload` once.
    Fill {
        panes: usize,
        columns: usize,
        workload: &'static str,
    },
}

/// A metric a gate reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Metric {
    FrameMeanMs,
    FrameP95Ms,
    DroppedPct,
    CpuPct,
    PrivateMb,
    /// Wall time relative to Windows Terminal (`--wt-dump-secs`).
    WallVsWindowsTerminal,
    /// Fewest scrollback rows held by any pane.
    ScrollbackRowsMin,
    /// P95 keystroke echo latency on a remote pane.
    EchoP95Ms,
}

impl Metric {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::FrameMeanMs => "frame_mean_ms",
            Self::FrameP95Ms => "frame_p95_ms",
            Self::DroppedPct => "dropped_pct",
            Self::CpuPct => "cpu_pct",
            Self::PrivateMb => "private_mb",
            Self::WallVsWindowsTerminal => "wall_s",
            Self::ScrollbackRowsMin => "scrollback_rows_min",
            Self::EchoP95Ms => "echo_p95_ms",
        }
    }

    fn needs_frames(self) -> bool {
        matches!(
            self,
            Self::FrameMeanMs | Self::FrameP95Ms | Self::DroppedPct
        )
    }
}

/// Comparison of a gate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Le,
    Lt,
    Ge,
}

impl Op {
    #[must_use]
    pub fn symbol(self) -> &'static str {
        match self {
            Self::Le => "<=",
            Self::Lt => "<",
            Self::Ge => ">=",
        }
    }

    fn holds(self, value: f64, threshold: f64) -> bool {
        match self {
            Self::Le => value <= threshold,
            Self::Lt => value < threshold,
            Self::Ge => value >= threshold,
        }
    }
}

/// One pass/fail criterion.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gate {
    pub criterion: &'static str,
    pub metric: Metric,
    pub op: Op,
    /// For `WallVsWindowsTerminal` this is the factor (1.5).
    pub threshold: f64,
}

/// A benchmark scenario.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scenario {
    pub id: &'static str,
    pub title: &'static str,
    pub layout: Layout,
    pub gates: &'static [Gate],
}

const SC001: &[Gate] = &[
    Gate {
        criterion: "SC-001",
        metric: Metric::FrameMeanMs,
        op: Op::Le,
        threshold: MEAN_LIMIT_MS,
    },
    Gate {
        criterion: "SC-001",
        metric: Metric::FrameP95Ms,
        op: Op::Le,
        threshold: P95_LIMIT_MS,
    },
];

/// The suite, in run order.
pub const SCENARIOS: &[Scenario] = &[
    Scenario {
        id: "flood_dense",
        title: "Dense cells flood, 200×50",
        layout: Layout::Single {
            workload: "dense_cells",
        },
        gates: SC001,
    },
    Scenario {
        id: "flood_scroll",
        title: "Scrolling flood, 200×50",
        layout: Layout::Single {
            workload: "scrolling",
        },
        gates: SC001,
    },
    Scenario {
        id: "flood_unicode",
        title: "Unicode flood, 200×50",
        layout: Layout::Single {
            workload: "unicode",
        },
        gates: SC001,
    },
    Scenario {
        id: "flood_sync",
        title: "Synchronized output, 200×50",
        layout: Layout::Single {
            workload: "sync_output",
        },
        gates: SC001,
    },
    Scenario {
        id: "dump_100mb",
        title: "100 MB text dump, 200×50",
        layout: Layout::Single {
            workload: "dump_100mb",
        },
        gates: &[Gate {
            criterion: "SC-002",
            metric: Metric::WallVsWindowsTerminal,
            op: Op::Le,
            threshold: 1.5,
        }],
    },
    Scenario {
        id: "agent_tui",
        title: "Agent TUI session (timed), 120×40",
        layout: Layout::Single {
            workload: "agent_tui",
        },
        gates: &[Gate {
            criterion: "SC-004",
            metric: Metric::DroppedPct,
            op: Op::Lt,
            threshold: 5.0,
        }],
    },
    Scenario {
        id: "panes20_stream4",
        title: "20 panes 100×30, 4 streaming",
        layout: Layout::Grid {
            panes: 20,
            columns: 5,
            grid: (100, 30),
            streaming: 4,
            workload: "scrolling",
            seconds: 15,
        },
        gates: &[Gate {
            criterion: "SC-005",
            metric: Metric::FrameP95Ms,
            op: Op::Le,
            threshold: P95_LIMIT_MS,
        }],
    },
    Scenario {
        id: "idle20",
        title: "20 panes idle",
        layout: Layout::Idle { seconds: 10 },
        gates: &[Gate {
            criterion: "SC-006",
            metric: Metric::CpuPct,
            op: Op::Lt,
            threshold: 1.0,
        }],
    },
    Scenario {
        id: "memory10",
        title: "10 panes × 10,000 lines of scrollback",
        layout: Layout::Fill {
            panes: 10,
            columns: 5,
            workload: "scrollback_fill",
        },
        gates: &[
            Gate {
                criterion: "SC-007",
                metric: Metric::PrivateMb,
                op: Op::Le,
                threshold: 300.0,
            },
            Gate {
                criterion: "FR-002",
                metric: Metric::ScrollbackRowsMin,
                op: Op::Ge,
                threshold: 10_000.0,
            },
        ],
    },
];

/// SC-003, run only with `--remote`: keystroke echo through spec 002's client while the
/// session prints continuously. Latency is measured from typing to the echo's arrival in the
/// byte stream (before rendering, which the frame gates cover).
pub const ECHO_SCENARIO: Scenario = Scenario {
    id: "echo_latency",
    title: "Remote keystroke echo under load",
    layout: Layout::Echo { probes: 50 },
    gates: &[Gate {
        criterion: "SC-003",
        metric: Metric::EchoP95Ms,
        op: Op::Le,
        threshold: 50.0,
    }],
};

/// The manual items always listed in the report (SC-002 only without `--wt-dump-secs`, SC-003
/// only without `--remote`).
#[must_use]
pub fn manual_items(wt_dump_secs: Option<f64>, remote: bool) -> Vec<&'static str> {
    let mut items = Vec::new();
    if wt_dump_secs.is_none() {
        items.push("SC-002");
    }
    if !remote {
        items.push("SC-003");
    }
    items.extend(["SC-008-visual", "SC-009", "SC-010"]);
    items
}

/// The scenarios to run for `only` (empty = all), or the unknown ids.
pub fn select(only: &[String]) -> Result<Vec<&'static Scenario>, Vec<String>> {
    if only.is_empty() {
        return Ok(SCENARIOS.iter().collect());
    }
    let unknown: Vec<String> = only
        .iter()
        .filter(|id| !SCENARIOS.iter().any(|s| s.id == id.as_str()))
        .cloned()
        .collect();
    if !unknown.is_empty() {
        return Err(unknown);
    }
    Ok(SCENARIOS
        .iter()
        .filter(|s| only.iter().any(|id| id == s.id))
        .collect())
}

/// Evaluates `scenario`'s gates on its measurements. Digest mismatches add an `SC-008-digest`
/// failure per workload.
#[must_use]
pub fn evaluate(
    scenario: &Scenario,
    result: &ScenarioResult,
    wt_dump_secs: Option<f64>,
) -> Vec<GateResult> {
    let mut gates: Vec<GateResult> = scenario
        .gates
        .iter()
        .map(|gate| evaluate_gate(gate, result, wt_dump_secs))
        .collect();
    for digest in result.digests.iter().filter(|d| !d.ok) {
        gates.push(GateResult {
            id: "SC-008-digest".into(),
            metric: format!("screen_digest[{}]", digest.workload),
            op: "==".into(),
            threshold: None,
            value: None,
            result: Outcome::Fail,
            note: Some(format!(
                "expected {}, got {}",
                digest.expected,
                digest.actual.as_deref().unwrap_or("nothing")
            )),
        });
    }
    gates
}

fn evaluate_gate(gate: &Gate, result: &ScenarioResult, wt_dump_secs: Option<f64>) -> GateResult {
    let mut out = GateResult {
        id: gate.criterion.into(),
        metric: gate.metric.name().into(),
        op: gate.op.symbol().into(),
        threshold: Some(gate.threshold),
        value: None,
        result: Outcome::Invalid,
        note: None,
    };
    if let Some(error) = &result.error {
        out.note = Some(format!("scenario failed: {error}"));
        return out;
    }
    if gate.metric.needs_frames() && result.frames < MIN_FRAMES {
        out.note = Some(format!(
            "only {} frames measured (need {MIN_FRAMES})",
            result.frames
        ));
        return out;
    }
    let value = match gate.metric {
        Metric::FrameMeanMs => result.frame_mean_ms,
        Metric::FrameP95Ms => result.frame_p95_ms,
        Metric::DroppedPct => result.dropped_pct,
        Metric::CpuPct => result.cpu_pct,
        Metric::PrivateMb => result.private_mb,
        #[allow(clippy::cast_precision_loss)]
        Metric::ScrollbackRowsMin => result.scrollback_rows_min.map(|rows| rows as f64),
        Metric::EchoP95Ms => result.echo_p95_ms,
        Metric::WallVsWindowsTerminal => {
            out.value = result.wall_s;
            let Some(wt) = wt_dump_secs else {
                out.threshold = None;
                out.result = Outcome::Manual;
                out.note = Some(
                    "compare with Windows Terminal: pass --wt-dump-secs (quickstart §3)".into(),
                );
                return out;
            };
            // Compared as absolute seconds so the report shows the real limit.
            out.threshold = Some(gate.threshold * wt);
            out.note = Some(format!("{}× Windows Terminal's {wt:.2} s", gate.threshold));
            result.wall_s
        }
    };
    let threshold = out.threshold.unwrap_or(gate.threshold);
    out.value = value;
    out.result = match value {
        Some(v) if gate.op.holds(v, threshold) => Outcome::Pass,
        Some(_) => Outcome::Fail,
        None => Outcome::Invalid,
    };
    if value.is_none() {
        out.note.get_or_insert_with(|| "not measured".into());
    }
    out
}

/// The frame budget in ms, for the report header.
#[must_use]
pub fn budget_ms() -> (f64, f64) {
    let frame = FRAME_BUDGET.as_secs_f64() * 1000.0;
    (frame, frame * 2.0)
}

/// How long a single-pane replay may run before it is abandoned.
pub const SCENARIO_TIMEOUT: Duration = Duration::from_secs(300);

#[cfg(test)]
mod tests {
    use super::report::DigestCheck;
    use super::*;

    fn measured() -> ScenarioResult {
        ScenarioResult {
            id: "x".into(),
            frames: 100,
            frame_mean_ms: Some(4.0),
            frame_p95_ms: Some(9.0),
            dropped_pct: Some(1.0),
            cpu_pct: Some(0.5),
            private_mb: Some(120.0),
            wall_s: Some(10.0),
            scrollback_rows_min: Some(10_000),
            ..ScenarioResult::default()
        }
    }

    fn scenario(id: &str) -> &'static Scenario {
        SCENARIOS.iter().find(|s| s.id == id).unwrap()
    }

    #[test]
    fn every_scenario_has_a_unique_id_and_a_gate() {
        let mut ids: Vec<_> = SCENARIOS.iter().map(|s| s.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), SCENARIOS.len());
        assert!(SCENARIOS.iter().all(|s| !s.gates.is_empty()));
    }

    #[test]
    fn every_workload_the_scenarios_use_exists() {
        for s in SCENARIOS {
            let workload = match s.layout {
                Layout::Single { workload }
                | Layout::Grid { workload, .. }
                | Layout::Fill { workload, .. } => workload,
                Layout::Idle { .. } | Layout::Echo { .. } => continue,
            };
            assert!(crate::workloads::spec(workload).is_some(), "{workload}");
        }
    }

    #[test]
    fn sc001_passes_and_fails_on_the_thresholds() {
        let s = scenario("flood_dense");
        let pass = evaluate(s, &measured(), None);
        assert!(pass.iter().all(|g| g.result == Outcome::Pass), "{pass:?}");

        let mut slow = measured();
        slow.frame_p95_ms = Some(14.0);
        let gates = evaluate(s, &slow, None);
        assert_eq!(gates[0].result, Outcome::Pass);
        assert_eq!(gates[1].result, Outcome::Fail);
        assert_eq!(gates[1].value, Some(14.0));
        assert_eq!(gates[1].threshold, Some(13.9));

        // Exactly at the limit passes (<=).
        let mut edge = measured();
        edge.frame_mean_ms = Some(6.9);
        assert_eq!(evaluate(s, &edge, None)[0].result, Outcome::Pass);
    }

    #[test]
    fn too_few_frames_is_invalid() {
        let mut few = measured();
        few.frames = 10;
        let gates = evaluate(scenario("flood_dense"), &few, None);
        assert!(gates.iter().all(|g| g.result == Outcome::Invalid));
        assert!(gates[0].note.as_deref().unwrap().contains("10 frames"));
    }

    #[test]
    fn sc002_is_manual_without_windows_terminal_time() {
        let s = scenario("dump_100mb");
        let gates = evaluate(s, &measured(), None);
        assert_eq!(gates[0].result, Outcome::Manual);
        assert_eq!(gates[0].value, Some(10.0));
        // 10 s vs 1.5 × 8 s = 12 s: pass; vs 1.5 × 6 s = 9 s: fail.
        let gates = evaluate(s, &measured(), Some(8.0));
        assert_eq!(gates[0].result, Outcome::Pass);
        assert_eq!(gates[0].threshold, Some(12.0));
        assert_eq!(evaluate(s, &measured(), Some(6.0))[0].result, Outcome::Fail);
    }

    #[test]
    fn strict_and_lower_bound_gates() {
        let mut busy = measured();
        busy.cpu_pct = Some(1.0);
        assert_eq!(
            evaluate(scenario("idle20"), &busy, None)[0].result,
            Outcome::Fail
        );
        let mut short = measured();
        short.scrollback_rows_min = Some(9_999);
        let gates = evaluate(scenario("memory10"), &short, None);
        assert_eq!(gates[0].result, Outcome::Pass);
        assert_eq!(gates[1].result, Outcome::Fail);
    }

    #[test]
    fn an_errored_scenario_and_a_bad_digest_fail() {
        let mut broken = measured();
        broken.error = Some("workload missing".into());
        assert!(
            evaluate(scenario("flood_dense"), &broken, None)
                .iter()
                .all(|g| g.result == Outcome::Invalid)
        );
        let mut wrong = measured();
        wrong.digests.push(DigestCheck {
            workload: "dense_cells".into(),
            expected: "a".into(),
            actual: Some("b".into()),
            ok: false,
        });
        let gates = evaluate(scenario("flood_dense"), &wrong, None);
        let digest = gates.iter().find(|g| g.id == "SC-008-digest").unwrap();
        assert_eq!(digest.result, Outcome::Fail);
    }

    #[test]
    fn selecting_scenarios() {
        assert_eq!(select(&[]).unwrap().len(), SCENARIOS.len());
        let picked = select(&["idle20".into(), "flood_dense".into()]).unwrap();
        assert_eq!(
            picked.iter().map(|s| s.id).collect::<Vec<_>>(),
            ["flood_dense", "idle20"]
        );
        assert_eq!(
            select(&["nope".into()]).unwrap_err(),
            vec!["nope".to_owned()]
        );
    }

    #[test]
    fn manual_items_drop_measured_criteria() {
        assert!(manual_items(None, false).contains(&"SC-002"));
        assert!(!manual_items(Some(3.0), false).contains(&"SC-002"));
        assert!(manual_items(Some(3.0), false).contains(&"SC-003"));
        assert!(!manual_items(None, true).contains(&"SC-003"));
    }

    #[test]
    fn echo_gate_uses_the_p95_latency() {
        let mut r = measured();
        r.echo_p95_ms = Some(42.0);
        assert_eq!(evaluate(&ECHO_SCENARIO, &r, None)[0].result, Outcome::Pass);
        r.echo_p95_ms = Some(51.0);
        assert_eq!(evaluate(&ECHO_SCENARIO, &r, None)[0].result, Outcome::Fail);
    }
}
