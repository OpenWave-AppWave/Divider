//! Runs the benchmark scenarios in the window and writes the report (T022).

use std::fs::File;
use std::io::{BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use gpui_kit::profiler::{FrameEvent, FrameTimingCollector, set_trace_enabled};
use gpui_kit::*;

use crate::bench::report::{
    Budget, Build, DigestCheck, MB, Machine, Report, ScenarioResult, file_stamp, rfc3339,
};
use crate::bench::stats::{FRAME_BUDGET, cpu_percent, frame_stats};
use std::sync::{Arc, Mutex};

use crate::bench::{
    ECHO_SCENARIO, Layout, SCENARIO_TIMEOUT, Scenario, budget_ms, evaluate, manual_items, select,
};
use crate::cli::BenchOptions;
use crate::replay::{Recording, ReplaySource};
use crate::terminal::TerminalStatus;
use crate::terminal::headless::screen_digest;
use crate::ui::pane::TerminalPane;
use crate::ui::platform;
use crate::ui::theme::Pryzmat;
use crate::ui::workspace::Workspace;
use crate::workloads::{Entry, Manifest, fnv64, hex, spec};

/// Settling time after panes are created, before measuring starts.
const SETTLE: Duration = Duration::from_millis(500);
const TICK: Duration = Duration::from_millis(100);

/// Starts the benchmark on the window's executor; exits the process with the contract code.
pub fn start(
    workspace: Entity<Workspace>,
    options: BenchOptions,
    remote: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_default();
    let workloads = options
        .workloads
        .clone()
        .unwrap_or_else(|| exe_dir.join("workloads"));
    let out = options
        .out
        .clone()
        .unwrap_or_else(|| exe_dir.join("bench-results"));
    window
        .spawn(cx, async move |cx| {
            let code = run(&workspace, &options, &workloads, &out, cx).await;
            std::process::exit(code);
        })
        .detach();
}

async fn run(
    workspace: &Entity<Workspace>,
    options: &BenchOptions,
    remote: Option<&str>,
    workloads: &Path,
    out: &Path,
    cx: &mut AsyncWindowContext,
) -> i32 {
    let started = SystemTime::now();
    let fail = |why: String| {
        let _ = std::fs::create_dir_all(out);
        let _ = std::fs::write(out.join("bench-error.txt"), format!("{why}\n"));
        2
    };
    let manifest = match Manifest::read(&workloads.join("manifest.json")) {
        Ok(manifest) => manifest,
        Err(error) => {
            return fail(format!(
                "cannot read {}: {error}",
                workloads.join("manifest.json").display()
            ));
        }
    };
    let scenarios = match select(&options.only) {
        Ok(scenarios) => scenarios,
        Err(unknown) => return fail(format!("unknown scenario ids: {}", unknown.join(", "))),
    };
    set_trace_enabled(true);
    let mut refresh = None;
    let mut results = Vec::new();
    for scenario in scenarios {
        let mut result =
            run_scenario(scenario, workspace, &manifest, workloads, &mut refresh, cx).await;
        result.gates = evaluate(scenario, &result, options.wt_dump_secs);
        results.push(result);
    }
    if let Some(host) = remote {
        let mut result = run_echo(host, workspace, cx).await;
        result.gates = evaluate(&ECHO_SCENARIO, &result, options.wt_dump_secs);
        results.push(result);
    }
    let glass = cx.update(|_, cx| Pryzmat::get(cx).glass).unwrap_or(false);
    let scale = cx.update(|window, _| f64::from(window.scale_factor())).ok();
    let (frame, p95) = budget_ms();
    let manual = manual_items(options.wt_dump_secs, remote.is_some());
    let report = Report {
        schema: 1,
        started: rfc3339(started),
        finished: rfc3339(SystemTime::now()),
        build: Build {
            version: env!("CARGO_PKG_VERSION").into(),
            git_sha: option_env!("DIVIDER_GIT_SHA").map(str::to_owned),
            profile: if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            }
            .into(),
            target: format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
        },
        machine: Machine {
            os: platform::os_description(),
            cpu: platform::cpu_name(),
            logical_cpus: logical_cpus(),
            gpu: None,
            refresh_hz: refresh.map(|r: Duration| 1.0 / r.as_secs_f64()),
            scale,
        },
        glass,
        budget_ms: Budget { frame, p95 },
        verdict: Report::verdict(&results, &manual),
        scenarios: results,
    };
    match write_report(&report, out, started) {
        Ok(()) => report.exit_code(),
        Err(error) => fail(format!(
            "cannot write the report to {}: {error}",
            out.display()
        )),
    }
}

fn logical_cpus() -> u32 {
    std::thread::available_parallelism().map_or(1, |n| u32::try_from(n.get()).unwrap_or(u32::MAX))
}

fn write_report(report: &Report, out: &Path, started: SystemTime) -> std::io::Result<()> {
    std::fs::create_dir_all(out)?;
    let base = out.join(format!("bench-{}", file_stamp(started)));
    let json = report.to_json().map_err(std::io::Error::other)?;
    std::fs::write(base.with_extension("json"), json + "\n")?;
    std::fs::write(base.with_extension("txt"), report.to_text())
}

/// The file of workload `name`, checked against the manifest; the dump is generated here
/// when it is missing.
fn workload_file(manifest: &Manifest, dir: &Path, name: &str) -> Result<(PathBuf, Entry), String> {
    let entry = manifest
        .entry(name)
        .ok_or_else(|| format!("workload {name} is not in the manifest"))?
        .clone();
    let path = dir.join(&entry.file);
    if !path.exists() && !entry.shipped {
        let spec = spec(name).ok_or_else(|| format!("no generator for {name}"))?;
        let mut file = BufWriter::new(File::create(&path).map_err(|e| e.to_string())?);
        spec.generate(&mut file).map_err(|e| e.to_string())?;
        file.flush().map_err(|e| e.to_string())?;
    }
    let file = File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (hash, _) = fnv64(file).map_err(|e| e.to_string())?;
    if hex(hash) != entry.fnv64 {
        return Err(format!(
            "{} does not match the manifest checksum",
            path.display()
        ));
    }
    Ok((path, entry))
}

/// An idle pane: one line of text, then the source ends.
fn idle_source(index: usize) -> ReplaySource {
    let text = format!("idle pane {index}\r\n").into_bytes();
    ReplaySource::new(Recording::Timed(vec![(Duration::ZERO, text)].into()))
}

async fn run_scenario(
    scenario: &Scenario,
    workspace: &Entity<Workspace>,
    manifest: &Manifest,
    dir: &Path,
    refresh: &mut Option<Duration>,
    cx: &mut AsyncWindowContext,
) -> ScenarioResult {
    let mut result = ScenarioResult {
        id: scenario.id.into(),
        ..ScenarioResult::default()
    };
    // Which panes to build: (source, fixed grid, label) per pane, and the grid columns.
    let mut plan: Vec<(ReplaySource, (u16, u16), String)> = Vec::new();
    let mut columns = 1;
    let mut checked: Vec<(usize, Entry)> = Vec::new();
    let mut wait_for: Vec<usize> = Vec::new();
    let mut duration = None;
    let mut bytes = 0u64;
    let prepared: Result<(), String> = (|| {
        match scenario.layout {
            Layout::Single { workload } | Layout::Fill { workload, .. } => {
                let (path, entry) = workload_file(manifest, dir, workload)?;
                let grid = (entry.grid[0], entry.grid[1]);
                let count = match scenario.layout {
                    Layout::Fill {
                        panes, columns: c, ..
                    } => {
                        columns = c;
                        panes
                    }
                    _ => 1,
                };
                for index in 0..count {
                    let recording = Recording::open(&path).map_err(|e| e.to_string())?;
                    plan.push((ReplaySource::new(recording), grid, workload.into()));
                    checked.push((index, entry.clone()));
                    wait_for.push(index);
                    bytes += entry.bytes;
                }
            }
            Layout::Grid {
                panes,
                columns: c,
                grid,
                streaming,
                workload,
                seconds,
            } => {
                columns = c;
                let (path, _) = workload_file(manifest, dir, workload)?;
                for index in 0..panes {
                    if index < streaming {
                        let recording = Recording::open(&path).map_err(|e| e.to_string())?;
                        let source =
                            ReplaySource::new(recording).repeat_for(Duration::from_secs(seconds));
                        plan.push((source, grid, workload.into()));
                        wait_for.push(index);
                    } else {
                        plan.push((idle_source(index), grid, "idle".into()));
                    }
                }
            }
            Layout::Idle { seconds } => duration = Some(Duration::from_secs(seconds)),
            Layout::Echo { .. } => return Err("the echo scenario needs --remote".into()),
        }
        Ok(())
    })();
    if let Err(error) = prepared {
        result.error = Some(error);
        return result;
    }
    // Idle reuses the panes on screen; with none (e.g. `--only idle20`) it builds 20 idle ones.
    let reuse = matches!(scenario.layout, Layout::Idle { .. })
        && cx
            .update(|_, cx| workspace.read(cx).panes().len() >= 20)
            .unwrap_or(false);
    if matches!(scenario.layout, Layout::Idle { .. }) && !reuse {
        columns = 5;
        plan = (0..20)
            .map(|i| (idle_source(i), (100, 30), "idle".into()))
            .collect();
    }
    if !plan.is_empty() {
        let built = cx.update(|window, cx| {
            let panes: Vec<_> = plan
                .into_iter()
                .map(|(source, grid, label)| {
                    cx.new(|cx| TerminalPane::replay(&label, source, Some(grid), window, cx))
                })
                .collect();
            workspace.update(cx, |ws, cx| ws.set_grid(panes, columns, window, cx));
        });
        if built.is_err() {
            result.error = Some("the window closed".into());
            return result;
        }
    }
    let mut collector = FrameTimingCollector::new();
    let cpu_start = platform::process_cpu_time();
    let start = Instant::now();
    cx.background_executor().timer(SETTLE).await;
    let mut events = collector.collect_unseen();
    let mut timed_out = false;
    loop {
        cx.background_executor().timer(TICK).await;
        events.extend(collector.collect_unseen());
        let elapsed = start.elapsed();
        if let Some(duration) = duration {
            if elapsed >= duration {
                break;
            }
            continue;
        }
        let done = cx
            .update(|_, cx| {
                let panes = workspace.read(cx).panes();
                wait_for.iter().all(|i| {
                    panes.get(*i).is_none_or(|pane| {
                        matches!(
                            pane.read(cx).terminal().read(cx).status(),
                            TerminalStatus::Exited(_) | TerminalStatus::Failed(_)
                        )
                    })
                })
            })
            .unwrap_or(true);
        if done {
            break;
        }
        if elapsed >= SCENARIO_TIMEOUT {
            timed_out = true;
            break;
        }
    }
    let wall = start.elapsed();
    // One more frame so the final screen is painted and measured.
    cx.background_executor().timer(TICK).await;
    events.extend(collector.collect_unseen());

    // Frame time = draw + the present that follows it (research.md R5).
    let mut times = Vec::new();
    let mut pending: Option<Duration> = None;
    for event in &events {
        match event {
            FrameEvent::Draw(draw) => {
                if let Some(t) = pending.take() {
                    times.push(t);
                }
                pending = Some(draw.draw_duration());
                if draw.refresh_interval.is_some() {
                    *refresh = draw.refresh_interval;
                }
            }
            FrameEvent::Present(present) => {
                if let Some(t) = pending.take() {
                    times.push(t + present.present_duration());
                }
            }
        }
    }
    times.extend(pending);
    if let Some(stats) = frame_stats(&times, FRAME_BUDGET) {
        result.frames = stats.frames;
        result.frame_mean_ms = Some(stats.mean_ms);
        result.frame_p95_ms = Some(stats.p95_ms);
        result.frame_max_ms = Some(stats.max_ms);
        result.dropped = Some(stats.dropped);
        result.dropped_pct = Some(stats.dropped_pct);
    }
    if let (Some(a), Some(b)) = (cpu_start, platform::process_cpu_time())
        && let Some((machine, core)) = cpu_percent(b.saturating_sub(a), wall, logical_cpus())
    {
        result.cpu_pct = Some(machine);
        result.cpu_core_pct = Some(core);
    }
    #[allow(clippy::cast_precision_loss)]
    {
        result.private_mb = platform::private_bytes().map(|b| b as f64 / MB);
        result.wall_s = Some(wall.as_secs_f64());
        if bytes > 0 {
            result.mb_per_s = Some(bytes as f64 / MB / wall.as_secs_f64().max(1e-9));
        }
    }
    let _ = cx.update(|_, cx| {
        let panes = workspace.read(cx).panes();
        for (index, entry) in &checked {
            let actual = panes
                .get(*index)
                .map(|pane| hex(screen_digest(pane.read(cx).terminal().read(cx).frame())));
            result.digests.push(DigestCheck {
                workload: entry.name.clone(),
                ok: actual.as_deref() == Some(entry.screen_digest.as_str()),
                expected: entry.screen_digest.clone(),
                actual,
            });
        }
        if matches!(scenario.layout, Layout::Fill { .. }) {
            result.scrollback_rows_min = panes
                .iter()
                .map(|pane| {
                    let scroll = pane.read(cx).terminal().read(cx).frame().scroll;
                    scroll.total_rows.saturating_sub(scroll.viewport_rows)
                })
                .min();
        }
    });
    if timed_out {
        result.error = Some(format!(
            "did not finish within {} s",
            SCENARIO_TIMEOUT.as_secs()
        ));
    }
    result
}
