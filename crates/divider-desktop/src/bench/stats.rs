//! Frame and CPU statistics for the benchmark (research.md R5, R6).

use std::time::Duration;

use serde::Serialize;

/// One frame at 144 Hz: the budget the owner fixed (6.944 ms).
pub const FRAME_BUDGET: Duration = Duration::from_nanos(1_000_000_000 / 144);

/// Summary of a run's frame times.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct FrameStats {
    pub frames: usize,
    pub mean_ms: f64,
    /// Nearest-rank 95th percentile.
    pub p95_ms: f64,
    pub max_ms: f64,
    /// Refreshes missed at `budget`: Σ max(0, ⌈t / budget⌉ − 1).
    pub dropped: u64,
    /// `dropped` as a share of frames + dropped, in percent.
    pub dropped_pct: f64,
}

/// Statistics over `times` (main-thread work per frame) judged against `budget`; `None`
/// without frames.
#[must_use]
pub fn frame_stats(times: &[Duration], budget: Duration) -> Option<FrameStats> {
    if times.is_empty() || budget.is_zero() {
        return None;
    }
    let mut sorted: Vec<Duration> = times.to_vec();
    sorted.sort_unstable();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let n = sorted.len();
    let total: Duration = sorted.iter().sum();
    // Nearest rank: the smallest value with at least 95% of samples at or below it.
    let rank = (n * 95).div_ceil(100).max(1);
    let dropped: u64 = sorted
        .iter()
        .map(|t| {
            let refreshes = t.as_nanos().div_ceil(budget.as_nanos()).max(1);
            u64::try_from(refreshes - 1).unwrap_or(u64::MAX)
        })
        .sum();
    #[allow(clippy::cast_precision_loss)]
    let stats = FrameStats {
        frames: n,
        mean_ms: ms(total) / n as f64,
        p95_ms: ms(sorted[rank - 1]),
        max_ms: ms(sorted[n - 1]),
        dropped,
        dropped_pct: dropped as f64 * 100.0 / (n as f64 + dropped as f64),
    };
    Some(stats)
}

/// CPU use over `wall`: (share of the whole machine, share of one core), in percent.
#[must_use]
pub fn cpu_percent(cpu: Duration, wall: Duration, logical_cpus: u32) -> Option<(f64, f64)> {
    if wall.is_zero() || logical_cpus == 0 {
        return None;
    }
    let core = cpu.as_secs_f64() / wall.as_secs_f64() * 100.0;
    Some((core / f64::from(logical_cpus), core))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(values: &[u64]) -> Vec<Duration> {
        values.iter().map(|v| Duration::from_millis(*v)).collect()
    }

    #[test]
    fn the_budget_is_one_frame_at_144_hz() {
        assert_eq!(FRAME_BUDGET.as_nanos(), 6_944_444);
    }

    #[test]
    fn mean_p95_and_max() {
        // 1..=100 ms: mean 50.5, nearest-rank P95 = 95.
        let times: Vec<u64> = (1..=100).collect();
        let stats = frame_stats(&ms(&times), Duration::from_millis(1000)).unwrap();
        assert_eq!(stats.frames, 100);
        assert!((stats.mean_ms - 50.5).abs() < 1e-9);
        assert!((stats.p95_ms - 95.0).abs() < 1e-9);
        assert!((stats.max_ms - 100.0).abs() < 1e-9);
        assert_eq!(stats.dropped, 0);
    }

    #[test]
    fn p95_of_few_samples_is_the_top_one() {
        let stats = frame_stats(&ms(&[1, 2, 3]), FRAME_BUDGET).unwrap();
        assert!((stats.p95_ms - 3.0).abs() < 1e-9);
        let stats = frame_stats(&ms(&[4]), FRAME_BUDGET).unwrap();
        assert!((stats.p95_ms - 4.0).abs() < 1e-9);
    }

    #[test]
    fn dropped_refreshes_count_whole_budgets_missed() {
        let budget = Duration::from_millis(10);
        // 5 ms: none; 10 ms: exactly one budget, none; 11 ms: one missed; 35 ms: three missed.
        let stats = frame_stats(&ms(&[5, 10, 11, 35]), budget).unwrap();
        assert_eq!(stats.dropped, 4);
        assert!(
            (stats.dropped_pct - 50.0).abs() < 1e-9,
            "{}",
            stats.dropped_pct
        );
    }

    #[test]
    fn no_frames_no_stats() {
        assert_eq!(frame_stats(&[], FRAME_BUDGET), None);
    }

    #[test]
    fn cpu_share_of_machine_and_core() {
        let (machine, core) =
            cpu_percent(Duration::from_millis(500), Duration::from_secs(10), 8).unwrap();
        assert!((core - 5.0).abs() < 1e-9);
        assert!((machine - 0.625).abs() < 1e-9);
        assert_eq!(cpu_percent(Duration::ZERO, Duration::ZERO, 8), None);
    }
}
