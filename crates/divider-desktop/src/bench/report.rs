//! The benchmark report: JSON for machines, text for the owner (contracts/bench-report.md).

use std::fmt::Write as _;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

/// A gate's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Pass,
    Fail,
    /// Could not be measured; counts as failed.
    Invalid,
    /// Needs the owner (e.g. SC-002 without `--wt-dump-secs`).
    Manual,
}

/// One evaluated gate.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GateResult {
    pub id: String,
    pub metric: String,
    pub op: String,
    pub threshold: Option<f64>,
    pub value: Option<f64>,
    pub result: Outcome,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A workload's final screen against the VPS reference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DigestCheck {
    pub workload: String,
    pub expected: String,
    pub actual: Option<String>,
    pub ok: bool,
}

/// Measurements of one scenario. Unmeasured values are `None` (`null` in JSON).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ScenarioResult {
    pub id: String,
    pub frames: usize,
    pub frame_mean_ms: Option<f64>,
    pub frame_p95_ms: Option<f64>,
    pub frame_max_ms: Option<f64>,
    pub dropped: Option<u64>,
    pub dropped_pct: Option<f64>,
    /// Share of the whole machine (Task Manager), percent.
    pub cpu_pct: Option<f64>,
    /// Share of one core, percent.
    pub cpu_core_pct: Option<f64>,
    /// Private bytes at the end of the scenario, MB (10^6 bytes... see `MB`).
    pub private_mb: Option<f64>,
    pub wall_s: Option<f64>,
    pub mb_per_s: Option<f64>,
    pub scrollback_rows_min: Option<usize>,
    /// Keystroke echo latency on a remote pane (SC-003): P95, mean and samples.
    pub echo_p95_ms: Option<f64>,
    pub echo_mean_ms: Option<f64>,
    pub echo_samples: usize,
    pub digests: Vec<DigestCheck>,
    pub gates: Vec<GateResult>,
    pub error: Option<String>,
}

/// Bytes per reported megabyte: MiB, as Task Manager and the gpui-fps HUD show memory.
pub const MB: f64 = 1024.0 * 1024.0;

/// Build information.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Build {
    pub version: String,
    pub git_sha: Option<String>,
    pub profile: String,
    pub target: String,
}

/// Machine information.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Machine {
    pub os: Option<String>,
    pub cpu: Option<String>,
    pub logical_cpus: u32,
    pub gpu: Option<String>,
    pub refresh_hz: Option<f64>,
    pub scale: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Budget {
    pub frame: f64,
    pub p95: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Verdict {
    /// `pass` only when every non-manual gate passed.
    pub automated: Outcome,
    /// `criterion scenario` of every failed or invalid gate.
    pub failed: Vec<String>,
    pub manual: Vec<String>,
}

/// The whole report.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub schema: u32,
    pub started: String,
    pub finished: String,
    pub build: Build,
    pub machine: Machine,
    pub glass: bool,
    pub budget_ms: Budget,
    pub scenarios: Vec<ScenarioResult>,
    pub verdict: Verdict,
}

impl Report {
    /// Builds the verdict from the scenarios' gates.
    #[must_use]
    pub fn verdict(scenarios: &[ScenarioResult], manual: &[&str]) -> Verdict {
        let failed: Vec<String> = scenarios
            .iter()
            .flat_map(|s| {
                s.gates
                    .iter()
                    .filter(|g| matches!(g.result, Outcome::Fail | Outcome::Invalid))
                    .map(move |g| format!("{} {}", g.id, s.id))
            })
            .collect();
        Verdict {
            automated: if failed.is_empty() {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            failed,
            manual: manual.iter().map(|m| (*m).to_owned()).collect(),
        }
    }

    /// Exit code for `--bench` (contracts/cli.md): 0 pass, 1 a gate failed.
    #[must_use]
    pub fn exit_code(&self) -> i32 {
        i32::from(self.verdict.automated != Outcome::Pass)
    }

    /// Pretty JSON.
    pub fn to_json(&self) -> serde_json::Result<String> {
        serde_json::to_string_pretty(self)
    }

    /// The human summary: verdict, failed gates (criterion, scenario, value, threshold),
    /// all scenarios, manual items, machine and build.
    #[must_use]
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        let failures: Vec<(&ScenarioResult, &GateResult)> = self
            .scenarios
            .iter()
            .flat_map(|s| s.gates.iter().map(move |g| (s, g)))
            .filter(|(_, g)| matches!(g.result, Outcome::Fail | Outcome::Invalid))
            .collect();
        if failures.is_empty() {
            let _ = writeln!(out, "Divider benchmark: automated gates PASS");
        } else {
            let _ = writeln!(
                out,
                "Divider benchmark: automated gates FAIL ({})",
                failures.len()
            );
            for (scenario, gate) in &failures {
                let _ = writeln!(
                    out,
                    "  FAIL {} in {}: {} = {} (threshold {} {}){}",
                    gate.id,
                    scenario.id,
                    gate.metric,
                    number(gate.value),
                    gate.op,
                    number(gate.threshold),
                    gate.note
                        .as_ref()
                        .map(|n| format!(" — {n}"))
                        .unwrap_or_default()
                );
            }
        }
        let _ = writeln!(
            out,
            "Budget: {:.3} ms per frame, {:.3} ms P95 (144 Hz). Glass: {}.",
            self.budget_ms.frame,
            self.budget_ms.p95,
            if self.glass { "on" } else { "off (opaque)" }
        );
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "{:<16} {:>7} {:>8} {:>8} {:>8} {:>7} {:>7} {:>9} {:>8}  gates",
            "scenario",
            "frames",
            "mean ms",
            "p95 ms",
            "max ms",
            "drop %",
            "cpu %",
            "priv MiB",
            "wall s"
        );
        for s in &self.scenarios {
            let gates: Vec<String> = s
                .gates
                .iter()
                .map(|g| format!("{} {:?}", g.id, g.result).to_lowercase())
                .collect();
            let _ = writeln!(
                out,
                "{:<16} {:>7} {:>8} {:>8} {:>8} {:>7} {:>7} {:>9} {:>8}  {}",
                s.id,
                s.frames,
                number(s.frame_mean_ms),
                number(s.frame_p95_ms),
                number(s.frame_max_ms),
                number(s.dropped_pct),
                number(s.cpu_pct),
                number(s.private_mb),
                number(s.wall_s),
                gates.join(", ")
            );
            if let Some(error) = &s.error {
                let _ = writeln!(out, "{:<16} error: {error}", "");
            }
            for d in s.digests.iter().filter(|d| !d.ok) {
                let _ = writeln!(
                    out,
                    "{:<16} screen of {} differs from the VPS reference ({} vs {})",
                    "",
                    d.workload,
                    d.actual.as_deref().unwrap_or("none"),
                    d.expected
                );
            }
        }
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "Manual items (see specs/001-gpui-terminal-view/quickstart.md):"
        );
        for item in &self.verdict.manual {
            let _ = writeln!(out, "  {item}: {}", manual_hint(item));
        }
        let _ = writeln!(out);
        let m = &self.machine;
        let _ = writeln!(
            out,
            "Machine: {} | {} | {} logical CPUs | GPU {} | {} Hz | scale {}",
            m.os.as_deref().unwrap_or("?"),
            m.cpu.as_deref().unwrap_or("?"),
            m.logical_cpus,
            m.gpu.as_deref().unwrap_or("?"),
            number(m.refresh_hz),
            number(m.scale)
        );
        let b = &self.build;
        let _ = writeln!(
            out,
            "Build: divider-desktop {} ({}) {} {} | {} → {}",
            b.version,
            b.git_sha.as_deref().unwrap_or("unknown sha"),
            b.profile,
            b.target,
            self.started,
            self.finished
        );
        out
    }
}

fn manual_hint(item: &str) -> &'static str {
    match item {
        "SC-002" => "time `type dump_100mb.vt` in Windows Terminal, re-run with --wt-dump-secs",
        "SC-003" => "keystroke echo latency on a remote pane — needs spec 002's client",
        "SC-008-visual" => "visual comparison checklist against Windows Terminal (quickstart §2)",
        "SC-009" => "glass after first frame and resize; opaque with transparency off",
        "SC-010" => "record the ADR-004 verdict in docs/decisions.md",
        _ => "",
    }
}

fn number(value: Option<f64>) -> String {
    value.map_or_else(|| "-".to_owned(), |v| format!("{v:.2}"))
}

/// `time` as RFC 3339 UTC with seconds, e.g. `2026-12-01T10:00:00Z`.
#[must_use]
pub fn rfc3339(time: SystemTime) -> String {
    let secs = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (y, mo, d) = civil_from_days(i64::try_from(secs / 86_400).unwrap_or(0));
    let rem = secs % 86_400;
    format!(
        "{y:04}-{mo:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// `time` as a file-name stamp, e.g. `20261201-100000`.
#[must_use]
pub fn file_stamp(time: SystemTime) -> String {
    rfc3339(time)
        .replace(['-', ':'], "")
        .replace('T', "-")
        .trim_end_matches('Z')
        .to_owned()
}

/// Howard Hinnant's days-from-civil inverse: days since 1970-01-01 → (year, month, day).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let m = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn gate(id: &str, result: Outcome) -> GateResult {
        GateResult {
            id: id.into(),
            metric: "frame_p95_ms".into(),
            op: "<=".into(),
            threshold: Some(13.9),
            value: Some(20.0),
            result,
            note: None,
        }
    }

    fn report(gates: Vec<GateResult>) -> Report {
        let scenarios = vec![ScenarioResult {
            id: "flood_dense".into(),
            frames: 100,
            gates,
            ..ScenarioResult::default()
        }];
        let verdict = Report::verdict(&scenarios, &["SC-003"]);
        Report {
            schema: 1,
            started: "s".into(),
            finished: "f".into(),
            build: Build::default(),
            machine: Machine::default(),
            glass: true,
            budget_ms: Budget {
                frame: 6.944,
                p95: 13.889,
            },
            scenarios,
            verdict,
        }
    }

    #[test]
    fn manual_gates_do_not_fail_the_verdict() {
        let r = report(vec![
            gate("SC-001", Outcome::Pass),
            gate("SC-002", Outcome::Manual),
        ]);
        assert_eq!(r.verdict.automated, Outcome::Pass);
        assert_eq!(r.exit_code(), 0);
        assert!(
            r.to_text()
                .starts_with("Divider benchmark: automated gates PASS")
        );
    }

    #[test]
    fn a_failed_or_invalid_gate_fails_and_is_named_with_value_and_threshold() {
        let r = report(vec![
            gate("SC-001", Outcome::Fail),
            gate("SC-005", Outcome::Invalid),
        ]);
        assert_eq!(r.verdict.automated, Outcome::Fail);
        assert_eq!(
            r.verdict.failed,
            ["SC-001 flood_dense", "SC-005 flood_dense"]
        );
        assert_eq!(r.exit_code(), 1);
        let text = r.to_text();
        assert!(
            text.starts_with("Divider benchmark: automated gates FAIL (2)"),
            "{text}"
        );
        assert!(
            text.contains("FAIL SC-001 in flood_dense: frame_p95_ms = 20.00 (threshold <= 13.90)"),
            "{text}"
        );
        assert!(text.contains("SC-003: keystroke echo latency"));
    }

    #[test]
    fn json_uses_null_for_unmeasured_values() {
        let json = report(vec![gate("SC-001", Outcome::Pass)])
            .to_json()
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(value["scenarios"][0]["cpu_pct"].is_null());
        assert_eq!(value["scenarios"][0]["gates"][0]["result"], "pass");
        assert_eq!(value["verdict"]["automated"], "pass");
    }

    #[test]
    fn timestamps() {
        assert_eq!(rfc3339(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        // 2026-12-01T10:00:00Z
        let t = UNIX_EPOCH + Duration::from_secs(1_796_119_200);
        assert_eq!(rfc3339(t), "2026-12-01T10:00:00Z");
        assert_eq!(file_stamp(t), "20261201-100000");
        // Leap day.
        let leap = UNIX_EPOCH + Duration::from_secs(1_709_164_800);
        assert_eq!(rfc3339(leap), "2024-02-29T00:00:00Z");
    }
}
