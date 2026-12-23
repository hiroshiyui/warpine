// SPDX-License-Identifier: GPL-3.0-or-later

//! Which windows are in an effect (ADR-0216): the windows of one composite
//! compared with the last one's. The in-process renderer and the desktop
//! server both decide by this, each with its own kind of picture `P` of a
//! closed window. How an effect looks is `gui::effects`'s.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use super::damage::Rect;
use super::effects::{Clock, Effect, Pose};
use super::menu_fade::{Fade, MenuFades};

/// A window wider or higher than this many desktops is shown at once: its
/// picture would cost more than its effect is worth.
const MAX_DESKTOPS: i32 = 2;
/// The most closed windows fading out at once; any more just go.
pub const MAX_CLOSING: usize = 16;
/// The most desktops' area the windows opening, and those closing, may have
/// together: their pictures are all held at once.
pub const MAX_AREA_DESKTOPS: i64 = 6;

/// How large a frame is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Normal,
    Maximized,
    /// Minimized: the frame is its icon.
    Icon,
}

/// A frame window as a composite shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Window {
    pub hwnd: u32,
    pub frame: Rect,
    pub shadow: bool,
    pub state: State,
    /// Whether it may be animated: of a kind that is (an icon is not), all
    /// of it painted and no menu of it open, so that one picture shows it.
    pub animated: bool,
}

/// What became of a window of the last composite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    Shown,
    /// Destroyed or hidden.
    Gone,
    /// Shown as its icon; the picture of the window goes to this place.
    Icon(Rect),
}

/// Where minimized windows go to and come from, in desktop pels: the
/// session's Task Bar.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Homes {
    /// The Task Bar's window (empty: there is none).
    pub bar: Rect,
    /// The frames' buttons on it (`WrpSetTaskbarButtonRect`).
    pub buttons: Vec<(u32, Rect)>,
}

impl Homes {
    /// Window `hwnd`'s place on a desktop of size `(dw, dh)`: what the Task
    /// Bar shows of its button, else the middle of the bar, a square of its
    /// thickness. `None` without a Task Bar there: the window's icon is its
    /// home.
    pub fn of(&self, hwnd: u32, (dw, dh): (i32, i32)) -> Option<Rect> {
        let desk = Rect::at(0, 0, dw, dh);
        let bar = self.bar.intersect(&desk);
        if bar.is_empty() { return None; }
        let button = self.buttons.iter().find(|(h, _)| *h == hwnd).map(|(_, r)| r.intersect(&bar));
        if let Some(r) = button.filter(|r| !r.is_empty()) { return Some(r); }
        let side = bar.width().min(bar.height());
        Some(Rect::at(bar.x0 + (bar.width() - side) / 2, bar.y0 + (bar.height() - side) / 2, side, side))
    }
}

/// A closed window fading out, or a minimized one on its way to its home.
/// It is only a picture: its window has no place in the Z-order, or is its
/// icon.
pub struct Closing<P> {
    hwnd: u32,
    /// Its window is minimized, not gone.
    minimized: bool,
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
    /// The menus fading in.
    menus: MenuFades,
    /// The windows of the last composite, back to front.
    shown: Vec<Window>,
    /// The closed windows, back to front among those above one frame.
    closing: Vec<Closing<P>>,
    /// How many closed windows there have been.
    closed: u64,
    /// Where a closed window's picture was or is, to be drawn again.
    damage: Vec<Rect>,
    opening: HashMap<u32, Effect>,
    /// The windows the last composite drew in an effect, each with what it
    /// painted, and with them those of the one before.
    posed: HashMap<u32, Rect>,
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
        WindowEffects { clock: Clock::new(stepped), menus: MenuFades::default(), shown: Vec::new(), closing: Vec::new(), closed: 0, damage: Vec::new(),
                        opening: HashMap::new(), posed: HashMap::new(), moved: HashSet::new(), drawn_at: Duration::ZERO, desktop: (0, 0) }
    }

    /// Whether an effect's next picture is due.
    pub fn due(&self) -> bool {
        !(self.opening.is_empty() && self.closing.is_empty() && self.menus.at_rest()) && self.clock.now() != self.drawn_at
    }

    pub fn step(&mut self, by: Duration) { self.clock.step(by); }

    /// The composite last given to [`Self::update`] shows exactly the menus
    /// `open`, by their frames ([`MenuFades::update`]).
    pub fn update_menus(&mut self, open: &[(u32, Vec<Rect>)]) {
        self.damage.extend(self.menus.update(self.drawn_at, open, most_area(self.desktop)));
    }

    /// The menu of frame `hwnd` with `levels` levels is on the desktop
    /// already: it does not fade in.
    pub fn settle_menu(&mut self, hwnd: u32, levels: usize) { self.menus.settle(hwnd, levels); }

    /// How the menu of frame `hwnd` ([`super::menu_fade::POP_UP`]: the
    /// pop-up menu) is drawn.
    pub fn menu(&self, hwnd: u32) -> Fade { self.menus.of(hwnd) }

    /// Window `hwnd` was on the user's screen before the desktop knew it
    /// (that of a server that died): it does not open.
    pub fn settle(&mut self, hwnd: u32) {
        if !self.shown.iter().any(|w| w.hwnd == hwnd) {
            self.shown.push(Window { hwnd, frame: Rect::EMPTY, shadow: false, state: State::Normal, animated: false });
        }
    }

    /// Each window of the last composite that is not shown any more by its
    /// `fate`, or only as its icon, starts to go from what `picture` gives
    /// for it (if anything).
    pub fn leave(&mut self, fate: &dyn Fn(u32) -> Fate, picture: &mut dyn FnMut(u32) -> Option<P>) {
        let now = self.clock.now();
        let mut held: i64 = self.closing.iter().map(|c| area(c.frame)).sum();
        for (i, w) in self.shown.iter().enumerate() {
            let fate = fate(w.hwnd);
            if fate == Fate::Shown || !w.animated || !w.fits(self.desktop) || self.closing.len() >= MAX_CLOSING
                || held + area(w.frame) > most_area(self.desktop) { continue; }
            let Some(picture) = picture(w.hwnd) else { continue };
            held += area(w.frame);
            let from = self.opening.get(&w.hwnd).and_then(|e| e.pose(now)).unwrap_or(Pose::WHOLE);
            // Below those that closed before it and lay above it.
            let at = self.closing.iter().position(|c| c.beneath.contains(&w.hwnd)).unwrap_or(self.closing.len());
            let effect = match fate {
                Fate::Icon(home) => Effect::minimize(now, from, w.frame, home),
                _ => Effect::close(now, from),
            };
            self.closed += 1;
            self.closing.insert(at, Closing {
                hwnd: w.hwnd, minimized: matches!(fate, Fate::Icon(_)), id: self.closed, effect, pose: from, picture, frame: w.frame, shadow: w.shadow,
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

    /// What the windows in effects, open or closed, leave and take since
    /// last asked.
    pub fn take_damage(&mut self) -> Vec<Rect> { std::mem::take(&mut self.damage) }

    /// This composite shows `windows`, back to front: one that was not
    /// there opens, one that was an icon comes from its home (by `homes`,
    /// else from the icon), one maximized or no longer so goes to its new
    /// rectangle. The poses of those in an effect. The closed windows move
    /// on, too.
    pub fn update(&mut self, windows: Vec<Window>, desktop: (i32, i32), homes: &Homes) -> HashMap<u32, Pose> {
        let now = self.clock.now();
        self.drawn_at = now;
        self.desktop = desktop;
        // A window shown again takes over from its closing picture.
        let mut back: HashMap<u32, (Pose, Rect, bool)> = HashMap::new();
        let mut damage = std::mem::take(&mut self.damage);
        self.closing.retain_mut(|c| {
            damage.push(posed_extent(c.frame, &c.pose, c.shadow));
            let Some(pose) = c.effect.pose(now) else { return false };
            if windows.iter().any(|w| w.hwnd == c.hwnd && !(c.minimized && w.state == State::Icon)) {
                back.insert(c.hwnd, (pose, c.frame, c.minimized));
                return false;
            }
            c.pose = pose;
            damage.push(posed_extent(c.frame, &pose, c.shadow));
            true
        });
        let mut poses = HashMap::new();
        let mut held = 0;
        let mut opening = HashMap::new();
        let known: HashMap<u32, &Window> = self.shown.iter().map(|s| (s.hwnd, s)).collect();
        for w in &windows {
            let running = self.opening.get(&w.hwnd);
            let effect = match (back.get(&w.hwnd), known.get(&w.hwnd)) {
                (Some(&(pose, was, minimized)), _) => {
                    let from = pose.carried(was, w.frame);
                    Some(if minimized { Effect::restore(now, from) } else { Effect::reopen(now, from) })
                }
                (None, None) => Some(Effect::open(now)),
                // A window settled has not been seen anywhere yet.
                (None, Some(was)) if was.state == w.state || was.frame.is_empty() => running.map(|e| e.carried(now, was.frame, w.frame)),
                (None, Some(was)) if was.state == State::Icon =>
                    Some(Effect::restore(now, Pose::unseen_at(homes.of(w.hwnd, desktop).unwrap_or(was.frame), w.frame))),
                (None, Some(was)) => {
                    let from = running.and_then(|e| e.pose(now)).unwrap_or(Pose::WHOLE);
                    Some(Effect::morph(now, from.carried(was.frame, w.frame)))
                }
            };
            let Some(effect) = effect else { continue };
            // One that cannot be posed is shown whole, from now on.
            if w.animated && w.fits(desktop) && held + area(w.frame) <= most_area(desktop)
                && let Some(pose) = effect.pose(now) {
                held += area(w.frame);
                opening.insert(w.hwnd, effect);
                poses.insert(w.hwnd, pose);
            }
        }
        self.opening = opening;
        let posed: HashMap<u32, Rect> = windows.iter()
            .filter_map(|w| Some((w.hwnd, posed_extent(w.frame, poses.get(&w.hwnd)?, w.shadow)))).collect();
        damage.extend(self.posed.values().chain(posed.values()));
        self.damage = damage;
        self.shown = windows;
        self.moved = self.posed.keys().chain(posed.keys()).copied().collect();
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame's button is its home as far as the bar shows it; a button
    /// off the bar, or none, gives the bar's middle.
    #[test]
    fn a_windows_home_is_its_button_on_the_bar() {
        const DESK: (i32, i32) = (640, 480);
        let button = Rect::at(200, 2, 100, 24);
        let homes = Homes { bar: Rect::at(0, 0, 640, 28),
                            buttons: vec![(1, button), (2, Rect::at(600, 2, 100, 24)), (3, Rect::at(200, 300, 100, 24))] };
        let middle = Rect::at(306, 0, 28, 28);
        assert_eq!(homes.of(1, DESK), Some(button));
        assert_eq!(homes.of(2, DESK), Some(Rect::at(600, 2, 40, 24)), "what shows of it");
        assert_eq!(homes.of(3, DESK), Some(middle), "off the bar");
        assert_eq!(homes.of(4, DESK), Some(middle), "no button");
        assert_eq!(Homes { bar: Rect::EMPTY, ..homes }.of(1, DESK), None, "no bar");
    }
}
