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

/// The levels of a menu that fade each on its own: a menu and its
/// cascades. Further ones, which only a client of the desktop server could
/// name, fade with the last.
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
    /// on the desktop.
    pub fn update(&mut self, now: Duration, open: &[(u32, Vec<Rect>)]) -> Vec<Rect> {
        let mut before = std::mem::take(&mut self.open);
        let mut damage = Vec::new();
        for (owner, boxes) in open.iter().filter(|(_, b)| !b.is_empty()) {
            let mut levels = before.remove(owner).unwrap_or_default();
            levels.truncate(boxes.len());
            for (i, b) in boxes.iter().enumerate() {
                if i >= LEVELS {
                    levels[LEVELS - 1].area = levels[LEVELS - 1].area.union(b);
                } else if let Some(l) = levels.get_mut(i) {
                    l.area = *b;
                } else {
                    levels.push(Level { opened: now, area: *b, opacity: 0 });
                }
            }
            // They shade as one group: while one fades, all are drawn again.
            if levels.iter().any(|l| l.opacity < OPAQUE) {
                for l in &mut levels {
                    l.opacity = Effect::menu(l.opened).pose(now).map_or(OPAQUE, |p| p.opacity());
                    damage.push(shadow::grown(l.area));
                }
            }
            self.open.insert(*owner, levels);
        }
        damage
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

    const FRAME: u32 = 7;

    fn at(ms: u64) -> Duration { Duration::from_millis(ms) }

    /// A menu fades in once, its cascade on its own; one that takes its
    /// place, or is only drawn again, does not; one opened again does.
    #[test]
    fn a_menu_fades_in_as_it_opens() {
        let (a, b, c) = (Rect::at(10, 20, 80, 60), Rect::at(60, 20, 90, 40), Rect::at(90, 30, 70, 50));
        let mut m = MenuFades::default();
        assert_eq!(m.update(at(0), &[(FRAME, vec![a])]), [shadow::grown(a)]);
        assert_eq!((m.of(FRAME).of(0), m.of(POP_UP), m.at_rest()), (0, Fade::OVER, false));
        m.update(at(30), &[(FRAME, vec![a])]);
        let part = m.of(FRAME).of(0);
        assert!(part > OPAQUE / 3 && part < OPAQUE, "{part}");
        // Its cascade opens while it still fades.
        assert_eq!(m.update(at(40), &[(FRAME, vec![a, c])]).len(), 2);
        assert!(m.of(FRAME).of(0) > part && m.of(FRAME).of(1) == 0 && m.of(FRAME).of(2) == OPAQUE);
        // The last picture of the fade is damage too, and nothing after it.
        assert_eq!(m.update(MENU, &[(FRAME, vec![a, c])]).len(), 2);
        assert_eq!(m.of(FRAME).of(0), OPAQUE);
        assert_eq!(m.update(at(40) + MENU, &[(FRAME, vec![a, c])]), [shadow::grown(a), shadow::grown(c)], "they shade as one");
        assert!(m.at_rest() && m.of(FRAME).is_over());
        assert_eq!(m.update(at(200), &[(FRAME, vec![a, c])]), []);
        // The next pull-down, in its place.
        assert_eq!(m.update(at(210), &[(FRAME, vec![b])]), []);
        assert!(m.of(FRAME).is_over(), "no fade among the menus");
        // Closed, and opened again.
        assert_eq!(m.update(at(220), &[(FRAME, vec![])]), []);
        assert!(m.at_rest());
        m.update(at(230), &[(FRAME, vec![b]), (POP_UP, vec![a])]);
        assert_eq!((m.of(FRAME).of(0), m.of(POP_UP).of(0)), (0, 0));
    }

    /// A client's thousands of levels are kept as few, all of them drawn
    /// again while they fade.
    #[test]
    fn levels_past_the_last_fade_with_it() {
        let boxes: Vec<Rect> = (0..4096).map(|i| Rect::at(i, 0, 1, 1)).collect();
        let mut m = MenuFades::default();
        let damage = m.update(at(0), &[(FRAME, boxes.clone())]);
        assert_eq!(damage.len(), LEVELS);
        assert!(damage[LEVELS - 1].contains(&boxes[4095]));
        assert_eq!(m.of(FRAME).of(4095), 0);
        m.update(MENU, &[(FRAME, boxes)]);
        assert!(m.at_rest());
    }
}
