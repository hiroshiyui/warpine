// SPDX-License-Identifier: GPL-3.0-or-later

//! Which windows are in an effect (ADR-0216): the frames of one composite
//! compared with the last one's. How an effect looks is `gui::effects`'s.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use super::compositor::{Posed, SceneFrame};
use super::{ChromeCache, FramePlacement};
use crate::gui::cursor::CursorMark;
use crate::gui::damage::Rect;
use crate::gui::effects::{Clock, Effect, Picture, Pose};
use crate::gui::surface::SharedSurface;
use crate::loader::MutexExt;

/// A frame wider or higher than this many desktops is shown at once: its
/// picture would cost more than its effect is worth.
const MAX_DESKTOPS: i32 = 2;
/// The most closed windows fading out at once; any more just go.
const MAX_CLOSING: usize = 16;
/// The most desktops' area the windows opening, and those closing, may have
/// together: their pictures are all held at once.
const MAX_AREA_DESKTOPS: i64 = 6;

/// A frame as the last composite showed it.
pub(super) struct Shown {
    pub placement: FramePlacement,
    pub surface: SharedSurface,
    pub shadow: bool,
    /// Whether it may be animated.
    pub animated: bool,
    pub cursor: Option<CursorMark>,
}

/// A closed window fading out. It is only a picture: its window, its
/// surface and its place in the Z-order are gone.
struct Closing {
    hwnd: u32,
    effect: Effect,
    pose: Pose,
    picture: Picture,
    frame: Rect,
    shadow: bool,
    /// The frames that were beneath it, the nearest first: it stays right
    /// above the first of them that is still there.
    beneath: Vec<u32>,
}

/// The effects of an in-process desktop's windows.
pub(super) struct WindowEffects {
    clock: Clock,
    /// The frames of the last composite, back to front.
    shown: Vec<Shown>,
    /// The closed windows, back to front among those above one frame.
    closing: Vec<Closing>,
    /// Where a closed window's picture was or is, to be drawn again.
    damage: Vec<Rect>,
    opening: HashMap<u32, Effect>,
    /// The frames the last composite drew in an effect.
    posed: HashSet<u32>,
    /// The clock at the last composite, and the desktop's size then.
    drawn_at: Duration,
    desktop: (i32, i32),
}

/// Whether frame `p` can be drawn from a picture of itself: all of it
/// painted, no menu open, of a sane size for a desktop `dw` × `dh` and seen
/// there.
fn can_pose(p: &FramePlacement, (dw, dh): (i32, i32)) -> bool {
    p.opaque && p.pulldown.is_empty() && !p.frame.intersect(&Rect::at(0, 0, dw, dh)).is_empty()
        && p.frame.width() <= dw.saturating_mul(MAX_DESKTOPS) && p.frame.height() <= dh.saturating_mul(MAX_DESKTOPS)
}

fn area(r: Rect) -> i64 { i64::from(r.width()) * i64::from(r.height()) }

/// The area the pictures of one kind of effect may have together.
fn most_area((dw, dh): (i32, i32)) -> i64 { area(Rect::at(0, 0, dw, dh)).saturating_mul(MAX_AREA_DESKTOPS) }

impl WindowEffects {
    /// `stepped`: the clock moves by a GUI script's `effects` lines alone.
    pub fn new(stepped: bool) -> WindowEffects {
        WindowEffects { clock: Clock::new(stepped), shown: Vec::new(), closing: Vec::new(), damage: Vec::new(), opening: HashMap::new(),
                        posed: HashSet::new(), drawn_at: Duration::ZERO, desktop: (0, 0) }
    }

    /// Whether an effect's next picture is due.
    pub fn due(&self) -> bool {
        !(self.opening.is_empty() && self.closing.is_empty()) && self.clock.now() != self.drawn_at
    }

    pub fn step(&mut self, by: Duration) { self.clock.step(by); }

    /// Each frame of the last composite that `is_shown` no more, destroyed or
    /// hidden, starts to fade out from a picture of it at `dp`, made here,
    /// so its surface is let go at once.
    pub fn close_gone(&mut self, is_shown: &dyn Fn(u32) -> bool, chrome: &HashMap<u32, ChromeCache>, dp: f64) {
        let now = self.clock.now();
        let mut held: i64 = self.closing.iter().map(|c| area(c.frame)).sum();
        for (i, s) in self.shown.iter().enumerate() {
            let (p, hwnd) = (&s.placement, s.placement.hwnd);
            if is_shown(hwnd) || !s.animated || !can_pose(p, self.desktop) || self.closing.len() >= MAX_CLOSING { continue; }
            let Some(chrome) = chrome.get(&hwnd) else { continue };
            // Its surface may have been made smaller since.
            let whole = {
                let fb = s.surface.lock_or_recover();
                fb.width as i32 >= p.client.width() && fb.height as i32 >= p.client.height()
            };
            if !whole || held + area(p.frame) > most_area(self.desktop) { continue; }
            held += area(p.frame);
            let from = self.opening.get(&hwnd).and_then(|e| e.pose(now)).unwrap_or(Pose::WHOLE);
            let picture = SceneFrame { placement: p, surface: &s.surface, chrome, cursor: s.cursor, shadow: s.shadow, pose: None }
                .picture(dp);
            // Below those that closed before it and lay above it.
            let at = self.closing.iter().position(|c| c.beneath.contains(&hwnd)).unwrap_or(self.closing.len());
            self.closing.insert(at, Closing {
                hwnd, effect: Effect::close(now, from), pose: from, picture, frame: p.frame, shadow: s.shadow,
                beneath: self.shown[..i].iter().rev().map(|b| b.placement.hwnd).collect(),
            });
        }
    }

    /// The closed windows to draw among the frames at `placements` (back to
    /// front), each with the index of the frame it goes right below.
    pub fn closing(&self, placements: &[FramePlacement]) -> Vec<(usize, Posed<'_>)> {
        self.closing.iter().map(|c| {
            let at = c.beneath.iter().find_map(|h| placements.iter().position(|p| p.hwnd == *h)).map_or(0, |i| i + 1);
            (at, Posed { picture: &c.picture, frame: c.frame, pose: c.pose, shadow: c.shadow })
        }).collect()
    }

    /// What the closed windows' pictures leave and take since last asked.
    pub fn take_damage(&mut self) -> Vec<Rect> { std::mem::take(&mut self.damage) }

    /// The frames this composite shows, back to front.
    pub fn remember(&mut self, shown: Vec<Shown>) { self.shown = shown; }

    /// The frames of this composite, each with whether it may be animated:
    /// one that was not there opens. The poses of those in an effect. The
    /// closed windows move on, too.
    pub fn update(&mut self, frames: &[(&FramePlacement, bool)], desktop: (i32, i32)) -> HashMap<u32, Pose> {
        let now = self.clock.now();
        self.drawn_at = now;
        self.desktop = desktop;
        // A window shown again takes over from its closing picture.
        let mut back = HashMap::new();
        let mut damage = std::mem::take(&mut self.damage);
        self.closing.retain_mut(|c| {
            damage.push(posed_extent(c.frame, &c.pose, c.shadow));
            let Some(pose) = c.effect.pose(now) else { return false };
            if frames.iter().any(|(p, _)| p.hwnd == c.hwnd) {
                back.insert(c.hwnd, pose);
                return false;
            }
            c.pose = pose;
            damage.push(posed_extent(c.frame, &pose, c.shadow));
            true
        });
        self.damage = damage;
        let mut poses = HashMap::new();
        let mut held = 0;
        let mut opening = HashMap::new();
        for &(p, animated) in frames {
            let effect = match self.opening.get(&p.hwnd) {
                Some(e) => *e,
                None if !self.shown.iter().any(|s| s.placement.hwnd == p.hwnd) => match back.get(&p.hwnd) {
                    Some(pose) => Effect::reopen(now, *pose),
                    None => Effect::open(now),
                },
                None => continue,
            };
            // One that cannot be posed is shown whole, from now on.
            if animated && can_pose(p, desktop) && held + area(p.frame) <= most_area(desktop)
                && let Some(pose) = effect.pose(now) {
                held += area(p.frame);
                opening.insert(p.hwnd, effect);
                poses.insert(p.hwnd, pose);
            }
        }
        self.opening = opening;
        poses
    }

    /// Whether `hwnd` must be drawn again although nothing else about it
    /// changed: it is in an effect, or was at the last composite. To be
    /// asked once a composite for each frame, then [`Self::drawn`].
    pub fn moved(&self, hwnd: u32, pose: Option<&Pose>) -> bool {
        pose.is_some() || self.posed.contains(&hwnd)
    }

    /// The frames this composite draws in an effect.
    pub fn drawn(&mut self, poses: &HashMap<u32, Pose>) {
        self.posed = poses.keys().copied().collect();
    }
}

/// Everything a frame at `frame` in `pose` paints or shades.
pub(super) fn posed_extent(frame: Rect, pose: &Pose, shadow: bool) -> Rect {
    let r = pose.rect(frame);
    if shadow { crate::gui::shadow::grown(r) } else { r }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::sdl_renderer::place_frame;
    use crate::gui::surface::Surface;
    use std::sync::{Arc, Mutex};

    const DESKTOP: (i32, i32) = (640, 480);

    fn frame(hwnd: u32, cx: i32, cy: i32) -> FramePlacement {
        place_frame(hwnd, 10, 10, cx, cy, (0, 0), (0, None), None, (cx as u32, cy as u32), DESKTOP.1)
    }

    fn ms(n: u64) -> Duration { Duration::from_millis(n) }

    /// A composite of `frames` (back to front), as the renderer makes one:
    /// the poses it draws.
    fn composite(e: &mut WindowEffects, frames: &[(&FramePlacement, bool)]) -> HashMap<u32, Pose> {
        let shown = frames.iter().map(|&(p, animated)| Shown {
            placement: p.clone(), shadow: true, animated, cursor: None,
            surface: Arc::new(Mutex::new(Surface::new(p.client.width() as u32, p.client.height() as u32))),
        }).collect();
        composite_of(e, shown)
    }

    fn composite_of(e: &mut WindowEffects, shown: Vec<Shown>) -> HashMap<u32, Pose> {
        let chrome: HashMap<_, _> = e.shown.iter().map(|s| (s.placement.hwnd, ChromeCache::new())).collect();
        e.close_gone(&|h| shown.iter().any(|s| s.placement.hwnd == h), &chrome, 1.0);
        let frames: Vec<_> = shown.iter().map(|s| (&s.placement, s.animated)).collect();
        let poses = e.update(&frames, DESKTOP);
        e.drawn(&poses);
        e.remember(shown);
        poses
    }

    /// A new frame opens, once; when its effect is over it is drawn once
    /// more, whole, and then nothing is due.
    #[test]
    fn a_new_frame_opens_and_comes_to_rest() {
        let mut e = WindowEffects::new(true);
        let a = frame(1, 200, 100);
        let first = composite(&mut e, &[(&a, true)]);
        assert_eq!(first[&1].opacity(), 0);
        assert!(!e.due(), "the clock stands");
        e.step(ms(90));
        assert!(e.due());
        let half = composite(&mut e, &[(&a, true)]);
        assert!((1..255).contains(&half[&1].opacity()));
        assert!(e.moved(1, half.get(&1)) && !e.moved(2, None));
        e.step(ms(90));
        assert!(e.due() && e.moved(1, None), "to be drawn whole once more");
        assert!(composite(&mut e, &[(&a, true)]).is_empty());
        e.step(ms(90));
        assert!(!e.moved(1, None) && !e.due(), "at rest");
        assert!(composite(&mut e, &[(&a, true)]).is_empty(), "it opens once");
    }

    /// The desktop, the Task Bar and minimized frames (not animated), a
    /// frame with an open menu, one not all painted and one far larger
    /// than the desktop or off it are shown at once, and stay so; none of
    /// them fades out either.
    #[test]
    fn some_frames_are_shown_at_once() {
        let mut open_menu = frame(2, 200, 100);
        open_menu.pulldown = Rect::at(0, 0, 10, 10);
        let mut holes = frame(3, 200, 100);
        holes.opaque = false;
        let huge = frame(4, 1281, 100);
        let plain = frame(5, 1280, 100);
        let desk = frame(1, 200, 100);
        let mut away = frame(6, 200, 100);
        away.frame = away.frame.offset(5000, 0);
        let mut e = WindowEffects::new(true);
        let now = [(&desk, false), (&open_menu, true), (&holes, true), (&huge, true), (&away, true), (&plain, true)];
        assert_eq!(composite(&mut e, &now).keys().collect::<Vec<_>>(), [&5]);
        composite(&mut e, &[(&plain, true)]);
        assert!(e.closing.is_empty());
        let mut e = WindowEffects::new(true);
        composite(&mut e, &[(&holes, true)]);
        let healed = frame(3, 200, 100);
        assert!(composite(&mut e, &[(&healed, true)]).is_empty(), "no effect later");
    }

    /// A frame that goes fades out from a picture of its own, above the
    /// nearest frame that was beneath it; its surface is let go at once,
    /// the picture when the effect ends, its place drawn again each time.
    #[test]
    fn a_closed_frame_fades_out_and_is_let_go() {
        let (a, b, c, d) = (frame(1, 300, 300), frame(2, 200, 100), frame(3, 100, 100), frame(4, 50, 50));
        let surface: SharedSurface = Arc::new(Mutex::new(Surface::new(100, 100)));
        surface.lock().unwrap().buffer.fill(0x12_3456);
        let mut e = WindowEffects::new(true);
        let of = |p: &FramePlacement, s: &SharedSurface| Shown { placement: p.clone(), surface: s.clone(), shadow: true, animated: true, cursor: None };
        let other = || Arc::new(Mutex::new(Surface::new(300, 300)));
        composite_of(&mut e, vec![of(&a, &other()), of(&b, &other()), of(&c, &surface), of(&d, &other())]);
        e.step(ms(200));
        composite_of(&mut e, vec![of(&a, &other()), of(&b, &other()), of(&c, &surface), of(&d, &other())]);
        assert!(!e.due());
        // It and the frame right beneath it go; a new one comes on top.
        let new = frame(5, 60, 60);
        composite_of(&mut e, vec![of(&a, &other()), of(&d, &other()), of(&new, &other())]);
        assert_eq!(Arc::strong_count(&surface), 1, "the surface is let go");
        let places = [a.clone(), d.clone(), new.clone()];
        let drawn = e.closing(&places);
        assert_eq!(drawn.iter().map(|(at, p)| (*at, p.frame, p.pose)).collect::<Vec<_>>(),
                   [(1, b.frame, Pose::WHOLE), (1, c.frame, Pose::WHOLE)], "right above the lowest, in their order");
        assert_eq!(drawn[1].1.picture.pixels[50 * 100 + 50], 0x12_3456);
        drop(drawn);
        assert_eq!(e.closing(&[]).iter().map(|(at, _)| *at).collect::<Vec<_>>(), [0, 0]);
        let whole = crate::gui::shadow::grown(c.frame);
        assert!(e.take_damage().contains(&whole));
        e.step(ms(75));
        assert!(e.due());
        composite_of(&mut e, vec![of(&a, &other()), of(&d, &other()), of(&new, &other())]);
        let half = e.closing(&places)[1].1.pose;
        assert!((1..255).contains(&half.opacity()));
        let damage = e.take_damage();
        assert!(damage.contains(&whole) && damage.contains(&posed_extent(c.frame, &half, true)), "where it was and is");
        e.step(ms(75));
        composite_of(&mut e, vec![of(&a, &other()), of(&d, &other()), of(&new, &other())]);
        assert!(e.closing.is_empty(), "the picture is let go");
        assert!(e.take_damage().contains(&posed_extent(c.frame, &half, true)), "its last place is drawn again");
    }

    /// Closed while opening it goes from where it was, and shown again
    /// while closing it comes back from there: nothing jumps.
    #[test]
    fn an_effect_cut_short_goes_on_from_there() {
        let a = frame(1, 200, 100);
        let mut e = WindowEffects::new(true);
        composite(&mut e, &[(&a, true)]);
        e.step(ms(40));
        let opening = composite(&mut e, &[(&a, true)])[&1];
        composite(&mut e, &[]);
        assert_eq!(e.closing(&[])[0].1.pose, opening);
        e.step(ms(20));
        composite(&mut e, &[]);
        let closing = e.closing(&[])[0].1.pose;
        assert!(closing.opacity() < opening.opacity());
        let back = composite(&mut e, &[(&a, true)]);
        assert_eq!(back[&1], closing);
        assert!(e.closing.is_empty());
    }

    /// A dialog closed first and its owner a moment later: the dialog's
    /// picture stays above the owner's (review of round fifty-three b).
    #[test]
    fn windows_closed_one_after_another_keep_their_order() {
        let (base, owner, dialog) = (frame(1, 300, 300), frame(2, 200, 200), frame(3, 100, 100));
        let mut e = WindowEffects::new(true);
        composite(&mut e, &[(&base, true), (&owner, true), (&dialog, true)]);
        e.step(ms(200));
        composite(&mut e, &[(&base, true), (&owner, true), (&dialog, true)]);
        composite(&mut e, &[(&base, true), (&owner, true)]);
        e.step(ms(20));
        composite(&mut e, &[(&base, true)]);
        let drawn = e.closing(std::slice::from_ref(&base));
        assert_eq!(drawn.iter().map(|(at, p)| (*at, p.frame)).collect::<Vec<_>>(), [(1, owner.frame), (1, dialog.frame)]);
    }

    /// However large the windows, their pictures have a bounded area.
    #[test]
    fn the_pictures_area_is_bounded() {
        let many: Vec<_> = (1..=9).map(|h| frame(h, DESKTOP.0, DESKTOP.1)).collect();
        let shown: Vec<_> = many.iter().map(|p| (p, true)).collect();
        let mut e = WindowEffects::new(true);
        assert_eq!(composite(&mut e, &shown).len(), MAX_AREA_DESKTOPS as usize);
        composite(&mut e, &[]);
        assert_eq!(e.closing.len(), MAX_AREA_DESKTOPS as usize);
    }

    /// However many windows go at once, only so many pictures are kept.
    #[test]
    fn the_pictures_kept_are_bounded() {
        let many: Vec<_> = (1..=40).map(|h| frame(h, 20, 20)).collect();
        let mut e = WindowEffects::new(true);
        composite(&mut e, &many.iter().map(|p| (p, true)).collect::<Vec<_>>());
        composite(&mut e, &[]);
        assert_eq!(e.closing.len(), MAX_CLOSING);
    }
}
