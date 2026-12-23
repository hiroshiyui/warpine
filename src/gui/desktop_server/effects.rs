// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop server's side of the window effects (ADR-0216): the
//! programs' frames as `gui::window_effects` sees them, and the pixmap of
//! one that has gone or was minimized, kept until its effect ends. The
//! programs send nothing for an effect but that a frame may have one, and
//! whether it is maximized or an icon: a frame that is not in the draw list
//! any more, its program gone or not, fades out.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::desktop::model::ClientId;
use crate::desktop::pixmap::SharedPixmap;
use crate::desktop::proto::{Area, Item, EFFECT_ICON, EFFECT_MAXIMIZED, EFFECT_ZOOM, SHADOW_MENU, SHADOW_NONE, SHADOW_PARTS, SHADOW_WHOLE};
use crate::gui::damage::Rect;
use crate::gui::effects::{Pose, OPAQUE};
use crate::gui::menu_fade::POP_UP;
use crate::gui::sdl_renderer::compositor::{pixmap_pels, Placed, CLOSED_SLOT};
use crate::gui::window_effects::{Fate, Homes, State, Window, WindowEffects};

/// A closed frame's picture: its pixmap, held here alone once the program
/// dropped it, and the one part of it that is painted: all.
pub(super) struct Kept {
    pixmap: Arc<SharedPixmap>,
    part: [Area; 1],
}

pub(super) struct ServerEffects {
    windows: WindowEffects<Kept>,
    /// The frames of the last composite, back to front.
    order: Vec<u32>,
    /// The pixmaps of those that may be animated.
    pixmaps: HashMap<u32, Arc<SharedPixmap>>,
    poses: HashMap<u32, Pose>,
}

/// The frames of draw list `list`, back to front. One that a single whole
/// pixmap does not show (a menu is open, a part unpainted) is not animated,
/// nor one off a desktop of size `desktop` or far larger; the pixmap of
/// such a one is not held.
fn windows_of(list: &[(ClientId, &Item)], pixmap: &dyn Fn(ClientId, u32) -> Option<Arc<SharedPixmap>>, desktop: (i32, i32))
              -> (Vec<Window>, HashMap<u32, Arc<SharedPixmap>>) {
    let (mut windows, mut pixmaps): (Vec<Window>, HashMap<_, _>) = Default::default();
    for (slot, it) in list.iter().filter(|(_, it)| it.frame != 0) {
        if let Some(w) = windows.last_mut().filter(|w| w.hwnd == it.frame) {
            w.animated = false;
            pixmaps.remove(&it.frame);
            continue;
        }
        let whole = pixmap(*slot, it.pixmap).filter(|p| {
            let (w, h) = pixmap_pels(p);
            matches!(it.effect, EFFECT_ZOOM | EFFECT_MAXIMIZED) && it.parts == [Area::new(0, 0, w, h)]
        });
        let frame = it.parts.first().map_or(Rect::EMPTY, |a| Rect::at(a.x, a.y, a.w, a.h).offset(it.x, it.y));
        let state = match it.effect {
            EFFECT_ICON => State::Icon,
            EFFECT_MAXIMIZED => State::Maximized,
            _ => State::Normal,
        };
        let mut w = Window { hwnd: it.frame, frame, shadow: it.shadow == SHADOW_WHOLE, state, animated: false };
        if let Some(p) = whole.filter(|_| w.fits(desktop)) {
            w.animated = true;
            pixmaps.insert(it.frame, p);
        }
        windows.push(w);
    }
    (windows, pixmaps)
}

/// The open menus of draw list `list` by their frames, each level's box, the
/// menu itself first: a frame's pull-down and cascades are items of their
/// own, the pop-up menu's levels the parts of one. Not the menus of a frame
/// that names one of several parts, which Warpine's programs do not.
fn menus_of(list: &[(ClientId, &Item)]) -> Vec<(u32, Vec<Rect>)> {
    let mut out: Vec<(u32, Vec<Rect>)> = Vec::new();
    let mut odd = HashSet::new();
    for (_, it) in list {
        let mut parts = it.parts.iter().map(|a| Rect::at(a.x, a.y, a.w, a.h).offset(it.x, it.y));
        match (it.frame, it.shadow) {
            (POP_UP, SHADOW_PARTS) => out.push((POP_UP, parts.collect())),
            (POP_UP, _) => {}
            (frame, SHADOW_MENU) => {
                let b = parts.next().unwrap_or(Rect::EMPTY);
                if it.parts.len() != 1 { odd.insert(frame); }
                match out.last_mut().filter(|(f, _)| *f == frame) {
                    Some((_, boxes)) => boxes.push(b),
                    None => out.push((frame, vec![b])),
                }
            }
            _ => {}
        }
    }
    out.retain(|(frame, _)| !odd.contains(frame));
    out
}

impl ServerEffects {
    /// `stepped`: the clock moves by a GUI script's `effects` lines alone.
    pub fn new(stepped: bool) -> ServerEffects {
        ServerEffects { windows: WindowEffects::new(stepped), order: Vec::new(), pixmaps: HashMap::new(), poses: HashMap::new() }
    }

    /// Whether an effect's next picture is due.
    pub fn due(&self) -> bool { self.windows.due() }

    pub fn step(&mut self, by: std::time::Duration) { self.windows.step(by); }

    /// Frame `hwnd` was shown by the server before this one: it does not
    /// open again.
    pub fn settle(&mut self, hwnd: u32) { self.windows.settle(hwnd); }

    /// All that `list` shows is on the desktop already, its menus too.
    pub fn settle_all(&mut self, list: &[(ClientId, &Item)]) {
        for (_, it) in list.iter().filter(|(_, it)| it.frame != POP_UP) { self.settle(it.frame); }
        for (frame, levels) in menus_of(list) { self.windows.settle_menu(frame, levels.len()); }
    }

    /// A composite of `list` (back to front) on a desktop of size `desktop`
    /// is to be made, the clients' pixmaps by `pixmap`, minimized frames
    /// going to and coming from `homes`; the areas the effects change.
    pub fn update(&mut self, list: &[(ClientId, &Item)], pixmap: &dyn Fn(ClientId, u32) -> Option<Arc<SharedPixmap>>,
                  desktop: (i32, i32), homes: &Homes) -> Vec<Rect> {
        let (windows, pixmaps) = windows_of(list, pixmap, desktop);
        self.order = windows.iter().map(|w| w.hwnd).collect();
        let shown: HashMap<u32, &Window> = windows.iter().map(|w| (w.hwnd, w)).collect();
        let fate = |h| match shown.get(&h) {
            None => Fate::Gone,
            Some(w) if w.state == State::Icon => Fate::Icon(homes.of(h, desktop).unwrap_or(w.frame)),
            Some(_) => Fate::Shown,
        };
        let before = &self.pixmaps;
        self.windows.leave(&fate, &mut |h| {
            let pixmap = before.get(&h)?.clone();
            let (w, h) = pixmap_pels(&pixmap);
            Some(Kept { pixmap, part: [Area::new(0, 0, w, h)] })
        });
        let extents: Vec<(u32, Rect)> = windows.iter()
            .map(|w| (w.hwnd, if w.shadow { crate::gui::shadow::grown(w.frame) } else { w.frame })).collect();
        self.poses = self.windows.update(windows, desktop, homes);
        self.pixmaps = pixmaps;
        self.windows.update_menus(&menus_of(list));
        let mut damage = self.windows.take_damage();
        // One whose effect is over is drawn whole once more.
        damage.extend(extents.into_iter().filter(|(h, _)| self.windows.moved(*h)).map(|(_, r)| r));
        damage
    }

    /// Put the effects into `items`, the draw list last given to
    /// [`Self::update`] with its pixmaps: the poses of the frames in one,
    /// the closed frames in their places, and the menus fading in.
    pub fn place<'a>(&'a self, items: Vec<Placed<'a>>) -> Vec<Placed<'a>> {
        let closing = self.windows.closing(&self.order);
        let at: HashMap<u32, usize> = self.order.iter().enumerate().map(|(i, h)| (*h, i)).collect();
        let mut out = Vec::with_capacity(items.len() + closing.len());
        let mut next = 0;
        // Those right below the frames up to the `i`th.
        let mut closed_below = |i: usize, out: &mut Vec<Placed<'a>>| {
            let places = next..i + 1;
            next = next.max(i + 1);
            for c in places.flat_map(|at| closing.iter().filter(move |(below, _)| *below == at)).map(|(_, c)| c) {
                let f = c.frame;
                out.push(Placed { key: (CLOSED_SLOT, c.id as u32), pixmap: &c.picture.pixmap, x: f.x0, y: f.y0, parts: &c.picture.part,
                                  shadow: if c.shadow { SHADOW_WHOLE } else { SHADOW_NONE }, frame: 0, pose: Some(c.pose), opacity: OPAQUE });
            }
        };
        // The level of the next menu of a frame.
        let (mut frame, mut level) = (POP_UP, 0);
        for mut it in items {
            if it.frame == POP_UP && it.shadow == SHADOW_PARTS && !self.windows.menu(POP_UP).is_over() {
                // The pop-up menu's levels, each as opaque as it is, shading
                // as a frame's menus do.
                closed_below(self.order.len(), &mut out);
                let fade = self.windows.menu(POP_UP);
                for (i, part) in it.parts.chunks(1).enumerate() {
                    out.push(Placed { parts: part, shadow: SHADOW_MENU, opacity: fade.of(i), ..it });
                }
                continue;
            }
            if it.frame != frame { (frame, level) = (it.frame, 0); }
            if it.frame != POP_UP && it.shadow == SHADOW_MENU {
                it.opacity = self.windows.menu(it.frame).of(level);
                level += 1;
            }
            // A pop-up menu (no frame's) lies above them all.
            closed_below(at.get(&it.frame).copied().unwrap_or(self.order.len()), &mut out);
            it.pose = self.poses.get(&it.frame).copied();
            out.push(it);
        }
        closed_below(self.order.len(), &mut out);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::proto::EFFECT_NONE;
    use crate::gui::effects::{CLOSE, MENU, MINIMIZE, MORPH, OPEN};
    use std::time::Duration;

    const DESKTOP: (i32, i32) = (640, 480);

    /// Frame `frame` at `(x, x)`, 100 pels a side, in pixmap `frame`.
    fn item(frame: u32, x: i32) -> Item {
        Item { frame, pixmap: frame, x, y: x, parts: vec![Area::new(0, 0, 100, 100)], shadow: SHADOW_WHOLE, effect: EFFECT_ZOOM }
    }

    /// What is drawn of a picture: its key's first half (0: the client's),
    /// its place and its opacity (`None`: in no effect).
    type Drawn = (u32, i32, Option<u32>);

    /// A server's effects and the pixmaps its one client holds.
    struct Desk {
        effects: ServerEffects,
        held: HashMap<u32, Arc<SharedPixmap>>,
        homes: Homes,
        /// The menu levels last drawn: where, and how opaque.
        menus: Vec<(i32, u32)>,
    }

    impl Desk {
        fn new() -> Desk {
            let held = (1..=9).map(|id| (id, Arc::new(SharedPixmap::create(100, 100).unwrap()))).collect();
            Desk { effects: ServerEffects::new(true), held, homes: Homes::default(), menus: Vec::new() }
        }

        /// A composite of `items`: the areas the effects change, and what
        /// is drawn.
        fn composite(&mut self, items: &[Item]) -> (Vec<Rect>, Vec<Drawn>) {
            let list: Vec<(ClientId, &Item)> = items.iter().map(|it| (0, it)).collect();
            let held = &self.held;
            let damage = self.effects.update(&list, &|_, id| held.get(&id).cloned(), DESKTOP, &self.homes);
            let placed = items.iter().filter_map(|it| Some(Placed {
                key: (0, it.pixmap), pixmap: held.get(&it.pixmap)?, x: it.x, y: it.y, parts: &it.parts, shadow: it.shadow,
                frame: it.frame, pose: None, opacity: OPAQUE,
            })).collect();
            let placed = self.effects.place(placed);
            let drawn = placed.iter().map(|p| (p.key.0, p.x, p.pose.map(|p| p.opacity()))).collect();
            self.menus = placed.iter().filter(|p| p.shadow == SHADOW_MENU).map(|p| (p.x + p.parts[0].x, p.opacity)).collect();
            (damage, drawn)
        }
    }

    /// A new frame opens and comes to rest; one that goes fades out in its
    /// place, below a pop-up menu too, from a pixmap that is let go when
    /// the effect ends, although its program dropped it at once.
    #[test]
    fn frames_open_and_closed_ones_are_kept_for_their_effect() {
        let mut d = Desk::new();
        let (a, b, c) = (item(1, 10), item(2, 20), item(3, 30));
        let menu = Item { frame: 0, effect: EFFECT_NONE, ..item(4, 40) };
        let all = [a.clone(), b.clone(), c.clone(), menu.clone()];
        let (damage, drawn) = d.composite(&all);
        assert_eq!(drawn, [(0, 10, Some(0)), (0, 20, Some(0)), (0, 30, Some(0)), (0, 40, None)]);
        assert!(damage.contains(&crate::gui::shadow::grown(Rect::at(20, 20, 100, 100))));
        assert!(!d.effects.due());
        d.effects.step(OPEN);
        assert!(d.effects.due());
        assert_eq!(d.composite(&all).1, [(0, 10, None), (0, 20, None), (0, 30, None), (0, 40, None)]);
        let pixmap = Arc::downgrade(&d.held.remove(&2).unwrap());
        assert!(pixmap.upgrade().is_some(), "held since the last composite");
        let top = d.held.remove(&3).map(|p| Arc::downgrade(&p)).unwrap();
        let (_, drawn) = d.composite(&[a.clone(), menu.clone()]);
        assert_eq!(drawn, [(0, 10, None), (CLOSED_SLOT, 20, Some(255)), (CLOSED_SLOT, 30, Some(255)), (0, 40, None)]);
        d.effects.step(CLOSE / 2);
        let (damage, drawn) = d.composite(&[a.clone(), menu.clone()]);
        assert!(matches!(drawn[1], (CLOSED_SLOT, 20, Some(1..255))));
        let half = crate::gui::effects::Effect::close(Duration::ZERO, Pose::WHOLE).pose(CLOSE / 2).unwrap();
        for at in [20, 30] {
            let place = Rect::at(at, at, 100, 100);
            for pose in [Pose::WHOLE, half] {
                assert!(damage.contains(&crate::gui::window_effects::posed_extent(place, &pose, true)), "where it was and is, {at}");
            }
        }
        d.effects.step(CLOSE);
        assert_eq!(d.composite(&[a, menu]).1, [(0, 10, None), (0, 40, None)]);
        assert!(pixmap.upgrade().is_none() && top.upgrade().is_none(), "let go");
        d.effects.step(CLOSE);
        assert!(!d.effects.due());
    }

    /// A frame's menus fade in, each level on its own, a pixmap of another
    /// highlight not again; the pop-up menu's levels, parts of one item, are
    /// drawn one by one while they do, and as one item at rest. A picture
    /// over the frames that is no menu does not fade.
    #[test]
    fn menus_fade_in_level_by_level() {
        let mut d = Desk::new();
        let frame = Item { effect: EFFECT_NONE, ..item(1, 10) };
        let level = |pixmap: u32, x: i32| Item { pixmap, x, shadow: SHADOW_MENU, ..frame.clone() };
        let parts = vec![Area::new(0, 0, 20, 100), Area::new(20, 0, 30, 50)];
        let popup = Item { parts, frame: 0, shadow: SHADOW_PARTS, ..item(6, 300) };
        let part = |ms: u64| crate::gui::effects::Effect::menu(Duration::ZERO).pose(Duration::from_millis(ms)).unwrap().opacity();
        d.composite(&[frame.clone(), level(2, 110)]);
        assert_eq!(d.menus, [(110, 0)]);
        d.effects.step(Duration::from_millis(30));
        let damage = d.composite(&[frame.clone(), level(3, 110), level(4, 210), popup.clone()]).0;
        assert_eq!(d.menus, [(110, part(30)), (210, 0), (300, 0), (320, 0)], "the first goes on under its new picture");
        for x in [110, 210] { assert!(damage.contains(&crate::gui::shadow::grown(Rect::at(x, 10, 100, 100)))); }
        d.effects.step(MENU);
        assert!(d.effects.due());
        let all = [frame.clone(), level(3, 110), level(4, 210), popup.clone()];
        let (damage, drawn) = d.composite(&all);
        assert_eq!((damage.len(), drawn.len(), &d.menus[..]), (4, 4, &[(110, OPAQUE), (210, OPAQUE)][..]));
        d.effects.step(MENU);
        assert!(!d.effects.due());
        let outline = Item { shadow: SHADOW_NONE, ..popup };
        assert!(d.composite(&[frame, outline]).0.is_empty() && !d.effects.due());
    }

    /// What the desktop shows when the effects are switched on stays as it
    /// is; what comes after it is animated.
    #[test]
    fn what_is_on_the_desktop_already_does_not_open_again() {
        let mut d = Desk::new();
        let frame = item(1, 10);
        let menu = Item { shadow: SHADOW_MENU, effect: EFFECT_NONE, ..item(2, 40) };
        let menu = Item { frame: 1, ..menu };
        let popup = Item { frame: 0, shadow: SHADOW_PARTS, effect: EFFECT_NONE, ..item(3, 70) };
        let list = [frame.clone(), menu.clone(), popup.clone()];
        d.effects.settle_all(&list.iter().map(|it| (0, it)).collect::<Vec<_>>());
        let (_, drawn) = d.composite(&[frame, menu, item(4, 100), popup]);
        assert_eq!(drawn, [(0, 10, None), (0, 40, None), (0, 100, Some(0)), (0, 70, None)]);
        assert_eq!(d.menus, [(40, OPAQUE)], "and the pop-up menu is one item");
    }

    /// Thousands of screens that call themselves menus (review of round
    /// fifty-three e): what fades hides nothing, so they are not to fade.
    #[test]
    fn a_hostile_programs_menus_do_not_fade() {
        let mut d = Desk::new();
        let part = Area::new(0, 0, 100, 100);
        let of = |frame: u32, parts: usize| Item { frame, shadow: SHADOW_MENU, effect: EFFECT_NONE, parts: vec![part; parts], ..item(1, 0) };
        let cases: [Vec<Item>; 2] = [vec![of(1, 1); crate::desktop::proto::MAX_ITEMS], vec![of(2, crate::desktop::proto::MAX_PARTS)]];
        for items in cases {
            d.composite(&items);
            assert!(d.menus.iter().all(|(_, opacity)| *opacity == OPAQUE) && !d.menus.is_empty());
        }
    }

    /// A hostile program's frame that shrinks to nothing and grows again in
    /// one effect: the fractions of the small frame, taken of the large one,
    /// reached past every coordinate (review of round fifty-three d).
    #[test]
    fn a_frame_that_changes_its_size_in_an_effect_stays_in_bounds() {
        let mut d = Desk::new();
        let of = |pixmap: u32, w: i32, h: i32, effect: u8| Item { pixmap, x: 0, y: 0, parts: vec![Area::new(0, 0, w, h)], shadow: SHADOW_WHOLE, effect, ..item(1, 0) };
        for (id, w, h) in [(7, 1, 1), (8, 900, 900)] { d.held.insert(id, Arc::new(SharedPixmap::create(w, h).unwrap())); }
        d.composite(&[of(7, crate::desktop::proto::MAX_COORD, 10, EFFECT_MAXIMIZED)]);
        d.composite(&[of(7, 1, 1, EFFECT_ZOOM)]);
        d.effects.step(Duration::from_millis(10));
        d.composite(&[of(8, 900, 900, EFFECT_ZOOM)]);
        d.effects.step(MORPH);
        assert_eq!(d.composite(&[of(8, 900, 900, EFFECT_ZOOM)]).1, [(0, 0, None)]);
    }

    /// A frame minimized leaves the picture it had, which shrinks into the
    /// Task Bar, below its icon, and is let go; restored, the frame grows
    /// out of there; maximized, it comes from its old rectangle. All that
    /// it paints on its way is drawn again.
    #[test]
    fn a_frame_goes_to_the_task_bar_and_comes_back() {
        let mut d = Desk::new();
        d.homes = Homes { bar: Rect::at(0, 0, 640, 28), buttons: vec![] };
        let home = Rect::at(306, 0, 28, 28);
        let whole = item(1, 200);
        let icon = Item { pixmap: 2, x: 4, y: 420, parts: vec![Area::new(0, 0, 96, 57)], shadow: SHADOW_NONE, effect: EFFECT_ICON, ..whole.clone() };
        d.held.insert(2, Arc::new(SharedPixmap::create(96, 57).unwrap()));
        d.composite(std::slice::from_ref(&whole));
        d.effects.step(OPEN);
        d.composite(std::slice::from_ref(&whole));
        let pixmap = Arc::downgrade(&d.held.remove(&1).unwrap());
        assert_eq!(d.composite(std::slice::from_ref(&icon)).1, [(CLOSED_SLOT, 200, Some(255)), (0, 4, None)]);
        d.effects.step(MINIMIZE - Duration::from_micros(1));
        let (damage, drawn) = d.composite(std::slice::from_ref(&icon));
        assert_eq!(drawn, [(CLOSED_SLOT, 200, Some(0)), (0, 4, None)]);
        assert!(damage.contains(&crate::gui::shadow::grown(home)), "at the Task Bar: {damage:?}");
        d.effects.step(MINIMIZE);
        assert_eq!(d.composite(std::slice::from_ref(&icon)).1, [(0, 4, None)]);
        assert!(pixmap.upgrade().is_none(), "let go");
        // Restored, from the same place.
        d.held.insert(1, Arc::new(SharedPixmap::create(100, 100).unwrap()));
        let (damage, drawn) = d.composite(std::slice::from_ref(&whole));
        assert_eq!(drawn, [(0, 200, Some(0))]);
        assert!(damage.contains(&crate::gui::shadow::grown(home)));
        d.effects.step(MINIMIZE);
        assert_eq!(d.composite(std::slice::from_ref(&whole)).1, [(0, 200, None)]);
        // Maximized: opaque all the way, first where it was.
        let max = Item { pixmap: 3, x: 0, y: 28, parts: vec![Area::new(0, 0, 640, 452)], effect: EFFECT_MAXIMIZED, ..whole.clone() };
        d.held.insert(3, Arc::new(SharedPixmap::create(640, 452).unwrap()));
        let (damage, drawn) = d.composite(std::slice::from_ref(&max));
        assert_eq!(drawn, [(0, 0, Some(255))]);
        assert!(damage.contains(&crate::gui::shadow::grown(Rect::at(200, 200, 100, 100))));
        d.effects.step(MORPH);
        assert_eq!(d.composite(&[max]).1, [(0, 0, None)]);
        // A new server is told of it as it is: no way to show from nowhere.
        let mut d = Desk::new();
        d.effects.settle(1);
        let max = Item { effect: EFFECT_MAXIMIZED, ..whole };
        assert_eq!(d.composite(&[max]).1, [(0, 200, None)]);
    }

    /// The last program of the session gone with its frames: they fade out
    /// over the bare desktop.
    #[test]
    fn a_program_that_ends_leaves_its_frames_to_fade_out() {
        let mut d = Desk::new();
        let two = [item(1, 10), item(2, 20)];
        d.composite(&two);
        d.effects.step(OPEN);
        d.composite(&two);
        d.held.clear();
        assert_eq!(d.composite(&[]).1, [(CLOSED_SLOT, 10, Some(255)), (CLOSED_SLOT, 20, Some(255))]);
    }

    /// Shown and gone at once: a frame its program does not animate, one
    /// with a menu open, one not all painted, one whose part is not its
    /// pixmap's size, one whose pixmap there is not.
    #[test]
    fn some_frames_are_not_animated() {
        let plain = Item { effect: EFFECT_NONE, ..item(1, 10) };
        let open_menu = Item { frame: 2, shadow: SHADOW_MENU, effect: EFFECT_NONE, ..item(3, 15) };
        let holes = Item { parts: vec![Area::new(0, 0, 100, 20), Area::new(0, 20, 50, 80)], ..item(4, 10) };
        let small = Item { parts: vec![Area::new(0, 0, 100, 99)], ..item(5, 10) };
        let none = Item { pixmap: 77, ..item(6, 10) };
        let empty = Item { parts: vec![], ..item(7, 10) };
        let mut d = Desk::new();
        let (_, drawn) = d.composite(&[plain, item(2, 20), open_menu, holes, small, none, empty]);
        assert_eq!(drawn.len(), 6);
        assert!(drawn.iter().all(|(_, _, pose)| pose.is_none()));
        assert_eq!(d.composite(&[]).1, []);
    }

    /// The pixmap of a frame never animated is not held for it: one off the
    /// desktop, far larger than it, or with a menu open (review of round
    /// fifty-three c: a program's stayed after its end).
    #[test]
    fn only_pixmaps_an_effect_may_need_are_held() {
        let mut d = Desk::new();
        let away = item(1, 5000);
        let menu = Item { frame: 2, shadow: SHADOW_MENU, effect: EFFECT_NONE, ..item(3, 15) };
        d.held.insert(4, Arc::new(SharedPixmap::create(1300, 10).unwrap()));
        let huge = Item { parts: vec![Area::new(0, 0, 1300, 10)], ..item(4, 0) };
        d.composite(&[away, item(2, 20), menu, huge, item(5, 30)]);
        let kept: Vec<u32> = (1..=5).filter(|id| Arc::strong_count(&d.held[id]) > 1).collect();
        assert_eq!(kept, [5]);
    }

    /// A frame the server before this one showed does not open again, but
    /// fades out as any (ADR-0224).
    #[test]
    fn a_frame_that_came_back_does_not_open() {
        let mut d = Desk::new();
        d.effects.settle(1);
        assert_eq!(d.composite(&[item(1, 10), item(2, 20)]).1, [(0, 10, None), (0, 20, Some(0))]);
        d.effects.step(Duration::from_millis(1));
        assert_eq!(d.composite(&[item(2, 20)]).1[0], (CLOSED_SLOT, 10, Some(255)));
    }
}
