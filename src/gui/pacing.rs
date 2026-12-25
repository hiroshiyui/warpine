// SPDX-License-Identifier: GPL-3.0-or-later

//! Frame pacing: when the desktop is composed, and when a program's
//! renderer sends its changes (ADR-0052 addendum).
//!
//! Both follow the display's frame period (its refresh rate, which the
//! desktop server reads and tells its clients in `Welcome`), on fixed
//! deadlines: a steady animation keeps the display's rhythm instead of
//! drifting by each frame's own duration (a frame "16 ms after the last one
//! finished" came out every 20 ms, a 60-Hz display showing every sixth
//! picture twice).

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// The frame period when the display's refresh rate is unknown (60 Hz).
pub const DEFAULT_FRAME_PERIOD: Duration = Duration::from_nanos(16_666_667);
/// The frame period's bounds: refresh rates outside 30–240 Hz are taken as
/// these.
pub const MIN_FRAME_PERIOD: Duration = Duration::from_nanos(4_166_667);
pub const MAX_FRAME_PERIOD: Duration = Duration::from_nanos(33_333_333);

/// The frame period of a display refreshing at `hz` (None or nonsense:
/// the default).
pub fn frame_period(hz: Option<f32>) -> Duration {
    match hz.filter(|h| h.is_finite() && *h > 0.0) {
        Some(h) => Duration::from_secs_f64(1.0 / f64::from(h)).clamp(MIN_FRAME_PERIOD, MAX_FRAME_PERIOD),
        None => DEFAULT_FRAME_PERIOD,
    }
}

/// A frame period as `Welcome` carries it, in nanoseconds.
pub fn period_ns(period: Duration) -> u32 {
    u32::try_from(period.as_nanos()).unwrap_or(u32::MAX)
}

/// A frame period from `Welcome`'s nanoseconds, within the bounds.
pub fn period_from_ns(ns: u32) -> Duration {
    Duration::from_nanos(u64::from(ns)).clamp(MIN_FRAME_PERIOD, MAX_FRAME_PERIOD)
}

/// The period of the desktop this process shows its windows on.
static SHOWN_NS: AtomicU32 = AtomicU32::new(16_666_667);

pub fn set_shown_period(period: Duration) { SHOWN_NS.store(period_ns(period), Ordering::Relaxed); }

/// The frame period of the desktop this process's windows are on, for what
/// a program shows picture by picture; the default until it is known.
pub fn shown_period() -> Duration { period_from_ns(SHOWN_NS.load(Ordering::Relaxed)) }

/// The deadline of the frame after one made at `now` whose deadline was
/// `due`: a period after `due`, so steady frames keep the display's rhythm;
/// a period after `now` when that is already past (after an idle spell, the
/// next change goes out at once and pacing starts again from it).
pub fn next_deadline(due: Instant, now: Instant, period: Duration) -> Instant {
    let next = due + period;
    if next > now { next } else { now + period }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periods_follow_the_refresh_rate_within_bounds() {
        assert_eq!(frame_period(Some(60.0)), Duration::from_secs_f64(1.0 / 60.0));
        assert_eq!(frame_period(Some(144.0)), Duration::from_secs_f64(1.0 / 144.0));
        assert_eq!(frame_period(None), DEFAULT_FRAME_PERIOD);
        assert_eq!(frame_period(Some(0.0)), DEFAULT_FRAME_PERIOD);
        assert_eq!(frame_period(Some(f32::NAN)), DEFAULT_FRAME_PERIOD);
        assert_eq!(frame_period(Some(1000.0)), MIN_FRAME_PERIOD);
        assert_eq!(frame_period(Some(10.0)), MAX_FRAME_PERIOD);
        assert_eq!(period_from_ns(period_ns(DEFAULT_FRAME_PERIOD)), DEFAULT_FRAME_PERIOD);
        assert_eq!(period_from_ns(0), MIN_FRAME_PERIOD);
        assert_eq!(period_from_ns(u32::MAX), MAX_FRAME_PERIOD);
    }

    /// Steady frames keep the rhythm, whatever each one takes; after an
    /// idle spell pacing restarts from the frame that ends it.
    #[test]
    fn deadlines_keep_the_rhythm_and_restart_after_idle() {
        let p = Duration::from_millis(16);
        let t0 = Instant::now();
        // A frame due at t0 that finishes 3 ms late: the next is due at
        // t0 + 16, not t0 + 19.
        assert_eq!(next_deadline(t0, t0 + Duration::from_millis(3), p), t0 + p);
        // A second later (idle): due a period after now.
        let late = t0 + Duration::from_secs(1);
        assert_eq!(next_deadline(t0, late, p), late + p);
    }
}
