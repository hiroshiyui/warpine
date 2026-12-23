// SPDX-License-Identifier: GPL-3.0-or-later

//! Which windows are in an effect (ADR-0216): the windows of one composite
//! compared with the last one's. The in-process renderer and the desktop
//! server both decide by this, each with its own kind of picture `P` of a
//! closed window. How an effect looks is `gui::effects`'s.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use super::damage::Rect;
use super::effects::{Clock, Effect, Pose};

/// A window wider or higher than this many desktops is shown at once: its
/// picture would cost more than its effect is worth.
const MAX_DESKTOPS: i32 = 2;
/// The most closed windows fading out at once; any more just go.
pub const MAX_CLOSING: usize = 16;
/// The most desktops' area the windows opening, and those closing, may have
/// together: their pictures are all held at once.
pub const MAX_AREA_DESKTOPS: i64 = 6;

/// A frame window as a composite shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    pub hwnd: u32,
    pub frame: Rect,
    pub shadow: bool,
    /// Whether it may be animated: of a kind that is, all of it painted and
    /// no menu of it open, so that one picture shows it.
    pub animated: bool,
}

/// A closed window fading out. It is only a picture: its window and its
/// place in the Z-order are gone.
pub struct Closing<P> {
    hwnd: u32,
    /// Its own number, never used again.
    pub id: u64,
    effect: Effect,
    pub pose: Pose,
    pub picture: P,
    pub frame: Rect,
    pub shadow: bool,
    /// The frames that were beneath it, the nearest first: it stays right
    /// above the first of them that is still there.
    beneath: Vec<u32>,
}

/// The effects of a desktop's windows.
pub struct WindowEffects<P> {
    clock: Clock,
    /// The windows of the last composite, back to front.
    shown: Vec<Window>,
    /// The closed windows, back to front among those above one frame.
    closing: Vec<Closing<P>>,
    /// How many closed windows there have been.
    closed: u64,
    /// Where a closed window's picture was or is, to be drawn again.
    damage: Vec<Rect>,
    opening: HashMap<u32, Effect>,
    /// The windows the last composite drew in an effect, and with them
    /// those of the one before.
    posed: HashSet<u32>,
    moved: HashSet<u32>,
    /// The clock at the last composite, and the desktop's size then.
    drawn_at: Duration,
    desktop: (i32, i32),
}

impl Window {
    /// Whether it is of a sane size for a desktop `dw` × `dh` and seen
    /// there: no other is animated.
    pub fn fits(&self, (dw, dh): (i32, i32)) -> bool {
        !self.frame.intersect(&Rect::at(0, 0, dw, dh)).is_empty()
            && self.frame.width() <= dw.saturating_mul(MAX_DESKTOPS) && self.frame.height() <= dh.saturating_mul(MAX_DESKTOPS)
    }
}

fn area(r: Rect) -> i64 { i64::from(r.width()) * i64::from(r.height()) }

/// The area the pictures of one kind of effect may have together.
fn most_area((dw, dh): (i32, i32)) -> i64 { area(Rect::at(0, 0, dw, dh)).saturating_mul(MAX_AREA_DESKTOPS) }

impl<P> WindowEffects<P> {
    /// `stepped`: the clock moves by a GUI script's `effects` lines alone.
    pub fn new(stepped: bool) -> WindowEffects<P> {
        WindowEffects { clock: Clock::new(stepped), shown: Vec::new(), closing: Vec::new(), closed: 0, damage: Vec::new(),
                        opening: HashMap::new(), posed: HashSet::new(), moved: HashSet::new(), drawn_at: Duration::ZERO, desktop: (0, 0) }
    }

    /// Whether an effect's next picture is due.
    pub fn due(&self) -> bool {
        !(self.opening.is_empty() && self.closing.is_empty()) && self.clock.now() != self.drawn_at
    }

    pub fn step(&mut self, by: Duration) { self.clock.step(by); }

    /// Window `hwnd` was on the user's screen before the desktop knew it
    /// (that of a server that died): it does not open.
    pub fn settle(&mut self, hwnd: u32) {
        if !self.shown.iter().any(|w| w.hwnd == hwnd) {
            self.shown.push(Window { hwnd, frame: Rect::EMPTY, shadow: false, animated: false });
        }
    }

    /// Each window of the last composite that `is_shown` no more, destroyed
    /// or hidden, starts to fade out from what `picture` gives for it (if
    /// anything).
    pub fn close_gone(&mut self, is_shown: &dyn Fn(u32) -> bool, picture: &mut dyn FnMut(u32) -> Option<P>) {
        let now = self.clock.now();
        let mut held: i64 = self.closing.iter().map(|c| area(c.frame)).sum();
        for (i, w) in self.shown.iter().enumerate() {
            if is_shown(w.hwnd) || !w.animated || !w.fits(self.desktop) || self.closing.len() >= MAX_CLOSING
                || held + area(w.frame) > most_area(self.desktop) { continue; }
            let Some(picture) = picture(w.hwnd) else { continue };
            held += area(w.frame);
            let from = self.opening.get(&w.hwnd).and_then(|e| e.pose(now)).unwrap_or(Pose::WHOLE);
            // Below those that closed before it and lay above it.
            let at = self.closing.iter().position(|c| c.beneath.contains(&w.hwnd)).unwrap_or(self.closing.len());
            self.closed += 1;
            self.closing.insert(at, Closing {
                hwnd: w.hwnd, id: self.closed, effect: Effect::close(now, from), pose: from, picture, frame: w.frame, shadow: w.shadow,
                beneath: self.shown[..i].iter().rev().map(|b| b.hwnd).collect(),
            });
        }
    }

    /// The closed windows to draw among the windows `order` (back to
    /// front), each with the index of the one it goes right below.
    pub fn closing(&self, order: &[u32]) -> Vec<(usize, &Closing<P>)> {
        if self.closing.is_empty() { return Vec::new(); }
        let at: HashMap<u32, usize> = order.iter().enumerate().map(|(i, h)| (*h, i)).collect();
        self.closing.iter().map(|c| {
            (c.beneath.iter().find_map(|h| at.get(h)).map_or(0, |i| i + 1), c)
        }).collect()
    }

    /// What the closed windows' pictures leave and take since last asked.
    pub fn take_damage(&mut self) -> Vec<Rect> { std::mem::take(&mut self.damage) }

    /// This composite shows `windows`, back to front: one that was not
    /// there opens. The poses of those in an effect. The closed windows
    /// move on, too.
    pub fn update(&mut self, windows: Vec<Window>, desktop: (i32, i32)) -> HashMap<u32, Pose> {
        let now = self.clock.now();
        self.drawn_at = now;
        self.desktop = desktop;
        // A window shown again takes over from its closing picture.
        let mut back = HashMap::new();
        let mut damage = std::mem::take(&mut self.damage);
        self.closing.retain_mut(|c| {
            damage.push(posed_extent(c.frame, &c.pose, c.shadow));
            let Some(pose) = c.effect.pose(now) else { return false };
            if windows.iter().any(|w| w.hwnd == c.hwnd) {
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
        let known: HashSet<u32> = self.shown.iter().map(|s| s.hwnd).collect();
        for w in &windows {
            let effect = match self.opening.get(&w.hwnd) {
                Some(e) => *e,
                None if !known.contains(&w.hwnd) => match back.get(&w.hwnd) {
                    Some(pose) => Effect::reopen(now, *pose),
                    None => Effect::open(now),
                },
                None => continue,
            };
            // One that cannot be posed is shown whole, from now on.
            if w.animated && w.fits(desktop) && held + area(w.frame) <= most_area(desktop)
                && let Some(pose) = effect.pose(now) {
                held += area(w.frame);
                opening.insert(w.hwnd, effect);
                poses.insert(w.hwnd, pose);
            }
        }
        self.opening = opening;
        self.shown = windows;
        let posed: HashSet<u32> = poses.keys().copied().collect();
        self.moved = self.posed.union(&posed).copied().collect();
        self.posed = posed;
        poses
    }

    /// Whether this composite must draw `hwnd` again although nothing else
    /// about it changed: it is in an effect, or was at the last composite.
    pub fn moved(&self, hwnd: u32) -> bool { self.moved.contains(&hwnd) }
}

/// Everything a window at `frame` in `pose` paints or shades.
pub fn posed_extent(frame: Rect, pose: &Pose, shadow: bool) -> Rect {
    let r = pose.rect(frame);
    if shadow { super::shadow::grown(r) } else { r }
}
