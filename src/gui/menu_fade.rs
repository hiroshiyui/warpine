// SPDX-License-Identifier: GPL-3.0-or-later

//! Menus fading in (ADR-0216, stage 4): how opaque each level of an open
//! menu (a pull-down or pop-up menu, then its cascades) is drawn at one
//! moment. A level fades in when it opens and is gone at once when it
//! closes. One that takes the place of another between two composites (the
//! next pull-down of the menu bar, a neighbour's cascade) does not fade: the
//! user is among the menus already. So a menu drawn again, its highlight
//! moved, does not either.

use std::collections::HashMap;
use std::time::Duration;

use super::damage::Rect;
use super::effects::{Effect, OPAQUE};
use super::shadow;

/// The most levels of a menu: a menu and its cascades. Only a client of
/// the desktop server could name more.
pub const LEVELS: usize = 1 + crate::loader::pm_menubar::MAX_CASCADE_DEPTH;

/// The owner of the pop-up menu, which is no frame's.
pub const POP_UP: u32 = 0;

/// How opaque the levels of one menu are drawn, of [`OPAQUE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fade([u32; LEVELS]);

impl Fade {
    /// A menu at rest.
    pub const OVER: Fade = Fade([OPAQUE; LEVELS]);

    /// The opacity of `level` (0: the menu itself).
    pub fn of(&self, level: usize) -> u32 { self.0[level.min(LEVELS - 1)] }

    pub fn is_over(&self) -> bool { *self == Fade::OVER }
}

/// An open level of a menu.
#[derive(Debug)]
struct Level {
    opened: Duration,
    /// Where it is on the desktop.
    area: Rect,
    opacity: u32,
}

/// The open menus, by the frames they belong to.
#[derive(Debug, Default)]
pub struct MenuFades {
    open: HashMap<u32, Vec<Level>>,
}

impl MenuFades {
    /// At `now` exactly the menus `open` are open: their owners and the
    /// boxes of their levels, the menu itself first. What the fades change
    /// on the desktop. A menu of more than [`LEVELS`] levels does not fade,
    /// nor do those past an area of `most` pels together: what fades hides
    /// nothing behind it, so a hostile client of the desktop server could
    /// have it draw thousands of screens for one picture.
    pub fn update(&mut self, now: Duration, open: &[(u32, Vec<Rect>)], most: i64) -> Vec<Rect> {
        let mut before = std::mem::take(&mut self.open);
        let mut damage = Vec::new();
        let mut fading = 0;
        for (owner, boxes) in open.iter().filter(|(_, b)| (1..=LEVELS).contains(&b.len())) {
            let mut levels = before.remove(owner).unwrap_or_default();
            levels.truncate(boxes.len());
            for (i, b) in boxes.iter().enumerate() {
                match levels.get_mut(i) {
                    Some(l) => l.area = *b,
                    None => levels.push(Level { opened: now, area: *b, opacity: 0 }),
                }
            }
            // They shade as one group: while one fades, all are drawn again.
            if levels.iter().any(|l| l.opacity < OPAQUE) {
                fading += levels.iter().map(|l| i64::from(l.area.width()) * i64::from(l.area.height())).sum::<i64>();
                for l in &mut levels {
                    if l.opacity < OPAQUE {
                        l.opacity = Effect::menu(l.opened).pose(now).filter(|_| fading <= most).map_or(OPAQUE, |p| p.opacity());
                    }
                    damage.push(shadow::grown(l.area));
                }
            }
            self.open.insert(*owner, levels);
        }
        damage
    }

    /// The menu of `owner` with `levels` levels is on the desktop already:
    /// it does not fade in.
    pub fn settle(&mut self, owner: u32, levels: usize) {
        self.open.insert(owner, (0..levels.min(LEVELS))
            .map(|_| Level { opened: Duration::ZERO, area: Rect::EMPTY, opacity: OPAQUE }).collect());
    }

    /// How the menu of `owner` is drawn.
    pub fn of(&self, owner: u32) -> Fade {
        let mut f = Fade::OVER;
        for (o, l) in f.0.iter_mut().zip(self.open.get(&owner).into_iter().flatten()) { *o = l.opacity; }
        f
    }

    /// Whether no menu is fading.
    pub fn at_rest(&self) -> bool {
        self.open.values().flatten().all(|l| l.opacity == OPAQUE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::effects::MENU;

    /// More than any menu here.
    const MOST: i64 = 1 << 20;

    const FRAME: u32 = 7;

    fn at(ms: u64) -> Duration { Duration::from_millis(ms) }

    /// A menu fades in once, its cascade on its own; one that takes its
    /// place, or is only drawn again, does not; one opened again does.
    #[test]
    fn a_menu_fades_in_as_it_opens() {
        let (a, b, c) = (Rect::at(10, 20, 80, 60), Rect::at(60, 20, 90, 40), Rect::at(90, 30, 70, 50));
        let mut m = MenuFades::default();
        assert_eq!(m.update(at(0), &[(FRAME, vec![a])], MOST), [shadow::grown(a)]);
        assert_eq!((m.of(FRAME).of(0), m.of(POP_UP), m.at_rest()), (0, Fade::OVER, false));
        m.update(at(30), &[(FRAME, vec![a])], MOST);
        let part = m.of(FRAME).of(0);
        assert!(part > OPAQUE / 3 && part < OPAQUE, "{part}");
        // Its cascade opens while it still fades.
        assert_eq!(m.update(at(40), &[(FRAME, vec![a, c])], MOST).len(), 2);
        assert!(m.of(FRAME).of(0) > part && m.of(FRAME).of(1) == 0 && m.of(FRAME).of(2) == OPAQUE);
        // The last picture of the fade is damage too, and nothing after it.
        assert_eq!(m.update(MENU, &[(FRAME, vec![a, c])], MOST).len(), 2);
        assert_eq!(m.of(FRAME).of(0), OPAQUE);
        assert_eq!(m.update(at(40) + MENU, &[(FRAME, vec![a, c])], MOST), [shadow::grown(a), shadow::grown(c)], "they shade as one");
        assert!(m.at_rest() && m.of(FRAME).is_over());
        assert_eq!(m.update(at(200), &[(FRAME, vec![a, c])], MOST), []);
        // The next pull-down, in its place.
        assert_eq!(m.update(at(210), &[(FRAME, vec![b])], MOST), []);
        assert!(m.of(FRAME).is_over(), "no fade among the menus");
        // Closed, and opened again.
        assert_eq!(m.update(at(220), &[(FRAME, vec![])], MOST), []);
        assert!(m.at_rest());
        m.update(at(230), &[(FRAME, vec![b]), (POP_UP, vec![a])], MOST);
        assert_eq!((m.of(FRAME).of(0), m.of(POP_UP).of(0)), (0, 0));
    }

    /// One that closes, or loses its cascade, in the middle of its fade.
    #[test]
    fn a_menu_closed_while_it_fades_starts_anew() {
        let (a, c) = (Rect::at(10, 20, 80, 60), Rect::at(90, 30, 70, 50));
        let mut m = MenuFades::default();
        m.update(at(0), &[(FRAME, vec![a, c])], MOST);
        m.update(at(30), &[(FRAME, vec![a])], MOST);
        let part = m.of(FRAME).of(0);
        assert!(part > 0 && part < OPAQUE && m.of(FRAME).of(1) == OPAQUE);
        // It moved: drawn again where it is, no more transparent.
        let to = a.offset(5, 5);
        assert_eq!(m.update(at(40), &[(FRAME, vec![to, c])], MOST), [shadow::grown(to), shadow::grown(c)]);
        assert!(m.of(FRAME).of(0) > part && m.of(FRAME).of(1) == 0);
        assert_eq!(m.update(at(50), &[], MOST), []);
        assert!(m.at_rest());
        m.update(at(60), &[(FRAME, vec![a])], MOST);
        assert_eq!(m.of(FRAME).of(0), 0);
    }

    /// Neither menus with too many levels nor too many menus fade, and one
    /// refused does not start later; one there before the fades does not.
    #[test]
    fn only_as_much_fades_as_can_be_drawn() {
        let screen = Rect::at(0, 0, 1000, 1000);
        let mut m = MenuFades::default();
        assert_eq!(m.update(at(0), &[(FRAME, vec![screen; LEVELS + 1])], i64::MAX), []);
        assert!(m.of(FRAME).is_over() && m.at_rest());
        let many: Vec<_> = (1..=512).map(|f| (f, vec![screen])).collect();
        for now in [0, 10] {
            m.update(at(now), &many, 3_000_000);
            assert_eq!(many.iter().filter(|(f, _)| !m.of(*f).is_over()).count(), 3, "at {now}");
        }
        let mut m = MenuFades::default();
        m.settle(FRAME, 1);
        assert_eq!(m.update(at(0), &[(FRAME, vec![screen])], MOST), []);
        assert!(m.of(FRAME).is_over());
        m.update(at(0), &[(FRAME, vec![screen, screen])], i64::MAX);
        assert_eq!((m.of(FRAME).of(0), m.of(FRAME).of(1)), (OPAQUE, 0), "its cascade does");
    }
}
