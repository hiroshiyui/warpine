// SPDX-License-Identifier: GPL-3.0-or-later

//! Window effects (ADR-0216): what a window looks like at one moment of
//! its opening, closing, minimizing, restoring or maximizing, and a menu
//! while it fades in. Everything here is a pure function of the clock it is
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
/// How long a window takes to shrink into its Task Bar button or icon, and
/// to grow out of it again.
pub const MINIMIZE: Duration = Duration::from_millis(200);
/// How long a window's rectangle takes to become its maximized one, and
/// back.
pub const MORPH: Duration = Duration::from_millis(180);
/// How long a menu takes to fade in.
pub const MENU: Duration = Duration::from_millis(90);
/// The size a window opens from and closes to, of its own.
const SMALL: f64 = 0.9;
/// The farthest an edge of a drawn picture lies from the desktop's corner,
/// in pels: past every coordinate a frame may have (`proto::MAX_COORD`), and
/// near enough that a size or a shadow reckoned from it does not overflow.
const REACH: i32 = 1 << 26;
/// A window drawn as without effects.
pub const OPAQUE: u32 = 255;

/// Whether windows are animated, by `value` of [`ANIMATIONS_ENV`]: unless
/// it says `off`. `None` when it is not set, or empty: the host decides
/// ([`super::motion::Motion`]).
pub fn enabled(value: Option<&str>) -> Option<bool> {
    let v = value?.trim();
    (!v.is_empty()).then(|| !v.eq_ignore_ascii_case("off"))
}

/// How a window's picture is drawn at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// How far each edge (left, top, right, bottom) lies inside the
    /// window's own, of the window's width or height; negative outside.
    inset: [f64; 4],
    /// 0 (not seen) to 1.
    opacity: f64,
}

impl Pose {
    /// Where an opening starts and a closing ends: smaller, about the
    /// window's centre.
    const AWAY: Pose = Pose { inset: [(1.0 - SMALL) / 2.0; 4], opacity: 0.0 };
    /// The window itself.
    pub const WHOLE: Pose = Pose { inset: [0.0; 4], opacity: 1.0 };

    /// The picture of the window at `frame` drawn into `place`.
    fn at(place: Rect, frame: Rect, opacity: f64) -> Pose {
        let part = |pels: i64, side: i32| pels as f64 / f64::from(side.max(1));
        let gap = |a: i32, b: i32| i64::from(a) - i64::from(b);
        let (w, h) = (frame.width(), frame.height());
        Pose { inset: [part(gap(place.x0, frame.x0), w), part(gap(place.y0, frame.y0), h),
                       part(gap(frame.x1, place.x1), w), part(gap(frame.y1, place.y1), h)], opacity }
    }

    /// The picture of the window at `frame` unseen at `home`: where a
    /// minimized window goes and comes from.
    pub fn unseen_at(home: Rect, frame: Rect) -> Pose { Pose::at(home, frame, 0.0) }

    /// This pose of a window that was at `old` and is at `new`: drawn where
    /// it is.
    pub fn carried(self, old: Rect, new: Rect) -> Pose {
        if old == new { self } else { Pose::at(self.rect(old), new, self.opacity) }
    }

    /// The rectangle the picture of the window at `frame` is drawn into:
    /// whole pels; about the window's centre, the same number off opposite
    /// edges, so that it stands still. No edge lies past [`REACH`].
    pub fn rect(&self, frame: Rect) -> Rect {
        let off = |part: f64, side: i32| (f64::from(side) * part).round() as i32;
        let [l, t, r, b] = self.inset;
        let (w, h) = (frame.width(), frame.height());
        let near = |v: i32| v.clamp(-REACH, REACH);
        Rect::new(near(frame.x0.saturating_add(off(l, w))), near(frame.y0.saturating_add(off(t, h))),
                  near(frame.x1.saturating_sub(off(r, w))), near(frame.y1.saturating_sub(off(b, h))))
    }

    /// Its opacity, 0 to [`OPAQUE`].
    pub fn opacity(&self) -> u32 {
        (self.opacity * f64::from(OPAQUE)).round() as u32
    }

    /// The pose `part` (0 to 1) of the way to `to`.
    fn towards(self, to: Pose, part: f64) -> Pose {
        let mix = |a: f64, b: f64| a + (b - a) * part;
        Pose { inset: std::array::from_fn(|i| mix(self.inset[i], to.inset[i])), opacity: mix(self.opacity, to.opacity) }
    }
}

/// Ease-out cubic: fast first, coming to rest.
fn eased(part: f64) -> f64 {
    1.0 - (1.0 - part).powi(3)
}

/// One window's effect, on the clock of [`Clock::now`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Effect {
    start: Duration,
    lasts: Duration,
    from: Pose,
    to: Pose,
}

impl Effect {
    /// A window opening from `start` on: zooming and fading in.
    pub fn open(start: Duration) -> Effect { Effect::reopen(start, Pose::AWAY) }

    /// A window that closed at `start` and is opened again, its picture
    /// still in pose `from`.
    pub fn reopen(start: Duration, from: Pose) -> Effect {
        Effect { start, lasts: OPEN, from, to: Pose::WHOLE }
    }

    /// A window closing from `start` on, from pose `from` (one that was
    /// still opening is not whole): its last picture zooms and fades out.
    pub fn close(start: Duration, from: Pose) -> Effect {
        Effect { start, lasts: CLOSE, from, to: Pose::AWAY }
    }

    /// The window at `frame` minimized at `start`, in pose `from`: its last
    /// picture shrinks and fades into `home`.
    pub fn minimize(start: Duration, from: Pose, frame: Rect, home: Rect) -> Effect {
        Effect { start, lasts: MINIMIZE, from, to: Pose::unseen_at(home, frame) }
    }

    /// A minimized window restored at `start`: it grows out of pose `from`.
    pub fn restore(start: Duration, from: Pose) -> Effect {
        Effect { start, lasts: MINIMIZE, from, to: Pose::WHOLE }
    }

    /// A window maximized, or made its own size again, at `start`: its
    /// rectangle goes from where pose `from` has it to its new one.
    pub fn morph(start: Duration, from: Pose) -> Effect {
        Effect { start, lasts: MORPH, from, to: Pose::WHOLE }
    }

    /// A menu opening from `start` on: it fades in where it is.
    pub fn menu(start: Duration) -> Effect {
        Effect { start, lasts: MENU, from: Pose { opacity: 0.0, ..Pose::WHOLE }, to: Pose::WHOLE }
    }

    /// This effect of a window that was at `old` and is at `new`. One only
    /// moved takes its picture along; one of another size goes on from where
    /// its picture is at `now`, in the time that was left.
    pub fn carried(self, now: Duration, old: Rect, new: Rect) -> Effect {
        if (old.width(), old.height()) == (new.width(), new.height()) { return self; }
        let Some(pose) = self.pose(now) else { return self };
        Effect { start: now, lasts: (self.start + self.lasts).saturating_sub(now), from: pose.carried(old, new), to: self.to }
    }

    /// The pose at `now`; `None` once the effect is over, when the window
    /// is drawn as without one (or no more).
    pub fn pose(&self, now: Duration) -> Option<Pose> {
        let run = now.saturating_sub(self.start);
        (run < self.lasts).then(|| self.from.towards(self.to, eased(run.as_secs_f64() / self.lasts.as_secs_f64())))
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

/// One channel `pel` over `under` with `opacity` (of [`OPAQUE`]).
fn over(pel: u32, under: u32, opacity: u32) -> u32 {
    (pel * opacity + under * (OPAQUE - opacity) + OPAQUE / 2) / OPAQUE
}

/// Blend the pixels `src` over `dst` with `opacity`, as many as both hold.
pub fn fade_row(dst: &mut [u32], src: &[u32], opacity: u32) {
    let opacity = opacity.min(OPAQUE);
    for (d, &s) in dst.iter_mut().zip(src) {
        let channel = |shift: u32| over((s >> shift) & 0xFF, (*d >> shift) & 0xFF, opacity) << shift;
        *d = channel(16) | channel(8) | channel(0);
    }
}

/// Blend the picture `src` (rows `src_w` long) at its own size over `dst`
/// (rows `dst_w` long) with `opacity`, its corner at `(x, y)`, only inside
/// `clip`.
pub fn fade(dst: &mut [u32], dst_w: usize, src: &[u32], src_w: usize, (x, y): (i32, i32), clip: Rect, opacity: u32) {
    if dst_w == 0 || src_w == 0 { return; }
    let r = Rect::at(x, y, src_w as i32, (src.len() / src_w) as i32).intersect(&clip)
        .intersect(&Rect::at(0, 0, dst_w as i32, (dst.len() / dst_w) as i32));
    if r.is_empty() { return; }
    let n = r.width() as usize;
    for row in r.y0..r.y1 {
        let s = (row - y) as usize * src_w + (r.x0 - x) as usize;
        let d = row as usize * dst_w + r.x0 as usize;
        fade_row(&mut dst[d..d + n], &src[s..s + n], opacity);
    }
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
                over(pel, c(*d), opacity) << shift
            };
            *d = channel(16) | channel(8) | channel(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture blended at its own size, inside the clip and the buffer
    /// alone: whole it is copied, and as [`blend`] draws it.
    #[test]
    fn a_menus_picture_fades_in_where_it_is() {
        let src: Vec<u32> = (0..12).map(|i| i * 0x0A_0B0C).collect();
        let under = vec![0x80_4020u32; 8 * 6];
        let clip = Rect::new(0, 0, 7, 5);
        for at in [(2, 1), (-1, -1), (6, 4), (40, 40)] {
            for opacity in [0, 77, OPAQUE] {
                let (mut a, mut b) = (under.clone(), under.clone());
                fade(&mut a, 8, &src, 4, at, clip, opacity);
                blend(&mut b, 8, &Picture { w: 4, h: 3, pixels: src.clone() }, Rect::at(at.0, at.1, 4, 3), clip, opacity);
                assert_eq!(a, b, "{at:?} at {opacity}");
            }
        }
        let mut whole = under;
        fade(&mut whole, 8, &src, 4, (0, 0), clip, OPAQUE);
        assert_eq!(whole[8..12], src[4..8]);
    }

    const FRAME: Rect = Rect { x0: 100, y0: 50, x1: 580, y1: 250 };

    fn ms(n: u64) -> Duration { Duration::from_millis(n) }

    /// Fractions of a window a pel wide, taken of a large one, give a place
    /// whose size and shadow can still be reckoned with.
    #[test]
    fn a_pose_stays_within_what_can_be_reckoned_with() {
        let far = Rect::new(-(1 << 24), -(1 << 24), 1 << 24, 1 << 24);
        let r = Pose::unseen_at(far, Rect::at(0, 0, 1, 1)).rect(Rect::at(0, 0, 4000, 4000));
        assert!(r.width() > 0 && r.height() > 0);
        assert!(crate::gui::shadow::grown(r).width() > r.width());
    }

    /// Only `off` switches the effects off.
    #[test]
    fn effects_are_on_unless_switched_off() {
        assert_eq!([None, Some(""), Some(" ")].map(enabled), [None; 3], "not said");
        assert_eq!(["on", "yes", "off", " OFF "].map(|v| enabled(Some(v))), [Some(true), Some(true), Some(false), Some(false)]);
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

    /// A minimized window's picture shrinks and fades into its home and
    /// grows out of it again; a maximized one's rectangle goes from the old
    /// to the new, opaque all the way.
    #[test]
    fn a_window_goes_to_its_home_and_to_its_new_size() {
        let home = Rect::at(700, 0, 90, 28);
        let away = Effect::minimize(ms(0), Pose::WHOLE, FRAME, home);
        assert_eq!(away.pose(ms(0)), Some(Pose::WHOLE));
        // An eighth of the way is left at half the time.
        let half = away.pose(ms(100)).unwrap();
        assert_eq!((half.rect(FRAME), half.opacity()), (Rect::new(625, 6, 764, 56), 32));
        let last = away.pose(Duration::from_micros(199_999)).unwrap();
        assert_eq!((last.rect(FRAME), last.opacity()), (home, 0));
        assert_eq!(away.pose(ms(200)), None);
        let back = Effect::restore(ms(0), Pose::unseen_at(home, FRAME));
        let first = back.pose(ms(0)).unwrap();
        assert_eq!((first.rect(FRAME), first.opacity()), (home, 0));
        let max = Rect::new(-2, -2, 1026, 770);
        let morph = Effect::morph(ms(0), Pose::WHOLE.carried(FRAME, max));
        let first = morph.pose(ms(0)).unwrap();
        assert_eq!((first.rect(max), first.opacity()), (FRAME, OPAQUE));
        let half = morph.pose(ms(90)).unwrap();
        assert_eq!((half.rect(max), half.opacity()), (Rect::new(11, 5, 970, 705), OPAQUE));
        assert_eq!(morph.pose(ms(180)), None);
        assert_eq!(half.carried(max, max), half, "the same place: the same pose");
        // Of no window, and as far off as a rectangle goes: no panic.
        Pose::unseen_at(Rect::new(i32::MIN / 2, 0, i32::MAX / 2, 1), Rect::EMPTY).rect(Rect::new(-9, -9, 1 << 24, 1 << 24));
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
