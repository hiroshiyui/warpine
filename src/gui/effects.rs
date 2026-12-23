// SPDX-License-Identifier: GPL-3.0-or-later

//! Window effects (ADR-0216): what a window looks like at one moment of
//! its opening or closing. Everything here is a pure function of the clock it is
//! given, so tests step it; the compositors draw what it says.
//!
//! Only the picture moves. The program, the hit tests and the messages
//! know the window's final place from the start.
//!
//! Warpine's own (unverified): the durations, the easing, the scale an
//! effect starts from and the filter.

use std::time::{Duration, Instant};

use super::damage::Rect;

/// The off switch (`WARPINE_ANIMATIONS=off|on`, the setting
/// `desktop.animations`).
pub const ANIMATIONS_ENV: &str = "WARPINE_ANIMATIONS";
/// How long a window takes to open.
pub const OPEN: Duration = Duration::from_millis(180);
/// How long a closed window's picture takes to go.
pub const CLOSE: Duration = Duration::from_millis(150);
/// The size a window opens from and closes to, of its own.
const SMALL: f64 = 0.9;
/// A window drawn as without effects.
pub const OPAQUE: u32 = 255;

/// Whether windows are animated, by `value` of [`ANIMATIONS_ENV`]: unless
/// it says `off`.
pub fn enabled(value: Option<&str>) -> bool {
    !value.is_some_and(|v| v.trim().eq_ignore_ascii_case("off"))
}

/// How a window's picture is drawn at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// Its size, of the window's own, about the window's centre.
    scale: f64,
    /// 0 (not seen) to 1.
    opacity: f64,
}

impl Pose {
    /// Where an opening starts and a closing ends.
    const AWAY: Pose = Pose { scale: SMALL, opacity: 0.0 };
    /// The window itself.
    pub const WHOLE: Pose = Pose { scale: 1.0, opacity: 1.0 };

    /// The rectangle the picture of the window at `frame` is drawn into:
    /// whole pels, the same number off opposite edges, so the centre
    /// stands still.
    pub fn rect(&self, frame: Rect) -> Rect {
        let off = |side: i32| (f64::from(side) * (1.0 - self.scale) / 2.0).round() as i32;
        let (dx, dy) = (off(frame.width()), off(frame.height()));
        Rect::new(frame.x0 + dx, frame.y0 + dy, frame.x1 - dx, frame.y1 - dy)
    }

    /// Its opacity, 0 to [`OPAQUE`].
    pub fn opacity(&self) -> u32 {
        (self.opacity * f64::from(OPAQUE)).round() as u32
    }

    /// The pose `part` (0 to 1) of the way to `to`.
    fn towards(self, to: Pose, part: f64) -> Pose {
        let mix = |a: f64, b: f64| a + (b - a) * part;
        Pose { scale: mix(self.scale, to.scale), opacity: mix(self.opacity, to.opacity) }
    }
}

/// Ease-out cubic: fast first, coming to rest.
fn eased(part: f64) -> f64 {
    1.0 - (1.0 - part).powi(3)
}

/// What a window is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// It appears: zooming in and fading in.
    Open,
    /// It has gone: its last picture zooms out and fades out.
    Close,
}

impl Kind {
    fn duration(self) -> Duration {
        match self { Kind::Open => OPEN, Kind::Close => CLOSE }
    }

    /// Where it ends.
    fn end(self) -> Pose {
        match self { Kind::Open => Pose::WHOLE, Kind::Close => Pose::AWAY }
    }
}

/// One window's effect, on the clock of [`Clock::now`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Effect {
    kind: Kind,
    start: Duration,
    from: Pose,
}

impl Effect {
    /// A window opening from `start` on.
    pub fn open(start: Duration) -> Effect {
        Effect { kind: Kind::Open, start, from: Pose::AWAY }
    }

    /// A window that closed at `start` and is opened again, its picture
    /// still in pose `from`.
    pub fn reopen(start: Duration, from: Pose) -> Effect {
        Effect { kind: Kind::Open, start, from }
    }

    /// A window closing from `start` on, from pose `from` (one that was
    /// still opening is not whole).
    pub fn close(start: Duration, from: Pose) -> Effect {
        Effect { kind: Kind::Close, start, from }
    }

    /// The pose at `now`; `None` once the effect is over, when the window
    /// is drawn as without one (or no more).
    pub fn pose(&self, now: Duration) -> Option<Pose> {
        let run = now.saturating_sub(self.start);
        let whole = self.kind.duration();
        (run < whole).then(|| self.from.towards(self.kind.end(), eased(run.as_secs_f64() / whole.as_secs_f64())))
    }
}

/// The effects' clock: time itself, or, under a GUI script with `effects`
/// lines, one that stands until the script moves it.
#[derive(Debug)]
pub struct Clock {
    base: Instant,
    stepped: Option<Duration>,
}

impl Clock {
    pub fn new(stepped: bool) -> Clock {
        Clock { base: Instant::now(), stepped: stepped.then_some(Duration::ZERO) }
    }

    pub fn now(&self) -> Duration {
        self.stepped.unwrap_or_else(|| self.base.elapsed())
    }

    /// Move a stepped clock on; the real one goes by itself.
    pub fn step(&mut self, by: Duration) {
        if let Some(t) = &mut self.stepped { *t = t.saturating_add(by); }
    }
}

/// A window's whole picture, in host pixels (`0x00RRGGBB`, top row first).
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub pixels: Vec<u32>,
}

/// The fractions of a pixel the filter knows (a power of two).
const STEPS: u32 = 256;

/// For destination pixel `i` of `to`, the two of `from` source pixels its
/// centre lies between and how far it is to the second (of [`STEPS`]).
fn between(i: usize, to: usize, from: usize) -> (usize, usize, u32) {
    let last = from.saturating_sub(1);
    let at = ((i as f64 + 0.5) * from as f64 / to as f64 - 0.5).clamp(0.0, last as f64);
    let first = at.floor() as usize;
    (first, (first + 1).min(last), ((at - at.floor()) * f64::from(STEPS)).round() as u32)
}

/// Draw `picture` into rectangle `at` of `dst` (rows `dst_w` long), scaled
/// with a bilinear filter at each pixel's centre and blended with `opacity`
/// (of [`OPAQUE`]), only inside `clip`. At its own size and opaque, it is
/// copied as it is.
pub fn blend(dst: &mut [u32], dst_w: usize, picture: &Picture, at: Rect, clip: Rect, opacity: u32) {
    let opacity = opacity.min(OPAQUE);
    if dst_w == 0 || at.is_empty() || opacity == 0 || picture.pixels.is_empty()
        || picture.pixels.len() < picture.w * picture.h { return; }
    let r = at.intersect(&clip).intersect(&Rect::at(0, 0, dst_w as i32, (dst.len() / dst_w) as i32));
    let columns: Vec<_> = (r.x0..r.x1).map(|x| between((x - at.x0) as usize, at.width() as usize, picture.w)).collect();
    for y in r.y0..r.y1 {
        let (top, bottom, down) = between((y - at.y0) as usize, at.height() as usize, picture.h);
        let (top, bottom) = (&picture.pixels[top * picture.w..], &picture.pixels[bottom * picture.w..]);
        let start = y as usize * dst_w + r.x0 as usize;
        for (d, &(left, right, along)) in dst[start..].iter_mut().zip(&columns) {
            let channel = |shift: u32| {
                let c = |pel: u32| (pel >> shift) & 0xFF;
                let row = |line: &[u32]| c(line[left]) * (STEPS - along) + c(line[right]) * along;
                let pel = (row(top) * (STEPS - down) + row(bottom) * down + STEPS * STEPS / 2) / (STEPS * STEPS);
                ((pel * opacity + c(*d) * (OPAQUE - opacity) + OPAQUE / 2) / OPAQUE) << shift
            };
            *d = channel(16) | channel(8) | channel(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Rect = Rect { x0: 100, y0: 50, x1: 580, y1: 250 };

    fn ms(n: u64) -> Duration { Duration::from_millis(n) }

    /// Only `off` switches the effects off.
    #[test]
    fn effects_are_on_unless_switched_off() {
        assert!(enabled(None) && enabled(Some("on")) && enabled(Some("")));
        assert!(!enabled(Some("off")) && !enabled(Some(" OFF ")));
    }

    /// An opening window starts unseen at 90 % about its centre and ends
    /// as itself; half-way in time it is seven eighths there.
    #[test]
    fn an_opening_window_zooms_and_fades_in() {
        let e = Effect::open(ms(1000));
        let first = e.pose(ms(1000)).unwrap();
        assert_eq!((first.rect(FRAME), first.opacity()), (Rect::new(124, 60, 556, 240), 0));
        let half = e.pose(ms(1090)).unwrap();
        assert_eq!((half.rect(FRAME), half.opacity()), (Rect::new(103, 51, 577, 249), 223));
        assert!(e.pose(ms(1179)).is_some());
        assert_eq!(e.pose(ms(1180)), None, "over: drawn as without effects");
        assert_eq!(e.pose(ms(900)), Some(first), "a clock before its start");
        // It only grows and only gets denser.
        let mut last = (0, 0);
        for t in 1000..1180 {
            let p = e.pose(ms(t)).unwrap();
            let now = (p.rect(FRAME).width(), p.opacity());
            assert!(now.0 >= last.0 && now.1 >= last.1, "at {t}");
            last = now;
        }
    }

    /// A closing window goes from where it is, whole or not yet, to
    /// unseen; one opened again comes back from there.
    #[test]
    fn a_closing_window_goes_from_where_it_is() {
        let e = Effect::close(ms(10), Pose::WHOLE);
        assert_eq!(e.pose(ms(10)), Some(Pose::WHOLE));
        let last = e.pose(ms(159)).unwrap();
        assert_eq!((last.rect(FRAME), last.opacity()), (Rect::new(124, 60, 556, 240), 0));
        assert_eq!(e.pose(ms(160)), None);
        let half = Effect::open(ms(0)).pose(ms(40)).unwrap();
        let cut = Effect::close(ms(40), half);
        assert_eq!(cut.pose(ms(40)), Some(half), "no jump");
        assert!(cut.pose(ms(60)).unwrap().opacity() < half.opacity());
        let back = Effect::reopen(ms(40), half);
        assert_eq!(back.pose(ms(40)), Some(half));
        assert!(back.pose(ms(60)).unwrap().opacity() > half.opacity());
    }

    /// The end pose is the window's own rectangle, opaque.
    #[test]
    fn a_whole_pose_is_the_window() {
        for r in [FRAME, Rect::new(3, 3, 4, 4), Rect::new(-7, 0, 6, 11)] {
            assert_eq!(Pose::WHOLE.rect(r), r);
        }
        assert_eq!(Pose::WHOLE.opacity(), OPAQUE);
    }

    /// A stepped clock stands until it is moved; the real one goes and
    /// takes no steps.
    #[test]
    fn a_stepped_clock_moves_by_its_steps_alone() {
        let mut c = Clock::new(true);
        assert_eq!(c.now(), Duration::ZERO);
        c.step(ms(90));
        c.step(ms(5));
        assert_eq!(c.now(), ms(95));
        let mut real = Clock::new(false);
        real.step(ms(1_000_000));
        assert!(real.now() < ms(1_000_000));
    }

    fn picture() -> Picture {
        Picture { w: 4, h: 3, pixels: (0..12).map(|i| i * 0x10_0A05).collect() }
    }

    /// At its own size and opaque a picture is copied exactly, inside the
    /// clip alone.
    #[test]
    fn a_whole_picture_is_copied_as_it_is() {
        let p = picture();
        let mut dst = vec![0xFFFFFF; 8 * 6];
        blend(&mut dst, 8, &p, Rect::at(2, 1, 4, 3), Rect::new(0, 0, 5, 6), OPAQUE);
        for (i, &d) in dst.iter().enumerate() {
            let (x, y) = (i % 8, i / 8);
            let inside = (2..5).contains(&x) && (1..4).contains(&y);
            assert_eq!(d, if inside { p.pixels[(y - 1) * 4 + x - 2] } else { 0xFFFFFF }, "({x}, {y})");
        }
    }

    /// Half the size takes the mean of each four pixels; half the opacity
    /// half of what lies under it; a rectangle past the buffer is cut.
    #[test]
    fn a_picture_is_scaled_and_blended() {
        let p = Picture { w: 2, h: 2, pixels: vec![0x00_0000, 0x40_0000, 0x00_8000, 0x40_80C8] };
        let mut dst = vec![0u32; 1];
        blend(&mut dst, 1, &p, Rect::at(0, 0, 1, 1), Rect::at(0, 0, 1, 1), OPAQUE);
        assert_eq!(dst, [0x20_4032]);
        let white = Picture { w: 1, h: 1, pixels: vec![0xFF_FFFF] };
        let mut dst = vec![0u32; 4];
        blend(&mut dst, 2, &white, Rect::new(-1, -1, 1, 1), Rect::new(-9, -9, 9, 9), 128);
        assert_eq!(dst, [0x80_8080, 0, 0, 0]);
        blend(&mut dst, 2, &white, Rect::at(0, 0, 2, 2), Rect::at(0, 0, 2, 2), 0);
        assert_eq!(dst, [0x80_8080, 0, 0, 0], "not seen: nothing drawn");
    }

    /// Nothing to draw, or nowhere: no change and no panic.
    #[test]
    fn empty_pictures_and_places_draw_nothing() {
        let mut dst = vec![7u32; 4];
        let all = Rect::at(0, 0, 2, 2);
        blend(&mut dst, 2, &Picture { w: 0, h: 0, pixels: vec![] }, all, all, OPAQUE);
        blend(&mut dst, 2, &Picture { w: 9, h: 9, pixels: vec![1] }, all, all, OPAQUE);
        blend(&mut dst, 2, &picture(), Rect::EMPTY, all, OPAQUE);
        blend(&mut dst, 2, &picture(), Rect::at(5, 5, 2, 2), all, OPAQUE);
        blend(&mut dst, 0, &picture(), all, all, OPAQUE);
        assert_eq!(dst, [7; 4]);
    }
}
