// SPDX-License-Identifier: GPL-3.0-or-later

//! A session's HiDPI scales (ADR-0159): the dp scale, host pixels per OS/2
//! pel, and the sp text scale on top of it for the system font.
//!
//! The desktop server fixes them when it starts (one scale per session):
//! `WARPINE_SCALE` / `WARPINE_TEXT_SCALE` when set, else SDL's content
//! scale of the display it starts on for dp, and 1 for sp. `Welcome` tells
//! every program of the session (in thousandths). An in-process desktop
//! chooses them the same way. The desktop is presented at the dp scale
//! (`set_active`): drawn in pels and scaled up by the renderer, with pointer
//! positions converted back to pels (ADR-0159 addendum, step 2a); text and
//! lines are not yet drawn in host pixels.

/// The dp scale's override.
pub const SCALE_ENV: &str = "WARPINE_SCALE";
/// The sp text scale's override.
pub const TEXT_SCALE_ENV: &str = "WARPINE_TEXT_SCALE";
/// The scales Warpine accepts (TODO(unverified): Warpine's bounds; below 1
/// a pel would be smaller than a host pixel).
pub const MIN_SCALE: f32 = 1.0;
pub const MAX_SCALE: f32 = 4.0;
/// How `Welcome` carries a scale: in thousandths.
const MILLI: f32 = 1000.0;

/// A session's dp and sp scales.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SessionScale {
    /// Host pixels per pel.
    pub dp: f32,
    /// The system font's further enlargement.
    pub sp: f32,
}

impl Default for SessionScale {
    fn default() -> Self { SessionScale { dp: 1.0, sp: 1.0 } }
}

/// A scale an environment variable gives: a number within the bounds.
fn parse(value: &str) -> Option<f32> {
    value.trim().parse::<f32>().ok().filter(|s| s.is_finite() && (MIN_SCALE..=MAX_SCALE).contains(s))
}

impl SessionScale {
    /// The session's scales: the overrides when they hold a scale (another
    /// value is ignored, with a warning), else `display`'s content scale
    /// (clamped to the bounds) for dp and 1 for sp.
    pub fn choose(display: Option<f32>, scale_env: Option<&str>, text_env: Option<&str>) -> SessionScale {
        let given = |name: &str, v: Option<&str>| v.and_then(|v| {
            let s = parse(v);
            if s.is_none() { log::warn!("{name}={v} is not a scale from {MIN_SCALE} to {MAX_SCALE}; ignored"); }
            s
        });
        let from_display = display.filter(|s| s.is_finite() && *s > 0.0).map(|s| s.clamp(MIN_SCALE, MAX_SCALE));
        SessionScale {
            dp: given(SCALE_ENV, scale_env).or(from_display).unwrap_or(1.0),
            sp: given(TEXT_SCALE_ENV, text_env).unwrap_or(1.0),
        }
    }

    /// The session's scales from this process's environment and `display`.
    pub fn from_env(display: Option<f32>) -> SessionScale {
        let var = |n: &str| std::env::var(n).ok();
        SessionScale::choose(display, var(SCALE_ENV).as_deref(), var(TEXT_SCALE_ENV).as_deref())
    }

    /// Both scales in thousandths, as `Welcome` carries them.
    pub fn to_milli(self) -> (u32, u32) {
        ((self.dp * MILLI).round() as u32, (self.sp * MILLI).round() as u32)
    }

    /// Scales from `Welcome`'s thousandths; `None` outside the bounds.
    pub fn from_milli(dp: u32, sp: u32) -> Option<SessionScale> {
        let ok = |m: u32| { let s = m as f32 / MILLI; (MIN_SCALE..=MAX_SCALE).contains(&s).then_some(s) };
        Some(SessionScale { dp: ok(dp)?, sp: ok(sp)? })
    }
}

/// This process's session scales, once chosen (`set_active`); 1 before.
static ACTIVE_DP_MILLI: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1000);
static ACTIVE_SP_MILLI: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1000);

/// The scale this process presents the desktop at (step 2a of ADR-0159's
/// plan, addendum 2026-12-05): set once by the desktop server, or by an
/// in-process desktop, before its window is made.
pub fn set_active(scale: SessionScale) {
    let (dp, sp) = scale.to_milli();
    ACTIVE_DP_MILLI.store(dp, std::sync::atomic::Ordering::Relaxed);
    ACTIVE_SP_MILLI.store(sp, std::sync::atomic::Ordering::Relaxed);
}

/// The scales this process chose (`set_active`).
pub fn active() -> SessionScale {
    let load = |a: &std::sync::atomic::AtomicU32| a.load(std::sync::atomic::Ordering::Relaxed);
    SessionScale::from_milli(load(&ACTIVE_DP_MILLI), load(&ACTIVE_SP_MILLI)).unwrap_or_default()
}

/// The dp scale this process presents the desktop at.
pub fn active_dp() -> f32 {
    ACTIVE_DP_MILLI.load(std::sync::atomic::Ordering::Relaxed) as f32 / MILLI
}

/// A desktop of `w` × `h` pels as host pixels at `dp`, at least 1 each.
pub fn to_host(w: u32, h: u32, dp: f32) -> (u32, u32) {
    (((w as f32 * dp).round() as u32).max(1), ((h as f32 * dp).round() as u32).max(1))
}

/// Host pixels `w` × `h` as pels at `dp`, at least 1 each.
pub fn to_pels(w: u32, h: u32, dp: f32) -> (u32, u32) {
    (((w as f32 / dp).round() as u32).max(1), ((h as f32 / dp).round() as u32).max(1))
}

/// Window points per pel at `dp` on a window whose points are `density`
/// host pixels each (SDL's pixel density: 2 on a 2x Wayland or macOS
/// display, where the system enlarges a low-density window itself; 1 on
/// X11). A window's size, pointer warps and the input method's rectangle
/// are in points (code review 2026-12-05: sizing in host pixels scaled the
/// desktop twice where the system also scales).
pub fn points_per_pel(dp: f32, density: f32) -> f32 {
    if density.is_finite() && density > 0.0 { dp / density } else { dp }
}

/// Whether `dp` is a whole number: pels then scale up sharply (nearest),
/// else smoothly (linear).
pub fn is_whole(dp: f32) -> bool {
    (dp - dp.round()).abs() < 1e-3
}

#[cfg(test)]
mod tests {
    /// Sizes go to host pixels and back; whole scales are told apart.
    #[test]
    fn sizes_scale_between_pels_and_host_pixels() {
        use super::{is_whole, to_host, to_pels};
        assert_eq!(to_host(640, 480, 1.0), (640, 480));
        assert_eq!(to_host(640, 480, 2.0), (1280, 960));
        assert_eq!(to_host(640, 480, 1.5), (960, 720));
        assert_eq!(to_pels(960, 720, 1.5), (640, 480));
        assert_eq!(to_pels(1, 1, 4.0), (1, 1), "never 0");
        assert!(is_whole(1.0) && is_whole(2.0) && !is_whole(1.5) && !is_whole(1.25));
    }

    /// A window's points: pels at the scale, divided by the pixels a point
    /// holds, so a desktop is not enlarged twice where the system scales.
    #[test]
    fn window_points_follow_the_pixel_density() {
        use super::{points_per_pel, to_host, to_pels};
        assert_eq!(points_per_pel(2.0, 2.0), 1.0, "Wayland 2x: the system enlarges, points stay pels");
        assert_eq!(points_per_pel(2.0, 1.0), 2.0, "X11 at 2x: points are pixels");
        assert_eq!(points_per_pel(1.0, 2.0), 0.5, "scale 1 forced on a 2x display");
        assert_eq!(points_per_pel(1.5, 0.0), 1.5, "an unknown density counts as 1");
        // A 1024 x 768 desktop at 2x on a 2x display: 1024 x 768 points, and back.
        let k = points_per_pel(2.0, 2.0);
        assert_eq!(to_host(1024, 768, k), (1024, 768));
        assert_eq!(to_pels(2048, 1536, points_per_pel(2.0, 1.0)), (1024, 768));
    }

    use super::*;

    /// The overrides win; else the display's content scale (clamped) for
    /// dp, 1 for sp; a value that is no scale is ignored.
    #[test]
    fn scales_come_from_the_overrides_or_the_display() {
        assert_eq!(SessionScale::choose(None, None, None), SessionScale::default());
        assert_eq!(SessionScale::choose(Some(1.5), None, None), SessionScale { dp: 1.5, sp: 1.0 });
        assert_eq!(SessionScale::choose(Some(2.0), Some("1.25"), Some(" 1.5 ")), SessionScale { dp: 1.25, sp: 1.5 });
        assert_eq!(SessionScale::choose(Some(9.0), None, None).dp, MAX_SCALE, "clamped");
        assert_eq!(SessionScale::choose(Some(0.5), None, None).dp, MIN_SCALE, "clamped");
        assert_eq!(SessionScale::choose(Some(f32::NAN), None, None).dp, 1.0);
        for bad in ["0", "0.9", "4.5", "x", "NaN", "inf", ""] {
            assert_eq!(SessionScale::choose(Some(2.0), Some(bad), Some(bad)), SessionScale { dp: 2.0, sp: 1.0 }, "{bad:?}");
        }
    }

    /// `Welcome` carries thousandths, checked on the way in.
    #[test]
    fn scales_travel_in_thousandths() {
        let s = SessionScale { dp: 1.75, sp: 1.25 };
        assert_eq!(s.to_milli(), (1750, 1250));
        assert_eq!(SessionScale::from_milli(1750, 1250), Some(s));
        assert_eq!(SessionScale::from_milli(999, 1000), None);
        assert_eq!(SessionScale::from_milli(1000, 4001), None);
        assert_eq!(SessionScale::from_milli(u32::MAX, 1000), None);
    }
}
