// SPDX-License-Identifier: GPL-3.0-or-later

//! Timing statistics for the PM GUI loop.
//!
//! The renderer records every loop iteration and every composite; every
//! [`REPORT_INTERVAL`] it logs one summary line at debug level (enable with
//! `RUST_LOG=warpine::gui=debug`). The numbers are what the graphics
//! performance work in `doc/TODOs.md` is measured against.
//!
//! For smoothness (`ci/measure_smoothness.sh`), it also records:
//! - the interval between presents while something changes on screen, with
//!   its percentiles and the refreshes it missed (an interval longer than
//!   1.5 display frames);
//! - the latency from an input event to the next present.

use std::time::{Duration, Instant};

/// How often a summary is produced.
pub const REPORT_INTERVAL: Duration = Duration::from_secs(5);

/// A gap between two presents longer than this ends an animation: the
/// screen was idle, not late, and the gap is not a frame interval. Three
/// frames at 60 Hz: a frame two refreshes late still counts as missed, a
/// key typed every 80 ms does not make an animation.
const ACTIVE_GAP: Duration = Duration::from_millis(50);

/// Most intervals and latencies kept per report (a 5-s report at 240 Hz
/// has 1200).
const MAX_SAMPLES: usize = 4096;

/// The `pct` percentile (0–100) of `samples`, sorted in place; zero for
/// none.
fn percentile(samples: &mut [Duration], pct: usize) -> Duration {
    if samples.is_empty() { return Duration::ZERO; }
    samples.sort_unstable();
    samples[((samples.len() - 1) * pct.min(100)) / 100]
}

/// Counters for one reporting interval.
pub struct FrameStats {
    window_start: Instant,
    iterations: u32,
    composites: u32,
    composite_total: Duration,
    composite_max: Duration,
    present_total: Duration,
    /// Sum over composites of the redrawn fraction of the desktop.
    damaged_total: f64,
    /// The display's frame period, when known (from its refresh rate).
    refresh: Option<Duration>,
    /// The last present, across reports.
    last_present: Option<Instant>,
    /// Intervals between presents of an animation.
    intervals: Vec<Duration>,
    /// The first input event not yet followed by a present.
    pending_input: Option<Instant>,
    /// Input-to-present latencies.
    latencies: Vec<Duration>,
}

impl FrameStats {
    pub fn new(now: Instant) -> Self {
        FrameStats {
            window_start: now,
            iterations: 0,
            composites: 0,
            composite_total: Duration::ZERO,
            composite_max: Duration::ZERO,
            present_total: Duration::ZERO,
            damaged_total: 0.0,
            refresh: None,
            last_present: None,
            intervals: Vec::new(),
            pending_input: None,
            latencies: Vec::new(),
        }
    }

    /// The display's refresh rate in Hz (0 or unknown: `None`), for the
    /// missed-refresh count.
    pub fn set_refresh_rate(&mut self, hz: Option<f32>) {
        self.refresh = hz.filter(|h| h.is_finite() && *h > 0.0).map(|h| Duration::from_secs_f64(1.0 / f64::from(h)));
    }

    /// An input event arrived at `now`; the next present ends its latency.
    pub fn record_input(&mut self, now: Instant) {
        self.pending_input.get_or_insert(now);
    }

    /// A present at `now`: an interval when the last one was recent, and
    /// the latency of the input waiting for it.
    pub fn record_present(&mut self, now: Instant) {
        if let Some(last) = self.last_present {
            let gap = now.saturating_duration_since(last);
            if gap <= ACTIVE_GAP && self.intervals.len() < MAX_SAMPLES {
                self.intervals.push(gap);
            }
        }
        self.last_present = Some(now);
        if let Some(t) = self.pending_input.take() && self.latencies.len() < MAX_SAMPLES {
            self.latencies.push(now.saturating_duration_since(t));
        }
    }

    /// One pass of the GUI loop (drain messages, poll input, wait).
    pub fn record_iteration(&mut self) {
        self.iterations += 1;
    }

    /// One composite: `total` covers the whole composite including
    /// `present`, the upload of the desktop buffer and the present itself;
    /// `damaged` is the fraction of the desktop redrawn (0.0–1.0).
    pub fn record_composite(&mut self, total: Duration, present: Duration, damaged: f64) {
        self.composites += 1;
        self.damaged_total += damaged;
        self.composite_total += total;
        self.composite_max = self.composite_max.max(total);
        self.present_total += present;
    }

    /// The summary for the interval that ended at `now`, if it has ended;
    /// the counters then start a new interval.
    pub fn take_report(&mut self, now: Instant) -> Option<String> {
        let elapsed = now.saturating_duration_since(self.window_start);
        if elapsed < REPORT_INTERVAL {
            return None;
        }
        let secs = elapsed.as_secs_f64();
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let avg = |d: Duration| if self.composites == 0 { 0.0 } else { ms(d) / self.composites as f64 };
        let mut report = format!(
            "{secs:.1} s: {} loop iterations ({:.0}/s), {} composites ({:.0}/s), \
             composite avg {:.2} ms max {:.2} ms, of which present avg {:.2} ms; \
             avg {:.0}% of the desktop redrawn",
            self.iterations, self.iterations as f64 / secs,
            self.composites, self.composites as f64 / secs,
            avg(self.composite_total), ms(self.composite_max), avg(self.present_total),
            if self.composites == 0 { 0.0 } else { 100.0 * self.damaged_total / self.composites as f64 });
        if !self.intervals.is_empty() {
            let missed = self.refresh.map_or(0, |r| {
                self.intervals.iter().filter(|i| i.as_secs_f64() > r.as_secs_f64() * 1.5).count()
            });
            let n = self.intervals.len();
            let refresh = self.refresh.map_or("unknown".into(), |r| format!("{:.2} ms", ms(r)));
            report += &format!(
                "; frame intervals ({n}) p50 {:.2} ms p95 {:.2} ms p99 {:.2} ms max {:.2} ms, \
                 {missed} missed refreshes (frame {refresh})",
                ms(percentile(&mut self.intervals, 50)), ms(percentile(&mut self.intervals, 95)),
                ms(percentile(&mut self.intervals, 99)), ms(percentile(&mut self.intervals, 100)));
        }
        if !self.latencies.is_empty() {
            report += &format!("; input to present ({}) p50 {:.2} ms p95 {:.2} ms max {:.2} ms",
                self.latencies.len(), ms(percentile(&mut self.latencies, 50)),
                ms(percentile(&mut self.latencies, 95)), ms(percentile(&mut self.latencies, 100)));
        }
        // A new interval: the counters and samples start again; the last
        // present, a waiting input and the refresh rate carry over.
        *self = FrameStats { refresh: self.refresh, last_present: self.last_present,
                             pending_input: self.pending_input, ..FrameStats::new(now) };
        Some(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_report_before_the_interval_ends() {
        let t0 = Instant::now();
        let mut stats = FrameStats::new(t0);
        stats.record_iteration();
        assert!(stats.take_report(t0 + REPORT_INTERVAL / 2).is_none());
    }

    #[test]
    fn report_summarises_the_interval_and_resets() {
        let t0 = Instant::now();
        let mut stats = FrameStats::new(t0);
        for _ in 0..10 { stats.record_iteration(); }
        stats.record_composite(Duration::from_millis(2), Duration::from_millis(1), 1.0);
        stats.record_composite(Duration::from_millis(4), Duration::from_millis(1), 0.5);
        let report = stats.take_report(t0 + REPORT_INTERVAL).expect("interval has ended");
        assert!(report.contains("10 loop iterations (2/s)"), "{report}");
        assert!(report.contains("2 composites"), "{report}");
        assert!(report.contains("composite avg 3.00 ms max 4.00 ms"), "{report}");
        assert!(report.contains("present avg 1.00 ms"), "{report}");
        assert!(report.contains("avg 75% of the desktop redrawn"), "{report}");

        // A new interval starts empty.
        let t1 = t0 + REPORT_INTERVAL * 2;
        let report = stats.take_report(t1).expect("second interval has ended");
        assert!(report.contains(" 0 loop iterations") && report.contains(" 0 composites"), "{report}");
        assert!(report.contains("composite avg 0.00 ms"), "{report}");
    }

    /// Smoothness: intervals between presents of an animation, their
    /// percentiles and the refreshes they missed, and input-to-present
    /// latency; an idle gap is not an interval.
    #[test]
    fn frame_intervals_missed_refreshes_and_input_latency() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut stats = FrameStats::new(t0);
        stats.set_refresh_rate(Some(60.0));
        // 10 presents 16 ms apart, one 40 ms late (two refreshes missed
        // count as one late interval), then an idle second, then one more.
        let mut t = t0;
        for gap in [16, 16, 16, 40, 16, 16, 16, 16, 16] {
            stats.record_present(t);
            t += ms(gap);
        }
        stats.record_present(t);
        stats.record_input(t + ms(2));
        stats.record_input(t + ms(5));
        t += ms(1000);
        stats.record_present(t);
        let report = stats.take_report(t0 + REPORT_INTERVAL).expect("interval has ended");
        assert!(report.contains("frame intervals (9) p50 16.00 ms"), "{report}");
        assert!(report.contains("max 40.00 ms, 1 missed refreshes (frame 16.67 ms)"), "{report}");
        assert!(report.contains("input to present (1) p50 998.00 ms"), "the first waiting input: {report}");
        // The next report starts empty but keeps the last present.
        stats.record_present(t + ms(16));
        let report = stats.take_report(t0 + REPORT_INTERVAL * 2).unwrap();
        assert!(report.contains("frame intervals (1) p50 16.00 ms"), "{report}");
        assert!(!report.contains("input to present"), "{report}");
    }
}
